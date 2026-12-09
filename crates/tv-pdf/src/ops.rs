//! PDFium を呼ぶ処理（すべて PDFium の専用スレッドの中で動く。[`crate::engine`]）。

use std::collections::HashMap;

use pdfium_render::prelude::*;
use tv_core::img::DecodedImage;
use tv_core::{Error, Result};

use crate::types::{
    Annotation, CharBox, Dest, DocInfo, Link, LinkTarget, OutlineEntry, PageSize, PageText, RectF,
};

/// しおりの上限（壊れた・悪意のある PDF の輪になったしおりで止まらないように）。
const MAX_OUTLINE_ENTRIES: usize = 100_000;
const MAX_OUTLINE_DEPTH: usize = 64;
/// 1 ページのリンク・注釈の上限。
const MAX_PER_PAGE: usize = 10_000;

/// PDFium の失敗を tv-core のエラーにする。
pub(crate) fn map_err(e: PdfiumError, password_given: bool) -> Error {
    match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            Error::Password(if password_given {
                "パスワードが違う".into()
            } else {
                "パスワードが要る".into()
            })
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
            Error::Corrupt("PDF として読めない".into())
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FileError) => {
            Error::Corrupt("PDF のファイルを読めない（空・途中で切れている等）".into())
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::SecurityError) => {
            Error::Drm("PDF のセキュリティ ハンドラーに対応していない".into())
        }
        PdfiumError::PageIndexOutOfBounds => Error::Corrupt("ページの番号が範囲の外".into()),
        PdfiumError::IoError(io) => Error::from(io),
        other => Error::Corrupt(format!("PDFium: {other:?}")),
    }
}

fn perr(e: PdfiumError) -> Error {
    map_err(e, false)
}

fn page_index(d: &PdfDocument<'_>, i: usize) -> Result<PdfPageIndex> {
    let len = d.pages().len() as usize;
    if i >= len {
        return Err(Error::OutOfRange { index: i, len });
    }
    PdfPageIndex::try_from(i).map_err(|_| Error::OutOfRange { index: i, len })
}

fn load_page<'a>(d: &'a PdfDocument<'_>, i: usize) -> Result<PdfPage<'a>> {
    d.pages().get(page_index(d, i)?).map_err(perr)
}

/// 開いたときに読む情報。ページを読み込まずに大きさだけを取る。
pub(crate) fn doc_info(d: &PdfDocument<'_>, max_pages: usize) -> Result<DocInfo> {
    let pages = d.pages();
    let n = pages.len() as usize;
    if n > max_pages {
        return Err(Error::Limit(format!(
            "ページ数 {n} が上限 {max_pages} を超えた"
        )));
    }
    let mut sizes = Vec::with_capacity(n);
    for i in 0..n {
        let r = pages.page_size(i as PdfPageIndex).map_err(perr)?;
        sizes.push(PageSize {
            width: r.width().value,
            height: r.height().value,
        });
    }
    let tag = |t| {
        d.metadata()
            .get(t)
            .map(|m| m.value().trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let version = match d.version() {
        PdfDocumentVersion::Unset => String::new(),
        v => format!("{v:?}").trim_start_matches("Pdf").replace('_', "."),
    };
    Ok(DocInfo {
        pages: sizes,
        title: tag(PdfDocumentMetadataTagType::Title),
        author: tag(PdfDocumentMetadataTagType::Author),
        version,
        has_outline: d.bookmarks().root().is_some(),
    })
}

// ---------------------------------------------------------------------------
// 座標

/// ページの座標（PDF の点、左下が原点）→ 表示の向きの点（左上が原点）の変換。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Affine {
    // x' = a*x + c*y + e、y' = b*x + d*y + f
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    pub(crate) fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    pub(crate) fn rect(&self, left: f32, bottom: f32, right: f32, top: f32) -> RectF {
        let pts = [
            self.point(left, bottom),
            self.point(right, bottom),
            self.point(left, top),
            self.point(right, top),
        ];
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in pts {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        RectF {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }

    fn pdf_rect(&self, r: &PdfRect) -> RectF {
        self.rect(
            r.left().value,
            r.bottom().value,
            r.right().value,
            r.top().value,
        )
    }
}

/// ページの変換を PDFium（`FPDF_PageToDevice`）から作る。`/Rotate` と MediaBox・CropBox の原点を含む。
/// 64 倍の大きさの仮の描画先で 3 点を写し、1/64 点の精度で係数を求める。
pub(crate) fn page_transform(page: &PdfPage<'_>) -> Result<Affine> {
    const S: f32 = 64.0;
    let (w, h) = (page.width().value, page.height().value);
    let dw = ((w * S).round() as i32).clamp(1, i32::MAX / 4);
    let dh = ((h * S).round() as i32).clamp(1, i32::MAX / 4);
    let cfg = PdfRenderConfig::new().set_fixed_size(dw, dh);
    let map = |x: f32, y: f32| -> Result<(f32, f32)> {
        let (px, py) = page
            .points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &cfg)
            .map_err(perr)?;
        Ok((px as f32 / S, py as f32 / S))
    };
    let p0 = map(0.0, 0.0)?;
    let px = map(1000.0, 0.0)?;
    let py = map(0.0, 1000.0)?;
    Ok(Affine {
        a: (px.0 - p0.0) / 1000.0,
        b: (px.1 - p0.1) / 1000.0,
        c: (py.0 - p0.0) / 1000.0,
        d: (py.1 - p0.1) / 1000.0,
        e: p0.0,
        f: p0.1,
    })
}

/// ページごとの変換を覚えておく（しおりの行き先で同じページを何度も読まない）。
struct Transforms<'d, 'a> {
    doc: &'d PdfDocument<'a>,
    cache: HashMap<usize, Option<Affine>>,
}

impl<'d, 'a> Transforms<'d, 'a> {
    fn new(doc: &'d PdfDocument<'a>) -> Self {
        Self {
            doc,
            cache: HashMap::new(),
        }
    }

    fn get(&mut self, page: usize) -> Option<Affine> {
        if let Some(t) = self.cache.get(&page) {
            return *t;
        }
        let t = load_page(self.doc, page)
            .ok()
            .and_then(|p| page_transform(&p).ok());
        self.cache.insert(page, t);
        t
    }

    fn dest(&mut self, dest: &PdfDestination<'_>) -> Option<Dest> {
        let page = usize::try_from(dest.page_index().ok()?).ok()?;
        let mut out = Dest {
            page,
            ..Dest::default()
        };
        let (x, y, zoom) = match dest.view_settings() {
            Ok(PdfDestinationViewSettings::SpecificCoordinatesAndZoom(x, y, z)) => {
                (x.map(|v| v.value), y.map(|v| v.value), z)
            }
            Ok(PdfDestinationViewSettings::FitPageHorizontallyToWindow(y)) => {
                (None, y.map(|v| v.value), None)
            }
            _ => (None, None, None),
        };
        if (x.is_some() || y.is_some())
            && let Some(t) = self.get(page)
        {
            let (tx, ty) = t.point(x.unwrap_or(0.0), y.unwrap_or(0.0));
            out.x = x.map(|_| tx);
            out.y = y.map(|_| ty);
        }
        out.zoom = zoom.filter(|z| z.is_finite() && *z > 0.0);
        Some(out)
    }

    fn action(&mut self, a: &PdfAction<'_>) -> LinkTarget {
        if let Some(local) = a.as_local_destination_action()
            && let Ok(dest) = local.destination()
            && let Some(d) = self.dest(&dest)
        {
            return LinkTarget::Dest(d);
        }
        if let Some(u) = a.as_uri_action()
            && let Ok(uri) = u.uri()
        {
            return LinkTarget::Uri(uri);
        }
        LinkTarget::Other(format!("{:?}", a.action_type()))
    }
}

// ---------------------------------------------------------------------------
// しおり・リンク・ラベル・注釈

pub(crate) fn outline(d: &PdfDocument<'_>) -> Result<Vec<OutlineEntry>> {
    let mut t = Transforms::new(d);
    let mut count = 0usize;
    let Some(root) = d.bookmarks().root() else {
        return Ok(Vec::new());
    };
    Ok(outline_siblings(Some(root), 0, &mut t, &mut count))
}

fn outline_siblings(
    first: Option<PdfBookmark<'_>>,
    depth: usize,
    t: &mut Transforms<'_, '_>,
    count: &mut usize,
) -> Vec<OutlineEntry> {
    let mut out = Vec::new();
    let mut cur = first;
    while let Some(b) = cur {
        if *count >= MAX_OUTLINE_ENTRIES {
            break;
        }
        *count += 1;
        let mut e = OutlineEntry {
            label: b
                .title()
                .map(|s| s.trim().replace(['\r', '\n'], " "))
                .unwrap_or_default(),
            ..OutlineEntry::default()
        };
        if let Some(dest) = b.destination() {
            e.dest = t.dest(&dest);
        } else if let Some(a) = b.action() {
            match t.action(&a) {
                LinkTarget::Dest(d) => e.dest = Some(d),
                LinkTarget::Uri(u) => e.uri = Some(u),
                LinkTarget::Other(_) => {}
            }
        }
        if depth + 1 < MAX_OUTLINE_DEPTH {
            e.children = outline_siblings(b.first_child(), depth + 1, t, count);
        }
        out.push(e);
        cur = b.next_sibling();
    }
    out
}

pub(crate) fn links(d: &PdfDocument<'_>, i: usize) -> Result<Vec<Link>> {
    let page = load_page(d, i)?;
    let tf = page_transform(&page)?;
    let mut t = Transforms::new(d);
    t.cache.insert(i, Some(tf));
    let mut out = Vec::new();
    for l in page.links().iter().take(MAX_PER_PAGE) {
        let Ok(r) = l.rect() else { continue };
        let target = if let Some(dest) = l.destination() {
            match t.dest(&dest) {
                Some(d) => LinkTarget::Dest(d),
                None => LinkTarget::Other("行き先のページが無い".into()),
            }
        } else if let Some(a) = l.action() {
            t.action(&a)
        } else {
            continue;
        };
        out.push(Link {
            rect: tf.pdf_rect(&r),
            target,
        });
    }
    Ok(out)
}

/// 1 ページのラベル。PDFium の FPDF_GetPageLabel は文書の関数だが、pdfium-render はページを
/// 読み込んだときにしか引かないので、そのページを読み込む（数 ms。PLAN §11.2）。
pub(crate) fn page_label(d: &PdfDocument<'_>, i: usize) -> Result<Option<String>> {
    Ok(load_page(d, i)?.label().map(str::to_string))
}

pub(crate) fn page_labels(d: &PdfDocument<'_>) -> Result<Vec<Option<String>>> {
    let n = d.pages().len() as usize;
    page_labels_range(d, 0, n)
}

pub(crate) fn page_labels_range(
    d: &PdfDocument<'_>,
    lo: usize,
    hi: usize,
) -> Result<Vec<Option<String>>> {
    let n = d.pages().len() as usize;
    let hi = hi.min(n);
    let mut out = Vec::with_capacity(hi.saturating_sub(lo));
    for i in lo..hi {
        // ページラベルは PDFium の FPDF_GetPageLabel（pdfium-render はページを読み込んだときに引く）
        let label = load_page(d, i)
            .ok()
            .and_then(|p| p.label().map(str::to_string));
        out.push(label);
    }
    Ok(out)
}

pub(crate) fn annotations(d: &PdfDocument<'_>, i: usize) -> Result<Vec<Annotation>> {
    let page = load_page(d, i)?;
    let tf = page_transform(&page)?;
    let mut out = Vec::new();
    for a in page.annotations().iter().take(MAX_PER_PAGE) {
        let rect = a.bounds().map(|r| tf.pdf_rect(&r)).unwrap_or_default();
        let quads = if a.has_attachment_points() {
            a.attachment_points()
                .iter()
                .take(MAX_PER_PAGE)
                .map(|q| tf.pdf_rect(&q.to_rect()))
                .collect()
        } else {
            Vec::new()
        };
        let color = a
            .stroke_color()
            .ok()
            .map(|c| [c.red(), c.green(), c.blue(), c.alpha()]);
        let nonempty = |s: Option<String>| s.filter(|s| !s.is_empty());
        out.push(Annotation {
            kind: format!("{:?}", a.annotation_type()),
            rect,
            contents: nonempty(a.contents()),
            author: nonempty(a.creator()),
            modified: nonempty(a.modification_date()),
            quads,
            color,
            hidden: a.is_hidden(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 文字

/// PDFium の文字を、こちらの文字の並びに直す（`\r\n` → `\n`、行末のハイフンの印 U+0002 → `-`）。
/// 戻り値は文字を入れるかどうか（`\r` の直後の `\n` は入れない）。
fn push_char(text: &mut String, prev_cr: &mut bool, c: char) -> Option<char> {
    let c = match c {
        '\r' => {
            *prev_cr = true;
            '\n'
        }
        '\n' if *prev_cr => {
            *prev_cr = false;
            return None;
        }
        '\u{2}' => '-',
        '\0' => {
            *prev_cr = false;
            return None;
        }
        c => c,
    };
    if c != '\n' {
        *prev_cr = false;
    }
    text.push(c);
    Some(c)
}

/// ページの文字だけ（検索の索引用。矩形を取らないので速い）。漢字・かなを含むページは縦書きかもしれないので、
/// 矩形も読んで [`PageText::into_reading_order`] で読む順に並べ直す（[`page_text`] と同じ並び。S8）。
pub(crate) fn page_plain_text(d: &PdfDocument<'_>, i: usize) -> Result<String> {
    let page = load_page(d, i)?;
    let text = page.text().map_err(perr)?;
    let mut out = String::new();
    let mut prev_cr = false;
    for ch in text.chars().iter() {
        let c = ch.unicode_char().unwrap_or('\u{FFFD}');
        push_char(&mut out, &mut prev_cr, c);
    }
    if out.chars().any(tv_core::textsearch::is_cjk) {
        return Ok(text_of_page(&page, i, &text)?.text);
    }
    Ok(out)
}

/// ページの文字と文字ごとの矩形（縦書きの列は読む順に並べ直す。S8）。
pub(crate) fn page_text(d: &PdfDocument<'_>, i: usize) -> Result<PageText> {
    let page = load_page(d, i)?;
    let text = page.text().map_err(perr)?;
    text_of_page(&page, i, &text)
}

fn text_of_page(page: &PdfPage<'_>, i: usize, text: &PdfPageText<'_>) -> Result<PageText> {
    let tf = page_transform(page)?;
    let mut out = PageText {
        page: i,
        ..PageText::default()
    };
    let mut prev_cr = false;
    for ch in text.chars().iter() {
        let c = ch.unicode_char().unwrap_or('\u{FFFD}');
        if push_char(&mut out.text, &mut prev_cr, c).is_none() {
            continue;
        }
        let generated = ch.is_generated().unwrap_or(false);
        let rect = if generated {
            RectF::default()
        } else {
            ch.loose_bounds()
                .map(|r| tf.pdf_rect(&r))
                .unwrap_or_default()
        };
        out.chars.push(CharBox { rect, generated });
    }
    Ok(out.into_reading_order())
}

// ---------------------------------------------------------------------------
// 描画

/// ページを `w`×`h` 画素で描く（RGBA）。大きさは呼ぶ側が決める（`set_maximum_*` は縮小しかせず、
/// 指定しないと 72 dpi になる。PLAN §12）。`region` があれば、その範囲（画素）だけの描画先に描く
/// （余白を切り抜くとき、ページ全体の大きさの画素を持たない）。
pub(crate) fn render(
    d: &PdfDocument<'_>,
    i: usize,
    w: u32,
    h: u32,
    region: Option<tv_core::crop::Rect>,
    annotations: bool,
) -> Result<DecodedImage> {
    let page = load_page(d, i)?;
    let px = |v: u32, what: &str| i32::try_from(v).map_err(|_| Error::Limit(what.into()));
    let mut cfg = PdfRenderConfig::new()
        .set_fixed_size(px(w, "幅")?, px(h, "高さ")?)
        .render_annotations(annotations)
        .render_form_data(annotations)
        .set_reverse_byte_order(true);
    let bmp = match region {
        None => page.render_with_config(&cfg).map_err(perr)?,
        Some(r) => {
            cfg = cfg.set_origin(-px(r.x, "x")?, -px(r.y, "y")?);
            let mut bmp = PdfBitmap::empty(
                px(r.width, "幅")?,
                px(r.height, "高さ")?,
                PdfBitmapFormat::BGRA,
            )
            .map_err(perr)?;
            page.render_into_bitmap_with_config(&mut bmp, &cfg)
                .map_err(perr)?;
            bmp
        }
    };
    let (bw, bh) = (bmp.width() as u32, bmp.height() as u32);
    let rgba = bmp.as_rgba_bytes();
    if rgba.len() != bw as usize * bh as usize * 4 {
        return Err(Error::Corrupt(format!(
            "描画の結果の大きさが合わない（{bw}×{bh}、{} バイト）",
            rgba.len()
        )));
    }
    Ok(DecodedImage {
        width: bw,
        height: bh,
        rgba,
        source_width: w,
        source_height: h,
    })
}

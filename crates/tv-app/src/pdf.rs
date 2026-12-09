//! PDF の読書の窓の Rust 側（S8。R-035〜R-041・R-043）。Tauri に依存しない。
//!
//! - 描画は S6 の読書の窓をそのまま使う: tv-pdf の描画を「ページの画像を返すもの」（[`PdfSource`]。
//!   `tv_core::pages::PageSource`）にして、並べ方・先読み・拡大・全画面・サムネイルは画像の本と共通。
//!   ページの「元の大きさ」は点 × [`VIRTUAL_SCALE`]（576 dpi）とみなし、拡大したらその倍率で描き直す
//!   （画素数の上限は `tv_core::view::MAX_DECODE_PIXELS`）。余白の削除は S3 の検出（小さく描いて検出）と、
//!   中身の範囲だけを描く描画を使う。
//! - 目次・リンク・注釈・文字（選択・コピー・辞書の下準備）・ページラベル・検索は、窓の本（[`PdfBook`]）が
//!   答える。重いもの（全ページのラベル・検索の索引）は裏のスレッドで少しずつ PDFium に頼み、描画の依頼が
//!   間に入れるようにする（PDFium は 1 本のスレッドで直列。docs/steps/S3.md）。
//! - パスワードは開くときに使うだけで、どこにも保存しない（キーチェーンへの保存は将来。PLAN §6）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tv_core::crop::{CropOptions, Rect};
use tv_core::img::DecodedImage;
use tv_core::pages::{FracRect, PageSource};
use tv_core::view::MAX_DECODE_PIXELS;
use tv_core::{Error, Result};
use tv_pdf::{LinkTarget, OutlineEntry, PdfDoc, PdfTextIndex, RenderOptions};

/// 1 点を何画素とみなすか（ページの「元の大きさ」。576 dpi）。拡大はこの大きさと画素数の上限まで描き直す。
pub const VIRTUAL_SCALE: f32 = 8.0;
/// 検索の結果の上限（件）。
pub const MAX_HITS: usize = 500;
/// ページラベルを一度に読むページの数（PDFium のスレッドを長く塞がない）。
pub const LABEL_CHUNK: usize = 16;
/// 索引づくりの進み具合を知らせる間隔。
pub const PROGRESS_EVERY: Duration = Duration::from_millis(100);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn virt(w: f32, h: f32) -> (u32, u32) {
    let f = |v: f32| (v * VIRTUAL_SCALE).round().clamp(1.0, 1.0e9) as u32;
    (f(w), f(h))
}

/// PDF の「ページの画像を返すもの」。
pub struct PdfSource {
    doc: Arc<PdfDoc>,
    annotations: AtomicBool,
}

impl std::fmt::Debug for PdfSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdfSource").finish_non_exhaustive()
    }
}

impl PdfSource {
    /// 開いた PDF から作る（注釈は描く。プレビューと同じ）。
    pub fn new(doc: Arc<PdfDoc>) -> Self {
        Self {
            doc,
            annotations: AtomicBool::new(true),
        }
    }

    /// 注釈（とフォームの値）を描くか（R-037。既定は描く）。
    pub fn set_annotations(&self, on: bool) {
        self.annotations.store(on, Ordering::Release);
    }

    /// 注釈を描くか。
    pub fn annotations(&self) -> bool {
        self.annotations.load(Ordering::Acquire)
    }

    fn opts(&self) -> RenderOptions {
        RenderOptions {
            annotations: self.annotations(),
            max_pixels: MAX_DECODE_PIXELS,
            ..RenderOptions::default()
        }
    }

    fn with_virtual_size(&self, index: usize, mut img: DecodedImage) -> Result<DecodedImage> {
        let (sw, sh) = self.page_size(index)?;
        img.source_width = sw;
        img.source_height = sh;
        Ok(img)
    }
}

impl PageSource for PdfSource {
    fn page_count(&self) -> usize {
        self.doc.page_count()
    }

    fn page_size(&self, index: usize) -> Result<(u32, u32)> {
        let p = self.doc.page_size(index)?;
        Ok(virt(p.width, p.height))
    }

    fn render(&self, index: usize, max_w: u32, max_h: u32) -> Result<DecodedImage> {
        let opts = RenderOptions {
            width: Some(max_w.max(1)),
            height: Some(max_h.max(1)),
            ..self.opts()
        };
        let r = self.doc.render(index, &opts)?;
        self.with_virtual_size(index, r.image)
    }

    fn detect_crop(&self, index: usize) -> Option<Result<Option<FracRect>>> {
        let page = match self.doc.page_size(index) {
            Ok(p) => p,
            Err(e) => return Some(Err(e)),
        };
        Some(
            self.doc
                .content_rect(index, &CropOptions::default())
                .map(|r| {
                    r.map(|r| FracRect {
                        x: f64::from(r.x / page.width).clamp(0.0, 1.0),
                        y: f64::from(r.y / page.height).clamp(0.0, 1.0),
                        w: f64::from(r.width / page.width).clamp(0.0, 1.0),
                        h: f64::from(r.height / page.height).clamp(0.0, 1.0),
                    })
                }),
        )
    }

    fn render_region(
        &self,
        index: usize,
        full_w: u32,
        full_h: u32,
        region: Rect,
    ) -> Option<Result<DecodedImage>> {
        Some(
            self.doc
                .render_region(index, full_w, full_h, region, &self.opts())
                .and_then(|img| self.with_virtual_size(index, img)),
        )
    }
}

// ---------------------------------------------------------------- 画面に渡す形

/// 読書の窓に渡す PDF の情報（開いたとき）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PdfBoot {
    /// パスワードが要る（窓はパスワードを尋ねる画面を出す）。
    pub locked: bool,
    /// パスワードが違った。
    pub wrong_password: bool,
    /// ページの大きさ（点。`[幅, 高さ]`）。
    pub pages: Vec<[f32; 2]>,
    /// 1 点を何画素とみなすか（寸法 `dims` の単位）。
    pub scale: f32,
    /// しおりがあるか。
    pub has_outline: bool,
    /// PDF の版。
    pub version: String,
}

impl PdfBoot {
    /// パスワードを尋ねる。
    pub fn locked(wrong: bool) -> Self {
        Self {
            locked: true,
            wrong_password: wrong,
            pages: Vec::new(),
            scale: VIRTUAL_SCALE,
            has_outline: false,
            version: String::new(),
        }
    }

    /// 開いた PDF から。
    pub fn of(doc: &PdfDoc) -> Self {
        let i = doc.info();
        Self {
            locked: false,
            wrong_password: false,
            pages: i.pages.iter().map(|p| [p.width, p.height]).collect(),
            scale: VIRTUAL_SCALE,
            has_outline: i.has_outline,
            version: i.version.clone(),
        }
    }
}

/// しおりの 1 項目（画面用）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutlineDto {
    /// 名前。
    pub label: String,
    /// 行き先のページ（0 始まり）。
    pub page: Option<usize>,
    /// 行き先の上端（点。ページの上から）。
    pub y: Option<f32>,
    /// 外部の URL（http・https・mailto だけ。ほかは落とす）。
    pub uri: Option<String>,
    /// 子。
    pub children: Vec<OutlineDto>,
}

fn outline_dto(e: &OutlineEntry) -> OutlineDto {
    OutlineDto {
        label: e.label.clone(),
        page: e.dest.map(|d| d.page),
        y: e.dest.and_then(|d| d.y),
        uri: e.uri.clone().filter(|u| crate::epub::is_safe_external(u)),
        children: e.children.iter().map(outline_dto).collect(),
    }
}

/// ページの中のリンク（画面用。矩形は点 `[x, y, 幅, 高さ]`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LinkDto {
    /// 押せる範囲。
    pub rect: [f32; 4],
    /// 本の中の行き先のページ。
    pub page: Option<usize>,
    /// 行き先の上端（点）。
    pub y: Option<f32>,
    /// 外部の URL（http・https・mailto だけ）。
    pub uri: Option<String>,
    /// 開かないリンク（別のファイル・プログラムの起動・http 等以外の URL）の説明。
    pub other: Option<String>,
}

/// 注釈（画面用）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnnotDto {
    /// 種類（`Text`・`Highlight`・`Square`・`FreeText` 等）。
    pub kind: String,
    /// 範囲（点）。
    pub rect: [f32; 4],
    /// 文字に付けた注釈の四辺形を囲む矩形。
    pub quads: Vec<[f32; 4]>,
    /// 内容。
    pub contents: Option<String>,
    /// 作者。
    pub author: Option<String>,
    /// 更新日時（`2026-12-09 08:30` の形。読めなければ元の文字列）。
    pub modified: Option<String>,
}

/// ページの中の押せるもの・見せるもの。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageInfoDto {
    /// ページ。
    pub page: usize,
    /// リンク。
    pub links: Vec<LinkDto>,
    /// 内容のある注釈（リンク・ポップアップ・フォームの部品・隠す指定のものは除く）。
    pub annots: Vec<AnnotDto>,
}

/// ページの文字（画面用。`rects` は文字ごとに `x, y, 幅, 高さ` の 4 つずつ。補った文字は 0）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageTextDto {
    /// ページ。
    pub page: usize,
    /// 文字（行の終わりは `\n`。縦書きは読む順）。
    pub text: String,
    /// 文字ごとの矩形（点）。
    pub rects: Vec<f32>,
}

/// 検索の 1 件（矩形は画面がページの文字から求める）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HitDto {
    /// ページ。
    pub page: usize,
    /// ページの文字の中の位置（文字の数）。
    pub start: usize,
    /// 長さ（文字の数）。
    pub len: usize,
    /// 前。
    pub before: String,
    /// 当たった所。
    pub matched: String,
    /// 後ろ。
    pub after: String,
}

/// 検索の結果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchDto {
    /// 当たり（ページの順）。
    pub hits: Vec<HitDto>,
    /// 上限で打ち切ったか。
    pub truncated: bool,
    /// 索引にあるページの数（先頭から）。
    pub indexed: usize,
    /// 全ページの数。
    pub total: usize,
    /// 索引を作り終えたか。
    pub done: bool,
    /// 探すのにかかった時間（ms）。
    pub search_ms: f64,
}

/// 選択範囲から作ったハイライトの範囲と抜き書き（S9 の下準備）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnchorDto {
    /// PLAN §4.3 の形（`{"kind":"pdf","page","start","end","rects"}`）。
    pub anchor: tv_core::record::HighlightAnchor,
    /// 抜き書き。
    pub text: String,
}

/// PDF の日付（`D:20261209083000+09'00'`）を読みやすい形にする（読めなければ元のまま）。
pub fn format_pdf_date(s: &str) -> String {
    let d = s.trim().trim_start_matches("D:");
    let digits: String = d.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() < 8 {
        return s.trim().to_string();
    }
    let part = |a: usize, b: usize| digits.get(a..b).unwrap_or("00");
    let mut out = format!("{}-{}-{}", part(0, 4), part(4, 6), part(6, 8));
    if digits.len() >= 12 {
        out.push_str(&format!(" {}:{}", part(8, 10), part(10, 12)));
    }
    out
}

// ---------------------------------------------------------------- 窓の本

/// 窓ごとの PDF。
pub struct PdfBook {
    /// 開いた PDF。
    pub doc: Arc<PdfDoc>,
    /// 描画（注釈の表示の切り替えに使う）。
    pub source: Arc<PdfSource>,
    outline: OnceLock<Vec<OutlineDto>>,
    labels: Mutex<Vec<Option<String>>>,
    labels_done: AtomicBool,
    labels_started: AtomicBool,
    index: Mutex<PdfTextIndex>,
    index_started: AtomicBool,
    index_done: AtomicBool,
    closed: AtomicBool,
}

impl std::fmt::Debug for PdfBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdfBook")
            .field("pages", &self.doc.page_count())
            .finish_non_exhaustive()
    }
}

/// 裏の処理の知らせ（進み具合: 済んだ数・全体の数）。
pub type Progress = Arc<dyn Fn(usize, usize) + Send + Sync>;

impl PdfBook {
    /// 作る。
    pub fn new(doc: Arc<PdfDoc>, source: Arc<PdfSource>) -> Self {
        Self {
            doc,
            source,
            outline: OnceLock::new(),
            labels: Mutex::new(Vec::new()),
            labels_done: AtomicBool::new(false),
            labels_started: AtomicBool::new(false),
            index: Mutex::new(PdfTextIndex::default()),
            index_started: AtomicBool::new(false),
            index_done: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }
    }

    /// 窓を閉じた（裏の処理を止める）。
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// しおり（R-036。一度読んだら覚える）。
    pub fn outline(&self) -> Result<Vec<OutlineDto>> {
        if let Some(o) = self.outline.get() {
            return Ok(o.clone());
        }
        let o: Vec<OutlineDto> = self.doc.outline()?.iter().map(outline_dto).collect();
        Ok(self.outline.get_or_init(|| o).clone())
    }

    /// ページのリンクと注釈（R-037・R-038）。
    pub fn page_info(&self, page: usize) -> Result<PageInfoDto> {
        let r = |x: &tv_pdf::RectF| [x.x, x.y, x.width, x.height];
        let links = self
            .doc
            .links(page)?
            .into_iter()
            .map(|l| {
                let mut d = LinkDto {
                    rect: r(&l.rect),
                    page: None,
                    y: None,
                    uri: None,
                    other: None,
                };
                match l.target {
                    LinkTarget::Dest(dest) => {
                        d.page = Some(dest.page);
                        d.y = dest.y;
                    }
                    LinkTarget::Uri(u) if crate::epub::is_safe_external(&u) => d.uri = Some(u),
                    LinkTarget::Uri(u) => d.other = Some(u),
                    LinkTarget::Other(_) => d.other = Some("unsupported".into()),
                }
                d
            })
            .collect();
        let annots = self
            .doc
            .annotations(page)?
            .into_iter()
            .filter(|a| {
                !a.hidden
                    && !matches!(a.kind.as_str(), "Link" | "Popup" | "Widget")
                    && (a.contents.is_some() || a.kind == "Text")
            })
            .map(|a| AnnotDto {
                kind: a.kind.clone(),
                rect: r(&a.rect),
                quads: a.quads.iter().map(r).collect(),
                contents: a.contents.clone(),
                author: a.author.clone(),
                modified: a.modified.as_deref().map(format_pdf_date),
            })
            .collect();
        Ok(PageInfoDto {
            page,
            links,
            annots,
        })
    }

    /// ページの文字と文字ごとの矩形（R-041。選択・コピー・辞書の下準備）。
    pub fn page_text(&self, page: usize) -> Result<PageTextDto> {
        let t = self.doc.page_text(page)?;
        let mut rects = Vec::with_capacity(t.chars.len() * 4);
        for c in &t.chars {
            if c.generated {
                rects.extend_from_slice(&[0.0; 4]);
            } else {
                rects.extend_from_slice(&[c.rect.x, c.rect.y, c.rect.width, c.rect.height]);
            }
        }
        Ok(PageTextDto {
            page,
            text: t.text,
            rects,
        })
    }

    /// 選択範囲（ページの文字の番号 `[start, end)`）から、ハイライトの範囲と抜き書きを作る（S9 の下準備）。
    pub fn anchor(&self, page: usize, start: usize, end: usize) -> Result<Option<AnchorDto>> {
        let t = self.doc.page_text(page)?;
        Ok(t.anchor(start, end).map(|anchor| AnchorDto {
            text: t.slice(start, end),
            anchor,
        }))
    }

    /// 分かっているページラベルと、全部読み終えたか（R-039）。
    pub fn labels(&self) -> (Vec<Option<String>>, bool) {
        (
            lock(&self.labels).clone(),
            self.labels_done.load(Ordering::Acquire),
        )
    }

    /// 全ページのラベルを少しずつ読む（このスレッドで。呼ぶ側が裏のスレッドで呼ぶ）。ラベルの無い PDF は
    /// 最初のページだけで分かる（`/PageLabels` があれば最初のページに必ずラベルが付く）。
    pub fn load_labels(&self) -> Result<()> {
        if self.labels_started.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let n = self.doc.page_count();
        let first = self.doc.page_labels_range(0, 1)?;
        if first.first().cloned().flatten().is_none() {
            *lock(&self.labels) = vec![None; n];
            self.labels_done.store(true, Ordering::Release);
            return Ok(());
        }
        let mut all = first;
        while all.len() < n {
            if self.is_closed() {
                return Err(Error::Cancelled);
            }
            let lo = all.len();
            let v = self.doc.page_labels_range(lo, (lo + LABEL_CHUNK).min(n))?;
            if v.is_empty() {
                break;
            }
            all.extend(v);
            *lock(&self.labels) = all.clone();
        }
        all.resize(n, None);
        *lock(&self.labels) = all;
        self.labels_done.store(true, Ordering::Release);
        Ok(())
    }

    /// 検索の索引を作り終えたか。
    pub fn index_done(&self) -> bool {
        self.index_done.load(Ordering::Acquire)
    }

    /// 索引にあるページの数。
    pub fn indexed(&self) -> usize {
        lock(&self.index).len()
    }

    /// 検索の索引を作り始める（裏のスレッド。2 回目からは何もしない）。ページごとに PDFium に頼むので、
    /// 途中に描画の依頼が入れる。`progress` は [`PROGRESS_EVERY`] ごとと終わりに呼ぶ。
    pub fn start_index(self: &Arc<Self>, progress: Progress) {
        if self.index_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("tv-pdf-index".into())
            .spawn(move || me.build_index(&progress));
    }

    /// 索引を作る（このスレッドで。テストと [`Self::start_index`] が呼ぶ）。
    pub fn build_index(&self, progress: &Progress) {
        let n = self.doc.page_count();
        let mut last = Instant::now();
        loop {
            let i = lock(&self.index).len();
            if i >= n || self.is_closed() {
                break;
            }
            // 読めないページは空にして進む（索引の位置をずらさない）
            let text = self.doc.page_plain_text(i).unwrap_or_default();
            lock(&self.index).push(text);
            if last.elapsed() >= PROGRESS_EVERY {
                last = Instant::now();
                progress(i + 1, n);
            }
        }
        if !self.is_closed() {
            self.index_done.store(true, Ordering::Release);
            progress(n, n);
        }
    }

    /// 探す（R-040）。索引を作っている途中なら、作れたページから当てる。
    pub fn search(&self, query: &str, max: usize) -> SearchDto {
        let t = Instant::now();
        let done = self.index_done();
        let idx = lock(&self.index);
        let max = max.clamp(1, MAX_HITS);
        let raw = idx.search(query, max + 1, 16);
        let truncated = raw.len() > max;
        let hits = raw
            .into_iter()
            .take(max)
            .map(|h| HitDto {
                page: h.page,
                start: h.char_offset,
                len: h.char_len,
                before: h.before,
                matched: h.matched,
                after: h.after,
            })
            .collect();
        SearchDto {
            hits,
            truncated,
            indexed: idx.len(),
            total: self.doc.page_count(),
            done,
            search_ms: t.elapsed().as_secs_f64() * 1000.0,
        }
    }
}

/// 窓の PDF を持つ（読書の窓の本の番号ごと）。
#[derive(Clone, Default)]
pub struct PdfService {
    books: Arc<Mutex<HashMap<u64, Arc<PdfBook>>>>,
}

impl std::fmt::Debug for PdfService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdfService").finish_non_exhaustive()
    }
}

impl PdfService {
    /// 窓の本の番号 `sid` に PDF を結び付ける。
    pub fn insert(&self, sid: u64, book: Arc<PdfBook>) {
        lock(&self.books).insert(sid, book);
    }

    /// 窓の PDF。
    pub fn get(&self, sid: u64) -> Option<Arc<PdfBook>> {
        lock(&self.books).get(&sid).cloned()
    }

    /// 窓を閉じた。
    pub fn close(&self, sid: u64) {
        if let Some(b) = lock(&self.books).remove(&sid) {
            b.close();
        }
    }

    /// 開いている数。
    pub fn len(&self) -> usize {
        lock(&self.books).len()
    }

    /// 1 つも開いていないか。
    pub fn is_empty(&self) -> bool {
        lock(&self.books).is_empty()
    }
}

//! 開いた PDF（[`PdfDoc`]）。どのスレッドからでも使える（`Send + Sync`）。PDFium の呼び出しは
//! 専用のスレッドで 1 つずつ行い、ここでは結果を待つだけ。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tv_core::crop::{CropOptions, Rect, detect_content};
use tv_core::storage::Storage;
use tv_core::textsearch::{CharOffsets, NormalizeOptions, NormalizedText, normalize_for_search};
use tv_core::{Error, Result};

use crate::engine::{PdfEngine, Source, engine};
use crate::ops;
use crate::types::{
    Annotation, ContentCrop, DocInfo, Link, OutlineEntry, PageSize, PageText, PdfSearchHit, RectF,
    RenderOptions, RenderedPage,
};

/// 開くときの設定。
#[derive(Debug, Clone, PartialEq)]
pub struct OpenOptions {
    /// パスワード（無ければ `None`）。
    pub password: Option<String>,
    /// ページ数の上限（既定 10 万）。
    pub max_pages: usize,
    /// 開く・しおり・文字の取り出し等で待つ時間の上限（既定 30 秒）。
    pub timeout: Duration,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            password: None,
            max_pages: 100_000,
            timeout: Duration::from_secs(30),
        }
    }
}

impl OpenOptions {
    /// パスワードを指定する。
    pub fn with_password(password: &str) -> Self {
        Self {
            password: Some(password.to_string()),
            ..Self::default()
        }
    }
}

/// 先頭（1 KiB 以内）に `%PDF-` があるか。
pub fn is_pdf(head: &[u8]) -> bool {
    let n = head.len().min(1024);
    head[..n].windows(5).any(|w| w == b"%PDF-")
}

/// ローカルのファイルが PDF か（先頭 1 KiB を読む）。
pub fn is_pdf_local(path: &Path) -> bool {
    let Ok(f) = File::open(path) else {
        return false;
    };
    let mut head = Vec::with_capacity(1024);
    if f.take(1024).read_to_end(&mut head).is_err() {
        return false;
    }
    is_pdf(&head)
}

/// 開いた PDF。捨てると PDFium の中の文書も閉じる。
pub struct PdfDoc {
    engine: &'static PdfEngine,
    id: u64,
    info: DocInfo,
    timeout: Duration,
    labels: OnceLock<Vec<Option<String>>>,
    label_cache: Mutex<BTreeMap<usize, Option<String>>>,
}

impl std::fmt::Debug for PdfDoc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdfDoc")
            .field("id", &self.id)
            .field("pages", &self.info.pages.len())
            .finish_non_exhaustive()
    }
}

impl Drop for PdfDoc {
    fn drop(&mut self) {
        self.engine.close(self.id);
    }
}

impl PdfDoc {
    fn open_source(source: Source, opts: &OpenOptions) -> Result<Self> {
        let engine = engine()?;
        let (id, info) =
            engine.open(source, opts.password.clone(), opts.max_pages, opts.timeout)?;
        Ok(Self {
            engine,
            id,
            info,
            timeout: opts.timeout,
            labels: OnceLock::new(),
            label_cache: Mutex::new(BTreeMap::new()),
        })
    }

    /// 保管場所から開く（範囲の読み出し。PDFium は要る所だけを読む）。読み取り専用（PLAN §4.1）。
    pub fn open(storage: &dyn Storage, path: &str, opts: &OpenOptions) -> Result<Self> {
        let r = storage.open(path)?;
        Self::open_source(Source::Reader(r), opts)
    }

    /// ローカルのファイルを読み取り専用で開く。
    pub fn open_local(path: &Path, opts: &OpenOptions) -> Result<Self> {
        let f = File::open(path)?;
        Self::open_source(Source::Reader(Box::new(BufReader::new(f))), opts)
    }

    /// バイト列から開く。
    pub fn from_bytes(bytes: Vec<u8>, opts: &OpenOptions) -> Result<Self> {
        Self::open_source(Source::Bytes(bytes), opts)
    }

    /// 文書の情報。
    pub fn info(&self) -> &DocInfo {
        &self.info
    }

    /// ページ数。
    pub fn page_count(&self) -> usize {
        self.info.pages.len()
    }

    /// ページの大きさ（点）。
    pub fn page_size(&self, i: usize) -> Result<PageSize> {
        self.info.pages.get(i).copied().ok_or(Error::OutOfRange {
            index: i,
            len: self.page_count(),
        })
    }

    fn call<T, F>(&self, timeout: Duration, what: &str, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: for<'a> FnOnce(&pdfium_render::prelude::PdfDocument<'a>) -> Result<T> + Send + 'static,
    {
        self.engine.call(self.id, timeout, what, f)
    }

    /// しおり（目次。R-036）。
    pub fn outline(&self) -> Result<Vec<OutlineEntry>> {
        self.call(self.timeout, "しおりを読む", ops::outline)
    }

    /// ページの中のリンク（R-038）。
    pub fn links(&self, i: usize) -> Result<Vec<Link>> {
        self.page_size(i)?;
        self.call(self.timeout, "リンクを読む", move |d| {
            ops::links(d, i)
        })
    }

    /// ページの注釈（R-037 の下準備）。
    pub fn annotations(&self, i: usize) -> Result<Vec<Annotation>> {
        self.page_size(i)?;
        self.call(self.timeout, "注釈を読む", move |d| {
            ops::annotations(d, i)
        })
    }

    /// 全ページのページラベル（R-039。ラベルの無いページは `None`）。全ページを読み込むので、大きな
    /// 本では時間がかかる（埋め込みなしの日本語のフォントの PDF で 1 ページ約 2.5 ms。PLAN §11.2）。
    /// 一度読んだら覚える。
    pub fn page_labels(&self) -> Result<&[Option<String>]> {
        if let Some(l) = self.labels.get() {
            return Ok(l);
        }
        let l = self.call(self.timeout, "ページラベルを読む", ops::page_labels)?;
        Ok(self.labels.get_or_init(|| l))
    }

    /// 1 ページのページラベル（無ければ `None`。画面では「ページ番号（ラベル）」に使う）。
    /// そのページだけを読み込み、覚える。
    pub fn page_label(&self, i: usize) -> Result<Option<String>> {
        self.page_size(i)?;
        if let Some(all) = self.labels.get() {
            return Ok(all.get(i).cloned().flatten());
        }
        if let Some(l) = self
            .label_cache
            .lock()
            .ok()
            .and_then(|c| c.get(&i).cloned())
        {
            return Ok(l);
        }
        let l = self.call(self.timeout, "ページラベルを読む", move |d| {
            ops::page_label(d, i)
        })?;
        if let Ok(mut c) = self.label_cache.lock() {
            c.insert(i, l.clone());
        }
        Ok(l)
    }

    /// ページの文字と文字ごとの矩形（選択・コピー・ハイライト・辞書の連携に使う）。
    pub fn page_text(&self, i: usize) -> Result<PageText> {
        self.page_size(i)?;
        self.call(self.timeout, "文字を読む", move |d| {
            ops::page_text(d, i)
        })
    }

    /// ページの文字だけ（[`PageText::text`] と同じ並び）。
    pub fn page_plain_text(&self, i: usize) -> Result<String> {
        self.page_size(i)?;
        self.call(self.timeout, "文字を読む", move |d| {
            ops::page_plain_text(d, i)
        })
    }

    /// 全ページの文字の索引（検索用。R-040）。ページごとに PDFium に依頼するので、途中に描画の依頼が
    /// 割り込める。正規化は呼んだスレッドで行う。
    pub fn text_index(&self) -> Result<PdfTextIndex> {
        let mut pages = Vec::with_capacity(self.page_count());
        let mut errors = Vec::new();
        for i in 0..self.page_count() {
            match self.page_plain_text(i) {
                Ok(t) => pages.push(t),
                Err(e) => {
                    errors.push((i, e.to_string()));
                    pages.push(String::new());
                }
            }
        }
        Ok(PdfTextIndex::new(pages, errors))
    }

    /// 探して、当たった所の矩形も付ける（当たりのあるページだけ文字の矩形を読む）。
    pub fn search(
        &self,
        index: &PdfTextIndex,
        query: &str,
        max_hits: usize,
        context: usize,
    ) -> Result<Vec<PdfSearchHit>> {
        let mut hits = index.search(query, max_hits, context);
        let mut by_page: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (k, h) in hits.iter().enumerate() {
            by_page.entry(h.page).or_default().push(k);
        }
        for (page, ks) in by_page {
            let t = self.page_text(page)?;
            for k in ks {
                let h = &mut hits[k];
                h.rects = t.rects_for(h.char_offset, h.char_offset + h.char_len);
            }
        }
        Ok(hits)
    }

    /// ページを描く（R-035）。大きさは `opts` の幅・高さに収める（両方無ければ 72 dpi）。
    /// `opts.crop` があれば余白を検出して切り抜き、切り抜いた後が指定の大きさになるように描く（R-043）。
    pub fn render(&self, i: usize, opts: &RenderOptions) -> Result<RenderedPage> {
        let page = self.page_size(i)?;
        if !(page.width > 0.0
            && page.height > 0.0
            && page.width.is_finite()
            && page.height.is_finite())
        {
            return Err(Error::Corrupt(format!(
                "ページの大きさが不正: {}×{}",
                page.width, page.height
            )));
        }
        if let Some(copts) = &opts.crop
            && let Some(content) = self.detect(i, page, opts, copts)?
        {
            let scale = fit_scale(content.width, content.height, opts.width, opts.height);
            let (w, h) = scaled(page, scale);
            let sx = w as f32 / page.width;
            let sy = h as f32 / page.height;
            let x0 = ((content.x * sx).floor().max(0.0) as u32).min(w.saturating_sub(1));
            let y0 = ((content.y * sy).floor().max(0.0) as u32).min(h.saturating_sub(1));
            let x1 = ((content.right() * sx).ceil() as u32).clamp(x0 + 1, w);
            let y1 = ((content.bottom() * sy).ceil() as u32).clamp(y0 + 1, h);
            let px = Rect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            };
            // 描くのは切り抜く範囲だけ（ページ全体の大きさの画素は持たない）
            check_pixels(px.width, px.height, opts.max_pixels)?;
            let image = self.render_raw(i, w, h, Some(px), opts)?;
            return Ok(RenderedPage {
                image,
                scale,
                page_size: page,
                crop: Some(ContentCrop {
                    rect: content,
                    pixels: px,
                }),
            });
        }
        let scale = fit_scale(page.width, page.height, opts.width, opts.height);
        let (w, h) = scaled(page, scale);
        check_pixels(w, h, opts.max_pixels)?;
        let image = self.render_raw(i, w, h, None, opts)?;
        Ok(RenderedPage {
            image,
            scale,
            page_size: page,
            crop: None,
        })
    }

    /// ページ全体を `full_w`×`full_h` 画素で描いたときの `region`（画素）だけを描く（S8。余白を除いた表示・
    /// 拡大した一部だけの描画）。画素数の上限は範囲の大きさで確かめる。
    pub fn render_region(
        &self,
        i: usize,
        full_w: u32,
        full_h: u32,
        region: Rect,
        opts: &RenderOptions,
    ) -> Result<tv_core::img::DecodedImage> {
        self.page_size(i)?;
        let x1 = region.x.saturating_add(region.width).min(full_w);
        let y1 = region.y.saturating_add(region.height).min(full_h);
        if full_w == 0 || full_h == 0 || x1 <= region.x || y1 <= region.y {
            return Err(Error::Corrupt(format!(
                "描く範囲が不正: {region:?}（全体 {full_w}×{full_h}）"
            )));
        }
        let r = Rect {
            x: region.x,
            y: region.y,
            width: x1 - region.x,
            height: y1 - region.y,
        };
        check_pixels(r.width, r.height, opts.max_pixels)?;
        self.render_raw(i, full_w, full_h, Some(r), opts)
    }

    /// `lo..hi` のページのラベル（S8。全ページを 1 回の依頼で読むと PDFium のスレッドを長く塞ぐので、
    /// 画面は少しずつ読む）。範囲の外は切り詰める。
    pub fn page_labels_range(&self, lo: usize, hi: usize) -> Result<Vec<Option<String>>> {
        let n = self.page_count();
        let (lo, hi) = (lo.min(n), hi.min(n));
        if lo >= hi {
            return Ok(Vec::new());
        }
        let v = self.call(self.timeout, "ページラベルを読む", move |d| {
            ops::page_labels_range(d, lo, hi)
        })?;
        if let Ok(mut c) = self.label_cache.lock() {
            for (k, l) in v.iter().enumerate() {
                c.insert(lo + k, l.clone());
            }
        }
        Ok(v)
    }

    /// 余白を検出し、中身の範囲（ページの点）を返す（無ければ `None`）。
    pub fn content_rect(&self, i: usize, crop: &CropOptions) -> Result<Option<RectF>> {
        let page = self.page_size(i)?;
        let opts = RenderOptions::default();
        self.detect(i, page, &opts, crop)
    }

    /// 検出用に長い辺 1024 画素で描き、中身の範囲を点で返す。検出の誤差で文字を削らないよう、
    /// 検出した矩形を 1 画素ずつ外へ広げる。
    fn detect(
        &self,
        i: usize,
        page: PageSize,
        opts: &RenderOptions,
        crop: &CropOptions,
    ) -> Result<Option<RectF>> {
        const DETECT_LONG_SIDE: f32 = 1024.0;
        let s = DETECT_LONG_SIDE / page.width.max(page.height);
        let (w, h) = scaled(page, s);
        let small = self.render_raw(i, w, h, None, opts)?;
        let Some(r) = detect_content(&small.rgba, small.width, small.height, crop) else {
            return Ok(None);
        };
        let x0 = r.x.saturating_sub(1);
        let y0 = r.y.saturating_sub(1);
        let x1 = (r.x + r.width + 1).min(small.width);
        let y1 = (r.y + r.height + 1).min(small.height);
        let sx = small.width as f32 / page.width;
        let sy = small.height as f32 / page.height;
        let rect = RectF {
            x: x0 as f32 / sx,
            y: y0 as f32 / sy,
            width: (x1 - x0) as f32 / sx,
            height: (y1 - y0) as f32 / sy,
        };
        Ok(Some(rect))
    }

    fn render_raw(
        &self,
        i: usize,
        w: u32,
        h: u32,
        region: Option<Rect>,
        opts: &RenderOptions,
    ) -> Result<tv_core::img::DecodedImage> {
        let annotations = opts.annotations;
        self.call(opts.timeout, "ページを描く", move |d| {
            ops::render(d, i, w, h, region, annotations)
        })
    }
}

fn fit_scale(pw: f32, ph: f32, w: Option<u32>, h: Option<u32>) -> f32 {
    match (w, h) {
        (Some(w), Some(h)) => (w as f32 / pw).min(h as f32 / ph),
        (Some(w), None) => w as f32 / pw,
        (None, Some(h)) => h as f32 / ph,
        (None, None) => 1.0,
    }
}

fn scaled(page: PageSize, scale: f32) -> (u32, u32) {
    let f = |v: f32| (v * scale).round().clamp(1.0, u32::MAX as f32) as u32;
    (f(page.width), f(page.height))
}

fn check_pixels(w: u32, h: u32, max: u64) -> Result<()> {
    let n = w as u64 * h as u64;
    if n > max {
        return Err(Error::Limit(format!(
            "描画の画素数 {w}×{h} が上限 {max} を超えた"
        )));
    }
    Ok(())
}

/// PDF の文字の索引（メモリにだけ置き、ディスクには書かない）。
#[derive(Debug, Clone, Default)]
pub struct PdfTextIndex {
    /// ページごとの文字（[`PdfDoc::page_plain_text`] と同じ）。
    pub pages: Vec<String>,
    /// 読めなかったページ（ページと理由）。
    pub errors: Vec<(usize, String)>,
    norm: Vec<NormalizedText>,
}

impl PdfTextIndex {
    /// ページごとの文字から作る（行の折り返しを詰めて正規化する）。
    pub fn new(pages: Vec<String>, errors: Vec<(usize, String)>) -> Self {
        let opts = NormalizeOptions {
            fold_line_breaks: true,
        };
        let norm = pages
            .iter()
            .map(|t| NormalizedText::with_options(t, opts))
            .collect();
        Self {
            pages,
            errors,
            norm,
        }
    }

    /// 次のページの文字を足す（S8。索引を裏で少しずつ作り、作れたページから探せるように）。
    pub fn push(&mut self, text: String) {
        self.norm.push(NormalizedText::with_options(
            &text,
            NormalizeOptions {
                fold_line_breaks: true,
            },
        ));
        self.pages.push(text);
    }

    /// 索引にあるページの数（先頭から）。
    pub fn len(&self) -> usize {
        self.pages.len()
    }

    /// 1 ページも無いか。
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// 全体の文字の数。
    pub fn char_len(&self) -> usize {
        self.pages.iter().map(|p| p.chars().count()).sum()
    }

    /// 探す（矩形は付けない。付けるなら [`PdfDoc::search`]）。NFKC・大文字小文字を同一視する。
    pub fn search(&self, query: &str, max_hits: usize, context: usize) -> Vec<PdfSearchHit> {
        let q = normalize_for_search(query.trim());
        let mut hits = Vec::new();
        if q.is_empty() {
            return hits;
        }
        for (page, (text, nt)) in self.pages.iter().zip(&self.norm).enumerate() {
            if hits.len() >= max_hits {
                break;
            }
            let found = nt.find(&q, max_hits - hits.len());
            if found.is_empty() {
                continue;
            }
            let offs = CharOffsets::new(text);
            for (s, e) in found {
                let (before, matched, after) = offs.snippet(s, e, context);
                hits.push(PdfSearchHit {
                    page,
                    char_offset: s,
                    char_len: e - s,
                    before,
                    matched,
                    after,
                    rects: Vec::new(),
                });
            }
        }
        hits
    }
}

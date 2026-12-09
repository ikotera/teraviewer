//! EPUB の読書の窓の Rust 側（S7。R-004・R-014〜R-027）。Tauri に依存しない。
//!
//! - 本を開くと [`EpubSession`]（窓ごと）を作り、画面に渡す情報（[`EpubBoot`]: spine・目次・ページ番号の一覧・
//!   書字方向・固定レイアウトの見開き・表示設定・読書位置）を作る。ページ割り・描画は画面（ui/epub.js）が行う。
//! - 本の資源はカスタム URL スキーム `tvbook://localhost/<窓の番号>/<本の中のパス>` で返す（PLAN §5）。
//!   その本の中のパスだけを返し（`..` で外へは出られない。tv-core の `resource_for_url_path`）、本の文書を直に
//!   開かれたときのために CSP（`tv_core::epub::CONTENT_SECURITY_POLICY`。スクリプトを止め、外部の資源を読まない）を付ける。
//!   要求は列に積むだけ（UI のスレッドで呼ばれる）で、裏のスレッド 2 本が答える。
//! - 検索（R-026）の索引は最初の検索のときに作って窓ごとに持つ（S2 の `TextIndex`。100 万字で約 29 MB）。

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use tv_core::bookid::BookId;
use tv_core::epub::lang::{LangGroup, LangSource};
use tv_core::epub::opf::{Layout, PageSpread, Spread};
use tv_core::epub::{Epub, PageProgression, TextIndex, TocEntry, WritingMode};
use tv_core::record::{BookSettings, PageLayout, ReadingDirection, TextPrefs, WritingModeOverride};
use tv_core::{Error, Result};

/// 検索の結果の上限（件）。
pub const MAX_HITS: usize = 500;
/// 検索の前後の文字数。
pub const CONTEXT_CHARS: usize = 16;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 窓ごとの EPUB。
pub struct EpubSession {
    /// 窓の番号（URL に入る）。
    pub id: u64,
    /// ライブラリの行。
    pub row: i64,
    /// 書籍 ID。
    pub book_id: BookId,
    /// 開いた本。
    pub epub: Arc<Epub>,
    /// 本ごとの表示設定（書字方向の上書き・開き・並べ方）。
    pub settings: Mutex<BookSettings>,
    /// spine の項目の大きさ（進み具合の重み）。
    pub sizes: Vec<u64>,
    /// 本の言語の組（S8a。R-054。表示の設定の既定を選ぶ）。
    pub lang: LangGroup,
    /// 言語の組をどこから決めたか。
    pub lang_source: LangSource,
    index: Mutex<Option<Arc<TextIndex>>>,
    closed: AtomicBool,
}

impl std::fmt::Debug for EpubSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EpubSession")
            .field("id", &self.id)
            .field("row", &self.row)
            .finish_non_exhaustive()
    }
}

/// 既定を当てた表示設定。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EpubSettings {
    /// 並べ方（`None` は自動: 窓が横長なら見開き）。
    pub layout: Option<PageLayout>,
    /// 開きの向き（実際に使うもの）。
    pub direction: ReadingDirection,
    /// 開きを利用者が決めたか（`false` なら本の指定・書字方向から）。
    pub direction_set: bool,
    /// 書字方向（実際に使うもの）: `vertical`・`horizontal`。
    pub writing_mode: &'static str,
    /// 書字方向の上書き（`None` は本の指定）。
    pub writing_override: Option<WritingModeOverride>,
    /// 本の書字方向（S2 の推定）: `vertical`・`horizontal`（S8a: 縦横の切替のアイコンが、上書きを本の指定に
    /// 戻すかを決める）。
    pub book_writing_mode: &'static str,
    /// この本だけの文字の設定（S8a。R-054。無い項目は言語ごとの既定・アプリの既定）。
    pub text: Option<TextPrefs>,
    /// 本の言語の組: `ja`・`en`（英語とその他の言語）。
    pub lang: &'static str,
}

impl EpubSession {
    /// 本の書字方向（S2 の推定）。
    pub fn book_vertical(&self) -> bool {
        self.epub.direction().writing_mode.is_vertical()
    }

    /// 本の開き（S2 の推定）。
    pub fn book_direction(&self) -> ReadingDirection {
        match self.epub.direction().progression {
            PageProgression::Rtl => ReadingDirection::Rtl,
            PageProgression::Ltr => ReadingDirection::Ltr,
        }
    }

    /// 表示設定（既定を当てたもの）。開きは、利用者の指定 → 書字方向を上書きしたならその向き
    /// （縦書き → 右開き、横書き → 左開き）→ 本の指定の順。
    pub fn effective(&self) -> EpubSettings {
        let s = lock(&self.settings);
        let vertical = match s.writing_mode {
            Some(WritingModeOverride::Vertical) => true,
            Some(WritingModeOverride::Horizontal) => false,
            None => self.book_vertical(),
        };
        let direction = match (s.direction, s.writing_mode) {
            (Some(d), _) => d,
            (None, Some(WritingModeOverride::Vertical)) => ReadingDirection::Rtl,
            (None, Some(WritingModeOverride::Horizontal)) => ReadingDirection::Ltr,
            (None, None) => self.book_direction(),
        };
        EpubSettings {
            layout: s.layout,
            direction,
            direction_set: s.direction.is_some(),
            writing_mode: if vertical { "vertical" } else { "horizontal" },
            writing_override: s.writing_mode,
            book_writing_mode: if self.book_vertical() {
                "vertical"
            } else {
                "horizontal"
            },
            text: s.text.clone(),
            lang: self.lang.key(),
        }
    }

    /// 検索の索引（無ければ作る。最初の検索のときだけ時間がかかる）。
    pub fn index(&self) -> Arc<TextIndex> {
        let mut g = lock(&self.index);
        if let Some(i) = g.as_ref() {
            return Arc::clone(i);
        }
        let i = Arc::new(self.epub.text_index());
        *g = Some(Arc::clone(&i));
        i
    }

    /// 索引を作ったか。
    pub fn has_index(&self) -> bool {
        lock(&self.index).is_some()
    }

    /// 窓を閉じた。
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        *lock(&self.index) = None;
    }
}

// ---------------------------------------------------------------- 画面に渡す形

/// spine の 1 項目。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpineDto {
    /// 本の根からのパス（無ければ空。表示できない項目）。
    pub path: String,
    /// manifest の id。
    pub idref: String,
    /// 本文の流れに入るか。
    pub linear: bool,
    /// 見開きの中の位置: `left`・`right`・`center`・`auto`。
    pub spread: &'static str,
    /// 固定レイアウトのページか。
    pub fixed: bool,
    /// 大きさ（バイト。進み具合の重み）。
    pub size: u64,
    /// XHTML・HTML の文書か（画像・SVG 等を直に spine に入れた本もある）。
    pub html: bool,
    /// MIME 型。
    pub media_type: String,
}

/// 目次・ページ番号の一覧の 1 項目。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NavDto {
    /// 名前。
    pub label: String,
    /// 行き先の spine の位置（本の外・見出しだけなら無し）。
    pub spine: Option<usize>,
    /// 行き先の断片（`#` の後ろ）。
    pub frag: Option<String>,
    /// 外部の URL（`http:` 等）。
    pub external: Option<String>,
    /// 子。
    pub children: Vec<NavDto>,
}

fn nav_dto(e: &TocEntry) -> NavDto {
    let external = e
        .href
        .as_ref()
        .filter(|h| e.target.is_none() && h.contains(':'))
        .cloned();
    NavDto {
        label: e.label.clone(),
        spine: e.target.as_ref().and_then(|t| t.spine_index),
        frag: e.target.as_ref().and_then(|t| t.fragment.clone()),
        external,
        children: e.children.iter().map(nav_dto).collect(),
    }
}

/// 読書位置（CFI と章と章の中の進み具合）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EpubStart {
    /// EPUB CFI。
    pub cfi: String,
    /// 章（spine の位置）。
    pub chapter: u32,
    /// 章の中の進み具合（0〜1）。
    pub chapter_progress: Option<f64>,
}

/// 画面に渡す本の情報（`window.__TV__.extra.epub`）。
#[derive(Debug, Clone, Serialize)]
pub struct EpubBoot {
    /// 窓の番号（URL に入る）。
    pub sid: u64,
    /// 言語（最初のもの）。
    pub language: Option<String>,
    /// EPUB の版。
    pub version: String,
    /// spine。
    pub spine: Vec<SpineDto>,
    /// 目次。
    pub toc: Vec<NavDto>,
    /// ページ番号の一覧（page-list。無ければ空）。
    pub page_list: Vec<NavDto>,
    /// 本の書字方向（S2 の推定）: `vertical`・`horizontal`。
    pub book_writing_mode: &'static str,
    /// 本の言語の組の手掛かり（S8a）: `opf`・`text`・`default`。言語の組そのものは `settings.lang`。
    pub lang_source: &'static str,
    /// 書字方向の手掛かり（`css`・`opf`・`language`・`default`）。
    pub writing_mode_source: &'static str,
    /// 本の開き（S2 の推定）: `rtl`・`ltr`。
    pub book_direction: &'static str,
    /// 固定レイアウトの本か。
    pub fixed_layout: bool,
    /// 本全体の見開きの指定: `auto`・`none`・`landscape`・`both`。
    pub rendition_spread: &'static str,
    /// 固定レイアウトの見開きの組み合わせ（右開き・左開きの順、見開きにするとき）。
    pub fixed_spreads_rtl: Vec<Vec<usize>>,
    /// 同上（左開き）。
    pub fixed_spreads_ltr: Vec<Vec<usize>>,
    /// 縦書き・横書きに上書きする CSS（S2 の `override_css`）。
    pub override_vertical: String,
    /// 同上（横書き）。
    pub override_horizontal: String,
    /// 表示設定。
    pub settings: EpubSettings,
    /// 読書位置（無ければ最初から）。
    pub start: Option<EpubStart>,
    /// 開いたときに受け入れた不具合。
    pub warnings: Vec<String>,
}

fn spread_name(s: PageSpread) -> &'static str {
    match s {
        PageSpread::Auto => "auto",
        PageSpread::Left => "left",
        PageSpread::Right => "right",
        PageSpread::Center => "center",
    }
}

/// 画面に渡す本の情報を作る。
pub fn boot(sess: &EpubSession, start: Option<EpubStart>) -> EpubBoot {
    let e = &sess.epub;
    let fixed_book = e.rendition().layout == Layout::PrePaginated;
    let spine: Vec<SpineDto> = e
        .spine()
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let m = &e.manifest()[s.manifest_index];
            SpineDto {
                path: s.path.clone().unwrap_or_default(),
                idref: s.idref.clone(),
                linear: s.linear,
                spread: spread_name(s.page_spread),
                fixed: match s.layout {
                    Some(l) => l == Layout::PrePaginated,
                    None => fixed_book,
                },
                size: sess.sizes.get(i).copied().unwrap_or(0),
                html: m.is_html(),
                media_type: m.media_type.clone(),
            }
        })
        .collect();
    let sides: Vec<PageSpread> = e.spine().iter().map(|s| s.page_spread).collect();
    let d = e.direction();
    EpubBoot {
        sid: sess.id,
        language: e.metadata().languages.first().cloned(),
        version: e.version().to_string(),
        spine,
        toc: e.navigation().toc.iter().map(nav_dto).collect(),
        page_list: e.navigation().page_list.iter().map(nav_dto).collect(),
        book_writing_mode: if d.writing_mode.is_vertical() {
            "vertical"
        } else {
            "horizontal"
        },
        writing_mode_source: d.writing_mode_source.name(),
        lang_source: sess.lang_source.name(),
        book_direction: match d.progression {
            PageProgression::Rtl => "rtl",
            PageProgression::Ltr => "ltr",
        },
        fixed_layout: e.is_fixed_layout(),
        rendition_spread: match e.rendition().spread {
            Spread::Auto => "auto",
            Spread::None => "none",
            Spread::Landscape => "landscape",
            Spread::Portrait | Spread::Both => "both",
        },
        fixed_spreads_rtl: tv_core::epub::spread::fixed_spreads(&sides, PageProgression::Rtl, true),
        fixed_spreads_ltr: tv_core::epub::spread::fixed_spreads(&sides, PageProgression::Ltr, true),
        override_vertical: tv_core::epub::direction::override_css(WritingMode::VerticalRl),
        override_horizontal: tv_core::epub::direction::override_css(WritingMode::HorizontalTb),
        settings: sess.effective(),
        start,
        warnings: e.warnings().to_vec(),
    }
}

/// 検索の 1 件（画面に渡す形。位置は Unicode のスカラー値の数。UTF-16 への変換は画面が行う）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HitDto {
    /// spine の位置。
    pub spine: usize,
    /// 章の文字列の中の位置。
    pub offset: usize,
    /// 当たった部分の長さ。
    pub len: usize,
    /// 前。
    pub before: String,
    /// 当たった部分（元の文字）。
    pub matched: String,
    /// 後ろ。
    pub after: String,
    /// 含むブロックの道筋（`<html>` からの CFI の偶数の番号）。
    pub steps: Vec<u32>,
    /// 含むブロックの始まりの位置。
    pub block_offset: usize,
}

/// 検索の結果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchResult {
    /// 当たり（上限まで）。
    pub hits: Vec<HitDto>,
    /// 上限で打ち切ったか。
    pub truncated: bool,
    /// 索引を作った時間（ms。今回作ったときだけ）。
    pub index_ms: Option<f64>,
    /// 探した時間（ms）。
    pub search_ms: f64,
}

/// 探す。
pub fn search(sess: &EpubSession, query: &str, max: usize) -> SearchResult {
    let max = max.clamp(1, MAX_HITS);
    let t = std::time::Instant::now();
    let had = sess.has_index();
    let idx = sess.index();
    let index_ms = (!had).then(|| t.elapsed().as_secs_f64() * 1000.0);
    let t = std::time::Instant::now();
    let raw = idx.search(query, max + 1, CONTEXT_CHARS);
    let truncated = raw.len() > max;
    let hits = raw
        .into_iter()
        .take(max)
        .map(|h| HitDto {
            spine: h.spine_index,
            offset: h.char_offset,
            len: h.char_len,
            before: h.before,
            matched: h.matched,
            after: h.after,
            steps: h
                .anchor
                .as_ref()
                .map(|a| a.steps.clone())
                .unwrap_or_default(),
            block_offset: h.anchor.as_ref().map_or(0, |a| a.char_offset),
        })
        .collect();
    SearchResult {
        hits,
        truncated,
        index_ms,
        search_ms: t.elapsed().as_secs_f64() * 1000.0,
    }
}

/// 画面が変えた本ごとの表示設定（変えた項目だけ。`"auto"` は本の指定・自動に戻す）。
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct EpubSettingsPatch {
    /// `single`・`spread`・`continuous`・`auto`。
    pub layout: Option<String>,
    /// `rtl`・`ltr`・`auto`。
    pub direction: Option<String>,
    /// `vertical`・`horizontal`・`auto`。
    pub writing_mode: Option<String>,
    /// この本だけの文字の設定（S8a。`Some` の項目だけを上書きする）。
    pub text: Option<TextPrefs>,
    /// この本だけの文字の設定を消す（言語ごとの既定に戻す。`text` より先に当てる）。
    pub text_reset: bool,
}

/// 設定に変更を当てる（知らない値は `Corrupt`）。
pub fn apply_patch(s: &mut BookSettings, p: &EpubSettingsPatch) -> Result<()> {
    if let Some(l) = &p.layout {
        s.layout = match l.as_str() {
            "single" => Some(PageLayout::Single),
            "spread" => Some(PageLayout::Spread),
            "continuous" => Some(PageLayout::Continuous),
            "auto" => None,
            _ => return Err(Error::Corrupt(format!("Unknown page layout: {l}"))),
        };
    }
    if let Some(d) = &p.direction {
        s.direction = match d.as_str() {
            "rtl" => Some(ReadingDirection::Rtl),
            "ltr" => Some(ReadingDirection::Ltr),
            "auto" => None,
            _ => return Err(Error::Corrupt(format!("Unknown page direction: {d}"))),
        };
    }
    if let Some(w) = &p.writing_mode {
        s.writing_mode = match w.as_str() {
            "vertical" => Some(WritingModeOverride::Vertical),
            "horizontal" => Some(WritingModeOverride::Horizontal),
            "auto" => None,
            _ => return Err(Error::Corrupt(format!("Unknown writing mode: {w}"))),
        };
    }
    if p.text_reset {
        s.text = None;
    }
    if let Some(t) = &p.text {
        t.validate()?;
        let merged = s.text.clone().unwrap_or_default().merged(t);
        s.text = (!merged.is_empty()).then_some(merged);
    }
    Ok(())
}

/// 外部のリンクとして開いてよい URL か（`http:`・`https:`・`mailto:` だけ。R-021）。
pub fn is_safe_external(url: &str) -> bool {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:"))
        && u.len() <= 4096
        && !u.chars().any(|c| c.is_control() || c.is_whitespace())
}

// ---------------------------------------------------------------- 資源の URL スキーム

/// 資源の要求への答え。
#[derive(Debug)]
pub enum BookResponse {
    /// 資源（MIME と中身）。
    Ok {
        /// MIME。
        mime: String,
        /// 中身。
        body: Vec<u8>,
    },
    /// 窓・資源が無い（404）。
    NotFound,
    /// 形が違う・本の外（400）。
    BadRequest,
    /// 読めない（500）。
    Failed(String),
}

impl BookResponse {
    /// HTTP の状態の番号。
    pub fn status(&self) -> u16 {
        match self {
            BookResponse::Ok { .. } => 200,
            BookResponse::NotFound => 404,
            BookResponse::BadRequest => 400,
            BookResponse::Failed(_) => 500,
        }
    }
}

/// 答えを返す関数。
pub type Responder = Box<dyn FnOnce(BookResponse) + Send + 'static>;

/// URL のパス（`/<窓の番号>/<本の中のパス>`）を読む。
pub fn parse_path(path: &str) -> Option<(u64, &str)> {
    let rest = path.strip_prefix('/')?;
    let (sid, p) = rest.split_once('/')?;
    let sid: u64 = sid.parse().ok()?;
    (!p.is_empty()).then_some((sid, p))
}

struct Inner {
    sessions: Mutex<HashMap<u64, Arc<EpubSession>>>,
    queue: Mutex<VecDeque<(String, Responder)>>,
    cv: Condvar,
    started: Mutex<bool>,
    next_id: AtomicU64,
}

/// EPUB の窓の本を持ち、資源の要求に答える仕組み。
#[derive(Clone)]
pub struct EpubService {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for EpubService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EpubService").finish_non_exhaustive()
    }
}

impl Default for EpubService {
    fn default() -> Self {
        Self::new()
    }
}

/// 資源を返すスレッドの数。
pub const WORKERS: usize = 2;

impl EpubService {
    /// 作る（スレッドは最初の要求で立てる）。
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                sessions: Mutex::new(HashMap::new()),
                queue: Mutex::new(VecDeque::new()),
                cv: Condvar::new(),
                started: Mutex::new(false),
                // 画像の本の窓の番号（reader.rs）と URL のスキームが違うので重なってもよいが、確認しやすいよう離す
                next_id: AtomicU64::new(1001),
            }),
        }
    }

    /// 本を開いて窓の本を作る。
    pub fn open_session(
        &self,
        row: i64,
        book_id: BookId,
        epub: Arc<Epub>,
        settings: BookSettings,
    ) -> Arc<EpubSession> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let sizes = epub.spine_sizes();
        let (lang, lang_source) = epub.language_group();
        let s = Arc::new(EpubSession {
            id,
            row,
            book_id,
            epub,
            settings: Mutex::new(settings),
            sizes,
            lang,
            lang_source,
            index: Mutex::new(None),
            closed: AtomicBool::new(false),
        });
        lock(&self.inner.sessions).insert(id, Arc::clone(&s));
        s
    }

    /// 窓の本。
    pub fn session(&self, id: u64) -> Option<Arc<EpubSession>> {
        lock(&self.inner.sessions).get(&id).cloned()
    }

    /// ライブラリの行から窓の本。
    pub fn session_by_row(&self, row: i64) -> Option<Arc<EpubSession>> {
        lock(&self.inner.sessions)
            .values()
            .find(|s| s.row == row)
            .cloned()
    }

    /// 窓を閉じた（本と索引を手放す）。
    pub fn close_session(&self, id: u64) {
        if let Some(s) = lock(&self.inner.sessions).remove(&id) {
            s.close();
        }
    }

    /// 開いている窓の数。
    pub fn session_count(&self) -> usize {
        lock(&self.inner.sessions).len()
    }

    /// 要求を列に積む（すぐ戻る）。
    pub fn request(&self, path: &str, respond: Responder) {
        self.ensure_workers();
        lock(&self.inner.queue).push_back((path.to_string(), respond));
        self.inner.cv.notify_one();
    }

    /// このスレッドで答える（テスト用・列を通さない）。
    pub fn answer_now(&self, path: &str) -> BookResponse {
        answer(&self.inner, path)
    }

    fn ensure_workers(&self) {
        let mut started = lock(&self.inner.started);
        if *started {
            return;
        }
        *started = true;
        for i in 0..WORKERS {
            let inner = Arc::clone(&self.inner);
            let _ = std::thread::Builder::new()
                .name(format!("tv-book-{i}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let mut q = lock(&inner.queue);
                            loop {
                                if let Some(j) = q.pop_front() {
                                    break j;
                                }
                                q = inner.cv.wait(q).unwrap_or_else(PoisonError::into_inner);
                            }
                        };
                        let r = answer(&inner, &job.0);
                        (job.1)(r);
                    }
                });
        }
    }
}

fn answer(inner: &Inner, path: &str) -> BookResponse {
    let Some((sid, rest)) = parse_path(path) else {
        return BookResponse::BadRequest;
    };
    let Some(sess) = lock(&inner.sessions).get(&sid).cloned() else {
        return BookResponse::NotFound;
    };
    if sess.closed.load(Ordering::Acquire) {
        return BookResponse::NotFound;
    }
    match sess.epub.resource_for_url_path(&format!("/{rest}")) {
        Ok(r) => BookResponse::Ok {
            mime: r.mime,
            body: r.data,
        },
        Err(Error::NotFound(_)) => BookResponse::NotFound,
        Err(Error::InvalidPath(_)) => BookResponse::BadRequest,
        Err(e) => BookResponse::Failed(e.to_string()),
    }
}

/// 本を開く（EPUB）。
pub fn open_epub(path: &std::path::Path) -> Result<Arc<Epub>> {
    Ok(Arc::new(Epub::open_local(path)?))
}

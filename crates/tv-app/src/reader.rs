//! 読書の窓の Rust 側（S6。画像の本。R-004・R-030・R-031・R-034）。Tauri に依存しない。
//!
//! - 本を開くと [`Session`]（窓ごと）を作る。ページの画像は「ページの画像を返すもの」
//!   （[`tv_core::pages::PageSource`]）から受け取る。画像の本は [`tv_core::pages::ImageSource`]（HEIC は tv-mac）。
//!   PDF は tv-pdf の描画（`crate::pdf::PdfSource`。S8）。
//! - ページの寸法は裏のスレッドで全ページを読み（復号しない）、終わったら画面に知らせる。開いた直後は
//!   最初に出すページの近くだけを先に読む（最初のページを待たせない）。
//! - 画面は URL スキーム `tvpage://localhost/<窓の番号>/<ページ>?w=&h=&crop=&fmt=&pri=&cur=&lo=&hi=&seq=` で
//!   ページの画像を取る（[`PageRequest`]）。要求は列に積むだけ（UI のスレッドで呼ばれる）で、裏のスレッド 2 本が
//!   「今のページに近い順」（先を前より優先）に描いて返す。今の範囲（画面が最後に知らせた `lo..=hi`）から外れた
//!   古い要求は描かずに 409 で返す（キーの連打で、最後の要求を先に描く）。サムネイルは本のページが無いときだけ描く。
//! - 描いた画像は持たない（画面が ImageBitmap として持つ）。Rust が覚えるのは寸法と余白の範囲だけ。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

use serde::Serialize;
use tv_core::adjust::ImageAdjust;
use tv_core::bookid::BookId;
use tv_core::pages::{
    CropMemo, ImageSource, PageSource, PlatformDecoder, SharedSource, WireFormat, encode_wire,
    render_page,
};
use tv_core::record::{BookSettings, PageLayout, ReadingDirection};
use tv_core::view::{self, Arrow, PageDims, PrefetchRange, SpreadOptions};
use tv_core::{Error, Result};

/// 裏で描くスレッドの数の既定（`TERAVIEWER_PAGE_WORKERS` で変えられる）。macOS は ImageIO の復号が速く（4K の
/// JPEG で 1 枚約 30〜40 ms）、1 本で見開きの 150 ms ごとのめくりに追いつき、2 本より読書中のメモリのピークが
/// 約 30 MB 低かったので 1 本。tv-core の復号（約 85 ms）しか無い OS は 2 本（S6 の計測。docs/steps/S6.md）。
pub const WORKERS: usize = if tv_mac::AVAILABLE { 1 } else { 2 };

fn worker_count() -> usize {
    std::env::var("TERAVIEWER_PAGE_WORKERS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| (1..=8).contains(n))
        .unwrap_or(WORKERS)
}
/// 画面が先読みで持つ画像の予算（バイト）。先読みの範囲（組み合わせの数）をここから決める。
/// 96 MiB では見開きの連続のめくりで読書中のメモリのピークが上限（300 MB）を超えたので 48 MiB にした（S6 の計測）。
pub const PREFETCH_BUDGET: usize = 48 * 1024 * 1024;
/// 枠の大きさの上限（装置の画素。これより大きな要求は丸める）。
pub const MAX_BOX: u32 = 16_384;
/// 開いた直後に先に寸法を読むページの数（最初に出すページの前後）。
pub const EARLY_PROBE: usize = 4;

/// HEIC・AVIF を読む OS の仕組み（macOS は tv-mac の ImageIO）。
pub fn platform_decoder() -> Option<PlatformDecoder> {
    tv_mac::AVAILABLE.then_some(tv_mac::decode as PlatformDecoder)
}

/// 画像の本の表示設定の既定（本ごとの設定が無い項目に使う）。
pub mod defaults {
    use tv_core::record::ReadingDirection;
    /// 開きの向き: 右開き（漫画。利用者が日本語の漫画を読む前提の AI の仮の既定。メニューで本ごとに変えられる）。
    pub const DIRECTION: ReadingDirection = ReadingDirection::Rtl;
    /// 見開きで表紙を単独にする。
    pub const COVER_SINGLE: bool = true;
    /// 余白の自動削除（既定は切らない）。
    pub const CROP: bool = false;
}

/// 本の種類ごとの表示設定の既定（本ごとの設定が無い項目に使う）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Defaults {
    /// 開きの向き。
    pub direction: ReadingDirection,
    /// 見開きで表紙を単独にする。
    pub cover_single: bool,
    /// 余白の自動削除。
    pub crop: bool,
}

/// 画像の本の既定（右開き。[`defaults`]）。
pub const IMAGE_DEFAULTS: Defaults = Defaults {
    direction: defaults::DIRECTION,
    cover_single: defaults::COVER_SINGLE,
    crop: defaults::CROP,
};

/// PDF の既定（S8。左開き（プレビューと同じ。右開きの本はメニューで本ごとに変える）、表紙は単独、余白は切らない）。
pub const PDF_DEFAULTS: Defaults = Defaults {
    direction: ReadingDirection::Ltr,
    cover_single: true,
    crop: false,
};

/// 窓ごとの本。
pub struct Session {
    /// 窓の番号（URL に入る）。
    pub id: u64,
    /// ライブラリの行。
    pub row: i64,
    /// 書籍 ID。
    pub book_id: BookId,
    source: SharedSource,
    memo: CropMemo,
    dims: Mutex<Vec<PageDims>>,
    probed: AtomicBool,
    want: Mutex<Want>,
    thumbs: Mutex<Want>,
    closed: AtomicBool,
    /// 本ごとの表示設定（画面が変えたら書く）。
    pub settings: Mutex<BookSettings>,
    /// 今のページ（画面が最後に知らせたもの）。
    pub page: AtomicU64,
    /// 本の種類ごとの既定（S8）。
    pub defaults: Defaults,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .field("row", &self.row)
            .finish_non_exhaustive()
    }
}

/// 画面が最後に知らせた「今」と範囲（`seq` の大きい方が新しい）と、色調補正（S9。古い補正の要求は描かない）。
#[derive(Debug, Clone, Copy, Default)]
struct Want {
    seq: u64,
    cur: usize,
    lo: usize,
    hi: usize,
    adj: ImageAdjust,
}

impl Session {
    /// ページ数。
    pub fn page_count(&self) -> usize {
        self.source.page_count()
    }

    /// 分かっている寸法（全ページ分。まだのページは `None`）。
    pub fn dims(&self) -> Vec<PageDims> {
        self.dims
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 全ページの寸法を読み終えたか。
    pub fn probed(&self) -> bool {
        self.probed.load(Ordering::Acquire)
    }

    /// 窓を閉じた（裏の寸法の読み取りを止め、残りの要求を断る）。
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn probe(&self, i: usize) {
        if let Ok(s) = self.source.page_size(i) {
            let mut d = self.dims.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(slot) = d.get_mut(i) {
                *slot = Some(s);
            }
        }
    }

    /// 全ページの寸法を順に読む（裏のスレッドで呼ぶ）。窓を閉じたら止める。
    pub fn probe_all(&self) {
        let t = Instant::now();
        let n = self.page_count();
        for i in 0..n {
            if self.closed.load(Ordering::Acquire) {
                return;
            }
            let known = self
                .dims
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(i)
                .copied()
                .flatten()
                .is_some();
            if !known {
                self.probe(i);
            }
        }
        self.probed.store(true, Ordering::Release);
        let _ = t;
    }

    /// 表示設定（既定を当てたもの）。
    pub fn effective(&self) -> EffectiveSettings {
        let s = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        EffectiveSettings {
            layout: s.layout,
            direction: s.direction.unwrap_or(self.defaults.direction),
            cover_single: s.cover_single.unwrap_or(self.defaults.cover_single),
            crop: s.crop.unwrap_or(self.defaults.crop),
            crop_pad: s.crop_pad.unwrap_or_default(),
            fill: s.fill.unwrap_or(false),
            adjust: s.adjust.filter(|a| !a.is_identity()),
        }
    }
}

/// 既定を当てた表示設定（`layout` の `None` は自動）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EffectiveSettings {
    /// 並べ方（`None` は自動: 窓が横長なら見開き）。
    pub layout: Option<PageLayout>,
    /// 開きの向き。
    pub direction: ReadingDirection,
    /// 見開きで表紙を単独にする。
    pub cover_single: bool,
    /// 余白の自動削除。
    pub crop: bool,
    /// 余白の自動削除のときに足す白いパッド（S8b。R-058。中身の大きさに対する割合）。
    pub crop_pad: tv_core::record::CropPad,
    /// 窓いっぱいに表示する（S8b。R-056）。
    pub fill: bool,
    /// 色調補正とフィルター（S9。R-032・R-033。補正なしは `None`）。
    pub adjust: Option<ImageAdjust>,
}

/// 画面が求めた並べ方の計算の結果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LayoutDto {
    /// 実際の並べ方（自動を解いたもの）: `single`・`spread`・`continuous`。
    pub layout: &'static str,
    /// ページの組み合わせ（読む順。見開きは 1〜2 ページ、ほかは 1 ページずつ）。
    pub spreads: Vec<Vec<usize>>,
    /// 各組み合わせのページを画面の左から右の順に並べたもの。
    pub visual: Vec<Vec<usize>>,
    /// 先読みの範囲（組み合わせの数）。
    pub ahead: usize,
    /// 同上（前）。
    pub behind: usize,
    /// ← で進む量（+1 が次）。
    pub arrow_left: i32,
    /// → で進む量。
    pub arrow_right: i32,
    /// 寸法を全部読み終えたか（まだなら、読み終えたときにもう一度求める）。
    pub probed: bool,
}

fn layout_name(l: PageLayout) -> &'static str {
    match l {
        PageLayout::Single => "single",
        PageLayout::Spread => "spread",
        PageLayout::Continuous => "continuous",
    }
}

/// 並べ方を計算する（純粋な関数。窓の大きさは CSS の画素、`page_bytes` は 1 ページの画像のバイト数の見積もり）。
///
/// `align`（S8b。R-059 の 1 ページ送り）は、見開きでそのページを組み合わせの最初にする（[`view::spreads_aligned`]）。
pub fn compute_layout(
    dims: &[PageDims],
    eff: EffectiveSettings,
    view_w: f64,
    view_h: f64,
    page_bytes: usize,
    probed: bool,
    align: Option<usize>,
) -> LayoutDto {
    let layout = view::effective_layout(eff.layout, view_w, view_h);
    let spreads = match layout {
        PageLayout::Spread => view::spreads_aligned(
            dims,
            SpreadOptions {
                cover_single: eff.cover_single,
            },
            align,
        ),
        _ => view::singles(dims.len()),
    };
    let visual = spreads
        .iter()
        .map(|s| view::left_to_right(s, eff.direction))
        .collect();
    let per = if layout == PageLayout::Spread { 2 } else { 1 };
    let range = PrefetchRange::for_budget(page_bytes, per, PREFETCH_BUDGET);
    LayoutDto {
        layout: layout_name(layout),
        spreads,
        visual,
        ahead: range.ahead,
        behind: range.behind,
        arrow_left: view::arrow_step(Arrow::Left, eff.direction),
        arrow_right: view::arrow_step(Arrow::Right, eff.direction),
        probed,
    }
}

/// ページの要求（URL から読んだもの）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRequest {
    /// 窓の番号。
    pub sid: u64,
    /// ページ（0 始まり）。
    pub page: usize,
    /// 枠（装置の画素）。
    pub w: u32,
    /// 枠の高さ。
    pub h: u32,
    /// 余白を除くか。
    pub crop: bool,
    /// 渡す形式。
    pub fmt: WireFormat,
    /// サムネイルか（本のページの要求が無いときだけ描く）。
    pub thumb: bool,
    /// 画面の今のページ（優先の順を決める）。
    pub cur: usize,
    /// 画面が今ほしい範囲（この外の古い要求は描かない）。
    pub lo: usize,
    /// 同上。
    pub hi: usize,
    /// 画面の要求の通し番号（大きい方が新しい）。
    pub seq: u64,
    /// 色調補正とフィルター（S9。`adj=` が無ければ補正なし）。
    pub adjust: ImageAdjust,
}

/// URL（パスとクエリ）を読む。形が違えば `None`（400）。
pub fn parse_request(path: &str, query: Option<&str>) -> Option<PageRequest> {
    let mut parts = path.trim_start_matches('/').split('/');
    let sid: u64 = parts.next()?.parse().ok()?;
    let page: usize = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let mut q: HashMap<&str, &str> = HashMap::new();
    for kv in query.unwrap_or("").split('&').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        q.insert(k, v);
    }
    let num = |k: &str| -> Option<u64> { q.get(k).and_then(|v| v.parse::<u64>().ok()) };
    let dim = |k: &str| -> Option<u32> {
        num(k).map(|v| u32::try_from(v.clamp(1, u64::from(MAX_BOX))).unwrap_or(MAX_BOX))
    };
    let w = dim("w")?;
    let h = dim("h")?;
    let fmt = match q.get("fmt") {
        Some(f) => WireFormat::parse(f)?,
        None => WireFormat::Rgba,
    };
    let to_usize = |v: u64| usize::try_from(v).unwrap_or(usize::MAX);
    let cur = num("cur").map_or(page, to_usize);
    // 色調補正（S9）: 9 つの整数（範囲の外は丸める。形が違えば 400）
    let adjust = match q.get("adj") {
        Some(v) => ImageAdjust::from_query(&v.replace("%2C", ",").replace("%2c", ","))?,
        None => ImageAdjust::default(),
    };
    Some(PageRequest {
        sid,
        page,
        w,
        h,
        crop: q.get("crop").is_some_and(|v| *v == "1"),
        fmt,
        thumb: q.get("pri").is_some_and(|v| *v == "thumb"),
        cur,
        lo: num("lo").map_or(page, to_usize),
        hi: num("hi").map_or(page, to_usize),
        seq: num("seq").unwrap_or(0),
        adjust,
    })
}

/// 要求への答え。
#[derive(Debug)]
pub enum PageResponse {
    /// 画像。
    Image {
        /// MIME。
        mime: &'static str,
        /// 本体。
        body: Vec<u8>,
        /// 描いた（復号・切り抜き）時間（ms）。
        render_ms: f64,
        /// 色調補正の時間（ms。S9。補正なしは 0）。
        adjust_ms: f64,
        /// 書き出しの時間（ms）。
        encode_ms: f64,
        /// 列で待った時間（ms）。
        wait_ms: f64,
        /// 描いた中身の元の画素での大きさ（余白を除いたときはその範囲）。
        content: (u32, u32),
        /// これ以上大きくは描けない（元の画素のまま・画素数の上限）。
        full: bool,
        /// 余白を除いたときの中身の範囲（元のページに対する割合。S8: PDF の文字・リンクの位置を画面で合わせる）。
        crop: Option<tv_core::pages::FracRect>,
    },
    /// 範囲から外れた古い要求（409）。
    Stale,
    /// 窓・ページが無い（404）。
    NotFound,
    /// URL の形が違う（400）。
    BadRequest,
    /// 描けなかった（500。理由）。
    Failed(String),
}

impl PageResponse {
    /// HTTP の状態の番号。
    pub fn status(&self) -> u16 {
        match self {
            PageResponse::Image { .. } => 200,
            PageResponse::Stale => 409,
            PageResponse::NotFound => 404,
            PageResponse::BadRequest => 400,
            PageResponse::Failed(_) => 500,
        }
    }
}

/// 答えを返す関数。
pub type Responder = Box<dyn FnOnce(PageResponse) + Send + 'static>;

struct Job {
    req: PageRequest,
    order: u64,
    queued: Instant,
    respond: Responder,
}

struct Inner {
    sessions: Mutex<HashMap<u64, Arc<Session>>>,
    queue: Mutex<Vec<Job>>,
    cv: Condvar,
    started: Mutex<bool>,
    next_id: AtomicU64,
    order: AtomicU64,
    workers: usize,
}

/// 読書の窓の本を持ち、ページの要求に答える仕組み。
#[derive(Clone)]
pub struct ReaderService {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for ReaderService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReaderService").finish_non_exhaustive()
    }
}

impl Default for ReaderService {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ReaderService {
    /// 作る（スレッドは最初の要求で立てる）。
    pub fn new() -> Self {
        Self::with_workers(worker_count())
    }

    /// 裏のスレッドの数を決めて作る（テスト用）。
    pub fn with_workers(workers: usize) -> Self {
        Self {
            inner: Arc::new(Inner {
                sessions: Mutex::new(HashMap::new()),
                queue: Mutex::new(Vec::new()),
                cv: Condvar::new(),
                started: Mutex::new(false),
                next_id: AtomicU64::new(1),
                order: AtomicU64::new(0),
                workers: workers.max(1),
            }),
        }
    }

    /// 本を開いて窓の本を作る。`start` の前後のページの寸法は先に読む。
    pub fn open_session(
        &self,
        row: i64,
        book_id: BookId,
        source: SharedSource,
        settings: BookSettings,
        start: usize,
    ) -> Arc<Session> {
        self.open_session_with(row, book_id, source, settings, start, IMAGE_DEFAULTS)
    }

    /// 本の種類ごとの既定を指定して窓の本を作る（S8。PDF は左開き）。
    pub fn open_session_with(
        &self,
        row: i64,
        book_id: BookId,
        source: SharedSource,
        settings: BookSettings,
        start: usize,
        defaults: Defaults,
    ) -> Arc<Session> {
        let n = source.page_count();
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let s = Arc::new(Session {
            id,
            row,
            book_id,
            source,
            memo: CropMemo::default(),
            dims: Mutex::new(vec![None; n]),
            probed: AtomicBool::new(false),
            want: Mutex::new(Want {
                seq: 0,
                cur: start,
                lo: start.saturating_sub(2),
                hi: start + 8,
                adj: ImageAdjust::default(),
            }),
            thumbs: Mutex::new(Want::default()),
            closed: AtomicBool::new(false),
            settings: Mutex::new(settings),
            page: AtomicU64::new(start as u64),
            defaults,
        });
        let lo = start.saturating_sub(EARLY_PROBE);
        let hi = (start + EARLY_PROBE).min(n.saturating_sub(1));
        if n > 0 {
            for i in lo..=hi {
                s.probe(i);
            }
        }
        lock(&self.inner.sessions).insert(id, Arc::clone(&s));
        s
    }

    /// 窓の本。
    pub fn session(&self, id: u64) -> Option<Arc<Session>> {
        lock(&self.inner.sessions).get(&id).cloned()
    }

    /// ライブラリの行から窓の本（同じ本の窓は 1 つ）。
    pub fn session_by_row(&self, row: i64) -> Option<Arc<Session>> {
        lock(&self.inner.sessions)
            .values()
            .find(|s| s.row == row)
            .cloned()
    }

    /// 窓を閉じた（本を手放す）。
    pub fn close_session(&self, id: u64) {
        if let Some(s) = lock(&self.inner.sessions).remove(&id) {
            s.close();
        }
    }

    /// 開いている窓の数。
    pub fn session_count(&self) -> usize {
        lock(&self.inner.sessions).len()
    }

    /// 列で待っている要求の数。
    pub fn pending(&self) -> usize {
        lock(&self.inner.queue).len()
    }

    /// 要求を列に積む（すぐ戻る）。
    pub fn request(&self, path: &str, query: Option<&str>, respond: Responder) {
        let Some(req) = parse_request(path, query) else {
            respond(PageResponse::BadRequest);
            return;
        };
        let Some(sess) = self.session(req.sid) else {
            respond(PageResponse::NotFound);
            return;
        };
        if req.page >= sess.page_count() {
            respond(PageResponse::NotFound);
            return;
        }
        // 画面の「今」を更新する（新しい通し番号のときだけ）
        {
            let mut w = lock(if req.thumb { &sess.thumbs } else { &sess.want });
            if req.seq >= w.seq {
                *w = Want {
                    seq: req.seq,
                    cur: req.cur,
                    lo: req.lo.min(req.hi),
                    hi: req.hi.max(req.lo),
                    adj: req.adjust,
                };
            }
        }
        self.ensure_workers();
        let order = self.inner.order.fetch_add(1, Ordering::Relaxed);
        lock(&self.inner.queue).push(Job {
            req,
            order,
            queued: Instant::now(),
            respond,
        });
        self.inner.cv.notify_one();
    }

    fn ensure_workers(&self) {
        let mut started = lock(&self.inner.started);
        if *started {
            return;
        }
        *started = true;
        for i in 0..self.inner.workers {
            let inner = Arc::clone(&self.inner);
            let _ = std::thread::Builder::new()
                .name(format!("tv-page-{i}"))
                .spawn(move || worker(&inner));
        }
    }

    /// 1 つの要求をこのスレッドで処理する（テスト用。列を通さない）。
    pub fn answer_now(&self, path: &str, query: Option<&str>) -> PageResponse {
        let Some(req) = parse_request(path, query) else {
            return PageResponse::BadRequest;
        };
        let Some(sess) = self.session(req.sid) else {
            return PageResponse::NotFound;
        };
        render(&sess, &req, Instant::now())
    }

    /// 列から次の要求を選ぶ（範囲から外れた古い要求・閉じた窓の要求は `stale` に移す）。
    fn pick(inner: &Inner, q: &mut Vec<Job>, stale: &mut Vec<Job>) -> Option<Job> {
        let sessions = lock(&inner.sessions);
        // 範囲から外れた古い要求・閉じた窓の要求を除く
        let mut i = 0;
        while i < q.len() {
            let r = q[i].req;
            let drop = match sessions.get(&r.sid) {
                None => true,
                Some(s) => {
                    let w = *lock(if r.thumb { &s.thumbs } else { &s.want });
                    // 範囲の外の古い要求と、補正を変える前の古い要求（S9。スライダーを動かす間に積もる）は描かない
                    r.seq < w.seq && (r.page < w.lo || r.page > w.hi || r.adjust != w.adj)
                }
            };
            if drop {
                stale.push(q.swap_remove(i));
            } else {
                i += 1;
            }
        }
        // 本のページを先に。今に近い順（先は前より優先）、同じなら新しい要求
        let score = |j: &Job| -> (u8, u64, u64) {
            let r = j.req;
            let cur = sessions.get(&r.sid).map_or(r.cur, |s| {
                lock(if r.thumb { &s.thumbs } else { &s.want }).cur
            });
            let d = if r.page >= cur {
                (r.page - cur) as u64 * 2
            } else {
                (cur - r.page) as u64 * 2 + 1
            };
            if r.thumb {
                // サムネイルは後入れ先出し（今見えている所を先に）
                (1, 0, u64::MAX - j.order)
            } else {
                (0, d, u64::MAX - j.order)
            }
        };
        let best = q
            .iter()
            .enumerate()
            .min_by_key(|(_, j)| score(j))
            .map(|(i, _)| i)?;
        Some(q.swap_remove(best))
    }
}

fn worker(inner: &Inner) {
    loop {
        let mut stale = Vec::new();
        let job = {
            let mut q = lock(&inner.queue);
            loop {
                if let Some(j) = ReaderService::pick(inner, &mut q, &mut stale) {
                    break Some(j);
                }
                if !stale.is_empty() {
                    break None;
                }
                q = inner.cv.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        for s in stale {
            (s.respond)(PageResponse::Stale);
        }
        let Some(job) = job else { continue };
        let sess = lock(&inner.sessions).get(&job.req.sid).cloned();
        let r = match sess {
            Some(s) => render(&s, &job.req, job.queued),
            None => PageResponse::NotFound,
        };
        (job.respond)(r);
        // 列が空になったら、復号の作業領域（解放済みでも malloc が書き込み済みのまま持つ）を OS に返す
        if lock(&inner.queue).is_empty() {
            tv_mac::release_free_memory();
        }
    }
}

fn render(sess: &Session, req: &PageRequest, queued: Instant) -> PageResponse {
    let wait_ms = queued.elapsed().as_secs_f64() * 1000.0;
    if sess.closed.load(Ordering::Acquire) {
        return PageResponse::NotFound;
    }
    let t = Instant::now();
    let mut img = match render_page(
        sess.source.as_ref(),
        req.page,
        (req.w, req.h),
        req.crop,
        &sess.memo,
    ) {
        Ok(i) => i,
        Err(Error::OutOfRange { .. }) => return PageResponse::NotFound,
        Err(e) => return PageResponse::Failed(e.to_string()),
    };
    let render_ms = t.elapsed().as_secs_f64() * 1000.0;
    // 色調補正とフィルター（S9）: 縮小して復号した後の画素に掛ける（余白の検出は補正の前の画像で済んでいる）
    let t = Instant::now();
    if !req.adjust.is_identity() {
        let (w, h) = (img.width, img.height);
        tv_core::adjust::apply(&mut img.rgba, w, h, &req.adjust);
    }
    let adjust_ms = t.elapsed().as_secs_f64() * 1000.0;
    // 描いたついでに寸法を覚える（裏の読み取りより先に分かることがある）
    {
        let mut d = lock(&sess.dims);
        if let Some(slot) = d.get_mut(req.page)
            && slot.is_none()
        {
            *slot = Some((img.source_width, img.source_height));
        }
    }
    // 中身の元の画素での大きさ（余白を除いたときは検出した範囲の割合から）
    let (sw, sh) = (img.source_width.max(1), img.source_height.max(1));
    let content = match (req.crop, sess.memo.get(req.page)) {
        (true, Some(Some(f))) => (
            ((f.w * f64::from(sw)).round() as u32).max(1),
            ((f.h * f64::from(sh)).round() as u32).max(1),
        ),
        _ => (sw, sh),
    };
    let full = img.width + 1 >= content.0
        || img.height + 1 >= content.1
        || u64::from(img.width) * u64::from(img.height) * 100
            >= tv_core::view::MAX_DECODE_PIXELS * 95;
    let t = Instant::now();
    match encode_wire(&img, req.fmt) {
        Ok(body) => PageResponse::Image {
            mime: req.fmt.mime(),
            body,
            render_ms,
            adjust_ms,
            encode_ms: t.elapsed().as_secs_f64() * 1000.0,
            wait_ms,
            content,
            full,
            crop: if req.crop {
                sess.memo.get(req.page).flatten()
            } else {
                None
            },
        },
        Err(e) => PageResponse::Failed(e.to_string()),
    }
}

/// 窓の本を作り直す前に、同じ本（ライブラリの行）の古い窓の本を閉じる（S8。パスワードを入れ直したとき）。
impl ReaderService {
    /// ライブラリの行の窓の本を全部閉じ、閉じた番号を返す。
    pub fn close_row(&self, row: i64) -> Vec<u64> {
        let ids: Vec<u64> = lock(&self.inner.sessions)
            .values()
            .filter(|s| s.row == row)
            .map(|s| s.id)
            .collect();
        for id in &ids {
            self.close_session(*id);
        }
        ids
    }
}

/// 画像の本を開いて「ページの画像を返すもの」にする。
pub fn open_image_source(path: &std::path::Path) -> Result<SharedSource> {
    let book = tv_core::book::open_local(path, tv_core::book::Limits::default())?;
    image_source_of(book)
}

/// 保管場所の中の画像の本を開く（S10。SMB の本）。
pub fn open_image_source_in(
    storage: Arc<dyn tv_core::storage::Storage>,
    rel: &str,
) -> Result<SharedSource> {
    let book = tv_core::book::open(storage, rel, tv_core::book::Limits::default())?;
    image_source_of(book)
}

fn image_source_of(book: Box<dyn tv_core::book::Container>) -> Result<SharedSource> {
    if book.is_empty() {
        return Err(Error::Empty);
    }
    // macOS では ImageIO を JPEG 等にも先に使う（速い。`TERAVIEWER_DECODER=core` で tv-core だけにできる。計測用）
    let prefer =
        tv_mac::AVAILABLE && std::env::var("TERAVIEWER_DECODER").map_or(true, |v| v != "core");
    Ok(
        Arc::new(ImageSource::new(book, platform_decoder()).prefer_platform(prefer))
            as Arc<dyn PageSource>,
    )
}
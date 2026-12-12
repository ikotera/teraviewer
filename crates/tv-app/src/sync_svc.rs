//! 端末間の同期を裏のスレッドで回す（S11。R-006。PLAN §4.3・§9.1 Q3、docs/steps/S11.md）。
//!
//! 同期の 1 回（他の端末のファイルを読んで併合し、ライブラリに取り込み、自分のファイルを書く）は tv-core の
//! [`Library::sync_library_folder`]。ここでは「いつ・どのフォルダを」同期するかと、結果を画面へ知らせることだけを持つ。
//!
//! - きっかけ: 本を開いた（すぐ）・閉じた（少し待って。窓が閉じる直前の位置の書き込みを待つ）・位置や表示設定の
//!   変化（間引いて [`CHANGE_DELAY`] ごとに 1 回まで）・ハイライトの変化（[`HIGHLIGHT_DELAY`]）・走査の終わり・
//!   開いている本のフォルダを [`PERIODIC`] ごと・設定の窓の「Sync Now」。
//! - 1 本の裏のスレッド（`tv-sync`）が、自分の SQLite の接続で順に行う。UI のスレッド・画面のコマンドのスレッドでは
//!   入出力をしない。ロックを持ったまま知らせ（Tauri の emit）を呼ばない（v0.10.2 の教訓）。
//! - 開いている本の位置が他の端末で新しくなっていたら、その窓に知らせる（勝手に移らない。画面が「Go to …?」と
//!   尋ねる。ブックの「最後に読んだ位置へ移動しますか」に倣う）。ハイライトが変わったら窓に読み直させる。
//! - iCloud Drive の手元に無い同期ファイルは読まない（読むと OS がダウンロードを始めて待たせる）。ダウンロードを
//!   頼むのは、そのフォルダの本を開いている間（開いた・定期）と「Sync Now」のときだけで、頼むのは同期ファイル
//!   （`.teraviewer/sync/*.json`）だけ。本のファイル・ほかのフォルダはダウンロードしない（docs/steps/S11.md）。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tv_core::bookid::BookId;
use tv_core::device::DeviceInfo;
use tv_core::library::{Library, SyncReport};
use tv_core::record::Locator;
use tv_core::remote::RemoteStorages;
use tv_core::sync::Change;

/// 位置・表示設定が変わってから同期するまで（この間の変化はまとめて 1 回）。
pub const CHANGE_DELAY: Duration = Duration::from_secs(15);
/// ハイライトが変わってから同期するまで。
pub const HIGHLIGHT_DELAY: Duration = Duration::from_secs(3);
/// 本の窓を閉じてから同期するまで（閉じる直前の位置の書き込みを待つ）。
pub const CLOSE_DELAY: Duration = Duration::from_millis(1500);
/// 開いている本のフォルダを同期し直す間隔（他の端末の進みを拾う）。
pub const PERIODIC: Duration = Duration::from_secs(120);
/// 手元に無い同期ファイルのダウンロードを頼んだ後、読み直すまで。
pub const PENDING_RETRY: Duration = Duration::from_secs(6);
/// 手元に無い同期ファイルを待って読み直す回数の上限（フォルダごと。済んだら数え直す）。
pub const PENDING_RETRIES: u32 = 5;
/// 1 回にダウンロードを頼む同期ファイルの数の上限。
pub const MAX_DOWNLOADS: usize = 32;
/// 状態に残す読み飛ばした所の数の上限。
const MAX_ISSUES: usize = 20;

/// 同期のきっかけ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    /// 本を開いた。
    Open,
    /// 本の窓を閉じた。
    Close,
    /// 位置・表示設定が変わった。
    Change,
    /// ハイライトが変わった。
    Highlight,
    /// 走査が終わった。
    Scan,
    /// 開いている本のフォルダの定期の同期。
    Periodic,
    /// 利用者が頼んだ（Sync Now・同期を入れた）。
    Manual,
    /// 手元に無い同期ファイルを待って読み直す。
    Retry,
}

impl Reason {
    /// 手元に無い同期ファイルのダウンロードを頼んでよいきっかけか（本を開いている間と利用者の頼みだけ）。
    fn may_download(self) -> bool {
        matches!(
            self,
            Reason::Open | Reason::Periodic | Reason::Manual | Reason::Retry
        )
    }
}

/// 開いてすぐの位置の書き込み（最初のページを出したときの保存）は、利用者が動かした位置とみなさない時間。
pub const OPEN_GRACE: Duration = Duration::from_secs(8);

/// 開いている本（窓ごと）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenBook {
    /// 窓のラベル（`reader-<行>`）。
    pub label: String,
    /// 書籍 ID。
    pub book_id: BookId,
    /// ライブラリのフォルダの番号。
    pub folder_id: i64,
    /// 開いたときの読書位置の時刻（無ければ 0）。これより新しいほかの端末の位置だけを知らせる。
    pub baseline: i64,
    opened: Instant,
    /// 開いた後に、この端末で利用者が動かした位置の時刻（開いてすぐの保存は数えない）。
    local_move: i64,
    /// 知らせた位置の時刻（同じ知らせを繰り返さない）。
    notified: i64,
}

impl OpenBook {
    /// 開いた本（`baseline` は開いたときの読書位置の時刻）。
    pub fn new(label: String, book_id: BookId, folder_id: i64, baseline: i64) -> Self {
        Self {
            label,
            book_id,
            folder_id,
            baseline,
            opened: Instant::now(),
            local_move: 0,
            notified: 0,
        }
    }

    /// この時刻より新しいほかの端末の位置なら知らせる。
    fn threshold(&self) -> i64 {
        self.baseline.max(self.local_move).max(self.notified)
    }
}

/// ほかの端末の新しい読書位置（窓に出す知らせ）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PositionNotice {
    /// 位置。
    pub locator: Locator,
    /// 本の全体の進み具合（0〜1）。
    pub progress: f64,
    /// 書いた端末の表示名（無ければ空）。
    pub device: String,
    /// 書いた時刻（UNIX 時間のミリ秒）。
    pub updated_at: i64,
}

/// 窓の準備ができる前に来た知らせ（窓が読み込みの後に取り出す）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PendingNotices {
    /// ほかの端末の新しい位置。
    pub position: Option<PositionNotice>,
    /// ハイライトが変わった（読み直す）。
    pub highlights: bool,
}

/// フォルダごとの最後の同期。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FolderStatus {
    /// フォルダの番号。
    pub id: i64,
    /// 表示名。
    pub name: String,
    /// 同期した時刻（UNIX 時間のミリ秒）。
    pub at: i64,
    /// うまくいった。
    pub ok: bool,
    /// うまくいかなかった理由（英語の文言）。
    pub error: Option<String>,
    /// 読んだ同期ファイルの数（自分のものを含む）。
    pub files: usize,
    /// 中身が手元に無いので読まなかった同期ファイルの数（iCloud Drive）。
    pub pending: usize,
    /// 読み飛ばしたファイル・記録の数（壊れた・大きすぎる・新しい版）。
    pub skipped: usize,
    /// 取り込んだ変化の数。
    pub changes: usize,
    /// 自分の同期ファイルを書いた。
    pub written: bool,
    /// かかった時間（ミリ秒）。
    pub ms: u64,
}

/// 同期の状態（設定の窓に出す）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SyncStatus {
    /// 同期が入っている。
    pub enabled: bool,
    /// 同期の最中。
    pub running: bool,
    /// 最後にうまくいった同期の時刻。
    pub last: Option<i64>,
    /// フォルダごとの最後の同期（フォルダの番号の順）。
    pub folders: Vec<FolderStatus>,
    /// 最近読み飛ばした所（ファイル名と理由。開発者向けの日本語のまま。画面には件数だけを出す）。
    #[serde(skip)]
    pub issues: Vec<String>,
}

/// 画面への知らせ。
#[derive(Debug, Clone, PartialEq)]
pub enum SyncEvent {
    /// 開いている本の位置がほかの端末で新しくなった。
    Position {
        /// 窓のラベル。
        label: String,
        /// 知らせ。
        notice: PositionNotice,
    },
    /// 開いている本のハイライトが変わった（窓は読み直す）。
    Highlights {
        /// 窓のラベル。
        label: String,
    },
    /// ライブラリの記録が変わった（一覧の進み具合を読み直す）。
    LibraryChanged,
    /// 状態が変わった。
    Status(SyncStatus),
}

/// 知らせを受け取る関数。
pub type Emit = Arc<dyn Fn(SyncEvent) + Send + Sync>;
/// 手元に無いファイルのダウンロードを頼む関数（iCloud Drive。済むのは待たない）。
pub type Downloader = Arc<dyn Fn(&Path) + Send + Sync>;

enum Msg {
    Request {
        folders: Option<Vec<i64>>,
        reason: Reason,
        delay: Duration,
    },
    Flush(Sender<()>),
}

struct Inner {
    data_dir: PathBuf,
    remote: Option<Arc<dyn RemoteStorages>>,
    downloader: Option<Downloader>,
    enabled: AtomicBool,
    tx: Mutex<Option<Sender<Msg>>>,
    open: Mutex<Vec<OpenBook>>,
    status: Mutex<SyncStatus>,
    emit: Mutex<Option<Emit>>,
    notices: Mutex<HashMap<String, PendingNotices>>,
    measure: bool,
}

/// 端末間の同期の裏のスレッド（[`crate::core::AppCore`] が 1 つ持つ）。
#[derive(Clone)]
pub struct SyncService {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for SyncService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncService")
            .field("data_dir", &self.inner.data_dir)
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl SyncService {
    /// 作る（スレッドは最初の頼みのときに立てる）。`enabled` と `last` は保存した状態から。
    pub fn new(
        data_dir: &Path,
        remote: Option<Arc<dyn RemoteStorages>>,
        downloader: Option<Downloader>,
        enabled: bool,
        last: Option<i64>,
        measure: bool,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                data_dir: data_dir.to_path_buf(),
                remote,
                downloader,
                enabled: AtomicBool::new(enabled),
                tx: Mutex::new(None),
                open: Mutex::new(Vec::new()),
                status: Mutex::new(SyncStatus {
                    enabled,
                    last,
                    ..SyncStatus::default()
                }),
                emit: Mutex::new(None),
                notices: Mutex::new(HashMap::new()),
                measure,
            }),
        }
    }

    /// 知らせの受け取り先（Tauri の emit。アプリの準備ができてから）。`None` で止める（終了の前）。
    pub fn set_emit(&self, emit: Option<Emit>) {
        *lock(&self.inner.emit) = emit;
    }

    /// 同期が入っているか。
    pub fn enabled(&self) -> bool {
        self.inner.enabled.load(Ordering::Relaxed)
    }

    /// 同期を入れる・切る（入れたら全部のフォルダをすぐ同期する）。
    pub fn set_enabled(&self, on: bool) {
        self.inner.enabled.store(on, Ordering::Relaxed);
        lock(&self.inner.status).enabled = on;
        self.emit_status();
        if on {
            self.request_all(Reason::Manual, Duration::ZERO);
        }
    }

    /// 今の状態。
    pub fn status(&self) -> SyncStatus {
        lock(&self.inner.status).clone()
    }

    /// 本を開いた（窓のラベルで覚え、そのフォルダをすぐ同期する）。
    pub fn book_opened(&self, book: OpenBook) {
        let folder = book.folder_id;
        {
            let mut g = lock(&self.inner.open);
            g.retain(|b| b.label != book.label);
            g.push(book);
        }
        self.request(Some(vec![folder]), Reason::Open, Duration::ZERO);
    }

    /// 本の窓を閉じた（少し待ってそのフォルダを同期する）。
    pub fn book_closed(&self, label: &str) {
        let gone: Vec<OpenBook> = {
            let mut g = lock(&self.inner.open);
            let (gone, keep): (Vec<_>, Vec<_>) = g.drain(..).partition(|b| b.label == label);
            *g = keep;
            gone
        };
        lock(&self.inner.notices).remove(label);
        if !gone.is_empty() {
            self.request(
                Some(gone.iter().map(|b| b.folder_id).collect()),
                Reason::Close,
                CLOSE_DELAY,
            );
        }
    }

    /// この端末で読書位置を書いた（`stamp` は書いた位置の時刻）。開いてすぐの保存でなければ、利用者が
    /// 動かした位置として覚え、それより古いほかの端末の位置は知らせない。その後、間引いて同期する。
    pub fn position_saved(&self, book_id: &BookId, stamp: i64) {
        {
            let mut g = lock(&self.inner.open);
            for b in g.iter_mut().filter(|b| &b.book_id == book_id) {
                if b.opened.elapsed() >= OPEN_GRACE {
                    b.local_move = b.local_move.max(stamp);
                }
            }
        }
        self.book_changed(book_id, Reason::Change);
    }

    /// 開いている本の記録が変わった（その本のフォルダを間引いて同期する）。
    pub fn book_changed(&self, book_id: &BookId, reason: Reason) {
        let folders: Vec<i64> = lock(&self.inner.open)
            .iter()
            .filter(|b| &b.book_id == book_id)
            .map(|b| b.folder_id)
            .collect();
        if folders.is_empty() {
            return;
        }
        let delay = if reason == Reason::Highlight {
            HIGHLIGHT_DELAY
        } else {
            CHANGE_DELAY
        };
        self.request(Some(folders), reason, delay);
    }

    /// 走査したフォルダ（`None` は全部）を同期する。
    pub fn after_scan(&self, folder: Option<i64>) {
        self.request(folder.map(|f| vec![f]), Reason::Scan, Duration::ZERO);
    }

    /// 全部のフォルダを同期する。
    pub fn request_all(&self, reason: Reason, delay: Duration) {
        self.request(None, reason, delay);
    }

    /// 窓に残っている知らせを取り出す（窓の準備ができる前に来た知らせ。取り出したら消す）。
    pub fn take_notice(&self, label: &str) -> PendingNotices {
        lock(&self.inner.notices).remove(label).unwrap_or_default()
    }

    /// 開いている本（試験用）。
    pub fn open_books(&self) -> Vec<OpenBook> {
        lock(&self.inner.open).clone()
    }

    /// 頼む（`folders` が `None` なら全部）。同期が切ってあれば何もしない。
    pub fn request(&self, folders: Option<Vec<i64>>, reason: Reason, delay: Duration) {
        if !self.enabled() {
            return;
        }
        self.send(Msg::Request {
            folders,
            reason,
            delay,
        });
    }

    /// 予約した同期を今すぐ全部行い、済むまで待つ（`limit` まで。終了の前と試験）。済んだら真。
    pub fn flush(&self, limit: Duration) -> bool {
        let (tx, rx) = mpsc::channel();
        if !self.send(Msg::Flush(tx)) {
            return true;
        }
        rx.recv_timeout(limit).is_ok()
    }

    fn send(&self, msg: Msg) -> bool {
        let mut g = lock(&self.inner.tx);
        let msg = match g.as_ref() {
            Some(t) => match t.send(msg) {
                Ok(()) => return true,
                Err(mpsc::SendError(m)) => m,
            },
            None => msg,
        };
        let (t, rx) = mpsc::channel::<Msg>();
        let inner = Arc::clone(&self.inner);
        let spawned = std::thread::Builder::new()
            .name("tv-sync".into())
            .spawn(move || run(&inner, &rx));
        if spawned.is_err() {
            return false;
        }
        let ok = t.send(msg).is_ok();
        *g = Some(t);
        ok
    }

    fn emit_status(&self) {
        let s = self.status();
        emit(&self.inner, SyncEvent::Status(s));
    }
}

fn emit(inner: &Inner, ev: SyncEvent) {
    // ロックの外で呼ぶ（emit は Tauri の中で主スレッドを待ちうる）
    let f = lock(&inner.emit).clone();
    if let Some(f) = f {
        f(ev);
    }
}

fn measure(inner: &Inner, line: &str) {
    if inner.measure {
        eprintln!("TV_MEASURE {line}");
    }
}

/// 予約（フォルダごとに、いちばん早い時刻ときっかけ）。
#[derive(Default)]
struct Due {
    all: Option<(Instant, Reason)>,
    folders: BTreeMap<i64, (Instant, Reason)>,
}

impl Due {
    fn add(&mut self, folders: Option<Vec<i64>>, reason: Reason, at: Instant) {
        let put = |slot: &mut Option<(Instant, Reason)>| match slot {
            Some((t, r)) => {
                // 早い方の時刻（間引き: 後の変化で先へ延ばさない）。ダウンロードを頼めるきっかけを残す
                if at < *t {
                    *t = at;
                }
                if reason.may_download() && !r.may_download() {
                    *r = reason;
                }
            }
            None => *slot = Some((at, reason)),
        };
        match folders {
            None => put(&mut self.all),
            Some(fs) => {
                for f in fs {
                    let mut slot = self.folders.get(&f).copied();
                    put(&mut slot);
                    if let Some(s) = slot {
                        self.folders.insert(f, s);
                    }
                }
            }
        }
    }

    fn next(&self) -> Option<Instant> {
        self.all
            .iter()
            .map(|(t, _)| *t)
            .chain(self.folders.values().map(|(t, _)| *t))
            .min()
    }

    /// `now` までに来た予約を取り出す（`all` は `None` のキーで）。
    fn take(&mut self, now: Instant, force: bool) -> Vec<(Option<i64>, Reason)> {
        let mut out = Vec::new();
        if let Some((t, r)) = self.all
            && (force || t <= now)
        {
            out.push((None, r));
            self.all = None;
        }
        let ready: Vec<i64> = self
            .folders
            .iter()
            .filter(|(_, (t, _))| force || *t <= now)
            .map(|(f, _)| *f)
            .collect();
        for f in ready {
            if let Some((_, r)) = self.folders.remove(&f) {
                out.push((Some(f), r));
            }
        }
        out
    }
}

/// 裏のスレッドの本体。
fn run(inner: &Arc<Inner>, rx: &mpsc::Receiver<Msg>) {
    let mut due = Due::default();
    let mut st = Worker::default();
    let mut next_periodic = Instant::now() + PERIODIC;
    loop {
        let now = Instant::now();
        let has_open = !lock(&inner.open).is_empty();
        let mut wake = due.next();
        if has_open {
            wake = Some(wake.map_or(next_periodic, |w| w.min(next_periodic)));
        }
        let timeout = wake.map_or(Duration::from_secs(3600), |w| {
            w.saturating_duration_since(now)
        });
        let mut flush: Option<Sender<()>> = None;
        match rx.recv_timeout(timeout) {
            Ok(Msg::Request {
                folders,
                reason,
                delay,
            }) => {
                due.add(folders, reason, Instant::now() + delay);
                // すぐのものは続けて来る頼みをまとめてから
                if delay.is_zero() {
                    while let Ok(m) = rx.recv_timeout(Duration::from_millis(50)) {
                        match m {
                            Msg::Request {
                                folders,
                                reason,
                                delay,
                            } => due.add(folders, reason, Instant::now() + delay),
                            Msg::Flush(t) => {
                                flush = Some(t);
                                break;
                            }
                        }
                    }
                }
            }
            Ok(Msg::Flush(t)) => flush = Some(t),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let now = Instant::now();
        if has_open && now >= next_periodic {
            let folders: Vec<i64> = lock(&inner.open).iter().map(|b| b.folder_id).collect();
            due.add(Some(folders), Reason::Periodic, now);
            next_periodic = now + PERIODIC;
        }
        let jobs = due.take(now, flush.is_some());
        if !jobs.is_empty() && inner.enabled.load(Ordering::Relaxed) {
            let retry = st.run_jobs(inner, &jobs);
            for f in retry {
                due.add(Some(vec![f]), Reason::Retry, Instant::now() + PENDING_RETRY);
            }
        }
        if let Some(t) = flush {
            let _ = t.send(());
        }
    }
}

/// 裏のスレッドが持つもの。
#[derive(Default)]
struct Worker {
    lib: Option<Library>,
    device: Option<DeviceInfo>,
    /// 手元に無い同期ファイルを待って読み直した回数（フォルダごと）。
    retries: HashMap<i64, u32>,
    /// ダウンロードを頼んだ時刻（同じファイルを何度も頼まない）。
    asked: HashMap<PathBuf, Instant>,
}

impl Worker {
    fn library(&mut self, inner: &Inner) -> tv_core::Result<&Library> {
        if self.lib.is_none() {
            self.lib = Some(Library::open(&inner.data_dir)?);
        }
        self.lib
            .as_ref()
            .ok_or_else(|| tv_core::Error::Io(std::io::Error::other("no library")))
    }

    fn device(&mut self, inner: &Inner) -> tv_core::Result<DeviceInfo> {
        if let Some(d) = &self.device {
            return Ok(d.clone());
        }
        let name = if inner.data_dir.join(tv_core::device::DEVICE_FILE).exists() {
            None
        } else {
            crate::core::host_name()
        };
        let d = tv_core::device::load_or_create(&inner.data_dir, name.as_deref())?;
        self.device = Some(d.clone());
        Ok(d)
    }

    /// 予約を行う。手元に無い同期ファイルを待つフォルダ（読み直す）を返す。
    fn run_jobs(&mut self, inner: &Inner, jobs: &[(Option<i64>, Reason)]) -> Vec<i64> {
        {
            lock(&inner.status).running = true;
        }
        emit(inner, SyncEvent::Status(lock(&inner.status).clone()));
        let mut retry = Vec::new();
        let device = match self.device(inner) {
            Ok(d) => d,
            Err(e) => {
                measure(inner, &format!("sync_failed device err={e}"));
                self.finish(inner, Vec::new(), false);
                return retry;
            }
        };
        let folders = match self.library(inner).and_then(Library::folders) {
            Ok(f) => f,
            Err(e) => {
                measure(inner, &format!("sync_failed library err={e}"));
                self.lib = None;
                self.finish(inner, Vec::new(), false);
                return retry;
            }
        };
        // どのフォルダを、どのきっかけで（全部の頼みは個別の頼みと合わせる）
        let mut todo: BTreeMap<i64, Reason> = BTreeMap::new();
        for (f, r) in jobs {
            match f {
                Some(f) => {
                    let e = todo.entry(*f).or_insert(*r);
                    if r.may_download() {
                        *e = *r;
                    }
                }
                None => {
                    for f in &folders {
                        let e = todo.entry(f.id).or_insert(*r);
                        if r.may_download() {
                            *e = *r;
                        }
                    }
                }
            }
        }
        let open = lock(&inner.open).clone();
        let mut results = Vec::new();
        let mut any_change = false;
        let mut any_ok = false;
        for (fid, reason) in todo {
            if !inner.enabled.load(Ordering::Relaxed) {
                break;
            }
            let Some(folder) = folders.iter().find(|f| f.id == fid) else {
                continue;
            };
            let name = crate::books::FolderDto::from(folder).name;
            let t0 = Instant::now();
            let r = match self.library(inner) {
                Ok(lib) => lib.sync_library_folder(folder, &device, inner.remote.as_deref(), false),
                Err(e) => Err(e),
            };
            let ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
            let at = tv_core::fsutil::now_ms();
            match r {
                Ok(rep) => {
                    any_ok = true;
                    measure(
                        inner,
                        &format!(
                            "sync_done folder={fid} reason={reason:?} ms={ms} files={} pending={} skipped={} changes={} written={} books={}",
                            rep.files.len(),
                            rep.pending.len(),
                            rep.issues.len(),
                            rep.changes.len(),
                            rep.own_file_written,
                            rep.books_in_file
                        ),
                    );
                    if !rep.changes.is_empty() {
                        any_change = true;
                    }
                    self.notify_open(inner, fid, &device, &rep);
                    if !rep.pending.is_empty()
                        && !folder.is_remote()
                        && (reason == Reason::Manual || open.iter().any(|b| b.folder_id == fid))
                        && reason.may_download()
                    {
                        let n = self.retries.entry(fid).or_insert(0);
                        if *n < PENDING_RETRIES {
                            *n += 1;
                            self.ask_downloads(inner, &folder.path, &rep.pending);
                            retry.push(fid);
                        }
                    } else if rep.pending.is_empty() {
                        self.retries.remove(&fid);
                    }
                    {
                        let mut s = lock(&inner.status);
                        for i in rep.issues.iter().rev().take(MAX_ISSUES) {
                            let file = i
                                .path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            s.issues.push(format!("{name}: {file}: {}", i.message));
                        }
                        let extra = s.issues.len().saturating_sub(MAX_ISSUES);
                        s.issues.drain(..extra);
                    }
                    for i in &rep.issues {
                        measure(
                            inner,
                            &format!("sync_issue folder={fid} file={} msg={}", i.path.display(), i.message),
                        );
                    }
                    results.push(FolderStatus {
                        id: fid,
                        name,
                        at,
                        ok: true,
                        error: None,
                        files: rep.files.len(),
                        pending: rep.pending.len(),
                        skipped: rep.issues.len(),
                        changes: rep.changes.len(),
                        written: rep.own_file_written,
                        ms,
                    });
                }
                Err(e) => {
                    measure(inner, &format!("sync_failed folder={fid} reason={reason:?} ms={ms} err={e}"));
                    results.push(FolderStatus {
                        id: fid,
                        name,
                        at,
                        ok: false,
                        error: Some(crate::strings::core_error(e)),
                        files: 0,
                        pending: 0,
                        skipped: 0,
                        changes: 0,
                        written: false,
                        ms,
                    });
                }
            }
        }
        if any_change {
            emit(inner, SyncEvent::LibraryChanged);
        }
        // 外したフォルダの状態は消す
        {
            let mut s = lock(&inner.status);
            s.folders.retain(|f| folders.iter().any(|x| x.id == f.id));
        }
        self.finish(inner, results, any_ok);
        retry
    }

    fn finish(&mut self, inner: &Inner, results: Vec<FolderStatus>, any_ok: bool) {
        let snapshot = {
            let mut s = lock(&inner.status);
            s.running = false;
            for r in results {
                match s.folders.iter_mut().find(|f| f.id == r.id) {
                    Some(f) => *f = r,
                    None => s.folders.push(r),
                }
            }
            s.folders.sort_by_key(|f| f.id);
            if any_ok {
                s.last = Some(tv_core::fsutil::now_ms());
            }
            s.clone()
        };
        emit(inner, SyncEvent::Status(snapshot));
    }

    /// 開いている本に関わる変化を窓に知らせる。位置は、ほかの端末のファイルにある新しい位置が、開いたときの
    /// 位置・この端末で動かした位置・前に知らせた位置より新しいときだけ（開いてすぐの保存で隠れないよう、
    /// 取り込んだかどうかではなく時刻で決める）。
    fn notify_open(&self, inner: &Inner, fid: i64, device: &DeviceInfo, rep: &SyncReport) {
        let mut sends: Vec<(String, Option<tv_core::record::ReadingPosition>, bool)> = Vec::new();
        {
            let mut g = lock(&inner.open);
            for b in g.iter_mut().filter(|b| b.folder_id == fid) {
                let pos = rep
                    .remote_positions
                    .get(&b.book_id)
                    .filter(|p| p.device != device.id && p.updated_at > b.threshold())
                    .cloned();
                if let Some(p) = &pos {
                    b.notified = p.updated_at;
                }
                let hl = rep.changes.iter().any(|c| match c {
                    Change::HighlightAdded { book, .. }
                    | Change::HighlightUpdated { book, .. }
                    | Change::HighlightDeleted { book, .. } => book == &b.book_id,
                    _ => false,
                });
                if pos.is_some() || hl {
                    sends.push((b.label.clone(), pos, hl));
                }
            }
        }
        for (label, pos, hl) in sends {
            let b_label = label;
            if let Some(p) = pos {
                let notice = PositionNotice {
                    device: rep.device_names.get(&p.device).cloned().unwrap_or_default(),
                    locator: p.locator,
                    progress: p.progress,
                    updated_at: p.updated_at,
                };
                measure(
                    inner,
                    &format!(
                        "sync_notice label={b_label} progress={:.3} device={}",
                        notice.progress, notice.device
                    ),
                );
                lock(&inner.notices)
                    .entry(b_label.clone())
                    .or_default()
                    .position = Some(notice.clone());
                emit(
                    inner,
                    SyncEvent::Position {
                        label: b_label.clone(),
                        notice,
                    },
                );
            }
            if hl {
                lock(&inner.notices)
                    .entry(b_label.clone())
                    .or_default()
                    .highlights = true;
                measure(inner, &format!("sync_highlights label={b_label}"));
                emit(inner, SyncEvent::Highlights { label: b_label });
            }
        }
    }

    /// 手元に無い同期ファイルのダウンロードを頼む（同期ファイルだけ。済むのは待たない）。
    fn ask_downloads(&mut self, inner: &Inner, folder: &Path, pending: &[PathBuf]) {
        let Some(dl) = inner.downloader.clone() else {
            return;
        };
        let sync_dir = tv_core::sync::sync_dir(folder);
        let now = Instant::now();
        let mut n = 0;
        for p in pending {
            // 念のため: このフォルダの .teraviewer/sync の直下の .json だけ
            if p.parent() != Some(sync_dir.as_path())
                || p.extension().and_then(|e| e.to_str()) != Some("json")
            {
                continue;
            }
            if self
                .asked
                .get(p)
                .is_some_and(|t| now.duration_since(*t) < Duration::from_secs(600))
            {
                continue;
            }
            if n >= MAX_DOWNLOADS {
                break;
            }
            n += 1;
            self.asked.insert(p.clone(), now);
            measure(inner, &format!("sync_download file={}", p.display()));
            dl(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn due_keeps_the_earliest_time_and_a_download_reason() {
        let mut d = Due::default();
        let t0 = Instant::now();
        d.add(Some(vec![1]), Reason::Change, t0 + Duration::from_secs(15));
        // 後の変化で先へ延ばさない（間引き）
        d.add(Some(vec![1]), Reason::Change, t0 + Duration::from_secs(30));
        assert_eq!(d.next(), Some(t0 + Duration::from_secs(15)));
        // 開いた本は早める・ダウンロードを頼めるきっかけを残す
        d.add(Some(vec![1]), Reason::Open, t0);
        d.add(Some(vec![1]), Reason::Scan, t0);
        assert_eq!(d.take(t0, false), vec![(Some(1), Reason::Open)]);
        assert!(d.next().is_none());
        d.add(None, Reason::Scan, t0 + Duration::from_secs(1));
        assert!(d.take(t0, false).is_empty());
        assert_eq!(d.take(t0, true), vec![(None, Reason::Scan)]);
    }
}

//! 表紙の URL スキーム（`tvcover://localhost/<書籍 ID>`。Windows・Android は `http://tvcover.localhost/…`）。
//!
//! - WebView の要求は UI のスレッドに来るので、ここでは列に積むだけにし、裏のスレッド（2 本）で答える。
//! - 列は後から来た要求を先に処理する（LIFO）。グリッドを速くスクロールしたとき、今見えている本の表紙が先に出る。
//! - S4 のキャッシュ（`covers/<書籍 ID>.jpg`）にあれば読んで返し、無ければその場で作って返す（R-008。
//!   「表紙なし」なら 404 を返し、画面は題名入りの代わりの絵を出す）。
//! - URL のパスは書籍 ID として確かめてから使う（`..` 等のファイルのパスにはならない。PLAN §5）。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use tv_core::bookid::BookId;
use tv_core::cover::{COVER_SIZE, CoverCache, CoverState, DEFAULT_MAX_BYTES};
use tv_core::inspect::{self, PdfHandler};
use tv_core::library::Library;

/// 表紙の要求への答え。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverResponse {
    /// JPEG のバイト列。
    Jpeg(Vec<u8>),
    /// 表紙なし（404）。
    NoCover,
    /// ライブラリに無い本（404）。
    NotFound,
    /// URL が書籍 ID でない（400）。
    BadRequest,
    /// 作れなかった（500。次の要求で作り直す）。
    Failed(String),
}

impl CoverResponse {
    /// HTTP の状態の番号。
    pub fn status(&self) -> u16 {
        match self {
            CoverResponse::Jpeg(_) => 200,
            CoverResponse::NoCover | CoverResponse::NotFound => 404,
            CoverResponse::BadRequest => 400,
            CoverResponse::Failed(_) => 500,
        }
    }
}

/// 答えを返す関数（URL スキームの responder を包む）。
pub type Responder = Box<dyn FnOnce(CoverResponse) + Send + 'static>;

struct Job {
    path: String,
    respond: Responder,
}

struct Inner {
    data_dir: PathBuf,
    cache: CoverCache,
    queue: Mutex<VecDeque<Job>>,
    cv: Condvar,
    started: Mutex<bool>,
    pdf: Option<Arc<dyn PdfHandler + Send + Sync>>,
    /// SMB のフォルダの保管場所を作るもの（S10）。
    remote: Mutex<Option<Arc<dyn tv_core::remote::RemoteStorages>>>,
}

/// 表紙を返す仕組み。
#[derive(Clone)]
pub struct CoverService {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for CoverService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoverService")
            .field("data_dir", &self.inner.data_dir)
            .finish_non_exhaustive()
    }
}

/// 裏のスレッドの数。
pub const WORKERS: usize = 2;

/// URL のパス（`/<書籍 ID>` か `/<書籍 ID>.jpg`）から書籍 ID を取る。
pub fn parse_cover_path(path: &str) -> Option<BookId> {
    let p = path.trim_start_matches('/');
    let p = p.strip_suffix(".jpg").unwrap_or(p);
    if p.is_empty() || p.contains('/') || p.contains('\\') || p.contains('%') {
        return None;
    }
    BookId::parse(p).ok()
}

impl CoverService {
    /// `data_dir` のライブラリの表紙を返す仕組みを作る（スレッドは最初の要求で立てる）。
    pub fn new(
        data_dir: &Path,
        pdf: Option<Arc<dyn PdfHandler + Send + Sync>>,
    ) -> tv_core::Result<Self> {
        let cache = CoverCache::new(
            data_dir.join(tv_core::library::COVERS_DIR),
            DEFAULT_MAX_BYTES,
        )?;
        Ok(Self {
            inner: Arc::new(Inner {
                data_dir: data_dir.to_path_buf(),
                cache,
                queue: Mutex::new(VecDeque::new()),
                cv: Condvar::new(),
                started: Mutex::new(false),
                pdf,
                remote: Mutex::new(None),
            }),
        })
    }

    /// SMB のフォルダの本の表紙も作る（S10）。
    pub fn set_remote(&self, remote: Arc<dyn tv_core::remote::RemoteStorages>) {
        if let Ok(mut g) = self.inner.remote.lock() {
            *g = Some(remote);
        }
    }

    /// キャッシュ。
    pub fn cache(&self) -> &CoverCache {
        &self.inner.cache
    }

    /// 要求を列に積む（すぐ戻る）。答えは裏のスレッドから `respond` で返す。
    pub fn request(&self, uri_path: &str, respond: Responder) {
        self.ensure_workers();
        if let Ok(mut q) = self.inner.queue.lock() {
            q.push_back(Job {
                path: uri_path.to_string(),
                respond,
            });
            self.inner.cv.notify_one();
        } else {
            respond(CoverResponse::Failed("Queue lock is poisoned".into()));
        }
    }

    /// 待っている要求の数。
    pub fn pending(&self) -> usize {
        self.inner.queue.lock().map_or(0, |q| q.len())
    }

    fn ensure_workers(&self) {
        let Ok(mut started) = self.inner.started.lock() else {
            return;
        };
        if *started {
            return;
        }
        *started = true;
        for i in 0..WORKERS {
            let inner = Arc::clone(&self.inner);
            let _ = std::thread::Builder::new()
                .name(format!("cover-{i}"))
                .spawn(move || worker(&inner));
        }
    }

    /// 1 つの要求をこのスレッドで処理する（テスト用）。
    pub fn answer_now(&self, uri_path: &str) -> CoverResponse {
        let mut lib = None;
        answer(&self.inner, &mut lib, uri_path)
    }

    /// キャッシュを上限まで整理する（起動の後に裏で呼ぶ）。
    pub fn prune(&self) -> tv_core::Result<tv_core::cover::PruneReport> {
        self.inner.cache.prune()
    }
}

fn worker(inner: &Inner) {
    // スレッドごとにライブラリを開く（SQLite の WAL で、画面の問い合わせ・走査と並べる）
    let mut lib: Option<Library> = None;
    loop {
        let job = {
            let Ok(mut q) = inner.queue.lock() else {
                return;
            };
            loop {
                // 後から来た要求（今見えている本）を先に
                if let Some(j) = q.pop_back() {
                    break j;
                }
                q = match inner.cv.wait(q) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
        };
        let r = answer(inner, &mut lib, &job.path);
        (job.respond)(r);
    }
}

fn read_cached(p: &Path) -> CoverResponse {
    match std::fs::read(p) {
        Ok(b) => CoverResponse::Jpeg(b),
        Err(e) => CoverResponse::Failed(e.to_string()),
    }
}

fn answer(inner: &Inner, lib: &mut Option<Library>, uri_path: &str) -> CoverResponse {
    let Some(id) = parse_cover_path(uri_path) else {
        return CoverResponse::BadRequest;
    };
    match inner.cache.get(&id) {
        Some(CoverState::Cached(p)) => return read_cached(&p),
        Some(CoverState::NoCover) => return CoverResponse::NoCover,
        None => {}
    }
    if lib.is_none() {
        match Library::open(&inner.data_dir) {
            Ok(l) => *lib = Some(l),
            Err(e) => return CoverResponse::Failed(e.to_string()),
        }
    }
    let Some(l) = lib.as_ref() else {
        return CoverResponse::Failed("Cannot open the library".into());
    };
    let entry = match l.entry_by_book_id(&id) {
        Ok(Some(e)) => e,
        Ok(None) => return CoverResponse::NotFound,
        Err(e) => return CoverResponse::Failed(e.to_string()),
    };
    if entry.missing || entry.cloud {
        // 見つからない本・中身が手元に無い本（iCloud。読むとダウンロードが始まる。S10）は作れない
        // （印も置かない。戻れば・ダウンロードされれば作る）
        return CoverResponse::NoCover;
    }
    let remote = inner.remote.lock().ok().and_then(|g| g.clone());
    let pdf: Option<&dyn PdfHandler> = inner.pdf.as_deref().map(|h| h as &dyn PdfHandler);
    let st = inner.cache.get_or_create(&id, || {
        // 書庫の中の本（S8b。R-060）は取り出してから（大きければ一時領域）。SMB の本は保管場所を通す（S10）
        let extract = tv_core::archive::ExtractCache::for_data_dir(&inner.data_dir);
        let (s, rel) = entry.open_storage(
            remote.as_deref(),
            tv_core::archive::MemberLimits::default(),
            Some(&extract),
        )?;
        inspect::cover_image(s, &rel, entry.format, COVER_SIZE, pdf)
    });
    match st {
        Ok(CoverState::Cached(p)) => read_cached(&p),
        Ok(CoverState::NoCover) => CoverResponse::NoCover,
        Err(e) => CoverResponse::Failed(e.to_string()),
    }
}
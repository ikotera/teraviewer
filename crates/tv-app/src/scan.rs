//! ライブラリの走査を裏のスレッドで行う（進み具合と中止。PLAN §1.2 の「UI のスレッドで重い処理をしない」）。
//!
//! - 同時に走るのは 1 つだけ。走っている間に頼まれたら、終わった後にもう 1 回走らせる（フォルダを続けて
//!   足したとき等）。中止したときは、頼まれていた分も走らせない。
//! - 進み具合は 0.1 秒に 1 回まで知らせる（1,000 冊の走査で画面に 1,000 回送らない）。
//! - 走査するのは全部のフォルダか、選んだフォルダだけ（S10a。R-063 の右クリックの「Refresh Folder」・R-064 の ⌘R）。
//!   走っている間に頼まれた分は合わせて（どちらかが全部なら全部）、終わった後に 1 回走らせる。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;
use tv_core::inspect::PdfHandler;
use tv_core::library::{Library, ScanOptions, ScanPhase, ScanReport};
use tv_core::remote::RemoteStorages;

/// 走査の知らせ（画面へのイベント `scan` の中身）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ScanEvent {
    /// 始めた。
    Started {
        /// 走査するフォルダの数。
        folders: usize,
        /// 1 つのフォルダだけを走査するときの、その番号と名前（S10a。画面が「“名前”を確かめています」と出す）。
        folder_id: Option<i64>,
        /// 同上の名前。
        folder_name: Option<String>,
    },
    /// 進み具合。
    Progress {
        /// `listing`（本を探している）か `reading`（読んでいる）。
        phase: &'static str,
        /// 済んだ数。
        done: usize,
        /// 全体の数（`listing` では見つけた数）。
        total: usize,
        /// 今の本（相対パス）。
        current: String,
        /// 今のフォルダの番号（S10a。サイドバーのその項目に印を出す）。
        folder_id: i64,
        /// 今のフォルダの名前。
        folder_name: String,
    },
    /// 終わった。
    Done {
        /// 見つけた本。
        found: usize,
        /// 新しく加えた本。
        added: usize,
        /// 読み直した本。
        updated: usize,
        /// 見つからなくなったので一覧から消した本（S10a。読書の記録は残る）。
        removed: usize,
        /// 届かない（Unavailable）になった本（S10a）。
        unavailable: usize,
        /// 読めなかった本の数。
        errors: usize,
        /// 中止した。
        cancelled: bool,
        /// 中身が手元に無い（iCloud）ので読まずに載せた本（S10）。
        cloud: usize,
        /// 届かなかったフォルダ（SMB がつながらない・外付けのディスクが無い。S10・S10a）。
        unreachable: usize,
        /// 走査したフォルダ（S10a。全部なら `None`）。
        folder_id: Option<i64>,
        /// かかった時間（ミリ秒）。
        ms: u64,
    },
    /// 失敗した（ライブラリを開けない等）。
    Failed {
        /// 理由。
        message: String,
    },
}

/// 知らせを受ける関数。
pub type Emit = Arc<dyn Fn(ScanEvent) + Send + Sync + 'static>;

/// 進み具合を知らせる間隔。
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// 走査する範囲（S10a）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanTarget {
    /// 全部のフォルダ。
    All,
    /// このフォルダだけ（番号）。
    Folders(Vec<i64>),
}

impl ScanTarget {
    /// 1 つのフォルダ。
    pub fn folder(id: i64) -> Self {
        Self::Folders(vec![id])
    }

    /// 2 つの頼みを合わせる（どちらかが全部なら全部、そうでなければ和）。
    pub fn merge(self, other: ScanTarget) -> ScanTarget {
        match (self, other) {
            (Self::Folders(mut a), Self::Folders(b)) => {
                for id in b {
                    if !a.contains(&id) {
                        a.push(id);
                    }
                }
                Self::Folders(a)
            }
            _ => Self::All,
        }
    }
}

#[derive(Default)]
struct Shared {
    /// 走っている（スレッドが終わる直前に、この鍵の中で下ろす）。
    active: bool,
    /// 走っている間に頼まれた範囲（終わった後にもう 1 回走らせる）。
    again: Option<ScanTarget>,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

/// 走査の仕組み。
#[derive(Clone)]
pub struct ScanService {
    data_dir: PathBuf,
    pdf: Option<Arc<dyn PdfHandler + Send + Sync>>,
    /// SMB のフォルダの保管場所を作るもの（S10）。
    remote: Option<Arc<dyn RemoteStorages>>,
    shared: Arc<Mutex<Shared>>,
}

impl std::fmt::Debug for ScanService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScanService")
            .field("data_dir", &self.data_dir)
            .field("running", &self.is_running())
            .finish_non_exhaustive()
    }
}

impl ScanService {
    /// 作る。
    pub fn new(data_dir: &Path, pdf: Option<Arc<dyn PdfHandler + Send + Sync>>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            pdf,
            remote: None,
            shared: Arc::new(Mutex::new(Shared::default())),
        }
    }

    /// SMB のフォルダも走査する（S10）。
    pub fn with_remote(mut self, remote: Arc<dyn RemoteStorages>) -> Self {
        self.remote = Some(remote);
        self
    }

    /// 走っているか。
    pub fn is_running(&self) -> bool {
        self.shared.lock().is_ok_and(|g| g.active)
    }

    /// 全部のフォルダの走査を始める。既に走っていれば、終わった後にもう 1 回走らせる（`false` を返す）。
    pub fn start(&self, emit: Emit) -> bool {
        self.start_target(ScanTarget::All, emit)
    }

    /// 範囲を決めて走査を始める（S10a）。既に走っていれば、範囲を合わせて終わった後にもう 1 回走らせる
    /// （`false` を返す）。
    pub fn start_target(&self, target: ScanTarget, emit: Emit) -> bool {
        let Ok(mut g) = self.shared.lock() else {
            return false;
        };
        if g.active {
            g.again = Some(match g.again.take() {
                Some(t) => t.merge(target),
                None => target,
            });
            return false;
        }
        if let Some(h) = g.handle.take() {
            let _ = h.join(); // 終わる直前のスレッド（active は下ろし済み）
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let c = Arc::clone(&cancel);
        let data_dir = self.data_dir.clone();
        let pdf = self.pdf.clone();
        let remote = self.remote.clone();
        let shared = Arc::clone(&self.shared);
        let spawned = std::thread::Builder::new()
            .name("scan".into())
            .spawn(move || {
                run(
                    &data_dir,
                    pdf.as_deref(),
                    remote.as_deref(),
                    target,
                    &c,
                    &shared,
                    &emit,
                )
            });
        match spawned {
            Ok(handle) => {
                g.active = true;
                g.again = None;
                g.cancel = cancel;
                g.handle = Some(handle);
                true
            }
            Err(_) => false,
        }
    }

    /// 走っている走査を止める（途中までは保存される。頼まれていたもう 1 回も走らせない）。
    pub fn cancel(&self) {
        if let Ok(mut g) = self.shared.lock() {
            g.again = None;
            g.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// 終わるまで待つ（テスト・終了の前）。
    pub fn wait(&self) {
        loop {
            let h = self.shared.lock().ok().and_then(|mut g| g.handle.take());
            match h {
                Some(h) => {
                    let _ = h.join();
                }
                None => return,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    data_dir: &Path,
    pdf: Option<&(dyn PdfHandler + Send + Sync)>,
    remote: Option<&dyn RemoteStorages>,
    mut target: ScanTarget,
    cancel: &AtomicBool,
    shared: &Mutex<Shared>,
    emit: &Emit,
) {
    let finish = || {
        if let Ok(mut g) = shared.lock() {
            g.active = false;
            g.again = None;
        }
    };
    loop {
        let t0 = Instant::now();
        let lib = match Library::open(data_dir) {
            Ok(l) => l,
            Err(e) => {
                finish();
                emit(ScanEvent::Started {
                    folders: 0,
                    folder_id: None,
                    folder_name: None,
                });
                emit(ScanEvent::Failed {
                    message: crate::strings::core_error(e),
                });
                return;
            }
        };
        let folders = match lib.folders() {
            Ok(v) => v
                .into_iter()
                .filter(|f| match &target {
                    ScanTarget::All => true,
                    ScanTarget::Folders(ids) => ids.contains(&f.id),
                })
                .collect::<Vec<_>>(),
            Err(e) => {
                finish();
                emit(ScanEvent::Failed {
                    message: crate::strings::core_error(e),
                });
                return;
            }
        };
        let names: Vec<String> = folders
            .iter()
            .map(|f| crate::books::FolderDto::from(f).name)
            .collect();
        let single = match &target {
            ScanTarget::Folders(ids) if ids.len() == 1 && folders.len() == 1 => Some(folders[0].id),
            _ => None,
        };
        emit(ScanEvent::Started {
            folders: folders.len(),
            folder_id: single,
            folder_name: single.and_then(|_| names.first().cloned()),
        });
        // 書庫の中の大きな EPUB・PDF を取り出す一時領域（S8b。R-060）
        let extract = tv_core::archive::ExtractCache::for_data_dir(data_dir);
        let opts = ScanOptions {
            pdf: pdf.map(|h| h as &dyn PdfHandler),
            extract: Some(&extract),
            remote,
            ..ScanOptions::default()
        };
        let mut last: Option<Instant> = None;
        let mut total = ScanReport::default();
        let mut failed = None;
        for (f, name) in folders.iter().zip(&names) {
            let r = lib.scan_folder(f, &opts, cancel, &mut |p| {
                if last.is_some_and(|l| l.elapsed() < PROGRESS_INTERVAL) {
                    return;
                }
                last = Some(Instant::now());
                emit(ScanEvent::Progress {
                    phase: match p.phase {
                        ScanPhase::Listing => "listing",
                        ScanPhase::Reading => "reading",
                    },
                    done: p.done,
                    total: p.total,
                    current: p.current.to_string(),
                    folder_id: f.id,
                    folder_name: name.clone(),
                });
            });
            match r {
                Ok(rep) => {
                    total.add(rep);
                    if total.cancelled {
                        break;
                    }
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        drop(lib);
        let (ev, cancelled) = match failed {
            None => (
                ScanEvent::Done {
                    found: total.found,
                    added: total.added,
                    updated: total.updated,
                    removed: total.removed,
                    unavailable: total.unavailable,
                    errors: total.errors.len().saturating_sub(total.unreachable),
                    cancelled: total.cancelled,
                    cloud: total.cloud,
                    unreachable: total.unreachable,
                    folder_id: single,
                    ms: u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX),
                },
                total.cancelled,
            ),
            Some(e) => (
                ScanEvent::Failed {
                    message: crate::strings::core_error(e),
                },
                true,
            ),
        };
        // もう 1 回走らせるかは、start() と同じ鍵の中で決める（頼みを取りこぼさない）
        let again = match shared.lock() {
            Ok(mut g) => {
                let again = if cancelled { None } else { g.again.take() };
                g.again = None;
                if again.is_none() {
                    g.active = false;
                }
                again
            }
            Err(_) => None,
        };
        emit(ev);
        match again {
            Some(t) => target = t,
            None => return,
        }
    }
}

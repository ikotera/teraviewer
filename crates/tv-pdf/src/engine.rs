//! PDFium を 1 本の専用スレッドに閉じ込める（PDFium はスレッド安全でない。PLAN §5）。
//!
//! - PDFium の関数の束縛はプロセスに 1 つ（`pdfium-render` の決まり）なので、エンジンも 1 つにする
//!   （[`engine`]）。最初に呼んだときにライブラリを探して読み込み、スレッド「pdfium」を立てる。
//! - 開いた文書はそのスレッドの中の表に置き、外には番号（[`crate::PdfDoc`]）だけを渡す。
//! - 依頼（[`Job`]）には締め切りを付ける。呼んだ側は締め切りで待つのをやめて
//!   [`Error::Timeout`] を返し、スレッドは締め切りを過ぎた依頼を始めずに捨てる。PDFium の描画は
//!   途中で止められないので、始まった描画は終わるまで次の依頼が待つ（画素数の上限で長さを抑える）。
//! - `pdfium-render` の中で panic しても、スレッドは止めずにその依頼だけを失敗にする。

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::time::{Duration, Instant};

use pdfium_render::prelude::*;
use tv_core::storage::ReadSeek;
use tv_core::{Error, Result};

use crate::ops;
use crate::types::DocInfo;

/// ライブラリを指す環境変数（ファイルか、`libpdfium.dylib` のあるフォルダ）。
pub const LIBRARY_ENV: &str = "TERAVIEWER_PDFIUM";

/// 文書を相手にする処理（PDFium のスレッドで動く）。
pub(crate) type DocFn = Box<dyn for<'a> FnOnce(&PdfDocument<'a>) + Send>;

/// PDF の読み出し元。
pub(crate) enum Source {
    Bytes(Vec<u8>),
    Reader(Box<dyn ReadSeek>),
}

enum Job {
    Open {
        id: u64,
        source: Source,
        password: Option<String>,
        max_pages: usize,
        deadline: Instant,
        reply: SyncSender<Result<DocInfo>>,
    },
    Close {
        id: u64,
    },
    Call {
        id: u64,
        deadline: Instant,
        f: DocFn,
    },
}

/// PDFium の専用スレッドへの窓口（プロセスに 1 つ。[`engine`] で得る）。
pub struct PdfEngine {
    tx: Sender<Job>,
    next_id: AtomicU64,
    library: PathBuf,
}

static ENGINE: OnceLock<std::result::Result<PdfEngine, String>> = OnceLock::new();

/// エンジン（初回にライブラリを探して読み込む）。ライブラリが無ければ [`Error::Library`]。
pub fn engine() -> Result<&'static PdfEngine> {
    ENGINE
        .get_or_init(|| PdfEngine::start(&find_library()?))
        .as_ref()
        .map_err(|m| Error::Library(m.clone()))
}

/// ライブラリの候補（探す順）。
///
/// 1. 環境変数 `TERAVIEWER_PDFIUM`（ファイル、またはそれを含むフォルダ）
/// 2. 実行ファイルの `../Frameworks/libpdfium.dylib`（.app の中。S5 で同梱する）
/// 3. 実行ファイルと同じフォルダ
/// 4. このリポジトリの `vendor/pdfium/lib/`（`scripts/fetch_pdfium.sh` の置き場所。開発用）
pub fn library_candidates() -> Vec<PathBuf> {
    let name = Pdfium::pdfium_platform_library_name();
    let mut v = Vec::new();
    if let Some(p) = std::env::var_os(LIBRARY_ENV) {
        let p = PathBuf::from(p);
        if p.is_dir() {
            v.push(p.join(&name));
        } else {
            v.push(p);
        }
        // 環境変数を指定したときは、そこだけを見る（取り違えを避ける）
        return v;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        v.push(dir.join("../Frameworks").join(&name));
        v.push(dir.join(&name));
    }
    v.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/pdfium/lib")
            .join(&name),
    );
    v
}

/// ライブラリを探す。
pub fn find_library() -> std::result::Result<PathBuf, String> {
    let c = library_candidates();
    c.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
        let list: Vec<String> = c.iter().map(|p| p.display().to_string()).collect();
        format!(
            "PDFium のライブラリが見つからない（scripts/fetch_pdfium.sh で取るか、{LIBRARY_ENV} で場所を指す）。探した場所: {}",
            list.join("、")
        )
    })
}

impl PdfEngine {
    fn start(library: &Path) -> std::result::Result<Self, String> {
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let lib = library.to_path_buf();
        std::thread::Builder::new()
            .name("pdfium".into())
            .spawn(move || worker(&lib, rx, ready_tx))
            .map_err(|e| format!("PDFium のスレッドを立てられない: {e}"))?;
        match ready_rx.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(())) => Ok(Self {
                tx,
                next_id: AtomicU64::new(1),
                library: library.to_path_buf(),
            }),
            Ok(Err(m)) => Err(m),
            Err(_) => Err("PDFium の初期化が 30 秒で終わらない".into()),
        }
    }

    /// 読み込んだライブラリの場所。
    pub fn library(&self) -> &Path {
        &self.library
    }

    pub(crate) fn open(
        &self,
        source: Source,
        password: Option<String>,
        max_pages: usize,
        timeout: Duration,
    ) -> Result<(u64, DocInfo)> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, rx) = mpsc::sync_channel(1);
        let deadline = Instant::now() + timeout;
        self.tx
            .send(Job::Open {
                id,
                source,
                password,
                max_pages,
                deadline,
                reply,
            })
            .map_err(|_| Error::Library("PDFium のスレッドが止まっている".into()))?;
        let info = wait(&rx, timeout, "PDF を開く")??;
        Ok((id, info))
    }

    pub(crate) fn close(&self, id: u64) {
        let _ = self.tx.send(Job::Close { id });
    }

    /// 文書に対する処理を PDFium のスレッドで行い、結果を待つ。
    pub(crate) fn call<T, F>(&self, id: u64, timeout: Duration, what: &str, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: for<'a> FnOnce(&PdfDocument<'a>) -> Result<T> + Send + 'static,
    {
        let (reply, rx) = mpsc::sync_channel(1);
        let deadline = Instant::now() + timeout;
        let job: DocFn = Box::new(move |d: &PdfDocument<'_>| {
            let _ = reply.send(f(d));
        });
        self.tx
            .send(Job::Call {
                id,
                deadline,
                f: job,
            })
            .map_err(|_| Error::Library("PDFium のスレッドが止まっている".into()))?;
        wait(&rx, timeout, what)?
    }
}

fn wait<T>(rx: &Receiver<T>, timeout: Duration, what: &str) -> Result<T> {
    match rx.recv_timeout(timeout) {
        Ok(v) => Ok(v),
        Err(RecvTimeoutError::Timeout) => Err(Error::Timeout(format!(
            "{what}（{:.1} 秒）",
            timeout.as_secs_f64()
        ))),
        // 締め切りを過ぎて捨てられた・文書が閉じられた・処理が panic した
        Err(RecvTimeoutError::Disconnected) => Err(Error::Cancelled),
    }
}

fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "（不明）".into())
}

fn worker(lib: &Path, rx: Receiver<Job>, ready: SyncSender<std::result::Result<(), String>>) {
    let bindings = match Pdfium::bind_to_library(lib) {
        Ok(b) => b,
        Err(e) => {
            let _ = ready.send(Err(format!(
                "PDFium のライブラリを読み込めない（{}）: {e:?}",
                lib.display()
            )));
            return;
        }
    };
    let pdfium = Pdfium::new(bindings);
    let _ = ready.send(Ok(()));
    let mut docs: HashMap<u64, PdfDocument<'_>> = HashMap::new();
    for job in rx {
        match job {
            Job::Open {
                id,
                source,
                password,
                max_pages,
                deadline,
                reply,
            } => {
                if Instant::now() > deadline {
                    continue;
                }
                let r = catch_unwind(AssertUnwindSafe(|| -> Result<_> {
                    let pw = password.as_deref();
                    let doc = match source {
                        Source::Bytes(b) => pdfium.load_pdf_from_byte_vec(b, pw),
                        Source::Reader(r) => pdfium.load_pdf_from_reader(r, pw),
                    }
                    .map_err(|e| ops::map_err(e, password.is_some()))?;
                    let info = ops::doc_info(&doc, max_pages)?;
                    Ok((doc, info))
                }));
                let r = r.unwrap_or_else(|p| {
                    Err(Error::Corrupt(format!(
                        "PDFium の処理で panic: {}",
                        panic_message(p.as_ref())
                    )))
                });
                match r {
                    Ok((doc, info)) => {
                        // 呼んだ側が待つのをやめていたら、開いた文書をすぐ捨てる
                        if reply.send(Ok(info)).is_ok() {
                            docs.insert(id, doc);
                        }
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            Job::Close { id } => {
                docs.remove(&id);
            }
            Job::Call { id, deadline, f } => {
                if Instant::now() > deadline {
                    continue; // f を捨てると、呼んだ側の受け口は切れる
                }
                if let Some(d) = docs.get(&id) {
                    // panic したら f の中の返信の口が捨てられ、呼んだ側は Cancelled になる
                    let _ = catch_unwind(AssertUnwindSafe(|| f(d)));
                }
            }
        }
    }
}

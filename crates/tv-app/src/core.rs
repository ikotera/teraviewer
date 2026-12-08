//! アプリの中身（Tauri に依存しない部分。単体テストはここを呼ぶ）。
//!
//! ライブラリの接続は 1 つを `Mutex` で守り、画面のコマンド（一覧・フォルダ・開く）が使う。
//! 走査（[`ScanService`]）と表紙（[`CoverService`]）は自分のスレッドで別の接続を開く（SQLite の WAL）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tv_core::inspect::PdfHandler;
use tv_core::library::Library;
use tv_core::{Error, Result};

use crate::books::{self, FolderDto, ListQuery, ListResult};
use crate::covers::CoverService;
use crate::scan::ScanService;
use crate::state::{EnvOverrides, StateStore};

/// 読書の窓に渡す本の情報。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReaderInfo {
    /// 行の番号。
    pub row: i64,
    /// 書籍 ID。
    pub id: String,
    /// 題名。
    pub title: String,
    /// 著者。
    pub authors: Option<String>,
    /// 種類。
    pub kind: &'static str,
    /// ページ数。
    pub pages: Option<u32>,
    /// 絶対パス。
    pub path: String,
    /// 開いた時刻（UNIX 時間のミリ秒）。
    pub opened: i64,
}

/// アプリの中身。
pub struct AppCore {
    /// データの場所。
    pub data_dir: PathBuf,
    lib: Mutex<Library>,
    /// 表紙。
    pub covers: CoverService,
    /// 走査。
    pub scan: ScanService,
    /// 画面の状態の記憶。
    pub state: StateStore,
    /// 確認・計測用の環境変数。
    pub env: EnvOverrides,
}

impl std::fmt::Debug for AppCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppCore")
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

/// PDF を読む仕組み（PDFium のライブラリが見つかれば。読み込むのは最初に PDF を読むとき）。
pub fn pdf_handler() -> Option<Arc<dyn PdfHandler + Send + Sync>> {
    tv_pdf::find_library()
        .ok()
        .map(|_| Arc::new(tv_pdf::PdfiumHandler::default()) as Arc<dyn PdfHandler + Send + Sync>)
}

impl AppCore {
    /// データの場所のライブラリを開く。
    pub fn open(
        data_dir: &Path,
        env: EnvOverrides,
        pdf: Option<Arc<dyn PdfHandler + Send + Sync>>,
    ) -> Result<Self> {
        let lib = Library::open(data_dir)?;
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            lib: Mutex::new(lib),
            covers: CoverService::new(data_dir, pdf.clone())?,
            scan: ScanService::new(data_dir, pdf),
            state: StateStore::load(data_dir),
            env,
        })
    }

    fn with_lib<T>(&self, f: impl FnOnce(&Library) -> Result<T>) -> Result<T> {
        let g = self
            .lib
            .lock()
            .map_err(|_| Error::Io(std::io::Error::other("ライブラリの鍵が壊れた")))?;
        f(&g)
    }

    /// 本の一覧。
    pub fn list_books(&self, q: &ListQuery) -> Result<ListResult> {
        self.with_lib(|l| books::list(l, Some(self.covers.cache()), q))
    }

    /// フォルダの一覧。
    pub fn folders(&self) -> Result<Vec<FolderDto>> {
        self.with_lib(|l| Ok(l.folders()?.iter().map(FolderDto::from).collect()))
    }

    /// フォルダを加える（走査は呼ぶ側が始める）。
    pub fn add_folder(&self, path: &Path) -> Result<FolderDto> {
        self.with_lib(|l| Ok(FolderDto::from(&l.add_folder(path)?)))
    }

    /// フォルダを外す（本の行は消えるが、読書の記録・本のファイルは残る）。
    pub fn remove_folder(&self, id: i64) -> Result<bool> {
        self.with_lib(|l| l.remove_folder(id))
    }

    /// 本を開く: 開いた時刻を記録し、読書の窓に渡す情報を返す。
    pub fn open_book(&self, row: i64) -> Result<ReaderInfo> {
        self.with_lib(|l| {
            let e = l
                .entry_by_row(row)?
                .ok_or_else(|| Error::NotFound(format!("ライブラリに無い本: {row}")))?;
            let now = tv_core::fsutil::now_ms();
            l.mark_opened(&e.book_id, now)?;
            Ok(ReaderInfo {
                row: e.row,
                id: e.book_id.as_str().to_string(),
                title: e.title,
                authors: e.authors,
                kind: e.format.as_str(),
                pages: e.pages,
                path: e.path.display().to_string(),
                opened: now,
            })
        })
    }
}

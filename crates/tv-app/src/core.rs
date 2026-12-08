//! アプリの中身（Tauri に依存しない部分。単体テストはここを呼ぶ）。
//!
//! ライブラリの接続は 1 つを `Mutex` で守り、画面のコマンド（一覧・フォルダ・開く）が使う。
//! 走査（[`ScanService`]）と表紙（[`CoverService`]）は自分のスレッドで別の接続を開く（SQLite の WAL）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tv_core::inspect::{BookFormat, PdfHandler};
use tv_core::library::Library;
use tv_core::record::{BookSettings, Locator, PageLayout, ReadingDirection};
use tv_core::view::PageDims;
use tv_core::{Error, Result};

use crate::books::{self, FolderDto, ListQuery, ListResult};
use crate::covers::CoverService;
use crate::reader::{self, EffectiveSettings, LayoutDto, ReaderService};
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
    /// 読書の窓の本とページの要求（S6）。
    pub reader: ReaderService,
    device: Mutex<Option<String>>,
}

/// 読書の窓に渡すもの（開いた本の情報と、画像の本ならページの情報）。
#[derive(Debug, Clone, Serialize)]
pub struct ReaderBoot {
    /// 本の情報。
    #[serde(flatten)]
    pub info: ReaderInfo,
    /// 窓の本の番号（画像の本だけ。EPUB・PDF は S7・S8 まで仮の画面）。
    pub sid: Option<u64>,
    /// ページ数（画像の本）。
    pub page_count: usize,
    /// 最初に出すページ（読書位置。無ければ 0）。
    pub start_page: usize,
    /// 最初に出すページの中の縦の位置（0〜1。連続スクロール）。
    pub start_y: f64,
    /// 表示設定（既定を当てたもの）。
    pub settings: Option<EffectiveSettings>,
    /// 分かっている寸法。
    pub dims: Vec<PageDims>,
    /// 開けなかった理由。
    pub error: Option<String>,
}

/// 画面が変えた表示設定（変えた項目だけ。`layout` の `"auto"` は自動に戻す）。
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct SettingsPatch {
    /// `single`・`spread`・`continuous`・`auto`。
    pub layout: Option<String>,
    /// `rtl`・`ltr`。
    pub direction: Option<String>,
    /// 表紙を単独にする。
    pub cover_single: Option<bool>,
    /// 余白の自動削除。
    pub crop: Option<bool>,
}

/// 画像の本か（S6 で読める種類）。
pub fn is_image_book(f: BookFormat) -> bool {
    matches!(
        f,
        BookFormat::Zip | BookFormat::Rar | BookFormat::Folder | BookFormat::Image
    )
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
            reader: ReaderService::new(),
            device: Mutex::new(None),
        })
    }

    /// この端末の ID（読書位置・表示設定を書くとき。初めてなら作る）。
    fn device_id(&self) -> Result<String> {
        let mut g = self
            .device
            .lock()
            .map_err(|_| Error::Io(std::io::Error::other("端末の鍵が壊れた")))?;
        if let Some(d) = g.as_ref() {
            return Ok(d.clone());
        }
        let name = if self.data_dir.join(tv_core::device::DEVICE_FILE).exists() {
            None
        } else {
            host_name()
        };
        let d = tv_core::device::load_or_create(&self.data_dir, name.as_deref())?;
        *g = Some(d.id.clone());
        Ok(d.id)
    }

    /// 本を開く: 開いた時刻を記録し、画像の本なら窓の本を作る（ページの寸法の全体は呼ぶ側が裏で読む）。
    pub fn open_reader(&self, row: i64) -> Result<ReaderBoot> {
        let info = self.open_book(row)?;
        let format = BookFormat::parse(info.kind).unwrap_or(BookFormat::Epub);
        let mut boot = ReaderBoot {
            info,
            sid: None,
            page_count: 0,
            start_page: 0,
            start_y: 0.0,
            settings: None,
            dims: Vec::new(),
            error: None,
        };
        if !is_image_book(format) {
            return Ok(boot);
        }
        let id = tv_core::bookid::BookId::parse(&boot.info.id)?;
        let (pos, settings) = self.with_lib(|l| Ok((l.position(&id)?, l.settings(&id)?)))?;
        let source = match reader::open_image_source(Path::new(&boot.info.path)) {
            Ok(s) => s,
            Err(e) => {
                boot.error = Some(e.to_string());
                return Ok(boot);
            }
        };
        let n = source.page_count();
        let (start, y) = match (self.env.page, pos.map(|p| p.locator)) {
            (Some(p), _) => (p.min(n.saturating_sub(1)), 0.0),
            (None, Some(Locator::Page { page, y, .. })) => {
                ((page as usize).min(n.saturating_sub(1)), y)
            }
            _ => (0, 0.0),
        };
        let sess = self
            .reader
            .open_session(row, id, source, settings.unwrap_or_default(), start);
        boot.sid = Some(sess.id);
        boot.page_count = n;
        boot.start_page = start;
        boot.start_y = y;
        boot.settings = Some(sess.effective());
        boot.dims = sess.dims();
        Ok(boot)
    }

    /// 並べ方を計算する（窓の大きさは CSS の画素。`page_bytes` は画面の 1 ページの画像の見積もり）。
    pub fn reader_layout(
        &self,
        sid: u64,
        view_w: f64,
        view_h: f64,
        page_bytes: usize,
    ) -> Result<LayoutDto> {
        let s = self
            .reader
            .session(sid)
            .ok_or_else(|| Error::NotFound(format!("読書の窓が無い: {sid}")))?;
        Ok(reader::compute_layout(
            &s.dims(),
            s.effective(),
            view_w,
            view_h,
            page_bytes,
            s.probed(),
        ))
    }

    /// 読書位置を書く（ページ・ページの中の縦の位置）。
    pub fn save_position(&self, sid: u64, page: usize, y: f64) -> Result<()> {
        let s = self
            .reader
            .session(sid)
            .ok_or_else(|| Error::NotFound(format!("読書の窓が無い: {sid}")))?;
        let n = s.page_count();
        let page = page.min(n.saturating_sub(1));
        s.page
            .store(page as u64, std::sync::atomic::Ordering::Relaxed);
        let device = self.device_id()?;
        let loc = Locator::Page {
            page: u32::try_from(page).unwrap_or(u32::MAX),
            x: None,
            y: if y.is_finite() {
                y.clamp(0.0, 1.0)
            } else {
                0.0
            },
        };
        let progress = tv_core::view::progress(page, n);
        self.with_lib(|l| {
            l.set_position(&s.book_id, loc, progress, &device)
                .map(|_| ())
        })
    }

    /// 表示設定を変えて書く。変えた後の設定（既定を当てたもの）を返す。
    pub fn save_settings(&self, sid: u64, patch: &SettingsPatch) -> Result<EffectiveSettings> {
        let s = self
            .reader
            .session(sid)
            .ok_or_else(|| Error::NotFound(format!("読書の窓が無い: {sid}")))?;
        let values = {
            let mut g = s
                .settings
                .lock()
                .map_err(|_| Error::Io(std::io::Error::other("設定の鍵が壊れた")))?;
            if let Some(l) = &patch.layout {
                g.layout = match l.as_str() {
                    "single" => Some(PageLayout::Single),
                    "spread" => Some(PageLayout::Spread),
                    "continuous" => Some(PageLayout::Continuous),
                    "auto" => None,
                    _ => return Err(Error::Corrupt(format!("知らない並べ方: {l}"))),
                };
            }
            if let Some(d) = &patch.direction {
                g.direction = Some(match d.as_str() {
                    "rtl" => ReadingDirection::Rtl,
                    "ltr" => ReadingDirection::Ltr,
                    _ => return Err(Error::Corrupt(format!("知らない開き: {d}"))),
                });
            }
            if let Some(c) = patch.cover_single {
                g.cover_single = Some(c);
            }
            if let Some(c) = patch.crop {
                g.crop = Some(c);
            }
            g.clone()
        };
        let device = self.device_id()?;
        let written: BookSettings =
            self.with_lib(|l| l.set_settings(&s.book_id, &values, &device))?;
        if let Ok(mut g) = s.settings.lock() {
            *g = written;
        }
        Ok(s.effective())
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

    /// 本を開いた時刻を記録し、読書の窓に渡す情報を返す。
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

fn host_name() -> Option<String> {
    let out = std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

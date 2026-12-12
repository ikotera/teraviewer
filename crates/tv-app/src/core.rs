//! アプリの中身（Tauri に依存しない部分。単体テストはここを呼ぶ）。
//!
//! ライブラリの接続は 1 つを `Mutex` で守り、画面のコマンド（一覧・フォルダ・開く）が使う。
//! 走査（[`ScanService`]）と表紙（[`CoverService`]）は自分のスレッドで別の接続を開く（SQLite の WAL）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tv_core::inspect::{BookFormat, PdfHandler};
use tv_core::library::Library;
use tv_core::record::{
    BookSettings, Highlight, HighlightAnchor, Locator, PageLayout, ReadingDirection,
};
use tv_core::view::PageDims;
use tv_core::{Error, Result};

use crate::books::{self, FolderDto, ListQuery, ListResult};
use crate::covers::CoverService;
use crate::epub::{self, EpubBoot, EpubService, EpubSettings, EpubSettingsPatch, EpubStart};
use crate::pdf::{PdfBook, PdfBoot, PdfService, PdfSource};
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
    /// 絶対パス（書庫の中の本は書庫のパス）。
    pub path: String,
    /// 書庫の中の本なら、書庫の中の名前（S8b。R-060）。
    pub member: Option<String>,
    /// フォルダの場所（絶対パスか SMB の URL。S10）。
    pub folder: String,
    /// フォルダの中の相対パス（書庫の中の本は `<書庫>//<項目>`。S10）。
    pub rel: String,
    /// ライブラリのフォルダの番号（S11。同期するフォルダ）。
    pub folder_id: i64,
    /// SMB のフォルダの本（S10）。
    pub remote: bool,
    /// 開いた時刻（UNIX 時間のミリ秒）。
    pub opened: i64,
}

/// フォルダを外す前の確認の窓に出すこと（S10a）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRemoval {
    /// 番号。
    pub id: i64,
    /// 表示名。
    pub name: String,
    /// SMB のフォルダ。
    pub remote: bool,
    /// キーチェーンのパスワードを消す選択肢を出すときのアカウント（SMB の名前つきで、ほかのフォルダと共有しない）。
    pub account: Option<String>,
}

/// フォルダを外した結果（S10a）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FolderRemoved {
    /// 外した（無い番号なら偽）。
    pub removed: bool,
    /// キーチェーンのパスワードを消した。
    pub password_deleted: bool,
    /// キーチェーンのパスワードを消せなかった（フォルダは外れている）。
    pub password_failed: bool,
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
    /// EPUB の読書の窓の本と資源の要求（S7）。
    pub epub: EpubService,
    /// PDF の窓の本（S8。描画は `reader` の列を通る）。
    pub pdf: PdfService,
    /// 書庫の中の大きな EPUB・PDF を取り出す一時領域（S8b。R-060）。SMB の rar もここ（S10）。
    pub extract: tv_core::archive::ExtractCache,
    /// SMB の接続とパスワード（S10）。
    pub remote: Arc<crate::remote::RemoteService>,
    /// 端末間の同期（S11。R-006）。
    pub sync: crate::sync_svc::SyncService,
    device: Mutex<Option<String>>,
}

/// 読書の窓に渡すもの（開いた本の情報と、画像の本ならページの情報）。
#[derive(Debug, Clone, Serialize)]
pub struct ReaderBoot {
    /// 本の情報。
    #[serde(flatten)]
    pub info: ReaderInfo,
    /// 窓の本の番号（画像の本と PDF。EPUB は `epub.sid`）。
    pub sid: Option<u64>,
    /// ページ数（画像の本・PDF）。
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
    /// EPUB の本の情報（S7。EPUB のときだけ）。
    pub epub: Option<EpubBoot>,
    /// PDF の情報（S8。PDF のときだけ。パスワードが要るときは `locked`）。
    pub pdf: Option<PdfBoot>,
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
    /// 余白の自動削除のときの白いパッド（S8b。R-058）。
    pub crop_pad: Option<tv_core::record::CropPad>,
    /// 窓いっぱいに表示する（S8b。R-056）。
    pub fill: Option<bool>,
    /// 色調補正とフィルター（S9。R-032・R-033。すべて 0 なら補正を消す）。
    pub adjust: Option<tv_core::adjust::ImageAdjust>,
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
        Self::open_with_passwords(data_dir, env, pdf, Arc::new(crate::remote::Keychain))
    }

    /// パスワードの置き場所を渡して開く（試験はキーチェーンの代わりにメモリを渡す。S10a）。
    pub fn open_with_passwords(
        data_dir: &Path,
        env: EnvOverrides,
        pdf: Option<Arc<dyn PdfHandler + Send + Sync>>,
        passwords: Arc<dyn crate::remote::PasswordStore>,
    ) -> Result<Self> {
        let lib = Library::open(data_dir)?;
        let remote = Arc::new(crate::remote::RemoteService::new(passwords));
        let covers = CoverService::new(data_dir, pdf.clone())?;
        covers.set_remote(Arc::clone(&remote) as Arc<dyn tv_core::remote::RemoteStorages>);
        let state = StateStore::load(data_dir);
        let saved = state.get();
        // iCloud Drive の手元に無い同期ファイルのダウンロードを頼む（済むのは待たない。S11）
        let downloader: crate::sync_svc::Downloader = Arc::new(|p: &Path| {
            let _ = tv_mac::cloud::start_download(p);
        });
        let sync = crate::sync_svc::SyncService::new(
            data_dir,
            Some(Arc::clone(&remote) as Arc<dyn tv_core::remote::RemoteStorages>),
            Some(downloader),
            saved.sync,
            saved.sync_last,
            env.measure,
        );
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            lib: Mutex::new(lib),
            covers,
            scan: ScanService::new(data_dir, pdf)
                .with_remote(Arc::clone(&remote) as Arc<dyn tv_core::remote::RemoteStorages>),
            remote,
            sync,
            state,
            env,
            reader: ReaderService::new(),
            epub: EpubService::new(),
            pdf: PdfService::default(),
            extract: tv_core::archive::ExtractCache::for_data_dir(data_dir),
            device: Mutex::new(None),
        })
    }

    /// この端末の ID（読書位置・表示設定を書くとき。初めてなら作る）。
    fn device_id(&self) -> Result<String> {
        let mut g = self
            .device
            .lock()
            .map_err(|_| Error::Io(std::io::Error::other("Device state lock is poisoned")))?;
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
    /// 開けたら、その本のフォルダの同期を頼む（S11。ほかの端末の新しい位置は窓に知らせる）。
    pub fn open_reader(&self, row: i64) -> Result<ReaderBoot> {
        let boot = self.open_reader_inner(row)?;
        self.note_opened(&boot);
        Ok(boot)
    }

    /// 開けた本を同期に知らせる（窓のラベルは `reader-<行>`）。
    fn note_opened(&self, boot: &ReaderBoot) {
        if boot.error.is_some() || (boot.sid.is_none() && boot.epub.is_none()) {
            return;
        }
        if let Ok(id) = tv_core::bookid::BookId::parse(&boot.info.id) {
            let baseline = self
                .with_lib(|l| l.position(&id))
                .ok()
                .flatten()
                .map_or(0, |p| p.updated_at);
            self.sync.book_opened(crate::sync_svc::OpenBook::new(
                reader_label(boot.info.row),
                id,
                boot.info.folder_id,
                baseline,
            ));
        }
    }

    fn open_reader_inner(&self, row: i64) -> Result<ReaderBoot> {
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
            epub: None,
            pdf: None,
        };
        if format == BookFormat::Epub {
            return self.open_epub_reader(row, boot);
        }
        if format == BookFormat::Pdf {
            return self.open_pdf_reader(row, boot, None);
        }
        if !is_image_book(format) {
            return Ok(boot);
        }
        let id = tv_core::bookid::BookId::parse(&boot.info.id)?;
        let (pos, settings) = self.with_lib(|l| Ok((l.position(&id)?, l.settings(&id)?)))?;
        let opened = if boot.info.remote {
            // SMB の本（S10）: 保管場所を通して開く（rar は一時領域に取り出す）
            self.book_storage(&boot.info)
                .and_then(|(s, rel)| reader::open_image_source_in(s, &rel))
        } else {
            reader::open_image_source(Path::new(&boot.info.path))
        };
        let source = match opened {
            Ok(s) => s,
            Err(e) => {
                boot.error = Some(crate::strings::core_error(e));
                return Ok(boot);
            }
        };
        let n = source.page_count();
        let (start, y) = self.start_of(pos, n);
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

    /// 本の保管場所とその中のパス（書庫の中の本は取り出す。小さければメモリ、大きければ一時領域。S8b）。
    pub fn book_storage(
        &self,
        info: &ReaderInfo,
    ) -> Result<(Arc<dyn tv_core::storage::Storage>, String)> {
        if info.remote {
            let st = tv_core::remote::open_location(
                &info.folder,
                Some(self.remote.as_ref() as &dyn tv_core::remote::RemoteStorages),
            )?;
            return tv_core::archive::open_book_in(
                st,
                &info.rel,
                tv_core::archive::MemberLimits::default(),
                Some(&self.extract),
            );
        }
        tv_core::archive::open_book_at(
            Path::new(&info.path),
            info.member.as_deref(),
            tv_core::archive::MemberLimits::default(),
            Some(&self.extract),
        )
    }

    /// 読書位置から最初に出すページと縦の位置（`TERAVIEWER_PAGE` が優先）。
    fn start_of(&self, pos: Option<tv_core::record::ReadingPosition>, n: usize) -> (usize, f64) {
        match (self.env.page, pos.map(|p| p.locator)) {
            (Some(p), _) => (p.min(n.saturating_sub(1)), 0.0),
            (None, Some(Locator::Page { page, y, .. })) => {
                ((page as usize).min(n.saturating_sub(1)), y)
            }
            _ => (0, 0.0),
        }
    }

    /// PDF の窓の本を作る（S8）。パスワードが要れば `pdf.locked` を立てて返す（窓がパスワードを尋ねる）。
    /// パスワードは開くのに使うだけで保存しない。開けなければ理由を入れて返す。
    pub fn open_pdf_reader(
        &self,
        row: i64,
        mut boot: ReaderBoot,
        password: Option<&str>,
    ) -> Result<ReaderBoot> {
        let id = tv_core::bookid::BookId::parse(&boot.info.id)?;
        let (pos, settings) = self.with_lib(|l| Ok((l.position(&id)?, l.settings(&id)?)))?;
        let opts = tv_pdf::OpenOptions {
            password: password.map(str::to_string),
            ..tv_pdf::OpenOptions::default()
        };
        let opened = if boot.info.member.is_some() || boot.info.remote {
            self.book_storage(&boot.info)
                .and_then(|(s, rel)| tv_pdf::PdfDoc::open(s.as_ref(), &rel, &opts))
        } else {
            tv_pdf::PdfDoc::open_local(Path::new(&boot.info.path), &opts)
        };
        let doc = match opened {
            Ok(d) => Arc::new(d),
            Err(Error::Password(_)) => {
                boot.pdf = Some(PdfBoot::locked(password.is_some()));
                return Ok(boot);
            }
            Err(e) => {
                boot.error = Some(crate::strings::core_error(e));
                return Ok(boot);
            }
        };
        if doc.page_count() == 0 {
            boot.error = Some(crate::strings::core_error(Error::Empty));
            return Ok(boot);
        }
        // 同じ本の古い窓の本（パスワードを入れ直した等）は閉じる
        for old in self.reader.close_row(row) {
            self.pdf.close(old);
        }
        let source = Arc::new(PdfSource::new(Arc::clone(&doc)));
        let n = doc.page_count();
        let (start, y) = self.start_of(pos, n);
        let sess = self.reader.open_session_with(
            row,
            id,
            Arc::clone(&source) as tv_core::pages::SharedSource,
            settings.unwrap_or_default(),
            start,
            reader::PDF_DEFAULTS,
        );
        boot.pdf = Some(PdfBoot::of(&doc));
        self.pdf
            .insert(sess.id, Arc::new(PdfBook::new(doc, source)));
        boot.sid = Some(sess.id);
        boot.page_count = n;
        boot.start_page = start;
        boot.start_y = y;
        boot.settings = Some(sess.effective());
        boot.dims = sess.dims();
        Ok(boot)
    }

    /// パスワードを入れて PDF を開き直す（S8）。違えば `pdf.wrong_password` を立てて返す。
    pub fn unlock_pdf(&self, row: i64, password: &str) -> Result<ReaderBoot> {
        let info = self.open_book(row)?;
        if BookFormat::parse(info.kind) != Some(BookFormat::Pdf) {
            return Err(Error::Unsupported(format!("Not a PDF: {}", info.kind)));
        }
        let boot = ReaderBoot {
            info,
            sid: None,
            page_count: 0,
            start_page: 0,
            start_y: 0.0,
            settings: None,
            dims: Vec::new(),
            error: None,
            epub: None,
            pdf: None,
        };
        let boot = self.open_pdf_reader(row, boot, Some(password))?;
        self.note_opened(&boot);
        Ok(boot)
    }

    /// 窓の PDF。
    pub fn pdf_book(&self, sid: u64) -> Result<Arc<PdfBook>> {
        self.pdf
            .get(sid)
            .ok_or_else(|| Error::NotFound(format!("No PDF session: {sid}")))
    }

    /// 読書の窓を閉じた（画像・PDF の窓の本を手放し、その本のフォルダの同期を頼む。S11）。
    pub fn close_reader_row(&self, row: i64) {
        for sid in self.reader.close_row(row) {
            self.pdf.close(sid);
        }
        self.sync.book_closed(&reader_label(row));
    }

    /// EPUB の窓の本を作る（S7）。開けなければ理由を入れて返す（窓は仮の画面で理由を出す）。
    fn open_epub_reader(&self, row: i64, mut boot: ReaderBoot) -> Result<ReaderBoot> {
        let id = tv_core::bookid::BookId::parse(&boot.info.id)?;
        let (pos, settings) = self.with_lib(|l| Ok((l.position(&id)?, l.settings(&id)?)))?;
        let opened = if boot.info.member.is_some() || boot.info.remote {
            self.book_storage(&boot.info).and_then(|(s, rel)| {
                tv_core::epub::Epub::open(s, &rel, tv_core::epub::EpubLimits::default())
                    .map(Arc::new)
            })
        } else {
            epub::open_epub(Path::new(&boot.info.path))
        };
        let book = match opened {
            Ok(b) => b,
            Err(e) => {
                boot.error = Some(crate::strings::core_error(e));
                return Ok(boot);
            }
        };
        let sess = self
            .epub
            .open_session(row, id, book, settings.unwrap_or_default());
        let n = sess.epub.spine().len();
        let start = match (self.env.page, pos.map(|p| p.locator)) {
            // 確認用: TERAVIEWER_PAGE は EPUB では章（spine の位置）
            (Some(p), _) => Some(EpubStart {
                cfi: tv_core::cfi::Cfi::for_chapter(p.min(n.saturating_sub(1)), None, &[4], None)
                    .to_string(),
                chapter: u32::try_from(p.min(n.saturating_sub(1))).unwrap_or(0),
                chapter_progress: Some(0.0),
            }),
            (
                None,
                Some(Locator::Epub {
                    cfi,
                    chapter,
                    chapter_progress,
                }),
            ) => Some(EpubStart {
                cfi,
                chapter: chapter.min(u32::try_from(n.saturating_sub(1)).unwrap_or(0)),
                chapter_progress,
            }),
            _ => None,
        };
        boot.page_count = n;
        boot.epub = Some(epub::boot(&sess, start));
        Ok(boot)
    }

    fn epub_session(&self, sid: u64) -> Result<Arc<epub::EpubSession>> {
        self.epub
            .session(sid)
            .ok_or_else(|| Error::NotFound(format!("No EPUB session: {sid}")))
    }

    /// EPUB の読書位置を書く（CFI・章・章の中の進み具合。本全体の進み具合は章の大きさの重みで求める）。
    pub fn save_epub_position(
        &self,
        sid: u64,
        cfi: &str,
        chapter: usize,
        chapter_progress: f64,
    ) -> Result<f64> {
        let s = self.epub_session(sid)?;
        let n = s.epub.spine().len();
        let chapter = chapter.min(n.saturating_sub(1));
        let cp = if chapter_progress.is_finite() {
            chapter_progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        // 外から来た CFI は形を確かめる（S4 の set_position も確かめる）
        let parsed = tv_core::cfi::Cfi::parse(cfi)?;
        if parsed.spine_index().is_some_and(|i| i != chapter) {
            return Err(Error::Corrupt(format!(
                "CFI chapter ({:?}) does not match chapter {chapter}",
                parsed.spine_index()
            )));
        }
        let progress = tv_core::epub::spread::book_progress(&s.sizes, chapter, cp);
        let device = self.device_id()?;
        let loc = Locator::Epub {
            cfi: parsed.to_string(),
            chapter: u32::try_from(chapter).unwrap_or(u32::MAX),
            chapter_progress: Some(cp),
        };
        let p = self.with_lib(|l| l.set_position(&s.book_id, loc, progress, &device))?;
        self.sync.position_saved(&s.book_id, p.updated_at);
        Ok(progress)
    }

    /// EPUB の本ごとの表示設定を変えて書く（書字方向の上書き・開き・並べ方）。
    pub fn save_epub_settings(&self, sid: u64, patch: &EpubSettingsPatch) -> Result<EpubSettings> {
        let s = self.epub_session(sid)?;
        let values = {
            let mut g = s
                .settings
                .lock()
                .map_err(|_| Error::Io(std::io::Error::other("Settings lock is poisoned")))?;
            let mut v = g.clone();
            epub::apply_patch(&mut v, patch)?;
            *g = v.clone();
            v
        };
        let device = self.device_id()?;
        let written: BookSettings =
            self.with_lib(|l| l.set_settings(&s.book_id, &values, &device))?;
        if let Ok(mut g) = s.settings.lock() {
            *g = written;
        }
        self.sync
            .book_changed(&s.book_id, crate::sync_svc::Reason::Change);
        Ok(s.effective())
    }

    /// EPUB の本文を探す（R-026。最初の検索で索引を作る）。
    pub fn search_epub(&self, sid: u64, query: &str, max: usize) -> Result<epub::SearchResult> {
        let s = self.epub_session(sid)?;
        Ok(epub::search(&s, query, max))
    }

    /// 並べ方を計算する（窓の大きさは CSS の画素。`page_bytes` は画面の 1 ページの画像の見積もり）。
    pub fn reader_layout(
        &self,
        sid: u64,
        view_w: f64,
        view_h: f64,
        page_bytes: usize,
        align: Option<usize>,
    ) -> Result<LayoutDto> {
        let s = self
            .reader
            .session(sid)
            .ok_or_else(|| Error::NotFound(format!("No reader session: {sid}")))?;
        Ok(reader::compute_layout(
            &s.dims(),
            s.effective(),
            view_w,
            view_h,
            page_bytes,
            s.probed(),
            align,
        ))
    }

    /// 読書位置を書く（ページ・ページの中の縦の位置）。
    pub fn save_position(&self, sid: u64, page: usize, y: f64) -> Result<()> {
        let s = self
            .reader
            .session(sid)
            .ok_or_else(|| Error::NotFound(format!("No reader session: {sid}")))?;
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
        let p = self.with_lib(|l| l.set_position(&s.book_id, loc, progress, &device))?;
        self.sync.position_saved(&s.book_id, p.updated_at);
        Ok(())
    }

    /// 表示設定を変えて書く。変えた後の設定（既定を当てたもの）を返す。
    pub fn save_settings(&self, sid: u64, patch: &SettingsPatch) -> Result<EffectiveSettings> {
        let s = self
            .reader
            .session(sid)
            .ok_or_else(|| Error::NotFound(format!("No reader session: {sid}")))?;
        let values = {
            let mut g = s
                .settings
                .lock()
                .map_err(|_| Error::Io(std::io::Error::other("Settings lock is poisoned")))?;
            if let Some(l) = &patch.layout {
                g.layout = match l.as_str() {
                    "single" => Some(PageLayout::Single),
                    "spread" => Some(PageLayout::Spread),
                    "continuous" => Some(PageLayout::Continuous),
                    "auto" => None,
                    _ => return Err(Error::Corrupt(format!("Unknown page layout: {l}"))),
                };
            }
            if let Some(d) = &patch.direction {
                g.direction = Some(match d.as_str() {
                    "rtl" => ReadingDirection::Rtl,
                    "ltr" => ReadingDirection::Ltr,
                    _ => return Err(Error::Corrupt(format!("Unknown page direction: {d}"))),
                });
            }
            if let Some(c) = patch.cover_single {
                g.cover_single = Some(c);
            }
            if let Some(c) = patch.crop {
                g.crop = Some(c);
            }
            if let Some(p) = patch.crop_pad {
                p.validate()?;
                g.crop_pad = (!p.is_zero()).then_some(p);
            }
            if let Some(f) = patch.fill {
                g.fill = Some(f);
            }
            if let Some(a) = patch.adjust {
                a.validate()?;
                g.adjust = (!a.is_identity()).then_some(a);
            }
            g.clone()
        };
        let device = self.device_id()?;
        let written: BookSettings =
            self.with_lib(|l| l.set_settings(&s.book_id, &values, &device))?;
        if let Ok(mut g) = s.settings.lock() {
            *g = written;
        }
        self.sync
            .book_changed(&s.book_id, crate::sync_svc::Reason::Change);
        Ok(s.effective())
    }

    // ------------------------------------------------------------ ハイライトとメモ（S9。R-028・R-042）

    /// 窓の本（`kind` は `epub`・`pdf`）の書籍 ID と、範囲を確かめる上限（EPUB は spine の数、PDF はページ数）。
    fn hl_target(&self, kind: &str, sid: u64) -> Result<(tv_core::bookid::BookId, HlBound)> {
        match kind {
            "epub" => {
                let s = self.epub_session(sid)?;
                Ok((s.book_id.clone(), HlBound::Spine(s.epub.spine().len())))
            }
            "pdf" => {
                let s = self
                    .reader
                    .session(sid)
                    .filter(|s| self.pdf.get(s.id).is_some())
                    .ok_or_else(|| Error::NotFound(format!("No PDF session: {sid}")))?;
                Ok((s.book_id.clone(), HlBound::Pages(s.page_count())))
            }
            _ => Err(Error::Unsupported(format!(
                "Highlights are not available: {kind}"
            ))),
        }
    }

    /// 窓の本のハイライト（削除の印は除く）。
    pub fn highlights(&self, kind: &str, sid: u64) -> Result<Vec<Highlight>> {
        let (id, _) = self.hl_target(kind, sid)?;
        self.with_lib(|l| l.highlights(&id, false))
    }

    /// ハイライトを足す。範囲は本の種類に合う形か（EPUB は CFI の範囲で章が本の中、PDF はページが本の中で
    /// 始め < 終わり）を確かめる。抜き書きは長ければ切る。本のファイルには書かない（§4.1）。
    pub fn add_highlight(
        &self,
        kind: &str,
        sid: u64,
        anchor: HighlightAnchor,
        color: &str,
        note: Option<&str>,
        text: Option<&str>,
    ) -> Result<Highlight> {
        let (id, bound) = self.hl_target(kind, sid)?;
        let anchor = check_anchor(anchor, bound)?;
        let text: Option<String> = text.map(|t| {
            t.chars()
                .take(tv_core::record::MAX_TEXT_CHARS)
                .collect::<String>()
        });
        let note = note.filter(|n| !n.is_empty());
        let device = self.device_id()?;
        let h =
            self.with_lib(|l| l.add_highlight(&id, anchor, color, note, text.as_deref(), &device))?;
        self.sync
            .book_changed(&id, crate::sync_svc::Reason::Highlight);
        Ok(h)
    }

    /// ハイライトの色・メモを変える（`note` の `Some("")` はメモを消す）。
    pub fn update_highlight(
        &self,
        kind: &str,
        sid: u64,
        hid: &str,
        color: Option<&str>,
        note: Option<&str>,
    ) -> Result<Highlight> {
        let (id, _) = self.hl_target(kind, sid)?;
        let device = self.device_id()?;
        let h = self.with_lib(|l| l.update_highlight(&id, hid, color, note, &device))?;
        self.sync
            .book_changed(&id, crate::sync_svc::Reason::Highlight);
        Ok(h)
    }

    /// ハイライトを消す（記録は消さず削除の印にする。同期で復活させないため。§4.3）。
    pub fn delete_highlight(&self, kind: &str, sid: u64, hid: &str) -> Result<Highlight> {
        let (id, _) = self.hl_target(kind, sid)?;
        let device = self.device_id()?;
        let h = self.with_lib(|l| l.delete_highlight(&id, hid, &device))?;
        self.sync
            .book_changed(&id, crate::sync_svc::Reason::Highlight);
        Ok(h)
    }

    fn with_lib<T>(&self, f: impl FnOnce(&Library) -> Result<T>) -> Result<T> {
        let g = self
            .lib
            .lock()
            .map_err(|_| Error::Io(std::io::Error::other("Library lock is poisoned")))?;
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

    /// 外す前の確認の窓に出すこと（S10a。R-061）。無い番号なら `None`。
    pub fn removal_info(&self, id: i64) -> Result<Option<FolderRemoval>> {
        self.with_lib(|l| {
            let all = l.folders()?;
            let Some(f) = all.iter().find(|f| f.id == id) else {
                return Ok(None);
            };
            let dto = FolderDto::from(f);
            // パスワードを消す選択肢は、SMB の名前つきのフォルダで、同じアカウントを使うほかのフォルダが無いときだけ
            // （ほかのフォルダがつながらなくなるため）
            let account = f
                .is_remote()
                .then(|| crate::remote::RemoteService::account_of(&f.location()))
                .flatten()
                .filter(|a| {
                    !all.iter().any(|o| {
                        o.id != id
                            && o.is_remote()
                            && crate::remote::RemoteService::account_of(&o.location()).as_ref()
                                == Some(a)
                    })
                });
            Ok(Some(FolderRemoval {
                id,
                name: dto.name,
                remote: dto.remote,
                account,
            }))
        })
    }

    /// フォルダをライブラリから外す（S10a。R-061）。本の行は消えるが、ディスク・NAS・iCloud の本と
    /// `.teraviewer/` には触れず、読書の記録（書籍 ID ごと）も残す。SMB のフォルダなら使い回している接続も捨てる。
    /// `forget_password` なら、このアプリがキーチェーンに保存したそのフォルダのパスワードも消す（既定は残す。
    /// Finder と同じ）。キーチェーンの失敗は `password_failed` で返す（フォルダは外れている）。
    pub fn remove_folder(&self, id: i64, forget_password: bool) -> Result<FolderRemoved> {
        let url = self.with_lib(|l| {
            Ok(l.folders()?
                .into_iter()
                .find(|f| f.id == id && f.is_remote())
                .map(|f| f.location()))
        })?;
        let removed = self.with_lib(|l| l.remove_folder(id))?;
        let mut out = FolderRemoved {
            removed,
            ..FolderRemoved::default()
        };
        if let Some(u) = url {
            self.remote.forget(&u);
            if removed && forget_password {
                match self.remote.forget_password(&u) {
                    Ok(()) => out.password_deleted = true,
                    Err(_) => out.password_failed = true,
                }
            }
        }
        Ok(out)
    }

    /// 「Connect to Server」（S10）: SMB の共有のフォルダにつないで確かめ、ライブラリに加える（走査は呼ぶ側が始める）。
    /// 時間がかかる（接続 10 秒まで）ので画面のスレッドでは呼ばない。
    pub fn connect_server(
        &self,
        req: &crate::remote::ConnectRequest,
    ) -> std::result::Result<FolderDto, crate::remote::ConnectFailure> {
        let r = self.remote.connect(req)?;
        self.with_lib(|l| Ok(FolderDto::from(&l.add_remote_folder(&r.url)?)))
            .map_err(|e| crate::remote::ConnectFailure::of(&e))
    }

    /// 本の中身が手元に無いか（iCloud Drive。S10）。無ければ（パス・題名・フォルダの番号）を返す。SMB の本・
    /// 書庫の中の本は書庫で見る。
    pub fn offline_book(&self, row: i64) -> Result<Option<(PathBuf, String, i64)>> {
        let e = self
            .with_lib(|l| l.entry_by_row(row))?
            .ok_or_else(|| Error::NotFound(format!("Book not in library: {row}")))?;
        if e.is_remote() {
            return Ok(None);
        }
        let offline = e.cloud || crate::remote::is_offline(&e.path);
        Ok(offline.then(|| (e.path.clone(), e.title.clone(), e.folder_id)))
    }

    /// 1 つのフォルダを今のスレッドで走査し直す（S10: ダウンロードが済んだ本の書籍 ID・表紙を作り直す）。
    pub fn rescan_folder(&self, folder_id: i64) -> Result<()> {
        let lib = Library::open(&self.data_dir)?;
        let Some(f) = lib.folders()?.into_iter().find(|f| f.id == folder_id) else {
            return Ok(());
        };
        let pdf = pdf_handler();
        let opts = tv_core::library::ScanOptions {
            pdf: pdf.as_deref().map(|h| h as &dyn PdfHandler),
            extract: Some(&self.extract),
            remote: Some(self.remote.as_ref() as &dyn tv_core::remote::RemoteStorages),
            ..tv_core::library::ScanOptions::default()
        };
        lib.scan_folder(
            &f,
            &opts,
            &std::sync::atomic::AtomicBool::new(false),
            &mut |_| {},
        )?;
        Ok(())
    }

    /// 本を開いた時刻を記録し、読書の窓に渡す情報を返す。
    pub fn open_book(&self, row: i64) -> Result<ReaderInfo> {
        self.with_lib(|l| {
            let e = l
                .entry_by_row(row)?
                .ok_or_else(|| Error::NotFound(format!("Book not in library: {row}")))?;
            let now = tv_core::fsutil::now_ms();
            l.mark_opened(&e.book_id, now)?;
            let remote = e.is_remote();
            Ok(ReaderInfo {
                row: e.row,
                id: e.book_id.as_str().to_string(),
                title: e.title,
                authors: e.authors,
                kind: e.format.as_str(),
                pages: e.pages,
                remote,
                path: e.path.display().to_string(),
                member: e.member,
                folder: e.folder.display().to_string(),
                rel: e.rel_path,
                folder_id: e.folder_id,
                opened: now,
            })
        })
    }
}

/// ハイライトの範囲を確かめる上限。
#[derive(Debug, Clone, Copy)]
enum HlBound {
    /// EPUB の spine の数。
    Spine(usize),
    /// PDF のページ数。
    Pages(usize),
}

/// 画面から来たハイライトの範囲を確かめる（本の種類に合う形・本の中・範囲であること）。CFI は正規の形に直す。
fn check_anchor(anchor: HighlightAnchor, bound: HlBound) -> Result<HighlightAnchor> {
    match (anchor, bound) {
        (HighlightAnchor::Epub { cfi }, HlBound::Spine(n)) => {
            let c = tv_core::cfi::Cfi::parse(&cfi)?;
            if !c.is_range() {
                return Err(Error::Corrupt("A highlight needs a CFI range".into()));
            }
            if c.spine_index().is_none_or(|i| i >= n) {
                return Err(Error::Corrupt(format!("CFI chapter out of range: {cfi}")));
            }
            Ok(HighlightAnchor::Epub { cfi: c.to_string() })
        }
        (
            HighlightAnchor::Pdf {
                page,
                start,
                end,
                rects,
            },
            HlBound::Pages(n),
        ) => {
            if page as usize >= n || start >= end {
                return Err(Error::Corrupt(format!(
                    "PDF highlight out of range: page {page}, {start}..{end}"
                )));
            }
            Ok(HighlightAnchor::Pdf {
                page,
                start,
                end,
                rects,
            })
        }
        _ => Err(Error::Corrupt(
            "The highlight does not match the book".into(),
        )),
    }
}

/// 読書の窓のラベル（`reader-<行>`）。
pub fn reader_label(row: i64) -> String {
    format!("reader-{row}")
}

/// この Mac の名前（端末の表示名。同期ファイルの `device.name`）。
pub(crate) fn host_name() -> Option<String> {
    let out = std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}
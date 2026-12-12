//! ライブラリ（SQLite。PLAN §9.1 Q6）: ライブラリに加えたフォルダ、走査で見つけた本、読書位置・
//! 表示設定・ハイライト（R-006・R-008・R-028・R-042）。
//!
//! - 保存場所は引数で受ける（既定は [`default_data_dir`]。macOS では
//!   `~/Library/Application Support/teraviewer/`）。データベースは `library.sqlite3`、表紙は `covers/`。
//! - スキーマの版は SQLite の `user_version` に持ち、開くときに足りない移行（[`MIGRATIONS`]）を順に当てる。
//!   このアプリより新しい版のデータベースは開かない（[`Error::Unsupported`]）。
//! - 走査（[`Library::scan`]）は差分（大きさと更新時刻が同じ本は読み直さない）で、中止でき、進み具合を返す。
//!   常駐のファイル監視は持たない（PLAN §1.2）。消えた本の記録は消さず「見つからない」の印を付ける。
//! - 読書の記録は書籍 ID（[`crate::bookid`]）ごとに持つ（パスが変わっても、別の端末でも同じ本に付く）。
//! - 本のファイルは読むだけ（PLAN §4.1）。書くのはデータの場所と、同期の `.teraviewer/`（[`crate::sync`]）だけ。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{Connection, OptionalExtension, params};

use crate::archive::{self, ExtractCache, MemberLimits, member_key, split_member_key};
use crate::bookid::{self, BookId};
use crate::device::DeviceInfo;
use crate::error::{Error, Result};
use crate::fsutil::{now_ms, random_hex, system_time_ms};
use crate::img::format::is_image_name;
use crate::inspect::{self, BookFormat, PdfHandler};
use crate::natord::{natural_cmp, nfc};
use crate::record::{
    BookSettings, Highlight, HighlightAnchor, Locator, ReadingPosition, is_valid_color, next_stamp,
};
use crate::remote::{RemoteStorages, is_remote, is_remote_path, open_location};
use crate::storage::{EntryKind, LocalStorage, Storage};
use crate::sync::{self, BookRecord, Change, DeviceRef, Records, SyncFile, SyncIssue};
use crate::textsearch::normalize_for_search;

/// データベースのファイルの名前。
pub const DB_FILE: &str = "library.sqlite3";
/// 表紙のキャッシュのフォルダの名前（データの場所の中）。
pub const COVERS_DIR: &str = "covers";

/// スキーマの移行。`MIGRATIONS[i]` は版 `i` から `i + 1` への SQL。足すときは末尾に足すだけにし、
/// 既にある SQL は変えない（配った後のデータベースと食い違うため）。
pub const MIGRATIONS: &[&str] = &[SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4];

/// 版 4（S10a。R-062）: フォルダに届かない（SMB がつながらない・外付けのディスクを外した）印 `unavailable`。
/// 本の行の `missing` は、この版から「届かないフォルダの本（Unavailable）」の意味になる（走査で見つからなかった本は
/// 行を消す。読書の記録は書籍 ID に付くので残る）。前の版で「見つからない」だった行は、次の走査で、フォルダに届けば
/// 消え、届かなければ Unavailable として残る。
const SCHEMA_V4: &str = "ALTER TABLE folders ADD COLUMN unavailable INTEGER NOT NULL DEFAULT 0;";

/// 版 3（S10。R-005）: 中身が手元に無い本（iCloud Drive でダウンロードされていない）の印 `cloud`。
/// その本は仮の書籍 ID（`c1-`）で載せ、ダウンロードされた後の走査で中身から ID を作り直す。
const SCHEMA_V3: &str = "ALTER TABLE books ADD COLUMN cloud INTEGER NOT NULL DEFAULT 0;";

/// 版 2（S8b。R-060）: 書庫の中の EPUB・PDF を本にするので、前の版で読んだ zip・rar を次の走査で 1 回だけ読み直す
/// （更新時刻を消すと差分の比べで「変わった」になる）。表は変えない。
const SCHEMA_V2: &str = "UPDATE books SET mtime = NULL WHERE kind IN ('zip', 'rar');";

const SCHEMA_V1: &str = r#"
CREATE TABLE folders (
    id        INTEGER PRIMARY KEY,
    path      TEXT NOT NULL UNIQUE,
    added_at  INTEGER NOT NULL,
    last_scan INTEGER
);
CREATE TABLE books (
    id          INTEGER PRIMARY KEY,
    folder_id   INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    rel_path    TEXT NOT NULL,
    rel_key     TEXT NOT NULL,
    book_id     TEXT NOT NULL,
    quick_id    TEXT NOT NULL,
    full_id     TEXT,
    kind        TEXT NOT NULL,
    title       TEXT NOT NULL,
    authors     TEXT,
    pages       INTEGER,
    size        INTEGER NOT NULL,
    mtime       INTEGER,
    added_at    INTEGER NOT NULL,
    last_opened INTEGER,
    missing     INTEGER NOT NULL DEFAULT 0,
    error       TEXT,
    UNIQUE (folder_id, rel_key)
);
CREATE INDEX books_book_id ON books(book_id);
CREATE INDEX books_quick_id ON books(quick_id);
CREATE TABLE positions (
    book_id    TEXT PRIMARY KEY,
    progress   REAL NOT NULL,
    updated_at INTEGER NOT NULL,
    device     TEXT NOT NULL,
    data       TEXT NOT NULL
);
CREATE TABLE settings (
    book_id    TEXT PRIMARY KEY,
    updated_at INTEGER NOT NULL,
    device     TEXT NOT NULL,
    data       TEXT NOT NULL
);
CREATE TABLE highlights (
    book_id    TEXT NOT NULL,
    id         TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    device     TEXT NOT NULL,
    deleted    INTEGER NOT NULL,
    data       TEXT NOT NULL,
    PRIMARY KEY (book_id, id)
);
"#;

/// 既定のデータの場所（macOS は `~/Library/Application Support/teraviewer`、Windows は
/// `%APPDATA%\teraviewer`、ほかは `$XDG_DATA_HOME/teraviewer` か `~/.local/share/teraviewer`）。
pub fn default_data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") || cfg!(target_os = "ios") {
        return home.map(|h| h.join("Library/Application Support/teraviewer"));
    }
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("teraviewer"));
    }
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        return Some(PathBuf::from(x).join("teraviewer"));
    }
    home.map(|h| h.join(".local/share/teraviewer"))
}

/// 足りない移行を当てて、版を返す。新しすぎる版なら [`Error::Unsupported`]。
pub(crate) fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<u32> {
    let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let v = u32::try_from(v).map_err(|_| Error::Corrupt(format!("スキーマの版が不正: {v}")))?;
    let known = u32::try_from(migrations.len()).unwrap_or(u32::MAX);
    if v > known {
        return Err(Error::Unsupported(format!(
            "ライブラリのスキーマの版 {v} はこのアプリ（版 {known} まで）より新しい"
        )));
    }
    for (i, sql) in migrations.iter().enumerate().skip(v as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(
            None,
            "user_version",
            i64::try_from(i + 1).unwrap_or(i64::MAX),
        )?;
        tx.commit()?;
    }
    Ok(known)
}

/// ライブラリに加えたフォルダ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// 番号。
    pub id: i64,
    /// 絶対パス（加えたときに実体のパスにしたもの）。
    pub path: PathBuf,
    /// 加えた時刻。
    pub added_at: i64,
    /// 最後に走査を終えた時刻。
    pub last_scan: Option<i64>,
    /// 最後の走査でフォルダに届かなかった（SMB がつながらない・外付けのディスクを外した。S10a）。
    pub unavailable: bool,
}

/// ライブラリの本。
#[derive(Debug, Clone, PartialEq)]
pub struct BookEntry {
    /// 行の番号。
    pub row: i64,
    /// 書籍 ID。
    pub book_id: BookId,
    /// フォルダの番号。
    pub folder_id: i64,
    /// フォルダの場所（絶対パスか SMB の URL。S10）。
    pub folder: PathBuf,
    /// 絶対パス（SMB のフォルダの本は URL。書庫の中の本は書庫のパス）。
    pub path: PathBuf,
    /// フォルダの中の相対パス（`/` 区切り、見つけたときの名前のまま）。書庫の中の本は `<書庫>//<項目>`。
    pub rel_path: String,
    /// 書庫の中の本なら、書庫の中の名前（S8b。R-060。このとき `path` は書庫のパス）。
    pub member: Option<String>,
    /// 種類。
    pub format: BookFormat,
    /// 題名（無ければファイル名）。
    pub title: String,
    /// 著者（` / ` でつないだもの）。
    pub authors: Option<String>,
    /// ページ数。
    pub pages: Option<u32>,
    /// 大きさ（バイト。フォルダは中の画像の合計）。
    pub size: u64,
    /// 更新時刻（UNIX 時間のミリ秒）。
    pub modified: Option<i64>,
    /// ライブラリに加わった時刻。
    pub added_at: i64,
    /// 最後に開いた時刻。
    pub last_opened: Option<i64>,
    /// 届かない（Unavailable。最後の走査で、本のあるフォルダ・その中のフォルダに届かなかった。S10a）。
    /// 走査で見つからなかった本は行ごと消すので、この印が付くのは届かないときだけ。
    pub missing: bool,
    /// 読めなかったときの理由。
    pub error: Option<String>,
    /// 読書位置の進み具合（0〜1。記録が無ければ無し）。
    pub progress: Option<f64>,
    /// 中身が手元に無い（iCloud Drive でダウンロードされていない。S10）。書籍 ID は仮（`c1-`）のことがある。
    pub cloud: bool,
}

impl BookEntry {
    /// SMB の共有のフォルダの本か（S10）。
    pub fn is_remote(&self) -> bool {
        is_remote_path(&self.folder)
    }

    /// 読み手に渡す保管場所とその中のパス（S10。ローカル・SMB・書庫の中の本に共通。SMB の rar・書庫の中の大きな本は
    /// `cache` に取り出す）。SMB のフォルダは `remote` が要る。
    pub fn open_storage(
        &self,
        remote: Option<&dyn RemoteStorages>,
        limits: MemberLimits,
        cache: Option<&ExtractCache>,
    ) -> Result<(Arc<dyn Storage>, String)> {
        if self.is_remote() {
            let st = open_location(&self.folder.to_string_lossy(), remote)?;
            archive::open_book_in(st, &self.rel_path, limits, cache)
        } else {
            archive::open_book_at(&self.path, self.member.as_deref(), limits, cache)
        }
    }
}

impl Folder {
    /// SMB の共有のフォルダか（S10。`path` が `smb://` の URL）。
    pub fn is_remote(&self) -> bool {
        is_remote_path(&self.path)
    }

    /// 場所の文字列（ローカルの絶対パスか URL）。
    pub fn location(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

/// 並べ方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BookSort {
    /// 題名（自然順）。
    #[default]
    Title,
    /// 著者（自然順。同じ著者は題名の順）。
    Author,
    /// 加えた日（新しい順）。
    Added,
    /// 最近開いた順（開いていない本は後ろ）。
    Opened,
    /// パス（自然順）。
    Path,
}

impl BookSort {
    /// 名前から（`title`・`author`・`added`・`opened`・`path`）。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "title" => BookSort::Title,
            "author" => BookSort::Author,
            "added" => BookSort::Added,
            "opened" | "recent" => BookSort::Opened,
            "path" => BookSort::Path,
            _ => return None,
        })
    }
}

/// 一覧の問い合わせ。
#[derive(Debug, Clone, Default)]
pub struct BookQuery {
    /// 並べ方。
    pub sort: BookSort,
    /// 逆順にする。
    pub reverse: bool,
    /// このフォルダの本だけ。
    pub folder: Option<i64>,
    /// 題名・著者に含む語（NFKC・大文字小文字を同一視）。
    pub text: Option<String>,
    /// 届かない（Unavailable）本を除く。
    pub hide_missing: bool,
    /// 件数の上限。
    pub limit: Option<usize>,
}

/// 走査の設定。
#[derive(Clone, Copy)]
pub struct ScanOptions<'a> {
    /// PDF を読む仕組み（無ければ PDF の題名はファイル名、ページ数は無し）。
    pub pdf: Option<&'a dyn PdfHandler>,
    /// フォルダをたどる深さの上限。
    pub max_depth: usize,
    /// 1 つのフォルダで見る項目の数の上限（ファイルとフォルダの合計）。
    pub max_entries: usize,
    /// 書庫の中の本の上限（S8b。R-060）。
    pub members: MemberLimits,
    /// 書庫の中の大きな本を取り出す一時領域（無ければメモリに読む）。SMB の rar もここへ取り出す（S10）。
    pub extract: Option<&'a ExtractCache>,
    /// SMB のフォルダの保管場所を作るもの（S10。無ければ SMB のフォルダは「つながらない」）。
    pub remote: Option<&'a dyn RemoteStorages>,
}

impl Default for ScanOptions<'_> {
    fn default() -> Self {
        Self {
            pdf: None,
            max_depth: 16,
            max_entries: 1_000_000,
            members: MemberLimits::default(),
            extract: None,
            remote: None,
        }
    }
}

/// 走査の段階。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPhase {
    /// フォルダをたどって本を探している（`total` は未定）。
    Listing,
    /// 見つけた本を読んでいる。
    Reading,
}

/// 走査の進み具合。
#[derive(Debug, Clone, Copy)]
pub struct ScanProgress<'a> {
    /// フォルダ。
    pub folder: &'a Path,
    /// 段階。
    pub phase: ScanPhase,
    /// 済んだ数。
    pub done: usize,
    /// 全体の数（`Listing` では見つけた数）。
    pub total: usize,
    /// いま見ている本（相対パス）。
    pub current: &'a str,
}

/// 走査の結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// 見つけた本。
    pub found: usize,
    /// 新しく加えた本。
    pub added: usize,
    /// 読み直した本（大きさか更新時刻が変わった）。
    pub updated: usize,
    /// 変わっていない本（読み直していない）。
    pub unchanged: usize,
    /// 動いた本（同じ書籍 ID の見つからなかった本を新しいパスにつないだ）。
    pub moved: usize,
    /// 見つからなくなったので一覧から消した本（S10a。読書の記録は書籍 ID ごとに残る）。
    pub removed: usize,
    /// 新たに「届かない（Unavailable）」になった本（フォルダ・その中のフォルダに届かなかった。S10a）。
    pub unavailable: usize,
    /// 速い ID が同じで中身が違う本を見つけ、全体のハッシュの ID にした数。
    pub collisions: usize,
    /// 読めなかった本（相対パスと理由）。記録は残す。
    pub errors: Vec<(String, String)>,
    /// 中止した（途中までの結果は保存済み。見つからなかった本も消していない）。
    pub cancelled: bool,
    /// 中身が手元に無い（ダウンロードされていない）ので読まずに載せた本（S10）。
    pub cloud: usize,
    /// 届かなかったフォルダ（S10 の SMB に加え、S10a からローカルのフォルダごと無いときも。本の行は消さず
    /// Unavailable にする）。
    pub unreachable: usize,
}

impl ScanReport {
    /// 別の走査の結果を足す（複数のフォルダを走査したとき）。
    pub fn add(&mut self, o: ScanReport) {
        self.found += o.found;
        self.added += o.added;
        self.updated += o.updated;
        self.unchanged += o.unchanged;
        self.moved += o.moved;
        self.removed += o.removed;
        self.unavailable += o.unavailable;
        self.collisions += o.collisions;
        self.errors.extend(o.errors);
        self.cancelled |= o.cancelled;
        self.cloud += o.cloud;
        self.unreachable += o.unreachable;
    }
}

/// 同期の結果（[`Library::sync_folder`]）。
#[derive(Debug, Clone, Default)]
pub struct SyncReport {
    /// 読んだ同期ファイル（パス・端末 ID・自分のものか・複製か）。
    pub files: Vec<(PathBuf, String, bool, bool)>,
    /// 読み飛ばした所。
    pub issues: Vec<SyncIssue>,
    /// ライブラリの記録の変化（他の端末から取り込んだもの）。
    pub changes: Vec<Change>,
    /// 自分の同期ファイル。
    pub own_file: PathBuf,
    /// 自分の同期ファイルを書いた（`dry_run` では「書くことになる」）。
    pub own_file_written: bool,
    /// 自分の同期ファイルに書いた本の数。
    pub books_in_file: usize,
    /// 中身が手元に無い（iCloud Drive）ので読まなかった同期ファイル（S11）。
    pub pending: Vec<PathBuf>,
    /// 読んだ同期ファイルの端末の名前（端末 ID → 表示用の名前。S11 の知らせに使う）。
    pub device_names: std::collections::BTreeMap<String, String>,
    /// ほかの端末のファイルにある、本ごとのいちばん新しい読書位置（自分の端末が書いた位置は除く。S11 の知らせ）。
    pub remote_positions: std::collections::BTreeMap<BookId, ReadingPosition>,
}

/// 見つけた本の候補。
#[derive(Debug, Clone)]
struct Candidate {
    rel: String,
    key: String,
    size: u64,
    mtime: Option<i64>,
    /// フォルダの本の種類（EPUB か画像のフォルダ）。ファイルなら `None`（中身で判定する）。
    dir_format: Option<BookFormat>,
    /// 中身が手元に無い（S10）。
    offline: bool,
}

/// データベースの本の行（走査で使う分）。
#[derive(Debug, Clone)]
struct Row {
    id: i64,
    rel_key: String,
    book_id: String,
    size: i64,
    mtime: Option<i64>,
    missing: bool,
    cloud: bool,
}

/// 走査で拾う本のファイルの拡張子。
const BOOK_EXTS: [&str; 6] = ["epub", "pdf", "zip", "cbz", "rar", "cbr"];
/// 走査で入らないフォルダ（NAS・OS が作るもの）。`.` で始まる名前（`.teraviewer` を含む）も入らない。
const SKIP_DIRS: [&str; 5] = [
    "__MACOSX",
    "@eaDir",
    "#recycle",
    "$RECYCLE.BIN",
    "System Volume Information",
];

fn ext_of(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

/// 書庫の拡張子か（中の EPUB・PDF を探す。S8b）。
fn is_archive_ext(name: &str) -> bool {
    matches!(ext_of(name).as_deref(), Some("zip" | "cbz" | "rar" | "cbr"))
}

fn format_from_ext(name: &str) -> BookFormat {
    match ext_of(name).as_deref() {
        Some("epub") => BookFormat::Epub,
        Some("pdf") => BookFormat::Pdf,
        Some("rar" | "cbr") => BookFormat::Rar,
        _ => BookFormat::Zip,
    }
}

/// 題名が無いときの表示名（ファイル名から拡張子を除いたもの、NFC）。
fn title_from_path(rel: &str, is_dir: bool) -> String {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let stem = if is_dir {
        name
    } else {
        name.rsplit_once('.').map_or(name, |(s, _)| s)
    };
    nfc(if stem.is_empty() { name } else { stem })
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn path_str(p: &Path) -> Result<String> {
    p.to_str()
        .map(str::to_string)
        .ok_or_else(|| Error::InvalidPath(format!("UTF-8 でないパス: {}", p.display())))
}

/// ライブラリ。1 つの接続を持つ（`Send`。複数のスレッドから使うなら `Mutex` に入れるか、
/// スレッドごとに [`Library::open`] する。SQLite の WAL で読み手と書き手が並べる）。
pub struct Library {
    conn: Connection,
    data_dir: PathBuf,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library")
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

impl Library {
    /// `data_dir` のライブラリを開く（無ければ作り、足りない移行を当てる）。
    pub fn open(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        let mut conn = Connection::open(data_dir.join(DB_FILE))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn, MIGRATIONS)?;
        Ok(Self {
            conn,
            data_dir: data_dir.to_path_buf(),
        })
    }

    /// データの場所。
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// 表紙のキャッシュの場所。
    pub fn covers_dir(&self) -> PathBuf {
        self.data_dir.join(COVERS_DIR)
    }

    /// スキーマの版。
    pub fn schema_version(&self) -> Result<u32> {
        let v: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        Ok(u32::try_from(v).unwrap_or(0))
    }

    // -----------------------------------------------------------------------
    // フォルダ

    /// フォルダを加える（既にあればそれを返す）。パスは実体のパス（シンボリックリンクを解いた絶対パス）にする。
    pub fn add_folder(&self, path: &Path) -> Result<Folder> {
        let abs = std::fs::canonicalize(path)?;
        if !abs.is_dir() {
            return Err(Error::InvalidPath(format!(
                "フォルダではない: {}",
                abs.display()
            )));
        }
        let s = path_str(&abs)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO folders (path, added_at) VALUES (?1, ?2)",
            params![s, now_ms()],
        )?;
        self.conn
            .query_row(
                "SELECT id, path, added_at, last_scan, unavailable FROM folders WHERE path = ?1",
                params![s],
                folder_from_row,
            )
            .map_err(Error::from)
    }

    /// SMB の共有のフォルダ（`smb://[ユーザー@]ホスト[:ポート]/共有/パス`）を加える（S10。既にあればそれを返す）。
    /// URL は呼ぶ側が正規化したもの（パスワードを含まない）。つながるかは確かめない（呼ぶ側が先に確かめる）。
    pub fn add_remote_folder(&self, url: &str) -> Result<Folder> {
        if !is_remote(url) || url.contains('\0') {
            return Err(Error::InvalidPath(format!("SMB の URL ではない: {url}")));
        }
        // `ユーザー:パスワード@` の形は受け付けない（パスワードはキーチェーンに置く。PLAN §5）
        let authority = url[crate::remote::SMB_SCHEME.len()..]
            .split('/')
            .next()
            .unwrap_or("");
        if let Some((user, _)) = authority.rsplit_once('@')
            && user.contains(':')
        {
            return Err(Error::InvalidPath("URL にパスワードを入れない".into()));
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO folders (path, added_at) VALUES (?1, ?2)",
            params![url, now_ms()],
        )?;
        self.conn
            .query_row(
                "SELECT id, path, added_at, last_scan, unavailable FROM folders WHERE path = ?1",
                params![url],
                folder_from_row,
            )
            .map_err(Error::from)
    }

    /// フォルダを外す（ライブラリから外すだけ。フォルダ・本のファイル・`.teraviewer/` には触れない。PLAN §4.1）。
    /// 本の行は消すが、読書の記録（位置・表示設定・ハイライト。書籍 ID ごと）は残すので、同じ本を再び加えれば
    /// 引き継ぐ（S10a。R-061）。
    pub fn remove_folder(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM folders WHERE id = ?1", params![id])?
            > 0)
    }

    /// フォルダの一覧。
    pub fn folders(&self) -> Result<Vec<Folder>> {
        let mut st = self
            .conn
            .prepare("SELECT id, path, added_at, last_scan, unavailable FROM folders ORDER BY id")?;
        let rows = st.query_map([], folder_from_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // -----------------------------------------------------------------------
    // 走査

    /// すべてのフォルダを走査する。`cancel` が真になったら、その時点で止める（途中までは保存）。
    pub fn scan(
        &self,
        opts: &ScanOptions<'_>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&ScanProgress<'_>),
    ) -> Result<ScanReport> {
        let mut total = ScanReport::default();
        for f in self.folders()? {
            let r = self.scan_folder(&f, opts, cancel, progress)?;
            total.add(r);
            if total.cancelled {
                break;
            }
        }
        Ok(total)
    }

    /// 指定したフォルダだけを走査する（S10a。R-064: ⌘R は選んでいるフォルダだけ）。無い番号は飛ばす。
    pub fn scan_only(
        &self,
        ids: &[i64],
        opts: &ScanOptions<'_>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&ScanProgress<'_>),
    ) -> Result<ScanReport> {
        let mut total = ScanReport::default();
        for f in self.folders()?.into_iter().filter(|f| ids.contains(&f.id)) {
            let r = self.scan_folder(&f, opts, cancel, progress)?;
            total.add(r);
            if total.cancelled {
                break;
            }
        }
        Ok(total)
    }

    /// フォルダに届かない（S10a）: 本の行は消さず、全部を Unavailable にし、フォルダにも印を付ける。
    fn mark_unreachable(&self, folder: &Folder, why: String, report: &mut ScanReport) -> Result<()> {
        report.unreachable += 1;
        report.errors.push((folder.location(), why));
        report.unavailable += self.conn.execute(
            "UPDATE books SET missing = 1 WHERE folder_id = ?1 AND missing = 0",
            params![folder.id],
        )?;
        self.conn.execute(
            "UPDATE folders SET unavailable = 1 WHERE id = ?1",
            params![folder.id],
        )?;
        Ok(())
    }

    /// 1 つのフォルダを走査する。見つからなくなった本は一覧から消す（読書の記録は残る）。フォルダに届かない
    /// ときは何も消さず Unavailable にする（S10a。R-062）。
    pub fn scan_folder(
        &self,
        folder: &Folder,
        opts: &ScanOptions<'_>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&ScanProgress<'_>),
    ) -> Result<ScanReport> {
        let mut report = ScanReport::default();
        let rows = self.folder_rows(folder.id)?;
        if folder.is_remote() {
            // SMB（S10）: つながらなければ本の行はそのまま（NAS が眠っている・外にいる等で、本が消えたのではない）
            let storage = match open_location(&folder.location(), opts.remote) {
                Ok(s) => s,
                Err(e) => {
                    self.mark_unreachable(folder, e.to_string(), &mut report)?;
                    return Ok(report);
                }
            };
            return self.scan_storage(folder, storage, rows, opts, cancel, progress, report);
        }
        if !folder.path.is_dir() {
            // フォルダごと無い（外した外付けのディスク・Finder でつないだ共有が外れた等）: 本は消さず Unavailable
            self.mark_unreachable(folder, "フォルダに届かない".into(), &mut report)?;
            return Ok(report);
        }
        let storage: Arc<dyn Storage> = Arc::new(LocalStorage::new(&folder.path));
        self.scan_storage(folder, storage, rows, opts, cancel, progress, report)
    }

    /// 保管場所の本を走査する（ローカル・SMB に共通）。
    #[allow(clippy::too_many_arguments)]
    fn scan_storage(
        &self,
        folder: &Folder,
        storage: Arc<dyn Storage>,
        rows: Vec<Row>,
        opts: &ScanOptions<'_>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&ScanProgress<'_>),
        mut report: ScanReport,
    ) -> Result<ScanReport> {
        let listing = match enumerate(&*storage, &folder.path, opts, cancel, progress) {
            Ok(Some(l)) => l,
            Ok(None) => {
                report.cancelled = true;
                return Ok(report);
            }
            // フォルダの一番上が読めない（つながったが一覧で切れた等）: 届かないものとして何も消さない
            Err(Error::Limit(m)) => return Err(Error::Limit(m)),
            Err(e) => {
                self.mark_unreachable(folder, e.to_string(), &mut report)?;
                return Ok(report);
            }
        };
        let Listing {
            candidates,
            unreadable,
        } = listing;
        self.conn.execute(
            "UPDATE folders SET unavailable = 0 WHERE id = ?1",
            params![folder.id],
        )?;
        report.found = candidates.len();
        let mut seen: HashSet<String> = candidates.iter().map(|c| c.key.clone()).collect();
        let by_key: HashMap<&str, &Row> = rows.iter().map(|r| (r.rel_key.as_str(), r)).collect();
        // 書庫の中の本の行（書庫の相対パスごと。S8b）
        let mut member_rows: HashMap<&str, Vec<&Row>> = HashMap::new();
        for r in &rows {
            if let Some((a, _)) = split_member_key(&r.rel_key) {
                member_rows.entry(a).or_default().push(r);
            }
        }
        // この走査で「見つからない」になる行（動いた本の行き先を探すのに使う）。書庫がまだある書庫の中の本は除く
        // （書庫を読み直して同じ項目を見つけたら、その行をそのまま使う）
        let mut vanishing: HashMap<String, Vec<i64>> = HashMap::new();
        for r in &rows {
            let archive_still = split_member_key(&r.rel_key).is_some_and(|(a, _)| seen.contains(a));
            if !seen.contains(r.rel_key.as_str()) && !archive_still {
                vanishing.entry(r.book_id.clone()).or_default().push(r.id);
            }
        }
        let total = candidates.len();
        let mut tx = Some(self.conn.unchecked_transaction()?);
        for (i, c) in candidates.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            progress(&ScanProgress {
                folder: &folder.path,
                phase: ScanPhase::Reading,
                done: i,
                total,
                current: &c.rel,
            });
            let existing = by_key.get(c.key.as_str()).copied();
            if c.offline {
                // 中身が手元に無い（S10）: 読むとダウンロードが始まるので、名前と大きさだけで載せる
                self.store_offline(folder, c, existing, &mut report)?;
                continue;
            }
            let members = member_rows.get(c.key.as_str());
            let own_unchanged =
                existing.is_some_and(|r| r.size == to_i64(c.size) && r.mtime == c.mtime);
            // 画像の無い書庫（中の EPUB・PDF だけが本）は書庫の行が無いので、中の本の行の更新時刻（書庫の更新時刻）で比べる
            let container_unchanged = existing.is_none()
                && c.mtime.is_some()
                && members.is_some_and(|v| !v.is_empty() && v.iter().all(|r| r.mtime == c.mtime));
            if own_unchanged || container_unchanged {
                if let Some(r) = existing {
                    report.unchanged += 1;
                    if r.missing || r.cloud {
                        self.conn.execute(
                            "UPDATE books SET missing = 0, cloud = 0, rel_path = ?2 WHERE id = ?1",
                            params![r.id, c.rel],
                        )?;
                    }
                } else {
                    report.found -= 1;
                }
                for r in members.into_iter().flatten().filter(|r| r.mtime == c.mtime) {
                    seen.insert(r.rel_key.clone());
                    report.found += 1;
                    report.unchanged += 1;
                    if r.missing {
                        self.conn
                            .execute("UPDATE books SET missing = 0 WHERE id = ?1", params![r.id])?;
                    }
                }
                continue;
            }
            // 書庫なら、中の EPUB・PDF を先に読む（S8b。R-060）
            let mut container = 0;
            if c.dir_format.is_none() && is_archive_ext(&c.rel) {
                container = self.scan_members(
                    folder,
                    &storage,
                    c,
                    &by_key,
                    &mut vanishing,
                    opts,
                    &mut report,
                    &mut seen,
                )?;
            }
            self.scan_one(
                folder,
                &storage,
                c,
                existing,
                &mut vanishing,
                opts,
                &mut report,
                container > 0,
            )?;
            // 一定の数ごとに確定する（中止しても途中までは残り、画面の読み手を長く待たせない）
            if i % 200 == 199 {
                if let Some(t) = tx.take() {
                    t.commit()?;
                }
                tx = Some(self.conn.unchecked_transaction()?);
            }
        }
        if let Some(t) = tx.take() {
            t.commit()?;
        }
        if !report.cancelled {
            let now = now_ms();
            for r in &rows {
                if !seen.contains(r.rel_key.as_str()) {
                    // 動いた本の元の行は、scan_one で新しいパスに付け替え済み（rel_key が変わっている）
                    let still: Option<String> = self
                        .conn
                        .query_row(
                            "SELECT rel_key FROM books WHERE id = ?1",
                            params![r.id],
                            |x| x.get(0),
                        )
                        .optional()?;
                    if still.as_deref() != Some(r.rel_key.as_str()) {
                        continue;
                    }
                    if under_any(&r.rel_key, &unreadable) {
                        // 読めなかった中のフォルダ（権限・一覧の途中で切れた）の本は消さず Unavailable（S10a）
                        if !r.missing {
                            self.conn
                                .execute("UPDATE books SET missing = 1 WHERE id = ?1", params![r.id])?;
                            report.unavailable += 1;
                        }
                    } else {
                        // 見つからなかった本は一覧から消す。読書の記録（書籍 ID ごと）は残る（S10a。R-062）
                        self.conn
                            .execute("DELETE FROM books WHERE id = ?1", params![r.id])?;
                        report.removed += 1;
                    }
                }
            }
            self.conn.execute(
                "UPDATE folders SET last_scan = ?2 WHERE id = ?1",
                params![folder.id, now],
            )?;
            progress(&ScanProgress {
                folder: &folder.path,
                phase: ScanPhase::Reading,
                done: total,
                total,
                current: "",
            });
        }
        Ok(report)
    }

    fn folder_rows(&self, folder_id: i64) -> Result<Vec<Row>> {
        let mut st = self.conn.prepare(
            "SELECT id, rel_key, book_id, size, mtime, missing, cloud FROM books WHERE folder_id = ?1",
        )?;
        let rows = st.query_map(params![folder_id], |r| {
            Ok(Row {
                id: r.get(0)?,
                rel_key: r.get(1)?,
                book_id: r.get(2)?,
                size: r.get(3)?,
                mtime: r.get(4)?,
                missing: r.get::<_, i64>(5)? != 0,
                cloud: r.get::<_, i64>(6)? != 0,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 中身が手元に無い本（S10）を、中身を読まずに行にする。前に読めた本で大きさと更新時刻が同じなら、
    /// 中身から作った書籍 ID（と読書の記録）をそのまま使う（読んだ後に「最適化」で手元から消えた本）。
    /// そうでなければ仮の ID（`c1-`）で、種類は拡張子、題名はファイル名。更新時刻は入れない（ダウンロードされた
    /// 後の走査で「変わった」として読み直すため）。
    fn store_offline(
        &self,
        folder: &Folder,
        c: &Candidate,
        existing: Option<&Row>,
        report: &mut ScanReport,
    ) -> Result<()> {
        report.cloud += 1;
        if let Some(r) = existing
            && !r.book_id.starts_with("c1-")
            && r.size == to_i64(c.size)
            && r.mtime == c.mtime
        {
            report.unchanged += 1;
            self.conn.execute(
                "UPDATE books SET missing = 0, cloud = 1, rel_path = ?2 WHERE id = ?1",
                params![r.id, c.rel],
            )?;
            return Ok(());
        }
        let id = BookId::placeholder(&folder.location(), &c.key, c.size);
        let format = c.dir_format.unwrap_or_else(|| format_from_ext(&c.rel));
        let title = title_from_path(&c.rel, c.dir_format.is_some());
        match existing {
            Some(r) => {
                self.conn.execute(
                    "UPDATE books SET rel_path = ?2, rel_key = ?3, book_id = ?4, quick_id = ?4,
                     full_id = NULL, kind = ?5, title = ?6, authors = NULL, pages = NULL, size = ?7,
                     mtime = NULL, missing = 0, error = NULL, cloud = 1 WHERE id = ?1",
                    params![r.id, c.rel, c.key, id.as_str(), format.as_str(), title, to_i64(c.size)],
                )?;
                report.updated += 1;
            }
            None => {
                self.conn.execute(
                    "INSERT INTO books (folder_id, rel_path, rel_key, book_id, quick_id, kind, title,
                     size, added_at, cloud) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, 1)",
                    params![
                        folder.id,
                        c.rel,
                        c.key,
                        id.as_str(),
                        format.as_str(),
                        title,
                        to_i64(c.size),
                        now_ms()
                    ],
                )?;
                report.added += 1;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_one(
        &self,
        folder: &Folder,
        storage: &Arc<dyn Storage>,
        c: &Candidate,
        existing: Option<&Row>,
        vanishing: &mut HashMap<String, Vec<i64>>,
        opts: &ScanOptions<'_>,
        report: &mut ScanReport,
        container: bool,
    ) -> Result<()> {
        let mut error: Option<String> = None;
        let format = match c.dir_format {
            Some(f) => f,
            None => match inspect::detect_format(storage.as_ref(), &c.rel) {
                Ok(Some(f)) if f != BookFormat::Image && f != BookFormat::Folder => f,
                Ok(_) => {
                    error = Some("本の形式を判定できない".into());
                    format_from_ext(&c.rel)
                }
                Err(e) => {
                    error = Some(e.to_string());
                    format_from_ext(&c.rel)
                }
            },
        };
        let quick = match bookid::quick_id(storage.as_ref(), &c.rel) {
            Ok(q) => q,
            Err(e) => {
                // 読めないファイルは加えない（次の走査でもう一度試す）
                report.errors.push((c.rel.clone(), e.to_string()));
                return Ok(());
            }
        };
        // SMB の rar は一時領域に取り出してから読む（unRAR はパスでしか開けない。S10）
        let (storage, rel) = if format == BookFormat::Rar && error.is_none() {
            match archive::localize_rar(
                Arc::clone(storage),
                &c.rel,
                opts.extract,
                opts.members.max_member_bytes,
            ) {
                Ok(v) => v,
                Err(e) => {
                    error = Some(e.to_string());
                    (Arc::clone(storage), c.rel.clone())
                }
            }
        } else {
            (Arc::clone(storage), c.rel.clone())
        };
        let storage = &storage;
        let info = if error.is_none() {
            match inspect::inspect(storage.clone(), &rel, format, opts.pdf) {
                Ok(i) => Some(i),
                // 画像の無い書庫で、中の EPUB・PDF を本にした: 書庫そのものは本にしない（S8b。R-060）
                Err(Error::Empty) if container => {
                    if let Some(r) = existing {
                        self.conn
                            .execute("DELETE FROM books WHERE id = ?1", params![r.id])?;
                    }
                    report.found = report.found.saturating_sub(1);
                    return Ok(());
                }
                Err(e) => {
                    error = Some(e.to_string());
                    None
                }
            }
        } else {
            None
        };
        if let Some(e) = &error {
            report.errors.push((c.rel.clone(), e.clone()));
        }
        let (book_id, full) = self.resolve_id(
            storage.as_ref(),
            &rel,
            &quick,
            existing.map(|r| r.id),
            opts,
            report,
        )?;
        let title = info
            .as_ref()
            .and_then(|i| i.title.clone())
            .unwrap_or_else(|| title_from_path(&c.rel, c.dir_format.is_some()));
        self.store_row(
            folder, c, existing, vanishing, format, &quick, &book_id, full, info, title, error,
            report,
        )
    }

    /// 書庫の中の EPUB・PDF を読んで行にする（S8b。R-060）。本にした項目の数を返す（書庫でなければ 0）。
    #[allow(clippy::too_many_arguments)]
    fn scan_members(
        &self,
        folder: &Folder,
        storage: &Arc<dyn Storage>,
        c: &Candidate,
        by_key: &HashMap<&str, &Row>,
        vanishing: &mut HashMap<String, Vec<i64>>,
        opts: &ScanOptions<'_>,
        report: &mut ScanReport,
        seen: &mut HashSet<String>,
    ) -> Result<usize> {
        if !matches!(
            inspect::detect_format(storage.as_ref(), &c.rel),
            Ok(Some(BookFormat::Zip | BookFormat::Rar))
        ) {
            return Ok(0);
        }
        // SMB の rar は一時領域に取り出す（S10）。読めない書庫は、書庫の行（scan_one）に理由を残す
        let Ok((storage, arel)) = archive::localize_rar(
            Arc::clone(storage),
            &c.rel,
            opts.extract,
            opts.members.max_member_bytes,
        ) else {
            return Ok(0);
        };
        let storage = &storage;
        let Ok(members) = archive::list_members(storage.as_ref(), &arel, opts.members) else {
            return Ok(0);
        };
        for m in &members {
            let rel = member_key(&c.rel, &m.name);
            let mc = Candidate {
                key: nfc(&rel),
                rel,
                size: m.size,
                // 書庫の中の本の行には書庫の更新時刻を入れる（書庫が変わったら読み直す）
                mtime: c.mtime,
                dir_format: None,
                offline: false,
            };
            seen.insert(mc.key.clone());
            report.found += 1;
            let existing = by_key.get(mc.key.as_str()).copied();
            let opened = archive::open_member(
                storage.as_ref(),
                &arel,
                &m.name,
                opts.members,
                opts.extract,
            )
            .and_then(|x| x.storage());
            let (st, inner) = match opened {
                Ok(v) => v,
                Err(e) => {
                    report.errors.push((mc.rel.clone(), e.to_string()));
                    continue;
                }
            };
            let mut error: Option<String> = None;
            let format = match inspect::detect_format(st.as_ref(), &inner) {
                Ok(Some(f @ (BookFormat::Epub | BookFormat::Pdf))) => f,
                Ok(_) => {
                    error = Some("本の形式を判定できない".into());
                    m.format
                }
                Err(e) => {
                    error = Some(e.to_string());
                    m.format
                }
            };
            let quick = match bookid::quick_id(st.as_ref(), &inner) {
                Ok(q) => q,
                Err(e) => {
                    report.errors.push((mc.rel.clone(), e.to_string()));
                    continue;
                }
            };
            let info = if error.is_none() {
                match inspect::inspect(Arc::clone(&st), &inner, format, opts.pdf) {
                    Ok(i) => Some(i),
                    Err(e) => {
                        error = Some(e.to_string());
                        None
                    }
                }
            } else {
                None
            };
            if let Some(e) = &error {
                report.errors.push((mc.rel.clone(), e.clone()));
            }
            let (book_id, full) = self.resolve_id(
                st.as_ref(),
                &inner,
                &quick,
                existing.map(|r| r.id),
                opts,
                report,
            )?;
            let title = info
                .as_ref()
                .and_then(|i| i.title.clone())
                .unwrap_or_else(|| title_from_path(&m.name, false));
            self.store_row(
                folder, &mc, existing, vanishing, format, &quick, &book_id, full, info, title,
                error, report,
            )?;
        }
        Ok(members.len())
    }

    /// 読んだ本を行に書く（新しく加える・読み直した行を更新する・動いた本の行をつなぐ）。
    #[allow(clippy::too_many_arguments)]
    fn store_row(
        &self,
        folder: &Folder,
        c: &Candidate,
        existing: Option<&Row>,
        vanishing: &mut HashMap<String, Vec<i64>>,
        format: BookFormat,
        quick: &BookId,
        book_id: &BookId,
        full: Option<BookId>,
        info: Option<inspect::BookInfo>,
        title: String,
        error: Option<String>,
        report: &mut ScanReport,
    ) -> Result<()> {
        let authors = info
            .as_ref()
            .filter(|i| !i.authors.is_empty())
            .map(|i| i.authors.join(" / "));
        let pages = info.as_ref().and_then(|i| i.pages).map(i64::from);
        let full_s = full.as_ref().map(|f| f.to_string());

        // 同じ書籍 ID の「見つからない」行があれば、動いた本としてつなぐ（加えた日を保つ）
        let moved_row = if existing.is_none() {
            vanishing.get_mut(book_id.as_str()).and_then(|v| v.pop())
        } else {
            None
        };
        let target = existing.map(|r| r.id).or(moved_row);
        match target {
            Some(id) => {
                self.conn.execute(
                    "UPDATE books SET rel_path = ?2, rel_key = ?3, book_id = ?4, quick_id = ?5,
                     full_id = ?6, kind = ?7, title = ?8, authors = ?9, pages = ?10, size = ?11,
                     mtime = ?12, missing = 0, error = ?13, cloud = 0 WHERE id = ?1",
                    params![
                        id,
                        c.rel,
                        c.key,
                        book_id.as_str(),
                        quick.as_str(),
                        full_s,
                        format.as_str(),
                        title,
                        authors,
                        pages,
                        to_i64(c.size),
                        c.mtime,
                        error
                    ],
                )?;
                if existing.is_some() {
                    report.updated += 1;
                } else {
                    report.moved += 1;
                }
            }
            None => {
                self.conn.execute(
                    "INSERT INTO books (folder_id, rel_path, rel_key, book_id, quick_id, full_id,
                     kind, title, authors, pages, size, mtime, added_at, error)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![
                        folder.id,
                        c.rel,
                        c.key,
                        book_id.as_str(),
                        quick.as_str(),
                        full_s,
                        format.as_str(),
                        title,
                        authors,
                        pages,
                        to_i64(c.size),
                        c.mtime,
                        now_ms(),
                        error
                    ],
                )?;
                report.added += 1;
            }
        }
        Ok(())
    }

    /// 速い ID が他の本と同じなら、全体のハッシュで判定し直す（PLAN §4.2）。
    ///
    /// 中身が同じ（複製）なら同じ ID。違えば衝突で、関係する本を全部、全体の ID（`f1-…`）にする
    /// （どの端末でも、両方の本を持っていれば同じ ID になる）。それまで速い ID に付いていた記録は、
    /// 先にあった本の全体の ID へ移す。
    fn resolve_id(
        &self,
        storage: &dyn Storage,
        rel: &str,
        quick: &BookId,
        this_row: Option<i64>,
        opts: &ScanOptions<'_>,
        report: &mut ScanReport,
    ) -> Result<(BookId, Option<BookId>)> {
        let mut st = self.conn.prepare(
            "SELECT b.id, f.path, b.rel_path, b.book_id, b.full_id FROM books b
             JOIN folders f ON f.id = b.folder_id
             WHERE b.quick_id = ?1 AND b.missing = 0 AND b.id != ?2",
        )?;
        let others: Vec<(i64, String, String, String, Option<String>)> = st
            .query_map(params![quick.as_str(), this_row.unwrap_or(-1)], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(st);
        if others.is_empty() {
            return Ok((quick.clone(), None));
        }
        let mine = bookid::full_id(storage, rel)?;
        let mut fulls = Vec::new();
        for (id, fpath, orel, obook, ofull) in others {
            let full = match ofull.and_then(|f| BookId::parse(&f).ok()) {
                Some(f) => f,
                None => match full_id_at(&fpath, &orel, opts) {
                    Ok(f) => {
                        self.conn.execute(
                            "UPDATE books SET full_id = ?2 WHERE id = ?1",
                            params![id, f.as_str()],
                        )?;
                        f
                    }
                    // 消えた・読めない本は比べない（次の走査で「見つからない」になる）
                    Err(_) => continue,
                },
            };
            fulls.push((id, obook, full));
        }
        let collided = fulls.iter().any(|(_, _, f)| *f != mine);
        if !collided {
            return Ok(match fulls.first() {
                Some((_, obook, _)) => (BookId::parse(obook)?, Some(mine)),
                None => (quick.clone(), Some(mine)),
            });
        }
        report.collisions += 1;
        for (id, obook, full) in &fulls {
            if obook == quick.as_str() {
                self.conn.execute(
                    "UPDATE books SET book_id = ?2 WHERE id = ?1",
                    params![id, full.as_str()],
                )?;
                self.move_records(quick, full)?;
            }
        }
        Ok((mine.clone(), Some(mine)))
    }

    /// 書籍 ID に付いた記録を別の ID へ移す（移す先に既にある記録は残す）。
    fn move_records(&self, from: &BookId, to: &BookId) -> Result<()> {
        for table in ["positions", "settings", "highlights"] {
            self.conn.execute(
                &format!("UPDATE OR IGNORE {table} SET book_id = ?2 WHERE book_id = ?1"),
                params![from.as_str(), to.as_str()],
            )?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 一覧

    /// 本の一覧。
    pub fn books(&self, q: &BookQuery) -> Result<Vec<BookEntry>> {
        let mut st = self.conn.prepare(
            "SELECT b.id, b.book_id, b.folder_id, f.path, b.rel_path, b.kind, b.title, b.authors,
                    b.pages, b.size, b.mtime, b.added_at, b.last_opened, b.missing, b.error,
                    p.progress, b.cloud
             FROM books b JOIN folders f ON f.id = b.folder_id
             LEFT JOIN positions p ON p.book_id = b.book_id
             WHERE (?1 IS NULL OR b.folder_id = ?1) AND (?2 = 0 OR b.missing = 0)",
        )?;
        let rows = st.query_map(params![q.folder, i64::from(q.hide_missing)], entry_from_row)?;
        let mut out = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if let Some(t) = q.text.as_deref().filter(|t| !t.trim().is_empty()) {
            let needle = normalize_for_search(t.trim());
            out.retain(|b| {
                normalize_for_search(&b.title).contains(&needle)
                    || b.authors
                        .as_deref()
                        .is_some_and(|a| normalize_for_search(a).contains(&needle))
            });
        }
        // 題名・著者は NFKC＋小文字にしてから自然順で比べる（全角の英数字も半角と同じ所に並ぶ）
        let mut keyed: Vec<(String, Option<String>, BookEntry)> = out
            .into_iter()
            .map(|b| {
                let t = normalize_for_search(&b.title);
                let a = b.authors.as_deref().map(normalize_for_search);
                (t, a, b)
            })
            .collect();
        type Keyed = (String, Option<String>, BookEntry);
        let title = |a: &Keyed, b: &Keyed| {
            natural_cmp(&a.0, &b.0).then_with(|| natural_cmp(&a.2.rel_path, &b.2.rel_path))
        };
        match q.sort {
            BookSort::Title => keyed.sort_by(title),
            BookSort::Author => keyed.sort_by(|a, b| {
                // 著者の無い本は後ろ
                match (&a.1, &b.1) {
                    (Some(x), Some(y)) => natural_cmp(x, y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
                .then_with(|| title(a, b))
            }),
            BookSort::Added => {
                keyed.sort_by(|a, b| b.2.added_at.cmp(&a.2.added_at).then_with(|| title(a, b)))
            }
            BookSort::Opened => keyed.sort_by(|a, b| match (a.2.last_opened, b.2.last_opened) {
                (Some(x), Some(y)) => y.cmp(&x).then_with(|| title(a, b)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => title(a, b),
            }),
            BookSort::Path => keyed.sort_by(|a, b| {
                a.2.folder_id
                    .cmp(&b.2.folder_id)
                    .then_with(|| natural_cmp(&a.2.rel_path, &b.2.rel_path))
            }),
        }
        let mut out: Vec<BookEntry> = keyed.into_iter().map(|k| k.2).collect();
        if q.reverse {
            out.reverse();
        }
        if let Some(n) = q.limit {
            out.truncate(n);
        }
        Ok(out)
    }

    /// パス（ファイルかフォルダ）からライブラリの本を探す。
    pub fn find_by_path(&self, path: &Path) -> Result<Option<BookEntry>> {
        let abs = std::fs::canonicalize(path)?;
        for f in self.folders()? {
            let Ok(rest) = abs.strip_prefix(&f.path) else {
                continue;
            };
            let rel: Vec<String> = rest
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let key = nfc(&rel.join("/"));
            let mut st = self.conn.prepare(
                "SELECT b.id, b.book_id, b.folder_id, f.path, b.rel_path, b.kind, b.title,
                        b.authors, b.pages, b.size, b.mtime, b.added_at, b.last_opened, b.missing,
                        b.error, p.progress, b.cloud
                 FROM books b JOIN folders f ON f.id = b.folder_id
                 LEFT JOIN positions p ON p.book_id = b.book_id
                 WHERE b.folder_id = ?1 AND b.rel_key = ?2",
            )?;
            if let Some(e) = st
                .query_row(params![f.id, key], entry_from_row)
                .optional()?
            {
                return Ok(Some(e));
            }
        }
        Ok(None)
    }

    /// フォルダの中の相対パス（NFC で比べる）から本を探す（S10: SMB のフォルダはパスを canonicalize できない）。
    pub fn find_by_rel(&self, folder_id: i64, rel: &str) -> Result<BookEntry> {
        let key = nfc(rel);
        self.conn
            .query_row(
                "SELECT b.id, b.book_id, b.folder_id, f.path, b.rel_path, b.kind, b.title,
                        b.authors, b.pages, b.size, b.mtime, b.added_at, b.last_opened, b.missing,
                        b.error, p.progress, b.cloud
                 FROM books b JOIN folders f ON f.id = b.folder_id
                 LEFT JOIN positions p ON p.book_id = b.book_id
                 WHERE b.folder_id = ?1 AND b.rel_key = ?2",
                params![folder_id, key],
                entry_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(rel.to_string()))
    }

    /// ライブラリの本の数（見つからない本を含む。S5: 空のライブラリの表示）。
    pub fn book_count(&self) -> Result<usize> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM books", [], |r| r.get(0))?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// 行の番号（[`BookEntry::row`]）から本を探す（S5: 画面が本を開くとき）。
    pub fn entry_by_row(&self, row: i64) -> Result<Option<BookEntry>> {
        self.entry_where("b.id = ?1", &row)
    }

    /// 書籍 ID から本を探す（同じ ID の行が複数あれば、見つかる本を先に、次に行の番号の小さい方。
    /// S5: 表紙の URL スキームが表紙を作るとき）。
    pub fn entry_by_book_id(&self, id: &BookId) -> Result<Option<BookEntry>> {
        self.entry_where("b.book_id = ?1", &id.as_str())
    }

    fn entry_where(&self, cond: &str, arg: &dyn rusqlite::ToSql) -> Result<Option<BookEntry>> {
        let sql = format!(
            "SELECT b.id, b.book_id, b.folder_id, f.path, b.rel_path, b.kind, b.title, b.authors,
                    b.pages, b.size, b.mtime, b.added_at, b.last_opened, b.missing, b.error,
                    p.progress, b.cloud
             FROM books b JOIN folders f ON f.id = b.folder_id
             LEFT JOIN positions p ON p.book_id = b.book_id
             WHERE {cond} ORDER BY b.missing, b.id LIMIT 1"
        );
        Ok(self
            .conn
            .query_row(&sql, [arg], entry_from_row)
            .optional()?)
    }

    /// 本を開いた時刻を記録する（同じ書籍 ID の行すべて）。
    pub fn mark_opened(&self, id: &BookId, when: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET last_opened = ?2 WHERE book_id = ?1",
            params![id.as_str(), when],
        )?;
        Ok(())
    }

    /// 書籍 ID の題名（ライブラリにあれば）。
    pub fn title_of(&self, id: &BookId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT title FROM books WHERE book_id = ?1 ORDER BY missing, id LIMIT 1",
                params![id.as_str()],
                |r| r.get(0),
            )
            .optional()?)
    }

    // -----------------------------------------------------------------------
    // 読書位置・表示設定・ハイライト

    /// 読書位置。
    pub fn position(&self, id: &BookId) -> Result<Option<ReadingPosition>> {
        let s: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM positions WHERE book_id = ?1",
                params![id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        s.map(|s| serde_json::from_str(&s).map_err(Error::from))
            .transpose()
    }

    /// 読書位置を書く（時刻は前の記録より必ず新しくする）。開いた時刻も記録する。
    pub fn set_position(
        &self,
        id: &BookId,
        locator: Locator,
        progress: f64,
        device: &str,
    ) -> Result<ReadingPosition> {
        if id.is_placeholder() {
            return Err(Error::Offline(format!("仮の書籍 ID には記録を付けない: {id}")));
        }
        let now = now_ms();
        let prev = self.position(id)?.map(|p| p.updated_at);
        let p = ReadingPosition {
            locator,
            progress,
            updated_at: next_stamp(now, prev),
            device: device.to_string(),
        };
        p.validate()?;
        self.put_position(id, &p)?;
        self.mark_opened(id, now)?;
        Ok(p)
    }

    fn put_position(&self, id: &BookId, p: &ReadingPosition) -> Result<()> {
        self.conn.execute(
            "INSERT INTO positions (book_id, progress, updated_at, device, data)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(book_id) DO UPDATE SET progress = ?2, updated_at = ?3, device = ?4, data = ?5",
            params![
                id.as_str(),
                p.progress,
                p.updated_at,
                p.device,
                serde_json::to_string(p)?
            ],
        )?;
        Ok(())
    }

    /// 表示設定。
    pub fn settings(&self, id: &BookId) -> Result<Option<BookSettings>> {
        let s: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM settings WHERE book_id = ?1",
                params![id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        s.map(|s| serde_json::from_str(&s).map_err(Error::from))
            .transpose()
    }

    /// 表示設定を書く（`values` の時刻・端末は無視して、今の時刻と `device` にする）。
    pub fn set_settings(
        &self,
        id: &BookId,
        values: &BookSettings,
        device: &str,
    ) -> Result<BookSettings> {
        if id.is_placeholder() {
            return Err(Error::Offline(format!("仮の書籍 ID には記録を付けない: {id}")));
        }
        let prev = self.settings(id)?.map(|s| s.updated_at);
        let s = BookSettings {
            updated_at: next_stamp(now_ms(), prev),
            device: device.to_string(),
            ..values.clone()
        };
        s.validate()?;
        self.put_settings(id, &s)?;
        Ok(s)
    }

    fn put_settings(&self, id: &BookId, s: &BookSettings) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (book_id, updated_at, device, data) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(book_id) DO UPDATE SET updated_at = ?2, device = ?3, data = ?4",
            params![
                id.as_str(),
                s.updated_at,
                s.device,
                serde_json::to_string(s)?
            ],
        )?;
        Ok(())
    }

    /// ハイライトの一覧（`include_deleted` なら削除の印も）。
    pub fn highlights(&self, id: &BookId, include_deleted: bool) -> Result<Vec<Highlight>> {
        let mut st = self.conn.prepare(
            "SELECT data FROM highlights WHERE book_id = ?1 AND (?2 = 1 OR deleted = 0) ORDER BY id",
        )?;
        let rows = st.query_map(params![id.as_str(), i64::from(include_deleted)], |r| {
            r.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for s in rows {
            out.push(serde_json::from_str(&s?)?);
        }
        Ok(out)
    }

    fn highlight(&self, id: &BookId, hid: &str) -> Result<Option<Highlight>> {
        let s: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM highlights WHERE book_id = ?1 AND id = ?2",
                params![id.as_str(), hid],
                |r| r.get(0),
            )
            .optional()?;
        s.map(|s| serde_json::from_str(&s).map_err(Error::from))
            .transpose()
    }

    fn put_highlight(&self, id: &BookId, h: &Highlight) -> Result<()> {
        self.conn.execute(
            "INSERT INTO highlights (book_id, id, updated_at, device, deleted, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(book_id, id) DO UPDATE SET updated_at = ?3, device = ?4, deleted = ?5, data = ?6",
            params![
                id.as_str(),
                h.id,
                h.updated_at,
                h.device,
                i64::from(h.deleted),
                serde_json::to_string(h)?
            ],
        )?;
        Ok(())
    }

    /// ハイライトを足す。
    pub fn add_highlight(
        &self,
        id: &BookId,
        anchor: HighlightAnchor,
        color: &str,
        note: Option<&str>,
        text: Option<&str>,
        device: &str,
    ) -> Result<Highlight> {
        if id.is_placeholder() {
            return Err(Error::Offline(format!("仮の書籍 ID には記録を付けない: {id}")));
        }
        let now = now_ms();
        let h = Highlight {
            id: random_hex(16),
            anchor,
            color: color.to_string(),
            note: note.map(str::to_string),
            text: text.map(str::to_string),
            created_at: now,
            updated_at: now,
            device: device.to_string(),
            deleted: false,
        };
        h.validate()?;
        self.put_highlight(id, &h)?;
        Ok(h)
    }

    /// ハイライトの色・メモを変える（`None` の項目は変えない。`Some("")` のメモは消す）。
    pub fn update_highlight(
        &self,
        id: &BookId,
        hid: &str,
        color: Option<&str>,
        note: Option<&str>,
        device: &str,
    ) -> Result<Highlight> {
        let mut h = self
            .highlight(id, hid)?
            .filter(|h| !h.deleted)
            .ok_or_else(|| Error::NotFound(format!("ハイライト {hid}")))?;
        if let Some(c) = color {
            if !is_valid_color(c) {
                return Err(Error::InvalidPath(format!("色の形ではない: {c}")));
            }
            h.color = c.to_string();
        }
        if let Some(n) = note {
            h.note = (!n.is_empty()).then(|| n.to_string());
        }
        h.updated_at = next_stamp(now_ms(), Some(h.updated_at));
        h.device = device.to_string();
        h.validate()?;
        self.put_highlight(id, &h)?;
        Ok(h)
    }

    /// ハイライトを消す（削除の印にする）。
    pub fn delete_highlight(&self, id: &BookId, hid: &str, device: &str) -> Result<Highlight> {
        let mut h = self
            .highlight(id, hid)?
            .ok_or_else(|| Error::NotFound(format!("ハイライト {hid}")))?;
        if !h.deleted {
            h.tombstone(now_ms(), device);
            self.put_highlight(id, &h)?;
        }
        Ok(h)
    }

    // -----------------------------------------------------------------------
    // 同期

    /// 書籍 ID ごとの記録（題名はライブラリから）。
    pub fn records(&self, ids: &BTreeSet<BookId>) -> Result<Records> {
        let mut out = Records::new();
        // 仮の ID（S10）の本は同期しない（端末をまたいで同じ本を指さない）
        for id in ids.iter().filter(|i| !i.is_placeholder()) {
            let r = BookRecord {
                title: self.title_of(id)?,
                position: self.position(id)?,
                settings: self.settings(id)?,
                highlights: self.highlights(id, true)?,
            };
            out.insert(id.clone(), r);
        }
        Ok(out)
    }

    /// 併合した記録をライブラリに書く（手元より新しいものだけ。併合と同じ規則で比べる）。
    ///
    /// 同期は裏のスレッドで別の接続から呼ばれる（S11）。読み出しから取り込みまでの間に画面が手元の位置を
    /// 書いていても、古い記録で上書きしないよう、書き込みのトランザクション（`BEGIN IMMEDIATE`）の中で
    /// 今の記録と比べ直す。
    pub fn apply_records(&self, merged: &Records) -> Result<usize> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let mut n = 0;
        for (id, r) in merged {
            if id.is_placeholder() {
                continue;
            }
            if let Some(p) = &r.position
                && self
                    .position(id)?
                    .is_none_or(|cur| sync::newer_position(p, &cur))
            {
                self.put_position(id, p)?;
                n += 1;
            }
            if let Some(s) = &r.settings
                && self
                    .settings(id)?
                    .is_none_or(|cur| sync::newer_settings(s, &cur))
            {
                self.put_settings(id, s)?;
                n += 1;
            }
            for h in &r.highlights {
                if self
                    .highlight(id, &h.id)?
                    .is_none_or(|cur| sync::newer_highlight(h, &cur))
                {
                    self.put_highlight(id, h)?;
                    n += 1;
                }
            }
        }
        tx.commit()?;
        Ok(n)
    }

    /// ライブラリのフォルダで同期を 1 回行う（S11。画面の自動の同期が呼ぶ）。ローカル（iCloud Drive の
    /// フォルダを含む）は [`Library::sync_folder`]、SMB は `remote` から保管場所を作って
    /// [`Library::sync_storage_folder`]。時間がかかる（SMB の接続は 10 秒まで）ので画面のスレッドでは呼ばない。
    pub fn sync_library_folder(
        &self,
        folder: &Folder,
        device: &DeviceInfo,
        remote: Option<&dyn RemoteStorages>,
        dry_run: bool,
    ) -> Result<SyncReport> {
        if folder.is_remote() {
            let storage = open_location(&folder.location(), remote)?;
            self.sync_storage_folder(folder, storage.as_ref(), device, dry_run)
        } else {
            self.sync_folder(&folder.path, device, dry_run)
        }
    }

    /// 本のフォルダ `folder` で同期を 1 回行う: 他の端末の記録を読んで併合し、ライブラリに取り込み、
    /// 自分の同期ファイルを書く。`dry_run` なら何も書かずに、変わる所だけを返す。
    ///
    /// 自分の同期ファイルには、このフォルダの下にある本と、他の端末のファイルに出てくる本の、
    /// 併合した後の記録を書く（他の端末のファイルが失われても、残った端末から引き継げる）。
    pub fn sync_folder(
        &self,
        folder: &Path,
        device: &DeviceInfo,
        dry_run: bool,
    ) -> Result<SyncReport> {
        let abs = std::fs::canonicalize(folder)?;
        let mut ids = BTreeSet::new();
        let mut covered = false;
        for f in self.folders()? {
            if f.is_remote() {
                continue;
            }
            if f.path.starts_with(&abs) || abs.starts_with(&f.path) {
                covered = true;
                for b in self.books(&BookQuery {
                    folder: Some(f.id),
                    ..BookQuery::default()
                })? {
                    if b.path.starts_with(&abs) {
                        ids.insert(b.book_id);
                    }
                }
            }
        }
        if !covered {
            return Err(Error::NotFound(format!(
                "ライブラリに加えていないフォルダ: {}（先に tv lib add）",
                abs.display()
            )));
        }
        let read = sync::read_folder(&abs, &device.id)?;
        self.sync_with(
            ids,
            read,
            sync::own_file_path(&abs, &device.id),
            device,
            dry_run,
            &|f| sync::needs_write(&abs, f),
            &|f| sync::write_own(&abs, f),
        )
    }

    /// SMB の共有のフォルダ（S10）で同期を 1 回行う。規則は [`Library::sync_folder`] と同じで、読み書きは保管場所
    /// を通す（書くのは `.teraviewer/sync/<端末 ID>.json` だけ。一時ファイル→rename）。`storage` は `folder` の根。
    pub fn sync_storage_folder(
        &self,
        folder: &Folder,
        storage: &dyn Storage,
        device: &DeviceInfo,
        dry_run: bool,
    ) -> Result<SyncReport> {
        let ids: BTreeSet<BookId> = self
            .books(&BookQuery {
                folder: Some(folder.id),
                ..BookQuery::default()
            })?
            .into_iter()
            .map(|b| b.book_id)
            .collect();
        let read = sync::read_storage(storage, &device.id)?;
        self.sync_with(
            ids,
            read,
            PathBuf::from(sync::own_file_rel(&device.id)),
            device,
            dry_run,
            &|f| sync::needs_write_storage(storage, f),
            &|f| sync::write_own_storage(storage, f),
        )
    }

    /// 同期の共通の手順: 他の端末の記録と併合 → ライブラリに取り込む → 自分のファイルを書く。
    #[allow(clippy::too_many_arguments)]
    fn sync_with(
        &self,
        mut ids: BTreeSet<BookId>,
        read: sync::FolderRead,
        own_file: PathBuf,
        device: &DeviceInfo,
        dry_run: bool,
        needs_write: &dyn Fn(&SyncFile) -> Result<bool>,
        write_own: &dyn Fn(&SyncFile) -> Result<bool>,
    ) -> Result<SyncReport> {
        for f in &read.files {
            ids.extend(f.file.books.keys().cloned());
        }
        let local = self.records(&ids)?;
        let merged = sync::merge(&local, read.files.iter().map(|f| &f.file.books));
        let changes = sync::diff(&local, &merged);
        let books: Records = merged
            .into_iter()
            .filter(|(_, r)| !r.is_empty())
            .map(|(id, mut r)| {
                // 読み手が切る長さに合わせる（同じ中身なら書き直さないため）
                r.title = r
                    .title
                    .map(|t| t.chars().take(sync::MAX_TITLE_CHARS).collect());
                (id, r)
            })
            .collect();
        let file = SyncFile::new(
            DeviceRef {
                id: device.id.clone(),
                name: device.name.clone(),
            },
            now_ms(),
            books,
        );
        let mut report = SyncReport {
            files: read
                .files
                .iter()
                .map(|f| {
                    (
                        f.path.clone(),
                        f.file.device.id.clone(),
                        f.is_own,
                        f.is_copy,
                    )
                })
                .collect(),
            issues: read.issues,
            pending: read.pending,
            device_names: read
                .files
                .iter()
                .filter_map(|f| {
                    f.file
                        .device
                        .name
                        .as_ref()
                        .map(|n| (f.file.device.id.clone(), n.chars().take(64).collect()))
                })
                .collect(),
            remote_positions: {
                let mut m: std::collections::BTreeMap<BookId, ReadingPosition> =
                    std::collections::BTreeMap::new();
                for f in read.files.iter().filter(|f| !f.is_own) {
                    for (id, r) in &f.file.books {
                        let Some(p) = &r.position else { continue };
                        if p.device == device.id {
                            continue;
                        }
                        match m.get(id) {
                            Some(cur) if !sync::newer_position(p, cur) => {}
                            _ => {
                                m.insert(id.clone(), p.clone());
                            }
                        }
                    }
                }
                m
            },
            own_file,
            books_in_file: file.books.len(),
            ..SyncReport::default()
        };
        if dry_run {
            report.own_file_written = needs_write(&file)?;
        } else {
            self.apply_records(&file.books)?;
            report.own_file_written = write_own(&file)?;
        }
        report.changes = changes;
        Ok(report)
    }
}

fn folder_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Folder> {
    Ok(Folder {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        added_at: r.get(2)?,
        last_scan: r.get(3)?,
        unavailable: r.get::<_, i64>(4)? != 0,
    })
}

fn entry_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BookEntry> {
    let folder: String = r.get(3)?;
    let rel: String = r.get(4)?;
    let book_id: String = r.get(1)?;
    let kind: String = r.get(5)?;
    let bad = |i: usize, m: String| {
        rusqlite::Error::FromSqlConversionFailure(
            i,
            rusqlite::types::Type::Text,
            Box::new(Error::Corrupt(m)),
        )
    };
    let (path, member) = match split_member_key(&rel) {
        Some((a, m)) => (Path::new(&folder).join(a), Some(m.to_string())),
        None => (Path::new(&folder).join(&rel), None),
    };
    Ok(BookEntry {
        row: r.get(0)?,
        book_id: BookId::parse(&book_id).map_err(|e| bad(1, e.to_string()))?,
        folder_id: r.get(2)?,
        folder: PathBuf::from(&folder),
        path,
        member,
        rel_path: rel,
        format: BookFormat::parse(&kind).ok_or_else(|| bad(5, format!("種類: {kind}")))?,
        title: r.get(6)?,
        authors: r.get(7)?,
        pages: r
            .get::<_, Option<i64>>(8)?
            .and_then(|p| u32::try_from(p).ok()),
        size: u64::try_from(r.get::<_, i64>(9)?).unwrap_or(0),
        modified: r.get(10)?,
        added_at: r.get(11)?,
        last_opened: r.get(12)?,
        missing: r.get::<_, i64>(13)? != 0,
        error: r.get(14)?,
        progress: r.get(15)?,
        cloud: r.get::<_, i64>(16)? != 0,
    })
}

/// フォルダ（ローカルのパスか SMB の URL）の中の本（書庫の中の本は取り出して）の全体の ID。
fn full_id_at(folder: &str, rel: &str, opts: &ScanOptions<'_>) -> Result<BookId> {
    let st = open_location(folder, opts.remote)?;
    let (s, r) = archive::open_book_in(st, rel, opts.members, opts.extract)?;
    bookid::full_id(s.as_ref(), &r)
}

/// フォルダをたどって本の候補を集める。中止されたら `None`。
/// フォルダをたどった結果。
#[derive(Debug, Default)]
struct Listing {
    /// 見つけた本の候補。
    candidates: Vec<Candidate>,
    /// 一覧を読めなかった中のフォルダ（NFC の相対パス）。この下の本は消さない（S10a）。
    unreadable: Vec<String>,
}

/// `key`（NFC の相対パス。書庫の中の本は `<書庫>//<項目>`）が、`dirs` のどれか、またはその下にあるか。
fn under_any(key: &str, dirs: &[String]) -> bool {
    dirs.iter().any(|d| {
        key.strip_prefix(d.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// フォルダをたどって本の候補を集める。中止したら `None`。一番上のフォルダが読めなければ `Err`（呼ぶ側が
/// 「届かない」にする）。中のフォルダが読めなければ飛ばして `unreadable` に入れる。
fn enumerate(
    storage: &dyn Storage,
    root: &Path,
    opts: &ScanOptions<'_>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&ScanProgress<'_>),
) -> Result<Option<Listing>> {
    let mut out = Vec::new();
    let mut unreadable = Vec::new();
    let mut stack = vec![(String::new(), 0usize)];
    let mut seen_entries = 0usize;
    let mtime = |rel: &str| -> Option<i64> {
        storage
            .metadata(rel)
            .ok()
            .and_then(|m| m.modified)
            .map(system_time_ms)
    };
    while let Some((dir, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let entries = match storage.list(&dir) {
            Ok(e) => e,
            Err(e) if dir.is_empty() => return Err(e),
            Err(_) => {
                // 読めない中のフォルダ（権限等）は飛ばし、その下の本は消さない（S10a）
                unreadable.push(nfc(&dir));
                continue;
            }
        };
        seen_entries += entries.len();
        if seen_entries > opts.max_entries {
            return Err(Error::Limit(format!(
                "フォルダの中の項目が {} を超えた",
                opts.max_entries
            )));
        }
        let join = |name: &str| {
            if dir.is_empty() {
                name.to_string()
            } else {
                format!("{dir}/{name}")
            }
        };
        if !dir.is_empty() {
            // 展開済みの EPUB・画像のフォルダは 1 冊の本として扱い、中へは入らない
            let has_meta_inf = entries
                .iter()
                .any(|e| e.kind == EntryKind::Dir && e.name == "META-INF");
            let dir_format = if has_meta_inf
                && storage
                    .metadata(&format!("{dir}/META-INF/container.xml"))
                    .is_ok()
            {
                Some(BookFormat::Epub)
            } else if entries.iter().any(|e| {
                e.kind == EntryKind::File && !e.name.starts_with('.') && is_image_name(&e.name)
            }) {
                Some(BookFormat::Folder)
            } else {
                None
            };
            if let Some(f) = dir_format {
                let size = entries
                    .iter()
                    .filter(|e| e.kind == EntryKind::File && !e.name.starts_with('.'))
                    .map(|e| e.size)
                    .sum();
                out.push(Candidate {
                    key: nfc(&dir),
                    mtime: mtime(&dir),
                    rel: dir.clone(),
                    size,
                    dir_format: Some(f),
                    // フォルダの本の中に手元に無いファイルがあれば、読まずに載せる
                    offline: entries.iter().any(|e| e.kind == EntryKind::File && e.offline),
                });
                progress(&ScanProgress {
                    folder: root,
                    phase: ScanPhase::Listing,
                    done: out.len(),
                    total: out.len(),
                    current: &dir,
                });
                continue;
            }
        }
        for e in &entries {
            if e.name.starts_with('.') || SKIP_DIRS.contains(&e.name.as_str()) {
                continue;
            }
            let rel = join(&e.name);
            match e.kind {
                EntryKind::Dir => {
                    if depth + 1 < opts.max_depth {
                        stack.push((rel, depth + 1));
                    }
                }
                EntryKind::File => {
                    if !ext_of(&e.name).is_some_and(|x| BOOK_EXTS.contains(&x.as_str())) {
                        continue;
                    }
                    out.push(Candidate {
                        key: nfc(&rel),
                        // 一覧に更新時刻があれば使う（SMB で 1 件ずつ問い合わせない。S10）
                        mtime: e.modified.map(system_time_ms).or_else(|| mtime(&rel)),
                        rel,
                        size: e.size,
                        dir_format: None,
                        offline: e.offline,
                    });
                }
            }
        }
        progress(&ScanProgress {
            folder: root,
            phase: ScanPhase::Listing,
            done: out.len(),
            total: out.len(),
            current: &dir,
        });
    }
    // 同じ名前（NFC と NFD の両方がある等）は 1 つにする
    let mut keys = HashSet::new();
    out.retain(|c| keys.insert(c.key.clone()));
    out.sort_by(|a, b| natural_cmp(&a.key, &b.key));
    Ok(Some(Listing {
        candidates: out,
        unreadable,
    }))
}

#[cfg(test)]
mod tests;
//! 端末間の同期の形式と併合（R-006。PLAN §4.3・§9.1 Q3）。
//!
//! 本を置いたフォルダの隠しフォルダ `.teraviewer/sync/` に、端末ごとの記録ファイル `<端末 ID>.json`
//! を置く。各端末は自分のファイルだけを書き、他の端末のファイルは読むだけ。本のフォルダと同じ経路
//! （iCloud Drive・Google Drive・OneDrive・SMB）で運ばれるので、サーバーは要らない。
//!
//! ここには、形式（[`SyncFile`]）・読み書き・併合の純粋な関数（[`merge_record`]・[`merge`]・[`diff`]）
//! だけを置く。いつ同期するか（画面・自動化）は S11 で足す。
//!
//! 併合の規則（どの順で併合しても同じ結果になる）:
//! - 読書位置・表示設定: 更新時刻の新しい方。同じ時刻なら端末 ID の大きい方（[`crate::record::lww_cmp`]）。
//!   時計のずれは、手元で書くときの時刻を「前の記録の時刻 + 1 ms」以上にして吸収する（[`crate::record::next_stamp`]）。
//! - ハイライト: ID ごとの和。同じ ID は更新時刻の新しい方。削除は記録を消さずに印（tombstone）を残す。
//!   同じ時刻の「削除」と「更新」は、消さない方を採る（PLAN §5）。
//! - 上のどれでも決まらない（同じ時刻・同じ端末で中身だけ違う）ときは、JSON の文字列の大きい方。

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bookid::BookId;
use crate::error::{Error, Result};
use crate::fsutil::write_atomic;
use crate::record::{BookSettings, Highlight, ReadingPosition, is_valid_device_id};
use crate::storage::{EntryKind, Storage};

/// 形式の名前（ファイルの `format`）。
pub const SYNC_FORMAT: &str = "teraviewer-sync";
/// 形式の版。項目を足すだけなら版は上げない（古い読み手は知らない項目を読み飛ばす）。
/// 意味を変えるときだけ上げ、古い版のアプリはそのファイルを読み飛ばす。
pub const SYNC_VERSION: u32 = 1;
/// 本のフォルダの中の、アプリが書いてよい唯一の場所。
pub const APP_DIR: &str = ".teraviewer";
/// 同期ファイルを置くフォルダ（`APP_DIR` の中）。
pub const SYNC_DIR: &str = "sync";
/// 読む同期ファイルの大きさの上限。
pub const MAX_SYNC_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// 1 冊のハイライトの数の上限（外から来たファイル）。
const MAX_HIGHLIGHTS_PER_BOOK: usize = 100_000;
/// 題名の長さの上限（文字）。
pub const MAX_TITLE_CHARS: usize = 500;
/// 1 つのフォルダで読む同期ファイルの数の上限（S11。外から置かれた大量のファイルで止まらないように）。
pub const MAX_SYNC_FILES: usize = 256;

/// 1 冊分の記録。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BookRecord {
    /// 題名（人が読むための手掛かり。併合には使わない）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 読書位置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<ReadingPosition>,
    /// 表示設定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<BookSettings>,
    /// ハイライト（ID の順。削除の印を含む）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<Highlight>,
}

impl BookRecord {
    /// 中身（位置・設定・ハイライト）が無いか。
    pub fn is_empty(&self) -> bool {
        self.position.is_none() && self.settings.is_none() && self.highlights.is_empty()
    }

    /// 題名を除いて同じか。
    pub fn same_content(&self, other: &Self) -> bool {
        self.position == other.position
            && self.settings == other.settings
            && self.highlights == other.highlights
    }
}

/// 書籍 ID ごとの記録。
pub type Records = BTreeMap<BookId, BookRecord>;

/// 書いた端末。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRef {
    /// 端末 ID。
    pub id: String,
    /// 表示用の名前。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// 同期ファイル（`.teraviewer/sync/<端末 ID>.json`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncFile {
    /// 常に [`SYNC_FORMAT`]。
    pub format: String,
    /// 形式の版。
    pub version: u32,
    /// 書いた端末。
    pub device: DeviceRef,
    /// 書いた時刻。
    pub written_at: i64,
    /// 記録。
    pub books: Records,
}

impl SyncFile {
    /// 新しく作る。
    pub fn new(device: DeviceRef, written_at: i64, books: Records) -> Self {
        Self {
            format: SYNC_FORMAT.into(),
            version: SYNC_VERSION,
            device,
            written_at,
            books,
        }
    }

    /// JSON にする（1 行。ハイライトは ID の順に並べる）。
    pub fn to_json(&self) -> Result<Vec<u8>> {
        let mut f = self.clone();
        for r in f.books.values_mut() {
            r.highlights.sort_by(|a, b| a.id.cmp(&b.id));
        }
        let mut v = serde_json::to_vec(&f)?;
        v.push(b'\n');
        Ok(v)
    }
}

/// 読み飛ばした所（ファイルは壊さず、読める所だけを使う）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncIssue {
    /// ファイル。
    pub path: PathBuf,
    /// 内容。
    pub message: String,
}

/// 同期ファイルを読む。版が新しすぎる・形式が違う・端末 ID が不正なら失敗。個々の本・記録の壊れは
/// 読み飛ばして `warnings` に書く。
pub fn parse_sync_file(bytes: &[u8], warnings: &mut Vec<String>) -> Result<SyncFile> {
    let v: Value = serde_json::from_slice(bytes)?;
    let obj = v
        .as_object()
        .ok_or_else(|| Error::Corrupt("同期ファイルが JSON のオブジェクトではない".into()))?;
    if obj.get("format").and_then(Value::as_str) != Some(SYNC_FORMAT) {
        return Err(Error::Corrupt(format!(
            "同期ファイルの format が {SYNC_FORMAT} ではない"
        )));
    }
    let version = obj
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::Corrupt("同期ファイルの version が無い".into()))?;
    if version > u64::from(SYNC_VERSION) {
        return Err(Error::Unsupported(format!(
            "同期ファイルの版 {version} はこのアプリ（版 {SYNC_VERSION} まで）より新しい"
        )));
    }
    if version == 0 {
        return Err(Error::Corrupt("同期ファイルの version が 0".into()));
    }
    let device: DeviceRef = serde_json::from_value(
        obj.get("device")
            .cloned()
            .ok_or_else(|| Error::Corrupt("同期ファイルの device が無い".into()))?,
    )?;
    if !is_valid_device_id(&device.id) {
        return Err(Error::Corrupt(format!(
            "同期ファイルの端末 ID の形が不正: {}",
            device.id
        )));
    }
    let written_at = obj.get("written_at").and_then(Value::as_i64).unwrap_or(0);
    let mut books = Records::new();
    if let Some(map) = obj.get("books").and_then(Value::as_object) {
        for (key, val) in map {
            let Ok(id) = BookId::parse(key) else {
                warnings.push(format!("書籍 ID の形ではないキーを読み飛ばした: {key:.40}"));
                continue;
            };
            if id.is_placeholder() {
                // 仮の ID（S10）は端末をまたいで同じ本を指さない
                warnings.push(format!("仮の書籍 ID を読み飛ばした: {key:.40}"));
                continue;
            }
            books.insert(id, parse_record(key, val, warnings));
        }
    }
    Ok(SyncFile {
        format: SYNC_FORMAT.into(),
        version: SYNC_VERSION,
        device,
        written_at,
        books,
    })
}

fn parse_record(key: &str, val: &Value, warnings: &mut Vec<String>) -> BookRecord {
    let mut r = BookRecord {
        title: val
            .get("title")
            .and_then(Value::as_str)
            .map(|t| t.chars().take(MAX_TITLE_CHARS).collect()),
        ..BookRecord::default()
    };
    if let Some(p) = val.get("position").filter(|p| !p.is_null()) {
        match serde_json::from_value::<ReadingPosition>(p.clone())
            .map_err(Error::from)
            .and_then(|p| p.validate().map(|()| p))
        {
            Ok(p) => r.position = Some(p),
            Err(e) => warnings.push(format!("{key}: 読書位置を読み飛ばした（{e}）")),
        }
    }
    if let Some(s) = val.get("settings").filter(|s| !s.is_null()) {
        match serde_json::from_value::<BookSettings>(s.clone())
            .map_err(Error::from)
            .and_then(|s| s.validate().map(|()| s))
        {
            Ok(s) => r.settings = Some(s),
            Err(e) => warnings.push(format!("{key}: 表示設定を読み飛ばした（{e}）")),
        }
    }
    if let Some(hs) = val.get("highlights").and_then(Value::as_array) {
        let mut by_id: BTreeMap<String, Highlight> = BTreeMap::new();
        for h in hs.iter().take(MAX_HIGHLIGHTS_PER_BOOK) {
            match serde_json::from_value::<Highlight>(h.clone())
                .map_err(Error::from)
                .and_then(|h| h.validate().map(|()| h))
            {
                Ok(h) => match by_id.get(&h.id) {
                    Some(old) if !newer_highlight(&h, old) => {}
                    _ => {
                        by_id.insert(h.id.clone(), h);
                    }
                },
                Err(e) => warnings.push(format!("{key}: ハイライトを 1 つ読み飛ばした（{e}）")),
            }
        }
        if hs.len() > MAX_HIGHLIGHTS_PER_BOOK {
            warnings.push(format!(
                "{key}: ハイライトが {MAX_HIGHLIGHTS_PER_BOOK} を超えた分を読み飛ばした"
            ));
        }
        r.highlights = by_id.into_values().collect();
    }
    r
}

/// 同点を決める最後の手段: JSON の文字列で比べる（どの順で併合しても同じ結果にするため）。
fn json_cmp<T: Serialize>(a: &T, b: &T) -> Ordering {
    let x = serde_json::to_string(a).unwrap_or_default();
    let y = serde_json::to_string(b).unwrap_or_default();
    x.cmp(&y)
}

/// 読書位置 `a` が `b` より新しいか（併合と同じ規則。S11 でライブラリへの取り込みにも使う）。
pub fn newer_position(a: &ReadingPosition, b: &ReadingPosition) -> bool {
    a.is_newer_than(b) || (!b.is_newer_than(a) && a != b && json_cmp(a, b) == Ordering::Greater)
}

/// 表示設定 `a` が `b` より新しいか（併合と同じ規則）。
pub fn newer_settings(a: &BookSettings, b: &BookSettings) -> bool {
    a.is_newer_than(b) || (!b.is_newer_than(a) && a != b && json_cmp(a, b) == Ordering::Greater)
}

/// ハイライト `a` が `b` より新しいか（併合と同じ規則）。
pub fn newer_highlight(a: &Highlight, b: &Highlight) -> bool {
    a.is_newer_than(b) || (!b.is_newer_than(a) && a != b && json_cmp(a, b) == Ordering::Greater)
}

/// 1 冊分を併合する（`other` の新しい記録を `into` に取り込む）。
pub fn merge_record(into: &mut BookRecord, other: &BookRecord) {
    if into.title.is_none() {
        into.title.clone_from(&other.title);
    }
    match (&into.position, &other.position) {
        (None, Some(p)) => into.position = Some(p.clone()),
        (Some(a), Some(b)) if newer_position(b, a) => into.position = Some(b.clone()),
        _ => {}
    }
    match (&into.settings, &other.settings) {
        (None, Some(s)) => into.settings = Some(s.clone()),
        (Some(a), Some(b)) if newer_settings(b, a) => into.settings = Some(b.clone()),
        _ => {}
    }
    if !other.highlights.is_empty() {
        let mut by_id: BTreeMap<String, Highlight> = into
            .highlights
            .drain(..)
            .map(|h| (h.id.clone(), h))
            .collect();
        for h in &other.highlights {
            match by_id.get(&h.id) {
                Some(old) if !newer_highlight(h, old) => {}
                _ => {
                    by_id.insert(h.id.clone(), h.clone());
                }
            }
        }
        into.highlights = by_id.into_values().collect();
    }
}

/// 手元の記録 `base` に、他の記録を全部併合した結果を返す。
pub fn merge<'a>(base: &Records, others: impl IntoIterator<Item = &'a Records>) -> Records {
    let mut out = base.clone();
    for o in others {
        for (id, r) in o {
            merge_record(out.entry(id.clone()).or_default(), r);
        }
    }
    out
}

/// 併合で変わった所。
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// 読書位置が変わった（新しい位置を書いた端末と時刻）。
    Position {
        /// 本。
        book: BookId,
        /// 新しい位置。
        position: ReadingPosition,
    },
    /// 表示設定が変わった。
    Settings {
        /// 本。
        book: BookId,
        /// 新しい設定。
        settings: BookSettings,
    },
    /// ハイライトが増えた。
    HighlightAdded {
        /// 本。
        book: BookId,
        /// ハイライト。
        highlight: Highlight,
    },
    /// ハイライトが変わった（色・メモ等）。
    HighlightUpdated {
        /// 本。
        book: BookId,
        /// ハイライト。
        highlight: Highlight,
    },
    /// ハイライトが消された（削除の印が来た）。
    HighlightDeleted {
        /// 本。
        book: BookId,
        /// ハイライト（削除の印）。
        highlight: Highlight,
    },
}

/// `before` から `after` への変化を並べる（題名は見ない）。
pub fn diff(before: &Records, after: &Records) -> Vec<Change> {
    let mut out = Vec::new();
    let empty = BookRecord::default();
    for (id, a) in after {
        let b = before.get(id).unwrap_or(&empty);
        if let Some(p) = &a.position
            && b.position.as_ref() != Some(p)
        {
            out.push(Change::Position {
                book: id.clone(),
                position: p.clone(),
            });
        }
        if let Some(s) = &a.settings
            && b.settings.as_ref() != Some(s)
        {
            out.push(Change::Settings {
                book: id.clone(),
                settings: s.clone(),
            });
        }
        let old: BTreeMap<&str, &Highlight> =
            b.highlights.iter().map(|h| (h.id.as_str(), h)).collect();
        for h in &a.highlights {
            match old.get(h.id.as_str()) {
                Some(o) if *o == h => {}
                Some(o) if h.deleted && !o.deleted => out.push(Change::HighlightDeleted {
                    book: id.clone(),
                    highlight: h.clone(),
                }),
                Some(_) => out.push(Change::HighlightUpdated {
                    book: id.clone(),
                    highlight: h.clone(),
                }),
                None if h.deleted => out.push(Change::HighlightDeleted {
                    book: id.clone(),
                    highlight: h.clone(),
                }),
                None => out.push(Change::HighlightAdded {
                    book: id.clone(),
                    highlight: h.clone(),
                }),
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 本のフォルダの中の読み書き

/// 同期ファイルを置くフォルダ（`<本のフォルダ>/.teraviewer/sync`）。
pub fn sync_dir(folder: &Path) -> PathBuf {
    folder.join(APP_DIR).join(SYNC_DIR)
}

/// 自分の同期ファイルのパス。
pub fn own_file_path(folder: &Path, device_id: &str) -> PathBuf {
    sync_dir(folder).join(format!("{device_id}.json"))
}

/// 読んだ同期ファイル。
#[derive(Debug, Clone)]
pub struct ReadFile {
    /// パス。
    pub path: PathBuf,
    /// 中身。
    pub file: SyncFile,
    /// 自分の端末の記録か（中身の端末 ID で判定）。
    pub is_own: bool,
    /// 名前が `<端末 ID>.json` でない（クラウドの衝突でできた複製等）。
    pub is_copy: bool,
}

/// 読んだ結果。
#[derive(Debug, Clone, Default)]
pub struct FolderRead {
    /// 読めたファイル（自分のものと、その複製を含む）。
    pub files: Vec<ReadFile>,
    /// 読み飛ばしたファイル・記録。
    pub issues: Vec<SyncIssue>,
    /// 中身が手元に無い（iCloud Drive の「最適化」。S11）ので読まなかったファイル。読むと OS が黙って
    /// ダウンロードを始めて待たせるので、ここでは読まない（ダウンロードを頼むかは呼ぶ側が決める）。
    pub pending: Vec<PathBuf>,
}

fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// 本のフォルダの同期ファイルを全部読む。
///
/// `.` で始まる名前（書きかけの一時ファイル）と `.json` 以外は見ない。クラウドの衝突でできた
/// 「<名前> (conflicted copy …).json」「<名前> 2.json」等も、読めれば併合に使う（消さない）。
/// 壊れたファイル・未知の版は読み飛ばして `issues` に書く。
pub fn read_folder(folder: &Path, my_device: &str) -> Result<FolderRead> {
    let dir = sync_dir(folder);
    let mut out = FolderRead::default();
    if is_symlink(&folder.join(APP_DIR)) || is_symlink(&dir) {
        return Err(Error::InvalidPath(format!(
            "{} がシンボリックリンク（本のフォルダの外を指しうるので使わない）",
            dir.display()
        )));
    }
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    let mut paths = Vec::new();
    for e in rd {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !name.to_ascii_lowercase().ends_with(".json") {
            continue;
        }
        let ft = e.file_type()?;
        if !ft.is_file() {
            continue;
        }
        paths.push((e.path(), name));
    }
    paths.sort();
    if paths.len() > MAX_SYNC_FILES {
        for (path, _) in paths.split_off(MAX_SYNC_FILES) {
            out.issues.push(SyncIssue {
                path,
                message: format!("同期ファイルが {MAX_SYNC_FILES} を超えたので読まない"),
            });
        }
    }
    for (path, name) in paths {
        let issue = |m: String| SyncIssue {
            path: path.clone(),
            message: m,
        };
        let meta = std::fs::metadata(&path).ok();
        if meta
            .as_ref()
            .is_some_and(crate::storage::is_dataless)
        {
            // iCloud Drive の手元に無いファイル: 読むとダウンロードが始まり待たされるので読まない（S11）
            out.pending.push(path.clone());
            continue;
        }
        let len = meta.map_or(0, |m| m.len());
        if len > MAX_SYNC_FILE_BYTES {
            out.issues
                .push(issue(format!("{len} バイトで上限を超えたので読まない")));
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                out.issues.push(issue(format!("読めない: {e}")));
                continue;
            }
        };
        let mut warnings = Vec::new();
        match parse_sync_file(&bytes, &mut warnings) {
            Ok(file) => {
                for w in warnings {
                    out.issues.push(issue(w));
                }
                let is_copy = name != format!("{}.json", file.device.id);
                out.files.push(ReadFile {
                    path: path.clone(),
                    is_own: file.device.id == my_device,
                    is_copy,
                    file,
                });
            }
            Err(e) => out.issues.push(issue(format!("読み飛ばした: {e}"))),
        }
    }
    Ok(out)
}

/// 自分の同期ファイルを書く（中身が同じなら書かずに `false`）。`.teraviewer/sync/` が無ければ作る。
///
/// 一時ファイル→rename の原子的な置き換え。自分のファイルがこのアプリより新しい版で書かれていたら、
/// 古い形式で上書きしないよう [`Error::Unsupported`] で止める。
pub fn write_own(folder: &Path, file: &SyncFile) -> Result<bool> {
    if !is_valid_device_id(&file.device.id) {
        return Err(Error::InvalidPath(format!(
            "端末 ID の形が不正: {}",
            file.device.id
        )));
    }
    if !folder.is_dir() {
        return Err(Error::NotFound(folder.display().to_string()));
    }
    let app = folder.join(APP_DIR);
    let dir = sync_dir(folder);
    if is_symlink(&app) || is_symlink(&dir) {
        return Err(Error::InvalidPath(format!(
            "{} がシンボリックリンク（本のフォルダの外を指しうるので書かない）",
            dir.display()
        )));
    }
    if !needs_write(folder, file)? {
        return Ok(false);
    }
    std::fs::create_dir_all(&dir)?;
    write_atomic(&own_file_path(folder, &file.device.id), &file.to_json()?)?;
    Ok(true)
}

/// 保管場所（SMB の共有のフォルダ。S10）の同期ファイルを全部読む。規則は [`read_folder`] と同じ（`.` で始まる
/// 名前・`.json` 以外・64 MiB を超えるものは読まない）。`ReadFile::path` は保管場所の中の相対パス。
/// シンボリックリンク（SMB の reparse point）は保管場所の実装が一覧から除く。
pub fn read_storage(storage: &dyn Storage, my_device: &str) -> Result<FolderRead> {
    let dir = format!("{APP_DIR}/{SYNC_DIR}");
    let mut out = FolderRead::default();
    let entries = match storage.list(&dir) {
        Ok(v) => v,
        Err(Error::NotFound(_)) => return Ok(out),
        Err(e) => return Err(e),
    };
    let mut names: Vec<(String, u64, bool)> = entries
        .into_iter()
        .filter(|e| {
            e.kind == EntryKind::File
                && !e.name.starts_with('.')
                && e.name.to_ascii_lowercase().ends_with(".json")
        })
        .map(|e| (e.name, e.size, e.offline))
        .collect();
    names.sort();
    if names.len() > MAX_SYNC_FILES {
        for (name, _, _) in names.split_off(MAX_SYNC_FILES) {
            out.issues.push(SyncIssue {
                path: PathBuf::from(format!("{dir}/{name}")),
                message: format!("同期ファイルが {MAX_SYNC_FILES} を超えたので読まない"),
            });
        }
    }
    for (name, len, offline) in names {
        if offline {
            out.pending.push(PathBuf::from(format!("{dir}/{name}")));
            continue;
        }
        let rel = format!("{dir}/{name}");
        let path = PathBuf::from(&rel);
        let issue = |m: String| SyncIssue {
            path: path.clone(),
            message: m,
        };
        if len > MAX_SYNC_FILE_BYTES {
            out.issues
                .push(issue(format!("{len} バイトで上限を超えたので読まない")));
            continue;
        }
        let bytes = match storage.read_all(&rel, MAX_SYNC_FILE_BYTES) {
            Ok(b) => b,
            Err(e) => {
                out.issues.push(issue(format!("読めない: {e}")));
                continue;
            }
        };
        let mut warnings = Vec::new();
        match parse_sync_file(&bytes, &mut warnings) {
            Ok(file) => {
                for w in warnings {
                    out.issues.push(issue(w));
                }
                let is_copy = name != format!("{}.json", file.device.id);
                out.files.push(ReadFile {
                    path: path.clone(),
                    is_own: file.device.id == my_device,
                    is_copy,
                    file,
                });
            }
            Err(e) => out.issues.push(issue(format!("読み飛ばした: {e}"))),
        }
    }
    Ok(out)
}

/// 保管場所の中の自分の同期ファイルの相対パス（S10）。
pub fn own_file_rel(device_id: &str) -> String {
    format!("{APP_DIR}/{SYNC_DIR}/{device_id}.json")
}

/// 保管場所（SMB。S10）に自分の同期ファイルを書く（中身が同じなら書かずに `false`）。書き込みは
/// [`Storage::write_app_file`]（`.teraviewer/` の中だけ・一時ファイル→rename）。
pub fn write_own_storage(storage: &dyn Storage, file: &SyncFile) -> Result<bool> {
    if !is_valid_device_id(&file.device.id) {
        return Err(Error::InvalidPath(format!(
            "端末 ID の形が不正: {}",
            file.device.id
        )));
    }
    if !needs_write_storage(storage, file)? {
        return Ok(false);
    }
    storage.write_app_file(&own_file_rel(&file.device.id), &file.to_json()?)?;
    Ok(true)
}

/// 保管場所の自分の同期ファイルを書き換える必要があるか（[`needs_write`] と同じ規則。S10）。
pub fn needs_write_storage(storage: &dyn Storage, file: &SyncFile) -> Result<bool> {
    let Ok(old) = storage.read_all(&own_file_rel(&file.device.id), MAX_SYNC_FILE_BYTES) else {
        return Ok(true);
    };
    let mut w = Vec::new();
    match parse_sync_file(&old, &mut w) {
        Ok(old) => Ok(!(old.books == file.books && old.device == file.device)),
        Err(Error::Unsupported(m)) => Err(Error::Unsupported(m)),
        Err(_) => Ok(true),
    }
}

/// 自分の同期ファイルを書き換える必要があるか（記録か端末の情報が違う）。書いた時刻だけの違いは見ない
/// （同期のたびに書くと、クラウドが毎回ファイルを運ぶため）。自分のファイルがこのアプリより新しい版なら
/// [`Error::Unsupported`]。
pub fn needs_write(folder: &Path, file: &SyncFile) -> Result<bool> {
    let path = own_file_path(folder, &file.device.id);
    if std::fs::metadata(&path).is_ok_and(|m| crate::storage::is_dataless(&m)) {
        // 手元に無い自分のファイル（iCloud の「最適化」で消えた）は読まずに書き直す（読むとダウンロードを待つ。S11）
        return Ok(true);
    }
    let Ok(old) = std::fs::read(&path) else {
        return Ok(true);
    };
    let mut w = Vec::new();
    match parse_sync_file(&old, &mut w) {
        Ok(old) => Ok(!(old.books == file.books && old.device == file.device)),
        Err(Error::Unsupported(m)) => Err(Error::Unsupported(m)),
        // 壊れた自分のファイルは書き直す（記録の正本はライブラリにある）
        Err(_) => Ok(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookid::quick_id_of_bytes;
    use crate::record::{HighlightAnchor, Locator, PageLayout};
    use crate::testutil::TempDir;

    fn book(n: u8) -> BookId {
        quick_id_of_bytes(&[n])
    }

    fn pos(page: u32, t: i64, dev: &str) -> ReadingPosition {
        ReadingPosition {
            locator: Locator::Page {
                page,
                x: None,
                y: 0.0,
            },
            progress: f64::from(page) / 100.0,
            updated_at: t,
            device: dev.into(),
        }
    }

    fn hl(id: &str, t: i64, dev: &str, color: &str, deleted: bool) -> Highlight {
        Highlight {
            id: id.into(),
            anchor: HighlightAnchor::Pdf {
                page: 1,
                start: 0,
                end: 4,
                rects: vec![[1.0, 2.0, 3.0, 4.0]],
            },
            color: color.into(),
            note: None,
            text: Some("本文".into()),
            created_at: 1,
            updated_at: t,
            device: dev.into(),
            deleted,
        }
    }

    fn rec(p: Option<ReadingPosition>, hs: Vec<Highlight>) -> BookRecord {
        BookRecord {
            title: None,
            position: p,
            settings: None,
            highlights: hs,
        }
    }

    #[test]
    fn position_newest_wins_and_ties_use_device_id() {
        let mut a = rec(Some(pos(10, 100, "aaaa")), vec![]);
        merge_record(&mut a, &rec(Some(pos(20, 200, "bbbb")), vec![]));
        assert_eq!(a.position.as_ref().map(|p| p.updated_at), Some(200));
        // 古いものは取り込まない
        merge_record(&mut a, &rec(Some(pos(5, 150, "cccc")), vec![]));
        assert_eq!(a.position.as_ref().map(|p| p.updated_at), Some(200));
        // 同じ時刻: 端末 ID の大きい方（どちらの順でも同じ）
        let x = rec(Some(pos(1, 300, "aaaa")), vec![]);
        let y = rec(Some(pos(2, 300, "ffff")), vec![]);
        let mut xy = x.clone();
        merge_record(&mut xy, &y);
        let mut yx = y.clone();
        merge_record(&mut yx, &x);
        assert_eq!(xy, yx);
        assert_eq!(
            xy.position.as_ref().map(|p| p.device.as_str()),
            Some("ffff")
        );
    }

    #[test]
    fn highlights_union_and_concurrent_update_vs_delete() {
        // A は h1 の色を変え（時刻 200）、B は h1 を消した（時刻 210）。h2 は A だけ、h3 は B だけ
        let a = rec(
            None,
            vec![
                hl("h1", 200, "aaaa", "green", false),
                hl("h2", 50, "aaaa", "yellow", false),
            ],
        );
        let b = rec(
            None,
            vec![
                hl("h1", 210, "bbbb", "yellow", true),
                hl("h3", 60, "bbbb", "blue", false),
            ],
        );
        let mut m = a.clone();
        merge_record(&mut m, &b);
        let ids: Vec<(&str, bool)> = m
            .highlights
            .iter()
            .map(|h| (h.id.as_str(), h.deleted))
            .collect();
        assert_eq!(ids, vec![("h1", true), ("h2", false), ("h3", false)]);
        // 削除より後の更新は復活させる
        let c = rec(None, vec![hl("h1", 220, "cccc", "pink", false)]);
        merge_record(&mut m, &c);
        assert!(!m.highlights[0].deleted);
        assert_eq!(m.highlights[0].color, "pink");
        // 同じ時刻の削除と更新は、消さない方
        let d = rec(None, vec![hl("h9", 300, "ffff", "yellow", true)]);
        let e = rec(None, vec![hl("h9", 300, "aaaa", "green", false)]);
        for (x, y) in [(&d, &e), (&e, &d)] {
            let mut z = x.clone();
            merge_record(&mut z, y);
            assert!(!z.highlights[0].deleted);
        }
    }

    #[test]
    fn merge_is_order_independent() {
        let mk = |dev: &str, t: i64| -> Records {
            let mut r = Records::new();
            r.insert(
                book(1),
                BookRecord {
                    title: Some(format!("題 {dev}")),
                    position: Some(pos(t as u32, t, dev)),
                    settings: Some(BookSettings {
                        layout: Some(PageLayout::Spread),
                        updated_at: t,
                        device: dev.into(),
                        ..BookSettings::default()
                    }),
                    highlights: vec![
                        hl("h1", t, dev, "yellow", t % 2 == 0),
                        hl(&format!("x{dev}"), t, dev, "blue", false),
                    ],
                },
            );
            r.insert(book(2), rec(Some(pos(1, 7, dev)), vec![]));
            r
        };
        let (a, b, c) = (mk("aaaa", 100), mk("bbbb", 300), mk("cccc", 200));
        let abc = merge(&a, [&b, &c]);
        let cba = merge(&c, [&b, &a]);
        let bac = merge(&b, [&a, &c]);
        // 題名は手元のものを残すので、比べるのは中身だけ
        for (k, v) in &abc {
            assert!(v.same_content(&cba[k]));
            assert!(v.same_content(&bac[k]));
        }
        assert_eq!(abc[&book(1)].highlights.len(), 4);
        assert_eq!(
            abc[&book(1)].position.as_ref().map(|p| p.device.as_str()),
            Some("bbbb")
        );
        // 併合は冪等
        assert_eq!(merge(&abc, [&abc]), abc);
    }

    #[test]
    fn diff_lists_changes() {
        let mut before = Records::new();
        before.insert(
            book(1),
            rec(
                Some(pos(1, 10, "aaaa")),
                vec![hl("h1", 1, "aaaa", "yellow", false)],
            ),
        );
        let mut other = Records::new();
        other.insert(
            book(1),
            rec(
                Some(pos(9, 20, "bbbb")),
                vec![
                    hl("h1", 5, "bbbb", "yellow", true),
                    hl("h2", 5, "bbbb", "blue", false),
                ],
            ),
        );
        other.insert(book(2), rec(Some(pos(3, 20, "bbbb")), vec![]));
        let after = merge(&before, [&other]);
        let ch = diff(&before, &after);
        assert_eq!(ch.len(), 4);
        let of = |b: BookId| -> Vec<&Change> {
            ch.iter()
                .filter(|c| match c {
                    Change::Position { book, .. }
                    | Change::Settings { book, .. }
                    | Change::HighlightAdded { book, .. }
                    | Change::HighlightUpdated { book, .. }
                    | Change::HighlightDeleted { book, .. } => *book == b,
                })
                .collect()
        };
        let one = of(book(1));
        assert!(matches!(one[0], Change::Position { position, .. } if position.updated_at == 20));
        assert!(
            matches!(one[1], Change::HighlightDeleted { highlight, .. } if highlight.id == "h1")
        );
        assert!(matches!(one[2], Change::HighlightAdded { highlight, .. } if highlight.id == "h2"));
        assert!(matches!(of(book(2))[..], [Change::Position { .. }]));
        assert!(diff(&after, &after).is_empty());
    }

    fn file(dev: &str, books: Records) -> SyncFile {
        SyncFile::new(
            DeviceRef {
                id: dev.into(),
                name: Some("mac".into()),
            },
            1,
            books,
        )
    }

    #[test]
    fn write_and_read_folder_with_conflicts_and_broken_files() -> Result<()> {
        let dir = TempDir::new("sync")?;
        let folder = dir.path();
        std::fs::write(folder.join("book.epub"), b"PK")?;
        let mut mine = Records::new();
        mine.insert(book(1), rec(Some(pos(1, 10, "aaaa")), vec![]));
        assert!(write_own(folder, &file("aaaa", mine.clone()))?);
        // 同じ中身なら書かない
        assert!(!write_own(folder, &file("aaaa", mine.clone()))?);
        let sd = sync_dir(folder);
        let mut theirs = Records::new();
        theirs.insert(book(1), rec(Some(pos(5, 30, "bbbb")), vec![]));
        std::fs::write(
            sd.join("bbbb.json"),
            file("bbbb", theirs.clone()).to_json()?,
        )?;
        // クラウドの衝突の複製（自分の古い記録と、他の端末の複製）
        let mut old_mine = Records::new();
        old_mine.insert(book(3), rec(Some(pos(2, 5, "aaaa")), vec![]));
        std::fs::write(
            sd.join("aaaa (conflicted copy 2026-12-09).json"),
            file("aaaa", old_mine).to_json()?,
        )?;
        std::fs::write(sd.join("bbbb 2.json"), file("bbbb", theirs).to_json()?)?;
        // 壊れたもの・未知の版・書きかけ・JSON 以外
        std::fs::write(
            sd.join("cccc.json"),
            b"{\"format\":\"teraviewer-sync\",\"vers",
        )?;
        std::fs::write(
            sd.join("dddd.json"),
            br#"{"format":"teraviewer-sync","version":99,"device":{"id":"dddd"},"books":{}}"#,
        )?;
        std::fs::write(sd.join(".eeee.json.1-2.tmp"), b"half")?;
        std::fs::write(sd.join("notes.txt"), b"x")?;
        // 一部だけ壊れた記録
        std::fs::write(
            sd.join("ffff.json"),
            format!(
                r#"{{"format":"teraviewer-sync","version":1,"device":{{"id":"ffff"}},"written_at":1,"books":{{"{}":{{"position":{{"locator":{{"kind":"page","page":1,"y":7}},"progress":0.1,"updated_at":1,"device":"ffff"}},"highlights":[{{"id":"ok1","anchor":{{"kind":"pdf","page":0,"start":0,"end":1}},"color":"yellow","created_at":1,"updated_at":1,"device":"ffff"}},{{"id":"bad","color":"yellow"}}]}},"not-an-id":{{}},"q1-zz":1}}}}"#,
                book(4)
            ),
        )?;

        let read = read_folder(folder, "aaaa")?;
        let names: Vec<String> = read
            .files
            .iter()
            .map(|f| {
                f.path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        assert_eq!(
            names,
            vec![
                "aaaa (conflicted copy 2026-12-09).json",
                "aaaa.json",
                "bbbb 2.json",
                "bbbb.json",
                "ffff.json"
            ]
        );
        assert!(read.files[0].is_own && read.files[0].is_copy);
        assert!(read.files[1].is_own && !read.files[1].is_copy);
        assert!(!read.files[2].is_own && read.files[2].is_copy);
        let issues: Vec<&str> = read.issues.iter().map(|i| i.message.as_str()).collect();
        assert!(issues.iter().any(|m| m.contains("JSON")), "{issues:?}");
        assert!(issues.iter().any(|m| m.contains("版 99")), "{issues:?}");
        assert!(
            issues.iter().any(|m| m.contains("読書位置を読み飛ばした")),
            "{issues:?}"
        );
        assert!(
            issues.iter().any(|m| m.contains("ハイライトを 1 つ")),
            "{issues:?}"
        );
        let f = &read.files[4].file;
        assert_eq!(f.books.len(), 1);
        assert_eq!(f.books[&book(4)].highlights.len(), 1);
        // 何も消していない
        assert_eq!(std::fs::read_dir(&sd)?.count(), 9);

        // 併合: 他の端末の新しい位置と、自分の衝突の複製の記録が入る
        let merged = merge(&mine, read.files.iter().map(|f| &f.file.books));
        assert_eq!(
            merged[&book(1)]
                .position
                .as_ref()
                .map(|p| p.device.as_str()),
            Some("bbbb")
        );
        assert!(merged.contains_key(&book(3)));

        // 自分のファイルがこのアプリより新しい版なら上書きしない
        std::fs::write(
            sd.join("aaaa.json"),
            br#"{"format":"teraviewer-sync","version":2,"device":{"id":"aaaa"},"books":{}}"#,
        )?;
        assert!(matches!(
            write_own(folder, &file("aaaa", mine)),
            Err(Error::Unsupported(_))
        ));
        // 本のフォルダには .teraviewer だけが増えた
        let top: Vec<String> = std::fs::read_dir(folder)?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let mut top = top;
        top.sort();
        assert_eq!(top, vec![".teraviewer", "book.epub"]);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_app_dir() -> Result<()> {
        let dir = TempDir::new("sync-link")?;
        let outside = dir.path().join("outside");
        let folder = dir.path().join("books");
        std::fs::create_dir_all(&outside)?;
        std::fs::create_dir_all(&folder)?;
        std::os::unix::fs::symlink(&outside, folder.join(APP_DIR))?;
        assert!(write_own(&folder, &file("aaaa", Records::new())).is_err());
        assert!(read_folder(&folder, "aaaa").is_err());
        assert_eq!(std::fs::read_dir(&outside)?.count(), 0);
        Ok(())
    }

    #[test]
    fn rejects_bad_device_ids_and_formats() {
        let mut w = Vec::new();
        for bad in [
            &br#"[]"#[..],
            br#"{"format":"other","version":1,"device":{"id":"aaaa"}}"#,
            br#"{"format":"teraviewer-sync","version":1,"device":{"id":"../../x"}}"#,
            br#"{"format":"teraviewer-sync","version":0,"device":{"id":"aaaa"}}"#,
            br#"{"format":"teraviewer-sync","device":{"id":"aaaa"}}"#,
        ] {
            assert!(parse_sync_file(bad, &mut w).is_err());
        }
        // 知らない項目は読み飛ばす（同じ版で項目を足しても古いアプリが読める）
        let ok = br#"{"format":"teraviewer-sync","version":1,"device":{"id":"aaaa"},"future":1,"books":{}}"#;
        assert!(parse_sync_file(ok, &mut w).is_ok());
    }
}
//! 保管場所の抽象（PLAN §9.1 Q4）。
//!
//! 本を置いた場所（ローカルのフォルダ、将来は SMB の共有）を、一覧・メタデータ・全体の読み出し・
//! 範囲の読み出し（`Read + Seek`）の4つの操作で扱う。zip は範囲の読み出しだけで開けるので、
//! SMB でも書庫の全体を転送せずに必要なページだけを読める。
//!
//! パスは保管場所の中の相対パスで、区切りは `/`、ルートは空文字列 `""`。`..`・絶対パスは
//! 拒否する（保管場所の外を読ませない）。本のファイルは読み取り専用で開く（PLAN §4.1）。
//! この trait には本のファイルの書き込み・移動・削除の操作を置かない。書けるのは同期用の隠しフォルダ
//! `.teraviewer/` の中だけ（[`Storage::write_app_file`]。S10 の SMB。ローカルは [`crate::sync`] が直に書く）。
//!
//! S10: 一覧の項目とメタデータに「ディスクに無い」（iCloud Drive の「最適化」で中身が手元に無いデータレスの
//! ファイル）の印を足した。中身を読むと OS がダウンロードを始めるので、走査はこの印の本を読まない。

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crate::error::{Error, Result};

/// 範囲の読み出しに使う読み手（`Read + Seek`）。
pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// 項目の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// ファイル。
    File,
    /// フォルダ。
    Dir,
}

/// 一覧の1項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 名前（パスの最後の部分）。
    pub name: String,
    /// 種類。
    pub kind: EntryKind,
    /// 大きさ（バイト。フォルダは 0）。
    pub size: u64,
    /// 更新日時（一覧で取れる保管場所だけ。SMB は一覧に含まれるので、1 件ずつ問い合わせずに済む）。
    pub modified: Option<SystemTime>,
    /// 中身が手元に無い（iCloud Drive のデータレスのファイル等。S10）。読むとダウンロードが始まる。
    pub offline: bool,
}

/// メタデータ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    /// 種類。
    pub kind: EntryKind,
    /// 大きさ（バイト）。
    pub size: u64,
    /// 更新日時（取れない保管場所では `None`）。
    pub modified: Option<SystemTime>,
    /// 中身が手元に無い（S10。[`Entry::offline`]）。
    pub offline: bool,
}

/// 保管場所。実装は `Send + Sync` にして、先読みのスレッドから使えるようにする。
pub trait Storage: Send + Sync {
    /// フォルダの中の一覧（並びは不定。並べ替えは呼ぶ側で行う）。
    fn list(&self, dir: &str) -> Result<Vec<Entry>>;
    /// メタデータ。
    fn metadata(&self, path: &str) -> Result<Metadata>;
    /// 範囲の読み出しのために開く（読み取り専用）。
    fn open(&self, path: &str) -> Result<Box<dyn ReadSeek>>;

    /// 全体の読み出し。`max_bytes` を超えるファイルは読まずに [`Error::Limit`] を返す。
    fn read_all(&self, path: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let mut r = self.open(path)?;
        read_limited(&mut r, max_bytes, path)
    }

    /// 範囲の読み出し（`offset` から最大 `len` バイト。ファイルの終わりで短くなる）。
    fn read_range(&self, path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
        let mut r = self.open(path)?;
        r.seek(SeekFrom::Start(offset))?;
        let mut buf = Vec::with_capacity(len.min(1 << 20));
        r.take(len as u64).read_to_end(&mut buf)?;
        Ok(buf)
    }

    /// ローカルのファイルシステム上の実体のパス（ある場合だけ）。
    ///
    /// rar の展開ライブラリ（unRAR）はファイルのパスでしか開けないため、rar はこれが `Some` の
    /// 保管場所でだけ開ける（S10 の SMB では一時的な取り寄せ等を検討する）。
    fn local_path(&self, _path: &str) -> Option<PathBuf> {
        None
    }

    /// 保管場所の外でも一意な、項目の場所の文字列（一時領域の名前のハッシュに使う。パスワードは含めない）。
    fn location(&self, path: &str) -> String {
        self.local_path(path)
            .map_or_else(|| path.to_string(), |p| p.display().to_string())
    }

    /// 同期用の隠しフォルダ `.teraviewer/` の中のファイルを、一時ファイル→rename で置き換える（S10。
    /// 足りないフォルダは作る）。`.teraviewer/` の外のパスは [`Error::InvalidPath`]。書けない保管場所は
    /// [`Error::Unsupported`]（既定）。本のファイルを書く手段はこれ以外に持たない（PLAN §4.1）。
    fn write_app_file(&self, path: &str, _data: &[u8]) -> Result<()> {
        check_app_path(path)?;
        Err(Error::Unsupported(format!(
            "この保管場所には書けない: {path}"
        )))
    }
}

/// 同期用の隠しフォルダの名前（[`crate::sync`] と同じ）。
pub const APP_DIR_NAME: &str = ".teraviewer";

/// `path` が `.teraviewer/` の中のファイル（`.teraviewer/<1 段以上>`）か確かめ、部分の並びを返す。
pub fn check_app_path(path: &str) -> Result<Vec<&str>> {
    let parts = split_rel_path(path)?;
    if parts.len() < 2 || parts[0] != APP_DIR_NAME {
        return Err(Error::InvalidPath(format!(
            "{APP_DIR_NAME}/ の外には書かない: {path}"
        )));
    }
    Ok(parts)
}

/// iCloud Drive の古い形式の印（`.<名前>.icloud`）から元の名前を返す（S10）。macOS 14 より前は、ダウンロード
/// されていないファイルの代わりにこの名前の小さなファイルが置かれた。
pub fn icloud_placeholder_target(name: &str) -> Option<&str> {
    let inner = name.strip_prefix('.')?.strip_suffix(".icloud")?;
    (!inner.is_empty()).then_some(inner)
}

/// ローカルのファイルの中身が手元に無いか（S10）。macOS は `st_flags` の `SF_DATALESS`（iCloud Drive の
/// 「最適化」・File Provider のデータレスのファイル）。ほかの OS では常に偽。stat は中身を読まないので
/// ダウンロードは始まらない。
#[cfg(target_os = "macos")]
pub fn is_dataless(meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    /// `<sys/stat.h>` の `SF_DATALESS`。
    const SF_DATALESS: u32 = 0x4000_0000;
    meta.st_flags() & SF_DATALESS != 0
}

/// ローカルのファイルの中身が手元に無いか（macOS 以外は常に偽）。
#[cfg(not(target_os = "macos"))]
pub fn is_dataless(_meta: &std::fs::Metadata) -> bool {
    false
}

/// 読み手から最大 `max_bytes` バイトまで読む。超えたら [`Error::Limit`]。
pub(crate) fn read_limited<R: Read + ?Sized>(
    r: &mut R,
    max_bytes: u64,
    what: &str,
) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let n = r.take(max_bytes.saturating_add(1)).read_to_end(&mut buf)?;
    if n as u64 > max_bytes {
        return Err(Error::Limit(format!(
            "{what} が {max_bytes} バイトを超えた"
        )));
    }
    Ok(buf)
}

/// 保管場所の中の相対パスを検証し、部分（`/` 区切り）の並びにする。
///
/// `..`・絶対パス・ドライブ名（`C:`）・NUL を含むものは [`Error::InvalidPath`]。
/// 空の部分と `.` は無視する。`\` も区切りとして扱う（Windows で作られた名前の対策）。
pub fn split_rel_path(path: &str) -> Result<Vec<&str>> {
    if path.contains('\0') {
        return Err(Error::InvalidPath(path.to_string()));
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(Error::InvalidPath(path.to_string()));
    }
    let mut parts = Vec::new();
    for (i, part) in path.split(['/', '\\']).enumerate() {
        match part {
            "" | "." => continue,
            ".." => return Err(Error::InvalidPath(path.to_string())),
            p => {
                // 先頭の `C:` のようなドライブ名
                if i == 0
                    && p.len() >= 2
                    && p.as_bytes()[1] == b':'
                    && p.as_bytes()[0].is_ascii_alphabetic()
                {
                    return Err(Error::InvalidPath(path.to_string()));
                }
                parts.push(p);
            }
        }
    }
    Ok(parts)
}

/// ローカルのファイルシステムの保管場所。`root` の下だけを読む。
#[derive(Debug, Clone)]
pub struct LocalStorage {
    root: PathBuf,
}

impl LocalStorage {
    /// `root` を根にした保管場所を作る。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// 根のパス。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// ファイル1つ（またはフォルダ1つ）を開くための保管場所と、その中のパスを作る。
    ///
    /// ファイルなら親フォルダを根にしてファイル名を、フォルダならそのフォルダを根にして `""` を返す。
    pub fn for_path(path: &Path) -> Result<(Self, String)> {
        let meta = std::fs::metadata(path)?;
        if meta.is_dir() {
            return Ok((Self::new(path), String::new()));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        Ok((Self::new(parent), name.to_string()))
    }

    fn resolve(&self, path: &str) -> Result<PathBuf> {
        let parts = split_rel_path(path)?;
        let mut p = self.root.clone();
        for part in parts {
            // split_rel_path で `..` 等は除いたが、念のため通常の部分だけを許す
            let mut comps = Path::new(part).components();
            match (comps.next(), comps.next()) {
                (Some(Component::Normal(_)), None) => p.push(part),
                _ => return Err(Error::InvalidPath(path.to_string())),
            }
        }
        Ok(p)
    }
}

impl Storage for LocalStorage {
    fn list(&self, dir: &str) -> Result<Vec<Entry>> {
        let p = self.resolve(dir)?;
        let mut out = Vec::new();
        // 古い形式の iCloud の印（`.<名前>.icloud`）が指す名前（その名前の項目を「手元に無い」にする）
        let mut placeholders: Vec<String> = Vec::new();
        for ent in std::fs::read_dir(&p)? {
            let ent = ent?;
            let Some(name) = ent.file_name().to_str().map(str::to_string) else {
                // UTF-8 でない名前は扱わない（macOS では起こらない。他 OS で必要になったら対応）
                continue;
            };
            if let Some(target) = icloud_placeholder_target(&name) {
                placeholders.push(target.to_string());
                continue;
            }
            // シンボリックリンクは指す先で判断する（読めないものは飛ばす）
            let Ok(meta) = std::fs::metadata(ent.path()) else {
                continue;
            };
            let kind = if meta.is_dir() {
                EntryKind::Dir
            } else {
                EntryKind::File
            };
            out.push(Entry {
                name,
                kind,
                size: if meta.is_dir() { 0 } else { meta.len() },
                modified: meta.modified().ok(),
                offline: !meta.is_dir() && is_dataless(&meta),
            });
        }
        for target in placeholders {
            // 印だけがあり、本体の名前がまだ無い（古い形式）: 大きさの分からない「手元に無い」項目として出す
            match out.iter_mut().find(|e| e.name == target) {
                Some(e) => e.offline = true,
                None => out.push(Entry {
                    name: target,
                    kind: EntryKind::File,
                    size: 0,
                    modified: None,
                    offline: true,
                }),
            }
        }
        Ok(out)
    }

    fn metadata(&self, path: &str) -> Result<Metadata> {
        let p = self.resolve(path)?;
        let meta = std::fs::metadata(&p)?;
        Ok(Metadata {
            kind: if meta.is_dir() {
                EntryKind::Dir
            } else {
                EntryKind::File
            },
            size: meta.len(),
            modified: meta.modified().ok(),
            offline: !meta.is_dir() && is_dataless(&meta),
        })
    }

    fn open(&self, path: &str) -> Result<Box<dyn ReadSeek>> {
        let p = self.resolve(path)?;
        // 読み取り専用で開く（PLAN §4.1）
        let f = File::open(&p)?;
        if f.metadata()?.is_dir() {
            return Err(Error::Io(io::Error::other(format!(
                "フォルダは開けない: {path}"
            ))));
        }
        Ok(Box::new(BufReader::with_capacity(64 * 1024, f)))
    }

    fn local_path(&self, path: &str) -> Option<PathBuf> {
        self.resolve(path).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_path_rejects_escape() {
        assert!(split_rel_path("../a").is_err());
        assert!(split_rel_path("a/../../b").is_err());
        assert!(split_rel_path("/etc/passwd").is_err());
        assert!(split_rel_path("\\x").is_err());
        assert!(split_rel_path("C:\\x.jpg").is_err());
        assert!(split_rel_path("a\0b").is_err());
        assert_eq!(
            split_rel_path("a//./b/c.jpg").ok(),
            Some(vec!["a", "b", "c.jpg"])
        );
        assert_eq!(split_rel_path("").ok(), Some(vec![]));
        assert_eq!(split_rel_path("a\\b.jpg").ok(), Some(vec!["a", "b.jpg"]));
    }

    #[test]
    fn local_storage_reads_and_lists() -> Result<()> {
        let dir = crate::testutil::TempDir::new("storage")?;
        std::fs::create_dir_all(dir.path().join("sub"))?;
        std::fs::write(dir.path().join("sub/a.txt"), b"hello world")?;
        let s = LocalStorage::new(dir.path());
        let list = s.list("")?;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].kind, EntryKind::Dir);
        assert_eq!(s.read_all("sub/a.txt", 100)?, b"hello world");
        assert!(matches!(s.read_all("sub/a.txt", 5), Err(Error::Limit(_))));
        assert_eq!(s.read_range("sub/a.txt", 6, 3)?, b"wor");
        assert_eq!(s.read_range("sub/a.txt", 9, 100)?, b"ld");
        assert_eq!(s.metadata("sub/a.txt")?.size, 11);
        assert!(matches!(s.read_all("../x", 10), Err(Error::InvalidPath(_))));
        assert!(matches!(s.read_all("nope", 10), Err(Error::NotFound(_))));
        assert!(s.local_path("sub/a.txt").is_some());
        assert!(!s.metadata("sub/a.txt")?.offline);
        // ローカルの保管場所は同期ファイルを trait 経由では書かない（sync が直に書く）
        assert!(matches!(
            s.write_app_file(".teraviewer/sync/x.json", b"{}"),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            s.write_app_file("book.epub", b"x"),
            Err(Error::InvalidPath(_))
        ));
        Ok(())
    }

    #[test]
    fn app_paths_are_only_inside_the_app_dir() {
        assert!(check_app_path(".teraviewer/sync/a.json").is_ok());
        assert!(check_app_path(".teraviewer").is_err());
        assert!(check_app_path("a/.teraviewer/x").is_err());
        assert!(check_app_path(".teraviewer/../book.epub").is_err());
        assert!(check_app_path("book.epub").is_err());
    }

    #[test]
    fn icloud_placeholder_names() {
        assert_eq!(icloud_placeholder_target(".book.epub.icloud"), Some("book.epub"));
        assert_eq!(icloud_placeholder_target("book.epub.icloud"), None);
        assert_eq!(icloud_placeholder_target("..icloud"), None);
    }

    #[test]
    fn old_icloud_placeholders_mark_entries_offline() -> Result<()> {
        let dir = crate::testutil::TempDir::new("storage-icloud")?;
        std::fs::write(dir.path().join(".gone.epub.icloud"), b"bplist")?;
        std::fs::write(dir.path().join("here.epub"), b"PK")?;
        let s = LocalStorage::new(dir.path());
        let mut list = s.list("")?;
        list.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].name.as_str(), list[0].offline), ("gone.epub", true));
        assert_eq!((list[1].name.as_str(), list[1].offline), ("here.epub", false));
        Ok(())
    }
}
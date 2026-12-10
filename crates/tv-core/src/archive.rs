//! 書庫（zip・rar）の中の EPUB・PDF（S8b。R-060）。
//!
//! - ライブラリの走査で、書庫の中の `.epub`・`.pdf` の項目を本として一覧に出す（[`list_members`]）。ライブラリの
//!   行の相対パスは `<書庫の相対パス>//<項目の名前>`（[`member_key`]。書庫の相対パスは `//` を含まない）。
//! - 開くときは項目を取り出す（[`open_member`]）: 小さければメモリ（[`MemStorage`]）、大きければアプリの一時領域
//!   （[`ExtractCache`]。合計の上限つきで古いものから消す）。本のフォルダには書かない（PLAN §4.1）。
//!   取り出した後は、ほかの本と同じく [`Storage`] として EPUB・PDF の読み手に渡す。
//! - 安全策（PLAN §5）: 入れ子は 1 段まで（書庫の中の書庫は見ない）。書庫の項目の数・本にする項目の数・展開後の大きさに
//!   上限を設け、申告の大きさが嘘でも上限 + 1 バイトで読むのを止める（zip 爆弾）。`..`・絶対パス・ドライブ名・
//!   `__MACOSX`・`.` で始まる名前は無視する。一時ファイルの名前は書庫のパス・項目・大きさ・更新時刻のハッシュで、
//!   項目の名前を使わない（`../` で一時領域の外に書かせない）。
//! - rar は unRAR がパスでしか開けないので、実体のパスがある保管場所（[`Storage::local_path`]）でだけ扱う（S1）。

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::inspect::BookFormat;
use crate::natord::natural_cmp_path;
use crate::storage::{Entry, EntryKind, Metadata, ReadSeek, Storage, read_limited, split_rel_path};

/// ライブラリの行の相対パスで、書庫と中の項目を分ける印。
pub const MEMBER_SEP: &str = "//";

/// 書庫の中の本の上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemberLimits {
    /// 書庫の項目の数の上限（超えたら一覧を作らない）。
    pub max_entries: usize,
    /// 1 つの書庫から本にする項目の数の上限（超えた分は見ない）。
    pub max_members: usize,
    /// 1 項目の展開後の大きさの上限（バイト）。
    pub max_member_bytes: u64,
    /// これ以下ならメモリに取り出す（超えたら一時領域のファイル）。
    pub in_memory_bytes: u64,
}

impl Default for MemberLimits {
    fn default() -> Self {
        Self {
            max_entries: 100_000,
            max_members: 1_000,
            max_member_bytes: 2 * 1024 * 1024 * 1024,
            in_memory_bytes: 64 * 1024 * 1024,
        }
    }
}

/// 書庫の中の本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// 書庫の中の名前（[`member_name`] で正規化したもの。`/` 区切り）。
    pub name: String,
    /// 展開後の大きさ（書庫の申告値）。
    pub size: u64,
    /// 種類（拡張子から。開くときに中身で確かめる）。
    pub format: BookFormat,
}

/// 書庫の中の名前を確かめ、本にしてよい名前なら（正規化した名前, 種類）を返す。
///
/// 無視するもの: `..`・絶対パス・ドライブ名・NUL、`__MACOSX` の中、`.` で始まる部分、拡張子が `epub`・`pdf` でないもの。
pub fn member_name(raw: &str) -> Option<(String, BookFormat)> {
    let parts = split_rel_path(raw).ok()?;
    let last = *parts.last()?;
    if parts
        .iter()
        .any(|p| p.starts_with('.') || p.eq_ignore_ascii_case("__MACOSX"))
    {
        return None;
    }
    let (_, ext) = last.rsplit_once('.')?;
    let format = match ext.to_ascii_lowercase().as_str() {
        "epub" => BookFormat::Epub,
        "pdf" => BookFormat::Pdf,
        _ => return None,
    };
    Some((parts.join("/"), format))
}

/// ライブラリの行の相対パス（`<書庫>//<項目>`）。
pub fn member_key(archive_rel: &str, member: &str) -> String {
    format!("{archive_rel}{MEMBER_SEP}{member}")
}

/// ライブラリの行の相対パスを（書庫, 項目）に分ける。書庫の中の本でなければ `None`。
pub fn split_member_key(rel: &str) -> Option<(&str, &str)> {
    let (a, m) = rel.split_once(MEMBER_SEP)?;
    (!a.is_empty() && !m.is_empty()).then_some((a, m))
}

/// 書庫の種類（先頭のバイトで判定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    Zip,
    Rar,
}

fn archive_kind(storage: &dyn Storage, path: &str) -> Result<ArchiveKind> {
    let head = storage.read_range(path, 0, 8)?;
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        Ok(ArchiveKind::Zip)
    } else if head.starts_with(b"Rar!\x1a\x07") {
        Ok(ArchiveKind::Rar)
    } else {
        Err(Error::Unsupported(format!("書庫ではない: {path}")))
    }
}

fn rar_path(storage: &dyn Storage, path: &str) -> Result<PathBuf> {
    storage
        .local_path(path)
        .ok_or_else(|| Error::Unsupported("rar はローカルのファイルでだけ開ける".into()))
}

/// 書庫の中の EPUB・PDF の一覧（名前の自然順）。書庫でなければ [`Error::Unsupported`]。
/// 暗号化・分割された項目、上限より大きい項目は含めない。
pub fn list_members(
    storage: &dyn Storage,
    path: &str,
    limits: MemberLimits,
) -> Result<Vec<Member>> {
    let mut out: Vec<Member> = Vec::new();
    match archive_kind(storage, path)? {
        ArchiveKind::Zip => {
            let mut a = zip::ZipArchive::new(storage.open(path)?)?;
            if a.len() > limits.max_entries {
                return Err(Error::Limit(format!(
                    "zip の項目が {} を超えた（{}）",
                    limits.max_entries,
                    a.len()
                )));
            }
            for i in 0..a.len() {
                if out.len() >= limits.max_members {
                    break;
                }
                let f = a.by_index_raw(i)?;
                if f.is_dir() || f.encrypted() || f.size() > limits.max_member_bytes {
                    continue;
                }
                let Ok(raw) = f.name() else { continue };
                if let Some((name, format)) = member_name(&raw) {
                    out.push(Member {
                        name,
                        size: f.size(),
                        format,
                    });
                }
            }
        }
        ArchiveKind::Rar => {
            let archive = unrar::Archive::new(&rar_path(storage, path)?).open_for_listing()?;
            for (ordinal, entry) in archive.enumerate() {
                if ordinal >= limits.max_entries {
                    return Err(Error::Limit(format!(
                        "rar の項目が {} を超えた",
                        limits.max_entries
                    )));
                }
                if out.len() >= limits.max_members {
                    break;
                }
                let h = entry?;
                if h.is_directory()
                    || h.is_split()
                    || h.is_encrypted()
                    || h.unpacked_size > limits.max_member_bytes
                {
                    continue;
                }
                let Some(raw) = h.filename.to_str() else {
                    continue;
                };
                if let Some((name, format)) = member_name(raw) {
                    out.push(Member {
                        name,
                        size: h.unpacked_size,
                        format,
                    });
                }
            }
        }
    }
    // 同じ名前（`a/b.epub` と `a\b.epub` 等）は最初の 1 つ
    let mut seen = std::collections::HashSet::new();
    out.retain(|m| seen.insert(m.name.clone()));
    out.sort_by(|a, b| natural_cmp_path(&a.name, &b.name));
    Ok(out)
}

/// 書庫の中の項目を 1 つ探す。
pub fn find_member(
    storage: &dyn Storage,
    path: &str,
    member: &str,
    limits: MemberLimits,
) -> Result<Member> {
    list_members(storage, path, limits)?
        .into_iter()
        .find(|m| m.name == member)
        .ok_or_else(|| Error::NotFound(format!("書庫の中に無い: {member}")))
}

/// 項目を読み手に流す（zip は申告の大きさが嘘でも `max + 1` バイトで止める）。rar はメモリに読んでから渡す。
fn with_member_reader<T>(
    storage: &dyn Storage,
    path: &str,
    member: &str,
    max: u64,
    f: &mut dyn FnMut(&mut dyn Read) -> Result<T>,
) -> Result<T> {
    match archive_kind(storage, path)? {
        ArchiveKind::Zip => {
            let mut a = zip::ZipArchive::new(storage.open(path)?)?;
            let mut idx = None;
            for i in 0..a.len() {
                let e = a.by_index_raw(i)?;
                if e.is_dir() {
                    continue;
                }
                let Ok(raw) = e.name() else { continue };
                if member_name(&raw).is_some_and(|(n, _)| n == member) {
                    idx = Some(i);
                    break;
                }
            }
            let i = idx.ok_or_else(|| Error::NotFound(format!("書庫の中に無い: {member}")))?;
            let mut e = a.by_index(i)?;
            if e.encrypted() {
                return Err(Error::Unsupported("暗号化された zip の項目".into()));
            }
            if e.size() > max {
                return Err(Error::Limit(format!(
                    "zip の項目の展開後の大きさ {} が上限 {max} を超えた",
                    e.size()
                )));
            }
            let mut limited = LimitReader {
                inner: &mut e,
                left: max.saturating_add(1),
                max,
            };
            f(&mut limited)
        }
        ArchiveKind::Rar => {
            let data = read_rar_member(&rar_path(storage, path)?, member, max)?;
            f(&mut Cursor::new(data))
        }
    }
}

/// 上限 + 1 バイトを読んだら失敗にする読み手（申告の大きさが嘘の zip 爆弾の対策）。
struct LimitReader<'a, R: Read + ?Sized> {
    inner: &'a mut R,
    left: u64,
    max: u64,
}

impl<R: Read + ?Sized> Read for LimitReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = usize::try_from(self.left)
            .unwrap_or(usize::MAX)
            .min(buf.len());
        let got = self.inner.read(&mut buf[..n])?;
        self.left -= got as u64;
        if self.left == 0 {
            return Err(std::io::Error::other(format!(
                "書庫の項目が上限 {} バイトを超えた",
                self.max
            )));
        }
        Ok(got)
    }
}

fn read_rar_member(path: &Path, member: &str, max: u64) -> Result<Vec<u8>> {
    let mut archive = unrar::Archive::new(path).open_for_processing()?;
    while let Some(header) = archive.read_header()? {
        let e = header.entry();
        let hit = !e.is_directory()
            && e.filename
                .to_str()
                .and_then(member_name)
                .is_some_and(|(n, _)| n == member);
        if hit {
            if e.is_encrypted() {
                return Err(Error::Unsupported("暗号化された rar の項目".into()));
            }
            if e.unpacked_size > max {
                return Err(Error::Limit(format!(
                    "rar の項目の展開後の大きさ {} が上限 {max} を超えた",
                    e.unpacked_size
                )));
            }
            let (data, _rest) = header.read()?;
            if data.len() as u64 > max {
                return Err(Error::Limit(
                    "rar の項目の展開後の大きさが上限を超えた".into(),
                ));
            }
            return Ok(data);
        }
        archive = header.skip()?;
    }
    Err(Error::NotFound(format!("書庫の中に無い: {member}")))
}

fn extract_rar_member(path: &Path, member: &str, dest: &Path, max: u64) -> Result<()> {
    let mut archive = unrar::Archive::new(path).open_for_processing()?;
    while let Some(header) = archive.read_header()? {
        let e = header.entry();
        let hit = !e.is_directory()
            && e.filename
                .to_str()
                .and_then(member_name)
                .is_some_and(|(n, _)| n == member);
        if hit {
            if e.is_encrypted() {
                return Err(Error::Unsupported("暗号化された rar の項目".into()));
            }
            if e.unpacked_size > max {
                return Err(Error::Limit(format!(
                    "rar の項目の展開後の大きさ {} が上限 {max} を超えた",
                    e.unpacked_size
                )));
            }
            header.extract_to(dest)?;
            if std::fs::metadata(dest)?.len() > max {
                let _ = std::fs::remove_file(dest);
                return Err(Error::Limit(
                    "rar の項目の展開後の大きさが上限を超えた".into(),
                ));
            }
            return Ok(());
        }
        archive = header.skip()?;
    }
    Err(Error::NotFound(format!("書庫の中に無い: {member}")))
}

/// 項目をメモリに読む（`max` まで）。
pub fn read_member(storage: &dyn Storage, path: &str, member: &str, max: u64) -> Result<Vec<u8>> {
    with_member_reader(storage, path, member, max, &mut |r| {
        read_limited(r, max, "書庫の項目")
    })
}

// ---------------------------------------------------------------------------
// メモリの本

#[derive(Debug, Clone)]
struct Bytes(Arc<Vec<u8>>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

/// メモリの中の 1 つのファイルだけを持つ保管場所（書庫から取り出した本）。根 `""` がフォルダで、中に `name` がある。
#[derive(Debug, Clone)]
pub struct MemStorage {
    name: String,
    data: Arc<Vec<u8>>,
    modified: Option<SystemTime>,
}

impl MemStorage {
    /// 名前（`/` を含まない）と中身から作る。
    pub fn new(name: &str, data: Arc<Vec<u8>>) -> Self {
        let name = name.rsplit('/').next().unwrap_or(name);
        Self {
            name: if name.is_empty() {
                "book".into()
            } else {
                name.to_string()
            },
            data,
            modified: None,
        }
    }

    /// ファイルの名前。
    pub fn name(&self) -> &str {
        &self.name
    }

    fn check(&self, path: &str) -> Result<()> {
        let parts = split_rel_path(path)?;
        if parts.len() == 1 && parts[0] == self.name {
            Ok(())
        } else {
            Err(Error::NotFound(path.to_string()))
        }
    }
}

impl Storage for MemStorage {
    fn list(&self, dir: &str) -> Result<Vec<Entry>> {
        if !split_rel_path(dir)?.is_empty() {
            return Err(Error::NotFound(dir.to_string()));
        }
        Ok(vec![Entry {
            name: self.name.clone(),
            kind: EntryKind::File,
            size: self.data.len() as u64,
            modified: self.modified,
            offline: false,
        }])
    }

    fn metadata(&self, path: &str) -> Result<Metadata> {
        if split_rel_path(path)?.is_empty() {
            return Ok(Metadata {
                kind: EntryKind::Dir,
                size: 0,
                modified: self.modified,
                offline: false,
            });
        }
        self.check(path)?;
        Ok(Metadata {
            kind: EntryKind::File,
            size: self.data.len() as u64,
            modified: self.modified,
            offline: false,
        })
    }

    fn open(&self, path: &str) -> Result<Box<dyn ReadSeek>> {
        self.check(path)?;
        Ok(Box::new(Cursor::new(Bytes(Arc::clone(&self.data)))))
    }

    fn read_range(&self, path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
        self.check(path)?;
        let n = self.data.len();
        let start = usize::try_from(offset).unwrap_or(usize::MAX).min(n);
        let end = start.saturating_add(len).min(n);
        Ok(self.data[start..end].to_vec())
    }
}

// ---------------------------------------------------------------------------
// 取り出した本

/// 書庫から取り出した本。
#[derive(Debug, Clone)]
pub enum Extracted {
    /// メモリ（名前と中身）。
    Memory(MemStorage),
    /// アプリの一時領域のファイル。
    File(PathBuf),
}

impl Extracted {
    /// 読み手に渡す保管場所とその中のパス。
    pub fn storage(&self) -> Result<(Arc<dyn Storage>, String)> {
        match self {
            Extracted::Memory(m) => Ok((Arc::new(m.clone()), m.name().to_string())),
            Extracted::File(p) => {
                let (s, rel) = crate::storage::LocalStorage::for_path(p)?;
                Ok((Arc::new(s), rel))
            }
        }
    }

    /// 一時領域のファイルならそのパス。
    pub fn file(&self) -> Option<&Path> {
        match self {
            Extracted::File(p) => Some(p),
            Extracted::Memory(_) => None,
        }
    }
}

/// 項目を取り出す。`size` が [`MemberLimits::in_memory_bytes`] 以下か、`cache` が無ければメモリ、それ以外は `cache`。
pub fn open_member(
    storage: &dyn Storage,
    path: &str,
    member: &str,
    limits: MemberLimits,
    cache: Option<&ExtractCache>,
) -> Result<Extracted> {
    let m = find_member(storage, path, member, limits)?;
    match cache {
        Some(c) if m.size > limits.in_memory_bytes => Ok(Extracted::File(
            c.get_or_extract(storage, path, &m, limits)?,
        )),
        _ => {
            let data = read_member(storage, path, member, limits.max_member_bytes)?;
            Ok(Extracted::Memory(MemStorage::new(&m.name, Arc::new(data))))
        }
    }
}

/// ライブラリの本（`path` が本のファイル・フォルダ、書庫の中の本なら `path` が書庫で `member` がその中の名前）を、
/// 読み手に渡す保管場所とその中のパスにする（S8b）。
pub fn open_book_at(
    path: &Path,
    member: Option<&str>,
    limits: MemberLimits,
    cache: Option<&ExtractCache>,
) -> Result<(Arc<dyn Storage>, String)> {
    let (s, rel) = crate::storage::LocalStorage::for_path(path)?;
    match member {
        None => Ok((Arc::new(s), rel)),
        Some(m) => open_member(&s, &rel, m, limits, cache)?.storage(),
    }
}

/// ライブラリの本（保管場所 `storage` の中の相対パス `rel`。書庫の中の本は `<書庫>//<項目>`）を、読み手に
/// 渡す保管場所とその中のパスにする（S10。SMB のフォルダの本も同じ）。rar は実体のパスが要るので、無ければ
/// 書庫ごと一時領域に取り出す（[`localize_rar`]）。
pub fn open_book_in(
    storage: Arc<dyn Storage>,
    rel: &str,
    limits: MemberLimits,
    cache: Option<&ExtractCache>,
) -> Result<(Arc<dyn Storage>, String)> {
    match split_member_key(rel) {
        None => localize_rar(storage, rel, cache, limits.max_member_bytes),
        Some((a, m)) => {
            let (s, r) = localize_rar(storage, a, cache, limits.max_member_bytes)?;
            open_member(s.as_ref(), &r, m, limits, cache)?.storage()
        }
    }
}

/// rar の書庫で実体のパスが無い保管場所（SMB）なら、書庫ごと一時領域に取り出してその保管場所を返す（S10）。
/// unRAR はパスでしか開けないため（S1）。rar でなければ・実体のパスがあればそのまま。取り出しは `max_bytes`
/// まで（超えたら [`Error::Limit`]）。名前は場所・大きさ・更新時刻のハッシュで、同じ書庫なら使い回す。
pub fn localize_rar(
    storage: Arc<dyn Storage>,
    rel: &str,
    cache: Option<&ExtractCache>,
    max_bytes: u64,
) -> Result<(Arc<dyn Storage>, String)> {
    if storage.local_path(rel).is_some()
        || storage.metadata(rel).is_ok_and(|m| m.kind == EntryKind::Dir)
        || !matches!(archive_kind(storage.as_ref(), rel), Ok(ArchiveKind::Rar))
    {
        return Ok((storage, rel.to_string()));
    }
    let Some(cache) = cache else {
        return Err(Error::Unsupported(format!(
            "rar は実体のパスか一時領域が要る: {rel}"
        )));
    };
    let p = cache.get_or_copy(storage.as_ref(), rel, max_bytes)?;
    let (s, r) = crate::storage::LocalStorage::for_path(&p)?;
    Ok((Arc::new(s), r))
}

/// 既定の一時領域（macOS は `~/Library/Caches/teraviewer`、Windows は `%LOCALAPPDATA%\teraviewer\cache`、ほかは
/// `$XDG_CACHE_HOME/teraviewer` か `~/.cache/teraviewer`）。
pub fn default_cache_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") || cfg!(target_os = "ios") {
        return home.map(|h| h.join("Library/Caches/teraviewer"));
    }
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA").map(|a| PathBuf::from(a).join("teraviewer/cache"));
    }
    if let Some(x) = std::env::var_os("XDG_CACHE_HOME").filter(|x| !x.is_empty()) {
        return Some(PathBuf::from(x).join("teraviewer"));
    }
    home.map(|h| h.join(".cache/teraviewer"))
}

/// 一時領域の合計の上限の既定（2 GiB）。
pub const DEFAULT_EXTRACT_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// 書庫から取り出した大きな本を置く一時領域。名前は書庫のパス・項目・書庫の大きさ・更新時刻のハッシュ。
/// 合計が上限を超えたら、最後に使った時刻（更新時刻。使うたびに今にする）の古いものから消して 9 割まで減らす。
#[derive(Debug, Clone)]
pub struct ExtractCache {
    dir: PathBuf,
    max_bytes: u64,
}

impl ExtractCache {
    /// 置き場所と上限を決めて作る（フォルダは使うときに作る）。
    pub fn new(dir: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            dir: dir.into(),
            max_bytes,
        }
    }

    /// データの場所に合わせた一時領域: 既定のデータの場所なら [`default_cache_dir`] の `extracted`、ほか（確認・試験の
    /// スクラッチ）ならデータの場所の `cache/extracted`（利用者の一時領域に混ぜない）。
    pub fn for_data_dir(data_dir: &Path) -> Self {
        let dir = match (crate::library::default_data_dir(), default_cache_dir()) {
            (Some(d), Some(c)) if d == data_dir => c.join("extracted"),
            _ => data_dir.join("cache/extracted"),
        };
        Self::new(dir, DEFAULT_EXTRACT_MAX_BYTES)
    }

    /// 置き場所。
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file_for(&self, storage: &dyn Storage, path: &str, m: &Member) -> PathBuf {
        let meta = storage.metadata(path).ok();
        let mut h = Sha256::new();
        h.update(b"teraviewer-extract/1\0");
        h.update(storage.location(path).as_bytes());
        h.update(b"\0");
        h.update(m.name.as_bytes());
        h.update(b"\0");
        h.update(m.size.to_le_bytes());
        if let Some(meta) = meta {
            h.update(meta.size.to_le_bytes());
            let t = meta
                .modified
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            h.update(t.to_le_bytes());
        }
        let hex = crate::fsutil::hex(&h.finalize()[..16]);
        let ext = match m.format {
            BookFormat::Pdf => "pdf",
            _ => "epub",
        };
        self.dir.join(format!("{hex}.{ext}"))
    }

    /// 取り出したファイル（あれば使い回す）。
    pub fn get_or_extract(
        &self,
        storage: &dyn Storage,
        path: &str,
        m: &Member,
        limits: MemberLimits,
    ) -> Result<PathBuf> {
        let dest = self.file_for(storage, path, m);
        if let Ok(meta) = std::fs::metadata(&dest)
            && meta.len() == m.size
        {
            touch(&dest);
            return Ok(dest);
        }
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self
            .dir
            .join(format!(".tmp-{}", crate::fsutil::random_hex(8)));
        let r = (|| -> Result<()> {
            match archive_kind(storage, path)? {
                ArchiveKind::Zip => {
                    let mut out = std::fs::File::create(&tmp)?;
                    with_member_reader(
                        storage,
                        path,
                        &m.name,
                        limits.max_member_bytes,
                        &mut |r| {
                            std::io::copy(r, &mut out)?;
                            Ok(())
                        },
                    )?;
                    out.flush()?;
                }
                ArchiveKind::Rar => {
                    extract_rar_member(
                        &rar_path(storage, path)?,
                        &m.name,
                        &tmp,
                        limits.max_member_bytes,
                    )?;
                }
            }
            std::fs::rename(&tmp, &dest)?;
            Ok(())
        })();
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r?;
        let _ = self.prune(&[dest.as_path()]);
        Ok(dest)
    }

    /// 書庫のファイルを丸ごと取り出したもの（S10。SMB の rar。あれば使い回す）。名前は場所・大きさ・更新時刻の
    /// ハッシュ。`max_bytes` を超えるファイルは取り出さない。
    pub fn get_or_copy(&self, storage: &dyn Storage, path: &str, max_bytes: u64) -> Result<PathBuf> {
        let meta = storage.metadata(path)?;
        if meta.size > max_bytes {
            return Err(Error::Limit(format!(
                "{path} が {max_bytes} バイトを超えた"
            )));
        }
        let mut h = Sha256::new();
        h.update(b"teraviewer-copy/1\0");
        h.update(storage.location(path).as_bytes());
        h.update(b"\0");
        h.update(meta.size.to_le_bytes());
        let t = meta
            .modified
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        h.update(t.to_le_bytes());
        let dest = self
            .dir
            .join(format!("{}.rar", crate::fsutil::hex(&h.finalize()[..16])));
        if let Ok(m) = std::fs::metadata(&dest)
            && m.len() == meta.size
        {
            touch(&dest);
            return Ok(dest);
        }
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self
            .dir
            .join(format!(".tmp-{}", crate::fsutil::random_hex(8)));
        let r = (|| -> Result<()> {
            let mut out = std::fs::File::create(&tmp)?;
            let mut r = storage.open(path)?;
            let n = std::io::copy(&mut (&mut r).take(max_bytes.saturating_add(1)), &mut out)?;
            if n > max_bytes {
                return Err(Error::Limit(format!(
                    "{path} が {max_bytes} バイトを超えた"
                )));
            }
            out.flush()?;
            std::fs::rename(&tmp, &dest)?;
            Ok(())
        })();
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r?;
        let _ = self.prune(&[dest.as_path()]);
        Ok(dest)
    }

    /// 合計の大きさ（バイト）。
    pub fn total_bytes(&self) -> u64 {
        self.files().iter().map(|(_, s, _)| s).sum()
    }

    fn files(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        rd.filter_map(|e| {
            let e = e.ok()?;
            let m = e.metadata().ok()?;
            m.is_file().then(|| {
                (
                    e.path(),
                    m.len(),
                    m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                )
            })
        })
        .collect()
    }

    /// 合計が上限を超えていたら、古いものから消して上限の 9 割まで減らす（`keep` は消さない）。消した数を返す。
    /// 書きかけの一時ファイル（`.tmp-`）は 1 時間より古ければ消す。
    pub fn prune(&self, keep: &[&Path]) -> Result<usize> {
        let mut files = self.files();
        let mut removed = 0;
        let now = SystemTime::now();
        files.retain(|(p, _, t)| {
            let stale_tmp = p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".tmp-"))
                && now.duration_since(*t).is_ok_and(|d| d.as_secs() > 3600);
            if stale_tmp && std::fs::remove_file(p).is_ok() {
                removed += 1;
                return false;
            }
            true
        });
        let mut total: u64 = files.iter().map(|(_, s, _)| s).sum();
        if total <= self.max_bytes {
            return Ok(removed);
        }
        let target = self.max_bytes / 10 * 9;
        files.sort_by_key(|(_, _, t)| *t);
        for (p, s, _) in files {
            if total <= target {
                break;
            }
            if keep.contains(&p.as_path()) {
                continue;
            }
            // 開いている本のファイルを消しても、開いた読み手は読み続けられる（macOS・Linux）
            if std::fs::remove_file(&p).is_ok() {
                total = total.saturating_sub(s);
                removed += 1;
            }
        }
        Ok(removed)
    }
}

/// 最後に使った時刻を今にする（整理で古いものから消すため）。
fn touch(p: &Path) {
    if let Ok(f) = std::fs::OpenOptions::new().append(true).open(p) {
        let _ = f.set_modified(SystemTime::now());
    }
}

#[cfg(test)]
mod tests;
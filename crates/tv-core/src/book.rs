//! 本の入れ物（単体の画像・フォルダ・zip・rar）。
//!
//! - 展開してディスクに書かず、ページ（画像）ごとにメモリへ読む（PLAN §5）。
//! - 項目の数・1項目の展開後の大きさに上限を設け、zip 爆弾で止まらないようにする（[`Limits`]）。
//! - `../`・絶対パス・ドライブ名の付いた名前は無視する。`__MACOSX`・ドットファイル・`Thumbs.db` 等も無視する。
//! - 入れ子のフォルダの画像も含め、パスの自然順（[`crate::natord`]）でページを並べる。
//! - 壊れたファイルは [`Error`] で返す（panic しない）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::img::format::{detect, is_image_name};
use crate::natord::{natural_cmp_path, nfc};
use crate::storage::{EntryKind, LocalStorage, ReadSeek, Storage, read_limited, split_rel_path};

/// 本の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookKind {
    /// 単体の画像ファイル。
    Image,
    /// 画像を入れたフォルダ。
    Folder,
    /// zip（cbz を含む）。
    Zip,
    /// rar（cbr を含む）。
    Rar,
}

impl BookKind {
    /// 表示用の名前。
    pub fn name(self) -> &'static str {
        match self {
            BookKind::Image => "画像",
            BookKind::Folder => "フォルダ",
            BookKind::Zip => "zip",
            BookKind::Rar => "rar",
        }
    }
}

/// 安全のための上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// 書庫の項目・フォルダの中の項目の数の上限（超えたら開かない）。
    pub max_entries: usize,
    /// 1ページ（1項目）の展開後の大きさの上限（バイト）。
    pub max_entry_bytes: u64,
    /// フォルダをたどる深さの上限。
    pub max_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 100_000,
            max_entry_bytes: 256 * 1024 * 1024,
            max_depth: 16,
        }
    }
}

/// ページ1枚の情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageInfo {
    /// 入れ物の中のパス（`/` 区切り、NFC に正規化した表示用の名前）。
    pub name: String,
    /// 大きさ（バイト。書庫では展開後の申告値）。
    pub size: u64,
}

/// 本の入れ物。ページは自然順に並んだ画像。
///
/// 読み出しは `&mut self`（zip の読み手の位置を持つため）。複数のスレッドで使うときは
/// `Mutex` に入れる（[`crate::cache::PageCache`] がそうする）。
pub trait Container: Send {
    /// 種類。
    fn kind(&self) -> BookKind;
    /// ページの一覧（自然順）。
    fn pages(&self) -> &[PageInfo];
    /// ページのバイト列を全部読む。
    fn read_page(&mut self, index: usize) -> Result<Vec<u8>>;
    /// ページの先頭の `max` バイトまでを読む（寸法を読むため）。既定は全部読んで切る。
    fn read_page_prefix(&mut self, index: usize, max: usize) -> Result<Vec<u8>> {
        let mut v = self.read_page(index)?;
        v.truncate(max);
        Ok(v)
    }
    /// ページ数。
    fn len(&self) -> usize {
        self.pages().len()
    }
    /// ページが無いか（開けた本は常に 1 ページ以上ある）。
    fn is_empty(&self) -> bool {
        self.pages().is_empty()
    }
}

/// 名前（入れ物の中のパス）を検証し、ページにしてよい名前なら正規化したパスを返す。
///
/// 無視するもの: `..`・絶対パス・ドライブ名、`__MACOSX` の中、`.` で始まる部分（ドットファイル・
/// AppleDouble の `._x.jpg`）、`Thumbs.db`・`desktop.ini`、画像の拡張子でないもの。
pub fn page_name(raw: &str) -> Option<String> {
    let parts = split_rel_path(raw).ok()?;
    if parts.is_empty() {
        return None;
    }
    for p in &parts {
        if p.starts_with('.') || p.eq_ignore_ascii_case("__MACOSX") {
            return None;
        }
    }
    let last = parts[parts.len() - 1];
    if last.eq_ignore_ascii_case("thumbs.db") || last.eq_ignore_ascii_case("desktop.ini") {
        return None;
    }
    if !is_image_name(last) {
        return None;
    }
    Some(nfc(&parts.join("/")))
}

fn out_of_range(index: usize, len: usize) -> Error {
    Error::OutOfRange { index, len }
}

/// 本を開く。`path` は保管場所の中のパス（フォルダなら `""` も可）。
pub fn open(storage: Arc<dyn Storage>, path: &str, limits: Limits) -> Result<Box<dyn Container>> {
    let meta = storage.metadata(path)?;
    if meta.kind == EntryKind::Dir {
        return Ok(Box::new(FolderBook::open(storage, path, limits)?));
    }
    let head = storage.read_range(path, 0, 32)?;
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return Ok(Box::new(ZipBook::open(storage.as_ref(), path, limits)?));
    }
    if head.starts_with(b"Rar!\x1a\x07") {
        let local = storage
            .local_path(path)
            .ok_or_else(|| Error::Unsupported("rar はローカルのファイルでだけ開ける".into()))?;
        return Ok(Box::new(RarBook::open(&local, limits)?));
    }
    if detect(&head).is_some() {
        return Ok(Box::new(ImageBook::open(storage, path, meta.size, limits)?));
    }
    Err(Error::Unsupported(format!(
        "本の形式を判定できない: {path}"
    )))
}

/// ローカルのパス（ファイルまたはフォルダ）から本を開く。
pub fn open_local(path: &Path, limits: Limits) -> Result<Box<dyn Container>> {
    let (storage, rel) = LocalStorage::for_path(path)?;
    open(Arc::new(storage), &rel, limits)
}

// ---------------------------------------------------------------------------
// 単体の画像

/// 単体の画像ファイル（1 ページの本）。
pub struct ImageBook {
    storage: Arc<dyn Storage>,
    path: String,
    pages: Vec<PageInfo>,
    limits: Limits,
}

impl ImageBook {
    fn open(storage: Arc<dyn Storage>, path: &str, size: u64, limits: Limits) -> Result<Self> {
        let name = path.rsplit('/').next().unwrap_or(path);
        Ok(Self {
            storage,
            path: path.to_string(),
            pages: vec![PageInfo {
                name: nfc(name),
                size,
            }],
            limits,
        })
    }
}

impl Container for ImageBook {
    fn kind(&self) -> BookKind {
        BookKind::Image
    }
    fn pages(&self) -> &[PageInfo] {
        &self.pages
    }
    fn read_page(&mut self, index: usize) -> Result<Vec<u8>> {
        if index != 0 {
            return Err(out_of_range(index, 1));
        }
        self.storage
            .read_all(&self.path, self.limits.max_entry_bytes)
    }
    fn read_page_prefix(&mut self, index: usize, max: usize) -> Result<Vec<u8>> {
        if index != 0 {
            return Err(out_of_range(index, 1));
        }
        self.storage.read_range(&self.path, 0, max)
    }
}

// ---------------------------------------------------------------------------
// フォルダ

/// 画像を入れたフォルダ（入れ子のフォルダの画像も含める）。
pub struct FolderBook {
    storage: Arc<dyn Storage>,
    /// 保管場所の中のパス（ページごと。`pages` と同じ並び）。
    paths: Vec<String>,
    pages: Vec<PageInfo>,
    limits: Limits,
}

impl FolderBook {
    fn open(storage: Arc<dyn Storage>, root: &str, limits: Limits) -> Result<Self> {
        let mut found: Vec<(String, String, u64)> = Vec::new(); // (表示名, 保管場所のパス, 大きさ)
        let mut seen = 0usize;
        let mut stack: Vec<(String, String, usize)> = vec![(root.to_string(), String::new(), 0)];
        while let Some((dir, rel, depth)) = stack.pop() {
            for e in storage.list(&dir)? {
                seen += 1;
                if seen > limits.max_entries {
                    return Err(Error::Limit(format!(
                        "フォルダの項目が {} を超えた",
                        limits.max_entries
                    )));
                }
                if e.name.starts_with('.') || e.name.eq_ignore_ascii_case("__MACOSX") {
                    continue;
                }
                let child_store = if dir.is_empty() {
                    e.name.clone()
                } else {
                    format!("{dir}/{}", e.name)
                };
                let child_rel = if rel.is_empty() {
                    e.name.clone()
                } else {
                    format!("{rel}/{}", e.name)
                };
                match e.kind {
                    EntryKind::Dir => {
                        if depth < limits.max_depth {
                            stack.push((child_store, child_rel, depth + 1));
                        }
                    }
                    EntryKind::File => {
                        if let Some(name) = page_name(&child_rel) {
                            found.push((name, child_store, e.size));
                        }
                    }
                }
            }
        }
        if found.is_empty() {
            return Err(Error::Empty);
        }
        found.sort_by(|a, b| natural_cmp_path(&a.0, &b.0));
        let pages = found
            .iter()
            .map(|(n, _, s)| PageInfo {
                name: n.clone(),
                size: *s,
            })
            .collect();
        let paths = found.into_iter().map(|(_, p, _)| p).collect();
        Ok(Self {
            storage,
            paths,
            pages,
            limits,
        })
    }
}

impl Container for FolderBook {
    fn kind(&self) -> BookKind {
        BookKind::Folder
    }
    fn pages(&self) -> &[PageInfo] {
        &self.pages
    }
    fn read_page(&mut self, index: usize) -> Result<Vec<u8>> {
        let p = self
            .paths
            .get(index)
            .ok_or_else(|| out_of_range(index, self.paths.len()))?;
        self.storage.read_all(p, self.limits.max_entry_bytes)
    }
    fn read_page_prefix(&mut self, index: usize, max: usize) -> Result<Vec<u8>> {
        let p = self
            .paths
            .get(index)
            .ok_or_else(|| out_of_range(index, self.paths.len()))?;
        self.storage.read_range(p, 0, max)
    }
}

// ---------------------------------------------------------------------------
// zip

/// zip の本。中央ディレクトリと必要な項目だけを範囲の読み出しで読む（全体を読まない）。
pub struct ZipBook {
    archive: zip::ZipArchive<Box<dyn ReadSeek>>,
    /// 書庫の中の項目の番号（ページごと）。
    indices: Vec<usize>,
    pages: Vec<PageInfo>,
    limits: Limits,
}

impl ZipBook {
    /// 保管場所の中の zip を開く。
    pub fn open(storage: &dyn Storage, path: &str, limits: Limits) -> Result<Self> {
        let reader = storage.open(path)?;
        Self::from_reader(reader, limits)
    }

    /// 読み手から zip を開く。
    pub fn from_reader(reader: Box<dyn ReadSeek>, limits: Limits) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(reader)?;
        if archive.len() > limits.max_entries {
            return Err(Error::Limit(format!(
                "zip の項目が {} を超えた（{}）",
                limits.max_entries,
                archive.len()
            )));
        }
        let mut found: Vec<(String, usize, u64)> = Vec::new();
        for i in 0..archive.len() {
            let f = archive.by_index_raw(i)?;
            if f.is_dir() {
                continue;
            }
            let Ok(raw_name) = f.name() else { continue };
            if let Some(name) = page_name(&raw_name) {
                found.push((name, i, f.size()));
            }
        }
        if found.is_empty() {
            return Err(Error::Empty);
        }
        found.sort_by(|a, b| natural_cmp_path(&a.0, &b.0).then(a.1.cmp(&b.1)));
        let pages = found
            .iter()
            .map(|(n, _, s)| PageInfo {
                name: n.clone(),
                size: *s,
            })
            .collect();
        let indices = found.into_iter().map(|(_, i, _)| i).collect();
        Ok(Self {
            archive,
            indices,
            pages,
            limits,
        })
    }

    fn read(&mut self, index: usize, max: Option<usize>) -> Result<Vec<u8>> {
        let i = *self
            .indices
            .get(index)
            .ok_or_else(|| out_of_range(index, self.indices.len()))?;
        let mut f = self.archive.by_index(i)?;
        if f.encrypted() {
            return Err(Error::Unsupported("暗号化された zip の項目".into()));
        }
        let limit = self.limits.max_entry_bytes;
        if f.size() > limit {
            return Err(Error::Limit(format!(
                "zip の項目の展開後の大きさ {} が上限 {limit} を超えた",
                f.size()
            )));
        }
        match max {
            Some(m) => {
                let mut buf = Vec::new();
                std::io::Read::read_to_end(&mut std::io::Read::take(&mut f, m as u64), &mut buf)?;
                Ok(buf)
            }
            // 申告の大きさが嘘でも、上限を超えて展開しない
            None => read_limited(&mut f, limit, "zip の項目"),
        }
    }
}

impl Container for ZipBook {
    fn kind(&self) -> BookKind {
        BookKind::Zip
    }
    fn pages(&self) -> &[PageInfo] {
        &self.pages
    }
    fn read_page(&mut self, index: usize) -> Result<Vec<u8>> {
        self.read(index, None)
    }
    fn read_page_prefix(&mut self, index: usize, max: usize) -> Result<Vec<u8>> {
        self.read(index, Some(max))
    }
}

// ---------------------------------------------------------------------------
// rar

/// rar の本（unRAR のライブラリ。ローカルのファイルでだけ開ける）。
///
/// unRAR は先頭から順に項目をたどる仕組みなので、ページを読むたびに書庫を開き直して目的の項目まで
/// 進む。solid 書庫では前の項目の展開も要るため、後ろのページほど遅い（S6 で計測して対策を決める）。
pub struct RarBook {
    path: PathBuf,
    /// 書庫の中の項目の通し番号（ページごと）。
    ordinals: Vec<usize>,
    pages: Vec<PageInfo>,
    limits: Limits,
}

impl RarBook {
    /// ローカルの rar を開いて一覧を読む。
    pub fn open(path: &Path, limits: Limits) -> Result<Self> {
        let archive = unrar::Archive::new(path).open_for_listing()?;
        let mut found: Vec<(String, usize, u64)> = Vec::new();
        for (ordinal, entry) in archive.enumerate() {
            if ordinal >= limits.max_entries {
                return Err(Error::Limit(format!(
                    "rar の項目が {} を超えた",
                    limits.max_entries
                )));
            }
            let h = entry?;
            if h.is_directory() || h.is_split() {
                continue;
            }
            let Some(raw) = h.filename.to_str() else {
                continue;
            };
            if let Some(name) = page_name(raw) {
                found.push((name, ordinal, h.unpacked_size));
            }
        }
        if found.is_empty() {
            return Err(Error::Empty);
        }
        found.sort_by(|a, b| natural_cmp_path(&a.0, &b.0).then(a.1.cmp(&b.1)));
        let pages = found
            .iter()
            .map(|(n, _, s)| PageInfo {
                name: n.clone(),
                size: *s,
            })
            .collect();
        let ordinals = found.into_iter().map(|(_, o, _)| o).collect();
        Ok(Self {
            path: path.to_path_buf(),
            ordinals,
            pages,
            limits,
        })
    }
}

impl Container for RarBook {
    fn kind(&self) -> BookKind {
        BookKind::Rar
    }
    fn pages(&self) -> &[PageInfo] {
        &self.pages
    }
    fn read_page(&mut self, index: usize) -> Result<Vec<u8>> {
        let target = *self
            .ordinals
            .get(index)
            .ok_or_else(|| out_of_range(index, self.ordinals.len()))?;
        let mut archive = unrar::Archive::new(&self.path).open_for_processing()?;
        let mut ordinal = 0usize;
        while let Some(header) = archive.read_header()? {
            if ordinal == target {
                let e = header.entry();
                if e.is_encrypted() {
                    return Err(Error::Unsupported("暗号化された rar の項目".into()));
                }
                if e.unpacked_size > self.limits.max_entry_bytes {
                    return Err(Error::Limit(format!(
                        "rar の項目の展開後の大きさ {} が上限 {} を超えた",
                        e.unpacked_size, self.limits.max_entry_bytes
                    )));
                }
                let (data, _rest) = header.read()?;
                if data.len() as u64 > self.limits.max_entry_bytes {
                    return Err(Error::Limit(
                        "rar の項目の展開後の大きさが上限を超えた".into(),
                    ));
                }
                return Ok(data);
            }
            archive = header.skip()?;
            ordinal += 1;
        }
        Err(Error::Corrupt(
            "rar の項目が見つからない（書庫が途中で変わった？）".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{TempDir, jpeg, png, zip};
    use std::io::Cursor;

    fn zip_book(bytes: Vec<u8>, limits: Limits) -> Result<ZipBook> {
        ZipBook::from_reader(Box::new(Cursor::new(bytes)), limits)
    }

    #[test]
    fn page_names() {
        assert_eq!(page_name("a/01.jpg").as_deref(), Some("a/01.jpg"));
        assert_eq!(page_name("a\\01.jpg").as_deref(), Some("a/01.jpg"));
        assert_eq!(page_name("../01.jpg"), None);
        assert_eq!(page_name("a/../../01.jpg"), None);
        assert_eq!(page_name("/etc/01.jpg"), None);
        assert_eq!(page_name("C:\\01.jpg"), None);
        assert_eq!(page_name("__MACOSX/a/._01.jpg"), None);
        assert_eq!(page_name("a/._01.jpg"), None);
        assert_eq!(page_name(".hidden/01.jpg"), None);
        assert_eq!(page_name("Thumbs.db"), None);
        assert_eq!(page_name("readme.txt"), None);
        assert_eq!(page_name(""), None);
    }

    #[test]
    fn zip_pages_are_filtered_and_naturally_sorted() -> Result<()> {
        let img = png(4, 4, |_, _| [0, 0, 0, 255]);
        let bytes = zip(
            &[
                ("vol/10.png", &img),
                ("vol/2.png", &img),
                ("vol/", b""),
                ("../evil.png", &img),
                ("/abs.png", &img),
                ("a/../../b.png", &img),
                ("__MACOSX/vol/._2.png", b"xx"),
                ("vol/.DS_Store", b"xx"),
                ("Thumbs.db", b"xx"),
                ("cover.png", &img),
                ("notes.txt", b"hello"),
            ],
            true,
        );
        let mut book = zip_book(bytes, Limits::default())?;
        let names: Vec<&str> = book.pages().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["cover.png", "vol/2.png", "vol/10.png"]);
        assert_eq!(book.read_page(1)?, img);
        assert_eq!(&book.read_page_prefix(2, 8)?[..], &img[..8]);
        assert!(matches!(
            book.read_page(3),
            Err(Error::OutOfRange { index: 3, len: 3 })
        ));
        Ok(())
    }

    #[test]
    fn zip_without_images_is_empty() {
        let bytes = zip(&[("a.txt", b"x")], false);
        assert!(matches!(
            zip_book(bytes, Limits::default()),
            Err(Error::Empty)
        ));
    }

    #[test]
    fn zip_bomb_entry_is_rejected() -> Result<()> {
        // 10 MB の 0 を Deflate で圧縮した項目（数 KB）。上限 1 MB で拒否する
        let zeros = vec![0u8; 10 * 1024 * 1024];
        let bytes = zip(&[("bomb.jpg", &zeros), ("ok.jpg", b"\xFF\xD8\xFF")], true);
        assert!(bytes.len() < 100 * 1024);
        let limits = Limits {
            max_entry_bytes: 1024 * 1024,
            ..Limits::default()
        };
        let mut book = zip_book(bytes, limits)?;
        assert!(matches!(book.read_page(0), Err(Error::Limit(_))));
        assert_eq!(book.read_page(1)?, b"\xFF\xD8\xFF");
        Ok(())
    }

    #[test]
    fn zip_bomb_with_lying_size_is_bounded() -> Result<()> {
        // 申告の大きさを 100 バイトに書き換えた 10 MB の項目。上限 1 MB を超えて展開しない
        let zeros = vec![0u8; 10 * 1024 * 1024];
        let mut bytes = zip(&[("bomb.jpg", &zeros)], true);
        patch_sizes(&mut bytes, 100);
        let limits = Limits {
            max_entry_bytes: 1024 * 1024,
            ..Limits::default()
        };
        if let Ok(mut book) = zip_book(bytes, limits)
            && let Ok(data) = book.read_page(0)
        {
            assert!(data.len() as u64 <= limits.max_entry_bytes);
        }
        Ok(())
    }

    /// 中央ディレクトリと局所ヘッダーの「展開後の大きさ」を書き換える。
    fn patch_sizes(bytes: &mut [u8], size: u32) {
        let s = size.to_le_bytes();
        let mut i = 0;
        while i + 4 <= bytes.len() {
            if bytes[i..i + 4] == *b"PK\x01\x02" && i + 28 <= bytes.len() {
                bytes[i + 24..i + 28].copy_from_slice(&s);
            } else if bytes[i..i + 4] == *b"PK\x03\x04" && i + 26 <= bytes.len() {
                bytes[i + 22..i + 26].copy_from_slice(&s);
            }
            i += 1;
        }
    }

    #[test]
    fn too_many_entries() {
        let img = b"\xFF\xD8\xFF".as_slice();
        let names: Vec<String> = (0..20).map(|i| format!("{i}.jpg")).collect();
        let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), img)).collect();
        let bytes = zip(&entries, false);
        let limits = Limits {
            max_entries: 10,
            ..Limits::default()
        };
        assert!(matches!(zip_book(bytes, limits), Err(Error::Limit(_))));
    }

    #[test]
    fn broken_zips_are_errors_not_panics() {
        let img = jpeg(16, 16, 1);
        let good = zip(&[("1.jpg", &img), ("2.jpg", &img)], true);
        // 途中で切ったもの
        for n in (0..good.len()).step_by(7) {
            let _ = zip_book(good[..n].to_vec(), Limits::default()).map(|mut b| {
                for i in 0..b.len() {
                    let _ = b.read_page(i);
                }
            });
        }
        // 中身を壊したもの
        for k in 0..64 {
            let mut bad = good.clone();
            for (j, b) in bad.iter_mut().enumerate() {
                if (j + k) % 13 == 0 {
                    *b = b.wrapping_add(k as u8 + 1);
                }
            }
            if let Ok(mut b) = zip_book(bad, Limits::default()) {
                for i in 0..b.len() {
                    let _ = b.read_page(i);
                }
            }
        }
        assert!(zip_book(b"PK\x03\x04garbage".to_vec(), Limits::default()).is_err());
        assert!(zip_book(Vec::new(), Limits::default()).is_err());
    }

    #[test]
    fn folder_book_nested_and_filtered() -> Result<()> {
        let dir = TempDir::new("folder")?;
        let root = dir.path().join("book");
        std::fs::create_dir_all(root.join("ch10"))?;
        std::fs::create_dir_all(root.join("ch2"))?;
        std::fs::create_dir_all(root.join(".git"))?;
        std::fs::create_dir_all(root.join("__MACOSX"))?;
        let img = png(4, 4, |_, _| [9, 9, 9, 255]);
        for p in [
            "ch10/1.png",
            "ch2/10.png",
            "ch2/9.png",
            "cover.png",
            ".git/x.png",
            "__MACOSX/x.png",
            "._cover.png",
        ] {
            std::fs::write(root.join(p), &img)?;
        }
        std::fs::write(root.join("Thumbs.db"), b"x")?;
        let mut book = open_local(&root, Limits::default())?;
        assert_eq!(book.kind(), BookKind::Folder);
        let names: Vec<&str> = book.pages().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["cover.png", "ch2/9.png", "ch2/10.png", "ch10/1.png"]
        );
        assert_eq!(book.read_page(3)?, img);
        Ok(())
    }

    #[test]
    fn open_detects_kind_by_content() -> Result<()> {
        let dir = TempDir::new("kinds")?;
        let img = jpeg(8, 8, 0);
        // 拡張子が違っても中身で判定する
        std::fs::write(dir.path().join("book.cbz"), zip(&[("1.jpg", &img)], false))?;
        std::fs::write(dir.path().join("photo.jpg"), &img)?;
        std::fs::write(dir.path().join("x.bin"), b"hello world, not a book")?;
        let b = open_local(&dir.path().join("book.cbz"), Limits::default())?;
        assert_eq!((b.kind(), b.len()), (BookKind::Zip, 1));
        let mut b = open_local(&dir.path().join("photo.jpg"), Limits::default())?;
        assert_eq!((b.kind(), b.len()), (BookKind::Image, 1));
        assert_eq!(b.read_page(0)?, img);
        assert_eq!(b.read_page_prefix(0, 4)?, &img[..4]);
        assert!(open_local(&dir.path().join("x.bin"), Limits::default()).is_err());
        assert!(open_local(&dir.path().join("none.zip"), Limits::default()).is_err());
        Ok(())
    }

    /// `rar` コマンドで作った小さな見本（tests/fixtures/sample.rar。作り方は同じフォルダの README）。
    fn rar_fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample.rar")
    }

    #[test]
    fn rar_book_lists_and_reads() -> Result<()> {
        let mut book = open_local(&rar_fixture(), Limits::default())?;
        assert_eq!(book.kind(), BookKind::Rar);
        let names: Vec<String> = book.pages().iter().map(|p| p.name.clone()).collect();
        assert_eq!(names, vec!["p1.png", "p2.png", "sub/p10.png"]);
        for i in 0..book.len() {
            let data = book.read_page(i)?;
            let info = crate::img::probe::probe(&data)?;
            assert_eq!((info.width, info.height), (24, 16));
        }
        let limits = Limits {
            max_entry_bytes: 10,
            ..Limits::default()
        };
        let mut small = open_local(&rar_fixture(), limits)?;
        assert!(matches!(small.read_page(0), Err(Error::Limit(_))));
        Ok(())
    }

    #[test]
    fn broken_rar_is_error() -> Result<()> {
        let dir = TempDir::new("rar")?;
        let good = std::fs::read(rar_fixture())?;
        for n in [7, 20, good.len() / 2, good.len() - 10] {
            let p = dir.path().join(format!("cut{n}.rar"));
            std::fs::write(&p, &good[..n])?;
            if let Ok(mut b) = open_local(&p, Limits::default()) {
                for i in 0..b.len() {
                    let _ = b.read_page(i);
                }
            }
        }
        Ok(())
    }
}

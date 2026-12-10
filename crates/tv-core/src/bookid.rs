//! 書籍 ID（PLAN §4.2）。パスではなく中身から作る ID で、同じ本かどうかを判定する。
//!
//! - 速い ID（`q1-…`）: ファイルの大きさ＋先頭 [`QUICK_WINDOW`] バイト＋末尾 [`QUICK_WINDOW`] バイトの
//!   SHA-256 の先頭 128 ビット。保管場所の範囲の読み出し（[`Storage::read_range`]）で最大 128 KiB だけを
//!   読むので、数 GB の zip や SMB 越しでも速い。名前（NFC/NFD）・パス・更新時刻には左右されない。
//! - 全体の ID（`f1-…`）: 中身の全体の SHA-256 の先頭 128 ビット。速い ID が同じで中身が違う本
//!   （先頭と末尾だけが同じ別の本）を見つけたときだけ使う（判定し直しはライブラリが行う。PLAN §8.10）。
//! - フォルダの本（画像のフォルダ・展開済みの EPUB）: 中のファイル（`.` で始まる名前を除く）を
//!   NFC にした相対パスの順に並べ、各ファイルのパス・大きさと、最初のファイルの先頭・最後のファイルの
//!   末尾から作る。全体の ID は全ファイルの中身から作る。
//!
//! 文字列の形は `q1-` または `f1-` ＋小文字の 16 進 32 桁（ファイル名・JSON のキーにそのまま使える）。

use std::fmt;
use std::io::Read;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::fsutil::hex;
use crate::natord::nfc;
use crate::storage::{EntryKind, Storage};

/// 速い ID で読む先頭・末尾の大きさ（バイト）。
pub const QUICK_WINDOW: u64 = 64 * 1024;

/// フォルダの本をたどる深さの上限。
const MAX_DEPTH: usize = 16;
/// フォルダの本の中のファイルの数の上限。
const MAX_FILES: usize = 100_000;

/// 書籍 ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookId(String);

impl BookId {
    /// 文字列から作る（形を確かめる）。
    pub fn parse(s: &str) -> Result<Self> {
        let ok = s.len() == 35
            && (s.starts_with("q1-") || s.starts_with("f1-") || s.starts_with("c1-"))
            && s[3..]
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
        if ok {
            Ok(Self(s.to_string()))
        } else {
            Err(Error::Corrupt(format!("書籍 ID の形ではない: {s}")))
        }
    }

    /// 文字列。
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 全体のハッシュから作った ID か。
    pub fn is_full(&self) -> bool {
        self.0.starts_with("f1-")
    }

    /// 中身を読めない本（iCloud Drive でダウンロードされていない本。S10）の仮の ID か。仮の ID には読書の記録を
    /// 付けず、同期ファイルにも書かない（中身から作る ID ではないので、端末をまたぐと別の本を指しうる）。
    pub fn is_placeholder(&self) -> bool {
        self.0.starts_with("c1-")
    }

    /// 仮の ID（S10）: `c1-` ＋「フォルダの場所・NFC の相対パス・大きさ」の SHA-256 の先頭 128 ビット。
    /// 中身を読むと OS がダウンロードを始めるため、ダウンロードされるまでこれで一覧に載せる。
    pub fn placeholder(folder: &str, rel_key: &str, size: u64) -> Self {
        let mut h = Sha256::new();
        h.update(b"teraviewer-placeholder/1\0");
        h.update(folder.as_bytes());
        h.update(b"\0");
        h.update(rel_key.as_bytes());
        h.update(b"\0");
        h.update(size.to_le_bytes());
        Self::from_digest("c1-", h)
    }

    fn from_digest(prefix: &str, h: Sha256) -> Self {
        let d = h.finalize();
        Self(format!("{prefix}{}", hex(&d[..16])))
    }
}

impl fmt::Display for BookId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for BookId {
    type Error = Error;
    fn try_from(s: String) -> Result<Self> {
        Self::parse(&s)
    }
}

impl From<BookId> for String {
    fn from(b: BookId) -> String {
        b.0
    }
}

/// 速い ID をバイト列の部品から作る（`head` は先頭、`tail` は末尾。`size` がそれ以下なら同じ中身）。
pub fn quick_id_from_parts(size: u64, head: &[u8], tail: &[u8]) -> BookId {
    let mut h = Sha256::new();
    h.update(b"teraviewer-book-id/quick/1\0");
    h.update(size.to_le_bytes());
    h.update((head.len() as u64).to_le_bytes());
    h.update(head);
    h.update((tail.len() as u64).to_le_bytes());
    h.update(tail);
    BookId::from_digest("q1-", h)
}

/// バイト列の速い ID（テスト・メモリ上の本）。
pub fn quick_id_of_bytes(bytes: &[u8]) -> BookId {
    let (head, tail) = windows(bytes);
    quick_id_from_parts(bytes.len() as u64, head, tail)
}

/// バイト列の全体の ID。
pub fn full_id_of_bytes(bytes: &[u8]) -> BookId {
    let mut h = full_hasher(bytes.len() as u64);
    h.update(bytes);
    BookId::from_digest("f1-", h)
}

fn windows(bytes: &[u8]) -> (&[u8], &[u8]) {
    let w = QUICK_WINDOW as usize;
    let head = &bytes[..bytes.len().min(w)];
    // 大きさが窓 2 つ分より小さいときは、末尾は先頭の後ろの残りだけ（重ねて読まない）
    let tail = if bytes.len() > w {
        &bytes[bytes.len().saturating_sub(w).max(w)..]
    } else {
        &[][..]
    };
    (head, tail)
}

fn full_hasher(size: u64) -> Sha256 {
    let mut h = Sha256::new();
    h.update(b"teraviewer-book-id/full/1\0");
    h.update(size.to_le_bytes());
    h
}

/// 保管場所の本（ファイルかフォルダ）の速い ID。ファイルは最大 128 KiB だけを読む。
pub fn quick_id(storage: &dyn Storage, path: &str) -> Result<BookId> {
    let meta = storage.metadata(path)?;
    if meta.kind == EntryKind::Dir {
        return dir_id(storage, path, false);
    }
    let size = meta.size;
    let w = QUICK_WINDOW as usize;
    let head = storage.read_range(path, 0, w)?;
    let tail = if size > QUICK_WINDOW {
        let start = size.saturating_sub(QUICK_WINDOW).max(QUICK_WINDOW);
        storage.read_range(path, start, w)?
    } else {
        Vec::new()
    };
    Ok(quick_id_from_parts(size, &head, &tail))
}

/// 保管場所の本（ファイルかフォルダ）の全体の ID。中身を全部読む（1 MiB ずつ）。
pub fn full_id(storage: &dyn Storage, path: &str) -> Result<BookId> {
    let meta = storage.metadata(path)?;
    if meta.kind == EntryKind::Dir {
        return dir_id(storage, path, true);
    }
    let mut h = full_hasher(meta.size);
    hash_file(storage, path, &mut h)?;
    Ok(BookId::from_digest("f1-", h))
}

fn hash_file(storage: &dyn Storage, path: &str, h: &mut Sha256) -> Result<u64> {
    let mut r = storage.open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
    }
    Ok(total)
}

/// フォルダの中のファイル（`.` で始まる名前を除く）を集める: （NFC の相対パス、実際のパス、大きさ）。
pub(crate) fn dir_files(storage: &dyn Storage, dir: &str) -> Result<Vec<(String, String, u64)>> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_string(), String::new(), 0usize)];
    while let Some((real, rel, depth)) = stack.pop() {
        for e in storage.list(&real)? {
            if e.name.starts_with('.') {
                continue;
            }
            let child_real = if real.is_empty() {
                e.name.clone()
            } else {
                format!("{real}/{}", e.name)
            };
            let child_rel = if rel.is_empty() {
                nfc(&e.name)
            } else {
                format!("{rel}/{}", nfc(&e.name))
            };
            match e.kind {
                EntryKind::Dir if depth + 1 < MAX_DEPTH => {
                    stack.push((child_real, child_rel, depth + 1))
                }
                EntryKind::Dir => {}
                EntryKind::File => {
                    out.push((child_rel, child_real, e.size));
                    if out.len() > MAX_FILES {
                        return Err(Error::Limit(format!(
                            "フォルダの中のファイルが {MAX_FILES} を超えた"
                        )));
                    }
                }
            }
        }
    }
    // NFC の相対パスのバイトの順（並べ方の規則が変わっても ID が変わらないよう、自然順にはしない）
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn dir_id(storage: &dyn Storage, dir: &str, full: bool) -> Result<BookId> {
    let files = dir_files(storage, dir)?;
    let mut h = Sha256::new();
    h.update(if full {
        &b"teraviewer-book-id/dir-full/1\0"[..]
    } else {
        &b"teraviewer-book-id/dir-quick/1\0"[..]
    });
    h.update((files.len() as u64).to_le_bytes());
    for (rel, _, size) in &files {
        h.update((rel.len() as u64).to_le_bytes());
        h.update(rel.as_bytes());
        h.update(size.to_le_bytes());
    }
    if full {
        for (_, real, _) in &files {
            hash_file(storage, real, &mut h)?;
        }
        return Ok(BookId::from_digest("f1-", h));
    }
    let w = QUICK_WINDOW as usize;
    if let Some((_, real, _)) = files.first() {
        h.update(storage.read_range(real, 0, w)?);
    }
    if let Some((_, real, size)) = files.last() {
        h.update(storage.read_range(real, size.saturating_sub(QUICK_WINDOW), w)?);
    }
    Ok(BookId::from_digest("q1-", h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::LocalStorage;
    use crate::testutil::TempDir;

    fn pattern(n: usize, seed: u8) -> Vec<u8> {
        (0..n)
            .map(|i| (i as u32).wrapping_mul(2_654_435_761).to_le_bytes()[1] ^ seed)
            .collect()
    }

    #[test]
    fn placeholder_ids() -> Result<()> {
        let a = BookId::placeholder("/icloud/books", "a.epub", 10);
        assert!(a.is_placeholder() && !a.is_full());
        assert_eq!(BookId::parse(a.as_str())?, a);
        assert_ne!(a, BookId::placeholder("/icloud/books", "a.epub", 11));
        assert_ne!(a, BookId::placeholder("/icloud/other", "a.epub", 10));
        assert!(!quick_id_of_bytes(b"x").is_placeholder());
        Ok(())
    }

    #[test]
    fn quick_id_reads_only_windows_and_matches_bytes() -> Result<()> {
        let dir = TempDir::new("bookid")?;
        for n in [0usize, 10, 65_536, 65_537, 131_072, 131_073, 400_000] {
            let data = pattern(n, 7);
            std::fs::write(dir.path().join("a.bin"), &data)?;
            let s = LocalStorage::new(dir.path());
            assert_eq!(
                quick_id(&s, "a.bin")?,
                quick_id_of_bytes(&data),
                "大きさ {n}"
            );
            assert_eq!(full_id(&s, "a.bin")?, full_id_of_bytes(&data), "大きさ {n}");
        }
        Ok(())
    }

    #[test]
    fn id_ignores_name_normalization_and_path() -> Result<()> {
        let dir = TempDir::new("bookid-nfd")?;
        let data = pattern(200_000, 3);
        // 「が」の NFC（U+304C）と NFD（か＋U+3099）の名前
        std::fs::write(dir.path().join("\u{304c}.epub"), &data)?;
        std::fs::create_dir_all(dir.path().join("sub"))?;
        std::fs::write(dir.path().join("sub/\u{304b}\u{3099}x.epub"), &data)?;
        let s = LocalStorage::new(dir.path());
        let a = quick_id(&s, "\u{304c}.epub")?;
        let b = quick_id(&s, "sub/\u{304b}\u{3099}x.epub")?;
        assert_eq!(a, b);
        assert!(a.as_str().starts_with("q1-") && a.as_str().len() == 35);
        assert_eq!(BookId::parse(a.as_str())?, a);
        assert!(BookId::parse("q1-xyz").is_err());
        assert!(BookId::parse("../../etc/passwd").is_err());
        Ok(())
    }

    #[test]
    fn same_head_and_tail_collide_quick_but_not_full() {
        // 先頭と末尾の 64 KiB と大きさが同じで、真ん中だけが違う 2 冊
        let mut a = pattern(300_000, 1);
        let mut b = a.clone();
        a[150_000] ^= 0xff;
        b[150_001] ^= 0xff;
        assert_eq!(quick_id_of_bytes(&a), quick_id_of_bytes(&b));
        assert_ne!(full_id_of_bytes(&a), full_id_of_bytes(&b));
        assert!(full_id_of_bytes(&a).is_full());
        // 大きさが違えば速い ID も違う
        assert_ne!(quick_id_of_bytes(&a), quick_id_of_bytes(&a[..299_999]));
    }

    #[test]
    fn folder_ids_follow_names_sizes_and_content() -> Result<()> {
        let dir = TempDir::new("bookid-dir")?;
        let mk = |root: &std::path::Path, last: u8| -> std::io::Result<()> {
            std::fs::create_dir_all(root.join("v/s"))?;
            std::fs::write(root.join("v/001.jpg"), pattern(1000, 1))?;
            std::fs::write(root.join("v/s/002.jpg"), pattern(1000, last))?;
            std::fs::write(root.join("v/.DS_Store"), b"x")?;
            Ok(())
        };
        mk(&dir.path().join("a"), 2)?;
        mk(&dir.path().join("b"), 2)?;
        mk(&dir.path().join("c"), 9)?;
        let s = LocalStorage::new(dir.path());
        assert_eq!(quick_id(&s, "a/v")?, quick_id(&s, "b/v")?);
        assert_eq!(full_id(&s, "a/v")?, full_id(&s, "b/v")?);
        assert_ne!(quick_id(&s, "a/v")?, quick_id(&s, "c/v")?);
        // ドットファイルは数えない
        std::fs::write(dir.path().join("b/v/.hidden"), b"y")?;
        assert_eq!(quick_id(&s, "a/v")?, quick_id(&s, "b/v")?);
        Ok(())
    }
}
//! 書庫の中の EPUB・PDF の単体テスト（S8b。R-060）。素材はテストの中で作る（rar だけは tests/fixtures/members.rar）。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;

use super::*;
use crate::epub::{Epub, EpubLimits};
use crate::storage::LocalStorage;
use crate::testutil::{TempDir, jpeg, zip};

/// 小さな EPUB 3（題名つき）。
pub(crate) fn tiny_epub(title: &str) -> Vec<u8> {
    let mut w = ::zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored = ::zip::write::SimpleFileOptions::default()
        .compression_method(::zip::CompressionMethod::Stored);
    let opf = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="u"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="u">urn:x:{title}</dc:identifier><dc:title>{title}</dc:title><dc:language>en</dc:language></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#
    );
    for (name, data) in [
        ("mimetype", b"application/epub+zip".to_vec()),
        (
            "META-INF/container.xml",
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.to_vec(),
        ),
        ("c.opf", opf.into_bytes()),
        (
            "c1.xhtml",
            br#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>x</p></body></html>"#.to_vec(),
        ),
    ] {
        w.start_file(name, stored).unwrap();
        w.write_all(&data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

const PDF: &[u8] =
    b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

fn fixture_rar() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/members.rar")
}

#[test]
fn member_names_are_sanitized() {
    assert_eq!(
        member_name("a/B.EPUB"),
        Some(("a/B.EPUB".into(), BookFormat::Epub))
    );
    assert_eq!(
        member_name("a\\b.pdf"),
        Some(("a/b.pdf".into(), BookFormat::Pdf))
    );
    assert_eq!(
        member_name("./a//b.pdf"),
        Some(("a/b.pdf".into(), BookFormat::Pdf))
    );
    for bad in [
        "../x.epub",
        "a/../../x.pdf",
        "/etc/x.pdf",
        "C:\\x.epub",
        "__MACOSX/a.epub",
        "._a.epub",
        "a/.hidden/b.pdf",
        "a.txt",
        "a.jpg",
        "epub",
        "",
        "a\0b.epub",
    ] {
        assert_eq!(member_name(bad), None, "{bad:?}");
    }
    assert_eq!(member_key("x/y.zip", "a/b.epub"), "x/y.zip//a/b.epub");
    assert_eq!(
        split_member_key("x/y.zip//a/b.epub"),
        Some(("x/y.zip", "a/b.epub"))
    );
    assert_eq!(split_member_key("x/y.zip"), None);
    assert_eq!(split_member_key("//a.epub"), None);
}

#[test]
fn lists_epub_and_pdf_in_zip_and_ignores_the_rest() -> Result<()> {
    let dir = TempDir::new("arch-list")?;
    let e2 = tiny_epub("Two");
    let e10 = tiny_epub("Ten");
    let bytes = zip(
        &[
            ("vol10.epub", &e10),
            ("vol2.epub", &e2),
            ("docs/manual.PDF", PDF),
            ("001.jpg", &jpeg(8, 8, 1)),
            ("../evil.epub", &e2),
            ("__MACOSX/._vol2.epub", b"junk"),
            ("notes.txt", b"hi"),
        ],
        true,
    );
    std::fs::write(dir.path().join("pack.zip"), &bytes)?;
    let st = LocalStorage::new(dir.path());
    let m = list_members(&st, "pack.zip", MemberLimits::default())?;
    let names: Vec<&str> = m.iter().map(|m| m.name.as_str()).collect();
    // 自然順（同じ階層ではファイルがフォルダより先）
    assert_eq!(names, vec!["vol2.epub", "vol10.epub", "docs/manual.PDF"]);
    assert_eq!(m[2].format, BookFormat::Pdf);
    assert_eq!(m[0].size, e2.len() as u64);
    // 本にする項目の数の上限
    let few = MemberLimits {
        max_members: 1,
        ..MemberLimits::default()
    };
    assert_eq!(list_members(&st, "pack.zip", few)?.len(), 1);
    // 書庫でないもの
    std::fs::write(dir.path().join("x.pdf"), PDF)?;
    assert!(matches!(
        list_members(&st, "x.pdf", MemberLimits::default()),
        Err(Error::Unsupported(_))
    ));
    Ok(())
}

#[test]
fn small_members_open_in_memory_and_large_ones_spill_to_the_cache() -> Result<()> {
    let dir = TempDir::new("arch-open")?;
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books)?;
    let e = tiny_epub("In Zip");
    std::fs::write(books.join("pack.cbz"), zip(&[("a/In Zip.epub", &e)], true))?;
    let st = LocalStorage::new(&books);
    // メモリ（一時領域なし）
    let x = open_member(
        &st,
        "pack.cbz",
        "a/In Zip.epub",
        MemberLimits::default(),
        None,
    )?;
    assert!(x.file().is_none());
    let (ms, rel) = x.storage()?;
    assert_eq!(rel, "In Zip.epub");
    assert_eq!(ms.read_all(&rel, 1 << 20)?, e);
    assert_eq!(ms.read_range(&rel, 2, 3)?, e[2..5].to_vec());
    assert_eq!(ms.list("")?.len(), 1);
    assert!(ms.read_all("other.epub", 100).is_err());
    let book = Epub::open(ms, &rel, EpubLimits::default())?;
    assert_eq!(book.metadata().title.as_deref(), Some("In Zip"));
    // 大きい本（ここでは上限を小さくして）は一時領域へ。2 回目は同じファイルを使い回す
    let cache = ExtractCache::new(dir.path().join("cache"), 1 << 30);
    let tiny = MemberLimits {
        in_memory_bytes: 16,
        ..MemberLimits::default()
    };
    let f1 = open_member(&st, "pack.cbz", "a/In Zip.epub", tiny, Some(&cache))?;
    let p1 = f1.file().expect("file").to_path_buf();
    assert!(p1.starts_with(cache.dir()));
    assert_eq!(std::fs::read(&p1)?, e);
    let name = p1.file_name().unwrap().to_str().unwrap().to_string();
    assert!(
        name.ends_with(".epub") && !name.contains("In Zip"),
        "{name}"
    );
    let ino1 = std::fs::metadata(&p1)?.modified()?;
    std::thread::sleep(std::time::Duration::from_millis(20));
    let f2 = open_member(&st, "pack.cbz", "a/In Zip.epub", tiny, Some(&cache))?;
    assert_eq!(f2.file(), Some(p1.as_path()));
    assert!(std::fs::metadata(&p1)?.modified()? >= ino1);
    let (fs, frel) = f2.storage()?;
    assert_eq!(
        Epub::open(fs, &frel, EpubLimits::default())?
            .metadata()
            .title
            .as_deref(),
        Some("In Zip")
    );
    // 本のフォルダには何も増えない（PLAN §4.1）
    let in_books: Vec<_> = std::fs::read_dir(&books)?.collect();
    assert_eq!(in_books.len(), 1);
    // 無い項目
    assert!(matches!(
        open_member(&st, "pack.cbz", "nope.epub", tiny, Some(&cache)),
        Err(Error::NotFound(_))
    ));
    Ok(())
}

#[test]
fn zip_bombs_are_bounded() -> Result<()> {
    let dir = TempDir::new("arch-bomb")?;
    let zeros = vec![0u8; 10 * 1024 * 1024];
    std::fs::write(
        dir.path().join("bomb.zip"),
        zip(&[("big.pdf", &zeros)], true),
    )?;
    let st = LocalStorage::new(dir.path());
    let small = MemberLimits {
        max_member_bytes: 1024 * 1024,
        ..MemberLimits::default()
    };
    // 申告の大きさで一覧から外す
    assert!(list_members(&st, "bomb.zip", small)?.is_empty());
    assert!(matches!(
        read_member(&st, "bomb.zip", "big.pdf", 1024 * 1024),
        Err(Error::Limit(_))
    ));
    // 申告の大きさを 100 バイトに書き換えても、上限を超えて展開しない（メモリにも一時領域にも）
    let mut lying = zip(&[("big.pdf", &zeros)], true);
    patch_sizes(&mut lying, 100);
    std::fs::write(dir.path().join("lying.zip"), &lying)?;
    if let Ok(data) = read_member(&st, "lying.zip", "big.pdf", 1024 * 1024) {
        assert!(data.len() <= 1024 * 1024);
    }
    let cache = ExtractCache::new(dir.path().join("cache"), 1 << 30);
    let m = Member {
        name: "big.pdf".into(),
        size: 100,
        format: BookFormat::Pdf,
    };
    if let Ok(p) = cache.get_or_extract(&st, "lying.zip", &m, small) {
        assert!(std::fs::metadata(p)?.len() <= 1024 * 1024);
    }
    // 書きかけの一時ファイルは残さない
    let left: Vec<_> = std::fs::read_dir(cache.dir())
        .map(|r| r.filter_map(|e| e.ok()).collect())
        .unwrap_or_default();
    assert!(
        left.iter()
            .all(|e| !e.file_name().to_string_lossy().starts_with(".tmp-"))
    );
    Ok(())
}

/// 中央ディレクトリと局所ヘッダーの「展開後の大きさ」を書き換える（book.rs の試験と同じ）。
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
fn rar_members_are_listed_read_and_extracted_by_path() -> Result<()> {
    let (st, rel) = LocalStorage::for_path(&fixture_rar())?;
    let m = list_members(&st, &rel, MemberLimits::default())?;
    let names: Vec<&str> = m.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, vec!["book.epub", "sub/doc.pdf"]);
    let data = read_member(&st, &rel, "book.epub", 1 << 20)?;
    assert_eq!(data.len() as u64, m[0].size);
    let e = Epub::open(
        Arc::new(MemStorage::new("book.epub", Arc::new(data))),
        "book.epub",
        EpubLimits::default(),
    )?;
    assert_eq!(e.metadata().title.as_deref(), Some("Rar Member"));
    let pdf = read_member(&st, &rel, "sub/doc.pdf", 1 << 20)?;
    assert!(pdf.starts_with(b"%PDF-"));
    // 一時領域へ（unRAR の extract_to）
    let dir = TempDir::new("arch-rar")?;
    let cache = ExtractCache::new(dir.path(), 1 << 30);
    let tiny = MemberLimits {
        in_memory_bytes: 1,
        ..MemberLimits::default()
    };
    let x = open_member(&st, &rel, "sub/doc.pdf", tiny, Some(&cache))?;
    assert_eq!(std::fs::read(x.file().expect("file"))?, pdf);
    // 上限より大きい項目は読まない
    assert!(matches!(
        read_member(&st, &rel, "book.epub", 10),
        Err(Error::Limit(_))
    ));
    // rar はパスでしか開けない: 実体のパスの無い保管場所では断る
    let bytes = std::fs::read(fixture_rar())?;
    let mem = MemStorage::new("m.rar", Arc::new(bytes));
    assert!(matches!(
        list_members(&mem, "m.rar", MemberLimits::default()),
        Err(Error::Unsupported(_))
    ));
    Ok(())
}

#[test]
fn cache_prunes_oldest_first_and_keeps_the_current_file() -> Result<()> {
    let dir = TempDir::new("arch-prune")?;
    let cache = ExtractCache::new(dir.path(), 2500);
    std::fs::create_dir_all(cache.dir())?;
    let old = SystemTime::now() - std::time::Duration::from_secs(100);
    for (i, name) in ["a.epub", "b.pdf", "c.epub"].iter().enumerate() {
        let p = cache.dir().join(name);
        std::fs::write(&p, vec![0u8; 1000])?;
        let f = std::fs::OpenOptions::new().append(true).open(&p)?;
        f.set_modified(old + std::time::Duration::from_secs(i as u64 * 10))?;
    }
    assert_eq!(cache.total_bytes(), 3000);
    // 上限 2500 の 9 割（2250）まで。一番古い a は keep なので残し、次に古い b を消す
    let keep = cache.dir().join("a.epub");
    assert_eq!(cache.prune(&[keep.as_path()])?, 1);
    assert!(keep.exists());
    assert!(!cache.dir().join("b.pdf").exists());
    assert!(cache.dir().join("c.epub").exists());
    assert_eq!(cache.total_bytes(), 2000);
    assert_eq!(cache.prune(&[])?, 0);
    Ok(())
}

#[test]
fn cache_dir_follows_the_data_dir() {
    let scratch = Path::new("/tmp/tv-scratch-data");
    assert_eq!(
        ExtractCache::for_data_dir(scratch).dir(),
        scratch.join("cache/extracted")
    );
    if let (Some(d), Some(c)) = (crate::library::default_data_dir(), default_cache_dir()) {
        assert_eq!(ExtractCache::for_data_dir(&d).dir(), c.join("extracted"));
    }
}

#[test]
fn a_zip_whose_first_entry_is_a_stored_epub_is_not_an_epub() -> Result<()> {
    // 無圧縮の EPUB を最初に入れた zip は、先頭の 128 バイトに「mimetypeapplication/epub+zip」が現れる
    let dir = TempDir::new("arch-detect")?;
    let e = tiny_epub("First");
    let outer = zip(&[("a/first.epub", &e), ("b.txt", b"x")], false);
    assert!(
        outer[..128]
            .windows(28)
            .any(|w| w == b"mimetypeapplication/epub+zip")
    );
    std::fs::write(dir.path().join("outer.zip"), &outer)?;
    std::fs::write(dir.path().join("inner.epub"), &e)?;
    let st = LocalStorage::new(dir.path());
    assert_eq!(
        crate::inspect::detect_format(&st, "outer.zip")?,
        Some(BookFormat::Zip)
    );
    assert_eq!(
        crate::inspect::detect_format(&st, "inner.epub")?,
        Some(BookFormat::Epub)
    );
    assert_eq!(
        list_members(&st, "outer.zip", MemberLimits::default())?.len(),
        1
    );
    Ok(())
}

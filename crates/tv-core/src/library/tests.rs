//! ライブラリの単体テスト。素材（EPUB・zip・画像のフォルダ・展開済みの EPUB・壊れた本）はテストの中で作る。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Cursor, Write};
use std::sync::atomic::AtomicBool;

use super::*;
use crate::cover::{CoverCache, CoverState};
use crate::device::load_or_create;
use crate::record::{PageLayout, ReadingDirection};
use crate::testutil::{TempDir, jpeg, png, zip};

/// 表紙つきの小さな EPUB 3。
pub(crate) fn epub(title: &str, author: &str) -> Vec<u8> {
    let opf = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">urn:uuid:{title}</dc:identifier><dc:title>{title}</dc:title>
<dc:creator>{author}</dc:creator><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/>
<item id="cover" href="cover.png" media-type="image/png" properties="cover-image"/>
</manifest>
<spine><itemref idref="c1"/></spine>
</package>"##
    );
    let nav = r##"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="toc"><ol><li><a href="c1.xhtml">一</a></li></ol></nav></body></html>"##;
    let c1 = r##"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><p>本文</p></body></html>"##;
    let cover = png(300, 450, |x, y| [(x % 256) as u8, (y % 256) as u8, 80, 255]);
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    w.start_file("mimetype", stored).unwrap();
    w.write_all(b"application/epub+zip").unwrap();
    for (name, data) in [
        (
            "META-INF/container.xml",
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.to_vec(),
        ),
        ("OEBPS/content.opf", opf.into_bytes()),
        ("OEBPS/nav.xhtml", nav.as_bytes().to_vec()),
        ("OEBPS/c1.xhtml", c1.as_bytes().to_vec()),
        ("OEBPS/cover.png", cover),
    ] {
        w.start_file(name, stored).unwrap();
        w.write_all(&data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn cbz(seed: u8, pages: usize) -> Vec<u8> {
    let imgs: Vec<(String, Vec<u8>)> = (0..pages)
        .map(|i| {
            (
                format!("{:03}.jpg", i + 1),
                jpeg(64, 96, seed.wrapping_add(i as u8)),
            )
        })
        .collect();
    let refs: Vec<(&str, &[u8])> = imgs
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    zip(&refs, false)
}

/// 本のフォルダ（EPUB 2 冊・cbz・画像のフォルダ・展開済みの EPUB・PDF もどき・壊れた zip・本でないもの）。
fn make_books(root: &Path) {
    std::fs::create_dir_all(root.join("漫画/巻1")).unwrap();
    std::fs::create_dir_all(root.join("小説")).unwrap();
    std::fs::create_dir_all(root.join(".teraviewer/sync")).unwrap();
    std::fs::create_dir_all(root.join("@eaDir/x")).unwrap();
    std::fs::write(
        root.join("小説/第2巻.epub"),
        epub("吾輩は猫である 2", "夏目漱石"),
    )
    .unwrap();
    std::fs::write(
        root.join("小説/第10巻.epub"),
        epub("吾輩は猫である 10", "夏目漱石"),
    )
    .unwrap();
    std::fs::write(root.join("漫画/a.cbz"), cbz(1, 3)).unwrap();
    std::fs::write(root.join("漫画/巻1/001.jpg"), jpeg(64, 96, 9)).unwrap();
    std::fs::write(root.join("漫画/巻1/002.jpg"), jpeg(64, 96, 8)).unwrap();
    std::fs::write(root.join("broken.cbz"), b"PK\x03\x04garbage").unwrap();
    std::fs::write(root.join("doc.pdf"), b"%PDF-1.7\n% not really\n").unwrap();
    std::fs::write(root.join("memo.txt"), b"not a book").unwrap();
    std::fs::write(root.join("@eaDir/x/y.cbz"), cbz(2, 1)).unwrap();
    std::fs::write(root.join(".teraviewer/sync/x.json"), b"{}").unwrap();
    // 展開済みの EPUB
    let ex = root.join("展開");
    std::fs::create_dir_all(ex.join("META-INF")).unwrap();
    std::fs::create_dir_all(ex.join("OEBPS")).unwrap();
    let mut a = zip::ZipArchive::new(Cursor::new(epub("展開した本", "著者"))).unwrap();
    for i in 0..a.len() {
        let mut f = a.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut buf).unwrap();
        std::fs::write(ex.join(name), buf).unwrap();
    }
}

fn scan(lib: &Library) -> ScanReport {
    lib.scan(
        &ScanOptions::default(),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap()
}

fn titles(lib: &Library, q: &BookQuery) -> Vec<String> {
    lib.books(q).unwrap().into_iter().map(|b| b.title).collect()
}

#[test]
fn schema_is_versioned_and_migrations_apply_in_order() -> Result<()> {
    let dir = TempDir::new("lib-schema")?;
    let lib = Library::open(dir.path())?;
    assert_eq!(lib.schema_version()?, MIGRATIONS.len() as u32);
    drop(lib);
    // 開き直しても移行は当て直さない
    assert_eq!(
        Library::open(dir.path())?.schema_version()?,
        MIGRATIONS.len() as u32
    );

    // 版を上げる移行の仕組み（仮の移行で確かめる）
    let mut conn = Connection::open(dir.path().join("t.sqlite3"))?;
    assert_eq!(migrate(&mut conn, &["CREATE TABLE a (x)"])?, 1);
    assert_eq!(
        migrate(
            &mut conn,
            &["CREATE TABLE a (x)", "ALTER TABLE a ADD COLUMN y"]
        )?,
        2
    );
    conn.execute("INSERT INTO a (x, y) VALUES (1, 2)", [])?;
    // 失敗した移行は版を上げない（取り消される）
    assert!(migrate(&mut conn, &["", "", "CREATE TABLE b (; broken"]).is_err());
    let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    assert_eq!(v, 2);
    // このアプリより新しい版は開かない
    conn.pragma_update(None, "user_version", 99)?;
    assert!(matches!(
        migrate(&mut conn, MIGRATIONS),
        Err(Error::Unsupported(_))
    ));
    let main = Connection::open(dir.path().join(DB_FILE))?;
    main.pragma_update(None, "user_version", 5)?;
    drop(main);
    assert!(matches!(
        Library::open(dir.path()),
        Err(Error::Unsupported(_))
    ));
    Ok(())
}

#[test]
fn scan_finds_books_and_is_incremental() -> Result<()> {
    let dir = TempDir::new("lib-scan")?;
    let books = dir.path().join("books");
    make_books(&books);
    let lib = Library::open(&dir.path().join("data"))?;
    let f = lib.add_folder(&books)?;
    assert_eq!(lib.add_folder(&books)?.id, f.id, "同じフォルダは 1 つ");
    let mut phases = Vec::new();
    let r = lib.scan(&ScanOptions::default(), &AtomicBool::new(false), &mut |p| {
        phases.push(p.phase)
    })?;
    assert!(phases.contains(&ScanPhase::Listing) && phases.contains(&ScanPhase::Reading));
    // 第2巻・第10巻・a.cbz・巻1・broken.cbz・doc.pdf・展開
    assert_eq!((r.found, r.added, r.unchanged), (7, 7, 0), "{r:?}");
    assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
    assert!(r.errors[0].0.contains("broken"));
    let all = lib.books(&BookQuery::default())?;
    let by_rel: HashMap<&str, &BookEntry> = all.iter().map(|b| (b.rel_path.as_str(), b)).collect();
    assert_eq!(by_rel["小説/第2巻.epub"].title, "吾輩は猫である 2");
    assert_eq!(
        by_rel["小説/第2巻.epub"].authors.as_deref(),
        Some("夏目漱石")
    );
    assert_eq!(by_rel["小説/第2巻.epub"].format, BookFormat::Epub);
    assert_eq!(by_rel["漫画/a.cbz"].pages, Some(3));
    assert_eq!(by_rel["漫画/巻1"].format, BookFormat::Folder);
    assert_eq!(by_rel["漫画/巻1"].title, "巻1");
    assert_eq!(by_rel["展開"].format, BookFormat::Epub);
    assert_eq!(by_rel["展開"].title, "展開した本");
    assert_eq!(by_rel["doc.pdf"].title, "doc");
    assert!(by_rel["broken.cbz"].error.is_some());
    assert!(
        by_rel
            .keys()
            .all(|k| !k.contains("eaDir") && !k.contains(".teraviewer"))
    );

    // 2 回目: 何も読み直さない
    let r2 = scan(&lib);
    assert_eq!(
        (r2.found, r2.unchanged, r2.added, r2.updated),
        (7, 7, 0, 0),
        "{r2:?}"
    );

    // 書き換え（大きさが変わる）→ 読み直す。消した本は記録を残して「見つからない」
    std::fs::write(books.join("漫画/a.cbz"), cbz(5, 4))?;
    let gone = by_rel["小説/第10巻.epub"].book_id.clone();
    lib.set_position(
        &gone,
        Locator::Epub {
            cfi: "epubcfi(/6/2!/4/2/1:3)".into(),
            chapter: 0,
            chapter_progress: Some(0.5),
        },
        0.5,
        "aaaa",
    )?;
    std::fs::remove_file(books.join("小説/第10巻.epub"))?;
    let r3 = scan(&lib);
    assert_eq!((r3.updated, r3.missing, r3.unchanged), (1, 1, 5), "{r3:?}");
    let all = lib.books(&BookQuery::default())?;
    let missing: Vec<&str> = all
        .iter()
        .filter(|b| b.missing)
        .map(|b| b.rel_path.as_str())
        .collect();
    assert_eq!(missing, vec!["小説/第10巻.epub"]);
    assert_eq!(
        all.iter()
            .find(|b| b.rel_path == "漫画/a.cbz")
            .and_then(|b| b.pages),
        Some(4)
    );
    assert!(lib.position(&gone)?.is_some(), "記録は消さない");
    assert_eq!(
        lib.books(&BookQuery {
            hide_missing: true,
            ..BookQuery::default()
        })?
        .len(),
        6
    );

    // 動かした本: 見つからなかった行を新しいパスにつなぐ（加えた日と読書位置を保つ）
    let added_at = all.iter().find(|b| b.book_id == gone).map(|b| b.added_at);
    std::fs::write(
        books.join("猫10.epub"),
        epub("吾輩は猫である 10", "夏目漱石"),
    )?;
    let r4 = scan(&lib);
    assert_eq!((r4.moved, r4.added, r4.missing), (1, 0, 0), "{r4:?}");
    let moved = lib
        .books(&BookQuery::default())?
        .into_iter()
        .find(|b| b.book_id == gone)
        .unwrap();
    assert_eq!(moved.rel_path, "猫10.epub");
    assert!(!moved.missing);
    assert_eq!(Some(moved.added_at), added_at);
    assert_eq!(moved.progress, Some(0.5));

    // 中止: 途中で止め、「見つからない」の印は付けない
    std::fs::remove_file(books.join("doc.pdf"))?;
    let cancel = AtomicBool::new(false);
    let r5 = lib.scan(&ScanOptions::default(), &cancel, &mut |p| {
        if p.phase == ScanPhase::Reading {
            cancel.store(true, Ordering::Relaxed);
        }
    })?;
    assert!(r5.cancelled);
    assert_eq!(r5.missing, 0);
    assert!(
        lib.books(&BookQuery::default())?
            .iter()
            .all(|b| b.rel_path != "doc.pdf" || !b.missing)
    );

    // フォルダごと無くなった（外したディスク）: 全部「見つからない」、記録は残る
    std::fs::rename(&books, dir.path().join("away"))?;
    let r6 = scan(&lib);
    assert!(r6.missing >= 6, "{r6:?}");
    assert!(
        lib.books(&BookQuery {
            hide_missing: true,
            ..BookQuery::default()
        })?
        .is_empty()
    );
    std::fs::rename(dir.path().join("away"), &books)?;
    let r7 = scan(&lib);
    assert_eq!(r7.unchanged, 6, "{r7:?}");
    Ok(())
}

#[test]
fn names_are_compared_in_nfc() -> Result<()> {
    let dir = TempDir::new("lib-nfc")?;
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books)?;
    // NFD の名前（か＋濁点）
    std::fs::write(books.join("\u{304b}\u{3099}.cbz"), cbz(1, 1))?;
    let lib = Library::open(&dir.path().join("data"))?;
    lib.add_folder(&books)?;
    scan(&lib);
    let b = &lib.books(&BookQuery::default())?[0];
    assert_eq!(b.title, "\u{304c}", "表示名は NFC");
    let key: String = lib
        .conn
        .query_row("SELECT rel_key FROM books", [], |r| r.get(0))?;
    assert_eq!(key, "\u{304c}.cbz");
    assert!(
        lib.find_by_path(&books.join("\u{304b}\u{3099}.cbz"))?
            .is_some()
    );
    Ok(())
}

#[test]
fn quick_id_collision_is_resolved_with_full_hash() -> Result<()> {
    let dir = TempDir::new("lib-collide")?;
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books)?;
    // 先頭と末尾の 64 KiB と大きさが同じで、真ん中だけが違う 2 冊（PDF の形だけをしたもの。
    // PDF を読む仕組みを渡さないので中身は解釈しない）
    let body = |flip: usize| -> Vec<u8> {
        let mut v = b"%PDF-1.7\n".to_vec();
        v.extend((0..300_000u32).map(|i| (i % 251) as u8));
        v.extend_from_slice(b"\n%%EOF\n");
        v[flip] ^= 0xff;
        v
    };
    let (a, b) = (body(150_000), body(150_001));
    assert_eq!(a.len(), b.len());
    assert_eq!(bookid::quick_id_of_bytes(&a), bookid::quick_id_of_bytes(&b));
    std::fs::write(books.join("a.pdf"), &a)?;
    let lib = Library::open(&dir.path().join("data"))?;
    lib.add_folder(&books)?;
    scan(&lib);
    let qa = lib.books(&BookQuery::default())?[0].book_id.clone();
    assert!(!qa.is_full());
    lib.set_position(
        &qa,
        Locator::Page {
            page: 2,
            x: None,
            y: 0.0,
        },
        0.6,
        "aaaa",
    )?;

    std::fs::write(books.join("b.pdf"), &b)?;
    std::fs::write(books.join("a-copy.pdf"), &a)?;
    let r = scan(&lib);
    assert!(r.collisions >= 1, "{r:?}");
    let all = lib.books(&BookQuery::default())?;
    let id = |rel: &str| {
        all.iter()
            .find(|x| x.rel_path == rel)
            .map(|x| x.book_id.clone())
            .unwrap()
    };
    let (ia, ib, ic) = (id("a.pdf"), id("b.pdf"), id("a-copy.pdf"));
    assert!(ia.is_full() && ib.is_full());
    assert_ne!(ia, ib);
    assert_eq!(ia, ic, "同じ中身の複製は同じ ID");
    assert_eq!(ia, bookid::full_id_of_bytes(&a));
    // 速い ID に付いていた記録は、先にあった本の全体の ID へ移る
    assert!(lib.position(&qa)?.is_none());
    assert_eq!(lib.position(&ia)?.map(|p| p.progress), Some(0.6));
    // 次の走査では読み直さない
    let r2 = scan(&lib);
    assert_eq!(r2.unchanged, 3);
    Ok(())
}

#[test]
fn sorting_and_filtering() -> Result<()> {
    let dir = TempDir::new("lib-sort")?;
    let (b1, b2) = (dir.path().join("b1"), dir.path().join("b2"));
    std::fs::create_dir_all(&b1)?;
    std::fs::create_dir_all(&b2)?;
    std::fs::write(b1.join("x.epub"), epub("巻10", "Bさん"))?;
    std::fs::write(b1.join("y.epub"), epub("巻2", "Aさん"))?;
    std::fs::write(b2.join("z.epub"), epub("Ｃｏｍｉｃ", "Cさん"))?;
    std::fs::write(b2.join("w.cbz"), cbz(3, 1))?;
    let lib = Library::open(&dir.path().join("data"))?;
    let f1 = lib.add_folder(&b1)?;
    lib.add_folder(&b2)?;
    scan(&lib);
    assert_eq!(
        titles(&lib, &BookQuery::default()),
        ["Ｃｏｍｉｃ", "w", "巻2", "巻10"]
    );
    let by_author = BookQuery {
        sort: BookSort::Author,
        ..BookQuery::default()
    };
    assert_eq!(titles(&lib, &by_author), ["巻2", "巻10", "Ｃｏｍｉｃ", "w"]);
    let f1_only = BookQuery {
        folder: Some(f1.id),
        reverse: true,
        ..BookQuery::default()
    };
    assert_eq!(titles(&lib, &f1_only), ["巻10", "巻2"]);
    let text = BookQuery {
        text: Some("comic".into()),
        ..BookQuery::default()
    };
    assert_eq!(titles(&lib, &text), ["Ｃｏｍｉｃ"]);
    let a = BookQuery {
        text: Some("ａさん".into()),
        ..BookQuery::default()
    };
    assert_eq!(titles(&lib, &a), ["巻2"]);
    // 最近開いた順（開いていない本は後ろ）
    let all = lib.books(&BookQuery::default())?;
    let id = |t: &str| all.iter().find(|b| b.title == t).unwrap().book_id.clone();
    lib.mark_opened(&id("巻10"), 100)?;
    lib.mark_opened(&id("w"), 200)?;
    let recent = BookQuery {
        sort: BookSort::Opened,
        limit: Some(3),
        ..BookQuery::default()
    };
    assert_eq!(titles(&lib, &recent), ["w", "巻10", "Ｃｏｍｉｃ"]);
    let added = BookQuery {
        sort: BookSort::Added,
        ..BookQuery::default()
    };
    assert_eq!(lib.books(&added)?.len(), 4);
    Ok(())
}

#[test]
fn positions_settings_and_highlights() -> Result<()> {
    let dir = TempDir::new("lib-records")?;
    let lib = Library::open(dir.path())?;
    let id = bookid::quick_id_of_bytes(b"book");
    assert!(lib.position(&id)?.is_none());
    let p1 = lib.set_position(
        &id,
        Locator::Page {
            page: 3,
            x: None,
            y: 0.25,
        },
        0.1,
        "aaaa",
    )?;
    let p2 = lib.set_position(
        &id,
        Locator::Page {
            page: 4,
            x: Some(0.5),
            y: 0.0,
        },
        0.2,
        "aaaa",
    )?;
    assert!(p2.updated_at > p1.updated_at, "時刻は必ず進む");
    assert_eq!(lib.position(&id)?, Some(p2));
    assert!(
        lib.set_position(
            &id,
            Locator::Page {
                page: 1,
                x: None,
                y: 2.0
            },
            0.1,
            "aaaa"
        )
        .is_err()
    );
    assert!(
        lib.set_position(
            &id,
            Locator::Epub {
                cfi: "epubcfi(bad".into(),
                chapter: 0,
                chapter_progress: None
            },
            0.1,
            "aaaa"
        )
        .is_err()
    );

    let s = lib.set_settings(
        &id,
        &BookSettings {
            layout: Some(PageLayout::Spread),
            direction: Some(ReadingDirection::Rtl),
            crop: Some(true),
            ..BookSettings::default()
        },
        "aaaa",
    )?;
    assert_eq!(lib.settings(&id)?, Some(s.clone()));
    assert_eq!(s.device, "aaaa");

    let h = lib.add_highlight(
        &id,
        HighlightAnchor::Epub {
            cfi: "epubcfi(/6/2!/4/2,/1:0,/1:5)".into(),
        },
        "yellow",
        Some("メモ"),
        Some("本文の一部"),
        "aaaa",
    )?;
    assert_eq!(h.id.len(), 32);
    let h2 = lib.update_highlight(&id, &h.id, Some("blue"), Some(""), "aaaa")?;
    assert_eq!((h2.color.as_str(), h2.note.as_deref()), ("blue", None));
    assert!(h2.updated_at > h.updated_at);
    assert!(
        lib.update_highlight(&id, &h.id, Some("nope"), None, "aaaa")
            .is_err()
    );
    let d = lib.delete_highlight(&id, &h.id, "aaaa")?;
    assert!(d.deleted && d.text.is_none());
    assert!(lib.highlights(&id, false)?.is_empty());
    assert_eq!(lib.highlights(&id, true)?.len(), 1, "削除の印は残る");
    assert!(
        lib.update_highlight(&id, &h.id, Some("blue"), None, "aaaa")
            .is_err()
    );
    Ok(())
}

#[test]
fn two_devices_sync_through_the_book_folder() -> Result<()> {
    let dir = TempDir::new("lib-sync")?;
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books)?;
    std::fs::write(books.join("猫.epub"), epub("猫", "漱石"))?;
    std::fs::write(books.join("漫画.cbz"), cbz(4, 2))?;
    let before: Vec<String> = std::fs::read_dir(&books)?
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();

    let (da, db) = (dir.path().join("dev-a"), dir.path().join("dev-b"));
    let (a, b) = (Library::open(&da)?, Library::open(&db)?);
    let (dev_a, dev_b) = (
        load_or_create(&da, Some("A"))?,
        load_or_create(&db, Some("B"))?,
    );
    for l in [&a, &b] {
        l.add_folder(&books)?;
        scan(l);
    }
    let all = a.books(&BookQuery::default())?;
    let cat = all
        .iter()
        .find(|x| x.title == "猫")
        .unwrap()
        .book_id
        .clone();
    let manga = all
        .iter()
        .find(|x| x.title == "漫画")
        .unwrap()
        .book_id
        .clone();

    // A で読み、ハイライトを付けて同期
    a.set_position(
        &cat,
        Locator::Epub {
            cfi: "epubcfi(/6/2!/4/2/1:10)".into(),
            chapter: 0,
            chapter_progress: Some(0.3),
        },
        0.3,
        &dev_a.id,
    )?;
    let h = a.add_highlight(
        &cat,
        HighlightAnchor::Epub {
            cfi: "epubcfi(/6/2!/4/2,/1:0,/1:2)".into(),
        },
        "yellow",
        None,
        Some("本文"),
        &dev_a.id,
    )?;
    // 予行: 何も書かない
    let dry = a.sync_folder(&books, &dev_a, true)?;
    assert!(dry.own_file_written);
    assert!(!sync::sync_dir(&books).exists());
    let ra = a.sync_folder(&books, &dev_a, false)?;
    assert!(ra.own_file_written && ra.changes.is_empty());
    assert_eq!(ra.books_in_file, 1);
    // 変わらなければ書き直さない
    assert!(!a.sync_folder(&books, &dev_a, false)?.own_file_written);

    // B で同期すると A の記録が入る
    let rb = b.sync_folder(&books, &dev_b, false)?;
    assert_eq!(rb.changes.len(), 2, "{:?}", rb.changes);
    assert_eq!(b.position(&cat)?.map(|p| p.device), Some(dev_a.id.clone()));
    assert_eq!(b.highlights(&cat, false)?.len(), 1);

    // 同時の更新: A は色を変え、B は消す（B が後）。漫画は B だけが読む
    a.update_highlight(&cat, &h.id, Some("green"), None, &dev_a.id)?;
    std::thread::sleep(std::time::Duration::from_millis(3));
    b.delete_highlight(&cat, &h.id, &dev_b.id)?;
    b.set_position(
        &manga,
        Locator::Page {
            page: 1,
            x: None,
            y: 0.5,
        },
        0.75,
        &dev_b.id,
    )?;
    b.sync_folder(&books, &dev_b, false)?;
    let ra2 = a.sync_folder(&books, &dev_a, false)?;
    assert!(
        ra2.changes
            .iter()
            .any(|c| matches!(c, Change::HighlightDeleted { .. }))
    );
    assert!(a.highlights(&cat, false)?.is_empty(), "後の削除が勝つ");
    assert_eq!(a.position(&manga)?.map(|p| p.progress), Some(0.75));
    // 両方の端末の記録が同じになる
    b.sync_folder(&books, &dev_b, false)?;
    let ids: BTreeSet<BookId> = [cat.clone(), manga.clone()].into();
    let (xa, xb) = (a.records(&ids)?, b.records(&ids)?);
    for id in &ids {
        assert!(xa[id].same_content(&xb[id]));
    }
    // 本のフォルダに増えたのは .teraviewer/sync/<端末 ID>.json だけ
    let mut after: Vec<String> = std::fs::read_dir(&books)?
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    after.retain(|n| !before.contains(n));
    assert_eq!(after, vec![".teraviewer".to_string()]);
    let mut files: Vec<String> = std::fs::read_dir(sync::sync_dir(&books))?
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    let mut want = vec![format!("{}.json", dev_a.id), format!("{}.json", dev_b.id)];
    want.sort();
    assert_eq!(files, want);
    // ライブラリに無いフォルダでは同期しない
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere)?;
    assert!(a.sync_folder(&elsewhere, &dev_a, false).is_err());
    Ok(())
}

#[test]
fn covers_from_scanned_books() -> Result<()> {
    let dir = TempDir::new("lib-cover")?;
    let books = dir.path().join("books");
    make_books(&books);
    let lib = Library::open(&dir.path().join("data"))?;
    lib.add_folder(&books)?;
    scan(&lib);
    let cache = CoverCache::new(lib.covers_dir(), crate::cover::DEFAULT_MAX_BYTES)?;
    let mut made = HashMap::new();
    for b in lib.books(&BookQuery::default())? {
        let (s, rel) = LocalStorage::for_path(&b.path)?;
        let s: Arc<dyn Storage> = Arc::new(s);
        let st = cache.get_or_create(&b.book_id, || {
            inspect::cover_image(s, &rel, b.format, crate::cover::COVER_SIZE, None)
        })?;
        made.insert(b.rel_path.clone(), st);
    }
    for rel in ["小説/第2巻.epub", "漫画/a.cbz", "漫画/巻1", "展開"] {
        assert!(
            matches!(made[rel], CoverState::Cached(_)),
            "{rel}: {:?}",
            made[rel]
        );
    }
    for rel in ["broken.cbz", "doc.pdf"] {
        assert_eq!(made[rel], CoverState::NoCover, "{rel}");
    }
    Ok(())
}

#[test]
fn entries_by_row_and_book_id_and_cover_peek() -> Result<()> {
    let dir = TempDir::new("lib-entry")?;
    let books = dir.path().join("books");
    make_books(&books);
    let lib = Library::open(&dir.path().join("data"))?;
    lib.add_folder(&books)?;
    scan(&lib);
    let all = lib.books(&BookQuery::default())?;
    assert_eq!(lib.book_count()?, all.len());
    let b = all.iter().find(|b| b.rel_path == "漫画/a.cbz").unwrap();
    assert_eq!(lib.entry_by_row(b.row)?.as_ref(), Some(b));
    assert_eq!(lib.entry_by_book_id(&b.book_id)?.as_ref(), Some(b));
    assert_eq!(lib.entry_by_row(-1)?, None);
    let unknown = BookId::parse("q1-00000000000000000000000000000000")?;
    assert_eq!(lib.entry_by_book_id(&unknown)?, None);

    // peek は状態を見るだけで、最後に使った時刻（更新時刻）を変えない
    let cache = CoverCache::new(lib.covers_dir(), crate::cover::DEFAULT_MAX_BYTES)?;
    assert_eq!(cache.peek(&b.book_id), None);
    let (s, rel) = LocalStorage::for_path(&b.path)?;
    let s: Arc<dyn Storage> = Arc::new(s);
    let st = cache.get_or_create(&b.book_id, || {
        inspect::cover_image(s, &rel, b.format, crate::cover::COVER_SIZE, None)
    })?;
    let CoverState::Cached(p) = st else {
        panic!("表紙が作れない")
    };
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    std::fs::File::options()
        .append(true)
        .open(&p)?
        .set_modified(old)?;
    assert_eq!(cache.peek(&b.book_id), Some(CoverState::Cached(p.clone())));
    assert_eq!(std::fs::metadata(&p)?.modified()?, old);
    let broken = all.iter().find(|b| b.rel_path == "broken.cbz").unwrap();
    cache.get_or_create(&broken.book_id, || Ok(None))?;
    assert_eq!(cache.peek(&broken.book_id), Some(CoverState::NoCover));
    Ok(())
}

/// 書庫の中の EPUB・PDF（S8b。R-060）: 画像の無い書庫は中の本だけ、画像のある書庫は書庫と中の本の両方を本にする。
/// 書籍 ID は外にある同じ EPUB と同じ。差分の走査・項目が消えたとき・前の版のデータベースからの移行。
#[test]
fn books_inside_archives_are_listed_with_the_same_ids() -> Result<()> {
    let dir = TempDir::new("lib-members")?;
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books)?;
    let e1 = epub("書庫の本 1", "著者A");
    let e2 = epub("書庫の本 2", "著者B");
    std::fs::write(
        books.join("only-epubs.zip"),
        zip(&[("vol1.epub", &e1), ("sub/vol2.epub", &e2)], true),
    )?;
    let img = jpeg(64, 96, 3);
    std::fs::write(
        books.join("mixed.cbz"),
        zip(&[("001.jpg", &img), ("extra/bonus.epub", &e1)], false),
    )?;
    std::fs::write(books.join("same.epub"), &e1)?;
    let data = dir.path().join("data");
    let lib = Library::open(&data)?;
    lib.add_folder(&books)?;
    let cache = ExtractCache::for_data_dir(&data);
    let opts = ScanOptions {
        extract: Some(&cache),
        ..ScanOptions::default()
    };
    let r = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    // vol1・vol2・mixed.cbz・bonus・same.epub（画像の無い only-epubs.zip そのものは本にしない）
    assert_eq!((r.found, r.added), (5, 5), "{r:?}");
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let all = lib.books(&BookQuery::default())?;
    let by_rel: HashMap<&str, &BookEntry> = all.iter().map(|b| (b.rel_path.as_str(), b)).collect();
    assert!(!by_rel.contains_key("only-epubs.zip"));
    let v1 = by_rel["only-epubs.zip//vol1.epub"];
    assert_eq!(v1.title, "書庫の本 1");
    assert_eq!(v1.format, BookFormat::Epub);
    assert_eq!(v1.member.as_deref(), Some("vol1.epub"));
    assert_eq!(
        v1.path,
        std::fs::canonicalize(&books)?.join("only-epubs.zip")
    );
    assert_eq!(v1.size, e1.len() as u64);
    assert_eq!(by_rel["only-epubs.zip//sub/vol2.epub"].title, "書庫の本 2");
    assert_eq!(by_rel["mixed.cbz"].format, BookFormat::Zip);
    assert_eq!(by_rel["mixed.cbz"].pages, Some(1));
    assert_eq!(by_rel["mixed.cbz"].member, None);
    // 中身が同じ EPUB は、外にあっても書庫の中にあっても同じ書籍 ID（読書位置を共有する）
    assert_eq!(v1.book_id, by_rel["same.epub"].book_id);
    assert_eq!(by_rel["mixed.cbz//extra/bonus.epub"].book_id, v1.book_id);
    // 小さい本はメモリで読み、一時領域には書かない。本のフォルダには何も増えない（PLAN §4.1）
    assert_eq!(cache.total_bytes(), 0);
    assert_eq!(std::fs::read_dir(&books)?.count(), 3);
    // 変わらなければ読み直さない
    let r = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    assert_eq!(
        (r.found, r.added, r.updated, r.unchanged, r.missing),
        (5, 0, 0, 5, 0),
        "{r:?}"
    );
    // 書庫を作り直して vol2 を外すと、vol2 は「見つからない」、vol1 は同じ行のまま
    let row1 = v1.row;
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(
        books.join("only-epubs.zip"),
        zip(&[("vol1.epub", &e1)], true),
    )?;
    let r = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    assert_eq!((r.updated, r.missing), (1, 1), "{r:?}");
    let all = lib.books(&BookQuery::default())?;
    let by_rel: HashMap<&str, &BookEntry> = all.iter().map(|b| (b.rel_path.as_str(), b)).collect();
    assert_eq!(by_rel["only-epubs.zip//vol1.epub"].row, row1);
    assert!(by_rel["only-epubs.zip//sub/vol2.epub"].missing);
    // 大きい本（ここでは上限を小さくして）は一時領域に取り出して読む
    let small = ScanOptions {
        extract: Some(&cache),
        members: MemberLimits {
            in_memory_bytes: 64,
            ..MemberLimits::default()
        },
        ..ScanOptions::default()
    };
    std::fs::write(books.join("big.zip"), zip(&[("big.epub", &e2)], true))?;
    let r = lib.scan(&small, &AtomicBool::new(false), &mut |_| {})?;
    assert_eq!(r.added, 1, "{r:?}");
    assert!(cache.total_bytes() >= e2.len() as u64);
    assert!(cache.dir().starts_with(&data));
    Ok(())
}

/// 前の版（v0.11）で読んだ zip・rar は、移行で 1 回だけ読み直し、中の EPUB を見つける。
#[test]
fn migration_rereads_archives_once() -> Result<()> {
    let dir = TempDir::new("lib-members-mig")?;
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books)?;
    let e1 = epub("移行の本", "著者");
    std::fs::write(books.join("pack.zip"), zip(&[("a.epub", &e1)], true))?;
    let data = dir.path().join("data");
    {
        // 版 1 のデータベースで、書庫を「画像の無い壊れた本」として持っていた状態を作る
        std::fs::create_dir_all(&data)?;
        let mut conn = Connection::open(data.join(DB_FILE))?;
        migrate(&mut conn, &MIGRATIONS[..1])?;
        conn.execute(
            "INSERT INTO folders (path, added_at) VALUES (?1, 1)",
            params![std::fs::canonicalize(&books)?.to_str().unwrap()],
        )?;
        let mtime = system_time_ms(std::fs::metadata(books.join("pack.zip"))?.modified()?);
        let size = std::fs::metadata(books.join("pack.zip"))?.len() as i64;
        conn.execute(
            "INSERT INTO books (folder_id, rel_path, rel_key, book_id, quick_id, kind, title, size, mtime, added_at, error)
             VALUES (1, 'pack.zip', 'pack.zip', 'q1-00000000000000000000000000000000', 'q1-00000000000000000000000000000000', 'zip', 'pack', ?1, ?2, 1, '空')",
            params![size, mtime],
        )?;
    }
    let lib = Library::open(&data)?;
    assert_eq!(lib.schema_version()?, MIGRATIONS.len() as u32);
    let r = scan(&lib);
    assert_eq!((r.found, r.added), (1, 1), "{r:?}");
    let all = lib.books(&BookQuery::default())?;
    assert_eq!(all.len(), 1, "書庫の行は消え、中の本だけ: {all:?}");
    assert_eq!(all[0].rel_path, "pack.zip//a.epub");
    assert_eq!(all[0].title, "移行の本");
    let r = scan(&lib);
    assert_eq!((r.found, r.unchanged), (1, 1), "{r:?}");
    Ok(())
}
// ---------------------------------------------------------------------------
// S10: SMB のフォルダ（保管場所を通す走査・rar の取り出し・同期ファイル）と、中身が手元に無い本

/// SMB の共有の代わり（ローカルのフォルダを、実体のパスを持たない保管場所として見せる）。`offline` の名前は
/// 「手元に無い」として一覧に出し、中身を読もうとしたら失敗する（走査が読まないことを確かめるため）。
struct FakeSmb {
    inner: LocalStorage,
    url: String,
    offline: std::sync::Mutex<HashSet<String>>,
    reads: std::sync::atomic::AtomicUsize,
}

impl FakeSmb {
    fn is_offline(&self, path: &str) -> bool {
        self.offline.lock().unwrap().contains(path)
    }
}

impl Storage for FakeSmb {
    fn list(&self, dir: &str) -> Result<Vec<crate::storage::Entry>> {
        let mut v = self.inner.list(dir)?;
        for e in &mut v {
            let rel = if dir.is_empty() {
                e.name.clone()
            } else {
                format!("{dir}/{}", e.name)
            };
            e.offline = self.is_offline(&rel);
        }
        Ok(v)
    }
    fn metadata(&self, path: &str) -> Result<crate::storage::Metadata> {
        let mut m = self.inner.metadata(path)?;
        m.offline = self.is_offline(path);
        Ok(m)
    }
    fn open(&self, path: &str) -> Result<Box<dyn crate::storage::ReadSeek>> {
        if self.is_offline(path) {
            return Err(Error::Offline(path.into()));
        }
        self.reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.open(path)
    }
    fn location(&self, path: &str) -> String {
        crate::remote::join_url(&self.url, path)
    }
    fn write_app_file(&self, path: &str, data: &[u8]) -> Result<()> {
        let parts = crate::storage::check_app_path(path)?;
        let p = parts
            .iter()
            .fold(self.inner.root().to_path_buf(), |p, x| p.join(x));
        std::fs::create_dir_all(p.parent().unwrap())?;
        crate::fsutil::write_atomic(&p, data)
    }
}

struct FakeRemotes {
    map: HashMap<String, Arc<FakeSmb>>,
}

impl RemoteStorages for FakeRemotes {
    fn open_folder(&self, url: &str) -> Result<Arc<dyn Storage>> {
        self.map
            .get(url)
            .map(|s| Arc::clone(s) as Arc<dyn Storage>)
            .ok_or_else(|| Error::Network(format!("つながらない: {url}")))
    }
}

#[test]
fn remote_folders_are_scanned_through_the_storage() -> Result<()> {
    let dir = TempDir::new("lib-remote")?;
    let share = dir.path().join("share");
    std::fs::create_dir_all(share.join("sub"))?;
    std::fs::write(share.join("sub/本.epub"), epub("SMB の本", "著者"))?;
    std::fs::write(share.join("comic.cbz"), cbz(9, 3))?;
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample.rar"),
        share.join("sample.cbr"),
    )?;
    std::fs::write(share.join("cloud-x.epub"), epub("まだ無い本", "著者"))?;
    let url = "smb://user@nas/share/books";
    let fake = Arc::new(FakeSmb {
        inner: LocalStorage::new(&share),
        url: url.into(),
        offline: std::sync::Mutex::new(HashSet::from(["cloud-x.epub".to_string()])),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let remotes = FakeRemotes {
        map: HashMap::from([(url.to_string(), Arc::clone(&fake))]),
    };
    let data = dir.path().join("data");
    let lib = Library::open(&data)?;
    // パスワードを含む URL は受け付けない
    assert!(lib.add_remote_folder("smb://user:pw@nas/share").is_err());
    assert!(lib.add_remote_folder("/not/smb").is_err());
    let f = lib.add_remote_folder(url)?;
    assert!(f.is_remote());
    let cache = ExtractCache::for_data_dir(&data);
    let opts = ScanOptions {
        extract: Some(&cache),
        remote: Some(&remotes),
        ..ScanOptions::default()
    };
    let r = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    assert_eq!((r.found, r.added, r.cloud), (4, 4, 1), "{r:?}");
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let all = lib.books(&BookQuery::default())?;
    let by_rel: HashMap<&str, &BookEntry> = all.iter().map(|b| (b.rel_path.as_str(), b)).collect();
    assert_eq!(by_rel["sub/本.epub"].title, "SMB の本");
    assert_eq!(
        by_rel["sub/本.epub"].path,
        PathBuf::from("smb://user@nas/share/books/sub/本.epub")
    );
    assert_eq!(by_rel["comic.cbz"].pages, Some(3));
    // rar は一時領域に丸ごと取り出して読んだ（S1 の見本は 2 ページ）
    let rar = by_rel["sample.cbr"];
    assert_eq!(rar.format, BookFormat::Rar);
    assert!(rar.pages.is_some_and(|p| p > 0), "{rar:?}");
    assert!(rar.error.is_none(), "{rar:?}");
    assert!(std::fs::read_dir(cache.dir())?.count() >= 1);
    // 手元に無い本は読まずに、仮の ID・ファイル名の題名・「In iCloud」の印で載る
    let c = by_rel["cloud-x.epub"];
    assert!(c.cloud && c.book_id.is_placeholder(), "{c:?}");
    assert_eq!((c.title.as_str(), c.format), ("cloud-x", BookFormat::Epub));
    assert!(c.authors.is_none() && c.pages.is_none());
    // 仮の ID には記録を付けない
    assert!(matches!(
        lib.set_position(&c.book_id, Locator::Page { page: 0, x: None, y: 0.0 }, 0.0, "0123456789abcdef"),
        Err(Error::Offline(_))
    ));

    // ダウンロードされた: 次の走査で中身から ID を作り直す
    fake.offline.lock().unwrap().clear();
    let r = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    assert_eq!((r.cloud, r.updated, r.unchanged), (0, 1, 3), "{r:?}");
    let c = lib.find_by_rel(f.id, "cloud-x.epub")?;
    assert!(!c.cloud && !c.book_id.is_placeholder(), "{c:?}");
    assert_eq!(c.title, "まだ無い本");
    let real = c.book_id.clone();
    lib.set_position(&real, Locator::Page { page: 2, x: None, y: 0.5 }, 0.5, "0123456789abcdef")?;

    // 手元から消えた（最適化）: 中身から作った ID と記録を保つ
    fake.offline.lock().unwrap().insert("cloud-x.epub".into());
    let reads = fake.reads.load(std::sync::atomic::Ordering::Relaxed);
    let r = lib.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    assert_eq!(r.cloud, 1);
    assert_eq!(fake.reads.load(std::sync::atomic::Ordering::Relaxed), reads, "読んでいない");
    let c = lib.find_by_rel(f.id, "cloud-x.epub")?;
    assert!(c.cloud);
    assert_eq!(c.book_id, real);
    assert!(lib.position(&real)?.is_some());
    Ok(())
}

#[test]
fn unreachable_remote_folders_keep_their_books() -> Result<()> {
    let dir = TempDir::new("lib-remote-down")?;
    let share = dir.path().join("share");
    std::fs::create_dir_all(&share)?;
    std::fs::write(share.join("a.epub"), epub("A", "B"))?;
    let url = "smb://nas/share";
    let fake = Arc::new(FakeSmb {
        inner: LocalStorage::new(&share),
        url: url.into(),
        offline: std::sync::Mutex::new(HashSet::new()),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let up = FakeRemotes {
        map: HashMap::from([(url.to_string(), fake)]),
    };
    let down = FakeRemotes {
        map: HashMap::new(),
    };
    let lib = Library::open(&dir.path().join("data"))?;
    lib.add_remote_folder(url)?;
    let opts = |r: &'static FakeRemotes| ScanOptions {
        remote: Some(r),
        ..ScanOptions::default()
    };
    let up: &'static FakeRemotes = Box::leak(Box::new(up));
    let down: &'static FakeRemotes = Box::leak(Box::new(down));
    assert_eq!(lib.scan(&opts(up), &AtomicBool::new(false), &mut |_| {})?.added, 1);
    let r = lib.scan(&opts(down), &AtomicBool::new(false), &mut |_| {})?;
    assert_eq!((r.unreachable, r.missing), (1, 0), "{r:?}");
    assert!(r.errors[0].1.contains("つながらない"));
    let b = &lib.books(&BookQuery::default())?[0];
    assert!(!b.missing);
    // SMB を読む仕組みが無いときも同じ
    let r = lib.scan(&ScanOptions::default(), &AtomicBool::new(false), &mut |_| {})?;
    assert_eq!(r.unreachable, 1);
    Ok(())
}

#[test]
fn remote_folders_sync_only_inside_the_app_dir() -> Result<()> {
    let dir = TempDir::new("lib-remote-sync")?;
    let share = dir.path().join("share");
    std::fs::create_dir_all(&share)?;
    std::fs::write(share.join("a.epub"), epub("A", "B"))?;
    let url = "smb://nas/share";
    let fake = Arc::new(FakeSmb {
        inner: LocalStorage::new(&share),
        url: url.into(),
        offline: std::sync::Mutex::new(HashSet::new()),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let remotes = FakeRemotes {
        map: HashMap::from([(url.to_string(), Arc::clone(&fake))]),
    };
    let mac = Library::open(&dir.path().join("mac"))?;
    let ipad = Library::open(&dir.path().join("ipad"))?;
    let opts = ScanOptions {
        remote: Some(&remotes),
        ..ScanOptions::default()
    };
    let mut folders = Vec::new();
    for l in [&mac, &ipad] {
        folders.push(l.add_remote_folder(url)?);
        l.scan(&opts, &AtomicBool::new(false), &mut |_| {})?;
    }
    let d1 = load_or_create(&dir.path().join("mac"), Some("Mac"))?;
    let d2 = load_or_create(&dir.path().join("ipad"), Some("iPad"))?;
    let id = mac.books(&BookQuery::default())?[0].book_id.clone();
    mac.set_position(&id, Locator::Page { page: 3, x: None, y: 0.0 }, 0.3, &d1.id)?;
    let r = mac.sync_storage_folder(&folders[0], fake.as_ref(), &d1, false)?;
    assert!(r.own_file_written);
    assert_eq!(r.own_file, PathBuf::from(format!(".teraviewer/sync/{}.json", d1.id)));
    // 変わらなければ書かない
    assert!(!mac.sync_storage_folder(&folders[0], fake.as_ref(), &d1, false)?.own_file_written);
    let r = ipad.sync_storage_folder(&folders[1], fake.as_ref(), &d2, false)?;
    assert_eq!(r.files.len(), 1);
    assert!(matches!(
        ipad.position(&id)?.map(|p| p.locator),
        Some(Locator::Page { page: 3, .. })
    ));
    // 共有に増えたのは .teraviewer だけ（本は書き換えない）
    let mut top: Vec<String> = std::fs::read_dir(&share)?
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    top.sort();
    assert_eq!(top, [".teraviewer", "a.epub"]);
    assert_eq!(std::fs::read_dir(share.join(".teraviewer/sync"))?.count(), 2);
    Ok(())
}

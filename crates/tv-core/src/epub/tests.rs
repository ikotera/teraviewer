//! EPUB の解析の単体テスト。素材（EPUB 2・3、縦書き、固定レイアウト、難読化フォント、DRM、
//! 壊れたもの）はテストの中で作る。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Cursor, Write};

use super::*;
use crate::testutil::{TempDir, png};

const UID: &str = "urn:uuid:12345678-1234-1234-1234-123456789abc";

/// EPUB（zip）を作る。`mimetype` は先頭に無圧縮で入れる（`with_mimetype` が真のとき）。
fn build(files: &[(&str, &[u8])], with_mimetype: bool) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    if with_mimetype {
        w.start_file("mimetype", stored).unwrap();
        w.write_all(b"application/epub+zip").unwrap();
    }
    for (name, data) in files {
        w.start_file(*name, deflated).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn open(bytes: Vec<u8>) -> Result<Epub> {
    Epub::from_reader(Box::new(Cursor::new(bytes)), EpubLimits::default())
}

const CONTAINER: &str = r##"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"##;

fn font_bytes() -> Vec<u8> {
    (0..3000u32).map(|i| (i * 31 + 7) as u8).collect()
}

/// EPUB 3（nav・縦書き・右開き・表紙・難読化フォント 2 種）。
fn epub3_files() -> Vec<(String, Vec<u8>)> {
    let opf = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid" xml:lang="ja">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">{UID}</dc:identifier>
<dc:title id="sub">副題</dc:title>
<dc:title id="t">試しの本</dc:title>
<meta refines="#t" property="title-type">main</meta>
<meta refines="#sub" property="title-type">subtitle</meta>
<dc:creator>著者 一</dc:creator><dc:creator>著者 二</dc:creator>
<dc:language>ja</dc:language>
<meta property="dcterms:modified">2026-12-09T00:00:00Z</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="css" href="style/book.css" media-type="text/css"/>
<item id="cover" href="images/cover.png" media-type="image/png" properties="cover-image"/>
<item id="c1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="text/ch%202.xhtml" media-type="application/xhtml+xml"/>
<item id="note" href="text/note.xhtml" media-type="application/xhtml+xml"/>
<item id="f1" href="fonts/a.otf" media-type="font/otf"/>
<item id="f2" href="fonts/b.ttf" media-type="application/vnd.ms-opentype"/>
<item id="evil" href="../../etc/passwd" media-type="text/plain"/>
</manifest>
<spine page-progression-direction="rtl">
<itemref idref="c1"/><itemref idref="c2"/><itemref idref="note" linear="no"/><itemref idref="missing"/>
</spine>
</package>"##
    );
    let nav = r##"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>目次</title></head><body>
<nav epub:type="toc"><h1>目次</h1><ol>
<li><a href="text/ch1.xhtml"><ruby>第一章<rt>だいいっしょう</rt></ruby></a>
  <ol><li><a href="text/ch1.xhtml#s1">一の一</a></li></ol></li>
<li><a href="text/ch%202.xhtml">第二章</a></li>
<li><span>見出しだけ</span><ol><li><a href="https://example.com/">外</a></li></ol></li>
</ol></nav>
<nav epub:type="page-list" hidden=""><ol><li><a href="text/ch1.xhtml#p1">1</a></li><li><a href="text/ch%202.xhtml#p2">2</a></li></ol></nav>
<nav epub:type="landmarks"><ol><li><a epub:type="bodymatter" href="text/ch1.xhtml">本文</a></li></ol></nav>
</body></html>"##;
    let css = "@charset \"UTF-8\";\n.vrtl { -epub-writing-mode: vertical-rl; -webkit-writing-mode: vertical-rl; }\n.hltr { writing-mode: horizontal-tb }";
    let ch = |body: &str| {
        format!(
            r##"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" class="vrtl"><head><title>x</title>
<link rel="stylesheet" type="text/css" href="../style/book.css"/></head>
<body>{body}</body></html>"##
        )
    };
    let ch1 = ch(
        r##"<h1 id="s1">第一章</h1><p id="p1">ある日の<ruby>暮方<rp>（</rp><rt>くれがた</rt><rp>）</rp></ruby>の事である。<span epub:type="pagebreak" id="p1b"/></p><p>ＥＰＵＢ　Ｔｅｓｔ</p>"##,
    );
    let ch2 = ch(r##"<p id="p2">第二章の本文。羅生門の下で雨やみを待っていた。</p>"##);
    let note = ch("<p>注</p>");
    let enc = r##"<?xml version="1.0"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
<enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/>
<enc:CipherData><enc:CipherReference URI="OEBPS/fonts/a.otf"/></enc:CipherData></enc:EncryptedData>
<enc:EncryptedData><enc:EncryptionMethod Algorithm="http://ns.adobe.com/pdf/enc#RC"/>
<enc:CipherData><enc:CipherReference URI="OEBPS/fonts/b.ttf"/></enc:CipherData></enc:EncryptedData>
</encryption>"##;
    let mut f1 = font_bytes();
    crypto::xor_prefix(&mut f1, &crypto::idpf_key(UID), 1040);
    let mut f2 = font_bytes();
    crypto::xor_prefix(&mut f2, &crypto::adobe_key(UID).unwrap(), 1024);
    let cover = png(6, 9, |_, _| [200, 10, 10, 255]);
    vec![
        (
            "META-INF/container.xml".into(),
            CONTAINER.as_bytes().to_vec(),
        ),
        ("META-INF/encryption.xml".into(), enc.as_bytes().to_vec()),
        ("OEBPS/content.opf".into(), opf.into_bytes()),
        ("OEBPS/nav.xhtml".into(), nav.as_bytes().to_vec()),
        ("OEBPS/style/book.css".into(), css.as_bytes().to_vec()),
        ("OEBPS/images/cover.png".into(), cover),
        ("OEBPS/text/ch1.xhtml".into(), ch1.into_bytes()),
        ("OEBPS/text/ch 2.xhtml".into(), ch2.into_bytes()),
        ("OEBPS/text/note.xhtml".into(), note.into_bytes()),
        ("OEBPS/fonts/a.otf".into(), f1),
        ("OEBPS/fonts/b.ttf".into(), f2),
    ]
}

fn as_refs(files: &[(String, Vec<u8>)]) -> Vec<(&str, &[u8])> {
    files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect()
}

fn epub3() -> Vec<u8> {
    build(&as_refs(&epub3_files()), true)
}

#[test]
fn epub3_metadata_spine_and_cover() -> Result<()> {
    let e = open(epub3())?;
    assert_eq!(e.version(), "3.0");
    let md = e.metadata();
    assert_eq!(md.title.as_deref(), Some("試しの本"));
    assert_eq!(md.creators, vec!["著者 一", "著者 二"]);
    assert_eq!(md.languages, vec!["ja"]);
    assert_eq!(md.unique_identifier.as_deref(), Some(UID));
    assert_eq!(md.modified.as_deref(), Some("2026-12-09T00:00:00Z"));
    // spine: 無い idref は飛ばす。linear="no" を読む。href のパーセントエンコードを戻す
    let spine = e.spine();
    assert_eq!(spine.len(), 3);
    assert_eq!(spine[1].path.as_deref(), Some("OEBPS/text/ch 2.xhtml"));
    assert!(spine[0].linear && !spine[2].linear);
    assert_eq!(e.package().page_progression, Some(PageProgression::Rtl));
    assert!(!e.is_fixed_layout());
    // 本の外を指す manifest の項目はパスを持たない
    let evil = e.manifest().iter().find(|m| m.id == "evil").unwrap();
    assert_eq!(evil.path, None);
    assert!(e.warnings().iter().any(|w| w.contains("missing")));
    assert!(e.warnings().iter().any(|w| w.contains("本の外")));
    // 表紙（properties="cover-image"）
    let cover = e.read_cover()?.unwrap();
    assert_eq!(cover.mime, "image/png");
    assert_eq!(crate::img::probe::probe(&cover.data)?.width, 6);
    assert_eq!(e.spine_index_of("OEBPS/text/ch 2.xhtml"), Some(1));
    Ok(())
}

#[test]
fn epub3_nav_toc_pagelist_landmarks() -> Result<()> {
    let e = open(epub3())?;
    let nav = e.navigation();
    assert_eq!(nav.source, NavSource::Nav);
    assert_eq!(nav.toc.len(), 3);
    // ルビの rt は名前に入れない
    assert_eq!(nav.toc[0].label, "第一章");
    let sub = &nav.toc[0].children[0];
    assert_eq!(sub.label, "一の一");
    let t = sub.target.as_ref().unwrap();
    assert_eq!(
        (t.path.as_str(), t.fragment.as_deref(), t.spine_index),
        ("OEBPS/text/ch1.xhtml", Some("s1"), Some(0))
    );
    assert_eq!(nav.toc[1].target.as_ref().unwrap().spine_index, Some(1));
    // 見出しだけの項目と外部リンク
    assert_eq!(nav.toc[2].label, "見出しだけ");
    assert!(nav.toc[2].href.is_none());
    assert!(nav.toc[2].children[0].target.is_none());
    assert_eq!(TocEntry::count(&nav.toc), 5);
    assert_eq!(nav.page_list.len(), 2);
    assert_eq!(
        nav.page_list[1]
            .target
            .as_ref()
            .unwrap()
            .fragment
            .as_deref(),
        Some("p2")
    );
    assert_eq!(nav.landmarks[0].kind.as_deref(), Some("bodymatter"));
    Ok(())
}

#[test]
fn epub3_vertical_rtl_from_css() -> Result<()> {
    let e = open(epub3())?;
    let d = e.direction();
    assert_eq!(d.writing_mode, WritingMode::VerticalRl);
    assert_eq!(d.writing_mode_source, DirectionSource::Css);
    assert_eq!(d.progression, PageProgression::Rtl);
    assert_eq!(d.progression_source, DirectionSource::Spine);
    Ok(())
}

#[test]
fn obfuscated_fonts_are_deobfuscated() -> Result<()> {
    let e = open(epub3())?;
    assert_eq!(e.encryption().obfuscated.len(), 2);
    let a = e.resource("OEBPS/fonts/a.otf")?;
    assert_eq!(a.data, font_bytes());
    assert_eq!(a.mime, "font/otf");
    let b = e.resource_for_url_path("/OEBPS/fonts/b.ttf")?;
    assert_eq!(b.data, font_bytes());
    assert_eq!(b.mime, "font/ttf");
    Ok(())
}

#[test]
fn resources_paths_and_mime() -> Result<()> {
    let e = open(epub3())?;
    let r = e.resource_for_url_path("/OEBPS/text/ch%202.xhtml?x=1#p2")?;
    assert_eq!(r.mime, "application/xhtml+xml");
    assert_eq!(r.path, "OEBPS/text/ch 2.xhtml");
    let r = e.resource("OEBPS/text/../style/./book.css")?;
    assert_eq!(r.mime, "text/css");
    assert!(matches!(e.resource("../x"), Err(Error::InvalidPath(_))));
    assert!(matches!(
        e.resource_for_url_path("/OEBPS/../../x"),
        Err(Error::InvalidPath(_))
    ));
    assert!(matches!(
        e.resource("OEBPS/none.png"),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(e.resource(""), Err(Error::InvalidPath(_))));
    // 大きさ（読まずに申告の値）: S7 の進み具合の重み
    let ch1 = e.resource("OEBPS/text/ch1.xhtml")?.data.len() as u64;
    assert_eq!(e.resource_size("OEBPS/text/ch1.xhtml"), Some(ch1));
    assert_eq!(e.resource_size("OEBPS/none.png"), None);
    assert_eq!(e.resource_size("../x"), None);
    let sizes = e.spine_sizes();
    assert_eq!(sizes.len(), e.spine().len());
    assert_eq!(sizes[0], ch1);
    Ok(())
}

#[test]
fn text_extraction_and_search() -> Result<()> {
    let e = open(epub3())?;
    let c = e.chapter_text(0)?;
    assert_eq!(
        c.text,
        "第一章\nある日の暮方の事である。\nＥＰＵＢ　Ｔｅｓｔ"
    );
    let idx = e.text_index();
    assert!(idx.errors.is_empty());
    assert_eq!(idx.chapters.len(), 3);
    // ルビ（くれがた）では当たらない。全角と半角・大文字と小文字を同一視する
    assert!(idx.search("くれがた", 10, 5).is_empty());
    let h = idx.search("epub test", 10, 3);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].matched, "ＥＰＵＢ　Ｔｅｓｔ");
    let h = idx.search("羅生門", 10, 4);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].spine_index, 1);
    assert_eq!(h[0].anchor.as_ref().unwrap().id.as_deref(), Some("p2"));
    assert_eq!(
        h[0].before,
        "第二章の本文。".chars().skip(3).collect::<String>()
    );
    assert!(matches!(e.chapter_text(9), Err(Error::OutOfRange { .. })));
    Ok(())
}

#[test]
fn epub_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Epub>();
}

/// EPUB 2（NCX・guide・meta name="cover"・横書き）。
fn epub2() -> Vec<u8> {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="BookId">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
<dc:title>An Old Book</dc:title><dc:creator opf:role="aut">Jane Doe</dc:creator>
<dc:language>en</dc:language><dc:identifier id="BookId" opf:scheme="ISBN">9780000000000</dc:identifier>
<meta name="cover" content="cover-img"/>
</metadata>
<manifest>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="cover-img" href="img/c.jpg" media-type="image/jpeg"/>
<item id="ch1" href="ch1.html" media-type="application/xhtml+xml"/>
<item id="ch2" href="ch2.html" media-type="application/xhtml+xml"/>
</manifest>
<spine toc="ncx"><itemref idref="ch1"/><itemref idref="ch2"/></spine>
<guide><reference type="text" title="Start" href="ch1.html"/></guide>
</package>"##;
    let ncx = r##"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE ncx PUBLIC "-//NISO//DTD ncx 2005-1//EN" "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd">
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<head><meta name="dtb:uid" content="9780000000000"/></head>
<docTitle><text>An Old Book</text></docTitle>
<navMap>
<navPoint id="n1" playOrder="1"><navLabel><text>Chapter 1</text></navLabel><content src="ch1.html"/>
  <navPoint id="n1a" playOrder="2"><navLabel><text>Section 1.1</text></navLabel><content src="ch1.html#sec"/></navPoint>
</navPoint>
<navPoint id="n2" playOrder="3"><navLabel><text>Chapter 2</text></navLabel><content src="ch2.html"/></navPoint>
</navMap>
<pageList><pageTarget id="pg1" type="normal" value="1"><navLabel><text>1</text></navLabel><content src="ch1.html#pg1"/></pageTarget></pageList>
</ncx>"##;
    // ch1 は HTML として壊れている（閉じない p・裸の &・&nbsp;）
    let ch1 = "<html><head><title>1</title></head><body><h2 id=sec>Chapter&nbsp;1</h2><p>Tom & Jerry<p>The END</body></html>";
    let ch2 = r##"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>Second chapter.</p></body></html>"##;
    build(
        &[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/toc.ncx", ncx.as_bytes()),
            ("OEBPS/img/c.jpg", &crate::testutil::jpeg(8, 4, 1)),
            ("OEBPS/ch1.html", ch1.as_bytes()),
            ("OEBPS/ch2.html", ch2.as_bytes()),
        ],
        true,
    )
}

#[test]
fn epub2_ncx_guide_cover_and_broken_html() -> Result<()> {
    let e = open(epub2())?;
    assert_eq!(e.version(), "2.0");
    assert_eq!(e.metadata().title.as_deref(), Some("An Old Book"));
    assert_eq!(e.metadata().creators, vec!["Jane Doe"]);
    let nav = e.navigation();
    assert_eq!(nav.source, NavSource::Ncx);
    assert_eq!(nav.toc.len(), 2);
    assert_eq!(nav.toc[0].children[0].label, "Section 1.1");
    let t = nav.toc[0].children[0].target.as_ref().unwrap();
    assert_eq!(
        (t.spine_index, t.fragment.as_deref()),
        (Some(0), Some("sec"))
    );
    assert_eq!(nav.page_list.len(), 1);
    assert_eq!(nav.landmarks[0].kind.as_deref(), Some("text"));
    assert_eq!(
        nav.landmarks[0].target.as_ref().unwrap().spine_index,
        Some(0)
    );
    let cover = e.read_cover()?.unwrap();
    assert_eq!(cover.mime, "image/jpeg");
    let d = e.direction();
    assert_eq!(
        (d.writing_mode, d.progression, d.writing_mode_source),
        (
            WritingMode::HorizontalTb,
            PageProgression::Ltr,
            DirectionSource::Default
        )
    );
    let c = e.chapter_text(0)?;
    assert!(c.lenient);
    assert_eq!(c.text, "Chapter\u{a0}1\nTom & Jerry\nThe END");
    let h = e.text_index().search("the end", 5, 10);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].anchor.as_ref().unwrap().steps, vec![4, 6]);
    Ok(())
}

#[test]
fn fixed_layout_and_page_spreads() -> Result<()> {
    let opf = r##"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="u" prefix="rendition: http://www.idpf.org/vocab/rendition/#">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="u">x</dc:identifier><dc:title>漫画</dc:title><dc:language>ja</dc:language>
<meta property="rendition:layout">pre-paginated</meta><meta property="rendition:spread">landscape</meta>
<meta property="rendition:orientation">portrait</meta></metadata>
<manifest><item id="p1" href="p1.xhtml" media-type="application/xhtml+xml"/><item id="p2" href="p2.xhtml" media-type="application/xhtml+xml"/>
<item id="p3" href="p3.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine page-progression-direction="rtl"><itemref idref="p1" properties="rendition:page-spread-center"/>
<itemref idref="p2" properties="page-spread-left"/><itemref idref="p3" properties="page-spread-right rendition:spread-none"/></spine>
</package>"##;
    let page = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><meta name=\"viewport\" content=\"width=600, height=800\"/></head><body><img src=\"a.jpg\" alt=\"\"/></body></html>";
    let bytes = build(
        &[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/p1.xhtml", page.as_bytes()),
            ("OEBPS/p2.xhtml", page.as_bytes()),
            ("OEBPS/p3.xhtml", page.as_bytes()),
        ],
        true,
    );
    let e = open(bytes)?;
    assert!(e.is_fixed_layout());
    assert_eq!(e.rendition().spread, Spread::Landscape);
    assert_eq!(e.rendition().orientation.as_deref(), Some("portrait"));
    let s: Vec<PageSpread> = e.spine().iter().map(|s| s.page_spread).collect();
    assert_eq!(
        s,
        vec![PageSpread::Center, PageSpread::Left, PageSpread::Right]
    );
    assert_eq!(e.spine()[2].spread, Some(Spread::None));
    // CSS が無いので、日本語・右開きから縦書きと推定する
    let d = e.direction();
    assert_eq!(
        (d.writing_mode, d.writing_mode_source, d.progression),
        (
            WritingMode::VerticalRl,
            DirectionSource::Inferred,
            PageProgression::Rtl
        )
    );
    assert!(e.navigation().toc.is_empty());
    assert_eq!(e.chapter_text(0)?.text, "");
    Ok(())
}

#[test]
fn drm_encryption_is_rejected() {
    let enc = r##"<?xml version="1.0"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#" xmlns:ds="http://www.w3.org/2000/09/xmldsig#">
<enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes128-cbc"/>
<ds:KeyInfo><ds:RetrievalMethod URI="#EK"/></ds:KeyInfo>
<enc:CipherData><enc:CipherReference URI="OEBPS/text/ch1.xhtml"/></enc:CipherData></enc:EncryptedData>
</encryption>"##;
    let mut files = epub3_files();
    for f in files.iter_mut() {
        if f.0 == "META-INF/encryption.xml" {
            f.1 = enc.as_bytes().to_vec();
        }
    }
    let r = open(build(&as_refs(&files), true));
    assert!(matches!(r, Err(Error::Drm(_))), "{r:?}");
}

#[test]
fn xxe_and_billion_laughs_in_opf_are_not_expanded() -> Result<()> {
    let opf = r##"<?xml version="1.0"?>
<!DOCTYPE package [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;"><!ENTITY x SYSTEM "file:///etc/passwd">]>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="u">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="u">x</dc:identifier><dc:title>&b;&x;</dc:title></metadata>
<manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"##;
    let e = open(build(
        &[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/c.xhtml", b"<html><body><p>x</p></body></html>"),
        ],
        true,
    ))?;
    assert_eq!(e.metadata().title.as_deref(), Some("&b;&x;"));
    Ok(())
}

#[test]
fn missing_container_falls_back_to_opf_search() -> Result<()> {
    let files: Vec<(String, Vec<u8>)> = epub3_files()
        .into_iter()
        .filter(|(n, _)| n != "META-INF/container.xml")
        .collect();
    let e = open(build(&as_refs(&files), false))?;
    assert_eq!(e.metadata().title.as_deref(), Some("試しの本"));
    assert!(e.warnings().iter().any(|w| w.contains("mimetype")));
    assert!(e.warnings().iter().any(|w| w.contains("container.xml")));
    Ok(())
}

#[test]
fn broken_epubs_are_errors_not_panics() {
    // OPF が無い・壊れた OPF・zip でない
    let only_container = build(&[("META-INF/container.xml", CONTAINER.as_bytes())], true);
    assert!(matches!(open(only_container), Err(Error::Corrupt(_))));
    let bad_opf = build(
        &[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", b"<<<not xml at all"),
        ],
        true,
    );
    assert!(matches!(open(bad_opf), Err(Error::Corrupt(_))));
    assert!(open(b"not a zip".to_vec()).is_err());
    assert!(open(Vec::new()).is_err());
    // 途中で切ったもの・中身を壊したもの
    let good = epub3();
    for n in (0..good.len()).step_by(97) {
        if let Ok(e) = open(good[..n].to_vec()) {
            let _ = e.text_index();
            let _ = e.read_cover();
        }
    }
    for k in 0..24u8 {
        let mut bad = good.clone();
        for (j, b) in bad.iter_mut().enumerate() {
            if (j + k as usize).is_multiple_of(31) {
                *b = b.wrapping_add(k + 1);
            }
        }
        if let Ok(e) = open(bad) {
            let idx = e.text_index();
            let _ = idx.search("章", 10, 5);
            for m in e.manifest().to_vec() {
                if let Some(p) = m.path {
                    let _ = e.resource(&p);
                }
            }
        }
    }
}

#[test]
fn deep_nesting_in_chapter_is_limited() -> Result<()> {
    let mut files = epub3_files();
    let deep = format!("<html><body>{}x</body></html>", "<div>".repeat(1000));
    for f in files.iter_mut() {
        if f.0 == "OEBPS/text/ch1.xhtml" {
            f.1 = deep.clone().into_bytes();
        }
    }
    let e = open(build(&as_refs(&files), true))?;
    assert!(matches!(e.chapter_text(0), Err(Error::Limit(_))));
    let idx = e.text_index();
    assert_eq!(idx.errors.len(), 1);
    assert_eq!(idx.chapters.len(), 3);
    assert_eq!(idx.search("羅生門", 10, 3).len(), 1);
    Ok(())
}

#[test]
fn expanded_folder_epub_and_detection() -> Result<()> {
    let dir = TempDir::new("epub-folder")?;
    let root = dir.path().join("book");
    for (name, data) in epub3_files() {
        let p = root.join(&name);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(p, data)?;
    }
    std::fs::write(root.join("mimetype"), b"application/epub+zip")?;
    assert!(is_epub_local(&root));
    let e = Epub::open_local(&root)?;
    assert_eq!(e.metadata().title.as_deref(), Some("試しの本"));
    assert_eq!(e.resource("OEBPS/fonts/a.otf")?.data, font_bytes());
    assert_eq!(e.direction().writing_mode, WritingMode::VerticalRl);
    let zip_path = dir.path().join("book.epub");
    std::fs::write(&zip_path, epub3())?;
    assert!(is_epub_local(&zip_path));
    let e = Epub::open_local(&zip_path)?;
    assert_eq!(e.spine().len(), 3);
    // 画像だけの zip は EPUB ではない
    let plain = dir.path().join("plain.zip");
    std::fs::write(&plain, crate::testutil::zip(&[("1.png", b"x")], false))?;
    assert!(!is_epub_local(&plain));
    assert!(Epub::open_local(&plain).is_err());
    Ok(())
}

/// 青空文庫「羅生門」の見本（prototypes/ の S0 の素材。読むだけ）。無ければ飛ばす。
#[test]
fn rashomon_sample_if_present() -> Result<()> {
    let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../prototypes/s0-tauri/samples/rashomon.epub");
    if !p.exists() {
        return Ok(());
    }
    let e = Epub::open_local(&p)?;
    assert_eq!(e.metadata().title.as_deref(), Some("羅生門"));
    assert_eq!(e.direction().writing_mode, WritingMode::VerticalRl);
    assert_eq!(e.direction().progression, PageProgression::Rtl);
    let idx = e.text_index();
    assert!(idx.char_len() > 5000);
    assert!(!idx.search("下人", 100, 5).is_empty());
    assert!(idx.search("げにん", 100, 5).is_empty());
    Ok(())
}

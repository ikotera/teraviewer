//! PDF の読書の窓（S8）の Rust 側の単体テスト。素材の PDF はテストの中で作る（tv-pdf の testpdf を
//! `#[path]` で読む）。データの場所は一時フォルダ（利用者のライブラリ・PDF には触れない）。PDFium の
//! ライブラリが要る（tv-pdf のテストと同じ。`TERAVIEWER_SKIP_PDFIUM=1` で飛ばす）。
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../../tv-pdf/src/testpdf.rs"]
mod testpdf;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use testpdf::{Doc, Outline, Page};
use tv_core::pages::PageSource;
use tv_core::record::ReadingDirection;

use crate::core::AppCore;
use crate::pdf::{self, PdfBook};
use crate::reader::PageResponse;
use crate::state::EnvOverrides;

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!(
            "tv-app-pdf-{name}-{}-{}",
            std::process::id(),
            tv_core::fsutil::random_hex(4)
        ));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pdfium() -> bool {
    match tv_pdf::engine() {
        Ok(_) => true,
        Err(e) => {
            if std::env::var_os("TERAVIEWER_SKIP_PDFIUM").is_some_and(|v| v == "1") {
                eprintln!("PDFium のテストを飛ばす: {e}");
                false
            } else {
                panic!("{e}（飛ばすなら TERAVIEWER_SKIP_PDFIUM=1）");
            }
        }
    }
}

/// 見本: 4 ページ（リンク・注釈・日本語・余白・ラベル・しおり）。
fn sample() -> Doc {
    let mut p0 = Page::new(600.0, 800.0)
        .text(72.0, 700.0, 24.0, "Hello PDF World")
        .text(72.0, 660.0, 12.0, "Second line here");
    p0.annots.push(
        "<< /Type /Annot /Subtype /Link /Rect [72 600 272 620] /Border [0 0 0] /Dest [{page:2} /XYZ 0 400 0] >>"
            .into(),
    );
    p0.annots.push(
        "<< /Type /Annot /Subtype /Link /Rect [72 560 272 580] /Border [0 0 0] /A << /S /URI /URI (https://example.com/) >> >>"
            .into(),
    );
    p0.annots.push(
        "<< /Type /Annot /Subtype /Link /Rect [72 520 272 540] /Border [0 0 0] /A << /S /URI /URI (file:///etc/passwd) >> >>"
            .into(),
    );
    p0.annots.push(format!(
        "<< /Type /Annot /Subtype /Text /Rect [400 700 420 720] /Contents {} /T (ikotera) /M (D:20261209083000+09'00') >>",
        testpdf::pdf_string("メモの内容")
    ));
    let p1 = Page::new(600.0, 800.0)
        .text(72.0, 700.0, 20.0, "吾輩は猫で")
        .text(72.0, 670.0, 20.0, "ある。名前は");
    // 余白の多いページ（中身は中央の塊。ページの 1 割より小さい塊は誤検出とみなされる）
    let mut p2 = Page::new(600.0, 800.0);
    for k in 0..12 {
        p2 = p2.text(
            180.0,
            560.0 - 24.0 * k as f32,
            18.0,
            "MARGIN TEXT MARGIN TEXT",
        );
    }
    let p3 = Page::new(600.0, 800.0).vtext(500.0, 760.0, 20.0, "縦書きの列");
    let mut ch = Outline::new("第一章", 0, Some(700.0));
    ch.children.push(Outline::new("節", 1, Some(690.0)));
    Doc {
        pages: vec![p0, p1, p2, p3],
        outline: vec![ch, Outline::new("第二章", 2, None)],
        page_labels: Some("0 << /S /r >> 2 << /S /D >>".into()),
        title: Some("見本".into()),
        encrypt: None,
    }
}

fn library_with(t: &Tmp, files: &[(&str, Vec<u8>)]) -> AppCore {
    let books = t.0.join("books");
    std::fs::create_dir_all(&books).unwrap();
    for (name, bytes) in files {
        std::fs::write(books.join(name), bytes).unwrap();
    }
    let core = AppCore::open(&t.0.join("data"), EnvOverrides::default(), None).unwrap();
    core.add_folder(&books).unwrap();
    assert!(core.scan.start(Arc::new(|_| {})));
    core.scan.wait();
    core
}

fn row_of(core: &AppCore, file: &str) -> i64 {
    let q = crate::books::ListQuery {
        section: "all".into(),
        sort: crate::state::SortKey::Title,
        reverse: false,
        text: None,
    };
    core.list_books(&q)
        .unwrap()
        .books
        .into_iter()
        .find(|b| Path::new(file).file_stem().is_some_and(|n| *n == *b.title))
        .unwrap()
        .row
}

#[test]
fn pdf_opens_in_the_reader_with_ltr_defaults_and_renders_pages() {
    if !pdfium() {
        return;
    }
    let t = Tmp::new("open");
    let core = library_with(&t, &[("a.pdf", testpdf::build(&sample()))]);
    let row = row_of(&core, "a.pdf");
    let boot = core.open_reader(row).unwrap();
    assert!(boot.error.is_none(), "{:?}", boot.error);
    let sid = boot.sid.expect("PDF は窓の本を作る");
    let p = boot.pdf.as_ref().unwrap();
    assert!(!p.locked && p.has_outline);
    assert_eq!(p.pages.len(), 4);
    assert_eq!(p.pages[0], [600.0, 800.0]);
    // 寸法は点 × 8（576 dpi）で、開いたときから全ページ分かる
    assert_eq!(boot.dims[0], Some((4800, 6400)));
    let s = boot.settings.unwrap();
    assert_eq!(s.direction, ReadingDirection::Ltr, "PDF の既定は左開き");
    assert!(s.cover_single && !s.crop);
    // 描画: 枠に収め、元の大きさ（仮の 576 dpi）は寸法として返す
    let r = core
        .reader
        .answer_now(&format!("/{sid}/0"), Some("w=300&h=400&fmt=rgba"));
    let PageResponse::Image {
        body,
        content,
        full,
        crop,
        ..
    } = r
    else {
        panic!("{r:?}");
    };
    let w = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
    let h = u32::from_le_bytes([body[8], body[9], body[10], body[11]]);
    assert!(
        (300..=320).contains(&w) && (400..=448).contains(&h),
        "{w}×{h}"
    );
    assert_eq!(content, (4800, 6400));
    assert!(!full && crop.is_none());
    // 余白の削除: 中身の範囲だけを描き、範囲（割合）を返す
    let r = core
        .reader
        .answer_now(&format!("/{sid}/2"), Some("w=300&h=400&crop=1"));
    let PageResponse::Image { body, crop, .. } = r else {
        panic!("{r:?}");
    };
    let det = core
        .pdf
        .get(sid)
        .unwrap()
        .doc
        .content_rect(2, &tv_core::crop::CropOptions::default());
    let c = crop.unwrap_or_else(|| panic!("余白を検出した: {det:?}"));
    assert!(c.x > 0.25 && c.w < 0.6 && c.y > 0.2 && c.h < 0.5, "{c:?}");
    let w = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
    let h = u32::from_le_bytes([body[8], body[9], body[10], body[11]]);
    assert!(w >= 290 || h >= 390, "切り抜いた後が枠を埋める: {w}×{h}");
    // 範囲の外・閉じた窓
    assert_eq!(
        core.reader
            .answer_now(&format!("/{sid}/9"), Some("w=10&h=10"))
            .status(),
        404
    );
    core.close_reader_row(row);
    assert!(core.pdf.get(sid).is_none() && core.reader.session(sid).is_none());
}

#[test]
fn pdf_book_answers_outline_links_annots_text_labels_and_anchor() {
    if !pdfium() {
        return;
    }
    let doc = Arc::new(
        tv_pdf::PdfDoc::from_bytes(testpdf::build(&sample()), &tv_pdf::OpenOptions::default())
            .unwrap(),
    );
    let src = Arc::new(pdf::PdfSource::new(Arc::clone(&doc)));
    let b = PdfBook::new(doc, Arc::clone(&src));
    let o = b.outline().unwrap();
    assert_eq!(o.len(), 2);
    assert_eq!((o[0].label.as_str(), o[0].page), ("第一章", Some(0)));
    assert!((o[0].y.unwrap() - 100.0).abs() < 1.0, "上から 100 点");
    assert_eq!(o[0].children[0].page, Some(1));
    // リンク: 本の中・外部（https だけ）・開かないもの
    let info = b.page_info(0).unwrap();
    assert_eq!(info.links.len(), 3);
    let l0 = &info.links[0];
    assert_eq!((l0.page, l0.uri.as_deref()), (Some(2), None));
    assert!((l0.rect[1] - 180.0).abs() < 1.0 && (l0.rect[2] - 200.0).abs() < 1.0);
    assert_eq!(info.links[1].uri.as_deref(), Some("https://example.com/"));
    assert!(info.links[2].uri.is_none() && info.links[2].other.is_some());
    // 注釈: 内容・作者・日付（リンクは除く）
    assert_eq!(info.annots.len(), 1);
    let a = &info.annots[0];
    assert_eq!(a.kind, "Text");
    assert_eq!(a.contents.as_deref(), Some("メモの内容"));
    assert_eq!(a.author.as_deref(), Some("ikotera"));
    assert_eq!(a.modified.as_deref(), Some("2026-12-09 08:30"));
    // 文字と矩形（補った文字は 0）
    let tx = b.page_text(1).unwrap();
    assert_eq!(tx.rects.len(), tx.text.chars().count() * 4);
    assert!(tx.text.starts_with("吾輩は猫で"));
    // 縦書きのページも読む順
    let v = b.page_text(3).unwrap();
    assert_eq!(v.text.trim(), "縦書きの列");
    // ラベル: 少しずつ読む
    b.load_labels().unwrap();
    let (labels, done) = b.labels();
    assert!(done);
    assert_eq!(
        labels,
        vec![
            Some("i".into()),
            Some("ii".into()),
            Some("1".into()),
            Some("2".into())
        ]
    );
    // ハイライトの範囲（S9 の下準備）
    let an = b.anchor(1, 2, 4).unwrap().unwrap();
    assert_eq!(an.text, "は猫");
    match an.anchor {
        tv_core::record::HighlightAnchor::Pdf {
            page,
            start,
            end,
            rects,
        } => assert_eq!((page, start, end, rects.len()), (1, 2, 4, 1)),
        other => panic!("{other:?}"),
    }
    assert!(b.anchor(1, 3, 3).unwrap().is_none());
    // 注釈を描かない
    let with = src.render(0, 300, 400).unwrap();
    src.set_annotations(false);
    let without = src.render(0, 300, 400).unwrap();
    assert_ne!(with.rgba, without.rgba, "メモの印が消える");
}

#[test]
fn search_builds_index_in_background_and_hits_while_building() {
    if !pdfium() {
        return;
    }
    let mut pages = Vec::new();
    for i in 0..40 {
        pages.push(Page::new(300.0, 300.0).text(
            20.0,
            200.0,
            12.0,
            if i % 10 == 7 {
                "吾輩は猫である"
            } else {
                "plain text"
            },
        ));
    }
    let d = Doc {
        pages,
        ..Doc::default()
    };
    let doc = Arc::new(
        tv_pdf::PdfDoc::from_bytes(testpdf::build(&d), &tv_pdf::OpenOptions::default()).unwrap(),
    );
    let src = Arc::new(pdf::PdfSource::new(Arc::clone(&doc)));
    let b = Arc::new(PdfBook::new(doc, src));
    // 索引の前は当たらない（作り始めていない）
    let r = b.search("猫", 100);
    assert_eq!((r.hits.len(), r.indexed, r.done), (0, 0, false));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let progress: pdf::Progress = Arc::new(move |d, n| s2.lock().unwrap().push((d, n)));
    b.build_index(&progress);
    assert!(b.index_done());
    assert_eq!(seen.lock().unwrap().last(), Some(&(40, 40)));
    let r = b.search("ねこ", 100);
    assert!(r.hits.is_empty());
    let r = b.search("猫で", 100);
    assert_eq!(r.hits.len(), 4);
    assert_eq!((r.hits[0].page, r.hits[0].start, r.hits[0].len), (7, 3, 2));
    assert_eq!(r.hits[0].matched, "猫で");
    assert!(r.done && r.indexed == 40);
    // 上限で打ち切る
    let r = b.search("plain", 3);
    assert!(r.truncated && r.hits.len() == 3);
}

#[test]
fn password_pdf_asks_and_does_not_store_the_password() {
    if !pdfium() {
        return;
    }
    let t = Tmp::new("pw");
    let mut d = sample();
    d.outline.clear();
    d.title = None;
    d.page_labels = None;
    d.pages.truncate(2);
    for p in &mut d.pages {
        p.annots.clear();
    }
    d.encrypt = Some(("secret".into(), "owner".into()));
    let core = library_with(&t, &[("locked.pdf", testpdf::build(&d))]);
    let row = row_of(&core, "locked.pdf");
    let boot = core.open_reader(row).unwrap();
    let p = boot.pdf.unwrap();
    assert!(p.locked && !p.wrong_password && boot.sid.is_none());
    let wrong = core.unlock_pdf(row, "nope").unwrap();
    assert!(wrong.pdf.unwrap().wrong_password && wrong.sid.is_none());
    let ok = core.unlock_pdf(row, "secret").unwrap();
    let sid = ok.sid.expect("開けた");
    assert_eq!(ok.page_count, 2);
    assert!(core.pdf.get(sid).is_some());
    // 入れ直すと古い窓の本は閉じる
    let again = core.unlock_pdf(row, "secret").unwrap().sid.unwrap();
    assert!(core.pdf.get(sid).is_none() && core.pdf.get(again).is_some());
    // パスワードはデータの場所のどこにも書かない
    for e in walk(&t.0.join("data")) {
        let bytes = std::fs::read(&e).unwrap_or_default();
        assert!(!bytes.windows(6).any(|w| w == b"secret"), "{}", e.display());
    }
}

fn walk(d: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(d) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[test]
fn pdf_dates_are_formatted() {
    assert_eq!(
        pdf::format_pdf_date("D:20261209083000+09'00'"),
        "2026-12-09 08:30"
    );
    assert_eq!(pdf::format_pdf_date("D:20261209"), "2026-12-09");
    assert_eq!(pdf::format_pdf_date("yesterday"), "yesterday");
}

/// S8b（R-060）: zip・rar の中の PDF も同じ読書の窓で開いて描ける。大きい本（ここでは上限を小さくして）は
/// アプリの一時領域（スクラッチのデータの場所の下）に取り出す。
#[test]
fn pdf_inside_a_zip_opens_and_renders() {
    use std::io::Write;
    if !pdfium() {
        return;
    }
    let t = Tmp::new("member");
    let pdf_bytes = testpdf::build(&sample());
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    w.start_file("docs/inside.pdf", o).unwrap();
    w.write_all(&pdf_bytes).unwrap();
    let zipped = w.finish().unwrap().into_inner();
    let core = library_with(&t, &[("bundle.zip", zipped)]);
    let row = row_of(&core, "inside.pdf");
    let boot = core.open_reader(row).unwrap();
    assert!(boot.error.is_none(), "{:?}", boot.error);
    assert_eq!(boot.info.member.as_deref(), Some("docs/inside.pdf"));
    assert_eq!(boot.page_count, 4);
    let sid = boot.sid.unwrap();
    let r = core
        .reader
        .answer_now(&format!("/{sid}/0"), Some("w=300&h=400&fmt=rgba"));
    assert!(matches!(r, PageResponse::Image { .. }), "{r:?}");
    // 大きな本の扱い（一時領域に取り出す）は tv-core の archive の試験で確かめる。ここでは置き場所だけ
    assert!(core.extract.dir().starts_with(&t.0));
    assert_eq!(std::fs::read_dir(t.0.join("books")).unwrap().count(), 1);
}

#[test]
fn pdf_highlights_use_page_ranges_and_reject_bad_anchors() {
    if !pdfium() {
        return;
    }
    use tv_core::record::HighlightAnchor;
    let t = Tmp::new("hl");
    let core = library_with(&t, &[("a.pdf", testpdf::build(&sample()))]);
    let row = row_of(&core, "a.pdf");
    let sid = core.open_reader(row).unwrap().sid.unwrap();
    let an = core
        .pdf_book(sid)
        .unwrap()
        .anchor(1, 2, 4)
        .unwrap()
        .unwrap();
    let h = core
        .add_highlight(
            "pdf",
            sid,
            an.anchor.clone(),
            "yellow",
            Some("メモ"),
            Some(&an.text),
        )
        .unwrap();
    assert_eq!(h.text.as_deref(), Some("は猫"));
    assert_eq!(h.anchor, an.anchor, "矩形も保存する");
    assert_eq!(core.highlights("pdf", sid).unwrap().len(), 1);
    for bad in [
        HighlightAnchor::Pdf {
            page: 9,
            start: 0,
            end: 2,
            rects: vec![],
        },
        HighlightAnchor::Pdf {
            page: 1,
            start: 4,
            end: 4,
            rects: vec![],
        },
        HighlightAnchor::Epub {
            cfi: "epubcfi(/6/2!/4/2,/1:0,/1:3)".into(),
        },
    ] {
        assert!(
            core.add_highlight("pdf", sid, bad.clone(), "yellow", None, None)
                .is_err(),
            "{bad:?}"
        );
    }
    assert!(
        core.highlights("epub", sid).is_err(),
        "PDF の窓は EPUB として扱わない"
    );
    let d = core.delete_highlight("pdf", sid, &h.id).unwrap();
    assert!(d.deleted);
    assert!(core.highlights("pdf", sid).unwrap().is_empty());
    // 補正（S9）は PDF の描画にも掛かる: 白黒にすると 0 か 255 だけ
    let r = core.reader.answer_now(
        &format!("/{sid}/1"),
        Some("w=120&h=160&adj=0,0,0,0,0,0,0,0,2"),
    );
    let PageResponse::Image { body, .. } = r else {
        panic!("{r:?}");
    };
    assert!(body[16..].chunks_exact(4).all(|p| p[0] == 0 || p[0] == 255));
}

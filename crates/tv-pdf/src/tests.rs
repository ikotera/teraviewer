//! tv-pdf のテスト。素材の PDF はテストの中で作る（[`crate::testpdf`]）。
//!
//! PDFium のライブラリが無いと、PDFium を使うテストは失敗する（何が足りないかを書いて止まる）。
//! ライブラリの無い環境で意図して飛ばすときだけ `TERAVIEWER_SKIP_PDFIUM=1` を付ける（PLAN §8.9）。

use std::sync::Arc;
use std::time::Duration;

use tv_core::crop::CropOptions;
use tv_core::storage::LocalStorage;
use tv_core::{Error, Result};

use crate::testpdf::{self, Doc, Outline, Page};
use crate::*;

fn pdfium_available() -> bool {
    match engine() {
        Ok(_) => true,
        Err(e) => {
            if std::env::var_os("TERAVIEWER_SKIP_PDFIUM").is_some_and(|v| v == "1") {
                eprintln!("PDFium のテストを飛ばす（TERAVIEWER_SKIP_PDFIUM=1）: {e}");
                false
            } else {
                panic!(
                    "{e}\n（PDFium なしで飛ばすなら TERAVIEWER_SKIP_PDFIUM=1 を付けて cargo test）"
                );
            }
        }
    }
}

macro_rules! need_pdfium {
    () => {
        if !pdfium_available() {
            return Ok(());
        }
    };
}

/// 見本: 5 ページ（英語・日本語と注釈・余白のある図・回転・原点のずれ）、しおり、ページラベル。
fn sample() -> Doc {
    let mut p0 = Page::new(612.0, 792.0)
        .text(72.0, 700.0, 24.0, "Hello PDF World")
        .text(72.0, 660.0, 12.0, "Second line here");
    p0.annots.push(
        "<< /Type /Annot /Subtype /Link /Rect [72 600 272 620] /Border [0 0 0] \
         /Dest [{page:2} /XYZ 0 350 0] >>"
            .into(),
    );
    p0.annots.push(
        "<< /Type /Annot /Subtype /Link /Rect [72 560 272 580] /Border [0 0 0] \
         /A << /S /URI /URI (https://example.com/a?b=1) >> >>"
            .into(),
    );
    let mut p1 = Page::new(595.0, 842.0)
        .text(72.0, 700.0, 20.0, "吾輩は猫で")
        .text(72.0, 670.0, 20.0, "ある。名前は");
    p1.annots.push(format!(
        "<< /Type /Annot /Subtype /Text /Rect [400 700 420 720] /Contents {} /T (ikotera) /C [1 1 0] >>",
        testpdf::pdf_string("メモ")
    ));
    p1.annots.push(
        "<< /Type /Annot /Subtype /Highlight /Rect [70 695 180 725] \
         /QuadPoints [72 720 172 720 72 698 172 698] /C [1 1 0] /Contents (hl) >>"
            .into(),
    );
    p1.annots.push(
        "<< /Type /Annot /Subtype /Square /Rect [300 300 400 400] /C [1 0 0] /IC [1 0 0] \
         /BS << /W 2 >> >>"
            .into(),
    );
    // 余白の検出用: 文字の塊（左端 75、1 行目のベースライン 280、最後の行 100）
    let mut p2 = Page::new(300.0, 400.0);
    for k in 0..7 {
        let y = 280.0 - 30.0 * k as f32;
        p2 = p2.text(
            75.0,
            y,
            18.0,
            if k % 2 == 0 { "MARGIN TEST" } else { "MARGIN" },
        );
    }
    let mut p3 = Page::new(200.0, 100.0).text(20.0, 50.0, 10.0, "Rot");
    p3.rotate = 90;
    p3.annots
        .push("<< /Type /Annot /Subtype /Link /Rect [10 10 60 30] /Dest [{page:0} /Fit] >>".into());
    let mut p4 = Page::new(300.0, 300.0).text(110.0, 260.0, 10.0, "Offset");
    p4.origin = (100.0, 200.0);
    let mut ch1 = Outline::new("Chapter 1", 0, Some(700.0));
    ch1.children = vec![
        Outline::new("Section 1.1", 0, Some(660.0)),
        Outline::new("節 1.2", 1, Some(700.0)),
    ];
    Doc {
        pages: vec![p0, p1, p2, p3, p4],
        outline: vec![ch1, Outline::new("第二章", 2, None)],
        // i, ii, 1, 2, 付録-1
        page_labels: Some(
            "0 << /S /r >> 2 << /S /D >> 4 << /P <FEFF4ED89332002D> /S /D /St 1 >>".into(),
        ),
        title: Some("テスト文書".into()),
        encrypt: None,
    }
}

fn open_sample() -> Result<PdfDoc> {
    PdfDoc::from_bytes(testpdf::build(&sample()), &OpenOptions::default())
}

fn near(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

// ---------------------------------------------------------------------------
// PDFium を使わないテスト

#[test]
fn md5_and_rc4_vectors() {
    let hex = |v: &[u8]| v.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(hex(&testpdf::md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(
        hex(&testpdf::md5(b"abc")),
        "900150983cd24fb0d6963f7d28e17f72"
    );
    assert_eq!(
        hex(&testpdf::md5(&[b'a'; 100])),
        "36a92cc94a9e0fa21f625f8bfb007adf"
    );
    assert_eq!(
        hex(&testpdf::rc4(b"Key", b"Plaintext")),
        "bbf316e8d940af0ad3"
    );
}

#[test]
fn detects_pdf_header() {
    assert!(is_pdf(b"%PDF-1.7\n"));
    assert!(is_pdf(b"\xef\xbb\xbfjunk%PDF-1.4"));
    assert!(!is_pdf(b"PK\x03\x04"));
    assert!(!is_pdf(b""));
}

#[test]
fn search_index_without_pdfium() {
    let idx = PdfTextIndex::new(
        vec!["Hello World\nnext".into(), "吾輩は猫で\nある。".into()],
        vec![],
    );
    let h = idx.search("猫である", 10, 2);
    assert_eq!(h.len(), 1);
    assert_eq!((h[0].page, h[0].char_offset, h[0].char_len), (1, 3, 5));
    assert_eq!(h[0].matched, "猫で ある");
    assert_eq!(idx.search("ＷＯＲＬＤ next", 10, 0).len(), 1);
    assert!(idx.search("  ", 10, 0).is_empty());
}

#[test]
fn rects_merge_per_line() {
    let r = |x: f32, y: f32| CharBox {
        rect: RectF {
            x,
            y,
            width: 10.0,
            height: 12.0,
        },
        generated: false,
    };
    let t = PageText {
        page: 0,
        text: "abc\nd".into(),
        chars: vec![
            r(0.0, 0.0),
            r(10.0, 0.0),
            r(20.0, 1.0),
            CharBox::default(),
            r(0.0, 20.0),
        ],
    };
    let rs = t.rects_for(1, 5);
    assert_eq!(rs.len(), 2);
    assert_eq!((rs[0].x, rs[0].width, rs[0].height), (10.0, 20.0, 13.0));
    assert_eq!(rs[1].y, 20.0);
    assert_eq!(t.char_at(25.0, 5.0), Some(2));
    assert_eq!(t.char_at(500.0, 5.0), None);
}

// ---------------------------------------------------------------------------
// PDFium を使うテスト

#[test]
fn open_and_info() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let i = d.info();
    assert_eq!(d.page_count(), 5);
    assert_eq!(
        i.pages[0],
        PageSize {
            width: 612.0,
            height: 792.0
        }
    );
    assert_eq!(
        i.pages[1],
        PageSize {
            width: 595.0,
            height: 842.0
        }
    );
    // /Rotate 90 は表示の向きの大きさ（幅と高さが入れ替わる）
    assert_eq!(
        i.pages[3],
        PageSize {
            width: 100.0,
            height: 200.0
        }
    );
    assert_eq!(i.title.as_deref(), Some("テスト文書"));
    assert_eq!(i.version, "1.7");
    assert!(i.has_outline);
    assert!(matches!(
        d.page_size(9),
        Err(Error::OutOfRange { index: 9, len: 5 })
    ));
    assert!(engine()?.library().is_file());
    Ok(())
}

#[test]
fn render_sizes_are_explicit() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    // 幅だけ: 612 点 → 1224 画素（2 倍。72 dpi に落ちない）
    let p = d.render(0, &RenderOptions::width(1224))?;
    assert_eq!((p.image.width, p.image.height), (1224, 1584));
    assert!(near(p.scale, 2.0, 1e-4));
    assert_eq!(p.image.rgba.len(), 1224 * 1584 * 4);
    // 高さだけ
    let o = RenderOptions {
        height: Some(396),
        ..RenderOptions::default()
    };
    let p = d.render(0, &o)?;
    assert_eq!((p.image.width, p.image.height), (306, 396));
    // 枠に収める（拡大もする）
    let o = RenderOptions {
        width: Some(2000),
        height: Some(1000),
        ..RenderOptions::default()
    };
    let p = d.render(2, &o)?;
    assert_eq!((p.image.width, p.image.height), (750, 1000));
    // 指定なしは 72 dpi
    let p = d.render(2, &RenderOptions::default())?;
    assert_eq!((p.image.width, p.image.height), (300, 400));
    // 回転したページは表示の向き
    let p = d.render(3, &RenderOptions::width(200))?;
    assert_eq!((p.image.width, p.image.height), (200, 400));
    assert!(matches!(
        d.render(5, &RenderOptions::width(10)),
        Err(Error::OutOfRange { .. })
    ));
    Ok(())
}

#[test]
fn render_can_hide_annotations() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let px = |img: &tv_core::img::DecodedImage, x: u32, y: u32| {
        let i = (y as usize * img.width as usize + x as usize) * 4;
        [
            img.rgba[i],
            img.rgba[i + 1],
            img.rgba[i + 2],
            img.rgba[i + 3],
        ]
    };
    // 赤い四角の注釈（PDF の 300..400）の中心 = 左上から (350, 842-350)
    let on = d.render(1, &RenderOptions::width(595))?.image;
    let c = px(&on, 350, 492);
    assert!(c[0] > 200 && c[1] < 80 && c[2] < 80, "注釈あり: {c:?}");
    let off = d.render(
        1,
        &RenderOptions {
            width: Some(595),
            annotations: false,
            ..RenderOptions::default()
        },
    )?;
    let c = px(&off.image, 350, 492);
    assert!(c[0] > 240 && c[1] > 240 && c[2] > 240, "注釈なし: {c:?}");
    Ok(())
}

#[test]
fn render_limits_and_timeout() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let o = RenderOptions {
        max_pixels: 1000,
        ..RenderOptions::width(612)
    };
    assert!(matches!(d.render(0, &o), Err(Error::Limit(_))));
    // 締め切り 0: 待たずに Timeout。スレッドは締め切りを過ぎた依頼を捨て、次の依頼は通る
    let o = RenderOptions {
        timeout: Duration::ZERO,
        ..RenderOptions::width(612)
    };
    assert!(matches!(d.render(0, &o), Err(Error::Timeout(_))));
    let p = d.render(0, &RenderOptions::width(100))?;
    assert_eq!(p.image.width, 100);
    Ok(())
}

#[test]
fn crop_detects_margins() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    // 300×400 のページの文字の塊: 左端 75、上端は 1 行目の大文字の上（400-280-13 ≒ 107）、
    // 下端は最後の行のベースライン（400-100 = 300）
    let r = d
        .content_rect(2, &CropOptions::default())?
        .ok_or(Error::Empty)?;
    assert!(near(r.x, 76.0, 3.0) && near(r.y, 107.0, 4.0), "{r:?}");
    assert!(
        near(r.bottom(), 300.0, 4.0) && r.width > 100.0 && r.width < 160.0,
        "{r:?}"
    );
    let o = RenderOptions {
        width: Some(500),
        crop: Some(CropOptions::default()),
        ..RenderOptions::default()
    };
    let p = d.render(2, &o)?;
    let c = p.crop.ok_or(Error::Empty)?;
    // 切り抜いた後が幅 500 前後（検出の誤差の分だけ広い）。ページ全体はその分大きく描いてから切り抜く
    assert!((495..=515).contains(&p.image.width), "{:?}", p.image);
    let full = (300.0 * 500.0 / c.rect.width).round() as u32;
    assert!(
        p.image.source_width.abs_diff(full) <= 2,
        "{:?} {full}",
        p.image
    );
    assert_eq!(
        (p.image.width, p.image.height),
        (c.pixels.width, c.pixels.height)
    );
    // 中身（黒い文字）が入っている
    assert!(p.image.rgba.chunks(4).any(|px| px[0] < 40));
    // 文字だけのページでも失敗しない
    let p = d.render(0, &o)?;
    assert!(p.image.width >= 490);
    Ok(())
}

#[test]
fn outline_tree() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let o = d.outline()?;
    assert_eq!(OutlineEntry::count(&o), 4);
    assert_eq!(o.len(), 2);
    assert_eq!(o[0].label, "Chapter 1");
    let dest = o[0].dest.ok_or(Error::Empty)?;
    assert_eq!(dest.page, 0);
    // y=700（下から）→ 上から 92
    assert!(near(dest.y.ok_or(Error::Empty)?, 92.0, 0.5), "{dest:?}");
    assert_eq!(o[0].children[1].label, "節 1.2");
    assert_eq!(o[0].children[1].dest.map(|d| d.page), Some(1));
    assert_eq!(o[1].label, "第二章");
    assert_eq!(o[1].dest.map(|d| (d.page, d.y)), Some((2, None)));
    Ok(())
}

#[test]
fn links_internal_and_external() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let l = d.links(0)?;
    assert_eq!(l.len(), 2);
    let r = l[0].rect;
    assert!(near(r.x, 72.0, 0.1) && near(r.y, 172.0, 0.1), "{r:?}");
    assert!(
        near(r.width, 200.0, 0.1) && near(r.height, 20.0, 0.1),
        "{r:?}"
    );
    match &l[0].target {
        LinkTarget::Dest(dst) => {
            assert_eq!(dst.page, 2);
            // 高さ 400 のページの y=350 → 上から 50
            assert!(near(dst.y.unwrap_or(-1.0), 50.0, 0.5), "{dst:?}");
        }
        t => panic!("{t:?}"),
    }
    assert_eq!(
        l[1].target,
        LinkTarget::Uri("https://example.com/a?b=1".into())
    );
    assert!(d.links(2)?.is_empty());
    Ok(())
}

#[test]
fn rotated_and_offset_pages_use_display_coordinates() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    // /Rotate 90: 横 200×縦 100 のページが 100×200 で表示される。PDF の (10,10)-(60,30) は
    // 時計回りに 90 度回ると、左上から x=10..30、y=10..60
    let l = d.links(3)?;
    assert_eq!(l.len(), 1);
    let r = l[0].rect;
    assert!(
        near(r.x, 10.0, 0.1)
            && near(r.y, 10.0, 0.1)
            && near(r.width, 20.0, 0.1)
            && near(r.height, 50.0, 0.1),
        "{r:?}"
    );
    assert!(matches!(
        l[0].target,
        LinkTarget::Dest(Dest { page: 0, .. })
    ));
    // MediaBox の原点が (100, 200): 文字 (110, 260) → 左から 10、上から 500-260=240 がベースライン
    let t = d.page_text(4)?;
    assert!(t.text.starts_with("Offset"), "{:?}", t.text);
    let o = t.chars[0].rect;
    assert!(near(o.x, 10.0, 2.0), "{o:?}");
    assert!(
        o.y > 225.0 && o.y < 240.0 && o.bottom() > 238.0 && o.bottom() < 246.0,
        "{o:?}"
    );
    Ok(())
}

#[test]
fn page_labels() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let l: Vec<Option<&str>> = d.page_labels()?.iter().map(|s| s.as_deref()).collect();
    assert_eq!(
        l,
        vec![Some("i"), Some("ii"), Some("1"), Some("2"), Some("付録-1")]
    );
    assert_eq!(d.page_label(4)?.as_deref(), Some("付録-1"));
    let d2 = open_sample()?;
    assert_eq!(d2.page_label(1)?.as_deref(), Some("ii"));
    assert_eq!(d2.page_label(1)?.as_deref(), Some("ii"));
    // ラベルの無い PDF
    let plain = PdfDoc::from_bytes(
        testpdf::build(&Doc {
            pages: vec![Page::new(100.0, 100.0)],
            ..Doc::default()
        }),
        &OpenOptions::default(),
    )?;
    assert_eq!(plain.page_label(0)?, None);
    Ok(())
}

#[test]
fn text_and_char_boxes() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let t = d.page_text(0)?;
    assert!(
        t.text.starts_with("Hello PDF World\nSecond line here"),
        "{:?}",
        t.text
    );
    assert_eq!(t.chars.len(), t.text.chars().count());
    assert_eq!(d.page_plain_text(0)?, t.text);
    // 'H' はベースライン 700（上から 92）、24 点
    let h = t.chars[0].rect;
    assert!(near(h.x, 72.0, 2.0), "{h:?}");
    assert!(
        h.y > 60.0 && h.y < 92.0 && h.bottom() > 92.0 && h.bottom() < 102.0,
        "{h:?}"
    );
    // 語の間の空白は PDFium が補ったもの（矩形なし）または文字
    let space = t.text.chars().position(|c| c == ' ').ok_or(Error::Empty)?;
    assert!(t.chars[space].generated || !t.chars[space].rect.is_empty());
    assert_eq!(t.char_at(h.x + 1.0, h.y + h.height / 2.0), Some(0));
    // 日本語（ToUnicode で戻す）
    let j = d.page_text(1)?;
    assert!(
        j.text.contains("吾輩は猫で") && j.text.contains("ある。名前は"),
        "{:?}",
        j.text
    );
    assert_eq!(j.chars.len(), j.text.chars().count());
    Ok(())
}

#[test]
fn search_nfkc_and_line_breaks() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let idx = d.text_index()?;
    assert!(idx.errors.is_empty(), "{:?}", idx.errors);
    // 行をまたぐ日本語
    let h = d.search(&idx, "猫である", 10, 3)?;
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].page, 1);
    assert_eq!(h[0].rects.len(), 2, "{:?}", h[0]);
    // 全角・大文字小文字の同一視
    let h = d.search(&idx, "ｈｅｌｌｏ", 10, 3)?;
    assert_eq!((h.len(), h[0].page, h[0].matched.as_str()), (1, 0, "Hello"));
    assert_eq!(h[0].rects.len(), 1);
    let r = h[0].rects[0];
    assert!(near(r.x, 72.0, 2.0) && r.width > 40.0, "{r:?}");
    assert_eq!(d.search(&idx, "SECOND LINE", 10, 0)?.len(), 1);
    assert!(d.search(&idx, "見つからない", 10, 0)?.is_empty());
    assert_eq!(idx.search("e", 2, 0).len(), 2);
    Ok(())
}

#[test]
fn annotations_list() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let a = d.annotations(1)?;
    let kinds: Vec<&str> = a.iter().map(|a| a.kind.as_str()).collect();
    assert_eq!(kinds, vec!["Text", "Highlight", "Square"]);
    assert_eq!(a[0].contents.as_deref(), Some("メモ"));
    assert_eq!(a[0].author.as_deref(), Some("ikotera"));
    assert_eq!(a[0].color.map(|c| [c[0], c[1], c[2]]), Some([255, 255, 0]));
    assert!(near(a[0].rect.x, 400.0, 0.1) && near(a[0].rect.y, 842.0 - 720.0, 0.1));
    assert_eq!(a[1].quads.len(), 1);
    let q = a[1].quads[0];
    assert!(near(q.x, 72.0, 0.1) && near(q.y, 122.0, 0.1) && near(q.width, 100.0, 0.1));
    assert!(!a[2].hidden);
    // リンクも注釈として並ぶ
    assert_eq!(
        d.annotations(0)?
            .iter()
            .filter(|a| a.kind == "Link")
            .count(),
        2
    );
    Ok(())
}

#[test]
fn password_protected() -> Result<()> {
    need_pdfium!();
    let bytes = testpdf::build(&Doc {
        pages: vec![Page::new(200.0, 200.0).text(20.0, 100.0, 12.0, "Secret text")],
        encrypt: Some(("open sesame".into(), "owner".into())),
        ..Doc::default()
    });
    match PdfDoc::from_bytes(bytes.clone(), &OpenOptions::default()) {
        Err(Error::Password(m)) => assert!(m.contains("要る"), "{m}"),
        other => panic!("{other:?}"),
    }
    match PdfDoc::from_bytes(bytes.clone(), &OpenOptions::with_password("wrong")) {
        Err(Error::Password(m)) => assert!(m.contains("違う"), "{m}"),
        other => panic!("{other:?}"),
    }
    let d = PdfDoc::from_bytes(bytes, &OpenOptions::with_password("open sesame"))?;
    assert_eq!(d.page_count(), 1);
    assert!(d.page_plain_text(0)?.contains("Secret text"));
    Ok(())
}

#[test]
fn broken_pdfs_do_not_panic() -> Result<()> {
    need_pdfium!();
    let o = OpenOptions::default();
    assert!(matches!(
        PdfDoc::from_bytes(b"hello, not a pdf".to_vec(), &o),
        Err(Error::Corrupt(_))
    ));
    assert!(PdfDoc::from_bytes(Vec::new(), &o).is_err());
    let good = testpdf::build(&sample());
    // 途中で切る・中身を壊す: 失敗するか、開けても描画・文字・しおりで panic しない
    let mut variants = Vec::new();
    for cut in [10, good.len() / 3, good.len() / 2, good.len() - 40] {
        variants.push(good[..cut].to_vec());
    }
    let mut flipped = good.clone();
    for i in (200..flipped.len()).step_by(97) {
        flipped[i] ^= 0x5a;
    }
    variants.push(flipped);
    for v in variants {
        if let Ok(d) = PdfDoc::from_bytes(v, &o) {
            for i in 0..d.page_count() {
                let _ = d.render(i, &RenderOptions::width(64));
                let _ = d.page_text(i);
                let _ = d.links(i);
                let _ = d.annotations(i);
            }
            let _ = d.outline();
            let _ = d.page_labels();
        }
    }
    // 上限
    let small = OpenOptions {
        max_pages: 2,
        ..OpenOptions::default()
    };
    assert!(matches!(
        PdfDoc::from_bytes(good, &small),
        Err(Error::Limit(_))
    ));
    Ok(())
}

#[test]
fn open_from_storage_and_file() -> Result<()> {
    need_pdfium!();
    let dir = std::env::temp_dir().join(format!("tv-pdf-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("見本.pdf");
    std::fs::write(&path, testpdf::build(&sample()))?;
    let r = (|| -> Result<()> {
        let s = LocalStorage::new(&dir);
        let d = PdfDoc::open(&s, "見本.pdf", &OpenOptions::default())?;
        assert_eq!(d.page_count(), 5);
        assert!(d.page_plain_text(1)?.contains("猫"));
        let d2 = PdfDoc::open_local(&path, &OpenOptions::default())?;
        assert_eq!(d2.outline()?.len(), 2);
        assert!(is_pdf_local(&path));
        assert!(matches!(
            PdfDoc::open(&s, "../x.pdf", &OpenOptions::default()),
            Err(Error::InvalidPath(_))
        ));
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    r
}

#[test]
fn many_threads_share_one_pdfium_thread() -> Result<()> {
    need_pdfium!();
    let d = Arc::new(open_sample()?);
    let handles: Vec<_> = (0..8)
        .map(|k| {
            let d = Arc::clone(&d);
            std::thread::spawn(move || -> Result<(u32, usize)> {
                let p = d.render(k % 5, &RenderOptions::width(300))?;
                let t = d.page_text(k % 5)?;
                Ok((p.image.width, t.chars.len()))
            })
        })
        .collect();
    for h in handles {
        let (w, _) = h.join().map_err(|_| Error::Cancelled)??;
        assert_eq!(w, 300);
    }
    // 閉じた文書と開いている文書が混ざっても動く
    let other = open_sample()?;
    drop(d);
    assert_eq!(other.render(0, &RenderOptions::width(50))?.image.width, 50);
    Ok(())
}

// ---------------------------------------------------------------------------
// tv-core のライブラリに渡す仕組み（S4）

#[test]
fn handler_reads_meta_and_renders_cover_for_the_library() -> Result<()> {
    use tv_core::inspect::{self, BookFormat, PdfHandler};
    need_pdfium!();
    let dir = std::env::temp_dir().join(format!("tv-pdf-handler-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("a.pdf"), testpdf::build(&sample()))?;
    let mut locked = sample();
    locked.encrypt = Some(("user".into(), "owner".into()));
    std::fs::write(dir.join("locked.pdf"), testpdf::build(&locked))?;
    let s: Arc<dyn tv_core::storage::Storage> = Arc::new(LocalStorage::new(&dir));
    let h = PdfiumHandler::default();
    let m = h.inspect(s.as_ref(), "a.pdf")?;
    assert_eq!((m.title.as_deref(), m.pages), (Some("テスト文書"), 5));
    let info = inspect::inspect(s.clone(), "a.pdf", BookFormat::Pdf, Some(&h))?;
    assert_eq!(info.pages, Some(5));
    // 1 ページ目（612×792 点）を長い辺 512 に
    let img =
        inspect::cover_image(s.clone(), "a.pdf", BookFormat::Pdf, 512, Some(&h))?.expect("表紙");
    assert_eq!(img.height, 512);
    assert!((img.width as i32 - 396).abs() <= 1, "{}", img.width);
    // パスワード付きは「表紙なし」、情報は失敗（ライブラリには理由つきで載る）
    assert!(
        inspect::cover_image(s.clone(), "locked.pdf", BookFormat::Pdf, 512, Some(&h))?.is_none()
    );
    assert!(matches!(
        h.inspect(s.as_ref(), "locked.pdf"),
        Err(Error::Password(_))
    ));
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

// ---------------------------------------------------------------------------
// S8: 読書の窓で使うもの

#[test]
fn rects_merge_vertical_columns_and_make_anchors() {
    // 縦書き: 右の列（x=100）に 3 文字、左の列（x=80）に 2 文字。文字は下へ並ぶ
    let r = |x: f32, y: f32| CharBox {
        rect: RectF {
            x,
            y,
            width: 14.0,
            height: 12.0,
        },
        generated: false,
    };
    let t = PageText {
        page: 3,
        text: "吾輩は\n猫で".into(),
        chars: vec![
            r(100.0, 10.0),
            r(100.0, 22.0),
            r(100.0, 34.0),
            CharBox::default(),
            r(80.0, 10.0),
            r(80.0, 22.0),
        ],
    };
    let rs = t.rects_for(0, 6);
    assert_eq!(rs.len(), 2, "{rs:?}");
    assert_eq!((rs[0].x, rs[0].y, rs[0].height), (100.0, 10.0, 36.0));
    assert_eq!((rs[1].x, rs[1].height), (80.0, 24.0));
    assert_eq!(t.slice(1, 5), "輩は\n猫");
    match t.anchor(1, 5) {
        Some(tv_core::record::HighlightAnchor::Pdf {
            page,
            start,
            end,
            rects,
        }) => {
            assert_eq!((page, start, end, rects.len()), (3, 1, 5, 2));
            assert_eq!(rects[0], [100.0, 22.0, 14.0, 24.0]);
        }
        other => panic!("{other:?}"),
    }
    assert!(t.anchor(4, 4).is_none());
    let at = t.text_at(105.0, 25.0, 2).expect("文字の上");
    assert_eq!(
        (at.index, at.ch, at.context.as_str(), at.offset),
        (1, '輩', "吾輩は\n", 1)
    );
    assert!(t.text_at(5.0, 5.0, 2).is_none());
}

#[test]
fn search_index_grows_page_by_page() {
    let mut idx = PdfTextIndex::default();
    assert!(idx.is_empty());
    idx.push("first page".into());
    assert_eq!(idx.search("猫", 10, 0).len(), 0);
    idx.push("吾輩は猫である".into());
    assert_eq!(idx.len(), 2);
    let h = idx.search("猫", 10, 1);
    assert_eq!((h.len(), h[0].page, h[0].char_offset), (1, 1, 3));
}

#[test]
fn vertical_japanese_text_keeps_column_order() -> Result<()> {
    need_pdfium!();
    let page = Page::new(300.0, 400.0)
        .vtext(250.0, 380.0, 20.0, "吾輩は猫")
        .vtext(220.0, 380.0, 20.0, "である");
    let doc = Doc {
        pages: vec![page],
        ..Doc::default()
    };
    let d = PdfDoc::from_bytes(testpdf::build(&doc), &OpenOptions::default())?;
    let t = d.page_text(0)?;
    let plain: String = t.text.chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(plain, "吾輩は猫である", "{:?}", t.text);
    // 右の列が先、列の中は上から下
    let first = t.chars.iter().position(|c| !c.generated).expect("文字");
    let a = t.chars[first].rect;
    let b = t.chars[first + 1].rect;
    assert!(b.y > a.y && (b.x - a.x).abs() < 2.0, "{a:?} {b:?}");
    let rs = t.rects_for(0, t.chars.len());
    assert_eq!(rs.len(), 2, "{rs:?}");
    assert!(
        rs[0].x > rs[1].x && rs[0].height > rs[0].width * 2.0,
        "{rs:?}"
    );
    // 検索は列をまたいでも当たる
    let idx = d.text_index()?;
    assert_eq!(idx.search("猫である", 10, 0).len(), 1);
    Ok(())
}

#[test]
fn region_rendering_and_label_ranges() -> Result<()> {
    need_pdfium!();
    let d = open_sample()?;
    let full = d.render(2, &RenderOptions::width(600))?;
    let r = tv_core::crop::Rect {
        x: 100,
        y: 200,
        width: 120,
        height: 80,
    };
    let part = d.render_region(
        2,
        full.image.width,
        full.image.height,
        r,
        &RenderOptions::default(),
    )?;
    assert_eq!((part.width, part.height), (120, 80));
    // 範囲の描画は、全体の描画の同じ所と同じ画素
    let px = |img: &tv_core::img::DecodedImage, x: u32, y: u32| {
        let i = ((y * img.width + x) * 4) as usize;
        img.rgba[i..i + 3].to_vec()
    };
    let mut same = 0;
    for (x, y) in [(10, 10), (60, 40), (110, 70), (5, 75)] {
        if px(&part, x, y) == px(&full.image, r.x + x, r.y + y) {
            same += 1;
        }
    }
    assert!(same >= 3, "{same}");
    assert!(
        d.render_region(
            2,
            600,
            800,
            tv_core::crop::Rect {
                x: 700,
                y: 0,
                width: 5,
                height: 5
            },
            &RenderOptions::default()
        )
        .is_err()
    );
    let small = RenderOptions {
        max_pixels: 100,
        ..RenderOptions::default()
    };
    assert!(matches!(
        d.render_region(2, 600, 800, r, &small),
        Err(Error::Limit(_))
    ));
    assert_eq!(
        d.page_labels_range(1, 4)?,
        vec![Some("ii".to_string()), Some("1".into()), Some("2".into())]
    );
    assert!(d.page_labels_range(9, 12)?.is_empty());
    Ok(())
}

#[test]
fn reading_order_puts_vertical_columns_right_to_left_and_bands_top_down() {
    // PDFium の返した順: 下の段の左の列「えお」・上の段の左の列「うい」…のように崩れた並び
    let c = |x: f32, y: f32| CharBox {
        rect: RectF {
            x,
            y,
            width: 10.0,
            height: 10.0,
        },
        generated: false,
    };
    let nl = CharBox {
        rect: RectF::default(),
        generated: true,
    };
    // 見出し（横書き）→ 上の段: 左列「さし」・右列「あい」→ 下の段: 右列「かき」
    let t = PageText {
        page: 0,
        text: "見出\nさし\nあい\nかき".into(),
        chars: vec![
            c(10.0, 0.0),
            c(20.0, 0.0),
            nl,
            c(30.0, 20.0),
            c(30.0, 30.0),
            nl,
            c(50.0, 20.0),
            c(50.0, 30.0),
            nl,
            c(50.0, 100.0),
            c(50.0, 110.0),
        ],
    };
    let n = t.chars.len();
    let r = t.into_reading_order();
    assert_eq!(r.text, "見出\nあい\nさし\nかき");
    assert_eq!(r.chars.len(), n);
    assert_eq!(r.chars[3].rect.x, 50.0);
    assert!(r.chars[5].generated);
    // 横書きだけのページはそのまま
    let h = PageText {
        page: 0,
        text: "ab\ncd".into(),
        chars: vec![c(0.0, 0.0), c(10.0, 0.0), nl, c(0.0, 20.0), c(10.0, 20.0)],
    };
    assert_eq!(h.clone().into_reading_order(), h);
}

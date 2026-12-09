//! 読書の窓の確認用の PDF を作る（S8。リポジトリには置かない。利用者の PDF には触れない）。
//!
//! ```text
//! cargo run --release -p tv-pdf --example make_sample_pdfs -- <出力フォルダ>
//! ```
//!
//! - `見本.pdf`: 12 ページ。しおり（入れ子）、ページラベル（前付けはローマ数字・本文は算用数字・付録は接頭辞）、
//!   目次のページから章へのリンク・外部のリンク・開かないリンク、注釈（メモ・ハイライト・四角形・テキスト）、
//!   日本語（埋め込みなしのフォント）、縦書きのページ、余白の多いページ（スキャンの本の形）
//! - `鍵付き.pdf`: パスワード `teraviewer` で開く 2 ページ（標準のセキュリティ ハンドラーの R2）
//!
//! 文章は夏目漱石「吾輩は猫である」の冒頭（著作権消滅）と自作の文。

#[path = "../src/testpdf.rs"]
mod testpdf;

use testpdf::{Doc, Outline, Page, pdf_string};

const NEKO: [&str; 6] = [
    "吾輩は猫である。名前はまだ無い。",
    "どこで生れたかとんと見当がつかぬ。",
    "何でも薄暗いじめじめした所でニャーニャー泣いていた事だけは記憶している。",
    "吾輩はここで始めて人間というものを見た。",
    "しかもあとで聞くとそれは書生という人間中で一番獰悪な種族であったそうだ。",
    "この書生というのは時々我々を捕えて煮て食うという話である。",
];

fn a4() -> Page {
    Page::new(595.0, 842.0)
}

fn main() -> std::io::Result<()> {
    let out = std::env::args().nth(1).unwrap_or_else(|| {
        eprintln!("使い方: make_sample_pdfs <出力フォルダ>");
        std::process::exit(2);
    });
    let dir = std::path::Path::new(&out);
    std::fs::create_dir_all(dir)?;

    let mut pages = Vec::new();
    // 0: 表紙（i）
    let mut p = a4()
        .text(150.0, 560.0, 34.0, "PDF Sample Book")
        .text(150.0, 500.0, 22.0, "PDF の見本の本")
        .text(150.0, 460.0, 12.0, "teraviewer S8");
    p.fills.push([150.0, 540.0, 300.0, 2.0]);
    pages.push(p);
    // 1: 目次（ii）。章へのリンク
    let mut p = a4().text(72.0, 760.0, 22.0, "目次");
    let toc = [
        ("第一章　吾輩は猫である", 3usize),
        ("第二章　縦書きのページ", 6),
        ("第三章　余白の多いページ", 8),
        ("付録", 11),
    ];
    for (k, (t, pg)) in toc.iter().enumerate() {
        let y = 700.0 - 40.0 * k as f32;
        p = p.text(90.0, y, 14.0, t);
        p.annots.push(format!(
            "<< /Type /Annot /Subtype /Link /Rect [86 {} 400 {}] /Border [0 0 0] /Dest [{{page:{pg}}} /XYZ 0 806 0] >>",
            y - 6.0,
            y + 16.0
        ));
    }
    pages.push(p);
    // 2: まえがき（iii）。外部のリンクと開かないリンク
    let mut p = a4()
        .text(72.0, 760.0, 18.0, "まえがき")
        .text(
            72.0,
            720.0,
            12.0,
            "この本は teraviewer の PDF の表示を確かめるための見本です。",
        )
        .text(
            72.0,
            700.0,
            12.0,
            "Links: https://www.aozora.gr.jp/ (open in the browser)",
        )
        .text(
            72.0,
            680.0,
            12.0,
            "This line has a link to a local file that must not open.",
        );
    p.annots.push(
        "<< /Type /Annot /Subtype /Link /Rect [110 695 290 712] /Border [0 0 0] /A << /S /URI /URI (https://www.aozora.gr.jp/) >> >>".into(),
    );
    p.annots.push(
        "<< /Type /Annot /Subtype /Link /Rect [72 675 420 692] /Border [0 0 0] /A << /S /Launch /F (calc.app) >> >>".into(),
    );
    pages.push(p);
    // 3〜5: 第一章（1〜3）。日本語の本文・注釈
    for k in 0..3 {
        let mut p = a4().text(
            72.0,
            780.0,
            18.0,
            if k == 0 {
                "第一章　吾輩は猫である"
            } else {
                "第一章（続き）"
            },
        );
        for line in 0..30 {
            let y = 740.0 - line as f32 * 22.0;
            p = p.text(72.0, y, 13.0, NEKO[(k * 3 + line) % NEKO.len()]);
        }
        p = p.text(290.0, 40.0, 10.0, &format!("{}", k + 1));
        if k == 0 {
            p.annots.push(format!(
                "<< /Type /Annot /Subtype /Text /Rect [500 735 520 755] /Contents {} /T (ikotera) /M (D:20261209083000+09'00') /C [1 0.85 0.2] >>",
                pdf_string("ここが書き出し。名前はまだ無い、が有名。")
            ));
            p.annots.push(format!(
                "<< /Type /Annot /Subtype /Highlight /Rect [70 714 280 734] /QuadPoints [72 732 278 732 72 716 278 716] /C [1 1 0] /T (ikotera) /Contents {} >>",
                pdf_string("有名な一文")
            ));
            p.annots.push(
                "<< /Type /Annot /Subtype /Square /Rect [70 560 300 600] /C [0.9 0.1 0.1] /BS << /W 1.5 >> >>".into(),
            );
            // 次の章へのリンク（本文の中）
            p = p.text(72.0, 70.0, 11.0, "→ 第二章へ（縦書き）");
            p.annots.push(
                "<< /Type /Annot /Subtype /Link /Rect [70 64 200 82] /Border [0 0 0] /Dest [{page:6} /Fit] >>".into(),
            );
        }
        pages.push(p);
    }
    // 6〜7: 第二章（4〜5）。縦書き（右の列から左へ）
    for k in 0..2 {
        let mut p = a4();
        let cols = [
            "第二章　縦書きのページ",
            NEKO[0],
            NEKO[1],
            "何でも薄暗いじめじめした所で",
            "ニャーニャー泣いていた事だけは",
            "記憶している。",
            NEKO[3],
            "しかもあとで聞くとそれは書生という",
            "人間中で一番獰悪な種族であったそうだ。",
        ];
        for (i, c) in cols.iter().enumerate() {
            let x = 520.0 - i as f32 * 40.0;
            p = p.vtext(x, 780.0, if i == 0 { 18.0 } else { 16.0 }, c);
        }
        p = p.text(290.0, 40.0, 10.0, &format!("{}", k + 4));
        if k == 0 {
            p.annots.push(format!(
                "<< /Type /Annot /Subtype /FreeText /Rect [60 80 300 120] /DA (/Helv 12 Tf 0 0 1 rg) /Contents {} /T (ikotera) >>",
                pdf_string("縦書きの PDF の選択は右の列から")
            ));
        }
        pages.push(p);
    }
    // 8〜10: 第三章（6〜8）。余白の多いページ（スキャンの本の形: 中身は中央、下にページ番号）
    for k in 0..3 {
        let mut p = a4();
        for line in 0..18 {
            let y = 600.0 - line as f32 * 18.0;
            p = p.text(150.0, y, 11.0, NEKO[(k + line) % NEKO.len()]);
        }
        p = p.text(290.0, 60.0, 9.0, &format!("{}", k + 6));
        pages.push(p);
    }
    // 11: 付録（付録-1）
    let p = a4()
        .text(72.0, 780.0, 18.0, "付録")
        .text(
            72.0,
            740.0,
            12.0,
            "Appendix: search for \"猫\" or \"Sample\" across pages.",
        )
        .text(72.0, 720.0, 12.0, "検索の確かめ: 吾輩は猫で")
        .text(72.0, 700.0, 12.0, "ある。（行をまたいでも当たる）");
    pages.push(p);

    let mut ch1 = Outline::new("第一章　吾輩は猫である", 3, Some(806.0));
    ch1.children = vec![
        Outline::new("書き出し", 3, Some(750.0)),
        Outline::new("続き", 4, Some(806.0)),
    ];
    let mut ch3 = Outline::new("第三章　余白の多いページ", 8, None);
    ch3.children = vec![Outline::new("三章の二", 9, None)];
    let doc = Doc {
        pages,
        outline: vec![
            Outline::new("表紙", 0, None),
            Outline::new("目次", 1, Some(806.0)),
            Outline::new("まえがき", 2, Some(806.0)),
            ch1,
            Outline::new("第二章　縦書きのページ", 6, None),
            ch3,
            Outline::new("付録", 11, Some(806.0)),
        ],
        // i, ii, iii, 1〜8, 付録-1
        page_labels: Some(
            "0 << /S /r >> 3 << /S /D >> 11 << /P <FEFF4ED89332002D> /S /D /St 1 >>".into(),
        ),
        title: Some("PDF の見本の本".into()),
        encrypt: None,
    };
    let bytes = testpdf::build(&doc);
    let a = dir.join("見本.pdf");
    std::fs::write(&a, &bytes)?;
    println!("{}: {} バイト", a.display(), bytes.len());

    let locked = Doc {
        pages: vec![
            a4().text(72.0, 760.0, 20.0, "Locked PDF").text(
                72.0,
                720.0,
                13.0,
                "鍵付きの PDF（パスワード: teraviewer）",
            ),
            a4().text(72.0, 760.0, 13.0, NEKO[0]),
        ],
        outline: Vec::new(),
        page_labels: None,
        title: None,
        encrypt: Some(("teraviewer".into(), "owner-s8".into())),
    };
    let bytes = testpdf::build(&locked);
    let b = dir.join("鍵付き.pdf");
    std::fs::write(&b, &bytes)?;
    println!("{}: {} バイト", b.display(), bytes.len());
    Ok(())
}

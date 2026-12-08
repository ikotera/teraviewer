//! 計測用の大きな PDF を作る（リポジトリには置かない。PLAN §11.2）。
//!
//! ```text
//! cargo run --release -p tv-pdf --example make_bench_pdf -- <出力.pdf> [ページ数=500] [ja|ascii]
//! ```
//!
//! A4 の各ページに英語と日本語（夏目漱石「吾輩は猫である」の冒頭。著作権消滅）の行を 40 行、
//! 10 ページごとに章のしおり（子に節）、ページラベル（前付けはローマ数字）、次のページへのリンク、
//! 10 ページごとにハイライトの注釈を入れる。日本語は埋め込みなしのフォントなので、PDFium は
//! ページを読み込むたびに代わりのフォントを探す（遅い側の条件）。`ascii` は日本語の行も英語にする。

#[path = "../src/testpdf.rs"]
mod testpdf;

use testpdf::{Doc, Outline, Page};

const JA: [&str; 4] = [
    "吾輩は猫である。名前はまだ無い。どこで生れたかとんと見当がつかぬ。",
    "何でも薄暗いじめじめした所でニャーニャー泣いていた事だけは記憶している。",
    "吾輩はここで始めて人間というものを見た。しかもあとで聞くとそれは書生という",
    "人間中で一番獰悪な種族であったそうだ。この書生というのは時々我々を捕えて",
];

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(out) = args.first() else {
        eprintln!("使い方: make_bench_pdf <出力.pdf> [ページ数=500] [ja|ascii]");
        std::process::exit(2);
    };
    let n: usize = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(500)
        .max(1);
    let ascii = args.get(2).is_some_and(|s| s == "ascii");
    let mut pages = Vec::with_capacity(n);
    let mut outline = Vec::new();
    for p in 0..n {
        let mut page = Page::new(595.0, 842.0).text(
            72.0,
            790.0,
            16.0,
            &format!("Chapter {} / page {}", p / 10 + 1, p + 1),
        );
        page.fills.push([72.0, 780.0, 451.0, 1.0]);
        for line in 0..40 {
            let y = 760.0 - line as f32 * 17.0;
            if line % 2 == 0 {
                page = page.text(
                    72.0,
                    y,
                    10.0,
                    &format!(
                        "Page {} line {}: The quick brown fox jumps over the lazy dog {}.",
                        p + 1,
                        line + 1,
                        (p * 40 + line) % 997
                    ),
                );
            } else {
                let ja = JA[(p + line) % JA.len()];
                let en = "Ascii-only line: pack my box with five dozen liquor jugs.";
                page = page.text(72.0, y, 12.0, if ascii { en } else { ja });
            }
        }
        if p + 1 < n {
            page.annots.push(format!(
                "<< /Type /Annot /Subtype /Link /Rect [480 40 523 60] /Border [0 0 0] /Dest [{{page:{}}} /XYZ 0 842 0] >>",
                p + 1
            ));
        }
        if p == 0 {
            page.annots.push(
                "<< /Type /Annot /Subtype /Link /Rect [72 40 300 60] /Border [0 0 0] /A << /S /URI /URI (https://www.aozora.gr.jp/) >> >>".into(),
            );
        }
        if p % 10 == 3 {
            page.annots.push(
                "<< /Type /Annot /Subtype /Highlight /Rect [70 740 400 762] /QuadPoints [72 760 400 760 72 742 400 742] /C [1 1 0] /Contents (bench) >>".into(),
            );
        }
        if p % 10 == 0 {
            let mut ch = Outline::new(&format!("第{}章", p / 10 + 1), p, Some(806.0));
            if p + 5 < n {
                ch.children.push(Outline::new(
                    &format!("第{}章の節", p / 10 + 1),
                    p + 5,
                    Some(600.0),
                ));
            }
            outline.push(ch);
        }
        pages.push(page);
    }
    let doc = Doc {
        pages,
        outline,
        page_labels: Some(if n > 4 {
            "0 << /S /r >> 4 << /S /D >>".into()
        } else {
            "0 << /S /r >>".into()
        }),
        title: Some("計測用の PDF".into()),
        encrypt: None,
    };
    let bytes = testpdf::build(&doc);
    std::fs::write(out, &bytes)?;
    println!("{out}: {n} ページ、{} バイト", bytes.len());
    Ok(())
}

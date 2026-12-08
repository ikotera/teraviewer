//! 計測用の大きな EPUB 3（縦書き・ルビ入りの日本語の章を多数）を作る（PLAN §11.2）。
//!
//! ```text
//! cargo run --release -p tv-core --example make_bench_epub -- <出力.epub> [章=100] [1 章の字数=10000]
//! ```
//!
//! リポジトリには置かない。スクラッチに作り、計測が終わったら消す。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;

/// 決まった並びの日本語の文（漢字・かな・ルビ・句読点）。
const WORDS: [&str; 12] = [
    "ある日の",
    "暮方の事である。",
    "一人の",
    "<ruby>下人<rt>げにん</rt></ruby>が、",
    "<ruby>羅生門<rt>らしょうもん</rt></ruby>の下で",
    "雨やみを待っていた。",
    "広い門の下には、",
    "この男のほかに誰もいない。",
    "ただ、所々",
    "<ruby>丹塗<rt>にぬり</rt></ruby>の剥げた、",
    "大きな円柱に、",
    "蟋蟀が一匹とまっている。",
];

fn chapter(n: usize, chars: usize) -> String {
    let mut body = String::new();
    let mut count = 0usize;
    let mut k = n;
    let mut para = 0usize;
    while count < chars {
        body.push_str(&format!("<p id=\"c{n}p{para}\">　"));
        for _ in 0..12 {
            let w = WORDS[k % WORDS.len()];
            k = k.wrapping_mul(31).wrapping_add(7);
            body.push_str(w);
            // ルビの読みを除いた字数を数える
            let plain: String = w
                .replace("<ruby>", "")
                .replace("</ruby>", "")
                .split("<rt>")
                .map(|s| s.split("</rt>").last().unwrap_or(""))
                .collect();
            count += plain.chars().count();
        }
        body.push_str("</p>\n");
        para += 1;
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="ja" class="vrtl">
<head><meta charset="UTF-8"/><title>第{n}章</title><link rel="stylesheet" type="text/css" href="../style/book.css"/></head>
<body><h1 id="h{n}">第{n}章</h1>
{body}</body></html>"#
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = args.first().expect("出力の EPUB のパス");
    let chapters: usize = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(100);
    let chars: usize = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(10_000);

    let file = std::fs::File::create(out).unwrap();
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("mimetype", stored).unwrap();
    zip.write_all(b"application/epub+zip").unwrap();
    zip.start_file("META-INF/container.xml", deflated).unwrap();
    zip.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();
    let mut manifest = String::new();
    let mut spine = String::new();
    let mut nav = String::new();
    for i in 1..=chapters {
        manifest.push_str(&format!(
            "<item id=\"c{i}\" href=\"text/ch{i:03}.xhtml\" media-type=\"application/xhtml+xml\"/>\n"
        ));
        spine.push_str(&format!("<itemref idref=\"c{i}\"/>\n"));
        nav.push_str(&format!(
            "<li><a href=\"text/ch{i:03}.xhtml\">第{i}章</a></li>\n"
        ));
    }
    zip.start_file("OEBPS/content.opf", deflated).unwrap();
    write!(
        zip,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid" xml:lang="ja">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="uid">urn:uuid:bench-epub</dc:identifier>
<dc:title>計測用の本</dc:title><dc:creator>teraviewer</dc:creator><dc:language>ja</dc:language>
<meta property="dcterms:modified">2026-12-09T00:00:00Z</meta></metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="css" href="style/book.css" media-type="text/css"/>
{manifest}</manifest>
<spine page-progression-direction="rtl">
{spine}</spine>
</package>"#
    )
    .unwrap();
    zip.start_file("OEBPS/nav.xhtml", deflated).unwrap();
    write!(
        zip,
        r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>目次</title></head>
<body><nav epub:type="toc"><ol>
{nav}</ol></nav></body></html>"#
    )
    .unwrap();
    zip.start_file("OEBPS/style/book.css", deflated).unwrap();
    zip.write_all(b".vrtl { writing-mode: vertical-rl; -epub-writing-mode: vertical-rl; }\n")
        .unwrap();
    let mut total = 0usize;
    for i in 1..=chapters {
        let c = chapter(i, chars);
        total += c.len();
        zip.start_file(format!("OEBPS/text/ch{i:03}.xhtml"), deflated)
            .unwrap();
        zip.write_all(c.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    println!(
        "{out}: {chapters} 章、1 章あたり約 {chars} 字、XHTML の合計 {:.1} MiB",
        total as f64 / (1024.0 * 1024.0)
    );
}

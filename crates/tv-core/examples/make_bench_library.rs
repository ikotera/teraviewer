//! 計測用の本の束（EPUB・画像の zip・PDF を混ぜた小さな本を多数）を作る（PLAN §11.2）。
//!
//! ```text
//! cargo run --release -p tv-core --example make_bench_library -- <出力フォルダ> [冊数=1000]
//! ```
//!
//! 4 割を EPUB（表紙の JPEG 600×900 つき）、4 割を zip（JPEG 600×900 を 3 枚）、2 割を PDF（1 ページ）にし、著者ごとの
//! フォルダ（50 冊ずつ）に置く。リポジトリには置かない。スクラッチに作り、計測が終わったら消す。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Cursor, Write};
use std::path::Path;

fn jpeg(w: u16, h: u16, seed: u32) -> Vec<u8> {
    let mut px = Vec::with_capacity(w as usize * h as usize * 3);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            px.extend_from_slice(&[
                ((x * 3 + seed) % 256) as u8,
                ((y * 5) % 256) as u8,
                ((x + y + seed) % 256) as u8,
            ]);
        }
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(&px, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

fn epub(i: usize, author: &str) -> Vec<u8> {
    let opf = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">urn:uuid:bench-{i}</dc:identifier><dc:title>計測の本 第{i}巻</dc:title>
<dc:creator>{author}</dc:creator><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/>
<item id="cover" href="cover.jpg" media-type="image/jpeg" properties="cover-image"/>
</manifest>
<spine page-progression-direction="rtl"><itemref idref="c1"/></spine>
</package>"##
    );
    let nav = r##"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="toc"><ol><li><a href="c1.xhtml">一</a></li></ol></nav></body></html>"##;
    let c1 = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><p>{}</p></body></html>"##,
        "吾輩は猫である。名前はまだ無い。".repeat(50)
    );
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    w.start_file("mimetype", stored).unwrap();
    w.write_all(b"application/epub+zip").unwrap();
    for (name, data, opt) in [
        (
            "META-INF/container.xml",
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.to_vec(),
            deflated,
        ),
        ("OEBPS/content.opf", opf.into_bytes(), deflated),
        ("OEBPS/nav.xhtml", nav.as_bytes().to_vec(), deflated),
        ("OEBPS/c1.xhtml", c1.into_bytes(), deflated),
        ("OEBPS/cover.jpg", jpeg(600, 900, i as u32), stored),
    ] {
        w.start_file(name, opt).unwrap();
        w.write_all(&data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn cbz(i: usize) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for p in 0..3 {
        w.start_file(format!("{:03}.jpg", p + 1), stored).unwrap();
        w.write_all(&jpeg(600, 900, (i * 3 + p) as u32)).unwrap();
    }
    // 模様の種は 256 で一巡するので、冊ごとに違う中身にする（同じ中身は同じ書籍 ID になる）
    w.start_file("id.txt", stored).unwrap();
    w.write_all(format!("bench {i}").as_bytes()).unwrap();
    w.finish().unwrap().into_inner()
}

fn pdf(i: usize) -> Vec<u8> {
    let content = format!("BT /F1 36 Tf 72 700 Td (Bench book {i}) Tj ET\n");
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R \
         /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_string(),
        format!(
            "<< /Length {} >>\nstream\n{content}endstream",
            content.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        format!("<< /Title (PDF Bench {i}) /Author (Bench Author) >>"),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (k, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", k + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(args.first().expect("出力フォルダ"));
    let n: usize = args.get(1).map_or(1000, |s| s.parse().expect("冊数"));
    let mut total = 0u64;
    let mut kinds = [0usize; 3];
    for i in 0..n {
        let author = format!("著者{:02}", i / 50);
        let dir = root.join(&author);
        std::fs::create_dir_all(&dir).unwrap();
        let (name, data, k) = match i % 5 {
            0 | 1 => (format!("本{i:04}.epub"), epub(i, &author), 0),
            2 | 3 => (format!("漫画{i:04}.cbz"), cbz(i), 1),
            _ => (format!("資料{i:04}.pdf"), pdf(i), 2),
        };
        kinds[k] += 1;
        total += data.len() as u64;
        std::fs::write(dir.join(name), data).unwrap();
    }
    println!(
        "{n} 冊（EPUB {}・zip {}・PDF {}）、合計 {total} バイトを {} に作った",
        kinds[0],
        kinds[1],
        kinds[2],
        root.display()
    );
}

//! 計測用の大きな zip（4K の JPEG を数百枚、無圧縮で格納）を作る（PLAN §11.2）。
//!
//! ```text
//! cargo run --release -p tv-core --example make_bench_zip -- <出力.zip> [枚数=300] [幅=3840] [高さ=2160] [品質=92]
//! ```
//!
//! リポジトリには置かない。スクラッチに作り、計測が終わったら消す。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::sync::mpsc;

fn page(w: u16, h: u16, seed: u32, quality: u8) -> Vec<u8> {
    // なめらかな模様＋細かいノイズ（実物の漫画・写真の JPEG に近い大きさにするため）
    let mut s = seed.wrapping_mul(2_654_435_761).max(1);
    let mut px = Vec::with_capacity(w as usize * h as usize * 3);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let n = (s & 0x0F) as u8;
            let r = ((x / 7 + seed * 13) as u8).wrapping_add(n);
            let g = ((y / 5 + x / 11) as u8).wrapping_add(n / 2);
            let b = (((x ^ y) / 9 + seed) as u8).wrapping_sub(n);
            px.extend_from_slice(&[r, g, b]);
        }
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, quality)
        .encode(&px, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = args.first().expect("出力の zip のパス");
    let count: u32 = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(300);
    let w: u16 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(3840);
    let h: u16 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(2160);
    let q: u8 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(92);

    // 4 本のスレッドで JPEG を作り、順番に zip へ書く
    let (tx, rx) = mpsc::sync_channel::<(u32, Vec<u8>)>(8);
    let threads = 4u32;
    let handles: Vec<_> = (0..threads)
        .map(|t| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut i = t;
                while i < count {
                    tx.send((i, page(w, h, i, q))).unwrap();
                    i += threads;
                }
            })
        })
        .collect();
    drop(tx);
    let file = std::fs::File::create(out).unwrap();
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(false);
    let mut pending = std::collections::BTreeMap::new();
    let mut next = 0u32;
    let mut total = 0usize;
    for (i, data) in rx {
        pending.insert(i, data);
        while let Some(data) = pending.remove(&next) {
            zip.start_file(format!("page_{:04}.jpg", next + 1), opts)
                .unwrap();
            zip.write_all(&data).unwrap();
            total += data.len();
            next += 1;
        }
    }
    for h in handles {
        h.join().unwrap();
    }
    zip.finish().unwrap();
    println!(
        "{out}: {count} 枚、JPEG の合計 {:.1} MiB",
        total as f64 / (1024.0 * 1024.0)
    );
}

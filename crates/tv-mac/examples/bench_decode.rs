//! 計測用: 本のページを tv-core（jpeg-decoder 等）と tv-mac（ImageIO）で、同じ枠に縮小しながら復号して比べる（S6）。
//!
//! ```text
//! cargo run --release -p tv-mac --example bench_decode -- <本> <core|mac> [枚数=10] [幅=828] [高さ=1472]
//! ```
//! メモリのピークは `/usr/bin/time -l` で見る。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Instant;

use tv_core::img::DecodeOptions;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let path = std::path::PathBuf::from(&a[0]);
    let mode = a.get(1).map_or("core", String::as_str).to_string();
    let n: usize = a.get(2).and_then(|v| v.parse().ok()).unwrap_or(10);
    let w: u32 = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(828);
    let h: u32 = a.get(4).and_then(|v| v.parse().ok()).unwrap_or(1472);
    let mut book = tv_core::book::open_local(&path, tv_core::book::Limits::default()).unwrap();
    let opts = DecodeOptions::fit(w, h);
    let mut times = Vec::new();
    for i in 0..n.min(book.len()) {
        let bytes = book.read_page(i).unwrap();
        let t = Instant::now();
        let img = if mode == "mac" {
            tv_mac::decode(&bytes, &opts).unwrap()
        } else {
            tv_core::img::decode(&bytes, &opts).unwrap()
        };
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        assert!(img.width <= w && img.height <= h);
        if i == 0 {
            println!("{}×{}", img.width, img.height);
        }
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{mode}: 中央値 {:.1} ms（{} 枚、最小 {:.1}、最大 {:.1}）",
        times[times.len() / 2],
        times.len(),
        times[0],
        times[times.len() - 1]
    );
}

//! 確認・計測用の漫画風の本（S6）を作る: 白い余白とページ番号のある縦長のページ、コマ割りの枠と網かけ、
//! ところどころに見開き済みの横長のページ。フォルダに JPEG を書く（zip・rar・HEIC は呼ぶ側が `zip`・`rar`・`sips` で作る）。
//!
//! ```text
//! cargo run --release -p tv-core --example make_bench_comic -- <出力フォルダ> [枚数=40] [幅=1600] [高さ=2400] [横長の間隔=9]
//! ```
//!
//! 横長のページは `横長の間隔` ごと（0 なら作らない）に、幅を 2 倍にして作る。リポジトリには置かない。
#![allow(clippy::unwrap_used, clippy::expect_used)]

fn page(w: u32, h: u32, seed: u32, wide: bool) -> Vec<u8> {
    let mut s = seed.wrapping_mul(2_654_435_761).max(1);
    let mut px = vec![255u8; (w * h * 3) as usize];
    // 余白（上下 7%、左右 9%）の内側に、コマ（3 段、段ごとに 1〜2 コマ）
    let (mx, my) = (w * 9 / 100, h * 7 / 100);
    let (iw, ih) = (w - 2 * mx, h - 2 * my);
    let rows = 3;
    let gap = (w / 80).max(4);
    let line = (w / 400).max(2);
    for r in 0..rows {
        let y0 = my + r * ih / rows + gap / 2;
        let y1 = my + (r + 1) * ih / rows - gap / 2;
        let cols = if (seed + r).is_multiple_of(3) { 1 } else { 2 };
        for c in 0..cols {
            let x0 = mx + c * iw / cols + gap / 2;
            let x1 = mx + (c + 1) * iw / cols - gap / 2;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * w + x) * 3) as usize;
                    let border = x < x0 + line || x >= x1 - line || y < y0 + line || y >= y1 - line;
                    let v = if border {
                        20
                    } else {
                        s ^= s << 13;
                        s ^= s >> 17;
                        s ^= s << 5;
                        // 網かけ（斜めの縞）と、なめらかな濃淡、少しのノイズ
                        let stripe: i32 = if ((x + y + seed * 7) / (w / 60 + 1)).is_multiple_of(2) {
                            30
                        } else {
                            0
                        };
                        let shade = ((x - x0) * 120 / (x1 - x0).max(1)) as i32;
                        (235 - shade - stripe + (s & 7) as i32).clamp(0, 255) as u8
                    };
                    px[i] = v;
                    px[i + 1] = v;
                    px[i + 2] = if wide { v.saturating_sub(25) } else { v };
                }
            }
        }
    }
    // ページ番号（下の余白の中央に小さな黒い印）
    let (nw, nh) = (w / 40, h / 90);
    let ny = h - my / 2 - nh / 2;
    for y in ny..ny + nh {
        for x in (w - nw) / 2..(w + nw) / 2 {
            let i = ((y * w + x) * 3) as usize;
            px[i] = 30;
            px[i + 1] = 30;
            px[i + 2] = 30;
        }
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 88)
        .encode(&px, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = std::path::PathBuf::from(args.first().expect("出力フォルダ"));
    let count: u32 = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(40);
    let w: u32 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(1600);
    let h: u32 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(2400);
    let every: u32 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(9);
    std::fs::create_dir_all(&out).unwrap();
    for i in 0..count {
        let wide = every > 0 && i > 0 && i % every == 0;
        let data = page(if wide { w * 2 } else { w }, h, i + 1, wide);
        std::fs::write(out.join(format!("p{:03}.jpg", i + 1)), data).unwrap();
    }
    println!("{count} 枚を {} に書いた", out.display());
}

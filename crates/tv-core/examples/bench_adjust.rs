//! 色調補正とフィルター（S9。`tv_core::adjust`）の時間を測る。
//!
//! 使い方: `cargo run --release -p tv-core --example bench_adjust [-- 回数]`
//! 画面に渡す大きさの RGBA（読書の窓の 1 ページ）に、補正の組み合わせごとに掛けた時間の中央値・最大を出す。
//! 画素は作った模様（紙・文字・網点・ノイズ）で、本のファイルは読まない。

use std::time::Instant;

use tv_core::adjust::{ImageAdjust, Mono, apply};

fn page(w: u32, h: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    let mut seed = 12345u32;
    for y in 0..h {
        for x in 0..w {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let noise = (seed >> 16) % 24;
            let ink = (x / 7 + y / 11) % 9 == 0;
            let tone = ((x / 3 + y / 3) % 4 == 0) && (y / 200) % 2 == 1;
            let base: [u8; 3] = if ink {
                [25, 22, 20]
            } else if tone {
                [120, 115, 100]
            } else {
                [238, 228, 200]
            };
            v.extend_from_slice(&[
                base[0].saturating_sub(noise as u8),
                base[1].saturating_sub(noise as u8),
                base[2].saturating_sub(noise as u8),
                255,
            ]);
        }
    }
    v
}

fn main() {
    let runs: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(15);
    let presets: [(&str, ImageAdjust); 6] = [
        (
            "tone",
            ImageAdjust {
                brightness: 10,
                contrast: 20,
                gamma: 10,
                temperature: -10,
                ..Default::default()
            },
        ),
        (
            "tone+sat",
            ImageAdjust {
                brightness: 10,
                contrast: 20,
                saturation: 30,
                ..Default::default()
            },
        ),
        (
            "white+gray",
            ImageAdjust {
                white: 80,
                mono: Mono::Gray,
                ..Default::default()
            },
        ),
        (
            "sharpen",
            ImageAdjust {
                sharpen: 50,
                ..Default::default()
            },
        ),
        (
            "denoise",
            ImageAdjust {
                denoise: 50,
                ..Default::default()
            },
        ),
        (
            "all",
            ImageAdjust {
                brightness: 10,
                contrast: 20,
                gamma: 10,
                saturation: 20,
                temperature: 10,
                sharpen: 50,
                denoise: 30,
                white: 80,
                mono: Mono::None,
            },
        ),
    ];
    // 単ページ（1100×800 の窓・倍率 2）、漫画の原寸、4K の窓いっぱい（2166×3851）
    for (w, h) in [(828u32, 1472u32), (1600, 2400), (2166, 3851)] {
        let src = page(w, h);
        for (name, a) in &presets {
            let mut times = Vec::with_capacity(runs);
            for _ in 0..runs {
                let mut px = src.clone();
                let t = Instant::now();
                apply(&mut px, w, h, a);
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                std::hint::black_box(&px);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "{w}x{h} ({:.1} Mpx) {name:<10} median {:.2} ms  max {:.2} ms",
                f64::from(w * h) / 1e6,
                times[times.len() / 2],
                times[times.len() - 1]
            );
        }
    }
}

//! 画像の色調補正とフィルター（S9。R-032・R-033。参照アプリ: プレビューの「カラーを調整」）。
//!
//! 読書の窓のページは、Rust が枠の大きさに縮小して復号した RGBA を画面に渡す（S6）。補正はその縮小した後の画素に
//! 掛ける（4K の元の画素ではなく、画面に出す 100〜400 万画素だけを触る）。補正した画像は画面が先読みで持つので、
//! めくりは S6 と同じく canvas に描くだけで済む（補正の時間はめくりに乗らない）。方式の比較は docs/steps/S9.md。
//!
//! 処理の順: ノイズ除去（軽いぼかしと混ぜる）→ 色ごとの対応表（紙の白レベル・色温度・明るさ・コントラスト・ガンマ）→
//! シャープ（アンシャープマスク）→ 彩度・白黒・グレースケール。値がすべて 0 なら何もしない。

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// 白黒・グレースケール。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Mono {
    /// カラーのまま。
    #[default]
    None,
    /// グレースケール。
    Gray,
    /// 白黒（2 値。明るさ 50% で分ける）。
    Bw,
}

impl Mono {
    fn code(self) -> i32 {
        match self {
            Mono::None => 0,
            Mono::Gray => 1,
            Mono::Bw => 2,
        }
    }
    fn from_code(c: i32) -> Self {
        match c {
            1 => Mono::Gray,
            2 => Mono::Bw,
            _ => Mono::None,
        }
    }
}

fn is_zero_i(v: &i32) -> bool {
    *v == 0
}
fn is_zero_u(v: &u32) -> bool {
    *v == 0
}
fn is_none_mono(m: &Mono) -> bool {
    *m == Mono::None
}

/// 色調補正とフィルターの値（本ごとの表示設定 `BookSettings::adjust` に入る。同期ファイルの版は上げない）。
/// どの項目も 0（白黒は `none`）が「補正なし」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ImageAdjust {
    /// 明るさ（-100〜100）。
    #[serde(default, skip_serializing_if = "is_zero_i")]
    pub brightness: i32,
    /// コントラスト（-100〜100。100 で傾き 3 倍、-100 で 1/3）。
    #[serde(default, skip_serializing_if = "is_zero_i")]
    pub contrast: i32,
    /// ガンマ（-100〜100。指数は 2^(値/50)、0.25〜4。正で中間調が明るくなる）。
    #[serde(default, skip_serializing_if = "is_zero_i")]
    pub gamma: i32,
    /// 彩度（-100〜100。-100 で無彩色、100 で 2 倍）。
    #[serde(default, skip_serializing_if = "is_zero_i")]
    pub saturation: i32,
    /// 色温度（-100〜100。正で暖かく（赤み）、負で冷たく（青み））。
    #[serde(default, skip_serializing_if = "is_zero_i")]
    pub temperature: i32,
    /// シャープ（0〜100。アンシャープマスクの量）。
    #[serde(default, skip_serializing_if = "is_zero_u")]
    pub sharpen: u32,
    /// ノイズ除去（0〜100。軽いぼかしと混ぜる割合）。
    #[serde(default, skip_serializing_if = "is_zero_u")]
    pub denoise: u32,
    /// 紙の黄ばみ除去（0〜100。ページの紙の色（明るい側の 98% の値）を白に寄せる割合）。
    #[serde(default, skip_serializing_if = "is_zero_u")]
    pub white: u32,
    /// 白黒・グレースケール。
    #[serde(default, skip_serializing_if = "is_none_mono")]
    pub mono: Mono,
}

/// 範囲の上限（符号つきの項目は ±この値）。
pub const RANGE: i32 = 100;

impl ImageAdjust {
    /// 補正が無いか。
    pub fn is_identity(&self) -> bool {
        *self == ImageAdjust::default()
    }

    /// 値を確かめる（外から来た値。同期ファイル・画面）。
    pub fn validate(&self) -> Result<()> {
        let signed = [
            (self.brightness, "brightness"),
            (self.contrast, "contrast"),
            (self.gamma, "gamma"),
            (self.saturation, "saturation"),
            (self.temperature, "temperature"),
        ];
        for (v, what) in signed {
            if !(-RANGE..=RANGE).contains(&v) {
                return Err(Error::Corrupt(format!("補正の値（{what}）が範囲の外: {v}")));
            }
        }
        for (v, what) in [
            (self.sharpen, "sharpen"),
            (self.denoise, "denoise"),
            (self.white, "white"),
        ] {
            if v > RANGE as u32 {
                return Err(Error::Corrupt(format!("補正の値（{what}）が範囲の外: {v}")));
            }
        }
        Ok(())
    }

    /// 範囲に丸めたもの。
    pub fn clamped(self) -> Self {
        let s = |v: i32| v.clamp(-RANGE, RANGE);
        let u = |v: u32| v.min(RANGE as u32);
        ImageAdjust {
            brightness: s(self.brightness),
            contrast: s(self.contrast),
            gamma: s(self.gamma),
            saturation: s(self.saturation),
            temperature: s(self.temperature),
            sharpen: u(self.sharpen),
            denoise: u(self.denoise),
            white: u(self.white),
            mono: self.mono,
        }
    }

    /// ページの URL に入れる形（`明るさ,コントラスト,ガンマ,彩度,色温度,シャープ,ノイズ除去,白,白黒`。数と `-` と `,` だけ）。
    pub fn to_query(&self) -> String {
        format!(
            "{},{},{},{},{},{},{},{},{}",
            self.brightness,
            self.contrast,
            self.gamma,
            self.saturation,
            self.temperature,
            self.sharpen,
            self.denoise,
            self.white,
            self.mono.code()
        )
    }

    /// [`ImageAdjust::to_query`] の形を読む（9 つの整数。範囲の外は丸める）。形が違えば `None`。
    pub fn from_query(s: &str) -> Option<Self> {
        if s.len() > 64 {
            return None;
        }
        let v: Vec<i32> = s
            .split(',')
            .map(|x| x.parse::<i32>().ok())
            .collect::<Option<Vec<_>>>()?;
        if v.len() != 9 {
            return None;
        }
        let u = |x: i32| u32::try_from(x.max(0)).unwrap_or(0);
        Some(
            ImageAdjust {
                brightness: v[0],
                contrast: v[1],
                gamma: v[2],
                saturation: v[3],
                temperature: v[4],
                sharpen: u(v[5]),
                denoise: u(v[6]),
                white: u(v[7]),
                mono: Mono::from_code(v[8]),
            }
            .clamped(),
        )
    }
}

/// RGBA（行優先・1 画素 4 バイト）に補正を掛ける（その場で書き換える）。透明度は変えない（復号した画像はふつう
/// 不透明）。寸法と長さが合わなければ何もしない。
pub fn apply(rgba: &mut [u8], width: u32, height: u32, a: &ImageAdjust) {
    let a = a.clamped();
    if a.is_identity() {
        return;
    }
    let (w, h) = (width as usize, height as usize);
    let n = w.saturating_mul(h);
    if n == 0 || rgba.len() < n * 4 {
        return;
    }
    let px = &mut rgba[..n * 4];
    if a.denoise > 0 {
        // [1,4,6,4,1] のぼかし（σ ≈ 1 画素）と混ぜる
        let m = (a.denoise * 256 / 100) as i32;
        blur_mix(px, w, h, 2, |p, b| {
            let d = i32::from(b) - i32::from(p);
            (i32::from(p) + ((d * m + 128) >> 8)).clamp(0, 255) as u8
        });
    }
    let white = if a.white > 0 {
        paper_white(px)
    } else {
        [255; 3]
    };
    let luts = build_luts(&a, white);
    let identity_lut = luts
        .iter()
        .all(|l| l.iter().enumerate().all(|(i, v)| *v as usize == i));
    if !identity_lut {
        for p in px.chunks_exact_mut(4) {
            p[0] = luts[0][p[0] as usize];
            p[1] = luts[1][p[1] as usize];
            p[2] = luts[2][p[2] as usize];
        }
    }
    if a.sharpen > 0 {
        // アンシャープマスク: 元 + (元 − ぼかし) × 量（最大 2 倍）。透明度の成分は元もぼかしも同じ値なので変わらない
        let amt = (a.sharpen * 512 / 100) as i32;
        blur_mix(px, w, h, 1, |p, b| {
            let s = i32::from(p);
            let d = s - i32::from(b);
            (s + ((d * amt + 128) >> 8)).clamp(0, 255) as u8
        });
    }
    match a.mono {
        Mono::Gray | Mono::Bw => {
            let bw = a.mono == Mono::Bw;
            for p in px.chunks_exact_mut(4) {
                let y = luma(p[0], p[1], p[2]);
                let v = if bw {
                    if y >= 128 { 255 } else { 0 }
                } else {
                    y
                };
                p[0] = v;
                p[1] = v;
                p[2] = v;
            }
        }
        Mono::None if a.saturation != 0 => {
            let f = (256 + a.saturation * 256 / 100).max(0);
            for p in px.chunks_exact_mut(4) {
                let y = i32::from(luma(p[0], p[1], p[2]));
                for c in &mut p[..3] {
                    let d = i32::from(*c) - y;
                    *c = (y + ((d * f + 128) >> 8)).clamp(0, 255) as u8;
                }
            }
        }
        Mono::None => {}
    }
}

/// 明るさ（Rec. 601 の重み。整数）。
fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b) + 128) >> 8).min(255) as u8
}

/// 紙の色（色ごとの、明るい側から 2% の値）。暗いページで大きく持ち上げないよう 96 より下にはしない。
pub fn paper_white(px: &[u8]) -> [u8; 3] {
    let mut hist = [[0u32; 256]; 3];
    let mut count = 0u32;
    // 4 画素に 1 つで十分（100 万画素で 25 万）
    for p in px.chunks_exact(4).step_by(4) {
        hist[0][p[0] as usize] += 1;
        hist[1][p[1] as usize] += 1;
        hist[2][p[2] as usize] += 1;
        count += 1;
    }
    let want = (count / 50).max(1);
    let mut out = [255u8; 3];
    for (c, h) in hist.iter().enumerate() {
        let mut acc = 0;
        for v in (0..256).rev() {
            acc += h[v];
            if acc >= want {
                out[c] = (v as u8).max(96);
                break;
            }
        }
    }
    out
}

/// 色ごとの対応表（紙の白レベル → 色温度 → 明るさ → コントラスト → ガンマ）。
fn build_luts(a: &ImageAdjust, white: [u8; 3]) -> [[u8; 256]; 3] {
    let k = f64::from(a.temperature) / 100.0;
    let gains = [1.0 + 0.15 * k, 1.0 + 0.03 * k, 1.0 - 0.15 * k];
    let wmix = f64::from(a.white) / 100.0;
    let shift = 0.4 * f64::from(a.brightness) / 100.0;
    let cf = 3f64.powf(f64::from(a.contrast) / 100.0);
    let inv_gamma = 1.0 / 2f64.powf(f64::from(a.gamma) / 50.0);
    let mut out = [[0u8; 256]; 3];
    for c in 0..3 {
        let wc = f64::from(white[c].max(1)) / 255.0;
        for (v, slot) in out[c].iter_mut().enumerate() {
            let x0 = v as f64 / 255.0;
            let mut x = x0 + ((x0 / wc).min(1.0) - x0) * wmix;
            x *= gains[c];
            x += shift;
            x = (x - 0.5) * cf + 0.5;
            x = x.clamp(0.0, 1.0);
            if a.gamma != 0 {
                x = x.powf(inv_gamma);
            }
            *slot = (x * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// ぼかしと混ぜる処理を、行ごとに流してその場で掛ける（S9）。`r` = 1 は [1,2,1]、`r` = 2 は [1,4,6,4,1]（[1,2,1] を
/// 2 回掛けたのと同じ）の 2 次元のぼかし。端は端の画素を延ばす。ぼかしは書き換える前の画素から求める。
/// 余分なメモリは横にぼかした (2r+1) 行分だけ（ページ全体の写しを作らない。描く仕事が並ぶので、1 ページ分の写しでも
/// 数十 MB になる）。`mix(元, ぼかし)` が新しい値。4 つの成分とも同じに扱う（不透明なら透明度は変わらない）。
fn blur_mix(px: &mut [u8], w: usize, h: usize, r: usize, mix: impl Fn(u8, u8) -> u8) {
    let stride = w * 4;
    if w == 0 || h == 0 || px.len() < stride * h {
        return;
    }
    let (kern, shift): (&[u32], u32) = if r == 1 {
        (&[1, 2, 1], 4)
    } else {
        (&[1, 4, 6, 4, 1], 8)
    };
    let r = kern.len() / 2;
    let slots = kern.len();
    let mut ring = vec![0u16; slots * stride];
    let mut done = 0usize; // 横にぼかした行の数（0..done は済み）
    for y in 0..h {
        let need = (y + r).min(h - 1);
        while done <= need {
            let row = &px[done * stride..(done + 1) * stride];
            let slot = done % slots;
            hblur(row, &mut ring[slot * stride..(slot + 1) * stride], w, r);
            done += 1;
        }
        let mut rows = [0usize; 5];
        for (k, slot) in rows.iter_mut().enumerate().take(slots) {
            *slot = ((y + k).saturating_sub(r)).min(h - 1) % slots;
        }
        let out = &mut px[y * stride..(y + 1) * stride];
        let round = 1u32 << (shift - 1);
        if r == 1 {
            let (a, b, c) = (
                &ring[rows[0] * stride..][..stride],
                &ring[rows[1] * stride..][..stride],
                &ring[rows[2] * stride..][..stride],
            );
            for (o, (u, (m, d))) in out.iter_mut().zip(a.iter().zip(b.iter().zip(c))) {
                let v = (u32::from(*u) + 2 * u32::from(*m) + u32::from(*d) + round) >> shift;
                *o = mix(*o, v.min(255) as u8);
            }
        } else {
            let g = |k: usize| &ring[rows[k] * stride..][..stride];
            let (a, b, c, d, e) = (g(0), g(1), g(2), g(3), g(4));
            for (i, o) in out.iter_mut().enumerate() {
                let v = (u32::from(a[i])
                    + 4 * u32::from(b[i])
                    + 6 * u32::from(c[i])
                    + 4 * u32::from(d[i])
                    + u32::from(e[i])
                    + round)
                    >> shift;
                *o = mix(*o, v.min(255) as u8);
            }
        }
    }
}

/// 1 行を横にぼかした和（割らない。r = 1 は重みの和 4、r = 2 は 16）。端は端の画素を延ばす。
fn hblur(row: &[u8], out: &mut [u16], w: usize, r: usize) {
    let stride = w * 4;
    let at = |x: isize, c: usize| -> u16 {
        let x = x.clamp(0, w as isize - 1) as usize;
        u16::from(row[x * 4 + c])
    };
    let slow = |out: &mut [u16], i: usize| {
        let (x, c) = ((i / 4) as isize, i % 4);
        out[i] = if r == 1 {
            at(x - 1, c) + 2 * at(x, c) + at(x + 1, c)
        } else {
            at(x - 2, c) + 4 * at(x - 1, c) + 6 * at(x, c) + 4 * at(x + 1, c) + at(x + 2, c)
        };
    };
    let edge = 4 * r;
    if stride <= 2 * edge {
        for i in 0..stride {
            slow(out, i);
        }
        return;
    }
    for i in (0..edge).chain(stride - edge..stride) {
        slow(out, i);
    }
    let q = |v: &u8| u16::from(*v);
    if r == 1 {
        for ((o, l), (m, rr)) in out[4..stride - 4]
            .iter_mut()
            .zip(&row[..stride - 8])
            .zip(row[4..stride - 4].iter().zip(&row[8..]))
        {
            *o = q(l) + 2 * q(m) + q(rr);
        }
    } else {
        let n = stride - 16;
        let (a, b, c, d, e) = (
            &row[..n],
            &row[4..4 + n],
            &row[8..8 + n],
            &row[12..12 + n],
            &row[16..16 + n],
        );
        for (i, o) in out[8..8 + n].iter_mut().enumerate() {
            *o = q(&a[i]) + 4 * q(&b[i]) + 6 * q(&c[i]) + 4 * q(&d[i]) + q(&e[i]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 3]) -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..w * h {
            v.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
        v
    }
    fn mean(px: &[u8], ch: usize) -> f64 {
        let n = px.len() / 4;
        px.chunks_exact(4).map(|p| f64::from(p[ch])).sum::<f64>() / n as f64
    }

    #[test]
    fn identity_changes_nothing_and_alpha_is_kept() {
        let mut px = solid(8, 8, [10, 120, 250]);
        px[3] = 200;
        let before = px.clone();
        apply(&mut px, 8, 8, &ImageAdjust::default());
        assert_eq!(px, before);
        let a = ImageAdjust {
            brightness: 20,
            sharpen: 50,
            denoise: 30,
            ..Default::default()
        };
        let mut px2 = solid(8, 8, [10, 120, 250]);
        apply(&mut px2, 8, 8, &a);
        assert!(px2.chunks_exact(4).all(|p| p[3] == 255));
        // 長さが合わなければ何もしない
        let mut short = vec![1u8; 10];
        apply(&mut short, 8, 8, &a);
        assert_eq!(short, vec![1u8; 10]);
    }

    #[test]
    fn tone_controls_move_values_the_expected_way() {
        let base = solid(4, 4, [100, 100, 100]);
        let run = |a: ImageAdjust, c: [u8; 3]| {
            let mut px = solid(4, 4, c);
            apply(&mut px, 4, 4, &a);
            [px[0], px[1], px[2]]
        };
        let _ = base;
        assert!(
            run(
                ImageAdjust {
                    brightness: 50,
                    ..Default::default()
                },
                [100, 100, 100]
            )[0] > 140
        );
        assert!(
            run(
                ImageAdjust {
                    brightness: -50,
                    ..Default::default()
                },
                [100, 100, 100]
            )[0] < 60
        );
        // コントラスト: 中間より暗い所はより暗く、明るい所はより明るく
        let hi = ImageAdjust {
            contrast: 60,
            ..Default::default()
        };
        assert!(run(hi, [80, 80, 80])[0] < 80 && run(hi, [180, 180, 180])[0] > 180);
        let lo = ImageAdjust {
            contrast: -60,
            ..Default::default()
        };
        assert!(run(lo, [40, 40, 40])[0] > 40 && run(lo, [220, 220, 220])[0] < 220);
        // ガンマ: 正で中間調が明るく、黒と白は動かない
        let g = ImageAdjust {
            gamma: 50,
            ..Default::default()
        };
        assert!(run(g, [100, 100, 100])[0] > 130);
        assert_eq!(run(g, [0, 0, 0]), [0, 0, 0]);
        assert_eq!(run(g, [255, 255, 255]), [255, 255, 255]);
        // 色温度: 暖かくすると赤が増え青が減る
        let warm = run(
            ImageAdjust {
                temperature: 80,
                ..Default::default()
            },
            [150, 150, 150],
        );
        assert!(warm[0] > 150 && warm[2] < 150);
        let cool = run(
            ImageAdjust {
                temperature: -80,
                ..Default::default()
            },
            [150, 150, 150],
        );
        assert!(cool[0] < 150 && cool[2] > 150);
    }

    #[test]
    fn saturation_gray_and_black_white() {
        let c = [200, 80, 40];
        let mut gray = solid(2, 2, c);
        apply(
            &mut gray,
            2,
            2,
            &ImageAdjust {
                saturation: -100,
                ..Default::default()
            },
        );
        assert!(gray[0] == gray[1] && gray[1] == gray[2]);
        let mut more = solid(2, 2, c);
        apply(
            &mut more,
            2,
            2,
            &ImageAdjust {
                saturation: 60,
                ..Default::default()
            },
        );
        assert!(more[0] > 200 && more[2] < 40);
        let mut g = solid(2, 2, c);
        apply(
            &mut g,
            2,
            2,
            &ImageAdjust {
                mono: Mono::Gray,
                ..Default::default()
            },
        );
        assert_eq!(g[0], luma(200, 80, 40));
        assert!(g[0] == g[1] && g[1] == g[2]);
        let mut bw = Vec::new();
        for v in [10u8, 120, 130, 250] {
            bw.extend_from_slice(&[v, v, v, 255]);
        }
        apply(
            &mut bw,
            4,
            1,
            &ImageAdjust {
                mono: Mono::Bw,
                ..Default::default()
            },
        );
        let vals: Vec<u8> = bw.chunks_exact(4).map(|p| p[0]).collect();
        assert_eq!(vals, vec![0, 0, 255, 255]);
    }

    #[test]
    fn white_level_turns_yellowed_paper_white_and_keeps_ink_black() {
        // 黄ばんだ紙（240, 228, 196）に黒い文字（20, 18, 15）が 1 割
        let (w, h) = (40u32, 40u32);
        let mut px = Vec::new();
        for i in 0..w * h {
            let ink = i % 10 == 0;
            let c: [u8; 3] = if ink { [20, 18, 15] } else { [240, 228, 196] };
            px.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
        assert_eq!(paper_white(&px), [240, 228, 196]);
        apply(
            &mut px,
            w,
            h,
            &ImageAdjust {
                white: 100,
                ..Default::default()
            },
        );
        let paper = &px[4..8];
        assert!(
            paper[0] >= 253 && paper[1] >= 253 && paper[2] >= 253,
            "{paper:?}"
        );
        let ink = &px[0..4];
        assert!(ink[0] < 30 && ink[2] < 30, "{ink:?}");
        // 半分なら半分だけ寄せる
        let mut half = solid(10, 10, [240, 228, 196]);
        apply(
            &mut half,
            10,
            10,
            &ImageAdjust {
                white: 50,
                ..Default::default()
            },
        );
        assert!(half[2] > 210 && half[2] < 240, "{:?}", &half[..4]);
        // 暗いページは大きく持ち上げない（96 より下を紙とみなさない）
        assert_eq!(paper_white(&solid(4, 4, [20, 20, 20])), [96, 96, 96]);
    }

    #[test]
    fn sharpen_raises_edge_contrast_and_denoise_smooths_noise() {
        // 左半分 80、右半分 170 の縦の境
        let (w, h) = (16u32, 8u32);
        let mut edge = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                let v = if x < 8 { 80 } else { 170 };
                edge.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let mut s = edge.clone();
        apply(
            &mut s,
            w,
            h,
            &ImageAdjust {
                sharpen: 100,
                ..Default::default()
            },
        );
        let at = |px: &[u8], x: u32| px[((3 * w + x) * 4) as usize];
        assert!(
            at(&s, 7) < 80 && at(&s, 8) > 170,
            "{} {}",
            at(&s, 7),
            at(&s, 8)
        );
        // 平らな所は変わらない
        assert_eq!(at(&s, 1), 80);
        assert_eq!(at(&s, 14), 170);
        // ノイズ（市松の ±40）はぼかしでばらつきが減る
        let mut noisy = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 160 } else { 80 };
                noisy.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let var = |px: &[u8]| {
            let m = mean(px, 0);
            px.chunks_exact(4)
                .map(|p| (f64::from(p[0]) - m).powi(2))
                .sum::<f64>()
        };
        let before = var(&noisy);
        apply(
            &mut noisy,
            w,
            h,
            &ImageAdjust {
                denoise: 100,
                ..Default::default()
            },
        );
        assert!(var(&noisy) < before * 0.2, "{} → {}", before, var(&noisy));
    }

    #[test]
    fn query_roundtrip_clamps_and_rejects_bad_forms() {
        let a = ImageAdjust {
            brightness: -12,
            contrast: 30,
            gamma: 5,
            saturation: -100,
            temperature: 40,
            sharpen: 60,
            denoise: 10,
            white: 70,
            mono: Mono::Bw,
        };
        assert_eq!(ImageAdjust::from_query(&a.to_query()), Some(a));
        assert_eq!(ImageAdjust::default().to_query(), "0,0,0,0,0,0,0,0,0");
        let c = ImageAdjust::from_query("500,-500,0,0,0,900,-3,0,7").expect("形");
        assert_eq!(
            (c.brightness, c.contrast, c.sharpen, c.denoise, c.mono),
            (100, -100, 100, 0, Mono::None)
        );
        for bad in [
            "",
            "1,2,3",
            "a,0,0,0,0,0,0,0,0",
            "0,0,0,0,0,0,0,0,0,0",
            &"1,".repeat(40),
        ] {
            assert_eq!(ImageAdjust::from_query(bad), None, "{bad}");
        }
    }

    #[test]
    fn validate_and_serde_defaults() {
        assert!(
            ImageAdjust {
                brightness: 101,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            ImageAdjust {
                white: 101,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            ImageAdjust {
                gamma: -100,
                sharpen: 100,
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
        let a: ImageAdjust = serde_json::from_str("{}").expect("json");
        assert!(a.is_identity());
        let b: ImageAdjust =
            serde_json::from_str(r#"{"contrast":20,"mono":"gray","future":1}"#).expect("json");
        assert_eq!((b.contrast, b.mono), (20, Mono::Gray));
        assert_eq!(
            serde_json::to_string(&b).expect("json"),
            r#"{"contrast":20,"mono":"gray"}"#
        );
    }

    #[test]
    fn streamed_blur_matches_a_plain_two_dimensional_blur() {
        // 行ごとに流すぼかし（全体の写しを作らない）が、素直に全体を写して掛けたものと一致する（端・小さな画像も）
        fn plain(src: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
            let kern: &[i64] = if r == 1 { &[1, 2, 1] } else { &[1, 4, 6, 4, 1] };
            let total: i64 = kern.iter().sum::<i64>().pow(2);
            let mut out = vec![0u8; src.len()];
            for y in 0..h {
                for x in 0..w {
                    for c in 0..4 {
                        let mut s = 0i64;
                        for (j, kj) in kern.iter().enumerate() {
                            for (i, ki) in kern.iter().enumerate() {
                                let yy = (y as i64 + j as i64 - r as i64).clamp(0, h as i64 - 1)
                                    as usize;
                                let xx = (x as i64 + i as i64 - r as i64).clamp(0, w as i64 - 1)
                                    as usize;
                                s += kj * ki * i64::from(src[(yy * w + xx) * 4 + c]);
                            }
                        }
                        out[(y * w + x) * 4 + c] = ((s + total / 2) / total) as u8;
                    }
                }
            }
            out
        }
        let mut seed = 12345u32;
        for (w, h) in [(1, 1), (2, 3), (3, 1), (5, 4), (9, 7), (31, 17)] {
            let src: Vec<u8> = (0..w * h * 4)
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (seed >> 16) as u8
                })
                .collect();
            for r in [1, 2] {
                let want = plain(&src, w, h, r);
                let mut got = src.clone();
                blur_mix(&mut got, w, h, r, |_, b| b);
                // 横と縦で 2 回丸めるので 1 の差は許す
                let worst = got
                    .iter()
                    .zip(&want)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                assert!(worst <= 1, "{w}x{h} r={r} worst={worst}");
            }
        }
    }
}

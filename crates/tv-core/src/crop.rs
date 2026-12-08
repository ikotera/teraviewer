//! 余白の検出（R-031 画像・R-043 PDF で共通）。
//!
//! 復号済みの画素（RGBA）から、縁にある「ほぼ一様な白か黒の帯」を見つけ、中身を囲む矩形を返す。
//!
//! 方法:
//! 1. 辺ごとに、縁の1列（1行）の画素の中央値を背景の色とする。背景の色が白に近い（明るく彩度が低い）
//!    か黒に近い（暗く彩度が低い）ときだけ、その辺を削る対象にする（絵の端が切れている辺は削らない）。
//! 2. 縁から内側へ1行（1列）ずつ、背景との差が許容差を超える画素（インク）を数え、インクの割合が
//!    ノイズの許容（既定 0.3%）以下の行を余白とみなす。JPEG のノイズ・ごみは許容差と割合で吸収する。
//! 3. 縁の近く（既定で辺の長さの 12% 以内）にある、細い（3.5% 以下）・インクの少ない・後ろに十分な
//!    空き（1.5% 以上）がある塊は、ページ番号・ノンブルのような小さな印とみなして読み飛ばす。
//! 4. 黒い帯の内側に白い余白がある（スキャンの影）場合に備え、切り抜いた矩形でもう一度（最大 3 回）
//!    繰り返す。
//!
//! 中身がほとんど無い（全面が余白）・切り抜いた結果が小さすぎる（面積が 10% 未満）ときは `None`。

/// 矩形（画素の座標）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// 左端。
    pub x: u32,
    /// 上端。
    pub y: u32,
    /// 幅。
    pub width: u32,
    /// 高さ。
    pub height: u32,
}

/// 余白の検出の設定。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropOptions {
    /// 背景との差の許容（RGB の各成分の差の最大。0〜255）。
    pub tolerance: u8,
    /// 余白とみなす行のインクの割合の上限（0.003 = 0.3%）。
    pub noise_fraction: f32,
    /// 小さな印（ページ番号等）を読み飛ばすか。
    pub ignore_marks: bool,
    /// 印とみなす塊が、縁からこの割合の内側までにあること。
    pub mark_zone: f32,
    /// 印とみなす塊の太さ（走査の向き）の上限の割合。
    pub mark_max_thickness: f32,
    /// 印とみなす塊の、横切る向きの広がりの上限の割合。
    pub mark_max_extent: f32,
    /// 印の後ろに必要な空きの割合。
    pub mark_min_gap: f32,
}

impl Default for CropOptions {
    fn default() -> Self {
        Self {
            tolerance: 40,
            noise_fraction: 0.003,
            ignore_marks: true,
            mark_zone: 0.12,
            mark_max_thickness: 0.035,
            mark_max_extent: 0.25,
            mark_min_gap: 0.015,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

struct View<'a> {
    rgba: &'a [u8],
    stride: usize,
}

impl View<'_> {
    #[inline]
    fn px(&self, x: u32, y: u32) -> [u8; 3] {
        let i = y as usize * self.stride + x as usize * 4;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2]]
    }
}

/// 余白を除いた中身の矩形を返す。余白が無い・判定できないときは `None`。
///
/// `rgba` は `width × height × 4` バイト（足りなければ `None`）。
pub fn detect_content(rgba: &[u8], width: u32, height: u32, opts: &CropOptions) -> Option<Rect> {
    if width < 8 || height < 8 || rgba.len() < width as usize * height as usize * 4 {
        return None;
    }
    let view = View {
        rgba,
        stride: width as usize * 4,
    };
    let full = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let mut rect = full;
    for _ in 0..3 {
        let next = shrink_once(&view, rect, opts)?;
        if next == rect {
            break;
        }
        rect = next;
    }
    if rect == full {
        return None;
    }
    // 小さすぎる結果は誤検出とみなす
    if u64::from(rect.width) * u64::from(rect.height) * 10 < u64::from(width) * u64::from(height) {
        return None;
    }
    Some(rect)
}

/// 1回分の切り詰め。全面が余白なら `None`。
fn shrink_once(v: &View<'_>, r: Rect, o: &CropOptions) -> Option<Rect> {
    let top = scan(v, r, Side::Top, o)?;
    let bottom = scan(v, r, Side::Bottom, o)?;
    let left = scan(v, r, Side::Left, o)?;
    let right = scan(v, r, Side::Right, o)?;
    if top + bottom >= r.height || left + right >= r.width {
        return None;
    }
    Some(Rect {
        x: r.x + left,
        y: r.y + top,
        width: r.width - left - right,
        height: r.height - top - bottom,
    })
}

fn is_background_color(c: [u8; 3]) -> bool {
    let max = *c.iter().max().unwrap_or(&0);
    let min = *c.iter().min().unwrap_or(&0);
    let luma = (u32::from(c[0]) * 299 + u32::from(c[1]) * 587 + u32::from(c[2]) * 114) / 1000;
    max - min <= 48 && (luma >= 150 || luma <= 70)
}

/// 辺 `side` から削れる行（列）の数。全面が余白なら `None`。
fn scan(v: &View<'_>, r: Rect, side: Side, o: &CropOptions) -> Option<u32> {
    let (len, across) = match side {
        Side::Top | Side::Bottom => (r.height, r.width),
        Side::Left | Side::Right => (r.width, r.height),
    };
    // 走査の i 番目の行（列）の、横切る向き j 番目の画素
    let at = |i: u32, j: u32| -> [u8; 3] {
        match side {
            Side::Top => v.px(r.x + j, r.y + i),
            Side::Bottom => v.px(r.x + j, r.y + r.height - 1 - i),
            Side::Left => v.px(r.x + i, r.y + j),
            Side::Right => v.px(r.x + r.width - 1 - i, r.y + j),
        }
    };
    // 背景の色: 縁の1行の各成分の中央値
    let mut chans: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for j in 0..across {
        let p = at(0, j);
        for k in 0..3 {
            chans[k].push(p[k]);
        }
    }
    let mut bg = [0u8; 3];
    for k in 0..3 {
        chans[k].sort_unstable();
        bg[k] = chans[k][chans[k].len() / 2];
    }
    if !is_background_color(bg) {
        return Some(0);
    }
    let tol = o.tolerance;
    // 行のインク（背景と違う画素）の数と、横切る向きの広がり（最初と最後の位置）
    let ink = |i: u32| -> (u32, u32, u32) {
        let mut n = 0;
        let mut first = u32::MAX;
        let mut last = 0;
        for j in 0..across {
            let p = at(i, j);
            let diff = (0..3).map(|k| p[k].abs_diff(bg[k])).max().unwrap_or(0);
            if diff > tol {
                n += 1;
                first = first.min(j);
                last = j;
            }
        }
        (n, first, last)
    };
    let noise = ((across as f32 * o.noise_fraction).floor() as u32).max(1);
    let blank = |i: u32| ink(i).0 <= noise;
    let zone = (len as f32 * o.mark_zone) as u32;
    let max_thick = ((len as f32 * o.mark_max_thickness) as u32).max(1);
    let min_gap = ((len as f32 * o.mark_min_gap) as u32).max(2);
    let max_extent = (across as f32 * o.mark_max_extent) as u32;

    let mut pos = 0u32;
    let mut skipped = 0;
    loop {
        // 余白の行を進む
        while pos < len && blank(pos) {
            pos += 1;
        }
        if pos >= len {
            return None; // 全面が余白
        }
        if !o.ignore_marks || skipped >= 2 || pos > zone {
            return Some(pos);
        }
        // 塊の範囲（間に 1 行の切れ目までは同じ塊とみなす）と横の広がり
        let start = pos;
        let mut end = pos; // 塊の最後のインクの行 + 1
        let mut lo = u32::MAX;
        let mut hi = 0;
        let mut i = pos;
        while i < len && i - start <= max_thick + 1 {
            let (n, f, l) = ink(i);
            if n > noise {
                end = i + 1;
                lo = lo.min(f);
                hi = hi.max(l);
            } else if i > end {
                break;
            }
            i += 1;
        }
        let thick = end - start;
        if thick > max_thick || hi.saturating_sub(lo) > max_extent {
            return Some(start);
        }
        // 後ろの空き
        let mut gap_end = end;
        while gap_end < len && blank(gap_end) {
            gap_end += 1;
        }
        if gap_end >= len {
            // 印の後ろが全部余白なら、その塊が唯一の中身
            return Some(start);
        }
        if gap_end - end < min_gap {
            return Some(start);
        }
        pos = gap_end;
        skipped += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Canvas {
        w: u32,
        h: u32,
        px: Vec<u8>,
    }

    impl Canvas {
        fn new(w: u32, h: u32, c: [u8; 3]) -> Self {
            let mut px = Vec::with_capacity((w * h * 4) as usize);
            for _ in 0..w * h {
                px.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            Self { w, h, px }
        }
        fn fill(&mut self, x0: u32, y0: u32, w: u32, h: u32, c: [u8; 3]) {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let i = ((y * self.w + x) * 4) as usize;
                    self.px[i..i + 3].copy_from_slice(&c);
                }
            }
        }
        /// 決まった乱数でノイズを足す（±amp）。
        fn noise(&mut self, amp: u8) {
            let mut s: u32 = 12345;
            for v in self.px.iter_mut() {
                s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let d = ((s >> 16) % (u32::from(amp) * 2 + 1)) as i32 - i32::from(amp);
                *v = (i32::from(*v) + d).clamp(0, 255) as u8;
            }
        }
        fn detect(&self) -> Option<Rect> {
            detect_content(&self.px, self.w, self.h, &CropOptions::default())
        }
    }

    const WHITE: [u8; 3] = [255, 255, 255];
    const BLACK: [u8; 3] = [0, 0, 0];
    const ART: [u8; 3] = [90, 30, 160];

    #[test]
    fn white_margins() {
        let mut c = Canvas::new(400, 600, WHITE);
        c.fill(50, 80, 300, 440, ART);
        assert_eq!(
            c.detect(),
            Some(Rect {
                x: 50,
                y: 80,
                width: 300,
                height: 440
            })
        );
    }

    #[test]
    fn black_margins_with_jpeg_like_noise() {
        let mut c = Canvas::new(400, 600, [8, 8, 8]);
        c.fill(40, 60, 320, 480, [200, 180, 150]);
        c.noise(12);
        assert_eq!(
            c.detect(),
            Some(Rect {
                x: 40,
                y: 60,
                width: 320,
                height: 480
            })
        );
    }

    #[test]
    fn no_margin_returns_none() {
        let mut c = Canvas::new(300, 300, ART);
        c.fill(100, 100, 50, 50, WHITE);
        assert_eq!(c.detect(), None);
    }

    #[test]
    fn all_blank_returns_none() {
        let c = Canvas::new(300, 300, WHITE);
        assert_eq!(c.detect(), None);
    }

    #[test]
    fn dust_specks_are_ignored() {
        let mut c = Canvas::new(400, 600, WHITE);
        c.fill(50, 80, 300, 440, ART);
        // 余白の中の 1 画素のごみ
        c.fill(10, 10, 1, 1, BLACK);
        c.fill(390, 590, 1, 1, BLACK);
        c.fill(5, 300, 1, 1, BLACK);
        assert_eq!(
            c.detect(),
            Some(Rect {
                x: 50,
                y: 80,
                width: 300,
                height: 440
            })
        );
    }

    #[test]
    fn page_number_is_ignored() {
        let mut c = Canvas::new(600, 900, WHITE);
        c.fill(60, 90, 480, 700, ART);
        // 下の余白の中央にページ番号（12×16 px）
        c.fill(294, 860, 12, 16, BLACK);
        assert_eq!(
            c.detect(),
            Some(Rect {
                x: 60,
                y: 90,
                width: 480,
                height: 700
            })
        );
        // 外側の角のノンブル
        let mut c = Canvas::new(600, 900, WHITE);
        c.fill(60, 90, 480, 700, ART);
        c.fill(570, 870, 14, 14, BLACK);
        assert_eq!(
            c.detect(),
            Some(Rect {
                x: 60,
                y: 90,
                width: 480,
                height: 700
            })
        );
    }

    #[test]
    fn page_number_kept_when_marks_not_ignored() {
        let mut c = Canvas::new(600, 900, WHITE);
        c.fill(60, 90, 480, 700, ART);
        c.fill(294, 860, 12, 16, BLACK);
        let o = CropOptions {
            ignore_marks: false,
            ..CropOptions::default()
        };
        let r = detect_content(&c.px, c.w, c.h, &o);
        assert_eq!(
            r,
            Some(Rect {
                x: 60,
                y: 90,
                width: 480,
                height: 786
            })
        );
    }

    #[test]
    fn wide_title_is_not_treated_as_mark() {
        // 縁の近くでも、横に広い塊（見出しの行）は中身として残す
        let mut c = Canvas::new(600, 900, WHITE);
        c.fill(60, 40, 480, 20, ART);
        c.fill(60, 120, 480, 700, ART);
        assert_eq!(
            c.detect(),
            Some(Rect {
                x: 60,
                y: 40,
                width: 480,
                height: 780
            })
        );
    }

    #[test]
    fn black_band_then_white_margin() {
        // スキャンの影: 左に黒い帯、その内側に白い余白
        let mut c = Canvas::new(500, 700, WHITE);
        c.fill(0, 0, 30, 700, BLACK);
        c.fill(100, 100, 300, 500, ART);
        assert_eq!(
            c.detect(),
            Some(Rect {
                x: 100,
                y: 100,
                width: 300,
                height: 500
            })
        );
    }

    #[test]
    fn colored_edge_is_not_cropped() {
        // 縁まで絵がある（裁ち落とし）辺は削らない
        let mut c = Canvas::new(400, 400, WHITE);
        c.fill(0, 0, 400, 200, [30, 120, 220]);
        c.fill(0, 200, 400, 150, ART);
        assert_eq!(
            c.detect(),
            Some(Rect {
                x: 0,
                y: 0,
                width: 400,
                height: 350
            })
        );
    }

    #[test]
    fn tiny_or_short_buffers_do_not_panic() {
        assert_eq!(detect_content(&[], 0, 0, &CropOptions::default()), None);
        assert_eq!(
            detect_content(&[0; 16], 100, 100, &CropOptions::default()),
            None
        );
        let c = Canvas::new(8, 8, WHITE);
        assert_eq!(c.detect(), None);
    }
}

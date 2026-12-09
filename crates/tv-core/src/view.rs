//! 画像・PDF の表示の決まりごと（S6。R-004・R-030・R-034）。GUI・OS に依存しない純粋な関数だけを置き、
//! 画面（tv-app の ui/reader.js）はここで決めた結果を受け取って描く。
//!
//! - 見開きの組み合わせ（[`spreads`]）: 表紙（最初のページ）を単独にするか、横長のページ（見開き済みの画像）は
//!   1 枚で見開き扱い。組み合わせはページの読む順で持ち、左右の並べ方は [`left_to_right`] で開きの向きから決める。
//! - 矢印のキーの向き（[`arrow_step`]）: 右開きでは ← が次のページ。
//! - 自動の並べ方（[`effective_layout`]）: 窓が横長なら見開き、縦長なら単ページ（将来の R-012 の縦横にも使う）。
//! - 拡大したときに復号する大きさ（[`decode_size`]）: 表示の大きさ（装置の画素）に合わせ、元の画像より大きくせず、
//!   画素数の上限で抑え、細かな倍率の違いで復号し直さないように刻みに丸める。
//! - 先読みの範囲（[`prefetch_order`]）: 今の見開き → 先の見開き → 前の見開きの順のページの番号。

use crate::record::{PageLayout, ReadingDirection};

/// ページの寸法（元の画像の画素。向きを当てた後）。分からなければ `None`（縦長の 1 ページとみなす）。
pub type PageDims = Option<(u32, u32)>;

/// 横長（幅が高さより大きい）のページは、見開き済みの画像とみなして 1 枚で見開き扱いにする。
pub fn is_wide(dims: PageDims) -> bool {
    matches!(dims, Some((w, h)) if u64::from(w) > u64::from(h))
}

/// 見開きの組み合わせの設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpreadOptions {
    /// 最初のページ（表紙）を単独にする。
    pub cover_single: bool,
}

impl Default for SpreadOptions {
    fn default() -> Self {
        Self { cover_single: true }
    }
}

/// 見開きの組み合わせ。各要素は 1〜2 ページの番号（読む順）。全ページを順に 1 回ずつ含む。
pub fn spreads(dims: &[PageDims], opts: SpreadOptions) -> Vec<Vec<usize>> {
    spreads_aligned(dims, opts, None)
}

/// 見開きの組み合わせ（[`spreads`]）で、ページ `align` が組み合わせの最初（読む順）に来るように組み直したもの
/// （S8b。R-059 の「1 ページ進む／戻る」）。`align` の前のページは同じ決まりで組み、余れば単独にする。
/// `align` からは表紙の単独の決まりを当てずに 2 ページずつ組む（横長のページの扱いは同じ）。
pub fn spreads_aligned(
    dims: &[PageDims],
    opts: SpreadOptions,
    align: Option<usize>,
) -> Vec<Vec<usize>> {
    let n = dims.len();
    let align = align.filter(|&a| a < n);
    let mut out = Vec::with_capacity(n / 2 + 1);
    let mut i = 0;
    while i < n {
        let alone = (i == 0 && opts.cover_single && align != Some(0))
            || is_wide(dims[i])
            || align == Some(i + 1);
        if !alone && i + 1 < n && !is_wide(dims[i + 1]) {
            out.push(vec![i, i + 1]);
            i += 2;
        } else {
            out.push(vec![i]);
            i += 1;
        }
    }
    out
}

/// 単ページ・連続スクロールの組み合わせ（1 ページずつ）。
pub fn singles(n: usize) -> Vec<Vec<usize>> {
    (0..n).map(|i| vec![i]).collect()
}

/// 組み合わせの中のページを、画面の左から右の順に並べる（右開きでは読む順の最初のページが右）。
pub fn left_to_right(spread: &[usize], dir: ReadingDirection) -> Vec<usize> {
    let mut v = spread.to_vec();
    if dir == ReadingDirection::Rtl {
        v.reverse();
    }
    v
}

/// `page` を含む組み合わせの番号（範囲の外なら最後）。
pub fn spread_index_of(spreads: &[Vec<usize>], page: usize) -> usize {
    // 組み合わせは読む順に並ぶので二分探索で探す
    let idx = spreads.partition_point(|s| s.last().is_some_and(|&last| last < page));
    idx.min(spreads.len().saturating_sub(1))
}

/// 矢印のキー。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    /// ←
    Left,
    /// →
    Right,
}

/// 矢印のキーで進む量（+1 が次、-1 が前）。右開きでは ← が次、左開きでは → が次。
pub fn arrow_step(key: Arrow, dir: ReadingDirection) -> i32 {
    match (key, dir) {
        (Arrow::Left, ReadingDirection::Rtl) | (Arrow::Right, ReadingDirection::Ltr) => 1,
        _ => -1,
    }
}

/// 設定（`None` は自動）と窓の大きさから、実際の並べ方を決める。自動は窓が横長なら見開き、縦長（正方形を含む）なら単ページ。
pub fn effective_layout(setting: Option<PageLayout>, view_w: f64, view_h: f64) -> PageLayout {
    match setting {
        Some(l) => l,
        None if view_w > view_h => PageLayout::Spread,
        None => PageLayout::Single,
    }
}

/// 復号の大きさの上限（画素数）。拡大しても 1 ページの画素はこれを超えない（RGBA で 96 MB）。
pub const MAX_DECODE_PIXELS: u64 = 24_000_000;

/// 復号する大きさを決める刻み（画素）。拡大縮小の細かな違いで復号し直さないよう、表示の大きさをこれに切り上げる。
pub const DECODE_STEP: u32 = 64;

/// 表示の枠（装置の画素）に収まるよう、元の画像（`src`）を復号する大きさを決める。
///
/// - 枠を [`DECODE_STEP`] に切り上げてから、縦横比を保って枠に収める。
/// - 元の画像より大きくしない。枠に合わせた大きさが元の 9 割を超えるなら元の大きさ（縮小の手間と画質の損を省く）。
/// - 画素数を `max_pixels` 以下に抑える。
/// - 最小 1 画素。
pub fn decode_size(src: (u32, u32), box_px: (u32, u32), max_pixels: u64) -> (u32, u32) {
    let (sw, sh) = (src.0.max(1), src.1.max(1));
    let round_up = |v: u32| v.max(1).div_ceil(DECODE_STEP).saturating_mul(DECODE_STEP);
    let (bw, bh) = (round_up(box_px.0), round_up(box_px.1));
    let mut scale = (f64::from(bw) / f64::from(sw)).min(f64::from(bh) / f64::from(sh));
    if scale >= 0.9 {
        scale = 1.0;
    }
    let size = |s: f64, f: fn(f64) -> f64| {
        (
            (f(f64::from(sw) * s) as u32).clamp(1, sw),
            (f(f64::from(sh) * s) as u32).clamp(1, sh),
        )
    };
    let (w, h) = size(scale, f64::round);
    if u64::from(w) * u64::from(h) <= max_pixels {
        return (w, h);
    }
    let px = f64::from(sw) * f64::from(sh) * scale * scale;
    size(scale * (max_pixels as f64 / px).sqrt(), f64::floor)
}

/// 先読みの範囲（見開き・単ページの組み合わせの数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefetchRange {
    /// 今より先をいくつ読むか。
    pub ahead: usize,
    /// 今より前をいくつ読むか。
    pub behind: usize,
}

impl PrefetchRange {
    /// 1 ページの画素のバイト数と、先読みに使ってよいバイト数から、範囲を決める（先を前の 2 倍。最小は先 1・前 0、
    /// 最大は先 4・前 2）。`pages_per_spread` は 1（単ページ）か 2（見開き）。
    pub fn for_budget(page_bytes: usize, pages_per_spread: usize, budget: usize) -> Self {
        let per = page_bytes.max(1).saturating_mul(pages_per_spread.max(1));
        // 今の組み合わせの分を除いて、いくつ持てるか
        let n = (budget / per).saturating_sub(1).clamp(1, 6);
        let behind = (n / 3).min(2);
        let ahead = (n - behind).min(4);
        Self { ahead, behind }
    }
}

/// 先読みするページの番号を優先の順に返す: 今の組み合わせ → 先の組み合わせ（近い順）→ 前の組み合わせ（近い順）。
pub fn prefetch_order(spreads: &[Vec<usize>], current: usize, range: PrefetchRange) -> Vec<usize> {
    let mut out = Vec::new();
    if spreads.is_empty() {
        return out;
    }
    let cur = current.min(spreads.len() - 1);
    out.extend(&spreads[cur]);
    for s in spreads.iter().skip(cur + 1).take(range.ahead) {
        out.extend(s);
    }
    for k in 1..=range.behind {
        if let Some(s) = cur.checked_sub(k).and_then(|i| spreads.get(i)) {
            out.extend(s);
        }
    }
    out
}

/// 先読みの範囲に入るページの番号の最小と最大（これより外の古い依頼は取り消してよい）。
pub fn prefetch_bounds(
    spreads: &[Vec<usize>],
    current: usize,
    range: PrefetchRange,
) -> (usize, usize) {
    let pages = prefetch_order(spreads, current, range);
    let lo = pages.iter().copied().min().unwrap_or(0);
    let hi = pages.iter().copied().max().unwrap_or(0);
    (lo, hi)
}

/// 本の全体の進み具合（0〜1）。最後のページで 1。
pub fn progress(page: usize, page_count: usize) -> f64 {
    if page_count <= 1 {
        return if page_count == 1 { 1.0 } else { 0.0 };
    }
    (page.min(page_count - 1) as f64 / (page_count - 1) as f64).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::ReadingDirection::{Ltr, Rtl};

    const P: PageDims = Some((1000, 1500)); // 縦長
    const W: PageDims = Some((2000, 1500)); // 横長（見開き済み）

    #[test]
    fn spreads_pair_pages_with_cover_alone() {
        let d = vec![P; 7];
        assert_eq!(
            spreads(&d, SpreadOptions { cover_single: true }),
            vec![vec![0], vec![1, 2], vec![3, 4], vec![5, 6]]
        );
        assert_eq!(
            spreads(
                &d,
                SpreadOptions {
                    cover_single: false
                }
            ),
            vec![vec![0, 1], vec![2, 3], vec![4, 5], vec![6]]
        );
        assert!(spreads(&[], SpreadOptions::default()).is_empty());
        assert_eq!(
            spreads(
                &[P],
                SpreadOptions {
                    cover_single: false
                }
            ),
            vec![vec![0]]
        );
    }

    #[test]
    fn aligned_spreads_start_at_the_given_page() {
        let d = vec![P; 7];
        let o = SpreadOptions { cover_single: true };
        // 既定: [0] [1,2] [3,4] [5,6]。2 を組の始めに → [0] [1] [2,3] [4,5] [6]
        assert_eq!(
            spreads_aligned(&d, o, Some(2)),
            vec![vec![0], vec![1], vec![2, 3], vec![4, 5], vec![6]]
        );
        // 0 を組の始めに（表紙の単独を当てない）
        assert_eq!(
            spreads_aligned(&d, o, Some(0)),
            vec![vec![0, 1], vec![2, 3], vec![4, 5], vec![6]]
        );
        // 既に組の始めなら変わらない・範囲の外は無視
        assert_eq!(spreads_aligned(&d, o, Some(3)), spreads(&d, o));
        assert_eq!(spreads_aligned(&d, o, Some(99)), spreads(&d, o));
        assert_eq!(spreads_aligned(&d, o, None), spreads(&d, o));
        // 横長のページの後でも組み直せる: 0 表紙, 1 横長, 2..6 縦
        let d = vec![P, W, P, P, P, P];
        assert_eq!(
            spreads(&d, o),
            vec![vec![0], vec![1], vec![2, 3], vec![4, 5]]
        );
        assert_eq!(
            spreads_aligned(&d, o, Some(3)),
            vec![vec![0], vec![1], vec![2], vec![3, 4], vec![5]]
        );
        // どの位置でも全ページを順に 1 回ずつ含み、align が組の始め
        let d: Vec<PageDims> = (0..30).map(|i| if i % 7 == 3 { W } else { P }).collect();
        for a in 0..30 {
            let sp = spreads_aligned(&d, o, Some(a));
            let flat: Vec<usize> = sp.iter().flatten().copied().collect();
            assert_eq!(flat, (0..30).collect::<Vec<_>>());
            assert!(sp.iter().any(|s| s[0] == a), "align={a}");
        }
    }

    #[test]
    fn wide_pages_stand_alone_and_break_pairs() {
        // 0 表紙, 1 縦, 2 横長, 3 縦, 4 縦, 5 横長, 6 縦
        let d = vec![P, P, W, P, P, W, P];
        assert_eq!(
            spreads(&d, SpreadOptions { cover_single: true }),
            vec![vec![0], vec![1], vec![2], vec![3, 4], vec![5], vec![6]]
        );
        // 表紙が横長なら、単独の設定に関わらず 1 枚
        let d = vec![W, P, P];
        assert_eq!(
            spreads(
                &d,
                SpreadOptions {
                    cover_single: false
                }
            ),
            vec![vec![0], vec![1, 2]]
        );
        // 寸法の分からないページは縦長とみなす
        let d = vec![None, None, None];
        assert_eq!(
            spreads(
                &d,
                SpreadOptions {
                    cover_single: false
                }
            ),
            vec![vec![0, 1], vec![2]]
        );
        // 全ページを順に 1 回ずつ含む
        let d: Vec<PageDims> = (0..50).map(|i| if i % 7 == 3 { W } else { P }).collect();
        let flat: Vec<usize> = spreads(&d, SpreadOptions::default()).concat();
        assert_eq!(flat, (0..50).collect::<Vec<_>>());
        // 正方形は縦長の扱い
        assert!(!is_wide(Some((1000, 1000))));
        assert!(is_wide(Some((1001, 1000))));
    }

    #[test]
    fn right_to_left_order_and_arrows() {
        assert_eq!(left_to_right(&[3, 4], Rtl), vec![4, 3]);
        assert_eq!(left_to_right(&[3, 4], Ltr), vec![3, 4]);
        assert_eq!(left_to_right(&[0], Rtl), vec![0]);
        // 右開き: ← が次
        assert_eq!(arrow_step(Arrow::Left, Rtl), 1);
        assert_eq!(arrow_step(Arrow::Right, Rtl), -1);
        // 左開き: → が次
        assert_eq!(arrow_step(Arrow::Right, Ltr), 1);
        assert_eq!(arrow_step(Arrow::Left, Ltr), -1);
    }

    #[test]
    fn spread_index_lookup() {
        let s = vec![vec![0], vec![1, 2], vec![3], vec![4, 5]];
        assert_eq!(spread_index_of(&s, 0), 0);
        assert_eq!(spread_index_of(&s, 1), 1);
        assert_eq!(spread_index_of(&s, 2), 1);
        assert_eq!(spread_index_of(&s, 3), 2);
        assert_eq!(spread_index_of(&s, 5), 3);
        assert_eq!(spread_index_of(&s, 99), 3);
        assert_eq!(spread_index_of(&[], 3), 0);
    }

    #[test]
    fn auto_layout_follows_window_shape() {
        assert_eq!(effective_layout(None, 1400.0, 900.0), PageLayout::Spread);
        assert_eq!(effective_layout(None, 700.0, 900.0), PageLayout::Single);
        assert_eq!(effective_layout(None, 900.0, 900.0), PageLayout::Single);
        assert_eq!(
            effective_layout(Some(PageLayout::Continuous), 1400.0, 900.0),
            PageLayout::Continuous
        );
        assert_eq!(
            effective_layout(Some(PageLayout::Spread), 600.0, 900.0),
            PageLayout::Spread
        );
    }

    #[test]
    fn decode_size_fits_box_rounds_and_caps() {
        // 4K の横長を 1440×900 の枠（切り上げて 1472×960）に: 幅で決まる
        assert_eq!(
            decode_size((3840, 2160), (1440, 900), MAX_DECODE_PIXELS),
            (1472, 828)
        );
        // 小さな倍率の違いは同じ刻みに入る（復号し直さない）
        assert_eq!(
            decode_size((3000, 4000), (1000, 1300), MAX_DECODE_PIXELS),
            decode_size((3000, 4000), (1010, 1320), MAX_DECODE_PIXELS)
        );
        // 元より大きくしない。9 割を超えるなら元の大きさ
        assert_eq!(
            decode_size((800, 600), (4000, 4000), MAX_DECODE_PIXELS),
            (800, 600)
        );
        assert_eq!(
            decode_size((1000, 1000), (930, 930), MAX_DECODE_PIXELS),
            (1000, 1000)
        );
        // 拡大（実際の大きさを超える倍率）でも元の大きさまで
        assert_eq!(
            decode_size((3000, 4000), (9000, 12000), MAX_DECODE_PIXELS),
            (3000, 4000)
        );
        // 画素数の上限
        let (w, h) = decode_size((10000, 10000), (10000, 10000), MAX_DECODE_PIXELS);
        assert!(u64::from(w) * u64::from(h) <= MAX_DECODE_PIXELS, "{w}×{h}");
        assert!(w >= 4800 && w == h);
        // 0 の枠・0 の寸法でも 1 画素以上
        assert_eq!(decode_size((0, 0), (0, 0), MAX_DECODE_PIXELS), (1, 1));
        let (w, h) = decode_size((100_000, 10), (64, 64), MAX_DECODE_PIXELS);
        assert!(w >= 1 && h >= 1);
    }

    #[test]
    fn prefetch_range_and_order() {
        let s = vec![
            vec![0],
            vec![1, 2],
            vec![3, 4],
            vec![5, 6],
            vec![7, 8],
            vec![9],
        ];
        let r = PrefetchRange {
            ahead: 2,
            behind: 1,
        };
        assert_eq!(prefetch_order(&s, 2, r), vec![3, 4, 5, 6, 7, 8, 1, 2]);
        assert_eq!(prefetch_bounds(&s, 2, r), (1, 8));
        // 先頭・末尾で範囲が切れる
        assert_eq!(prefetch_order(&s, 0, r), vec![0, 1, 2, 3, 4]);
        assert_eq!(prefetch_order(&s, 5, r), vec![9, 7, 8]);
        assert_eq!(prefetch_order(&s, 99, r), vec![9, 7, 8]);
        assert!(prefetch_order(&[], 0, r).is_empty());
        // 予算から: 1 ページ 9 MB・見開き 2 枚・96 MB → 5 組、今の分を除いて 4 組 → 先 3・前 1
        let mb = 1024 * 1024;
        assert_eq!(
            PrefetchRange::for_budget(9 * mb, 2, 96 * mb),
            PrefetchRange {
                ahead: 3,
                behind: 1
            }
        );
        // 予算が小さくても先 1 は読む
        assert_eq!(
            PrefetchRange::for_budget(50 * mb, 2, 96 * mb),
            PrefetchRange {
                ahead: 1,
                behind: 0
            }
        );
        // 予算が大きくても先 4・前 2 まで
        assert_eq!(
            PrefetchRange::for_budget(mb, 1, 1024 * mb),
            PrefetchRange {
                ahead: 4,
                behind: 2
            }
        );
    }

    #[test]
    fn progress_is_zero_to_one() {
        assert_eq!(progress(0, 10), 0.0);
        assert_eq!(progress(9, 10), 1.0);
        assert_eq!(progress(99, 10), 1.0);
        assert_eq!(progress(0, 1), 1.0);
        assert_eq!(progress(0, 0), 0.0);
    }
}

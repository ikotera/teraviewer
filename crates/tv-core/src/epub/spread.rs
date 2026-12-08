//! EPUB の表示の決まりごと（S7。純粋な関数）: 固定レイアウトの見開きの組み合わせと、本全体の進み具合。
//!
//! - 固定レイアウト（`pre-paginated`）の本は spine の 1 項目が 1 ページ。見開きの左右は
//!   `page-spread-left`・`page-spread-right`・`rendition:page-spread-center` に従う（EPUB 3.3 の 4.3.6）。
//!   指定の無いページは、前のページの反対の側に置く。最初のページ（表紙）が指定なしなら単独にする。
//! - リフローの本の進み具合は、章の大きさ（バイト）を重みにして求める（全部の章をページ割りせずに済む）。

use super::opf::{PageProgression, PageSpread};

/// 見開きの中の側。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// 固定レイアウトの見開きの組み合わせ（読む順。1 組は 1〜2 ページ）。
///
/// `spread` が偽なら全部 1 ページずつ。右開き（`Rtl`）では組の最初のページが右、左開きでは左。
pub fn fixed_spreads(
    sides: &[PageSpread],
    progression: PageProgression,
    spread: bool,
) -> Vec<Vec<usize>> {
    if !spread {
        return (0..sides.len()).map(|i| vec![i]).collect();
    }
    // 組の最初に来る側（右開きなら右）
    let first = match progression {
        PageProgression::Rtl => Side::Right,
        PageProgression::Ltr => Side::Left,
    };
    let other = |s: Side| match s {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    };
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut pending: Option<usize> = None;
    // 次の指定なしのページを置く側
    let mut expect = first;
    for (i, s) in sides.iter().enumerate() {
        let side = match s {
            PageSpread::Center => None,
            PageSpread::Left => Some(Side::Left),
            PageSpread::Right => Some(Side::Right),
            // 表紙（最初のページ）が指定なしなら単独
            PageSpread::Auto if i == 0 => None,
            PageSpread::Auto => Some(expect),
        };
        match side {
            None => {
                if let Some(p) = pending.take() {
                    out.push(vec![p]);
                }
                out.push(vec![i]);
                expect = first;
            }
            Some(sd) if sd == first => {
                if let Some(p) = pending.take() {
                    out.push(vec![p]);
                }
                pending = Some(i);
                expect = other(sd);
            }
            Some(sd) => {
                match pending.take() {
                    Some(p) => out.push(vec![p, i]),
                    None => out.push(vec![i]),
                }
                expect = other(sd);
            }
        }
    }
    if let Some(p) = pending {
        out.push(vec![p]);
    }
    out
}

/// 本全体の進み具合（0〜1）。`sizes` は章ごとの重み（バイト。0 の章は 1 とみなす）、
/// `chapter` は今の章、`within` は章の中の進み具合（0〜1）。
pub fn book_progress(sizes: &[u64], chapter: usize, within: f64) -> f64 {
    if sizes.is_empty() {
        return 0.0;
    }
    let w = |s: &u64| (*s).max(1) as f64;
    let total: f64 = sizes.iter().map(w).sum();
    let c = chapter.min(sizes.len() - 1);
    let before: f64 = sizes[..c].iter().map(w).sum();
    let within = if within.is_finite() {
        within.clamp(0.0, 1.0)
    } else {
        0.0
    };
    ((before + within * w(&sizes[c])) / total).clamp(0.0, 1.0)
}

/// 進み具合（0〜1）から章と章の中の進み具合を求める（`book_progress` の逆）。
pub fn chapter_at(sizes: &[u64], progress: f64) -> (usize, f64) {
    if sizes.is_empty() {
        return (0, 0.0);
    }
    let w = |s: &u64| (*s).max(1) as f64;
    let total: f64 = sizes.iter().map(w).sum();
    let target = if progress.is_finite() {
        progress.clamp(0.0, 1.0) * total
    } else {
        0.0
    };
    let mut acc = 0.0;
    for (i, s) in sizes.iter().enumerate() {
        let x = w(s);
        if target < acc + x || i == sizes.len() - 1 {
            return (i, ((target - acc) / x).clamp(0.0, 1.0));
        }
        acc += x;
    }
    (sizes.len() - 1, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use PageSpread::{Auto, Center, Left, Right};

    #[test]
    fn fixed_spreads_follow_page_spread_properties() {
        // 右開き: 表紙（指定なし）は単独、以降は右→左の順で組む
        let s = [Auto, Right, Left, Right, Left];
        assert_eq!(
            fixed_spreads(&s, PageProgression::Rtl, true),
            vec![vec![0], vec![1, 2], vec![3, 4]]
        );
        // 指定なしは前のページの反対の側
        let s = [Auto, Auto, Auto, Auto];
        assert_eq!(
            fixed_spreads(&s, PageProgression::Rtl, true),
            vec![vec![0], vec![1, 2], vec![3]]
        );
        // 左開き: 左→右
        let s = [Left, Right, Left, Right];
        assert_eq!(
            fixed_spreads(&s, PageProgression::Ltr, true),
            vec![vec![0, 1], vec![2, 3]]
        );
        // 右のページが続く（左が欠けた）ときは単独。中央は必ず単独
        let s = [Right, Right, Center, Left, Right, Left];
        assert_eq!(
            fixed_spreads(&s, PageProgression::Rtl, true),
            vec![vec![0], vec![1], vec![2], vec![3], vec![4, 5]]
        );
        // 見開きにしない
        assert_eq!(
            fixed_spreads(&[Right, Left], PageProgression::Rtl, false),
            vec![vec![0], vec![1]]
        );
        assert!(fixed_spreads(&[], PageProgression::Rtl, true).is_empty());
        // 全ページが 1 回ずつ現れる
        let s = [Auto, Left, Left, Center, Auto, Right, Auto, Auto];
        let all: Vec<usize> = fixed_spreads(&s, PageProgression::Ltr, true)
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(all, (0..s.len()).collect::<Vec<_>>());
    }

    #[test]
    fn progress_by_chapter_sizes() {
        let sizes = [100, 300, 0, 600];
        assert_eq!(book_progress(&sizes, 0, 0.0), 0.0);
        let p = book_progress(&sizes, 1, 0.5);
        assert!((p - (100.0 + 150.0) / 1001.0).abs() < 1e-9);
        assert_eq!(book_progress(&sizes, 3, 1.0), 1.0);
        assert_eq!(book_progress(&sizes, 99, f64::NAN), 401.0 / 1001.0);
        assert_eq!(book_progress(&[], 0, 0.5), 0.0);
        // 逆の変換
        let (c, w) = chapter_at(&sizes, p);
        assert_eq!(c, 1);
        assert!((w - 0.5).abs() < 1e-9);
        assert_eq!(chapter_at(&sizes, 1.0), (3, 1.0));
        assert_eq!(chapter_at(&sizes, -1.0), (0, 0.0));
    }
}

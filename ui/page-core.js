// 画像・PDF の読書の窓の純粋な関数（v0.12.1。DOM を触らない。scripts/js_tests/page_core.html で試す）。
// 連続スクロールのメモリ（PLAN §11.2・docs/steps/v0.12.1.md）:
// - showRange: canvas を持つページの範囲（見えている所＋進む向きに 1 画面・戻る向きに 1/4 画面）。範囲の外の canvas は
//   裏の画素を返す（width = height = 0）
// - 画素の予算: 同時に持つ canvas と先読みの ImageBitmap の画素の合計の上限。超えたら、canvas に描き終えた
//   ページの ImageBitmap（重複）→ 後ろのページ → 遠い先のページの順に捨てる（planEvict）。先読みの数も予算から決める
//   （prefetchCounts）。見えている所と次の 1 ページが予算に入らないほど大きいページ（窓いっぱいの 4K 等）は、
//   スクロール中だけ低い解像度で描き、止まったら見えているページを高い解像度で描き直す（lowScale）
'use strict';

const PageCore = (() => {
  /** ys・hs（ページの上端と高さ、上から順）で、[from, to) に掛かるページの範囲 [a, b]。無ければ null */
  function pagesIn(ys, hs, from, to) {
    const n = ys.length;
    if (!n || !(to > from)) return null;
    // 最初: 下端が from より下のページ
    let lo = 0, hi = n;
    while (lo < hi) { const m = (lo + hi) >> 1; if (ys[m] + hs[m] > from) hi = m; else lo = m + 1; }
    const a = lo;
    // 最後: 上端が to より上のページ
    lo = 0; hi = n;
    while (lo < hi) { const m = (lo + hi) >> 1; if (ys[m] < to) lo = m + 1; else hi = m; }
    const b = lo - 1;
    return a <= b ? [a, b] : null;
  }

  /** canvas を持つページの範囲。top・vh は窓の上端と高さ、dir は進む向き（1 下・-1 上・0 止まっている） */
  function showRange(ys, hs, top, vh, dir) {
    const ahead = 1.0, behind = 0.25, still = 0.5;
    const above = dir > 0 ? behind : dir < 0 ? ahead : still;
    const below = dir > 0 ? ahead : dir < 0 ? behind : still;
    return pagesIn(ys, hs, top - vh * above, top + vh + vh * below);
  }

  /** 予算の残り avail（バイト）と 1 ページの大きさ per から、先読みの数 { ahead, behind }。先は最低 1 */
  function prefetchCounts(avail, per, maxAhead) {
    const m = maxAhead == null ? 4 : maxAhead;
    if (!(per > 0)) return { ahead: m, behind: 1 };
    const k = Math.max(0, Math.floor(avail / per));
    const ahead = Math.max(1, Math.min(m, k));
    const behind = k > ahead ? 1 : 0;
    return { ahead, behind };
  }

  /**
   * 予算を超えた分の ImageBitmap を捨てる順に選ぶ。
   * fixed: 捨てられない画素（見えている canvas）のバイト数。bitmaps: [{ p, bytes, redundant（同じ解像度で canvas に
   * 描き終えた）, needed（canvas にまだ描いていない見えるページ。捨てない） }]。cur: 今のページ。
   * 返り値: 捨てるページの配列（捨てる順）
   */
  function planEvict(fixed, bitmaps, cur, budget) {
    let total = fixed;
    for (const b of bitmaps) total += b.bytes;
    if (total <= budget) return [];
    const rank = (b) => (b.redundant ? 0 : b.p < cur ? 1 : 2);
    const order = bitmaps.filter((b) => !b.needed).sort((x, y) => rank(x) - rank(y) || Math.abs(y.p - cur) - Math.abs(x.p - cur));
    const out = [];
    for (const b of order) {
      if (total <= budget) break;
      out.push(b.p);
      total -= b.bytes;
    }
    return out;
  }

  /**
   * スクロール中に描く倍率。need: 見えている所＋次の 1 ページを装置の倍率 dpr で描いたときのバイト数。
   * 予算に入るなら dpr のまま。入らなければ 1（CSS の 1 画素 = 装置の 1 画素。Retina では面積が 1/4）。
   * 途中の倍率（面積を予算にちょうど合わせる）は、4K の窓いっぱいで 1.75 になり、Rust から渡す画像・WebKit が
   * 受け取りの間に持つ画素がほとんど減らなかった（v0.12.1 の計測）
   */
  function lowScale(need, budget, dpr) {
    if (!(need > budget)) return dpr;
    return Math.min(1, dpr);
  }

  /** 枠（CSS 画素）を倍率 scale で描くときの画素の数。元の画素（srcW×srcH）が分かれば、Rust の復号と同じく
   *  元の縦横比のまま枠に収め、元より大きくは描かない */
  function pixelsAt(cssW, cssH, scale, srcW, srcH) {
    const w = Math.ceil(cssW * scale), h = Math.ceil(cssH * scale);
    if (!(srcW > 0 && srcH > 0)) return Math.max(1, w) * Math.max(1, h);
    const k = Math.min(1, w / srcW, h / srcH);
    return Math.max(1, Math.round(srcW * k)) * Math.max(1, Math.round(srcH * k));
  }

  return { pagesIn, showRange, prefetchCounts, planEvict, lowScale, pixelsAt };
})();

if (typeof module !== 'undefined') module.exports = PageCore;

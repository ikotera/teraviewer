// PDF の読書の窓の純粋な関数（S8。DOM を触らない。scripts/js_tests/pdf_core.html で試す）。
// - 文字の矩形（点。ページの左上が原点）は Rust（tv-pdf の PageText）が文字ごとに 4 つずつ並べた配列で渡す。
//   補った文字（語の間の空白・行末の改行）は 0。文字の並びは読む順（縦書きの列は右から左。tv-pdf が並べ直す）。
// - 選択は「文字の境目の番号」（0〜文字の数）の 2 点で表し、[小さい方, 大きい方) の文字を選ぶ。
// - 位置の変換: ページの点 ⇄ 画面（シートの CSS 画素）。余白を削ったページは、描いた範囲（割合）を考える。
'use strict';

const PdfCore = (() => {
  /** 文字列を文字（Unicode のスカラー値）の配列にする（Rust の文字の番号と揃える） */
  function chars(text) { return Array.from(text || ''); }

  const R = (rects, i) => [rects[i * 4], rects[i * 4 + 1], rects[i * 4 + 2], rects[i * 4 + 3]];
  const empty = (r) => !(r[2] > 0 && r[3] > 0);
  const count = (rects) => Math.floor((rects ? rects.length : 0) / 4);

  /** 2 つの矩形の縦・横の重なりの割合（小さい方に対して） */
  function overlaps(a, b) {
    const v = Math.min(a[1] + a[3], b[1] + b[3]) - Math.max(a[1], b[1]);
    const h = Math.min(a[0] + a[2], b[0] + b[2]) - Math.max(a[0], b[0]);
    const mh = Math.min(a[3], b[3]), mw = Math.min(a[2], b[2]);
    return [mh > 0 ? Math.max(0, v / mh) : 0, mw > 0 ? Math.max(0, h / mw) : 0];
  }
  const union = (a, b) => {
    const x = Math.min(a[0], b[0]), y = Math.min(a[1], b[1]);
    return [x, y, Math.max(a[0] + a[2], b[0] + b[2]) - x, Math.max(a[1] + a[3], b[1] + b[3]) - y];
  };

  /** 文字の範囲 [s, e) を行ごと（横書きは横、縦書きは縦）にまとめた矩形（tv-pdf の rects_for と同じ決まり） */
  function rangeRects(rects, s, e) {
    const out = [];
    let flow = 0; // 0: 未定、1: 横、2: 縦
    e = Math.min(e, count(rects));
    for (let i = Math.max(0, s); i < e; i++) {
      const r = R(rects, i);
      if (empty(r)) continue;
      const last = out[out.length - 1];
      if (last) {
        const [v, h] = overlaps(last, r);
        let merge = false;
        if (flow === 0) {
          if (h >= 0.5 && v < 0.5) { flow = 2; merge = true; } else if (v >= 0.5) { flow = 1; merge = true; }
        } else merge = flow === 1 ? v >= 0.5 : h >= 0.5;
        if (merge) { out[out.length - 1] = union(last, r); continue; }
      }
      flow = 0;
      out.push(r);
    }
    return out;
  }

  /** 文字 i の並ぶ向き（true: 縦書き）。前後の文字の位置で決める */
  function verticalAt(rects, i) {
    const n = count(rects);
    const a = R(rects, i);
    for (const j of [i + 1, i - 1]) {
      if (j < 0 || j >= n) continue;
      const b = R(rects, j);
      if (empty(b) || empty(a)) continue;
      const dx = (b[0] + b[2] / 2) - (a[0] + a[2] / 2), dy = (b[1] + b[3] / 2) - (a[1] + a[3] / 2);
      return Math.abs(dy) > Math.abs(dx);
    }
    return false;
  }

  /** 点の下の文字の番号（無ければ -1）。tol は点の余裕 */
  function charAt(rects, x, y, tol) {
    const t = tol || 0;
    const n = count(rects);
    for (let i = 0; i < n; i++) {
      const r = R(rects, i);
      if (empty(r)) continue;
      if (x >= r[0] - t && x <= r[0] + r[2] + t && y >= r[1] - t && y <= r[1] + r[3] + t) return i;
    }
    return -1;
  }

  /** 点にいちばん近い文字の番号（文字が無ければ -1） */
  function nearestChar(rects, x, y) {
    const n = count(rects);
    let best = -1, bd = Infinity;
    for (let i = 0; i < n; i++) {
      const r = R(rects, i);
      if (empty(r)) continue;
      const dx = x < r[0] ? r[0] - x : (x > r[0] + r[2] ? x - r[0] - r[2] : 0);
      const dy = y < r[1] ? r[1] - y : (y > r[1] + r[3] ? y - r[1] - r[3] : 0);
      // 行の向きの外れは軽く、行をまたぐ外れは重く数える（同じ行の近い文字を選ぶ）
      const d = verticalAt(rects, i) ? dx * 3 + dy : dx + dy * 3;
      if (d < bd) { bd = d; best = i; }
    }
    return best;
  }

  /** 点に対応する文字の境目（0〜文字の数）。文字の前半なら前、後半なら後ろの境目。縦書きは上半分・下半分 */
  function caretAt(rects, x, y) {
    const i = nearestChar(rects, x, y);
    if (i < 0) return -1;
    const r = R(rects, i);
    if (verticalAt(rects, i)) return y < r[1] + r[3] / 2 ? i : i + 1;
    return x < r[0] + r[2] / 2 ? i : i + 1;
  }

  /** 2 つの境目から [始め, 終わり) */
  function ordered(a, b) { return a <= b ? [a, b] : [b, a]; }

  /** 範囲の文字列（行末の補った改行を含む。末尾の改行・空白は落とす） */
  function rangeText(cs, s, e) {
    return cs.slice(Math.max(0, s), Math.max(0, e)).join('').replace(/[\s\u00a0]+$/u, '');
  }

  /** マウスの位置の単語と前後の文字列（S12 の辞書の連携の下準備。EpubCore.textAtPoint と同じ形 {word, context, offset}） */
  function textAtPoint(cs, rects, x, y, lang) {
    const i = charAt(rects, x, y, 1);
    if (i < 0) return null;
    // 行（改行で区切る）の中で前後 20 字
    let a = i, b = i + 1;
    while (a > 0 && cs[a - 1] !== '\n' && i - a < 20) a--;
    while (b < cs.length && cs[b] !== '\n' && b - i < 20) b++;
    const ctx = cs.slice(a, b).join('');
    let off = cs.slice(a, i).join('').length; // UTF-16 の位置
    let word = cs[i];
    let start = off;
    if (typeof Intl !== 'undefined' && Intl.Segmenter) {
      const seg = new Intl.Segmenter(lang || 'ja', { granularity: 'word' });
      for (const sgm of seg.segment(ctx)) {
        if (off >= sgm.index && off < sgm.index + sgm.segment.length) { word = sgm.segment; start = sgm.index; break; }
      }
    }
    // 単語の範囲（ページの文字の番号。ダブルクリックの選択に使う）
    const ws = a + chars(ctx.slice(0, start)).length;
    return { word: word.trim(), context: ctx, offset: start, index: i, start: ws, end: ws + chars(word).length };
  }

  /**
   * どこでもポップアップ辞書への受け渡し（S12）: 点（ページの点）の文字と、前後の文字列（行をまたぐ。行末の改行は、
   * 両側が漢字・かなならつなぎ、そうでなければ空白にする）。文字の上でなければ null。
   * 返り値 { before, after, vertical, index }
   */
  function hoverAt(cs, rects, x, y, radius) {
    const i = charAt(rects, x, y, 1);
    if (i < 0) return null;
    const lim = (radius || 60) * 2;
    const cjk = (c) => /[\u3000-\u30ff\u3400-\u9fff\uf900-\ufaff\uff00-\uffef]/.test(c || '');
    const piece = (a, b) => {
      let s = '';
      for (let k = a; k < b; k++) {
        const c = cs[k];
        if (c === '\n' || c === '\r') s += cjk(cs[k - 1]) && cjk(cs[k + 1]) ? '' : ' ';
        else s += c;
      }
      return s;
    };
    return {
      before: piece(Math.max(0, i - lim), i),
      after: piece(i, Math.min(cs.length, i + lim)),
      vertical: verticalAt(rects, i),
      index: i,
    };
  }

  /** 入力（ページラベルか通し番号）からページ（0 始まり。無ければ -1）。ラベルが先（プレビューと同じ） */
  function resolvePage(input, labels, n) {
    const q = String(input || '').trim();
    if (!q) return -1;
    const norm = (s) => s.normalize('NFKC').toLowerCase();
    const nq = norm(q);
    if (labels) {
      for (let i = 0; i < labels.length; i++) if (labels[i] != null && norm(labels[i]) === nq) return i;
    }
    const d = norm(q);
    if (/^\d+$/.test(d)) {
      const p = parseInt(d, 10) - 1;
      return p >= 0 && p < n ? p : -1;
    }
    return -1;
  }

  /** ページの表示（ラベルがあり通し番号と違えば「ラベル（通し / 全体）」） */
  function pageLabel(labels, page, n) {
    const l = labels && labels[page];
    const num = `${page + 1} / ${n}`;
    return l && l !== String(page + 1) ? `${l}（${num}）` : num;
  }

  /** しおりの木を平らにする（深さ付き） */
  function flattenOutline(items, depth, out) {
    out = out || [];
    for (const it of items || []) {
      out.push({ label: it.label, page: it.page, y: it.y, uri: it.uri, depth: depth || 0, hasChildren: !!(it.children && it.children.length) });
      flattenOutline(it.children, (depth || 0) + 1, out);
    }
    return out;
  }

  /** 今の位置（ページと上からの位置（点））に当たるしおり（行き先が今の位置より前の最後の項目。無ければ -1） */
  function currentOutline(flat, page, y) {
    let best = -1;
    for (let i = 0; i < flat.length; i++) {
      const it = flat[i];
      if (it.page == null) continue;
      if (it.page < page || (it.page === page && (it.y == null || it.y <= (y == null ? 0 : y) + 1))) best = i;
    }
    return best;
  }

  /** ページの点の矩形 → シートの CSS 画素の矩形。place はページの置き場所 {x,y,w,h}、size はページの大きさ（点）、
   *  frac は描いた範囲（余白を削ったとき。割合 {x,y,w,h}。無ければ全体） */
  function toCss(r, place, size, frac) {
    const f = frac || { x: 0, y: 0, w: 1, h: 1 };
    const sx = place.w / (size[0] * f.w), sy = place.h / (size[1] * f.h);
    return [place.x + (r[0] - f.x * size[0]) * sx, place.y + (r[1] - f.y * size[1]) * sy, r[2] * sx, r[3] * sy];
  }

  /** シートの CSS 画素の点 → ページの点 */
  function fromCss(px, py, place, size, frac) {
    const f = frac || { x: 0, y: 0, w: 1, h: 1 };
    return [((px - place.x) / place.w * f.w + f.x) * size[0], ((py - place.y) / place.h * f.h + f.y) * size[1]];
  }

  /** 矩形 [x,y,w,h] が点を含むか */
  function contains(r, x, y, tol) {
    const t = tol || 0;
    return x >= r[0] - t && x <= r[0] + r[2] + t && y >= r[1] - t && y <= r[1] + r[3] + t;
  }

  /** 外部のリンクとして開いてよいか（http・https・mailto だけ。Rust も確かめる） */
  function safeUrl(u) { return /^(https?:\/\/|mailto:)/i.test(String(u || '').trim()); }

  return {
    chars, rangeRects, verticalAt, charAt, nearestChar, caretAt, ordered, rangeText, textAtPoint, hoverAt,
    resolvePage, pageLabel, flattenOutline, currentOutline, toCss, fromCss, contains, safeUrl,
  };
})();
if (typeof window !== 'undefined') window.PdfCore = PdfCore;

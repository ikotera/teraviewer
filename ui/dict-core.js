// どこでもポップアップ辞書（mouse-dict-ocr）への受け渡し（S12。R-007。docs/steps/S12.md）。
// マウスの下の文字と前後の文字列から「引く単語」を決める純粋な関数と、Rust が evaluateJavaScript で呼ぶ入口
// `window.__tvDictAt(x, y)`（読書の窓の CSS 画素）。EPUB は EpubCore.hoverAt、PDF は PdfCore.hoverAt が
// 前後の文字列を集め、ここで窓（前後 RADIUS 字）と単語の範囲にまとめる。取り決め（JSON の形）は docs/dict-link.md。
'use strict';

const DictCore = (() => {
  /** 前後に渡す文字数（Unicode のスカラー値）。英語の熟語（8 語まで）と日本語の文が収まる長さ */
  const RADIUS = 60;

  /** 漢字・かな・全角の記号など、語の間に空白を置かない文字か */
  function isCjk(ch) {
    return /[\u3000-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\uff00-\uffef]|[\u{20000}-\u{3134f}]/u.test(ch || '');
  }

  /** 空白の連なりを 1 つの空白にする（画面での見え方に合わせる） */
  function collapse(s) { return String(s || '').replace(/[\s\u00a0\u200b]+/g, ' '); }

  /** 文字列の言語の推測（本・要素の言語の指定が無いとき）。かな・漢字があれば ja */
  function guessLang(text) { return /[\u3040-\u30ff\u4e00-\u9fff]/.test(text || '') ? 'ja' : 'en'; }

  /**
   * 点の前の文字列 before と、点の文字から後ろの文字列 after（どちらも本の生の文字）から、前後 radius 字の窓を作る。
   * 返り値 { text, idx }（idx は点の文字の UTF-16 の位置）
   */
  function joinWindow(before, after, radius) {
    const r = radius || RADIUS;
    let b = collapse(before), a = collapse(after);
    if (b.endsWith(' ') && a.startsWith(' ')) a = a.slice(1);
    const bc = Array.from(b);
    b = bc.slice(Math.max(0, bc.length - r)).join('').replace(/^ /, '');
    a = Array.from(a).slice(0, r).join('').replace(/ $/, '');
    return { text: b + a, idx: b.length };
  }

  /** Intl.Segmenter が無い環境の代わり: 英数字の連なり、CJK は 1 字ずつ */
  function segmentsFallback(text) {
    const out = [];
    const re = /[\p{L}\p{N}'’]+|[^\p{L}\p{N}'’]+/gu;
    let m;
    while ((m = re.exec(text))) {
      const s = m[0];
      if (/^[\p{L}\p{N}'’]/u.test(s) && isCjk(s[0])) {
        let i = m.index;
        for (const ch of s) { out.push({ segment: ch, index: i, isWordLike: true }); i += ch.length; }
      } else out.push({ segment: s, index: m.index, isWordLike: /^[\p{L}\p{N}]/u.test(s) });
    }
    return out;
  }

  /**
   * text の idx（UTF-16）にある単語の範囲 { start, end }（UTF-16）。空白・記号の上なら、すぐ右（2 字以内）の単語
   * （どこでもポップアップ辞書の OCR の「カーソルの位置か右の単語」に合わせる）。無ければ null
   */
  function pickWord(text, idx, lang) {
    if (!(idx >= 0) || idx >= text.length) return null;
    const segs = (typeof Intl !== 'undefined' && Intl.Segmenter)
      ? Array.from(new Intl.Segmenter(lang || guessLang(text), { granularity: 'word' }).segment(text))
      : segmentsFallback(text);
    for (let k = 0; k < segs.length; k++) {
      const s = segs[k], e = s.index + s.segment.length;
      if (e <= idx) continue;
      if (s.isWordLike) return { start: s.index, end: e };
      // 点が空白・記号の上: その記号の連なりが短ければ、すぐ後ろの単語
      if (e - idx > 2) return null;
      const n = segs[k + 1];
      return n && n.isWordLike ? { start: n.index, end: n.index + n.segment.length } : null;
    }
    return null;
  }

  /** UTF-16 の位置 → Unicode のスカラー値の位置（取り決めの start・end はスカラー値で数える） */
  function scalarIndex(text, i) { return Array.from(text.slice(0, i)).length; }

  /**
   * 前後の文字列から返事（取り決めの 1 件。rect は呼ぶ側が足す）。単語が無ければ { status: 'none' }。
   * extra: { vertical, ruby, lang } など。wordLen（スカラー値の数）を渡すと、点の文字からその長さを単語にする（ルビの親字）
   */
  function result(before, after, lang, extra, wordLen) {
    const w = joinWindow(before, after, RADIUS);
    const lg = lang || guessLang(w.text);
    let p = null;
    if (wordLen > 0 && w.idx < w.text.length) {
      const seg = Array.from(w.text.slice(w.idx)).slice(0, wordLen).join('');
      if (seg.trim()) p = { start: w.idx, end: w.idx + seg.length };
    }
    if (!p) p = pickWord(w.text, w.idx, lg);
    if (!p) return { status: 'none' };
    const out = {
      status: 'word',
      text: w.text,
      start: scalarIndex(w.text, p.start),
      end: scalarIndex(w.text, p.end),
      word: w.text.slice(p.start, p.end),
      lang: lg,
    };
    if (extra) for (const k of Object.keys(extra)) if (extra[k] !== undefined && extra[k] !== null) out[k] = extra[k];
    return out;
  }

  /**
   * Rust（tv-app の dict_link）が evaluateJavaScript で呼ぶ入口。読書の窓の CSS 画素の点の単語を JSON の文字列で返す。
   * 本文の上でなければ { status: 'no_text' }（どこでもポップアップ辞書は OCR に戻る）
   */
  function at(x, y) {
    try {
      let r = null, source = null;
      if (typeof window !== 'undefined' && window.__tvEpub && window.__tvEpub.dictAt) { r = window.__tvEpub.dictAt(x, y); source = 'epub'; }
      else if (typeof window !== 'undefined' && window.__tvPdf && window.__tvPdf.dictAt) { r = window.__tvPdf.dictAt(x, y); source = 'pdf'; }
      if (!r) return JSON.stringify({ status: 'no_text' });
      r.source = source;
      return JSON.stringify(r);
    } catch (e) {
      return JSON.stringify({ status: 'error', error: String(e).slice(0, 200) });
    }
  }

  return { RADIUS, isCjk, collapse, guessLang, joinWindow, pickWord, scalarIndex, result, at };
})();
if (typeof window !== 'undefined') {
  window.DictCore = DictCore;
  window.__tvDictAt = DictCore.at;
}

// EPUB の読書の窓の純粋な関数（S7）: 本の文書の無害化、EPUB CFI と DOM の変換、S2 の検索の位置（Unicode の
// スカラー値の数）から DOM の範囲（UTF-16）への変換、コピーの文字、マウスの位置の単語（S12 の辞書連携の下準備）。
// DOM の文書を受け取って結果を返すだけで、画面の状態は持たない（scripts/js_tests/ で WKWebView の中で試験する）。
'use strict';

const EpubCore = (() => {
  // ---------------------------------------------------------------- 無害化（PLAN §5）
  // 本の文書は iframe（sandbox="allow-same-origin allow-scripts"。WebKit の不具合 218086 で、allow-scripts が無いと
  // 親から付けたイベントが動かない）に入れ、親の CSP（script-src に 'unsafe-inline' が無い）を受け継ぐので、本の
  // スクリプトはどのみち動かない。ここでは念のため、要素の数を変えずに（CFI の位置がずれないように）止める。

  const INERT = 'data-tv-inert';
  const URL_ATTRS = ['href', 'src', 'xlink:href', 'action', 'formaction', 'data', 'poster', 'background'];
  const BAD_URL = /^\s*(javascript|vbscript|data\s*:\s*text\/html)/i;

  function sanitize(doc) {
    let changed = 0;
    for (const el of doc.getElementsByTagName('*')) {
      const name = el.localName.toLowerCase();
      for (const a of [...el.attributes]) {
        const n = a.name.toLowerCase();
        if (n.startsWith('on')) { el.removeAttributeNode(a); changed++; continue; }
        if (URL_ATTRS.includes(n) && BAD_URL.test(a.value)) { el.removeAttributeNode(a); changed++; }
      }
      if (name === 'script') {
        el.setAttribute('type', 'text/x-tv-disabled');
        el.removeAttribute('src');
        el.textContent = '';
        changed++;
      } else if (name === 'meta' && el.hasAttribute('http-equiv')) {
        el.removeAttribute('http-equiv'); changed++;
      } else if (name === 'base') {
        el.removeAttribute('href'); changed++;
      } else if (name === 'iframe' || name === 'frame' || name === 'object' || name === 'embed' || name === 'applet') {
        for (const k of ['src', 'srcdoc', 'data', 'code']) if (el.hasAttribute(k)) { el.removeAttribute(k); changed++; }
      } else if (name === 'form') {
        el.removeAttribute('action'); changed++;
      }
    }
    return changed;
  }

  // ---------------------------------------------------------------- EPUB CFI
  // 段の番号: 要素は 2(k+1)（k は要素の子の中の番号）、文字の塊は 2k+1（k はその前の要素の数）。文字の位置は
  // UTF-16 の単位（DOM の offset。foliate-js・Readium と同じ）。アプリが足した要素（data-tv-inert）は数えない。

  const isInert = (n) => n.nodeType === 1 && n.hasAttribute(INERT);
  const isText = (n) => n.nodeType === 3 || n.nodeType === 4;

  function elementChildren(el) {
    const out = [];
    for (let c = el.firstChild; c; c = c.nextSibling) if (c.nodeType === 1 && !isInert(c)) out.push(c);
    return out;
  }

  function escapeAssertion(s) {
    return s.replace(/[\^\[\](),;=]/g, (c) => '^' + c);
  }

  /** 要素から <html> までの段（`/4/2[id]` の形の文字列） */
  function elementSteps(el) {
    const parts = [];
    for (let e = el; e && e.parentNode && e.parentNode.nodeType === 1; e = e.parentNode) {
      const sibs = elementChildren(e.parentNode);
      const k = sibs.indexOf(e);
      if (k < 0) return null;
      const id = e.getAttribute('id');
      parts.unshift(`/${(k + 1) * 2}${id ? '[' + escapeAssertion(id) + ']' : ''}`);
    }
    return parts.join('');
  }

  /** (node, offset) の位置の段（文書の中）。文字の中なら `…/3:12`、要素の境目なら子の要素か塊を指す */
  function pointSteps(node, offset) {
    if (isText(node)) {
      const parent = node.parentNode;
      // 親がアプリの足した要素なら、その外の位置にする
      if (parent.nodeType === 1 && isInert(parent)) return pointSteps(parent.parentNode, [...parent.parentNode.childNodes].indexOf(parent));
      // k: 前にある要素の数。off: 同じ塊の前の文字の節（隣り合う文字の節）の長さを足す
      let k = 0, off = offset, inChunk = true;
      for (let c = node.previousSibling; c; c = c.previousSibling) {
        if (c.nodeType === 1 && !isInert(c)) { k++; inChunk = false; }
        else if (inChunk && isText(c)) off += c.data.length;
      }
      return `${elementSteps(parent)}/${2 * k + 1}:${off}`;
    }
    // 要素の子の番号 offset の位置 → その子（要素なら要素、文字なら塊の始め）
    const child = node.childNodes[offset];
    if (!child) {
      // 末尾: 最後の塊の終わり
      const kids = elementChildren(node);
      let len = 0;
      for (let c = node.lastChild; c && !(c.nodeType === 1 && !isInert(c)); c = c.previousSibling) if (isText(c)) len += c.data.length;
      return `${elementSteps(node)}/${2 * kids.length + 1}:${len}`;
    }
    if (child.nodeType === 1 && !isInert(child)) return elementSteps(child);
    if (isText(child)) return pointSteps(child, 0);
    return pointSteps(node, offset + 1);
  }

  function spineStep(spineIndex, idref) {
    return `/6/${(spineIndex + 1) * 2}${idref ? '[' + escapeAssertion(idref) + ']' : ''}`;
  }

  /** 位置の CFI（`epubcfi(/6/N[idref]!/4/2/1:10)`） */
  function cfiFromPoint(node, offset, spineIndex, idref) {
    const s = pointSteps(node, offset);
    return s == null ? null : `epubcfi(${spineStep(spineIndex, idref)}!${s})`;
  }

  /** 範囲の CFI（`epubcfi(親,/始め,/終わり)`。S9 のハイライトに使う） */
  function cfiFromRange(range, spineIndex, idref) {
    const a = pointSteps(range.startContainer, range.startOffset);
    const b = pointSteps(range.endContainer, range.endOffset);
    if (a == null || b == null) return null;
    const sa = a.match(/\/[^/]+/g) || [], sb = b.match(/\/[^/]+/g) || [];
    let i = 0;
    // 共通の親（最後の段は始めと終わりに残す）
    while (i < sa.length - 1 && i < sb.length - 1 && sa[i] === sb[i]) i++;
    const parent = sa.slice(0, i).join('');
    return `epubcfi(${spineStep(spineIndex, idref)}!${parent},${sa.slice(i).join('')},${sb.slice(i).join('')})`;
  }

  /** CFI を読む（範囲は始めの位置）。{ spine, steps: [{ index, id }], offset } か null */
  function parseCfi(cfi) {
    const m = /^epubcfi\((.*)\)$/.exec((cfi || '').trim());
    if (!m) return null;
    let body = m[1];
    // 範囲は「親 + 始め」を使う（終わりは parseCfiEnd）
    const parts = splitTop(body);
    const path = parts.length >= 2 ? parts[0] + parts[1] : parts[0];
    const [pkg, doc] = splitBang(path);
    const ps = stepsOf(pkg);
    if (!ps || ps.steps.length < 2 || ps.steps[0].index !== 6) return null;
    const spine = ps.steps[1].index / 2 - 1;
    const ds = doc != null ? stepsOf(doc) : { steps: [], offset: null };
    if (!ds) return null;
    return { spine, steps: ds.steps, offset: ds.offset };
  }

  /** 範囲の CFI の終わりの位置 */
  function parseCfiEnd(cfi) {
    const m = /^epubcfi\((.*)\)$/.exec((cfi || '').trim());
    if (!m) return null;
    const parts = splitTop(m[1]);
    if (parts.length < 3) return null;
    return parseCfi(`epubcfi(${parts[0]}${parts[2]})`);
  }

  function splitTop(s) { // 逃がしと [] を考えて , で分ける
    const out = []; let cur = '', depth = 0;
    for (let i = 0; i < s.length; i++) {
      const c = s[i];
      if (c === '^') { cur += c + (s[i + 1] || ''); i++; continue; }
      if (c === '[') depth++;
      if (c === ']') depth--;
      if (c === ',' && depth === 0) { out.push(cur); cur = ''; continue; }
      cur += c;
    }
    out.push(cur);
    return out;
  }
  function splitBang(s) {
    let depth = 0;
    for (let i = 0; i < s.length; i++) {
      const c = s[i];
      if (c === '^') { i++; continue; }
      if (c === '[') depth++;
      if (c === ']') depth--;
      if (c === '!' && depth === 0) return [s.slice(0, i), s.slice(i + 1)];
    }
    return [s, null];
  }
  function stepsOf(s) {
    const steps = [];
    let offset = null, i = 0;
    while (i < s.length) {
      if (s[i] === '/') {
        i++;
        let n = '';
        while (i < s.length && /[0-9]/.test(s[i])) n += s[i++];
        if (!n) return null;
        let id = null;
        if (s[i] === '[') {
          let a = '';
          i++;
          while (i < s.length && s[i] !== ']') { if (s[i] === '^') i++; a += s[i++]; }
          i++;
          id = a.split(';')[0] || null;
        }
        steps.push({ index: parseInt(n, 10), id });
      } else if (s[i] === ':') {
        i++;
        let n = '';
        while (i < s.length && /[0-9]/.test(s[i])) n += s[i++];
        offset = parseInt(n || '0', 10);
        if (s[i] === '[') { while (i < s.length && s[i] !== ']') { if (s[i] === '^') i++; i++; } i++; }
      } else if (s[i] === '~' || s[i] === '@') {
        break; // 時間・空間の位置は使わない
      } else {
        i++;
      }
    }
    return { steps, offset };
  }

  /** 読んだ CFI（parseCfi の結果）から DOM の位置 { node, offset }。外れた段は近い所に丸める */
  function pointFromSteps(doc, parsed) {
    let el = doc.documentElement;
    const steps = parsed.steps;
    for (let i = 0; i < steps.length; i++) {
      const st = steps[i];
      const last = i === steps.length - 1;
      if (st.index % 2 === 0) {
        const kids = elementChildren(el);
        let next = kids[st.index / 2 - 1];
        // 番号が合わず id があれば id で引く（本の文書が少し変わっても戻れるように）
        if (st.id && (!next || next.getAttribute('id') !== st.id)) next = doc.getElementById(st.id) || next;
        if (!next) return { node: el, offset: el.childNodes.length };
        el = next;
        if (last) return { node: el, offset: 0, element: true };
      } else {
        // 文字の塊: k 番目の要素の後ろ
        const k = (st.index - 1) / 2;
        const kids = elementChildren(el);
        let c = k === 0 ? el.firstChild : (kids[k - 1] ? kids[k - 1].nextSibling : null);
        let off = parsed.offset || 0;
        let lastText = null;
        for (; c && !(c.nodeType === 1 && !isInert(c)); c = c.nextSibling) {
          if (!isText(c)) continue;
          lastText = c;
          if (off <= c.data.length) return { node: c, offset: off };
          off -= c.data.length;
        }
        if (lastText) return { node: lastText, offset: lastText.data.length };
        // 塊が空: 要素の境目
        const ref = kids[k] || null;
        const idx = ref ? [...el.childNodes].indexOf(ref) : el.childNodes.length;
        return { node: el, offset: Math.max(0, idx) };
      }
    }
    return { node: el, offset: 0, element: true };
  }

  /** CFI から DOM の範囲（位置なら折り畳んだ範囲、範囲の CFI なら始めから終わり）。読めなければ null */
  function rangeFromCfi(doc, cfi) {
    const a = parseCfi(cfi);
    if (!a) return null;
    const p = pointFromSteps(doc, a);
    const r = doc.createRange();
    try {
      if (p.element) r.selectNode(p.node); else r.setStart(p.node, p.offset);
      if (!p.element) r.collapse(true);
      const b = parseCfiEnd(cfi);
      if (b) { const q = pointFromSteps(doc, b); r.setEnd(q.node, q.element ? 0 : q.offset); }
    } catch (e) {
      return null;
    }
    return r;
  }

  // ---------------------------------------------------------------- S2 の文字の数え方の再現（検索の位置）
  // tv-core の epub::text::extract と同じ規則: rt・rp・script・style・head・template・noscript・title を外す。
  // ブロック要素の始めと終わり・<br> で改行（直前が改行でなければ 1 文字）。ASCII の空白の並びは 1 つの空白
  // （行の始めでは捨てる）。文字の数は Unicode のスカラー値（for…of の 1 回）。

  const BLOCK = new Set(['p', 'div', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'li', 'ul', 'ol', 'dl', 'dt', 'dd', 'blockquote', 'pre',
    'section', 'article', 'aside', 'header', 'footer', 'nav', 'figure', 'figcaption', 'table', 'tr', 'td', 'th', 'caption', 'hr',
    'address', 'main', 'body']);
  const SKIP = new Set(['rt', 'rp', 'script', 'style', 'head', 'template', 'noscript', 'title']);
  const ASCII_WS = (c) => c === ' ' || c === '\t' || c === '\n' || c === '\r' || c === '\f';

  /**
   * 文字を数えながら文書の順にたどる。onChar(n, node, utf16Index, ch) を文字ごとに呼び、真を返したら止まる。
   * start（要素）を渡すと、その要素に入る所で数を startCount にそろえる（S2 の位置の手掛かりのブロック）。
   */
  function walkText(root, onChar, start, startCount) {
    let n = 0, atLineStart = true, pending = false, active = !start, stop = false;
    const newline = () => {
      pending = false;
      if (!atLineStart) { if (onChar(n, null, -1, '\n')) stop = true; n++; atLineStart = true; }
    };
    function visit(node) {
      if (stop) return;
      if (node.nodeType === 1) {
        if (isInert(node)) return;
        const name = node.localName.toLowerCase();
        if (SKIP.has(name)) return;
        if (node === start) { active = true; n = startCount; atLineStart = true; pending = false; }
        if (name === 'br') { if (active) newline(); return; }
        const block = BLOCK.has(name);
        if (block && active) newline();
        for (let c = node.firstChild; c && !stop; c = c.nextSibling) visit(c);
        if (block && active) newline();
      } else if (isText(node) && active) {
        let u = 0;
        for (const ch of node.data) {
          if (ASCII_WS(ch)) { pending = true; u += ch.length; continue; }
          if (pending && !atLineStart) { if (onChar(n, null, -1, ' ')) { stop = true; return; } n++; }
          pending = false;
          if (onChar(n, node, u, ch)) { stop = true; return; }
          n++;
          atLineStart = false;
          u += ch.length;
        }
      }
    }
    visit(root);
    return n;
  }

  /** 段（S2 の TextAnchor::steps。<html> からの偶数の番号）の要素 */
  function elementAtSteps(doc, steps) {
    let el = doc.documentElement;
    for (const s of steps || []) {
      const kids = elementChildren(el);
      const next = kids[s / 2 - 1];
      if (!next) return null;
      el = next;
    }
    return el;
  }

  /**
   * 検索の当たり（章の中の位置 offset・長さ len。Unicode のスカラー値の数）を DOM の範囲にする。
   * 含むブロックの段と始まりの位置（steps・block_offset）から数え直し、取り出した文字が matched と違えば、
   * ブロックの中で matched を探す（文書の読み方の違いでずれたとき）。見つからなければ null。
   */
  function rangeForHit(doc, hit) {
    const body = doc.body || doc.documentElement;
    const block = hit.steps && hit.steps.length ? elementAtSteps(doc, hit.steps) : null;
    const want = hit.offset, end = hit.offset + hit.len;
    const blockOffset = hit.block_offset != null ? hit.block_offset : (hit.blockOffset || 0);
    let s = null, e = null, got = '';
    walkText(body, (n, node, u, ch) => {
      if (n >= want && n < end) {
        got += ch;
        if (node) {
          if (!s) s = { node, offset: u };
          e = { node, offset: u + ch.length };
        }
      }
      return n >= end - 1 && s != null && n >= want;
    }, block, block ? blockOffset : 0);
    const r = doc.createRange();
    if (s && e && norm(got) === norm(hit.matched)) {
      r.setStart(s.node, s.offset); r.setEnd(e.node, e.offset);
      return r;
    }
    // 予備: ブロック（無ければ本文）の中で、当たった文字を探す（期待の位置に近いもの）
    return findText(doc, block || body, hit.matched, hit.offset - (block ? blockOffset : 0));
  }

  const norm = (x) => (x || '').replace(/\s+/g, ' ');

  function findText(doc, root, text, near) {
    if (!text) return null;
    const chars = []; // { node, u, ch }
    walkText(root, (n, node, u, ch) => { chars.push({ node, u, ch }); return false; }, null, 0);
    const want = [...norm(text)];
    let best = null;
    for (let i = 0; i + want.length <= chars.length; i++) {
      let ok = true;
      for (let j = 0; j < want.length; j++) { if (chars[i + j].ch !== want[j]) { ok = false; break; } }
      if (ok && (best == null || Math.abs(i - near) < Math.abs(best - near))) best = i;
    }
    if (best == null) return null;
    const a = chars.slice(best, best + want.length).filter((c) => c.node);
    if (!a.length) return null;
    const r = doc.createRange();
    r.setStart(a[0].node, a[0].u);
    const z = a[a.length - 1];
    r.setEnd(z.node, z.u + z.ch.length);
    return r;
  }

  // ---------------------------------------------------------------- コピー（R-027）

  /** 範囲の文字（ルビを除くか選べる。ブロックの境目は改行、ASCII の空白の並びは 1 つ） */
  function textOfRange(range, withRuby) {
    const frag = range.cloneContents();
    const doc = range.startContainer.ownerDocument;
    const wrap = doc.createElementNS(doc.documentElement.namespaceURI || 'http://www.w3.org/1999/xhtml', 'div');
    wrap.appendChild(frag);
    if (!withRuby) for (const x of [...wrap.querySelectorAll('rt, rp')]) x.remove();
    else {
      // ルビを含めるときは「親字（よみ）」の形にする
      for (const rt of [...wrap.querySelectorAll('rt')]) rt.textContent = '（' + rt.textContent + '）';
      for (const rp of [...wrap.querySelectorAll('rp')]) rp.remove();
    }
    let out = '';
    let atStart = true, pending = false;
    const visit = (node) => {
      if (node.nodeType === 1) {
        const name = node.localName.toLowerCase();
        if (name === 'script' || name === 'style') return;
        if (name === 'br') { out += '\n'; atStart = true; pending = false; return; }
        const block = BLOCK.has(name) && node !== wrap;
        if (block && !atStart) { out += '\n'; atStart = true; pending = false; }
        for (let c = node.firstChild; c; c = c.nextSibling) visit(c);
        if (block && !atStart) { out += '\n'; atStart = true; pending = false; }
      } else if (isText(node)) {
        for (const ch of node.data) {
          if (ASCII_WS(ch)) { pending = true; continue; }
          if (pending && !atStart) out += ' ';
          pending = false; atStart = false;
          out += ch;
        }
      }
    };
    visit(wrap);
    return out.replace(/\n+$/, '');
  }

  // ---------------------------------------------------------------- マウスの位置の文字（S12 の辞書連携の下準備）

  /**
   * 文書の中の点（iframe の中の座標）にある単語と前後の文字。ルビ（rt）の上なら親字を返す。何も無ければ null。
   * 送る処理（mouse-dict-ocr への受け渡し）は S12 で作る。
   */
  function textAtPoint(doc, x, y) {
    const r = doc.caretRangeFromPoint ? doc.caretRangeFromPoint(x, y) : null;
    if (!r || !isText(r.startContainer)) return null;
    let node = r.startContainer, offset = r.startOffset;
    // 点が文字の上か（行の外の余白で近くの文字を拾わない）
    const probe = doc.createRange();
    const len = node.data.length;
    const i = Math.min(offset, Math.max(0, len - 1));
    probe.setStart(node, i); probe.setEnd(node, Math.min(len, i + 1));
    const rects = [...probe.getClientRects()];
    const near = rects.some((b) => x >= b.left - 2 && x <= b.right + 2 && y >= b.top - 2 && y <= b.bottom + 2);
    if (!near) return null;
    const rt = node.parentNode && node.parentNode.closest ? node.parentNode.closest('rt') : null;
    if (rt) {
      // ルビの上: 親字（ruby の rt・rp 以外の文字）
      const ruby = rt.closest('ruby');
      const base = ruby ? [...ruby.childNodes].filter((c) => !(c.nodeType === 1 && /^(rt|rp)$/i.test(c.localName))).map((c) => c.textContent).join('') : '';
      return { word: base, context: base, offset: 0, ruby: rt.textContent };
    }
    const text = node.data;
    let word = text.charAt(offset) || text.charAt(offset - 1);
    let start = offset;
    if (typeof Intl !== 'undefined' && Intl.Segmenter) {
      const seg = new Intl.Segmenter(doc.documentElement.lang || 'ja', { granularity: 'word' });
      for (const s of seg.segment(text)) {
        if (offset >= s.index && offset < s.index + s.segment.length) { word = s.segment; start = s.index; break; }
      }
    }
    const ctxStart = Math.max(0, start - 20);
    return { word: word.trim(), context: text.slice(ctxStart, Math.min(text.length, start + word.length + 20)), offset: start - ctxStart };
  }

  /**
   * どこでもポップアップ辞書への受け渡し（S12）: 文書の中の点（iframe の中の座標）の文字と、その段落（ブロック）の
   * 前後の文字列（ルビの rt・rp を除く）。ルビの上なら親字の始めを点の文字にする。点が文字の上でなければ null。
   * 返り値 { before, after, lang, vertical, ruby, wordLen, rect }（wordLen はルビの親字の字数（親字を 1 語にする）、
   * rect は点の文字の矩形 [左, 上, 幅, 高さ]、文書の座標）
   */
  function hoverAt(doc, x, y, radius) {
    const lim = (radius || 60) * 2;
    const r = doc.caretRangeFromPoint ? doc.caretRangeFromPoint(x, y) : null;
    if (!r || !isText(r.startContainer)) return null;
    let node = r.startContainer;
    // caretRangeFromPoint は点に近い「文字の間」を返すので、点が文字の後半なら文字はその 1 つ前（斜体などではさらにずれるので前後 2 字を見る）
    // （まず余裕なしで試し、無ければ 1 px、3 px の余裕で。ルビで字間が空いた縦書きの隙間でも近い字を拾う）
    const boxAt = (n, i, t) => {
      if (i < 0 || i >= n.data.length) return null;
      const p = doc.createRange();
      p.setStart(n, i); p.setEnd(n, Math.min(n.data.length, i + 1));
      for (const b of p.getClientRects()) if (x >= b.left - t && x <= b.right + t && y >= b.top - t && y <= b.bottom + t) return b;
      return null;
    };
    // 両方が点を含む（斜体などで矩形が重なる）ときは、中心が点に近い方
    let i = -1, box = null;
    for (const t of [0, 1, 3]) {
      let best = Infinity;
      for (const k of [r.startOffset, r.startOffset - 1, r.startOffset + 1, r.startOffset - 2]) {
        const b = boxAt(node, k, t);
        if (!b) continue;
        const d = Math.hypot(x - (b.left + b.width / 2), y - (b.top + b.height / 2));
        if (d < best) { best = d; box = b; i = k; }
      }
      if (box) break;
    }
    if (!box) return null;
    if (i > 0 && /[\udc00-\udfff]/.test(node.data[i])) i--; // サロゲートの後ろ半分
    const skip = (n) => !!(n.parentElement && n.parentElement.closest('rt, rp, script, style'));
    let ruby = null;
    const el = node.parentElement;
    const rt = el && el.closest('rt, rp');
    const rb = el && el.closest('ruby');
    // ルビの付いた語（rt の上でも親字の上でも）: 親字の全体を 1 語にする（親字の始めを点の文字に）
    let wordLen = null;
    if (rt && !rb) return null;
    if (rb) {
      const t = rb.querySelector('rt');
      ruby = t ? t.textContent.trim() : (rt ? rt.textContent.trim() : null);
      const w = doc.createTreeWalker(rb, NodeFilter.SHOW_TEXT, { acceptNode: (n) => (skip(n) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT) });
      let base = '', first = null, b;
      while ((b = w.nextNode())) { if (!first) first = b; base += b.data; }
      if (!first) return null;
      node = first; i = 0;
      wordLen = Array.from(base.trim()).length || null;
    }
    // 段落（表示がインラインでない最も近い祖先）
    const win = doc.defaultView;
    let blk = node.parentElement;
    while (blk && blk.parentElement && blk !== doc.body) {
      const d = win.getComputedStyle(blk).display;
      if (!/^(inline|contents|ruby)/.test(d)) break;
      blk = blk.parentElement;
    }
    const walker = doc.createTreeWalker(blk || doc.body, NodeFilter.SHOW_TEXT, { acceptNode: (n) => (skip(n) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT) });
    let before = '', after = '', found = false, n;
    while ((n = walker.nextNode())) {
      if (!found) {
        if (n === node) { before += n.data.slice(0, i); after = n.data.slice(i); found = true; }
        else { before += n.data; if (before.length > lim * 2) before = before.slice(-lim); }
      } else {
        if (after.length > lim) break;
        after += n.data;
      }
    }
    if (!found) return null;
    let lang = '';
    for (let e = node.parentElement; e && !lang; e = e.parentElement) {
      lang = e.getAttribute('lang') || e.getAttributeNS('http://www.w3.org/XML/1998/namespace', 'lang') || '';
    }
    const wm = win.getComputedStyle(node.parentElement).writingMode || '';
    return {
      before, after, lang: lang || null, vertical: /^(vertical|tb)/.test(wm), ruby: ruby || null, wordLen,
      rect: [box.left, box.top, box.width, box.height],
    };
  }

  // ---------------------------------------------------------------- ページ割りの計算

  /** 段組みの大きさ（スクロールの大きさ）と 1 ページの大きさからページ数 */
  /**
   * 自前のスクロールバーのつまみ（v0.12.1。連続スクロール）。pos: 帯の始めからの位置、vp: 窓の大きさ、total: 帯の長さ、
   * track: 溝の長さ（いずれも本の流れの向きの CSS 画素）、minLen: つまみの最小の長さ。
   * 返り値 { start（溝の始めから。縦書きは右から）, len }。スクロールできない（帯が窓に収まる）ときは null
   */
  function scrollThumb(pos, vp, total, track, minLen) {
    if (!(total > vp + 1) || !(track > 0)) return null;
    const len = Math.min(track, Math.max(minLen || 0, (track * vp) / total));
    const max = total - vp;
    const f = Math.max(0, Math.min(1, pos / max));
    return { start: f * (track - len), len };
  }

  function pageCount(scrollSize, pageSize) {
    if (!(pageSize > 0)) return 1;
    return Math.max(1, Math.ceil(scrollSize / pageSize - 0.02));
  }

  /** 要素・範囲の位置（スクロールを含む文書の座標）からページ */
  function pageOfOffset(pos, pageSize, pages) {
    if (!(pageSize > 0)) return 0;
    return Math.max(0, Math.min(pages - 1, Math.floor((pos + 1) / pageSize)));
  }

  return {
    INERT, sanitize, elementSteps, pointSteps, cfiFromPoint, cfiFromRange, parseCfi, parseCfiEnd, rangeFromCfi,
    walkText, elementAtSteps, rangeForHit, findText, textOfRange, textAtPoint, hoverAt, pageCount, pageOfOffset, isInert, scrollThumb,
  };
})();

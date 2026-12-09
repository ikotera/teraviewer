// EPUB の読書の窓（S7。R-004・R-010・R-014〜R-027。参照アプリ: ブック）。バンドラ無しの素の JS。
//
// しくみ（docs/steps/S7.md）:
// - 章（spine の 1 項目）ごとに iframe を 1 つ作る（View）。本の文書は Rust の URL スキーム tvbook:// から取り、
//   無害化（EpubCore.sanitize）して <base>（本の中の場所）とアプリの CSS を head に足し、blob: の XHTML として
//   iframe（sandbox="allow-same-origin allow-scripts"）に入れる。iframe はこの画面の CSP を受け継ぐので本の
//   スクリプトは動かず、外部の資源も読まない（PLAN §5）。
// - ページ割りは CSS の段組み（自作。foliate-js を見送った理由は docs/steps/S7.md）。横書きは段が右へ、縦書きは
//   段が下へ並ぶ。1 段 = 1 ページの大きさにし、めくりは文書のスクロールの位置を変えるだけ。
// - 見開きは、同じ章の iframe を 2 つ並べて、それぞれ別のページを見せる（縦書きの段は下へ並ぶので、1 つの
//   iframe では左右に並べられない）。章は見開きの最初の側（右開きなら右）から始める。
// - 固定レイアウト（pre-paginated）は、1 項目 = 1 ページを viewport の大きさで描いて縮小する。見開きの組み合わせは
//   Rust（tv_core::epub::spread::fixed_spreads）が決める。
// - 連続スクロールは章の中のスクロール（章の端で次・前の章へ移る）。
// - 読んでいる章と前後の章だけ iframe を持ち、離れた章は捨てる（読み終えた章のメモリを返す）。
'use strict';

function startEpub() {
  const BK = B.epub;
  const env = TV.env || {};
  const dbg = parseDebug(env.epub);
  const $ = (id) => document.getElementById(id);
  const BASE = convertFileSrc('', 'tvbook') + BK.sid + '/'; // macOS: tvbook://localhost/<sid>/
  const XHTML_NS = 'http://www.w3.org/1999/xhtml';
  const MARGINS = { s: [20, 28], m: [40, 48], l: [72, 72] }; // [左右, 上下]（CSS の画素）
  const GUTTER = 24; // 見開きの中央の隙間
  const THEMES = {
    light: { bg: '#ffffff', fg: '#1d1d1f', link: '#0b57c2', force: false },
    sepia: { bg: '#f4ecd8', fg: '#4a3a28', link: '#7a4b12', force: true },
    dark: { bg: '#1e1e20', fg: '#dcdcde', link: '#8ab4ff', force: true },
  };
  const FONTS = {
    mincho: '"Hiragino Mincho ProN", "Hiragino Mincho Pro", "YuMincho", "Yu Mincho", serif',
    gothic: '"Hiragino Sans", "Hiragino Kaku Gothic ProN", "YuGothic", "Yu Gothic", sans-serif',
  };

  const E = {
    sid: BK.sid,
    spine: BK.spine,
    settings: BK.settings,
    prefs: Object.assign({}, (TV.state && TV.state.reader) || {}),
    fixed: !!BK.fixed_layout,
    // 今の位置（読む順の最初の側のページ）。固定レイアウトでは c が組の最初のページ
    c: 0, p: 0,
    pendingSteps: 0,
    mode: 'paginated', spread: false, geom: null,
    views: [], // View
    back: [],
    anchor: null, // 割り直しで戻る位置（CFI）
    firstShown: false,
    side: null, // 'toc' | 'search' | null
    hits: [],
    hitSel: null,
    fs: false,
  };
  if (dbg.theme) E.prefs.theme = dbg.theme;
  if (dbg.font) E.prefs.font = dbg.font;
  if (dbg.size) E.prefs.size = Number(dbg.size);
  if (dbg.line) E.prefs.line = Number(dbg.line);
  if (dbg.margin) E.prefs.margin = dbg.margin;
  if (dbg.clock) E.prefs.clock = dbg.clock === '1';
  if (dbg.bookcss) E.prefs.book_css = dbg.bookcss === '1';
  const pathIndex = new Map(E.spine.map((s, i) => [s.path, i]));
  const M = { flips: 0, hits: 0, misses: 0, dom: [], paint: [], missWait: [], cross: [], pendingFlip: null, crossStart: null, loads: [] };

  $('ereader').hidden = false;
  $('e-title').textContent = B.title || '';
  $('e-version').textContent = fmt('app.version', { version: TV.version });
  document.title = B.title || 'teraviewer';
  const stage = $('e-stage');
  const viewsEl = $('e-views');

  // ------------------------------------------------------------ 配色（R-010。既定はアプリの外観に合わせる）

  const darkQuery = matchMedia('(prefers-color-scheme: dark)');
  function themeName() {
    const t = E.prefs.theme || 'auto';
    if (t === 'auto') return darkQuery.matches ? 'dark' : 'light';
    return THEMES[t] ? t : 'light';
  }
  function applyStageTheme() {
    const th = THEMES[themeName()];
    document.body.dataset.etheme = themeName();
    stage.style.background = th.bg;
  }
  darkQuery.addEventListener('change', () => { if ((E.prefs.theme || 'auto') === 'auto') restyleAll(); });

  // ------------------------------------------------------------ 寸法と表示モード

  const isLinear = (i) => E.spine[i] && E.spine[i].linear !== false;
  function isFixedItem(i) { const s = E.spine[i]; return !!s && (s.fixed || !s.html); }

  function computeGeom() {
    const W = Math.max(200, stage.clientWidth), H = Math.max(160, stage.clientHeight);
    const lay = E.settings.layout || 'auto';
    let spread;
    if (E.fixed) {
      const rs = BK.rendition_spread;
      if (lay === 'single' || lay === 'continuous') spread = false;
      else if (lay === 'spread') spread = true;
      else spread = rs === 'none' ? false : rs === 'both' ? true : W > H;
    } else {
      spread = lay === 'spread' || (lay === 'auto' && W > H && W >= 2 * 320 + GUTTER);
    }
    const mode = (!E.fixed && lay === 'continuous') ? 'scrolled' : 'paginated';
    if (mode === 'scrolled') spread = false;
    const [mx, my] = MARGINS[E.prefs.margin] || MARGINS.m;
    const pageW = spread ? Math.floor((W - GUTTER) / 2) : W;
    return { W, H, spread, mode, pageW, pageH: H, mx: Math.min(mx, pageW / 6), my: Math.min(my, H / 6) };
  }

  const vertical = () => E.settings.writing_mode === 'vertical';
  const rtl = () => E.settings.direction === 'rtl';

  // ------------------------------------------------------------ 章の iframe（View）

  let viewSeq = 0;
  class View {
    constructor(c) {
      this.c = c;
      this.id = ++viewSeq;
      this.pages = 0;
      this.page = 0;
      this.used = 0;
      this.fixed = isFixedItem(c);
      this.iframe = document.createElement('iframe');
      this.iframe.className = 'eview';
      this.iframe.setAttribute('sandbox', 'allow-same-origin allow-scripts');
      this.iframe.setAttribute('tabindex', '-1');
      this.iframe.setAttribute('aria-label', B.title || '');
      viewsEl.appendChild(this.iframe);
      this.ready = this.load().catch((e) => { this.error = String(e); report(`js_error epub_load c=${c} ${e}`); });
    }
    get doc() { return this.iframe.contentDocument; }
    get win() { return this.iframe.contentWindow; }

    async load() {
      const t0 = performance.now();
      const it = E.spine[this.c];
      const dir = it.path.includes('/') ? it.path.slice(0, it.path.lastIndexOf('/') + 1) : '';
      let src, type;
      if (!it.html) {
        // 画像等を直に spine に入れた本: 1 枚の絵の文書を作る
        src = `<?xml version="1.0" encoding="UTF-8"?><html xmlns="${XHTML_NS}"><head><title></title></head><body style="margin:0"><img src="${escapeAttr(encodePath(it.path.slice(dir.length)))}" alt=""/></body></html>`;
        type = 'application/xhtml+xml';
      } else {
        const res = await fetch(BASE + encodePath(it.path));
        if (!res.ok) throw new Error(`status ${res.status}`);
        src = await res.text();
        type = /html/.test(it.media_type) && !/xhtml/.test(it.media_type) ? 'text/html' : 'application/xhtml+xml';
      }
      const tFetch = performance.now();
      let doc = new DOMParser().parseFromString(src, type);
      if (type !== 'text/html' && doc.getElementsByTagName('parsererror').length) {
        // XML として壊れた文書は HTML として読む（S2 の寛容な読み方に近い）
        doc = new DOMParser().parseFromString(src, 'text/html');
        type = 'text/html';
      }
      this.html = type === 'text/html';
      EpubCore.sanitize(doc);
      let head = doc.querySelector('head');
      if (!head) {
        head = doc.createElementNS(XHTML_NS, 'head');
        head.setAttribute(EpubCore.INERT, '');
        doc.documentElement.insertBefore(head, doc.documentElement.firstChild);
      }
      const base = doc.createElementNS(XHTML_NS, 'base');
      base.setAttribute('href', BASE + encodePath(it.html ? it.path : dir)); // 断片だけのリンク（#fn1）がこの文書を指すように、文書の URL にする
      base.setAttribute(EpubCore.INERT, '');
      head.insertBefore(base, head.firstChild);
      const style = doc.createElementNS(XHTML_NS, 'style');
      style.setAttribute(EpubCore.INERT, '');
      style.id = 'tv-style';
      head.appendChild(style);
      const text = this.html ? '<!DOCTYPE html>' + doc.documentElement.outerHTML : new XMLSerializer().serializeToString(doc);
      this.url = URL.createObjectURL(new Blob([text], { type: this.html ? 'text/html' : 'application/xhtml+xml' }));
      const loaded = new Promise((r) => this.iframe.addEventListener('load', r, { once: true }));
      this.iframe.src = this.url;
      await loaded;
      const d = this.doc;
      if (!d || !d.documentElement) throw new Error(t('epub.docError'));
      // 本の文字の大きさ（利用者の倍率の基準）
      this.baseFont = parseFloat(getComputedStyle(d.documentElement).fontSize) || 16;
      this.hookEvents();
      this.applyStyle();
      await Promise.race([Promise.all([d.fonts ? d.fonts.ready : null, imagesLoaded(d)]), sleep(1500)]);
      if (this.fixed) await this.measureFixed();
      this.measure();
      this.loadMs = performance.now() - t0;
      M.loads.push({ c: this.c, fetch: +(tFetch - t0).toFixed(1), total: +this.loadMs.toFixed(1) });
      // 画像・フォントが後から来て大きさが変わったら、位置を保って割り直す
      if (!this.fixed && window.ResizeObserver) {
        let first = true;
        this.ro = new ResizeObserver(() => { if (first) { first = false; return; } this.onReflow(); });
        this.ro.observe(d.body || d.documentElement);
      }
    }

    destroy() {
      if (this.ro) this.ro.disconnect();
      this.iframe.remove();
      if (this.url) URL.revokeObjectURL(this.url);
      this.dead = true;
    }

    /** アプリの CSS（ページ割り・書字方向・文字・配色）を当てる */
    applyStyle() {
      const d = this.doc;
      if (!d) return;
      const st = d.getElementById('tv-style');
      if (!st) return;
      const g = E.geom;
      const th = THEMES[themeName()];
      const v = vertical();
      const wm = v ? 'vertical-rl' : 'horizontal-tb';
      let css = '@namespace epub "http://www.idpf.org/2007/ops";\n';
      // 本の CSS を使わない（R-022）: link と style を無効にする（要素は消さない。CFI の位置を保つ）
      for (const el of d.querySelectorAll('link[rel~="stylesheet"], style:not(#tv-style)')) {
        if (el.localName === 'link') el.disabled = !E.prefs.book_css;
        else el.media = E.prefs.book_css ? (el.dataset.tvMedia || '') : 'not all';
      }
      if (this.fixed) {
        css += `html, body { overflow: hidden !important; }\n`;
        css += `::selection { background: rgba(10, 100, 220, .3); }\n`;
        st.textContent = css;
        return;
      }
      if (E.settings.writing_override) css += (E.settings.writing_override === 'vertical' ? BK.override_vertical : BK.override_horizontal) + '\n';
      const pageW = g.pageW, pageH = g.pageH, mx = g.mx, my = g.my;
      const cw = Math.max(40, Math.floor(pageW - 2 * mx)), ch = Math.max(40, Math.floor(pageH - 2 * my));
      this.cw = cw; this.ch = ch;
      const scale = Math.max(50, Math.min(300, E.prefs.size || 100)) / 100;
      css += `html { writing-mode: ${wm} !important; -webkit-writing-mode: ${wm} !important; -epub-writing-mode: ${wm} !important;
  margin: 0 !important; padding: 0 !important; border: 0 !important; max-width: none !important; max-height: none !important;
  -webkit-text-size-adjust: none; -webkit-line-box-contain: block glyphs replaced;
  ${scale !== 1 ? `font-size: ${(this.baseFont * scale).toFixed(2)}px !important;` : ''}
  background-color: ${th.bg} !important; color: ${th.fg}; }\n`;
      css += `body { writing-mode: ${wm} !important; -webkit-writing-mode: ${wm} !important; -epub-writing-mode: ${wm} !important;
  box-sizing: content-box !important; border: 0 !important; padding: 0 !important; background-color: transparent !important;
  max-width: none !important; max-height: none !important; min-width: 0 !important; min-height: 0 !important;
  overflow-wrap: break-word; }\n`;
      if (g.mode === 'paginated') {
        css += `html { width: ${pageW}px !important; height: ${pageH}px !important; overflow: hidden !important; }\n`;
        css += `body { margin: ${my}px ${mx}px !important; width: ${cw}px !important; height: ${ch}px !important;
  column-fill: auto !important; column-width: ${v ? ch : cw}px !important; column-gap: ${v ? 2 * my : 2 * mx}px !important;
  column-count: auto !important; }\n`;
      } else {
        css += `html { width: ${pageW}px !important; height: ${pageH}px !important; overflow: auto !important; }\n`;
        css += `body { margin: ${my}px ${mx}px !important; ${v ? `height: ${ch}px !important; width: auto !important;` : `width: ${cw}px !important; height: auto !important;`}
  columns: auto !important; }\n`;
      }
      // 画像（R-019）: ページに収める
      css += `img, svg, video, image { max-width: ${cw}px !important; max-height: ${ch}px !important; object-fit: contain; break-inside: avoid; box-sizing: border-box; }\n`;
      css += `img { height: auto; }\n`;
      // 脚注の本文は本文の中に出さず、ポップアップで出す（R-020）
      css += `aside[epub|type~="footnote"], aside[role~="doc-footnote"] { display: none !important; }\n`;
      css += `[epub\\:type~="footnote"]:is(aside) { display: none !important; }\n`;
      // 書体（R-018）
      if (E.prefs.font && FONTS[E.prefs.font]) {
        css += `html, body, body *:not(code):not(pre):not(kbd):not(samp) { font-family: ${FONTS[E.prefs.font]} !important; }\n`;
      }
      // 行間（R-023）
      if (E.prefs.line > 0) {
        css += `body, body :is(p, div, li, dd, dt, blockquote, span, a, em, strong, b, i, h1, h2, h3, h4, h5, h6, section, td, th) { line-height: ${E.prefs.line} !important; }\n`;
      }
      // 配色（R-010）: セピア・ダークでは本の文字と地の色を上書きする（読めない組み合わせを作らない）
      if (th.force) {
        css += `body *:not(img):not(svg):not(video):not(image) { color: inherit !important; background-color: transparent !important; border-color: currentColor !important; }\n`;
        css += `a, a * { color: ${th.link} !important; }\n`;
      }
      css += `::selection { background: rgba(10, 100, 220, .3); }\n`;
      css += `::highlight(tv-search) { background-color: rgba(255, 190, 0, .55); color: inherit; }\n`;
      css += `::highlight(tv-search-cur) { background-color: rgba(255, 140, 0, .85); color: #000; }\n`;
      st.textContent = css;
    }

    async measureFixed() {
      const d = this.doc;
      let w = 0, h = 0;
      const meta = d.querySelector('meta[name="viewport"]');
      if (meta) {
        const c = meta.getAttribute('content') || '';
        const mw = /width\s*=\s*([0-9.]+)/i.exec(c), mh = /height\s*=\s*([0-9.]+)/i.exec(c);
        if (mw && mh) { w = parseFloat(mw[1]); h = parseFloat(mh[1]); }
      }
      if (!(w > 0 && h > 0)) {
        const svg = d.querySelector('body svg[viewBox]');
        const img = d.querySelector('body img');
        if (svg) {
          const vb = svg.getAttribute('viewBox').split(/[\s,]+/).map(Number);
          if (vb.length === 4) { w = vb[2]; h = vb[3]; }
        } else if (img && img.naturalWidth) {
          w = img.naturalWidth; h = img.naturalHeight;
          img.style.width = '100%'; img.style.height = '100%';
        }
      }
      if (!(w > 0 && h > 0)) { w = 1000; h = 1414; }
      this.fw = Math.min(8000, w); this.fh = Math.min(8000, h);
      this.iframe.style.width = this.fw + 'px';
      this.iframe.style.height = this.fh + 'px';
    }

    /** ページ数を数える */
    measure() {
      const d = this.doc;
      if (!d) return;
      if (this.fixed) { this.pages = 1; return; }
      const se = d.scrollingElement || d.documentElement;
      const g = E.geom;
      if (g.mode === 'scrolled') {
        const total = vertical() ? se.scrollWidth : se.scrollHeight;
        this.pages = EpubCore.pageCount(total, vertical() ? g.pageW : g.pageH);
        return;
      }
      this.pages = vertical() ? EpubCore.pageCount(se.scrollHeight - 1, g.pageH) : EpubCore.pageCount(se.scrollWidth - 1, g.pageW);
    }

    /** ページ p を見せる（段組みのスクロールの位置） */
    show(p) {
      const d = this.doc;
      if (!d || this.fixed) { this.page = 0; return; }
      const se = d.scrollingElement || d.documentElement;
      const g = E.geom;
      this.page = Math.max(0, Math.min(this.pages - 1, p));
      if (g.mode === 'scrolled') return;
      if (vertical()) { se.scrollTop = this.page * g.pageH; se.scrollLeft = 0; } else { se.scrollLeft = this.page * g.pageW; se.scrollTop = 0; }
    }

    /** 文書の中の範囲・要素のページ */
    pageOf(target) {
      const d = this.doc;
      if (!d || this.fixed) return 0;
      let rect = null;
      const empty = (r) => !r || (r.width === 0 && r.height === 0);
      if (target instanceof this.win.Range) {
        const rs = target.getClientRects();
        rect = rs.length ? rs[0] : target.getBoundingClientRect();
        if (empty(rect)) rect = firstRectFrom(d, target.startContainer, target.startOffset);
      } else if (target && target.getBoundingClientRect) {
        rect = target.getBoundingClientRect();
        // 中身の無い要素（ページの印など）は、後ろの最初の文字・絵で測る
        if (empty(rect)) rect = firstRectFrom(d, target, 0, true);
      }
      if (empty(rect)) return 0;
      const se = d.scrollingElement || d.documentElement;
      const g = E.geom;
      if (g.mode === 'scrolled') {
        const pos = vertical() ? (-se.scrollLeft + (g.pageW - rect.right)) : (rect.top + se.scrollTop);
        return EpubCore.pageOfOffset(pos, vertical() ? g.pageW : g.pageH, this.pages);
      }
      const pos = vertical() ? rect.top + se.scrollTop : rect.left + se.scrollLeft;
      return EpubCore.pageOfOffset(pos, vertical() ? g.pageH : g.pageW, this.pages);
    }

    /** 今のページの最初の文字の位置（CFI） */
    cfiAtPage() {
      const d = this.doc;
      if (!d) return null;
      const it = E.spine[this.c];
      if (this.fixed) return EpubCore.cfiFromPoint(d.body || d.documentElement, 0, this.c, it.idref) || `epubcfi(/6/${(this.c + 1) * 2}!/4)`;
      const g = E.geom;
      const pts = vertical()
        ? [[g.pageW - g.mx - 3, g.my + 2], [g.pageW - g.mx - 14, g.my + 10], [g.pageW / 2, g.pageH / 2]]
        : [[g.mx + 2, g.my + 3], [g.mx + 10, g.my + 14], [g.pageW / 2, g.pageH / 2]];
      if (g.mode === 'scrolled') pts.unshift(vertical() ? [g.pageW - g.mx - 3, g.my + 2] : [g.mx + 2, g.my + 3]);
      for (const [x, y] of pts) {
        const r = d.caretRangeFromPoint ? d.caretRangeFromPoint(x, y) : null;
        if (r && d.body && d.body.contains(r.startContainer)) {
          const cfi = EpubCore.cfiFromPoint(r.startContainer, r.startOffset, this.c, it.idref);
          if (cfi) return cfi;
        }
      }
      return `epubcfi(/6/${(this.c + 1) * 2}${it.idref ? '[' + it.idref + ']' : ''}!/4)`;
    }

    onReflow() {
      if (this.dead || this.fixed) return;
      const before = this.pages;
      this.measure();
      if (this.pages !== before && isShown(this)) {
        // 今の位置（CFI）を保って割り直す
        restoreAnchor();
      }
    }

    hookEvents() {
      const d = this.doc;
      d.addEventListener('keydown', onKey);
      d.addEventListener('click', (e) => onDocClick(this, e), true);
      d.addEventListener('copy', (e) => onCopy(this, e));
      d.addEventListener('wheel', (e) => onWheel(e, this), { passive: false });
      d.addEventListener('mousemove', (e) => { if (E.fs) peek(e.clientY + this.iframe.getBoundingClientRect().top); }, { passive: true });
      d.addEventListener('scroll', () => { if (E.geom.mode === 'scrolled' && isShown(this)) onScrolled(this); }, { passive: true });
      d.addEventListener('selectionchange', () => { if (E.side === null) return; });
    }
  }

  /** (node, offset) から文書の順に進み、最初の大きさのある文字・絵の矩形（無ければ null） */
  function firstRectFrom(d, node, offset, after) {
    const w = d.createTreeWalker(d.body || d.documentElement, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
    let start = node;
    if (node.nodeType === 1 && !after && node.childNodes[offset]) start = node.childNodes[offset];
    w.currentNode = start;
    let n = after ? w.nextNode() : start;
    // after: 要素の中身を飛ばして次へ
    if (after) { let x = start; while (x && !x.nextSibling) x = x.parentNode; n = x ? x.nextSibling : null; if (n) w.currentNode = n; }
    for (let k = 0; n && k < 5000; k++, n = w.nextNode()) {
      if (n.nodeType === 3) {
        const i = n.data.search(/\S/);
        if (i >= 0) {
          const r = d.createRange(); r.setStart(n, i); r.setEnd(n, i + 1);
          const rs = r.getClientRects();
          if (rs.length && (rs[0].width || rs[0].height)) return rs[0];
        }
      } else if (/^(img|svg|image|video|hr)$/i.test(n.localName)) {
        const r = n.getBoundingClientRect();
        if (r.width || r.height) return r;
      }
    }
    return null;
  }

  function escapeAttr(s) { return s.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;'); }
  function encodePath(p) { return p.split('/').map(encodeURIComponent).join('/'); }
  function imagesLoaded(d) {
    const imgs = [...d.images].filter((i) => !i.complete);
    return Promise.all(imgs.map((i) => new Promise((r) => { i.addEventListener('load', r, { once: true }); i.addEventListener('error', r, { once: true }); })));
  }

  // ------------------------------------------------------------ 章の iframe の持ち方

  /** 章 c の View（avoid に入っていないもの）。無ければ作る */
  function viewFor(c, avoid) {
    let v = E.views.find((x) => x.c === c && !x.dead && !(avoid && avoid.has(x)));
    if (!v) { v = new View(c); E.views.push(v); }
    v.used = performance.now();
    return v;
  }

  function slotsNeeded() { return E.geom.spread && !E.fixed ? 2 : 1; }

  /** 前後の章を先に読み、離れた章を捨てる */
  function manageViews() {
    const keep = new Set();
    const want = [];
    const cur = shownViews();
    for (const v of cur) keep.add(v);
    if (E.fixed) {
      const sp = fixedSpreads();
      const si = spreadIndexOfFixed(E.c);
      for (const k of [si + 1, si - 1, si + 2]) if (sp[k]) for (const c of sp[k]) want.push(c);
    } else {
      const n = slotsNeeded();
      const nx = nextLinear(E.c), pv = prevLinear(E.c);
      if (nx != null) for (let i = 0; i < n; i++) want.push(nx);
      if (pv != null && E.p < 2 * n) for (let i = 0; i < n; i++) want.push(pv);
    }
    for (const c of want) keep.add(viewFor(c, keep));
    for (const v of [...E.views]) {
      if (!keep.has(v)) { v.destroy(); }
    }
    E.views = E.views.filter((v) => !v.dead);
  }

  function nextLinear(c) { for (let i = c + 1; i < E.spine.length; i++) if (isLinear(i) && E.spine[i].path) return i; return null; }
  function prevLinear(c) { for (let i = c - 1; i >= 0; i--) if (isLinear(i) && E.spine[i].path) return i; return null; }

  // ------------------------------------------------------------ 固定レイアウトの見開き

  function fixedSpreads() {
    if (!E.geom.spread) return E.spine.map((_, i) => [i]);
    return rtl() ? BK.fixed_spreads_rtl : BK.fixed_spreads_ltr;
  }
  function spreadIndexOfFixed(c) {
    const sp = fixedSpreads();
    const i = sp.findIndex((s) => s.includes(c));
    return i < 0 ? 0 : i;
  }

  // ------------------------------------------------------------ 表示

  let shown = []; // { v, p, slot }
  function shownViews() { return shown.map((s) => s.v).filter(Boolean); }
  function isShown(v) { return shown.some((s) => s.v === v); }

  /** 今の位置（E.c・E.p）を描く。必要な章が読めるまで待ち、待っている間は前の絵を残す */
  async function render(reason) {
    const token = ++render.seq;
    const g = E.geom;
    let plan; // [{ c, p }]（読む順）
    if (E.fixed) {
      const sp = fixedSpreads();
      const si = spreadIndexOfFixed(E.c);
      E.c = sp[si][0];
      plan = sp[si].map((c) => ({ c, p: 0 }));
    } else {
      plan = [{ c: E.c, p: E.p }];
      if (g.spread) plan.push({ c: E.c, p: E.p + 1 });
    }
    const used = new Set();
    const views = plan.map((x) => { const v = viewFor(x.c, used); used.add(v); return v; });
    const ready = views.every((v) => v.pages > 0 || v.error);
    if (!ready) {
      showMsg(E.firstShown ? '' : t('reader.loading'), 300);
      await Promise.all(views.map((v) => v.ready));
      if (token !== render.seq) return false;
    }
    if (!E.fixed) {
      const v0 = views[0];
      if (E.p >= v0.pages) E.p = Math.max(0, v0.pages - 1);
      if (g.spread && E.p % 2) E.p -= 1;
      plan[0].p = E.p;
      if (plan[1]) plan[1].p = E.p + 1;
    }
    place(plan, views);
    showMsg(views.some((v) => v.error) ? t('reader.pageError') : '');
    updateIndicators();
    manageViews();
    if (!E.firstShown) {
      E.firstShown = true;
      const v = views[0];
      afterNextPaint().then(() => report(`reader_first_page sid=${E.sid} epub=1 chapter=${E.c} page=${E.p} pages=${v.pages} layout=${g.spread ? 'spread' : g.mode === 'scrolled' ? 'continuous' : 'single'} wm=${E.settings.writing_mode} fixed=${E.fixed} visibility=${document.visibilityState} view=${g.W}x${g.H} load_ms=${(v.loadMs || 0).toFixed(1)}`));
      sleep(3000).then(() => report('reader_malloc {malloc}'));
    }
    savePositionSoon(reason);
    return true;
  }
  render.seq = 0;

  /** iframe を置き場所に置く（読む順 → 画面の左右） */
  function place(plan, views) {
    const g = E.geom;
    for (const v of E.views) if (!views.includes(v)) v.iframe.classList.remove('on');
    shown = plan.map((x, i) => ({ v: views[i], p: x.p }));
    const visual = rtl() ? [...shown].reverse() : shown;
    if (E.fixed) {
      const n = visual.length;
      const slotW = n === 2 ? (g.W - 0) / 2 : g.W;
      visual.forEach((s, i) => {
        const v = s.v;
        const fw = v.fw || 1000, fh = v.fh || 1414;
        const sc = Math.min(slotW / fw, g.H / fh);
        const w = fw * sc, h = fh * sc;
        let x;
        if (n === 2) x = i === 0 ? g.W / 2 - w : g.W / 2; else x = (g.W - w) / 2;
        const y = (g.H - h) / 2;
        Object.assign(v.iframe.style, { left: x + 'px', top: y + 'px', transform: `scale(${sc})`, transformOrigin: '0 0' });
        v.iframe.classList.add('on');
        v.show(0);
      });
      return;
    }
    visual.forEach((s, i) => {
      const v = s.v;
      const x = g.spread ? (i === 0 ? 0 : g.pageW + GUTTER) + (g.W - (2 * g.pageW + GUTTER)) / 2 : 0;
      Object.assign(v.iframe.style, { left: x + 'px', top: '0px', width: g.pageW + 'px', height: g.pageH + 'px', transform: '' });
      if (s.p < v.pages) { v.show(s.p); v.iframe.classList.add('on'); } else v.iframe.classList.remove('on');
    });
    stage.classList.toggle('spread', g.spread);
  }

  let msgTimer = null;
  function showMsg(text, delay) {
    clearTimeout(msgTimer);
    const el = $('e-msg');
    if (!text) { el.hidden = true; return; }
    msgTimer = setTimeout(() => { el.textContent = text; el.hidden = false; }, delay || 0);
  }

  // ------------------------------------------------------------ 移動

  /** d ページ進む（見開きでは 1 組）。章の端は前後の章へ。描けたら true（待つなら false） */
  function step(d) {
    if (!E.geom) return false;
    if (E.fixed) {
      const sp = fixedSpreads();
      const si = spreadIndexOfFixed(E.c) + d;
      if (si < 0 || si >= sp.length) return false;
      E.c = sp[si][0];
      return go('step');
    }
    if (E.geom.mode === 'scrolled') return scrollStep(d);
    const per = E.geom.spread ? 2 : 1;
    const v = shown[0] && shown[0].v;
    if (!v || v.c !== E.c || !(v.pages > 0)) { E.pendingSteps += d; return false; }
    let p = E.p + d * per;
    if (p >= v.pages) {
      const nx = nextLinear(E.c);
      if (nx == null) return false;
      E.c = nx; E.p = 0;
      M.crossStart = performance.now();
    } else if (p < 0) {
      const pv = prevLinear(E.c);
      if (pv == null) return false;
      const pvv = E.views.find((x) => x.c === pv && x.pages > 0);
      E.c = pv;
      if (pvv) { E.p = pvv.pages - 1; if (per === 2) E.p -= E.p % 2; } else { E.p = 1e9; }
      M.crossStart = performance.now();
    } else {
      E.p = p;
    }
    return go('step');
  }

  /** 今の E.c・E.p へ。同じ章の iframe がそろっていればこの場で描く */
  function go(reason) {
    closeNote();
    const sameReady = !E.fixed && shown.length && shown[0].v.c === E.c && shown[0].v.pages > 0 && slotsNeeded() === shown.length;
    if (sameReady) {
      const v0 = shown[0].v;
      if (E.p >= v0.pages) E.p = Math.max(0, v0.pages - 1);
      if (E.geom.spread && E.p % 2) E.p -= 1;
      const plan = [{ c: E.c, p: E.p }];
      if (E.geom.spread) plan.push({ c: E.c, p: E.p + 1 });
      place(plan, shown.map((s) => s.v));
      updateIndicators();
      if (E.p >= v0.pages - 2 * slotsNeeded() || E.p < 2 * slotsNeeded()) manageViews();
      savePositionSoon(reason);
      return true;
    }
    // 別の章: 読み終えていればこの場で描ける
    const fixedReady = E.fixed && fixedSpreads()[spreadIndexOfFixed(E.c)].every((c) => E.views.some((v) => v.c === c && v.pages > 0));
    const otherReady = !E.fixed && E.views.filter((v) => v.c === E.c && v.pages > 0).length >= slotsNeeded();
    if (fixedReady || otherReady) {
      if (E.p === 1e9) { const v = E.views.find((x) => x.c === E.c && x.pages > 0); E.p = v.pages - 1; }
      render(reason).then(() => finishCross());
      return true;
    }
    if (E.p === 1e9) {
      // 前の章の最後のページ: 読んでから決める
      const v = viewFor(E.c);
      v.ready.then(() => { if (E.p === 1e9) { E.p = Math.max(0, v.pages - 1); if (E.geom.spread) E.p -= E.p % 2; } render(reason).then(() => { finishCross(); applyPendingSteps(); }); });
      updateIndicators();
      return false;
    }
    updateIndicators();
    render(reason).then(() => { finishCross(); applyPendingSteps(); });
    return false;
  }

  function finishCross() {
    if (M.crossStart != null) { M.cross.push(performance.now() - M.crossStart); M.crossStart = null; }
    if (M.pendingFlip != null) { M.missWait.push(performance.now() - M.pendingFlip); M.pendingFlip = null; }
  }
  function applyPendingSteps() {
    // 章を読み込む間に来た「次」「前」を取りこぼさない
    while (E.pendingSteps !== 0) {
      const d = Math.sign(E.pendingSteps);
      E.pendingSteps -= d;
      if (!step(d)) break;
    }
  }

  function scrollStep(d) {
    const v = shown[0] && shown[0].v;
    if (!v || !v.doc) return false;
    const se = v.doc.scrollingElement || v.doc.documentElement;
    const g = E.geom;
    if (vertical()) {
      const max = se.scrollWidth - se.clientWidth;
      const cur = -se.scrollLeft; // vertical-rl は右が 0、左へ負
      if ((d > 0 && cur >= max - 2) || (d < 0 && cur <= 2)) return crossScrolled(d);
      se.scrollLeft = -(cur + d * g.pageW * 0.9);
    } else {
      const max = se.scrollHeight - se.clientHeight;
      if ((d > 0 && se.scrollTop >= max - 2) || (d < 0 && se.scrollTop <= 2)) return crossScrolled(d);
      se.scrollTop += d * g.pageH * 0.9;
    }
    onScrolled(v);
    return true;
  }
  function crossScrolled(d) {
    const c = d > 0 ? nextLinear(E.c) : prevLinear(E.c);
    if (c == null) return false;
    E.c = c; E.p = d > 0 ? 0 : 1e9;
    M.crossStart = performance.now();
    return go('step');
  }
  function onScrolled(v) {
    const se = v.doc.scrollingElement || v.doc.documentElement;
    const g = E.geom;
    v.measure();
    const pos = vertical() ? -se.scrollLeft : se.scrollTop;
    E.p = EpubCore.pageOfOffset(pos, vertical() ? g.pageW : g.pageH, v.pages);
    updateIndicators();
    savePositionSoon('scroll');
  }

  /** 章 c の断片（id）・CFI・範囲の所へ（リンク・目次・検索・読書位置） */
  async function goTo(c, target, opts) {
    opts = opts || {};
    if (c == null || !E.spine[c]) return false;
    if (opts.pushBack) pushBack();
    E.c = c; E.p = 0;
    if (E.fixed) { await render('goto'); return true; }
    const v = viewFor(c);
    await v.ready;
    let p = 0;
    let range = null;
    if (target && target.cfi) {
      range = EpubCore.rangeFromCfi(v.doc, target.cfi);
      if (range) p = v.pageOf(range);
      else if (target.progress != null) p = Math.floor(target.progress * v.pages);
    } else if (target && target.frag) {
      const el = v.doc.getElementById(target.frag) || v.doc.querySelector(`[name="${CSS.escape(target.frag)}"]`);
      if (el) p = v.pageOf(el);
    } else if (target && target.range) {
      range = target.range;
      p = v.pageOf(range);
    } else if (target && target.progress != null) {
      p = Math.min(v.pages - 1, Math.floor(target.progress * v.pages));
    }
    if (E.geom.mode === 'scrolled') {
      const se = v.doc.scrollingElement || v.doc.documentElement;
      await render('goto');
      if (range || (target && target.frag)) {
        const el = range ? null : (v.doc.getElementById(target.frag));
        const r = range ? range.getBoundingClientRect() : el ? el.getBoundingClientRect() : null;
        if (r) { if (vertical()) se.scrollLeft += r.right - (E.geom.pageW - E.geom.mx); else se.scrollTop += r.top - E.geom.my; }
      } else if (target && target.progress != null) {
        if (vertical()) se.scrollLeft = -(se.scrollWidth - se.clientWidth) * target.progress; else se.scrollTop = (se.scrollHeight - se.clientHeight) * target.progress;
      }
      onScrolled(v);
      return true;
    }
    E.p = E.geom.spread ? p - (p % 2) : p;
    await render('goto');
    return true;
  }

  function pushBack() {
    const v = shown[0] && shown[0].v;
    E.back.push({ c: E.c, cfi: v ? v.cfiAtPage() : null });
    if (E.back.length > 50) E.back.shift();
    $('e-back').hidden = false;
  }
  async function goBack() {
    const b = E.back.pop();
    $('e-back').hidden = E.back.length === 0;
    if (!b) return;
    await goTo(b.c, b.cfi ? { cfi: b.cfi } : null);
  }

  // ------------------------------------------------------------ 割り直し（窓の大きさ・表示の設定）

  function captureAnchor() {
    const v = shown[0] && shown[0].v;
    if (v && v.doc && v.pages > 0) E.anchor = { c: v.c, cfi: v.cfiAtPage() };
  }
  async function restoreAnchor() {
    const a = E.anchor;
    if (!a) return;
    const v = shown[0] && shown[0].v;
    if (!v || v.c !== a.c) return;
    const r = EpubCore.rangeFromCfi(v.doc, a.cfi);
    if (!r) return;
    let p = v.pageOf(r);
    if (E.geom.spread) p -= p % 2;
    if (p !== E.p) { E.p = p; go('reflow'); }
  }

  async function relayout(keepAnchor) {
    if (keepAnchor !== false) captureAnchor();
    E.geom = computeGeom();
    applyStageTheme();
    for (const v of E.views) {
      if (!v.doc) continue;
      v.applyStyle();
    }
    // 並べ方が変わると要る iframe の数も変わる
    for (const v of E.views) if (v.doc) v.measure();
    if (E.anchor) {
      const a = E.anchor;
      E.c = a.c;
      const v = viewFor(a.c);
      await v.ready;
      const r = EpubCore.rangeFromCfi(v.doc, a.cfi);
      let p = r ? v.pageOf(r) : 0;
      if (E.geom.spread) p -= p % 2;
      E.p = p;
    }
    shown = [];
    await render('relayout');
    if (E.geom.mode === 'scrolled' && E.anchor) {
      const v = shown[0].v;
      const r = EpubCore.rangeFromCfi(v.doc, E.anchor.cfi);
      if (r) await goTo(E.c, { range: r });
    }
    renderToolbar();
  }
  function restyleAll() {
    captureAnchor();
    applyStageTheme();
    for (const v of E.views) if (v.doc) { v.applyStyle(); v.measure(); }
    restoreAnchor().then(() => go('restyle'));
    renderToolbar();
  }

  let resizeTimer = null;
  window.addEventListener('resize', () => {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => relayout(), 150);
  });

  // ------------------------------------------------------------ 表示（ページ番号・時計・目次の今の項目）

  /** 目次・ページ番号の一覧を読む順に平らにしたもの */
  function flatNav(items, out, depth) {
    out = out || []; depth = depth || 0;
    for (const it of items || []) { out.push(Object.assign({ depth }, it)); flatNav(it.children, out, depth + 1); }
    return out;
  }
  const FLAT_TOC = (BK.toc && BK.toc.length) ? flatNav(BK.toc) : E.spine.map((s, i) => ({ label: fmt('epub.chapterN', { n: i + 1 }), spine: i, children: [], depth: 0 })).filter((x) => isLinear(x.spine));
  const FLAT_PL = flatNav(BK.page_list);

  /** 断片（id）の要素のページ（View ごと・割り方ごとに覚える） */
  function fragPage(v, frag) {
    if (!v || !v.doc) return 1e9;
    if (!v.fragPages || v.fragKey !== geomKey() + '|' + v.pages) { v.fragPages = new Map(); v.fragKey = geomKey() + '|' + v.pages; }
    let p = v.fragPages.get(frag);
    if (p == null) {
      const el = v.doc.getElementById(frag);
      p = el ? v.pageOf(el) : 1e9;
      v.fragPages.set(frag, p);
    }
    return p;
  }

  /** 今の位置の項目（読む順で、今の位置より前にある最後の項目） */
  function currentEntry(flat, c, p) {
    const v = shown[0] && shown[0].v && shown[0].v.c === c ? shown[0].v : null;
    const lastPage = p + (E.geom && E.geom.spread ? 1 : 0);
    let best = null;
    for (const it of flat) {
      if (it.spine == null) continue;
      if (it.spine < c) { if (!best || best.spine <= it.spine) best = it; continue; }
      if (it.spine > c) continue;
      if (!it.frag) { best = it; continue; }
      if (fragPage(v, it.frag) <= lastPage) best = it;
    }
    return best;
  }

  function chapterLabel(c) {
    const it = currentEntry(FLAT_TOC, c, c === E.c ? E.p : 0);
    return it ? it.label : '';
  }
  function chapterTitleOf(c) {
    let best = null;
    for (const it of FLAT_TOC) {
      if (it.spine == null || it.spine > c) continue;
      if (!best || it.spine > best.spine || (it.spine === best.spine && !it.frag && best.frag)) best = it;
    }
    return best ? best.label : '';
  }

  /** ページ番号の一覧（page-list）の今の項目（R-024） */
  function pageListLabel() {
    if (!FLAT_PL.length) return null;
    const it = currentEntry(FLAT_PL, E.c, E.p);
    return it ? it.label : null;
  }

  function updateIndicators() {
    const v = shown[0] && shown[0].v;
    const pages = v && v.c === E.c ? v.pages : 0;
    let left = '', right = '';
    if (E.fixed) {
      const sp = fixedSpreads();
      const si = spreadIndexOfFixed(E.c);
      const s = sp[si] || [E.c];
      left = s.length > 1 ? fmt('reader.pageSpread', { first: s[0] + 1, last: s[s.length - 1] + 1, count: E.spine.length }) : fmt('reader.page', { page: E.c + 1, count: E.spine.length });
    } else if (pages > 0) {
      const last = Math.min(pages, E.p + (E.geom.spread ? 2 : 1));
      left = fmt('epub.pageInChapter', { page: last > E.p + 1 ? `${E.p + 1}–${last}` : String(E.p + 1), count: pages });
      const remain = Math.max(0, pages - last);
      right = remain > 0 ? fmt(remain === 1 ? 'epub.remainOne' : 'epub.remain', { count: formatNumber(remain) }) : t('epub.lastPageOfChapter');
    } else {
      left = t('reader.loading');
    }
    const pl = pageListLabel();
    $('e-pageno').textContent = pl ? fmt('epub.pageLabel', { label: pl }) + '　' + left : left;
    $('e-remain').textContent = right;
    $('e-chapter').textContent = chapterLabel(E.c);
    if (E.side === 'toc') markTocCurrent();
  }
  const geomKey = () => E.geom ? `${E.geom.pageW}x${E.geom.pageH}|${E.prefs.size}|${E.prefs.font}|${E.prefs.line}|${E.prefs.margin}|${E.settings.writing_mode}|${E.prefs.book_css}` : '';

  // 時計（R-025）: 分が変わるときだけ書き換える（無操作のときにタイマーを回し続けない）
  let clockTimer = null;
  function updateClock() {
    clearTimeout(clockTimer);
    const el = $('e-clock');
    el.hidden = !E.prefs.clock;
    if (!E.prefs.clock) return;
    const now = new Date();
    el.textContent = new Intl.DateTimeFormat(UI_LOCALE, { hour: '2-digit', minute: '2-digit' }).format(now);
    const ms = 60000 - (now.getSeconds() * 1000 + now.getMilliseconds()) + 30;
    clockTimer = setTimeout(updateClock, ms);
  }

  // ------------------------------------------------------------ 読書位置（EPUB CFI）

  let saveTimer = null;
  function savePositionSoon() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(savePosition, 500);
  }
  function savePosition() {
    clearTimeout(saveTimer);
    const v = shown[0] && shown[0].v;
    if (!v || !v.doc || !(v.pages > 0)) return;
    const cfi = v.cfiAtPage();
    if (!cfi) return;
    E.anchor = { c: v.c, cfi };
    const cp = E.fixed ? 0 : (E.p + (E.geom.spread ? 2 : 1)) / Math.max(1, v.pages);
    invoke('epub_save_position', { sid: E.sid, cfi, chapter: v.c, chapterProgress: Math.min(1, E.p === 0 ? 0 : cp) })
      .catch((e) => report(`js_error epub_save_position ${e}`));
  }
  window.addEventListener('pagehide', savePosition);

  // ------------------------------------------------------------ キー・マウス

  function onKey(e) {
    if (e.defaultPrevented) return;
    const tgt = e.target;
    const inField = tgt && (tgt.localName === 'input' || tgt.localName === 'textarea' || tgt.localName === 'select');
    if (e.key === 'Escape') {
      if (!$('e-note').hidden) { closeNote(); e.preventDefault(); return; }
      if (!$('e-prefs').hidden) { togglePrefs(false); e.preventDefault(); return; }
      if (E.side === 'search') { setSide(null); stage.focus({ preventScroll: true }); e.preventDefault(); return; }
      return;
    }
    if (e.metaKey && !e.altKey && !e.ctrlKey) {
      if (e.key === '=' || e.key === '+' || e.key === ';') { e.preventDefault(); setPrefs({ size: nextSize(1) }); }
      else if (e.key === '-') { e.preventDefault(); setPrefs({ size: nextSize(-1) }); }
      else if (e.key === '0') { e.preventDefault(); setPrefs({ size: 100 }); }
      else if (e.key === 'f' || e.key === 'F') { e.preventDefault(); openSearch(); }
      else if (e.key === '[') { e.preventDefault(); goBack(); }
      return;
    }
    if (inField || e.ctrlKey || e.altKey || e.metaKey) return;
    const scrolled = E.geom && E.geom.mode === 'scrolled';
    const L = rtl() ? 1 : -1; // ← で進む量
    switch (e.key) {
      case 'ArrowLeft': e.preventDefault(); step(L); break;
      case 'ArrowRight': e.preventDefault(); step(-L); break;
      case ' ': e.preventDefault(); step(e.shiftKey ? -1 : 1); break;
      case 'PageDown': e.preventDefault(); step(1); break;
      case 'PageUp': e.preventDefault(); step(-1); break;
      case 'ArrowDown': if (scrolled && !vertical()) return; e.preventDefault(); step(1); break;
      case 'ArrowUp': if (scrolled && !vertical()) return; e.preventDefault(); step(-1); break;
      case 'Home': e.preventDefault(); E.p = 0; go('key'); break;
      case 'End': e.preventDefault(); E.p = 1e8; go('key'); break;
      default:
    }
  }
  document.addEventListener('keydown', onKey);

  // 窓の左右のクリックでめくる（本の文書の中では、リンク・選択でなければ）
  function onDocClick(v, e) {
    const d = v.doc;
    const a = e.target.closest ? e.target.closest('a[href], area[href]') : null;
    const svgA = !a && e.target.closest ? e.target.closest('a') : null;
    const link = a || (svgA && (svgA.getAttribute('href') || svgA.getAttributeNS('http://www.w3.org/1999/xlink', 'href')) ? svgA : null);
    if (link) {
      e.preventDefault();
      e.stopPropagation();
      onLink(v, link);
      return;
    }
    const sel = d.getSelection();
    if (sel && !sel.isCollapsed) return;
    if (!$('e-note').hidden) { closeNote(); return; }
    const r = v.iframe.getBoundingClientRect();
    const x = (r.left + e.clientX * (v.fixed ? scaleOf(v) : 1) - stage.getBoundingClientRect().left) / Math.max(1, stage.clientWidth);
    const L = rtl() ? 1 : -1;
    if (x < 0.25) step(L); else if (x > 0.75) step(-L);
  }
  const scaleOf = (v) => { const m = /scale\(([0-9.]+)\)/.exec(v.iframe.style.transform || ''); return m ? parseFloat(m[1]) : 1; };
  stage.addEventListener('click', (e) => {
    if (e.target !== stage && e.target !== viewsEl) return;
    const x = (e.clientX - stage.getBoundingClientRect().left) / Math.max(1, stage.clientWidth);
    const L = rtl() ? 1 : -1;
    if (x < 0.5) step(L); else step(-L);
  });

  // トラックパッドの横のスワイプでめくる（ページ割りのとき）
  let wheelAcc = 0, wheelLock = 0;
  function onWheel(e) {
    if (!E.geom || E.geom.mode === 'scrolled' || e.ctrlKey) return;
    const dx = e.deltaX, dy = e.deltaY;
    const main = Math.abs(dx) > Math.abs(dy) ? dx : (vertical() ? 0 : dy);
    if (!main) return;
    e.preventDefault();
    const now = performance.now();
    if (now < wheelLock) return;
    wheelAcc += main;
    if (Math.abs(wheelAcc) > 60) {
      const right = wheelAcc > 0; // 指を左へ動かす（deltaX > 0）
      wheelAcc = 0;
      wheelLock = now + 350;
      if (Math.abs(dx) > Math.abs(dy)) step(right ? (rtl() ? -1 : 1) : (rtl() ? 1 : -1));
      else step(right ? 1 : -1);
    }
  }
  stage.addEventListener('wheel', onWheel, { passive: false });

  // ------------------------------------------------------------ リンク（R-021）・脚注（R-020）

  function isNoteRef(a) {
    const t = (a.getAttributeNS('http://www.idpf.org/2007/ops', 'type') || a.getAttribute('epub:type') || '') + ' ' + (a.getAttribute('role') || '');
    return /\b(noteref|doc-noteref)\b/.test(t);
  }

  function resolveLink(v, a) {
    const raw = a.getAttribute('href') || a.getAttributeNS('http://www.w3.org/1999/xlink', 'href') || '';
    let u;
    try { u = new URL(raw, v.doc.baseURI); } catch (e) { return null; }
    if (u.href.startsWith(BASE)) {
      const path = decodeURIComponent(u.href.slice(BASE.length).split('#')[0].split('?')[0]);
      const frag = u.hash ? decodeURIComponent(u.hash.slice(1)) : null;
      const c = pathIndex.has(path) ? pathIndex.get(path) : (path === '' || path.endsWith('/') ? v.c : undefined);
      return { internal: true, c, frag, path };
    }
    if (/^(https?|mailto):/i.test(u.href)) return { internal: false, url: u.href };
    return null;
  }

  async function onLink(v, a) {
    const t = resolveLink(v, a);
    if (!t) return;
    if (!t.internal) {
      invoke('open_external', { url: t.url }).catch((e) => report(`js_error open_external ${e}`));
      return;
    }
    if (t.c == null) return;
    if (isNoteRef(a) && t.frag) {
      if (await showNote(v, a, t)) return;
    }
    await goTo(t.c, t.frag ? { frag: t.frag } : null, { pushBack: true });
  }

  async function showNote(v, a, t) {
    let doc = null;
    if (t.c === v.c) doc = v.doc;
    else {
      const other = E.views.find((x) => x.c === t.c && x.doc);
      if (other) doc = other.doc;
      else {
        try {
          const res = await fetch(BASE + encodePath(E.spine[t.c].path));
          const src = await res.text();
          doc = new DOMParser().parseFromString(src, 'application/xhtml+xml');
          if (doc.getElementsByTagName('parsererror').length) doc = new DOMParser().parseFromString(src, 'text/html');
          EpubCore.sanitize(doc);
        } catch (e) { return false; }
      }
    }
    let el = doc.getElementById(t.frag);
    if (!el) return false;
    // 脚注の本文: aside・li・div を優先（印の a だけを指すときは親の段落）
    if (/^(a|span|sup)$/i.test(el.localName)) el = el.closest('aside, li, p, div') || el;
    const box = $('e-note-body');
    box.textContent = '';
    const docBase = new URL(encodePath(E.spine[t.c].path), BASE);
    const clone = document.importNode(el, true);
    for (const x of clone.querySelectorAll('*')) {
      for (const at of [...x.attributes]) {
        const n = at.name.toLowerCase();
        if (n.startsWith('on') || n === 'style' || n === 'class' || n === 'id') x.removeAttribute(at.name);
      }
      if (x.localName === 'script' || x.localName === 'style') x.remove();
      if (x.localName === 'img' && x.getAttribute('src')) x.setAttribute('src', new URL(x.getAttribute('src'), docBase).href);
      if (x.localName === 'a') x.setAttribute('data-href', x.getAttribute('href') || ''), x.removeAttribute('href');
    }
    box.appendChild(clone);
    // 戻りの印（↩ 等の noteback）は消す
    for (const x of box.querySelectorAll('a')) if (/^[\s↩︎↑^＊*]+$/.test(x.textContent || '') || /backlink|noteback/.test(x.getAttribute('data-href') || '')) x.remove();
    const note = $('e-note');
    note.hidden = false;
    // 押した所の近くに出す
    const fr = v.iframe.getBoundingClientRect();
    const ar = a.getBoundingClientRect();
    const sc = v.fixed ? scaleOf(v) : 1;
    const sr = stage.getBoundingClientRect();
    const ax = fr.left + ar.left * sc - sr.left, ay = fr.top + ar.bottom * sc - sr.top;
    const w = Math.min(420, sr.width - 24);
    note.style.width = w + 'px';
    const left = Math.max(12, Math.min(sr.width - w - 12, ax - w / 2));
    note.style.left = left + 'px';
    const h = note.offsetHeight;
    note.style.top = (ay + 8 + h < sr.height - 8 ? ay + 8 : Math.max(8, fr.top + ar.top * sc - sr.top - h - 8)) + 'px';
    note.dataset.c = String(t.c);
    note.dataset.frag = t.frag;
    report(`epub_note shown chapter=${t.c} frag=${t.frag} chars=${box.textContent.length}`);
    return true;
  }
  function closeNote() { const n = $('e-note'); if (!n.hidden) n.hidden = true; }
  $('e-note-go').addEventListener('click', () => {
    const n = $('e-note');
    closeNote();
    goTo(Number(n.dataset.c), { frag: n.dataset.frag }, { pushBack: true });
  });
  $('e-back').addEventListener('click', () => goBack());

  // ------------------------------------------------------------ コピー（R-027。既定はルビを含めない）

  function onCopy(v, e) {
    const sel = v.doc.getSelection();
    if (!sel || sel.isCollapsed || !sel.rangeCount) return;
    const text = EpubCore.textOfRange(sel.getRangeAt(0), !!E.prefs.copy_ruby);
    e.clipboardData.setData('text/plain', text);
    e.preventDefault();
    report(`epub_copy chars=${[...text].length} ruby=${!!E.prefs.copy_ruby}`);
  }

  /** 選んでいる範囲の CFI（S9 のハイライトで使う） */
  function selectionCfi() {
    for (const v of shownViews()) {
      const sel = v.doc && v.doc.getSelection();
      if (sel && !sel.isCollapsed && sel.rangeCount) return EpubCore.cfiFromRange(sel.getRangeAt(0), v.c, E.spine[v.c].idref);
    }
    return null;
  }

  /** マウスの位置の単語（S12 の辞書連携の下準備。送る処理は S12） */
  function wordAt(clientX, clientY) {
    for (const v of shownViews()) {
      const r = v.iframe.getBoundingClientRect();
      if (clientX < r.left || clientX > r.right || clientY < r.top || clientY > r.bottom) continue;
      const sc = v.fixed ? scaleOf(v) : 1;
      return EpubCore.textAtPoint(v.doc, (clientX - r.left) / sc, (clientY - r.top) / sc);
    }
    return null;
  }
  window.__tvEpub = { selectionCfi, wordAt, state: () => ({ c: E.c, p: E.p, geom: E.geom, views: E.views.map((v) => ({ c: v.c, pages: v.pages })) }) };

  // ------------------------------------------------------------ サイドバー（目次 R-015・検索 R-026）

  function setSide(kind) {
    E.side = kind;
    const side = $('e-side');
    side.hidden = !kind;
    $('e-toc-btn').classList.toggle('on', kind === 'toc');
    invoke('reader_thumbs', { shown: kind === 'toc' }).catch(() => {});
    if (kind === 'toc') renderToc();
    if (kind === 'search') renderHits();
    if (!kind) clearSearchHighlight();
    // サイドバーの分だけ本文の幅が変わる
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => relayout(), 0);
  }

  function renderToc() {
    $('e-side-head').textContent = t('epub.toc');
    const list = $('e-side-list');
    list.textContent = '';
    const items = BK.toc && BK.toc.length ? BK.toc : FLAT_TOC;
    const add = (arr, depth) => {
      for (const it of arr) {
        const el = document.createElement('div');
        el.className = 'toc-item';
        el.style.paddingLeft = 14 + depth * 14 + 'px';
        el.textContent = it.label || '—';
        if (it.spine != null || it.external) {
          el.tabIndex = 0;
          el.addEventListener('click', () => {
            if (it.external) { invoke('open_external', { url: it.external }).catch(() => {}); return; }
            goTo(it.spine, it.frag ? { frag: it.frag } : null);
            stage.focus({ preventScroll: true });
          });
          el.dataset.spine = String(it.spine);
          if (it.frag) el.dataset.frag = it.frag;
        } else el.classList.add('heading');
        list.appendChild(el);
        add(it.children || [], depth + 1);
      }
    };
    add(items, 0);
    markTocCurrent(true);
  }

  function markTocCurrent(scroll) {
    const list = $('e-side-list');
    const cur = currentEntry(FLAT_TOC, E.c, E.p);
    const idx = cur ? FLAT_TOC.findIndex((x) => x.spine === cur.spine && x.frag === cur.frag && x.label === cur.label) : -1;
    const items = [...list.querySelectorAll('.toc-item')];
    items.forEach((el, i) => el.classList.toggle('cur', i === idx));
    if (scroll && items[idx]) items[idx].scrollIntoView({ block: 'center' });
  }

  function openSearch() {
    const input = $('e-search');
    input.focus();
    input.select();
  }
  $('e-search').addEventListener('keydown', async (e) => {
    if (e.key === 'Enter') { e.preventDefault(); await runSearch(e.target.value); }
    else if (e.key === 'Escape') { e.preventDefault(); e.target.value = ''; setSide(null); stage.focus({ preventScroll: true }); }
  });

  async function runSearch(q) {
    q = (q || '').trim();
    if (!q) { setSide(null); return; }
    const t0 = performance.now();
    $('e-side-head').textContent = t('epub.searching');
    if (E.side !== 'search') { E.side = 'search'; $('e-side').hidden = false; clearTimeout(resizeTimer); resizeTimer = setTimeout(() => relayout(), 0); }
    try {
      const r = await invoke('epub_search', { sid: E.sid, query: q, max: 500 });
      E.hits = r.hits;
      E.hitsTruncated = r.truncated;
      E.query = q;
      report(`epub_search_ui query_chars=${[...q].length} hits=${r.hits.length} roundtrip_ms=${(performance.now() - t0).toFixed(1)} index_ms=${r.index_ms == null ? '-' : r.index_ms.toFixed(1)} search_ms=${r.search_ms.toFixed(2)}`);
    } catch (e) {
      E.hits = [];
      report(`js_error epub_search ${e}`);
    }
    renderHits();
  }

  function renderHits() {
    const list = $('e-side-list');
    list.textContent = '';
    $('e-side-head').textContent = E.query ? fmt(E.hitsTruncated ? 'epub.hitsMore' : E.hits.length === 1 ? 'epub.hitsOne' : 'epub.hits', { count: formatNumber(E.hits.length), query: E.query }) : t('epub.search');
    E.hits.forEach((h, i) => {
      const el = document.createElement('div');
      el.className = 'hit';
      el.tabIndex = 0;
      const ch = document.createElement('div');
      ch.className = 'hit-ch';
      ch.textContent = chapterTitleOf(h.spine) || fmt('epub.chapterN', { n: h.spine + 1 });
      const tx = document.createElement('div');
      tx.className = 'hit-tx';
      const mk = document.createElement('mark');
      mk.textContent = h.matched;
      tx.append(document.createTextNode(h.before), mk, document.createTextNode(h.after));
      el.append(ch, tx);
      el.addEventListener('click', () => goToHit(i));
      list.appendChild(el);
    });
  }

  async function goToHit(i) {
    const h = E.hits[i];
    if (!h) return;
    for (const el of $('e-side-list').querySelectorAll('.hit.cur')) el.classList.remove('cur');
    const el = $('e-side-list').children[i];
    if (el) el.classList.add('cur');
    E.hitSel = i;
    const v = viewFor(h.spine);
    await v.ready;
    const r = EpubCore.rangeForHit(v.doc, h);
    if (!r) { report(`epub_hit_unmapped spine=${h.spine} offset=${h.offset}`); await goTo(h.spine, null); return; }
    await goTo(h.spine, { range: r });
    highlightHits(h.spine, i);
    report(`epub_hit_shown spine=${h.spine} offset=${h.offset} text=${JSON.stringify(r.toString())} page=${E.p}`);
  }

  /** 今の章の当たりを全部薄く、選んだ当たりを濃く（CSS Custom Highlight。文書の DOM は変えない） */
  function highlightHits(c, curIdx) {
    for (const v of E.views) {
      if (v.c !== c || !v.doc || !v.win.CSS || !v.win.CSS.highlights) continue;
      const all = [], cur = [];
      E.hits.forEach((h, i) => {
        if (h.spine !== c) return;
        const r = EpubCore.rangeForHit(v.doc, h);
        if (r) (i === curIdx ? cur : all).push(r);
      });
      v.win.CSS.highlights.set('tv-search', new v.win.Highlight(...all));
      v.win.CSS.highlights.set('tv-search-cur', new v.win.Highlight(...cur));
    }
  }
  function clearSearchHighlight() {
    for (const v of E.views) if (v.win && v.win.CSS && v.win.CSS.highlights) v.win.CSS.highlights.clear();
  }

  // ------------------------------------------------------------ 表示の設定（R-010・R-016・R-018・R-022・R-023・R-025）

  const SIZES = [70, 80, 90, 100, 110, 120, 135, 150, 170, 200, 240, 300];
  function nextSize(d) {
    const cur = E.prefs.size || 100;
    if (d > 0) return SIZES.find((s) => s > cur) || SIZES[SIZES.length - 1];
    return [...SIZES].reverse().find((s) => s < cur) || SIZES[0];
  }

  async function setPrefs(patch) {
    const before = Object.assign({}, E.prefs);
    Object.assign(E.prefs, patch);
    try {
      E.prefs = await invoke('reader_prefs', { prefs: E.prefs });
    } catch (e) {
      report(`js_error reader_prefs ${e}`);
    }
    onPrefsChanged(before);
  }
  function onPrefsChanged(before) {
    const layoutKeys = ['size', 'font', 'line', 'margin', 'book_css'];
    if (layoutKeys.some((k) => before[k] !== E.prefs[k])) relayout();
    else if (before.theme !== E.prefs.theme) restyleAll();
    updateClock();
    renderPrefs();
    renderToolbar();
  }
  listen('reader-prefs', (ev) => {
    const before = Object.assign({}, E.prefs);
    E.prefs = ev.payload;
    onPrefsChanged(before);
  });

  async function setBookSettings(patch) {
    const before = E.settings;
    try {
      E.settings = await invoke('epub_save_settings', { sid: E.sid, patch });
    } catch (e) {
      report(`js_error epub_save_settings ${e}`);
      return;
    }
    if (before.writing_mode !== E.settings.writing_mode || before.writing_override !== E.settings.writing_override) {
      // 書字方向が変わると段の向きも変わる。読み込み済みの章の CSS を当て直して割り直す
      await relayout();
    } else if (before.layout !== E.settings.layout || before.direction !== E.settings.direction) {
      await relayout();
    }
    renderPrefs();
    renderToolbar();
  }

  function togglePrefs(force) {
    const p = $('e-prefs');
    p.hidden = force != null ? !force : !p.hidden;
    if (!p.hidden) renderPrefs();
  }

  function renderPrefs() {
    const P = E.prefs;
    for (const b of document.querySelectorAll('#e-prefs [data-theme]')) b.classList.toggle('on', b.dataset.theme === (P.theme || 'auto'));
    for (const b of document.querySelectorAll('#e-prefs [data-font]')) b.classList.toggle('on', b.dataset.font === (P.font || 'book'));
    for (const b of document.querySelectorAll('#e-prefs [data-margin]')) b.classList.toggle('on', b.dataset.margin === (P.margin || 'm'));
    for (const b of document.querySelectorAll('#e-prefs [data-line]')) b.classList.toggle('on', Number(b.dataset.line) === (P.line || 0));
    const wm = E.settings.writing_override || 'auto';
    for (const b of document.querySelectorAll('#e-prefs [data-wm]')) b.classList.toggle('on', b.dataset.wm === wm);
    const dir = E.settings.direction_set ? E.settings.direction : 'auto';
    for (const b of document.querySelectorAll('#e-prefs [data-dir]')) b.classList.toggle('on', b.dataset.dir === dir);
    $('e-size').textContent = fmt('reader.zoom', { percent: P.size || 100 });
    $('e-bookcss').checked = P.book_css !== false;
    $('e-clockcb').checked = !!P.clock;
    $('e-rubycb').checked = !!P.copy_ruby;
  }

  for (const b of document.querySelectorAll('#e-prefs [data-theme]')) b.addEventListener('click', () => setPrefs({ theme: b.dataset.theme }));
  for (const b of document.querySelectorAll('#e-prefs [data-font]')) b.addEventListener('click', () => setPrefs({ font: b.dataset.font }));
  for (const b of document.querySelectorAll('#e-prefs [data-margin]')) b.addEventListener('click', () => setPrefs({ margin: b.dataset.margin }));
  for (const b of document.querySelectorAll('#e-prefs [data-line]')) b.addEventListener('click', () => setPrefs({ line: Number(b.dataset.line) }));
  for (const b of document.querySelectorAll('#e-prefs [data-wm]')) b.addEventListener('click', () => setBookSettings({ writing_mode: b.dataset.wm }));
  for (const b of document.querySelectorAll('#e-prefs [data-dir]')) b.addEventListener('click', () => setBookSettings({ direction: b.dataset.dir }));
  $('e-smaller').addEventListener('click', () => setPrefs({ size: nextSize(-1) }));
  $('e-bigger').addEventListener('click', () => setPrefs({ size: nextSize(1) }));
  $('e-bookcss').addEventListener('change', (e) => setPrefs({ book_css: e.target.checked }));
  $('e-clockcb').addEventListener('change', (e) => setPrefs({ clock: e.target.checked }));
  $('e-rubycb').addEventListener('change', (e) => setPrefs({ copy_ruby: e.target.checked }));
  $('e-prefs-btn').addEventListener('click', (e) => { e.stopPropagation(); togglePrefs(); });
  $('e-toc-btn').addEventListener('click', () => setSide(E.side === 'toc' ? null : 'toc'));
  document.addEventListener('mousedown', (e) => {
    const p = $('e-prefs');
    if (!p.hidden && !p.contains(e.target) && e.target !== $('e-prefs-btn')) togglePrefs(false);
    const n = $('e-note');
    if (!n.hidden && !n.contains(e.target)) closeNote();
  });

  function renderToolbar() {
    const lay = E.settings.layout || 'auto';
    for (const k of ['continuous', 'single', 'spread', 'auto']) $('e-lay-' + k).classList.toggle('on', lay === k);
    $('e-lay-continuous').disabled = E.fixed;
  }
  for (const k of ['continuous', 'single', 'spread', 'auto']) $('e-lay-' + k).addEventListener('click', () => setBookSettings({ layout: k }));
  for (const b of document.querySelectorAll('#etoolbar button')) b.addEventListener('mouseup', () => setTimeout(() => { if ($('e-prefs').hidden) stage.focus({ preventScroll: true }); }, 0));

  listen('menu', (ev) => {
    const id = ev.payload;
    if (id.startsWith('r-layout-')) setBookSettings({ layout: id.slice(9) });
    else if (id === 'r-dir-rtl') setBookSettings({ direction: 'rtl' });
    else if (id === 'r-dir-ltr') setBookSettings({ direction: 'ltr' });
    else if (id.startsWith('r-e-wm-')) setBookSettings({ writing_mode: id.slice(7) });
    else if (id.startsWith('r-e-theme-')) setPrefs({ theme: id.slice(10) });
    else if (id === 'r-e-bigger') setPrefs({ size: nextSize(1) });
    else if (id === 'r-e-smaller') setPrefs({ size: nextSize(-1) });
    else if (id === 'r-e-reset') setPrefs({ size: 100 });
    else if (id === 'r-e-prefs') togglePrefs();
    else if (id === 'r-e-clock') setPrefs({ clock: !E.prefs.clock });
    else if (id === 'r-e-bookcss') setPrefs({ book_css: !E.prefs.book_css });
    else if (id === 'r-e-toc') setSide(E.side === 'toc' ? null : 'toc');
    else if (id === 'r-e-find') openSearch();
    else if (id === 'r-e-back') goBack();
    else if (id === 'r-e-next-chapter') { const c = nextLinear(E.c); if (c != null) goTo(c, null); }
    else if (id === 'r-e-prev-chapter') { const c = prevLinear(E.c); if (c != null) goTo(c, null); }
    else if (id === 'r-next') step(1);
    else if (id === 'r-prev') step(-1);
    else if (id === 'r-first') { const c = nextLinear(-1); goTo(c == null ? 0 : c, null); }
    else if (id === 'r-last') { const c = prevLinear(E.spine.length); E.c = c == null ? E.spine.length - 1 : c; E.p = 1e9; go('menu'); }
  });

  // ------------------------------------------------------------ 全画面（R-013）

  function setFullscreen(on) {
    E.fs = on;
    document.body.classList.toggle('fs', on);
    document.body.classList.remove('peek');
    setTimeout(() => relayout(), 50);
  }
  let peekTimer = null;
  function peek(y) {
    const b = document.body;
    if (y <= 6) { clearTimeout(peekTimer); b.classList.add('peek'); return; }
    if (b.classList.contains('peek') && y > 70 && y < window.innerHeight - 50) {
      clearTimeout(peekTimer);
      peekTimer = setTimeout(() => b.classList.remove('peek'), 400);
    }
  }
  window.addEventListener('mousemove', (e) => { if (E.fs) peek(e.clientY); });
  listen('fullscreen', (ev) => { if (!!ev.payload !== E.fs) setFullscreen(!!ev.payload); });

  // ------------------------------------------------------------ 計測（TERAVIEWER_AUTOFLIP。アプリ内のタイマー）

  let flipCount = 0;
  listen('autoflip', () => {
    M.flips++;
    const t0 = performance.now();
    const before = `${E.c}:${E.p}`;
    const ok = step(1);
    const after = `${E.c}:${E.p}`;
    if (after === before && ok === false && E.pendingSteps === 0) { M.atEnd = (M.atEnd || 0) + 1; return; }
    flipCount++;
    if (ok) {
      M.hits++;
      M.dom.push(performance.now() - t0);
      if (document.visibilityState === 'visible') afterNextPaint().then(() => M.paint.push(performance.now() - t0));
    } else {
      M.misses++;
      if (M.pendingFlip == null) M.pendingFlip = t0;
    }
  });
  listen('autoflip-end', async (ev) => {
    const deadline = performance.now() + 15000;
    while ((E.pendingSteps !== 0 || M.pendingFlip != null) && performance.now() < deadline) await sleep(50);
    report('autoflip_malloc {malloc}');
    report('autoflip_done ' + JSON.stringify({
      n: ev.payload, received: M.flips, moved: flipCount, atEnd: M.atEnd || 0, pendingLeft: E.pendingSteps,
      ok: M.flips === ev.payload && E.pendingSteps === 0, pos: { c: E.c, p: E.p }, hits: M.hits, misses: M.misses,
      dom: stats(M.dom), paint: stats(M.paint), missWait: stats(M.missWait), cross: stats(M.cross),
      views: E.views.length, loads: M.loads.length, loadMs: stats(M.loads.map((x) => x.total)),
      layout: E.geom.spread ? 'spread' : E.geom.mode, wm: E.settings.writing_mode, visibility: document.visibilityState, view: [E.geom.W, E.geom.H],
    }));
  });

  // ------------------------------------------------------------ 開始

  (async () => {
    report(`reader_dom_ready epub=1 sid=${E.sid} spine=${E.spine.length} visibility=${document.visibilityState}`);
    // 確認用: 並べ方・書字方向・開きを本の設定に書く（スクラッチのデータの場所で使う）
    const patch = {};
    if (env.layout && env.layout !== (E.settings.layout || 'auto')) patch.layout = env.layout;
    if (dbg.wm && dbg.wm !== (E.settings.writing_override || 'auto')) patch.writing_mode = dbg.wm;
    if (dbg.dir) patch.direction = dbg.dir;
    if (Object.keys(patch).length) E.settings = await invoke('epub_save_settings', { sid: E.sid, patch });
    E.geom = computeGeom();
    applyStageTheme();
    renderToolbar();
    updateClock();
    const st = BK.start;
    let first = nextLinear(-1);
    if (first == null) first = 0;
    if (dbg.chapter != null) {
      await goTo(Number(dbg.chapter), dbg.frag ? { frag: dbg.frag } : (dbg.progress ? { progress: Number(dbg.progress) } : null));
    } else if (st && E.spine[st.chapter]) {
      await goTo(st.chapter, { cfi: st.cfi, progress: st.chapter_progress });
    } else {
      await goTo(first, null);
    }
    if (dbg.page) { for (let i = 0; i < Number(dbg.page); i++) step(1); await sleep(50); }
    stage.focus({ preventScroll: true });
    if (dbg.toc === '1') setSide('toc');
    if (dbg.prefs === '1') togglePrefs(true);
    if (dbg.search) { $('e-search').value = dbg.search; await runSearch(dbg.search); await sleep(100); if (E.hits.length) await goToHit(Number(dbg.hit || 0)); }
    if (dbg.note === '1') {
      // 最初の脚注の印を押したのと同じ処理
      for (const v of shownViews()) {
        const a = [...v.doc.querySelectorAll('a[href]')].find((x) => isNoteRef(x));
        if (a) { await onLink(v, a); break; }
      }
    }
    if (dbg.copytest === '1') {
      // コピーの文字（ルビを含めない・含める）を確かめる: 最初の ruby を含む段落を選んで textOfRange を呼ぶ
      for (const v of shownViews()) {
        const p = v.doc.querySelector('ruby');
        if (!p) continue;
        const blk = p.closest('p') || p.parentNode;
        const r = v.doc.createRange(); r.selectNodeContents(blk);
        report('epub_copytest ' + JSON.stringify({ without: EpubCore.textOfRange(r, false).slice(0, 40), with: EpubCore.textOfRange(r, true).slice(0, 60), cfi: EpubCore.cfiFromRange(r, v.c, E.spine[v.c].idref) }));
        break;
      }
    }
    if (dbg.word) {
      const [x, y] = dbg.word.split(':').map(Number);
      const st2 = stage.getBoundingClientRect();
      report('epub_word ' + JSON.stringify(wordAt(st2.left + x, st2.top + y)));
    }
    if (dbg.hitcheck === '1' && E.hits.length) {
      const res = [];
      for (const h of E.hits) {
        const v = viewFor(h.spine);
        await v.ready;
        const a = EpubCore.rangeForHit(v.doc, h);
        const b = EpubCore.rangeForHit(v.doc, Object.assign({}, h, { steps: [] }));
        const same = a && b && a.compareBoundaryPoints(Range.START_TO_START, b) === 0;
        if (!same) res.push({ off: h.offset, bo: h.block_offset, steps: h.steps.join('/'), a: a && a.toString(), b: b && b.toString(), el: (EpubCore.elementAtSteps(v.doc, h.steps) || {}).localName });
      }
      report('epub_hitcheck ' + JSON.stringify({ n: E.hits.length, bad: res.length, first: res.slice(0, 3) }));
    }
    if (dbg.textdump) {
      const v = shown[0].v;
      let txt = '';
      EpubCore.walkText(v.doc.body, (n, node, u, ch) => { txt += ch; return false; }, null, 0);
      report('epub_textdump ' + JSON.stringify(txt.slice(0, Number(dbg.textdump))));
    }
    if (dbg.pl === '1') {
      const v = shown[0].v;
      report('epub_pagelist ' + JSON.stringify(FLAT_PL.filter((x) => x.spine === v.c).map((x) => ({ label: x.label, frag: x.frag, page: fragPage(v, x.frag) }))) + ' toc=' + JSON.stringify(FLAT_TOC.filter((x) => x.spine === v.c).map((x) => ({ label: x.label, page: x.frag ? fragPage(v, x.frag) : 0 }))));
    }
    if (dbg.security === '1') {
      // 本のスクリプト・イベントの属性が動いていないか（素材の文書が window.__tvBookScript 等を書こうとする）
      const ran = shownViews().map((v) => ({ c: v.c, script: !!(v.win.__tvBookScript || window.__tvBookScript), onerror: !!(v.win.__tvBookOnerror || window.__tvBookOnerror), scripts: v.doc.querySelectorAll('script').length, ext: [...v.doc.images].filter((i) => /^https?:/.test(i.getAttribute('src') || '') && i.naturalWidth > 0).length }));
      report('epub_security ' + JSON.stringify(ran));
    }
    if (env.contrast) {
      await sleep(1200);
      report('contrast_reader ' + JSON.stringify(checkContrast(['#e-title', '#e-chapter', '#e-pageno', '#e-remain', '#e-clock', '.version', '.toc-item', '.hit-ch', '.hit-tx'])));
      for (const v of shownViews()) {
        const d = v.doc;
        const cs = v.win.getComputedStyle(d.body.querySelector('p') || d.body);
        const bg = v.win.getComputedStyle(d.documentElement).backgroundColor;
        report('contrast_text ' + JSON.stringify({ theme: themeName(), color: cs.color, bg, ratio: +ratio(cs.color, bg).toFixed(2) }));
        break;
      }
    }
    if (env.snapshot_delay_ms != null && env.snapshot_delay_ms > 0 && env.measure) {
      const t0 = performance.now();
      while (!E.firstShown && performance.now() - t0 < 10000) await sleep(50);
      await sleep(env.snapshot_delay_ms);
      invoke('debug_snapshot').then((p) => report(`snapshot_done ok=1 path=${p}`)).catch((e) => report(`snapshot_done ok=0 ${e}`));
    }
  })().catch((e) => report(`js_error epub_start ${e} ${e && e.stack}`));

  function ratio(a, b) {
    const ca = parseColor(a), cb = parseColor(b);
    if (!ca || !cb) return 0;
    const l1 = luminance(over(ca, cb)), l2 = luminance(cb);
    return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
  }
}

/** 確認用の指定（TERAVIEWER_EPUB=theme=dark,chapter=2,…）を読む */
function parseDebug(s) {
  const out = {};
  for (const kv of (s || '').split(',')) {
    const i = kv.indexOf('=');
    if (i > 0) out[kv.slice(0, i).trim()] = kv.slice(i + 1).trim();
  }
  return out;
}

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
// - 連続スクロール（S8a）は、章の iframe を中身の大きさにして 1 本の帯（#e-strip）に並べ、外側（#e-views）を
//   スクロールする（横書きは下へ、縦書きは左へ）。帯の端に近づいたら次・前の章を足し、遠い章は外す（前の章を
//   足す・外すときは、その大きさだけスクロールの位置をずらして、見ている所を動かさない）。交差する向きは
//   スクロールしない（R-049）。ホイールは画面が受けて本の流れの向きの量に変える（ui/wheel.js。R-046）。
//   v0.12.1: 外側は overflow: hidden にして、位置は JS で動かす（WebKit の非同期のスクロールにすると、速く進めたとき
//   通った所の章のタイルを数百 MB 抱えた。docs/steps/v0.12.1.md）。スクロールバーは自前（#e-sbar。重ねて出す形）。
// - ページ割りでは、読んでいる章と前後の章だけ iframe を持ち、離れた章は捨てる（読み終えた章のメモリを返す）。
// - 文字の設定（書体・大きさ・行間・余白）は、本ごとの上書き → 言語ごとの既定 → アプリの既定の順（S8a。R-054。
//   docs/steps/S8a.md）。
'use strict';

function startEpub() {
  const BK = B.epub;
  const env = TV.env || {};
  const dbg = parseDebug(env.epub);
  const $ = (id) => document.getElementById(id);
  const BASE = convertFileSrc('', 'tvbook') + BK.sid + '/'; // macOS: tvbook://localhost/<sid>/
  const XHTML_NS = 'http://www.w3.org/1999/xhtml';
  const TEXT_KEYS = ['font', 'size', 'line', 'margin']; // 本ごと・言語ごとに持つ文字の設定（S8a）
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
    prefs: Object.assign({}, (TV.state && TV.state.reader) || {}), // 全部の本に共通の好み＋アプリの既定の文字の設定
    langDefaults: { ja: (TV.state && TV.state.reader_ja) || null, en: (TV.state && TV.state.reader_en) || null },
    liveText: null, // スライダーを動かしている間の値（まだ書いていない）
    liveAnchor: null,
    dbgText: {}, // 確認用の指定（TERAVIEWER_EPUB の size 等）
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
  if (dbg.font) E.dbgText.font = dbg.font;
  if (dbg.size) E.dbgText.size = Number(dbg.size);
  if (dbg.line) E.dbgText.line = Number(dbg.line);
  if (dbg.margin) E.dbgText.margin = ({ s: 20, m: 40, l: 72 })[dbg.margin] || Number(dbg.margin);
  if (dbg.clock) E.prefs.clock = dbg.clock === '1';
  if (dbg.bookcss) E.prefs.book_css = dbg.bookcss === '1';
  const pathIndex = new Map(E.spine.map((s, i) => [s.path, i]));
  const M = { flips: 0, hits: 0, misses: 0, dom: [], paint: [], missWait: [], cross: [], pendingFlip: null, crossStart: null, loads: [], hlPaint: [] };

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
    const m = T().margin, mx = m, my = m + 8; // 左右・上下（S7 の 標準 40・48 と同じ比）
    const pageW = spread ? Math.floor((W - GUTTER) / 2) : W;
    return { W, H, spread, mode, pageW, pageH: H, mx: Math.min(mx, pageW / 6), my: Math.min(my, H / 6), wm: E.settings.writing_mode };
  }

  const vertical = () => E.settings.writing_mode === 'vertical';
  const rtl = () => E.settings.direction === 'rtl';
  const scrolled = () => !!E.geom && E.geom.mode === 'scrolled';

  /** 今使う文字の設定（本ごとの上書き → 言語ごとの既定 → アプリの既定。スライダーを動かしている間の値が最優先） */
  function T() {
    const book = E.settings.text || {}, lang = E.langDefaults[E.settings.lang === 'ja' ? 'ja' : 'en'] || {};
    const out = {};
    for (const k of TEXT_KEYS) {
      const pick = [E.liveText && E.liveText[k], E.dbgText[k], book[k], lang[k], E.prefs[k]].find((x) => x != null);
      out[k] = pick;
    }
    if (out.size == null) out.size = 100;
    if (out.line == null) out.line = 0;
    if (!(out.margin >= 0)) out.margin = 40;
    if (!out.font) out.font = 'book';
    return out;
  }

  /** 書体の CSS（OS のフォントは名前を引用符で囲む。名前の形は Rust が確かめる。R-048） */
  function fontCss(f) {
    if (!f || f === 'book') return null;
    if (FONTS[f]) return FONTS[f];
    if (f.startsWith('f:')) {
      const name = f.slice(2).replace(/["\\<>;{}]/g, '');
      return `"${name}", ${E.settings.lang === 'ja' || vertical() ? FONTS.mincho : 'serif'}`;
    }
    return null;
  }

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
      if (scrolled() && SC.strip) {
        // 連続スクロール: 帯の中。大きさは読めてから中身に合わせる（それまでは隠す）
        Object.assign(this.iframe.style, { left: vertical() ? 'auto' : '0px', right: vertical() ? '0px' : 'auto', top: '0px', width: E.geom.pageW + 'px', height: E.geom.pageH + 'px', transform: '' });
        SC.strip.appendChild(this.iframe);
      } else viewsEl.appendChild(this.iframe);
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
      if (HL.loaded) paintHighlights(this); // ハイライト（S9）: CFI を DOM の範囲に戻して塗る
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
        css += HlCore.epubCss(themeName() === 'dark', hlExtraColors()); // ハイライト（S9）
        st.textContent = css;
        return;
      }
      if (E.settings.writing_override) css += (E.settings.writing_override === 'vertical' ? BK.override_vertical : BK.override_horizontal) + '\n';
      const pageW = g.pageW, pageH = g.pageH, mx = g.mx, my = g.my;
      const cw = Math.max(40, Math.floor(pageW - 2 * mx)), ch = Math.max(40, Math.floor(pageH - 2 * my));
      this.cw = cw; this.ch = ch;
      const tp = T();
      const scale = Math.max(50, Math.min(300, tp.size || 100)) / 100;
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
        // 連続スクロール（S8a）: 文書はスクロールしない（overflow: hidden）。本の流れの向きの大きさは中身の
        // 大きさ（auto）にし、iframe をその大きさにして帯に並べる。交差する向きは窓の大きさで固定（R-049）
        css += v
          ? `html { height: ${pageH}px !important; width: auto !important; min-width: 0 !important; overflow: hidden !important; }\n`
          : `html { width: ${pageW}px !important; height: auto !important; min-height: 0 !important; overflow: hidden !important; }\n`;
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
      const fc = fontCss(tp.font);
      if (fc) {
        css += `html, body, body *:not(code):not(pre):not(kbd):not(samp) { font-family: ${fc} !important; }\n`;
      }
      // 行間（R-023。S8a でスライダー）
      if (tp.line > 0) {
        css += `body, body :is(p, div, li, dd, dt, blockquote, span, a, em, strong, b, i, h1, h2, h3, h4, h5, h6, section, td, th) { line-height: ${tp.line} !important; }\n`;
      }
      // 配色（R-010）: セピア・ダークでは本の文字と地の色を上書きする（読めない組み合わせを作らない）
      if (th.force) {
        css += `body *:not(img):not(svg):not(video):not(image) { color: inherit !important; background-color: transparent !important; border-color: currentColor !important; }\n`;
        css += `a, a * { color: ${th.link} !important; }\n`;
      }
      css += `::selection { background: rgba(10, 100, 220, .3); }\n`;
      css += `::highlight(tv-search) { background-color: rgba(255, 190, 0, .55); color: inherit; }\n`;
      css += `::highlight(tv-search-cur) { background-color: rgba(255, 140, 0, .85); color: #000; }\n`;
      css += HlCore.epubCss(themeName() === 'dark', hlExtraColors()); // ハイライト（S9。R-028）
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
      if (g.mode === 'scrolled') { fitView(this); return; }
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
      const rect = targetRect(this, target);
      if (!rect) return 0;
      const se = d.scrollingElement || d.documentElement;
      const g = E.geom;
      if (g.mode === 'scrolled') {
        // 連続スクロールの文書はスクロールしない。縦書きは右の端（iframe の幅 = len）から数える
        const pos = vertical() ? ((this.len || se.scrollWidth) - rect.right) : rect.top;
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
      let pts;
      if (g.mode === 'scrolled') {
        // 帯の中の見えている所の始め（横書きは上、縦書きは右）の文字。iframe は中身の大きさなので、文書の座標で探す
        const vp = vpSize(), at = Math.max(0, getPos() - (this.off || 0));
        if (vertical()) {
          const x0 = (this.len || g.pageW) - at;
          pts = [[x0 - 3, g.my + 2], [x0 - g.mx - 3, g.my + 2], [x0 - 14, g.my + 10], [x0 - vp / 2, g.pageH / 2]];
        } else {
          pts = [[g.mx + 2, at + 3], [g.mx + 2, at + g.my + 3], [g.mx + 10, at + 14], [g.pageW / 2, at + vp / 2]];
        }
      } else {
        pts = vertical()
          ? [[g.pageW - g.mx - 3, g.my + 2], [g.pageW - g.mx - 14, g.my + 10], [g.pageW / 2, g.pageH / 2]]
          : [[g.mx + 2, g.my + 3], [g.mx + 10, g.my + 14], [g.pageW / 2, g.pageH / 2]];
      }
      // 行の間・ルビの上などでは要素の境目が返り、段落の始めを指してしまう（ページをまたぐ段落では前のページへ戻る）。
      // まず文字の上の点を探し、無ければ要素の境目でもよい（S8a）
      const more = [];
      for (const [x, y] of pts.slice(0, 2)) for (const k of [4, 9, 16, 26]) more.push(vertical() ? [x - k, y + k / 2] : [x + k / 2, y + k]);
      const cands = pts.slice(0, 2).concat(more, pts.slice(2));
      for (const textOnly of [true, false]) {
        for (const [x, y] of cands) {
          const r = d.caretRangeFromPoint ? d.caretRangeFromPoint(x, y) : null;
          if (!r || !d.body || !d.body.contains(r.startContainer)) continue;
          if (textOnly && r.startContainer.nodeType !== 3) continue;
          const cfi = EpubCore.cfiFromPoint(r.startContainer, r.startOffset, this.c, it.idref);
          if (cfi) return cfi;
        }
      }
      return `epubcfi(/6/${(this.c + 1) * 2}${it.idref ? '[' + it.idref + ']' : ''}!/4)`;
    }

    onReflow() {
      if (this.dead || this.fixed) return;
      if (scrolled()) { scOnResize(this); return; }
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
      // 本文を押したら表示の設定のパネルを閉じる（iframe の中のクリックは親の文書に届かない。R-051）
      d.addEventListener('mousedown', () => { if (!$('e-prefs').hidden) togglePrefs(false); TvHL.close(); TvHL.closeNote(true); }, true);
      // 文字を選び終えたら、ハイライトの色の浮き窓を出す（S9。ブックと同じ）
      d.addEventListener('mouseup', (e) => { if (e.button === 0) setTimeout(() => onSelectionEnd(this), 0); });
      d.addEventListener('click', (e) => onDocClick(this, e), true);
      d.addEventListener('copy', (e) => onCopy(this, e));
      d.addEventListener('wheel', (e) => onWheel(e, this), { passive: false });
      d.addEventListener('mousemove', (e) => { if (E.fs) peek(e.clientY + this.iframe.getBoundingClientRect().top); }, { passive: true });
      d.addEventListener('selectionchange', () => { if (E.side === null) return; });
    }
  }

  /** 範囲・要素の矩形（文書の座標。大きさの無い範囲・中身の無い要素（ページの印など）は、後ろの最初の文字・絵で
   *  測る。WebKit は畳んだ範囲の getBoundingClientRect に 0 を返す。無ければ null） */
  function targetRect(v, target) {
    const d = v.doc;
    if (!d || !target) return null;
    let rect = null;
    const empty = (r) => !r || (r.width === 0 && r.height === 0);
    if (target instanceof v.win.Range) {
      const rs = target.getClientRects();
      rect = rs.length ? rs[0] : target.getBoundingClientRect();
      if (empty(rect)) rect = firstRectFrom(d, target.startContainer, target.startOffset);
    } else if (target.getBoundingClientRect) {
      rect = target.getBoundingClientRect();
      if (empty(rect)) rect = firstRectFrom(d, target, 0, true);
    }
    return empty(rect) ? null : rect;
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
    if (scrolled()) return; // 連続スクロールは scFill・scTrim が持つ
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

  // ------------------------------------------------------------ 連続スクロール（S8a。R-049・R-050・R-055）

  const SC = { strip: null, gen: 0, total: 0, filling: false, fillAgain: false, raf: 0, anim: null, animRaf: 0 };
  const later = (f) => (document.visibilityState === 'visible' ? requestAnimationFrame(f) : setTimeout(f, 16));

  /** 本の流れの向きの窓の大きさ・スクロールの位置（章の帯の始めから。縦書きは右の端から左へ） */
  function vpSize() { return vertical() ? viewsEl.clientWidth : viewsEl.clientHeight; }
  function getPos() { return vertical() ? -viewsEl.scrollLeft : viewsEl.scrollTop; }
  function setPos(x) {
    const max = Math.max(0, SC.total - vpSize());
    x = Math.max(0, Math.min(max, x));
    if (vertical()) viewsEl.scrollLeft = -x; else viewsEl.scrollTop = x;
  }

  /** 帯に並んだ章（章の順） */
  function scList() { return E.views.filter((v) => v.placed && !v.dead).sort((a, b) => a.c - b.c); }
  function scViewAt(x) {
    const list = scList();
    return list.find((v) => x >= v.off && x < v.off + v.len) || (x <= 0 ? list[0] : list[list.length - 1]);
  }
  /** 窓に見えている章 */
  function scVisible() {
    const pos = getPos(), vp = vpSize();
    return scList().filter((v) => v.off < pos + vp && v.off + v.len > pos);
  }

  function ensureStrip() {
    if (!SC.strip) {
      SC.strip = document.createElement('div');
      SC.strip.id = 'e-strip';
      viewsEl.appendChild(SC.strip);
    }
    viewsEl.classList.add('scrolled');
    viewsEl.classList.toggle('v', vertical());
    viewsEl.classList.toggle('h', !vertical());
    sbar.el.hidden = false;
    sbar.el.classList.toggle('v', vertical());
    sbar.el.classList.toggle('h', !vertical());
  }
  function scTeardown() {
    SC.gen++;
    SC.anim = null;
    if (SC.strip) { SC.strip.remove(); SC.strip = null; }
    viewsEl.classList.remove('scrolled', 'v', 'h');
    viewsEl.scrollTop = 0; viewsEl.scrollLeft = 0;
    SC.total = 0;
    sbar.el.hidden = true;
  }

  // ------------------------------------------------------------ 自前のスクロールバー（v0.12.1）
  // 本の流れの向きだけ。スクロールしたとき・上に乗せたときに出し、1 秒で消える（macOS の重ねて出すスクロールバー）。
  // つまみのドラッグで動かし、溝を押すとその向きへ 1 画面進む
  const sbar = (() => {
    const el = document.createElement('div');
    el.id = 'e-sbar';
    el.hidden = true;
    const thumb = document.createElement('div');
    thumb.id = 'e-sthumb';
    el.appendChild(thumb);
    $('e-stage').appendChild(el);
    return { el, thumb, timer: 0, drag: null, len: 0, track: 0 };
  })();
  /** つまみの長さと位置を今の位置に合わせる（show: しばらく出す） */
  function sbarSync(show) {
    if (!scrolled() || !SC.strip) return;
    const vp = vpSize(), total = SC.total;
    const track = vertical() ? sbar.el.clientWidth : sbar.el.clientHeight;
    const g = EpubCore.scrollThumb(getPos(), vp, total, track, 28);
    sbar.el.classList.toggle('none', !g);
    if (!g) return;
    sbar.len = g.len; sbar.track = track;
    const t = sbar.thumb.style;
    if (vertical()) {
      t.width = g.len + 'px'; t.right = g.start + 'px'; t.height = ''; t.top = '';
    } else {
      t.height = g.len + 'px'; t.top = g.start + 'px'; t.width = ''; t.right = '';
    }
    if (show) {
      sbar.el.classList.add('show');
      clearTimeout(sbar.timer);
      sbar.timer = setTimeout(() => sbar.el.classList.remove('show'), 1000);
    }
  }
  sbar.thumb.addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault(); e.stopPropagation();
    sbar.drag = { x: e.clientX, y: e.clientY, pos: getPos() };
    sbar.el.classList.add('drag');
  });
  sbar.el.addEventListener('mousedown', (e) => {
    if (e.button !== 0 || e.target !== sbar.el) return;
    e.preventDefault(); e.stopPropagation();
    // 溝を押した: つまみより先なら進む、手前なら戻る（縦書きは右が手前）
    const r = sbar.thumb.getBoundingClientRect();
    const fwd = vertical() ? e.clientX < r.left : e.clientY > r.bottom;
    scStep(fwd ? 1 : -1);
  });
  window.addEventListener('mousemove', (e) => {
    const d = sbar.drag;
    if (!d) return;
    const vp = vpSize(), room = Math.max(1, sbar.track - sbar.len);
    const moved = vertical() ? d.x - e.clientX : e.clientY - d.y; // 縦書きは左へ動かすと先へ
    SC.anim = null;
    setPos(d.pos + moved * Math.max(0, SC.total - vp) / room);
  });
  window.addEventListener('mouseup', () => {
    if (!sbar.drag) return;
    sbar.drag = null;
    sbar.el.classList.remove('drag');
    sbarSync(true);
  });

  /** 章の iframe を中身の大きさにする（連続スクロール） */
  function fitView(v) {
    const d = v.doc, g = E.geom;
    if (!d || !d.documentElement) return;
    const html = d.documentElement, body = d.body || html;
    const hr = html.getBoundingClientRect(), br = body.getBoundingClientRect();
    let len;
    if (vertical()) len = Math.max(hr.width, hr.right - br.left + g.mx);
    else len = Math.max(hr.height, br.bottom - hr.top + g.my);
    len = Math.max(1, Math.min(4000000, Math.ceil(len)));
    v.len = len;
    if (vertical()) Object.assign(v.iframe.style, { width: len + 'px', height: g.pageH + 'px' });
    else Object.assign(v.iframe.style, { width: g.pageW + 'px', height: len + 'px' });
    const se = d.scrollingElement || html;
    se.scrollLeft = 0; se.scrollTop = 0; // 文書の中はスクロールしない（交差する向きも。R-049）
    v.pages = EpubCore.pageCount(len, vertical() ? g.pageW : g.pageH);
  }

  /** 帯の中の位置を決め直す */
  function layoutStrip() {
    let off = 0;
    for (const v of scList()) {
      v.off = off;
      if (vertical()) Object.assign(v.iframe.style, { right: off + 'px', left: 'auto', top: '0px' });
      else Object.assign(v.iframe.style, { top: off + 'px', left: '0px', right: 'auto' });
      off += v.len;
    }
    SC.total = off;
    if (SC.strip) {
      if (vertical()) Object.assign(SC.strip.style, { width: off + 'px', height: '100%' });
      else Object.assign(SC.strip.style, { height: off + 'px', width: '100%' });
    }
    sbarSync(false);
  }

  /** 前に足した・外した分だけ位置をずらす（見ている所を動かさない） */
  function shiftPos(delta) {
    const pos = getPos();
    layoutStrip();
    setPos(pos + delta);
    if (SC.anim != null) SC.anim += delta;
  }

  /** 章の中の位置（帯の始めからではなく章の始めから。target は cfi・range・frag・hit・progress・page・end） */
  function scOffsetOf(v, target) {
    if (!target) return 0;
    const vp = vpSize(), g = E.geom;
    if (target.end) return Math.max(0, v.len - vp);
    if (target.page != null) return Math.max(0, Math.min(v.len - vp, target.page * vp));
    let r = null;
    try {
      if (target.cfi) r = EpubCore.rangeFromCfi(v.doc, target.cfi);
      else if (target.range) r = target.range;
      else if (target.hit) r = EpubCore.rangeForHit(v.doc, target.hit);
      else if (target.frag) r = v.doc.getElementById(target.frag) || v.doc.querySelector(`[name="${CSS.escape(target.frag)}"]`);
    } catch (e) { r = null; }
    const rect = r ? targetRect(v, r) : null;
    if (!rect) return target.progress != null ? target.progress * Math.max(0, v.len - vp) : 0;
    return vertical() ? Math.max(0, v.len - rect.right - g.mx) : Math.max(0, rect.top - g.my);
  }

  /** 章 c を 1 つだけ読み直して、その中の target の所から（並べ方・書字方向を変えたとき、遠くへ飛ぶとき） */
  async function scReset(c, target) {
    const gen = ++SC.gen;
    SC.anim = null;
    for (const v of E.views) v.destroy();
    E.views = [];
    ensureStrip();
    layoutStrip();
    const v = new View(c);
    E.views.push(v);
    shown = [{ v, p: 0 }];
    showMsg(E.firstShown ? '' : t('reader.loading'), 300);
    await v.ready;
    if (gen !== SC.gen || v.dead) return false;
    showMsg(v.error ? t('reader.pageError') : '');
    fitView(v);
    v.placed = true;
    v.iframe.classList.add('on');
    layoutStrip();
    setPos(v.off + scOffsetOf(v, target));
    scUpdate();
    markFirstShown(v, 'scroll');
    scFill();
    return true;
  }

  /** 章 c の target の所へ（読み込み済みならこの場で） */
  async function scGoTo(c, target) {
    const v = scList().find((x) => x.c === c);
    if (!v) return scReset(c, target);
    SC.anim = null;
    setPos(v.off + scOffsetOf(v, target));
    scUpdate();
    scFill();
    return true;
  }

  /** 章を足す（where: start・end） */
  async function scAdd(c, where) {
    const gen = SC.gen;
    const v = new View(c);
    E.views.push(v);
    await v.ready;
    if (gen !== SC.gen || v.dead) return;
    fitView(v);
    v.placed = true;
    v.iframe.classList.add('on');
    if (where === 'start') shiftPos(v.len); else layoutStrip();
  }

  /** 帯の端に近づいたら次・前の章を足し、遠い章を外す */
  async function scFill() {
    if (!scrolled()) return;
    if (SC.filling) { SC.fillAgain = true; return; }
    SC.filling = true;
    const gen = SC.gen;
    try {
      for (let guard = 0; guard < 8; guard++) {
        SC.fillAgain = false;
        const list = scList();
        if (!list.length || gen !== SC.gen) break;
        const pos = getPos(), vp = vpSize();
        const first = list[0], last = list[list.length - 1];
        const nx = nextLinear(last.c), pv = prevLinear(first.c);
        if (nx != null && SC.total - (pos + vp) < vp * 1.5) { await scAdd(nx, 'end'); continue; }
        if (pv != null && pos < vp * 1.5) { await scAdd(pv, 'start'); continue; }
        scTrim();
        if (!SC.fillAgain) break;
      }
    } finally { SC.filling = false; }
    if (gen === SC.gen) { scUpdate(true); applyPendingSteps(); }
  }

  /** 遠い章を外す: 今の章の前後 1 章は残し、それより遠くて窓から 2 画面（前）・3 画面（後ろ）より離れた章 */
  function scTrim() {
    const pos = getPos(), vp = vpSize();
    const cur = scViewAt(pos + 2);
    if (!cur) return;
    let list = scList();
    while (list.length > 1) {
      const v = list[0];
      if (v.c >= cur.c - 1 || v.off + v.len > pos - 2 * vp) break;
      const len = v.len;
      v.destroy();
      E.views = E.views.filter((x) => x !== v);
      shiftPos(-len);
      list = scList();
    }
    while (list.length > 1) {
      const v = list[list.length - 1];
      if (v.c <= cur.c + 1 || v.off < getPos() + vp + 3 * vp) break;
      v.destroy();
      E.views = E.views.filter((x) => x !== v);
      layoutStrip();
      list = scList();
    }
  }

  /** 位置から今の章・ページを決めて、表示・読書位置を更新する */
  function scUpdate(noFill) {
    if (!scrolled()) return;
    const pos = getPos();
    const v = scViewAt(pos + 2);
    if (!v) return;
    const vp = vpSize();
    E.c = v.c;
    E.p = Math.max(0, Math.min(v.pages - 1, Math.floor((pos - v.off + 2) / vp)));
    shown = [{ v, p: E.p }];
    updateIndicators();
    savePositionSoon('scroll');
    if (!noFill) scFill();
  }

  viewsEl.addEventListener('scroll', () => {
    if (!scrolled() || SC.raf) return;
    SC.raf = later(() => { SC.raf = 0; scUpdate(); sbarSync(true); });
  }, { passive: true });

  /** 本の流れの向きに d だけ進む（大きな量は短いアニメーションで。R-046） */
  function scScrollBy(d, smooth) {
    if (!d) return;
    const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (!smooth || reduce || document.visibilityState !== 'visible') {
      SC.anim = null;
      setPos(getPos() + d);
      return;
    }
    SC.anim = (SC.anim == null ? getPos() : SC.anim) + d;
    if (!SC.animRaf) SC.animRaf = requestAnimationFrame(scTick);
  }
  function scTick() {
    SC.animRaf = 0;
    if (SC.anim == null) return;
    const cur = getPos();
    const diff = SC.anim - cur;
    if (Math.abs(diff) < 1) { setPos(SC.anim); SC.anim = null; return; }
    const stepPx = Math.sign(diff) * Math.max(1, Math.abs(diff) * 0.35);
    setPos(cur + stepPx);
    if (getPos() === cur) { SC.anim = null; return; } // 端で止まった（次の章を読み込み中）
    SC.animRaf = requestAnimationFrame(scTick);
  }

  /** キー・自動めくりの 1 画面（9 割）。端で次の章を読んでいる間は、読めてから進む */
  function scStep(d) {
    const list = scList();
    if (!list.length) { E.pendingSteps += d; return false; }
    const vp = vpSize(), pos = getPos(), max = Math.max(0, SC.total - vp);
    if ((d > 0 && pos >= max - 1) || (d < 0 && pos <= 1)) {
      const more = d > 0 ? nextLinear(list[list.length - 1].c) : prevLinear(list[0].c);
      if (more == null) return false;
      E.pendingSteps += d;
      scFill();
      return false;
    }
    SC.anim = null;
    setPos(pos + d * vp * 0.9);
    scUpdate();
    return true;
  }

  /** 連続スクロールで章の大きさが変わった（画像・フォントが後から来た） */
  function scOnResize(v) {
    if (!v.placed) return;
    const pos = getPos(), old = v.len;
    fitView(v);
    if (v.len === old) return;
    if (v.off + old <= pos) shiftPos(v.len - old); // 見ている所より前の章: その分ずらす
    else layoutStrip();
    scUpdate(true);
  }

  /** 連続スクロールのまま表示の設定が変わった: 読み込み済みの章に当て直し、読んでいた所に戻す */
  function scRelayout(anchor) {
    for (const v of E.views) if (v.doc) v.applyStyle();
    for (const v of scList()) fitView(v);
    layoutStrip();
    if (anchor) {
      const v = scList().find((x) => x.c === anchor.c);
      if (v) setPos(v.off + scOffsetOf(v, { cfi: anchor.cfi }));
    }
    scUpdate();
  }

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
  function shownViews() { return scrolled() ? scVisible() : shown.map((s) => s.v).filter(Boolean); }
  function isShown(v) { return shown.some((s) => s.v === v); }

  /** 今の位置（E.c・E.p）を描く。必要な章が読めるまで待ち、待っている間は前の絵を残す */
  async function render(reason) {
    if (scrolled()) return scGoTo(E.c, E.p >= 1e8 ? { end: true } : { page: E.p });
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
    markFirstShown(views[0], g.spread ? 'spread' : 'single');
    savePositionSoon(reason);
    return true;
  }
  render.seq = 0;

  function markFirstShown(v, layout) {
    if (E.firstShown) return;
    E.firstShown = true;
    const g = E.geom;
    afterNextPaint().then(() => report(`reader_first_page sid=${E.sid} epub=1 chapter=${E.c} page=${E.p} pages=${v.pages} layout=${layout === 'scroll' ? 'continuous' : layout} wm=${E.settings.writing_mode} fixed=${E.fixed} visibility=${document.visibilityState} view=${g.W}x${g.H} load_ms=${(v.loadMs || 0).toFixed(1)} lang=${E.settings.lang}`));
    sleep(3000).then(() => report('reader_malloc {malloc}'));
  }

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
    if (scrolled()) return scStep(d);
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
    if (scrolled()) { scGoTo(E.c, E.p >= 1e8 ? { end: true } : E.p === 0 ? null : { page: E.p }); return true; }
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

  /** 章 c の断片（id）・CFI・範囲の所へ（リンク・目次・検索・読書位置） */
  async function goTo(c, target, opts) {
    opts = opts || {};
    if (c == null || !E.spine[c]) return false;
    if (opts.pushBack) pushBack();
    E.c = c; E.p = 0;
    if (E.fixed) { await render('goto'); return true; }
    if (scrolled()) return scGoTo(c, target);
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
    const prev = E.geom;
    E.geom = computeGeom();
    applyStageTheme();
    // 並べ方（ページ ⇄ 連続）・連続スクロールの向きが変わったら、章の iframe を作り直す（前の割り方の
    // スクロールの位置・overflow を持ち越さない。R-055）
    const modeChanged = !prev || prev.mode !== E.geom.mode || (E.geom.mode === 'scrolled' && prev.wm !== E.geom.wm);
    if (scrolled()) {
      const a = E.anchor;
      if (modeChanged || !SC.strip) await scReset(a ? a.c : E.c, a ? { cfi: a.cfi } : null);
      else scRelayout(a);
      renderToolbar();
      return;
    }
    if (modeChanged && prev && prev.mode === 'scrolled') {
      scTeardown();
      for (const v of E.views) v.destroy();
      E.views = [];
      shown = [];
    }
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
      if (dbg.trace) { const rc = r ? targetRect(v, r) : null; const se = v.doc.scrollingElement; report(`epub_trace relayout c=${a.c} p=${p} pages=${v.pages} rect=${rc ? [rc.left, rc.top, rc.right].map(Math.round) : '-'} scroll=${se.scrollLeft},${se.scrollTop} size=${se.scrollWidth}x${se.scrollHeight} wm=${E.settings.writing_mode}`); }
    }
    shown = [];
    await render('relayout');
    renderToolbar();
  }
  function restyleAll() {
    captureAnchor();
    if (scrolled()) { applyStageTheme(); scRelayout(E.anchor); renderToolbar(); return; }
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
    renderNav();
  }
  const geomKey = () => { if (!E.geom) return ''; const tp = T(); return `${E.geom.pageW}x${E.geom.pageH}|${E.geom.mode}|${tp.size}|${tp.font}|${tp.line}|${tp.margin}|${E.settings.writing_mode}|${E.prefs.book_css}`; };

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
    let cp = E.fixed ? 0 : (E.p + (E.geom.spread ? 2 : 1)) / Math.max(1, v.pages);
    if (scrolled()) cp = (getPos() - v.off) / Math.max(1, v.len - vpSize());
    cp = Math.max(0, Math.min(1, cp));
    invoke('epub_save_position', { sid: E.sid, cfi, chapter: v.c, chapterProgress: E.p === 0 && !scrolled() ? 0 : cp })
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
      if (e.key === '=' || e.key === '+' || e.key === ';') { e.preventDefault(); setText({ size: nextSize(1) }); }
      else if (e.key === '-') { e.preventDefault(); setText({ size: nextSize(-1) }); }
      else if (e.key === '0') { e.preventDefault(); setText({ size: 100 }); }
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
      case 'ArrowDown': e.preventDefault(); if (scrolled && !vertical()) scScrollBy(60, true); else step(1); break;
      case 'ArrowUp': e.preventDefault(); if (scrolled && !vertical()) scScrollBy(-60, true); else step(-1); break;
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
    // ハイライトの上を押したら、色の変更・メモ・削除の浮き窓（S9）
    const hit = hlAtPoint(v, e.clientX, e.clientY);
    if (hit) { e.preventDefault(); openHlEdit(hit.h, v, hit.r); return; }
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

  // ホイール・トラックパッド（S8a。R-046・R-053。量の扱いは ui/wheel.js）:
  // - 連続スクロール: 本の流れの向きにスクロールする（縦書きは下へのホイールで左へ進む。交差する向きは使わない）
  // - ページ: 一定量をためて 1 ページ。慣性の間は 1 回だけ（縦書き・横書きとも、下へで次のページ）
  // - ⌘＋ホイール: 文字の大きさ（慣性で大きく飛ばない）
  const pager = TvWheel.createPager();
  const zoomGate = TvWheel.createStepper();
  let wheelLast = -1e9;
  function onWheel(e) {
    if (!E.geom || e.ctrlKey) return; // ⌃（ピンチ）は WebKit に任せる
    const now = performance.now();
    const since = now - wheelLast;
    wheelLast = now;
    const notch = TvWheel.isNotch(e, since);
    const { dx, dy } = TvWheel.normalize(e, scrolled() ? vpSize() : E.geom.pageH);
    e.preventDefault();
    if (e.metaKey) {
      const s = zoomGate.feed(-(Math.abs(dy) >= Math.abs(dx) ? dy : dx), now, notch);
      if (s) { const ns = nextSize(s); setText({ size: ns }); report(`epub_wheel_zoom step=${s} size=${ns}`); }
      return;
    }
    if (scrolled()) {
      const d = TvWheel.continuousDelta(dx, dy, vertical());
      scScrollBy(d, notch || Math.abs(d) >= 60);
      return;
    }
    const { delta } = TvWheel.pagerDelta(dx, dy, rtl());
    const s = pager.feed(delta, now, notch);
    if (s) step(s);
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
  /** 確認用: 位置（CFI）の文字と、それが窓の中に見えるか */
  function anchorProbe(a) {
    const st = stage.getBoundingClientRect();
    for (const v of E.views) {
      if (v.c !== a.c || !v.doc || v.dead || !v.iframe.classList.contains('on')) continue;
      const r = EpubCore.rangeFromCfi(v.doc, a.cfi);
      if (!r) continue;
      const rect = targetRect(v, r);
      if (!rect) continue;
      const fr = v.iframe.getBoundingClientRect();
      const x = fr.left + rect.left + rect.width / 2, y = fr.top + rect.top + rect.height / 2;
      const n = r.startContainer;
      const text = n.nodeType === 3 ? n.data.slice(r.startOffset, r.startOffset + 8) : (n.textContent || '').slice(0, 8);
      if (x >= st.left && x <= st.right && y >= st.top && y <= st.bottom) return { visible: true, text };
      const se = v.doc.scrollingElement || v.doc.documentElement;
      return { visible: false, text, at: [Math.round(x - st.left), Math.round(y - st.top)], rect: [rect.left, rect.top, rect.width, rect.height].map(Math.round), scroll: [se.scrollLeft, se.scrollTop], page: v.page, pages: v.pages };
    }
    return null;
  }

  /** 確認用: 見えている章の iframe と、窓の真ん中に見える本文の文字（R-050・R-055 の試験） */
  function visibleCheck() {
    const st = stage.getBoundingClientRect();
    const out = { mode: E.geom && E.geom.mode, c: E.c, p: E.p, shown: [] };
    // 交差する向きのずれ（R-049）: 外側の帯と、見えている文書のスクロール
    let cross = Math.abs(scrolled() ? (vertical() ? viewsEl.scrollTop : viewsEl.scrollLeft) : 0);
    for (const v of E.views) {
      if (!v.doc) continue;
      const r = v.iframe.getBoundingClientRect();
      const ix = [Math.max(r.left, st.left), Math.min(r.right, st.right)], iy = [Math.max(r.top, st.top), Math.min(r.bottom, st.bottom)];
      if (ix[1] - ix[0] < 4 || iy[1] - iy[0] < 4) continue;
      const vis = getComputedStyle(v.iframe).visibility;
      const se = v.doc.scrollingElement || v.doc.documentElement;
      const sc = v.fixed ? scaleOf(v) : 1;
      let text = '';
      const x = ((ix[0] + ix[1]) / 2 - r.left) / sc, y = ((iy[0] + iy[1]) / 2 - r.top) / sc;
      const cr = v.doc.caretRangeFromPoint ? v.doc.caretRangeFromPoint(x, y) : null;
      if (cr && cr.startContainer.nodeType === 3) text = cr.startContainer.data.slice(Math.max(0, cr.startOffset - 4), cr.startOffset + 6);
      out.shown.push({ c: v.c, vis, rect: [r.left, r.top, r.width, r.height].map(Math.round), scroll: [Math.round(se.scrollLeft), Math.round(se.scrollTop)], size: [se.scrollWidth, se.scrollHeight], text });
      if (vis === 'visible' && (scrolled() || E.geom.mode === 'scrolled')) cross = Math.max(cross, Math.abs(vertical() ? se.scrollTop : se.scrollLeft));
      if (vis === 'visible' && scrolled()) cross = Math.max(cross, Math.abs(vertical() ? se.scrollLeft : se.scrollTop)); // 文書の中はどちらの向きもスクロールしない
    }
    out.cross = cross;
    out.views = E.views.length;
    return out;
  }
  /**
   * どこでもポップアップ辞書への受け渡し（S12。ui/dict-core.js の DictCore.at から呼ぶ）。点（読書の窓の CSS 画素）が
   * 本文の iframe の上なら、その文字の単語と前後の文字列。ツールバー・浮き窓の上、文字の無い所（画像）は null（OCR に戻る）
   */
  function dictAt(clientX, clientY) {
    const top = document.elementFromPoint(clientX, clientY);
    if (!top || top.tagName !== 'IFRAME') return null;
    const v = shownViews().find((s) => s.iframe === top);
    if (!v || !v.doc) return null;
    const r = v.iframe.getBoundingClientRect();
    const sc = v.fixed ? scaleOf(v) : 1;
    const w = EpubCore.hoverAt(v.doc, (clientX - r.left) / sc, (clientY - r.top) / sc, DictCore.RADIUS);
    if (!w) return null;
    const lang = w.lang || (v.doc.documentElement && v.doc.documentElement.lang) || null;
    const rect = [r.left + w.rect[0] * sc, r.top + w.rect[1] * sc, w.rect[2] * sc, w.rect[3] * sc];
    return DictCore.result(w.before, w.after, lang, { vertical: w.vertical, ruby: w.ruby, rect }, w.wordLen);
  }
  window.__tvEpub = { selectionCfi, wordAt, dictAt, state: () => ({ c: E.c, p: E.p, geom: E.geom, views: E.views.map((v) => ({ c: v.c, pages: v.pages })) }) };

  // ------------------------------------------------------------ ハイライトとメモ（S9。R-028。参照アプリ: ブック）
  // 保存は Rust（S4 の形式。CFI の範囲・色・メモ・抜き書き。本のファイルには書かない）。描くのは CSS Custom Highlight
  // （::highlight）: CFI を章の文書の DOM の範囲に戻して色ごとの Highlight に入れる。ページ割り・文字の大きさ・行間は
  // DOM を変えないので、範囲はそのまま正しい所に描かれる。縦横の切替・連続スクロールでは章の iframe を作り直すので、
  // 読み込んだときに塗り直す（View.load）。DOM に要素を足さないので、本文の CFI・検索の位置もずれない。

  const HL = { list: [], byChapter: new Map(), loaded: false, focus: null, pending: null };

  function hlReindex() {
    HL.byChapter = new Map();
    for (const h of HL.list) {
      if (!h.anchor || h.anchor.kind !== 'epub') continue;
      const c = HlCore.chapterOf(h.anchor.cfi);
      if (!HL.byChapter.has(c)) HL.byChapter.set(c, []);
      HL.byChapter.get(c).push(h);
    }
  }
  /** ほかの端末が書いた `#rrggbb` の色（その色の ::highlight の規則を足す） */
  function hlExtraColors() {
    const out = new Set();
    for (const h of HL.list) if (!HlCore.ALL.includes(h.color)) out.add(h.color);
    return [...out];
  }
  async function loadHighlights() {
    const t0 = performance.now();
    try {
      HL.list = await invoke('hl_list', { kind: 'epub', sid: E.sid });
    } catch (e) { HL.list = []; report(`js_error hl_list ${e}`); }
    HL.loaded = true;
    hlReindex();
    if (hlExtraColors().length) restyleAll();
    for (const v of E.views) paintHighlights(v);
    if (E.side === 'hls') renderHls();
    report(`epub_hl_loaded n=${HL.list.length} ms=${(performance.now() - t0).toFixed(1)}`);
  }

  /** 章の文書にハイライトを塗る（色ごとに 1 つの Highlight）。範囲に戻せない CFI（本が変わった等）は飛ばす */
  function paintHighlights(v) {
    if (v.dead || !v.doc || !v.win || !v.win.CSS || !v.win.CSS.highlights) return;
    const t0 = performance.now();
    const reg = v.win.CSS.highlights;
    for (const k of [...reg.keys()]) if (k.startsWith('tv-hl-')) reg.delete(k);
    const groups = new Map();
    v.hlRanges = [];
    let missed = 0;
    for (const h of HL.byChapter.get(v.c) || []) {
      let r = null;
      try { r = EpubCore.rangeFromCfi(v.doc, h.anchor.cfi); } catch (e) { r = null; }
      if (!r || r.collapsed) { missed++; continue; }
      v.hlRanges.push({ h, r });
      const name = HlCore.highlightName(h.color);
      if (!groups.has(name)) groups.set(name, []);
      groups.get(name).push(r);
    }
    for (const [name, rs] of groups) reg.set(name, new v.win.Highlight(...rs));
    const f = HL.focus && v.hlRanges.find((o) => o.h.id === HL.focus.id);
    if (f) reg.set('tv-hl-focus', new v.win.Highlight(f.r));
    M.hlPaint.push(performance.now() - t0);
    if (missed) report(`epub_hl_unmapped c=${v.c} n=${missed}`);
  }
  function repaintChapter(c) { for (const v of E.views) if (v.c === c) paintHighlights(v); }
  function setHlFocus(h) {
    const before = HL.focus;
    HL.focus = h || null;
    const cs = new Set([before, HL.focus].filter(Boolean).map((x) => HlCore.chapterOf(x.anchor.cfi)));
    for (const c of cs) repaintChapter(c);
  }

  /** 範囲の窓の座標の矩形（見えている所に切り詰める。固定レイアウトは縮小の倍率を掛ける） */
  function clientRectOf(v, r) {
    const fr = v.iframe.getBoundingClientRect();
    const sc = v.fixed ? scaleOf(v) : 1;
    const rs = [...r.getClientRects()].filter((x) => x.width > 0 || x.height > 0);
    const b = rs.length ? rs.reduce((a, x) => ({ left: Math.min(a.left, x.left), top: Math.min(a.top, x.top), right: Math.max(a.right, x.right), bottom: Math.max(a.bottom, x.bottom) }),
      { left: Infinity, top: Infinity, right: -Infinity, bottom: -Infinity }) : r.getBoundingClientRect();
    const raw = { left: fr.left + b.left * sc, top: fr.top + b.top * sc, right: fr.left + b.right * sc, bottom: fr.top + b.bottom * sc };
    const st = stage.getBoundingClientRect();
    // ページの外（段組みの隣の段）にはみ出した分は、見えている矩形だけで決める
    const vis = rs.map((x) => HlCore.clipRect({ left: fr.left + x.left * sc, top: fr.top + x.top * sc, right: fr.left + x.right * sc, bottom: fr.top + x.bottom * sc }, st)).filter(Boolean);
    if (vis.length) return vis.reduce((a, x) => ({ left: Math.min(a.left, x.left), top: Math.min(a.top, x.top), right: Math.max(a.right, x.right), bottom: Math.max(a.bottom, x.bottom) }));
    return HlCore.clipRect(raw, st) || { left: st.left + st.width / 2 - 1, top: st.top + 40, right: st.left + st.width / 2 + 1, bottom: st.top + 41 };
  }

  /** 文字を選び終えた: 色の浮き窓を出す（選んだ範囲を覚えておく） */
  function onSelectionEnd(v) {
    if (v.dead || !v.doc) return;
    const sel = v.doc.getSelection();
    if (!sel || sel.isCollapsed || !sel.rangeCount) return;
    const r = sel.getRangeAt(0);
    if (!v.doc.body || !v.doc.body.contains(r.commonAncestorContainer)) return;
    if (!EpubCore.textOfRange(r, false).trim()) return;
    HL.pending = { v, range: r.cloneRange() };
    TvHL.open({
      rect: clientRectOf(v, r), mode: 'new',
      onColor: (c) => { hlCreate(c, false); },
      onNote: () => { hlCreate(TvHL.lastColor(), true); },
      onCopy: () => { try { v.doc.execCommand('copy'); } catch (e) { report(`js_error hl_copy ${e}`); } },
    });
    report(`epub_hl_popover mode=new chars=${[...EpubCore.textOfRange(r, false)].length}`);
  }
  /** メニュー（⌃⌘H・⌃⌘N）: 今の選択からハイライトを作る。選択が無ければ false */
  function hlFromSelection(color, withNote) {
    for (const v of shownViews()) {
      const sel = v.doc && v.doc.getSelection();
      if (sel && !sel.isCollapsed && sel.rangeCount) {
        HL.pending = { v, range: sel.getRangeAt(0).cloneRange() };
        TvHL.close();
        hlCreate(color, withNote);
        return true;
      }
    }
    return false;
  }
  async function hlCreate(color, withNote) {
    const p = HL.pending;
    HL.pending = null;
    if (!p || p.v.dead) return null;
    const { v, range } = p;
    const it = E.spine[v.c];
    const cfi = EpubCore.cfiFromRange(range, v.c, it.idref);
    const text = EpubCore.textOfRange(range, false);
    if (!cfi) { report('epub_hl_error no_cfi'); return null; }
    try {
      const h = await invoke('hl_add', { kind: 'epub', sid: E.sid, anchor: { kind: 'epub', cfi }, color, note: null, text });
      TvHL.setLastColor(color);
      HL.list.push(h);
      hlReindex();
      if (!HlCore.ALL.includes(h.color)) restyleAll();
      const sel = v.doc && v.doc.getSelection();
      if (sel) sel.removeAllRanges();
      repaintChapter(v.c);
      if (E.side === 'hls') renderHls();
      report(`epub_hl_added id=${h.id} color=${color} c=${v.c} chars=${[...text].length}`);
      if (withNote) openHlNote(h);
      return h;
    } catch (e) {
      report(`js_error hl_add ${e}`);
      showMsg(t('hl.error'));
      setTimeout(() => showMsg(''), 2000);
      return null;
    }
  }

  /** 押した所（章の文書の座標）にあるハイライト（重なっていれば後に作った方） */
  function hlAtPoint(v, x, y) {
    if (!v.hlRanges || !v.hlRanges.length || !v.doc.caretRangeFromPoint) return null;
    const cr = v.doc.caretRangeFromPoint(x, y);
    if (!cr) return null;
    let best = null;
    for (const o of v.hlRanges) {
      let inside = false;
      try { inside = o.r.isPointInRange(cr.startContainer, cr.startOffset); } catch (e) { inside = false; }
      if (!inside) continue;
      // 行の終わりの余白などで近くの文字の位置が返ることがあるので、範囲の矩形の中かも見る
      const onRect = [...o.r.getClientRects()].some((q) => x >= q.left - 1 && x <= q.right + 1 && y >= q.top - 1 && y <= q.bottom + 1);
      if (onRect && (!best || (o.h.created_at || 0) >= (best.h.created_at || 0))) best = o;
    }
    return best;
  }
  function openHlEdit(h, v, r) {
    setHlFocus(h);
    TvHL.open({
      rect: clientRectOf(v, r), mode: 'edit', color: h.color, hasNote: !!h.note,
      onColor: (c) => hlUpdate(h, { color: c }),
      onNote: () => openHlNote(h, v, r),
      onDelete: () => hlDelete(h),
      onClose: () => setHlFocus(null),
    });
    report(`epub_hl_popover mode=edit id=${h.id}`);
  }
  function openHlNote(h, v, r) {
    if (!v) {
      const c = HlCore.chapterOf(h.anchor.cfi);
      for (const x of E.views) if (x.c === c && x.hlRanges) { const o = x.hlRanges.find((q) => q.h.id === h.id); if (o && isShown(x)) { v = x; r = o.r; break; } }
    }
    const st = stage.getBoundingClientRect();
    const rect = v && r ? clientRectOf(v, r) : { left: st.left + st.width / 2 - 1, right: st.left + st.width / 2 + 1, top: st.top + 60, bottom: st.top + 61 };
    setHlFocus(h);
    TvHL.openNote({
      rect, text: h.note || '', quote: h.text || '',
      onSave: (text) => { hlUpdate(h, { note: text }); setHlFocus(null); },
      onCancel: () => setHlFocus(null),
    });
  }
  function hlReplace(h) {
    const i = HL.list.findIndex((x) => x.id === h.id);
    if (i >= 0) HL.list[i] = h; else HL.list.push(h);
    if (HL.focus && HL.focus.id === h.id) HL.focus = h;
    hlReindex();
  }
  async function hlUpdate(h, patch) {
    try {
      const n = await invoke('hl_update', { kind: 'epub', sid: E.sid, id: h.id, color: patch.color || null, note: patch.note != null ? patch.note : null });
      hlReplace(n);
      if (patch.color) TvHL.setLastColor(patch.color);
      repaintChapter(HlCore.chapterOf(n.anchor.cfi));
      if (E.side === 'hls') renderHls();
      report(`epub_hl_updated id=${n.id} color=${n.color} note=${n.note ? [...n.note].length : 0}`);
      return n;
    } catch (e) { report(`js_error hl_update ${e}`); return null; }
  }
  async function hlDelete(h) {
    try {
      await invoke('hl_delete', { kind: 'epub', sid: E.sid, id: h.id });
      HL.list = HL.list.filter((x) => x.id !== h.id);
      if (HL.focus && HL.focus.id === h.id) HL.focus = null;
      hlReindex();
      repaintChapter(HlCore.chapterOf(h.anchor.cfi));
      if (E.side === 'hls') renderHls();
      report(`epub_hl_deleted id=${h.id}`);
    } catch (e) { report(`js_error hl_delete ${e}`); }
  }

  /** サイドバーの一覧（本の中の順。押すとその位置へ） */
  function renderHls() {
    $('e-side-head').textContent = TvHL.headText(HL.list.length);
    const items = HlCore.sortHighlights(HL.list).map((h) => {
      const c = HlCore.chapterOf(h.anchor.cfi);
      return { h, location: chapterTitleOf(c) || fmt('epub.chapterN', { n: c + 1 }) };
    });
    TvHL.renderList($('e-side-list'), items, { current: HL.focus && HL.focus.id, onClick: (h) => goToHl(h) });
  }
  async function goToHl(h) {
    const c = HlCore.chapterOf(h.anchor.cfi);
    if (!E.spine[c]) return;
    await goTo(c, { cfi: h.anchor.cfi });
    setHlFocus(h);
    clearTimeout(HL.flashTimer);
    HL.flashTimer = setTimeout(() => { if (HL.focus && HL.focus.id === h.id && !TvHL.isOpen() && !TvHL.isNoteOpen()) setHlFocus(null); }, 1500);
    stage.focus({ preventScroll: true });
    report(`epub_hl_goto id=${h.id} c=${c} p=${E.p}`);
  }

  // ------------------------------------------------------------ サイドバー（目次 R-015・検索 R-026）

  function setSide(kind) {
    E.side = kind;
    const side = $('e-side');
    side.hidden = !kind;
    $('e-toc-btn').classList.toggle('on', kind === 'toc');
    $('e-hl-btn').classList.toggle('on', kind === 'hls');
    invoke('reader_thumbs', { shown: kind === 'toc' }).catch(() => {});
    if (kind === 'toc') renderToc();
    if (kind === 'search') renderHits();
    if (kind === 'hls') renderHls();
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
    if (scrolled()) {
      await goTo(h.spine, { hit: h });
      highlightHits(h.spine, i);
      report(`epub_hit_shown spine=${h.spine} offset=${h.offset} page=${E.p} continuous=1`);
      return;
    }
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
    for (const v of E.views) {
      if (!(v.win && v.win.CSS && v.win.CSS.highlights)) continue;
      v.win.CSS.highlights.delete('tv-search');
      v.win.CSS.highlights.delete('tv-search-cur');
    }
  }

  // ------------------------------------------------------------ 表示の設定（R-010・R-016・R-018・R-022・R-023・R-025。S8a: R-047・R-048・R-051〜R-054）

  const SIZES = [70, 80, 90, 100, 110, 120, 135, 150, 170, 200, 240, 300];
  function nextSize(d) {
    const cur = T().size || 100;
    if (d > 0) return SIZES.find((s) => s > cur) || SIZES[SIZES.length - 1];
    return [...SIZES].reverse().find((s) => s < cur) || SIZES[0];
  }

  /** 全部の本に共通の好み（配色・時計・本の CSS・ルビのコピー） */
  async function setPrefs(patch) {
    const before = Object.assign({}, E.prefs);
    const beforeT = T();
    Object.assign(E.prefs, patch);
    try {
      E.prefs = await invoke('reader_prefs', { prefs: E.prefs });
    } catch (e) {
      report(`js_error reader_prefs ${e}`);
    }
    onPrefsChanged(before, beforeT);
  }
  function onPrefsChanged(before, beforeT) {
    const after = T();
    if (before.book_css !== E.prefs.book_css || TEXT_KEYS.some((k) => beforeT[k] !== after[k])) relayout();
    else if (before.theme !== E.prefs.theme) restyleAll();
    updateClock();
    renderPrefs();
    renderToolbar();
  }
  listen('reader-prefs', (ev) => {
    const before = Object.assign({}, E.prefs);
    const beforeT = T();
    E.prefs = ev.payload;
    onPrefsChanged(before, beforeT);
  });

  /** この本の文字の設定を変える（本ごとの上書き。R-054）。anchor は割り直しで戻る位置（スライダーの始めの位置） */
  async function setText(patch, anchor) {
    const before = T();
    try {
      E.settings = await invoke('epub_save_settings', { sid: E.sid, patch: { text: patch } });
    } catch (e) {
      report(`js_error epub_save_settings ${e}`);
    }
    afterTextChange(before, anchor);
  }
  function afterTextChange(before, anchor) {
    const after = T();
    if (anchor) { E.anchor = anchor; relayout(false); }
    else if (TEXT_KEYS.some((k) => before[k] !== after[k])) relayout();
    renderPrefs();
  }
  listen('reader-lang-defaults', (ev) => {
    const before = T();
    E.langDefaults = ev.payload || { ja: null, en: null };
    afterTextChange(before);
  });
  /** 今の文字の設定を、この本の言語の既定にする（この本の上書きは消して、既定に従わせる） */
  async function saveLangDefault() {
    const cur = T();
    const prefs = {};
    for (const k of TEXT_KEYS) prefs[k] = cur[k];
    try {
      E.langDefaults = await invoke('reader_lang_default', { lang: E.settings.lang === 'ja' ? 'ja' : 'en', prefs });
      E.settings = await invoke('epub_save_settings', { sid: E.sid, patch: { text_reset: true } });
      report(`epub_lang_default lang=${E.settings.lang} prefs=${JSON.stringify(prefs)}`);
    } catch (e) {
      report(`js_error reader_lang_default ${e}`);
    }
    renderPrefs();
  }
  /** この本の上書きを消して、言語ごとの既定に戻す */
  async function resetBookText() {
    const before = T();
    try {
      E.settings = await invoke('epub_save_settings', { sid: E.sid, patch: { text_reset: true } });
    } catch (e) {
      report(`js_error epub_save_settings ${e}`);
    }
    afterTextChange(before);
  }

  // スライダー（R-052）: 動かしている間は値を当てて割り直す（間引く。位置は動かし始めの所に保つ）。離したら書く
  // 割り直しが重い（見開き・長い章）ときは、その時間の 1.5 倍まで間を空ける。割り直しの最中に来た値は、終わってから 1 回だけ
  let liveTimer = null, liveLast = 0, liveBusy = false, livePending = false, liveCost = 0;
  async function liveRun() {
    if (!E.liveAnchor && !E.liveText) return;
    if (liveBusy) { livePending = true; return; }
    liveBusy = true;
    const t0 = performance.now();
    E.anchor = E.liveAnchor;
    try { await relayout(false); } finally {
      liveCost = performance.now() - t0;
      liveLast = performance.now();
      liveBusy = false;
    }
    if (livePending) { livePending = false; liveSchedule(); }
  }
  function liveSchedule() {
    clearTimeout(liveTimer);
    const wait = Math.max(140, liveCost * 1.5) - (performance.now() - liveLast);
    if (wait <= 0) liveRun(); else liveTimer = setTimeout(liveRun, wait);
  }
  function sliderInput(key, value) {
    if (!E.liveAnchor) { captureAnchor(); E.liveAnchor = E.anchor ? Object.assign({}, E.anchor) : null; }
    E.liveText = Object.assign({}, E.liveText, { [key]: value });
    renderPrefsValues();
    liveSchedule();
  }
  function sliderChange(key, value) {
    clearTimeout(liveTimer);
    livePending = false;
    const anchor = E.liveAnchor;
    E.liveText = null;
    E.liveAnchor = null;
    setText({ [key]: value }, anchor);
  }

  async function setBookSettings(patch) {
    // 位置は今の書字方向・並べ方のまま覚える（設定を書き換えた後に覚えると、新しい向きの点で古い組みの文字を
    // 探してしまい、縦横の切替で読んでいた所がずれる。S8a）
    captureAnchor();
    const anchor = E.anchor;
    const before = E.settings;
    try {
      E.settings = await invoke('epub_save_settings', { sid: E.sid, patch });
    } catch (e) {
      report(`js_error epub_save_settings ${e}`);
      return;
    }
    const changed = before.writing_mode !== E.settings.writing_mode || before.writing_override !== E.settings.writing_override
      || before.layout !== E.settings.layout || before.direction !== E.settings.direction;
    if (changed) {
      // 書字方向が変わると段の向きも変わる。読み込み済みの章の CSS を当て直して割り直す
      E.anchor = anchor;
      await relayout(false);
    }
    renderPrefs();
    renderToolbar();
  }

  /** 縦書き ⇄ 横書き（ツールバーのアイコン。R-047）。本の書字方向に戻るときは上書きを消す */
  function toggleWritingMode() {
    if (E.fixed) return;
    const next = vertical() ? 'horizontal' : 'vertical';
    return setBookSettings({ writing_mode: next === E.settings.book_writing_mode ? 'auto' : next });
  }

  function togglePrefs(force) {
    const p = $('e-prefs');
    p.hidden = force != null ? !force : !p.hidden;
    if (!p.hidden) { renderPrefs(); loadFonts(); scrollFontIntoView(); }
    else if (document.activeElement && p.contains(document.activeElement)) stage.focus({ preventScroll: true });
  }

  // OS のフォント（R-048）: パネルを最初に開いたときに裏で一覧を取り、検索できる一覧に出す
  E.fonts = null;
  let fontsLoading = null;
  function loadFonts() {
    if (E.fonts || fontsLoading) return fontsLoading;
    $('e-font-list').textContent = t('epub.font.loading');
    fontsLoading = invoke('system_fonts').then((list) => {
      E.fonts = list || [];
      renderFontList();
      renderFontNote();
      scrollFontIntoView();
    }).catch((e) => { report(`js_error system_fonts ${e}`); E.fonts = []; renderFontList(); });
    return fontsLoading;
  }
  function scrollFontIntoView() {
    const on = $('e-font-list').querySelector('.font-item.on');
    if (on) on.scrollIntoView({ block: 'center' });
  }
  function fontInfo(name) { return (E.fonts || []).find((f) => f.name === name) || null; }
  function renderFontList() {
    const box = $('e-font-list');
    if (!E.fonts) return;
    const q = $('e-font-search').value.trim().toLowerCase();
    const cur = T().font;
    const items = E.fonts.filter((f) => !q || f.name.toLowerCase().includes(q));
    box.textContent = '';
    if (!items.length) { box.textContent = t('epub.font.none'); return; }
    const frag = document.createDocumentFragment();
    for (const f of items) {
      const el = document.createElement('div');
      el.className = 'font-item';
      el.setAttribute('role', 'option');
      el.dataset.name = f.name;
      el.textContent = f.name;
      if (vertical() && f.ja === false) {
        const tag = document.createElement('span');
        tag.className = 'tag';
        tag.textContent = t('epub.font.noJapanese');
        el.appendChild(tag);
      }
      if (cur === 'f:' + f.name) { el.classList.add('on'); el.setAttribute('aria-selected', 'true'); }
      frag.appendChild(el);
    }
    box.appendChild(frag);
  }
  function renderFontNote() {
    const f = T().font;
    const note = $('e-font-note');
    const cur = $('e-font-cur');
    const name = f && f.startsWith('f:') ? f.slice(2) : null;
    cur.textContent = name ? fmt('epub.font.current', { name }) : '';
    cur.hidden = !name;
    const info = name ? fontInfo(name) : null;
    note.hidden = !(name && vertical() && info && info.ja === false);
    if (!note.hidden) note.textContent = fmt('epub.font.verticalNote', { name });
  }
  $('e-font-search').addEventListener('input', renderFontList);
  $('e-font-list').addEventListener('click', (e) => {
    const it = e.target.closest('.font-item');
    if (it) setText({ font: 'f:' + it.dataset.name });
  });

  function renderPrefsValues() {
    const tp = T();
    $('e-size').textContent = fmt('reader.zoom', { percent: tp.size || 100 });
    const line = tp.line || 0;
    $('e-line-val').textContent = line > 0 ? line.toFixed(2) : t('epub.line.book');
    $('e-line-book').classList.toggle('on', !(line > 0));
    if (document.activeElement !== $('e-line')) $('e-line').value = String(line > 0 ? line : 1.5);
    $('e-margin-val').textContent = fmt('epub.margin.value', { value: Math.round(tp.margin) });
    if (document.activeElement !== $('e-margin')) $('e-margin').value = String(tp.margin);
  }

  function renderPrefs() {
    const P = E.prefs, tp = T();
    for (const b of document.querySelectorAll('#e-prefs [data-theme]')) b.classList.toggle('on', b.dataset.theme === (P.theme || 'auto'));
    for (const b of document.querySelectorAll('#e-prefs [data-font]')) b.classList.toggle('on', b.dataset.font === (tp.font || 'book'));
    const wm = E.settings.writing_override || 'auto';
    for (const b of document.querySelectorAll('#e-prefs [data-wm]')) b.classList.toggle('on', b.dataset.wm === wm);
    const dir = E.settings.direction_set ? E.settings.direction : 'auto';
    for (const b of document.querySelectorAll('#e-prefs [data-dir]')) b.classList.toggle('on', b.dataset.dir === dir);
    renderPrefsValues();
    $('e-bookcss').checked = P.book_css !== false;
    $('e-clockcb').checked = !!P.clock;
    $('e-rubycb').checked = !!P.copy_ruby;
    // 既定（R-054）
    const ja = E.settings.lang === 'ja';
    const custom = !!(E.settings.text && Object.keys(E.settings.text).length);
    $('e-def-status').textContent = custom ? t('epub.defaults.custom') : t(ja ? 'epub.defaults.usingJa' : 'epub.defaults.usingEn');
    $('e-def-save').textContent = t(ja ? 'epub.defaults.saveJa' : 'epub.defaults.saveEn');
    $('e-def-reset').hidden = !custom;
    renderFontNote();
    if (E.fonts) renderFontList();
  }

  for (const b of document.querySelectorAll('#e-prefs [data-theme]')) b.addEventListener('click', () => setPrefs({ theme: b.dataset.theme }));
  for (const b of document.querySelectorAll('#e-prefs [data-font]')) b.addEventListener('click', () => setText({ font: b.dataset.font }));
  for (const b of document.querySelectorAll('#e-prefs [data-wm]')) b.addEventListener('click', () => setBookSettings({ writing_mode: b.dataset.wm }));
  for (const b of document.querySelectorAll('#e-prefs [data-dir]')) b.addEventListener('click', () => setBookSettings({ direction: b.dataset.dir }));
  $('e-line').addEventListener('input', (e) => sliderInput('line', Number(e.target.value)));
  $('e-line').addEventListener('change', (e) => sliderChange('line', Number(e.target.value)));
  $('e-line-book').addEventListener('click', () => setText({ line: 0 }));
  $('e-margin').addEventListener('input', (e) => sliderInput('margin', Number(e.target.value)));
  $('e-margin').addEventListener('change', (e) => sliderChange('margin', Number(e.target.value)));
  $('e-smaller').addEventListener('click', () => setText({ size: nextSize(-1) }));
  $('e-bigger').addEventListener('click', () => setText({ size: nextSize(1) }));
  $('e-bookcss').addEventListener('change', (e) => setPrefs({ book_css: e.target.checked }));
  $('e-clockcb').addEventListener('change', (e) => setPrefs({ clock: e.target.checked }));
  $('e-rubycb').addEventListener('change', (e) => setPrefs({ copy_ruby: e.target.checked }));
  $('e-def-save').addEventListener('click', () => saveLangDefault());
  $('e-def-reset').addEventListener('click', () => resetBookText());
  $('e-prefs-btn').addEventListener('click', (e) => { e.stopPropagation(); togglePrefs(); });
  $('e-wm-btn').addEventListener('click', () => toggleWritingMode());
  $('e-toc-btn').addEventListener('click', () => setSide(E.side === 'toc' ? null : 'toc'));
  $('e-hl-btn').addEventListener('click', () => setSide(E.side === 'hls' ? null : 'hls'));
  // パネルの外を押したら閉じる（本文の iframe の中は View.hookEvents。R-051）
  document.addEventListener('mousedown', (e) => {
    const p = $('e-prefs');
    if (!p.hidden && !p.contains(e.target) && !$('e-prefs-btn').contains(e.target)) togglePrefs(false);
    const n = $('e-note');
    if (!n.hidden && !n.contains(e.target)) closeNote();
  });

  function renderToolbar() {
    const lay = E.settings.layout || 'auto';
    for (const k of ['continuous', 'single', 'spread', 'auto']) $('e-lay-' + k).classList.toggle('on', lay === k);
    $('e-lay-continuous').disabled = E.fixed;
    // 縦横の切替（R-047）: 今の書字方向のアイコンを出す
    const b = $('e-wm-btn');
    const v = vertical();
    b.disabled = E.fixed;
    b.dataset.wm = v ? 'vertical' : 'horizontal';
    $('e-wm-v').style.display = v ? '' : 'none';
    $('e-wm-h').style.display = v ? 'none' : '';
    const tip = t(v ? 'epub.tb.wmVertical' : 'epub.tb.wmHorizontal');
    b.title = tip;
    b.setAttribute('aria-label', tip);
    renderNav();
  }

  // ページを進む／戻る（S8b。R-059）: 左右のアイコンは ← → のキーと同じ（右開きは ← が次）。見開きは 1 組ずつ。
  // リフローの本は見開きの組み合わせをずらす意味が無く、固定レイアウトの組み合わせは本の指定（Rust）に従うので、
  // 1 ページずつのアイコンは置かない（docs/steps/S8b.md）
  function renderNav() {
    const L = rtl() ? 1 : -1;
    const sp = !!(E.geom && E.geom.spread);
    for (const [id, d] of [['e-nav-l', L], ['e-nav-r', -L]]) {
      const b = $(id);
      const s = t(sp ? (d > 0 ? 'reader.nav.nextSpread' : 'reader.nav.prevSpread') : (d > 0 ? 'reader.nav.next' : 'reader.nav.prev'));
      if (b.title !== s) { b.title = s; b.setAttribute('aria-label', s); }
    }
  }
  $('e-nav-l').addEventListener('click', () => step(rtl() ? 1 : -1));
  $('e-nav-r').addEventListener('click', () => step(rtl() ? -1 : 1));
  for (const k of ['continuous', 'single', 'spread', 'auto']) $('e-lay-' + k).addEventListener('click', () => setBookSettings({ layout: k }));
  for (const b of document.querySelectorAll('#etoolbar button')) b.addEventListener('mouseup', () => setTimeout(() => { if ($('e-prefs').hidden) stage.focus({ preventScroll: true }); }, 0));

  listen('menu', (ev) => {
    const id = ev.payload;
    if (id.startsWith('r-layout-')) setBookSettings({ layout: id.slice(9) });
    else if (id === 'r-dir-rtl') setBookSettings({ direction: 'rtl' });
    else if (id === 'r-dir-ltr') setBookSettings({ direction: 'ltr' });
    else if (id.startsWith('r-e-wm-')) setBookSettings({ writing_mode: id.slice(7) });
    else if (id.startsWith('r-e-theme-')) setPrefs({ theme: id.slice(10) });
    else if (id === 'r-e-bigger') setText({ size: nextSize(1) });
    else if (id === 'r-e-smaller') setText({ size: nextSize(-1) });
    else if (id === 'r-e-reset') setText({ size: 100 });
    else if (id === 'r-e-prefs') togglePrefs();
    else if (id === 'r-e-clock') setPrefs({ clock: !E.prefs.clock });
    else if (id === 'r-e-bookcss') setPrefs({ book_css: !E.prefs.book_css });
    else if (id === 'r-e-toc') setSide(E.side === 'toc' ? null : 'toc');
    else if (id === 'r-hl') hlFromSelection(TvHL.lastColor(), false);
    else if (id === 'r-hl-note') { if (!hlFromSelection(TvHL.lastColor(), true) && HL.focus) openHlNote(HL.focus); }
    else if (id === 'r-hl-list') setSide(E.side === 'hls' ? null : 'hls');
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
  // iframe の数と面積（CSS 画素の幅×高さの合計、百万）の最大（v0.12.1 の計測）
  const G = { iframes: 0, mpx: 0, chapters: 0 };
  function gfxSample() {
    let n = 0, a = 0;
    for (const f of document.querySelectorAll('iframe')) { n++; a += (parseFloat(f.style.width) || 0) * (parseFloat(f.style.height) || 0); }
    G.iframes = Math.max(G.iframes, n); G.mpx = Math.max(G.mpx, +(a / 1e6).toFixed(2));
    G.chapters = Math.max(G.chapters, scrolled() ? scList().length : E.views.length);
  }
  listen('autoflip', () => {
    M.flips++;
    gfxSample();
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
      dom: stats(M.dom), paint: stats(M.paint), missWait: stats(M.missWait), cross: stats(M.cross), hl: HL.list.length, hlPaint: stats(M.hlPaint),
      views: E.views.length, loads: M.loads.length, loadMs: stats(M.loads.map((x) => x.total)),
      layout: E.geom.spread ? 'spread' : E.geom.mode, wm: E.settings.writing_mode, visibility: document.visibilityState, view: [E.geom.W, E.geom.H], gfx: G,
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
    loadHighlights(); // ハイライト（S9）: 読めたら読み込んだ章に塗る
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
    // 端末間の同期（S11。R-006）: ほかの端末で新しくなった位置は帯で尋ねる（勝手に移らない）。ハイライトは読み直す
    SyncBanner.install({
      kind: 'epub',
      go: async (loc) => {
        if (!loc || loc.kind !== 'epub') return;
        // 章は CFI の spine の段（/6/<2(n+1)>）を正とする（ほかの端末の記録の章の番号は確かめていないため）
        const m = /^epubcfi\(\/6\/(\d+)/.exec(loc.cfi || '');
        const fromCfi = m ? Number(m[1]) / 2 - 1 : -1;
        const c = E.spine[fromCfi] ? fromCfi : loc.chapter;
        if (!E.spine[c]) { report(`sync_go_invalid chapter=${loc.chapter}`); return; }
        await goTo(c, { cfi: loc.cfi, progress: loc.chapter_progress }, { pushBack: true });
        savePositionSoon();
        report(`sync_go chapter=${c}`);
      },
      stay: () => savePosition(),
      highlights: () => loadHighlights(),
    });
    if (dbg.scrollby && scrolled()) { await sleep(600); scScrollBy(Number(dbg.scrollby), false); await sleep(600); scScrollBy(0, false); }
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
    if (dbg.switch) {
      // 確認用（R-055）: 並べ方を切り替えた直後、スクロールせずに何が見えるか。切り替える前のページの最初の文字が
      // 窓の中に見えて、交差する向きのずれが 0 で、窓の真ん中に本文の文字があれば ok
      await sleep(400);
      const v0 = shown[0] && shown[0].v;
      const a = v0 ? { c: v0.c, cfi: v0.cfiAtPage() } : null;
      const before = a ? anchorProbe(a) : null;
      await setBookSettings({ layout: dbg.switch });
      await sleep(Number(dbg.switchwait || 800));
      const chk = visibleCheck();
      const after = a ? anchorProbe(a) : null;
      const center = chk.shown.some((x) => x.text);
      report('epub_switch ' + JSON.stringify(Object.assign(chk, { anchor: { text: before && before.text, visible: !!(after && after.visible) }, ok: !!(after && after.visible) && chk.cross === 0 && center })));
    }
    if (dbg.scrolltest) {
      // 確認用（R-050・R-046）: ホイールを n 回送ったのと同じ処理。画面が既定の動き（preventDefault されなければ
      // 文書のスクロール）をする所も、ここで同じように動かす（合成の OS のイベントは送らない）
      const n = Number(dbg.scrolltest), dy = Number(dbg.dy || 400);
      const before = { c: E.c, p: E.p };
      const seen = new Set([E.c]);
      for (let i = 0; i < n; i++) {
        const v = shown[0] && shown[0].v;
        const target = v && v.doc ? v.doc.body || v.doc.documentElement : stage;
        const ev = new (v && v.win ? v.win.WheelEvent : WheelEvent)('wheel', { deltaY: dy, deltaMode: 0, bubbles: true, cancelable: true });
        if (target.dispatchEvent(ev) && v && v.win) v.win.scrollBy(0, dy); // 既定の動き
        await sleep(Number(dbg.wheelgap || 20));
        seen.add(E.c);
      }
      await sleep(800);
      const after = { c: E.c, p: E.p };
      if (dbg.back) {
        for (let i = 0; i < n; i++) {
          const v = shown[0] && shown[0].v;
          const target = v && v.doc ? v.doc.body || v.doc.documentElement : stage;
          const ev = new (v && v.win ? v.win.WheelEvent : WheelEvent)('wheel', { deltaY: -dy, deltaMode: 0, bubbles: true, cancelable: true });
          if (target.dispatchEvent(ev) && v && v.win) v.win.scrollBy(0, -dy);
          await sleep(Number(dbg.wheelgap || 20));
          seen.add(E.c);
        }
        await sleep(800);
      }
      report('epub_scrolltest ' + JSON.stringify({ before, after, back: dbg.back ? { c: E.c, p: E.p } : null, chapters: [...seen], views: E.views.length, check: visibleCheck() }));
    }
    if (dbg.wheeltest) {
      // 確認用（S11a。R-065）: 全ての並べ方（単ページ・見開き・連続スクロール。固定レイアウトの本も）で、合成の DOM の
      // WheelEvent（トラックパッドの慣性つきのスワイプ・マウスの目盛り）を本文に送り、下へで次・上へで前に進むかを
      // 確かめる。OS の合成の操作は送らない
      const out = {};
      const send = async (seq, notch) => {
        for (const d of seq) {
          const v = shown[0] && shown[0].v;
          const target = v && v.doc ? (v.doc.body || v.doc.documentElement) : stage;
          const W = (target.ownerDocument && target.ownerDocument.defaultView || window).WheelEvent;
          const init = { deltaY: d, deltaMode: 0, bubbles: true, cancelable: true };
          if (notch) init.wheelDeltaY = -120 * Math.sign(d);
          target.dispatchEvent(new W('wheel', init));
          await sleep(notch ? 150 : 16);
        }
        await sleep(400);
      };
      const swipe = (peak, sign) => {
        const a = [];
        for (let i = 1; i <= 6; i++) a.push(sign * peak * i / 6);
        let v = peak;
        for (let i = 0; i < 90; i++) { v *= 0.93; if (v < 0.5) break; a.push(sign * v); }
        return a;
      };
      const at = () => E.c * 10000 + E.p;
      const lays = E.fixed ? ['single', 'spread'] : ['single', 'spread', 'continuous'];
      try {
        for (const lay of lays) {
          await setBookSettings({ layout: lay });
          await sleep(900);
          if (lay === 'continuous') {
            const p0 = getPos();
            await send(swipe(30, 1));
            const p1 = getPos();
            await send(swipe(30, -1));
            out.continuous = { from: Math.round(p0), to: Math.round(p1), back: Math.round(getPos()), ok: p1 > p0 + 50 && getPos() < p1 - 50 };
            continue;
          }
          if (at() === 0) { step(1); await sleep(500); } // 最初のページだと戻れないので 1 つ進めておく
          const a = at();
          await send(swipe(30, 1)); const b = at();
          await send(swipe(30, -1)); const c = at();
          // マウスの 2 目盛り（短い本の終わりで止まらないように 2 つ）で進み、2 目盛りで戻る
          await send([4, 4], true); const d = at();
          await send([-4, -4], true); const e = at();
          out[lay] = { spread: E.geom.spread, a, b, c, notch2: d, notchBack: e, ok: b > a && c === a && d > c && e === c };
        }
      } catch (err) {
        out.error = { ok: false, message: String(err) };
      }
      out.ok = Object.values(out).every((v) => v && v.ok);
      report(`epub_wheeltest fixed=${E.fixed} wm=${E.settings.writing_mode} dir=${E.settings.direction} ` + JSON.stringify(out));
    }
    if (dbg.uitest) {
      // 確認用（S8a）: 画面の中の関数を合成の DOM のイベントで動かし、結果を 1 行ずつ出す（OS の合成の操作は送らない）
      const out = {};
      const wheelSeq = (target, seq, extra) => {
        let t = 0;
        return (async () => {
          for (const d of seq) {
            const W = (target.ownerDocument && target.ownerDocument.defaultView || window).WheelEvent;
            target.dispatchEvent(new W('wheel', Object.assign({ deltaY: d, deltaMode: 0, bubbles: true, cancelable: true }, extra || {})));
            await sleep(16); t += 16;
          }
        })();
      };
      const swipe = (peak, sign) => {
        const a = [];
        for (let i = 1; i <= 6; i++) a.push(sign * peak * i / 6);
        let v = peak;
        for (let i = 0; i < 90; i++) { v *= 0.93; if (v < 0.5) break; a.push(sign * v); }
        return a;
      };
      const bodyOf = () => { const v = shown[0] && shown[0].v; return v && v.doc ? (v.doc.body || v.doc.documentElement) : stage; };
      try {
        if (!scrolled()) {
          // R-046: ページのときのホイール（慣性つきの 1 回のスワイプ = 1 ページ）
          const p0 = E.c * 10000 + E.p;
          await wheelSeq(bodyOf(), swipe(30, 1));
          await sleep(300);
          const p1 = E.c * 10000 + E.p;
          out.pageWheel = { from: p0, to: p1, spread: E.geom.spread, ok: p1 - p0 === (E.geom.spread ? 2 : 1) || (E.c > Math.floor(p0 / 10000)) };
          await wheelSeq(bodyOf(), swipe(30, -1));
          await sleep(300);
          out.pageWheel.back = E.c * 10000 + E.p;
          out.pageWheel.ok = out.pageWheel.ok && out.pageWheel.back === p0;
        }
        // R-053: ⌘＋ホイール（慣性つきの 1 回の動きで 1〜2 段だけ）
        {
          const s0 = T().size;
          await wheelSeq(bodyOf(), swipe(30, -1), { metaKey: true });
          await sleep(500);
          const s1 = T().size;
          const steps = SIZES.indexOf(s1) - SIZES.indexOf(s0);
          out.cmdWheel = { from: s0, to: s1, steps, ok: steps >= 1 && steps <= 2 };
          await setText({ size: s0 });
          await sleep(300);
        }
        // R-051: 表示の設定のパネルは本文（iframe）を押すと閉じる。Esc でも閉じる
        {
          togglePrefs(true);
          const v = shown[0] && shown[0].v;
          v.doc.body.dispatchEvent(new v.win.MouseEvent('mousedown', { bubbles: true, cancelable: true }));
          const byIframe = $('e-prefs').hidden;
          togglePrefs(true);
          document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
          const byEsc = $('e-prefs').hidden;
          togglePrefs(true);
          $('e-toc-btn').dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true }));
          const byToolbar = $('e-prefs').hidden;
          togglePrefs(true);
          $('e-font-search').dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true }));
          const staysInside = !$('e-prefs').hidden;
          togglePrefs(false);
          out.prefsOutside = { byIframe, byEsc, byToolbar, staysInside, ok: byIframe && byEsc && byToolbar && staysInside };
        }
        // R-048: OS のフォントの一覧と、選んだフォントが本文に当たるか
        {
          const t0 = performance.now();
          await loadFonts();
          const ms = performance.now() - t0;
          const want = dbg.uifont || (E.settings.lang === 'ja' ? 'Hiragino Mincho ProN' : 'Georgia');
          const has = !!fontInfo(want);
          await setText({ font: 'f:' + want });
          await sleep(500);
          const v = shown[0] && shown[0].v;
          const p = v.doc.querySelector('p') || v.doc.body;
          const ff = v.win.getComputedStyle(p).fontFamily;
          out.fonts = { count: (E.fonts || []).length, ms: Math.round(ms), noJapanese: (E.fonts || []).filter((f) => f.ja === false).length, unknown: (E.fonts || []).filter((f) => f.ja == null).length, want, has, applied: ff.slice(0, 60), ok: has && ff.includes(want) };
        }
        // R-052: スライダーを動かす間（40 回の input）の割り直しの回数と、位置を保つか
        {
          const v0 = shown[0] && shown[0].v;
          const a = v0 ? { c: v0.c, cfi: v0.cfiAtPage() } : null;
          let relayouts = 0;
          const orig = relayout;
          relayout = async (k) => { relayouts++; return orig(k); };
          const sl = $('e-line');
          const t0 = performance.now();
          for (let i = 0; i <= 40; i++) {
            sl.value = String(1.2 + i * 0.02);
            sl.dispatchEvent(new Event('input', { bubbles: true }));
            await sleep(16);
          }
          sl.dispatchEvent(new Event('change', { bubbles: true }));
          await sleep(900);
          relayout = orig;
          const after = a ? anchorProbe(a) : null;
          out.slider = { inputs: 41, relayouts, ms: Math.round(performance.now() - t0), line: T().line, saved: E.settings.text && E.settings.text.line, anchorVisible: !!(after && after.visible), ok: relayouts <= 14 && Math.abs(T().line - 2.0) < 0.001 && !!(after && after.visible) };
        }
        // R-054: 言語ごとの既定に保存すると、この本の上書きは消えて既定に従う
        {
          await saveLangDefault();
          await sleep(300);
          const key = E.settings.lang === 'ja' ? 'ja' : 'en';
          const d = E.langDefaults[key] || {};
          out.langDefault = { lang: E.settings.lang, saved: d, bookText: E.settings.text || null, effective: T(), ok: !E.settings.text && d.line === 2 && T().line === 2 };
        }
        // R-047: 縦横の切替のアイコン（位置を保つ）
        {
          const v0 = shown[0] && shown[0].v;
          const a = v0 ? { c: v0.c, cfi: v0.cfiAtPage() } : null;
          const wm0 = E.settings.writing_mode;
          $('e-wm-btn').click();
          await sleep(1200);
          const wm1 = E.settings.writing_mode;
          const vis1 = a ? anchorProbe(a) : null;
          const icon1 = $('e-wm-btn').dataset.wm;
          $('e-wm-btn').click();
          await sleep(1200);
          const vis2 = a ? anchorProbe(a) : null;
          out.wmToggle = { probe1: vis1, p1: E.p, from: wm0, to: wm1, icon: icon1, back: E.settings.writing_mode, override: E.settings.writing_override, keptAfterToggle: !!(vis1 && vis1.visible), keptAfterBack: !!(vis2 && vis2.visible), ok: wm1 !== wm0 && icon1 === wm1 && E.settings.writing_mode === wm0 && E.settings.writing_override == null && !!(vis1 && vis1.visible) && !!(vis2 && vis2.visible) };
        }
      } catch (e) {
        out.error = String(e) + ' ' + (e && e.stack);
      }
      out.ok = Object.values(out).every((x) => !x || typeof x !== 'object' || x.ok !== false) && !out.error;
      report('epub_uitest ' + JSON.stringify(out));
      if (dbg.uiprefs === '1') { togglePrefs(true); await sleep(400); }
    }
    if (dbg.hlseed) {
      // 計測用（S9）: 本の全体にハイライトを N 個作る（章ごとに同じ数。色を順に、5 つに 1 つはメモ付き）。スクラッチの
      // データの場所でだけ使う。作った後は hl_list の数を報告する
      const N = Number(dbg.hlseed) || 200;
      const chapters = E.spine.map((s, i) => i).filter((i) => isLinear(i) && E.spine[i].html && !isFixedItem(i));
      const per = Math.max(1, Math.ceil(N / Math.max(1, chapters.length)));
      let made = 0;
      for (const c of chapters) {
        if (made >= N) break;
        const v = viewFor(c);
        await v.ready;
        const w = v.doc.createTreeWalker(v.doc.body, NodeFilter.SHOW_TEXT, { acceptNode: (n) => (n.data.trim().length >= 24 && !n.parentElement.closest('rt')) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP });
        const nodes = [];
        let n;
        while ((n = w.nextNode())) nodes.push(n);
        for (let k = 0; k < per && made < N && nodes.length; k++) {
          const node = nodes[Math.floor((k + 0.5) * nodes.length / per)] || nodes[0];
          const r = v.doc.createRange(); r.setStart(node, 2); r.setEnd(node, Math.min(node.data.length, 14));
          const cfi = EpubCore.cfiFromRange(r, c, E.spine[c].idref);
          try {
            await invoke('hl_add', { kind: 'epub', sid: E.sid, anchor: { kind: 'epub', cfi }, color: HlCore.ALL[made % HlCore.ALL.length], note: made % 5 === 0 ? `note ${made}` : null, text: EpubCore.textOfRange(r, false) });
            made++;
          } catch (e) { report(`js_error hlseed ${e}`); }
        }
      }
      const all = await invoke('hl_list', { kind: 'epub', sid: E.sid });
      report(`epub_hlseed made=${made} stored=${all.length}`);
    }
    if (dbg.hltest) {
      // 確認用（S9。R-028）: 画面の中の関数とボタンの click で、選択 → 色 → 押して色の変更・メモ → 文字の大きさ・縦横の
      // 切替の後も同じ文字に出る → 一覧 → 削除を確かめる（OS の合成の操作は送らない）。hltest=keep は削除しない
      const out = {};
      const wait = async (pred, ms) => { const t0 = performance.now(); while (!pred() && performance.now() - t0 < (ms || 3000)) await sleep(30); return pred(); };
      const viewOf = (h) => { const c = HlCore.chapterOf(h.anchor.cfi); return shownViews().find((v) => v.c === c && v.hlRanges && v.hlRanges.some((o) => o.h.id === h.id)); };
      const probe = (h) => {
        const v = viewOf(h);
        if (!v) return { visible: false, text: null };
        const o = v.hlRanges.find((q) => q.h.id === h.id);
        const rect = clientRectOf(v, o.r), st = stage.getBoundingClientRect();
        const reg = v.win.CSS.highlights.get(HlCore.highlightName(h.color));
        return { visible: rect.right > st.left && rect.left < st.right && rect.bottom > st.top && rect.top < st.bottom, text: EpubCore.textOfRange(o.r, false), inRegistry: !!reg && reg.has(o.r) };
      };
      try {
        await wait(() => HL.loaded);
        const v = shownViews().find((x) => x.doc && x.doc.body && !x.fixed);
        // 見えているページの最初の段落の 2〜14 文字目を選ぶ
        const cfi0 = v.cfiAtPage();
        const r0 = EpubCore.rangeFromCfi(v.doc, cfi0);
        // そのページの最初の文字から先へ、20 文字より長い文字の節（ルビの読みは除く）を探す
        let node = r0 && r0.startContainer.nodeType === 3 ? r0.startContainer : null;
        const okNode = (n) => n && n.data.length > 20 && !(n.parentElement && n.parentElement.closest('rt'));
        if (!okNode(node)) {
          const w = v.doc.createTreeWalker(v.doc.body, NodeFilter.SHOW_TEXT);
          if (node) w.currentNode = node;
          let n = node ? w.nextNode() : w.nextNode();
          while (n && !okNode(n)) n = w.nextNode();
          node = n;
        }
        const off = Math.min(r0 && r0.startContainer === node ? r0.startOffset : 0, Math.max(0, node.data.length - 16));
        const sel = v.doc.getSelection();
        const rr = v.doc.createRange(); rr.setStart(node, off + 2); rr.setEnd(node, off + 14);
        sel.removeAllRanges(); sel.addRange(rr);
        const want = EpubCore.textOfRange(rr, false);
        onSelectionEnd(v);
        out.popover = { open: TvHL.isOpen(), ok: TvHL.isOpen() };
        const n0 = HL.list.length;
        document.querySelector('#hl-pop [data-color="green"]').click();
        await wait(() => HL.list.length > n0);
        const h = HL.list[HL.list.length - 1];
        await sleep(100);
        const p1 = probe(h);
        out.create = { color: h.color, text: h.text, want, saved: p1, ok: h.color === 'green' && h.text === want && p1.text === want && p1.inRegistry && p1.visible };
        // 押して色の変更（ハイライトの真ん中の点で当たりを取る）
        const o = v.hlRanges.find((q) => q.h.id === h.id);
        const q = o.r.getClientRects()[0];
        const hit = hlAtPoint(v, q.left + q.width / 2, q.top + q.height / 2);
        openHlEdit(hit.h, v, hit.r);
        out.hitTest = { ok: !!hit && hit.h.id === h.id && TvHL.isOpen() };
        document.querySelector('#hl-pop [data-color="blue"]').click();
        await wait(() => HL.list.find((x) => x.id === h.id).color === 'blue');
        out.recolor = { ok: HL.list.find((x) => x.id === h.id).color === 'blue' && probe(HL.list.find((x) => x.id === h.id)).inRegistry };
        // メモ
        openHlNote(HL.list.find((x) => x.id === h.id), v, o.r);
        document.querySelector('#hl-note textarea').value = 'test note ' + (dbg.hltest === 'keep' ? 'kept' : '');
        document.querySelector('#hl-note [data-act="done"]').click();
        await wait(() => !!HL.list.find((x) => x.id === h.id).note);
        out.note = { note: HL.list.find((x) => x.id === h.id).note, ok: /^test note/.test(HL.list.find((x) => x.id === h.id).note || '') };
        // 文字の大きさを変えて（ページ割りが変わる）その位置へ
        const size0 = T().size;
        await setText({ size: 150 });
        await sleep(700);
        await goToHl(HL.list.find((x) => x.id === h.id));
        await sleep(400);
        out.afterSize = Object.assign(probe(HL.list.find((x) => x.id === h.id)), { p: E.p });
        out.afterSize.ok = out.afterSize.visible && out.afterSize.text === want;
        await setText({ size: size0 });
        await sleep(500);
        // 縦横を切り替えて（章の iframe を作り直す）その位置へ
        if (!E.fixed) {
          $('e-wm-btn').click();
          await sleep(1400);
          await goToHl(HL.list.find((x) => x.id === h.id));
          await sleep(500);
          out.afterWm = Object.assign(probe(HL.list.find((x) => x.id === h.id)), { wm: E.settings.writing_mode });
          out.afterWm.ok = out.afterWm.visible && out.afterWm.text === want;
          $('e-wm-btn').click();
          await sleep(1400);
        }
        // サイドバーの一覧
        setSide('hls');
        await sleep(200);
        const items = [...$('e-side-list').querySelectorAll('.hl-item')];
        out.list = { n: items.length, note: items.length ? (items[items.length - 1].querySelector('.hl-nt') || {}).textContent : null, ok: items.length === HL.list.length && items.some((x) => x.dataset.id === h.id) };
        items.find((x) => x.dataset.id === h.id).click();
        await sleep(600);
        out.listGo = Object.assign(probe(HL.list.find((x) => x.id === h.id)), { ok: probe(HL.list.find((x) => x.id === h.id)).visible });
        if (dbg.hltest !== 'keep') {
          const o2 = viewOf(HL.list.find((x) => x.id === h.id));
          const oo = o2.hlRanges.find((x) => x.h.id === h.id);
          openHlEdit(oo.h, o2, oo.r);
          document.querySelector('#hl-pop [data-act="delete"]').click();
          await wait(() => !HL.list.some((x) => x.id === h.id));
          const stored = await invoke('hl_list', { kind: 'epub', sid: E.sid });
          out.remove = { left: HL.list.length, stored: stored.length, ok: !HL.list.some((x) => x.id === h.id) && !stored.some((x) => x.id === h.id) && !probe(h).text };
        }
        setSide(null);
      } catch (e) {
        out.error = String(e) + ' ' + (e && e.stack);
      }
      out.ok = Object.values(out).every((x) => !x || typeof x !== 'object' || x.ok !== false) && !out.error;
      report('epub_hltest ' + JSON.stringify(out));
    }
    if (dbg.hlcheck) {
      // 確認用（S9）: 開き直したとき、保存したハイライトが同じ文字に塗られるか（hltest=keep の後に開き直して使う）
      await sleep(300);
      const res = [];
      for (const h of HlCore.sortHighlights(HL.list).slice(0, 20)) {
        const c = HlCore.chapterOf(h.anchor.cfi);
        const v = viewFor(c);
        await v.ready;
        const r = EpubCore.rangeFromCfi(v.doc, h.anchor.cfi);
        res.push({ id: h.id, same: !!r && EpubCore.textOfRange(r, false) === h.text });
      }
      report('epub_hlcheck ' + JSON.stringify({ n: HL.list.length, checked: res.length, ok: res.length > 0 && res.every((x) => x.same), bad: res.filter((x) => !x.same).length }));
      if (dbg.hlcheck === 'side') { setSide('hls'); await sleep(300); }
      if (dbg.hlpop === '1') {
        // 撮影用（S9）: 見えている最初のハイライトの浮き窓を開く
        for (const v of shownViews()) {
          const o = (v.hlRanges || [])[0];
          if (o) { openHlEdit(o.h, v, o.r); break; }
        }
      }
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

// 読書の窓（S6。画像の本: 単体の画像・フォルダ・zip・rar。参照アプリ: プレビュー）。
// - 並べ方（単ページ・見開き・連続スクロール・自動）、見開きの組み合わせ、開きの向き、矢印のキーの向き、先読みの範囲は
//   Rust（tv_core::view）が決め、reader_layout で受け取る。ここはその結果を描くだけ。
// - ページの画像は tvpage://localhost/<窓の番号>/<ページ>?w=&h=… で、枠（装置の画素）に縮小済みのものを受け取り、
//   ImageBitmap にして持つ（先読み）。めくりは canvas に drawImage するだけ（1 フレームに収める）。
// - キーの連打: 今のページ（番号の表示）はすぐ進め、画像は最後の要求を優先する（Rust が範囲の外の古い要求を 409 で断る）。
// - EPUB は ui/epub.js（S7）。PDF（S8）も同じ読書の窓で読み、目次・検索・リンク・注釈・文字の選択は ui/pdf.js が
//   ここの「つなぎ目」（H。描いたページの置き場所・マウス・キー・メニュー・ページ番号）から重ねる。
'use strict';

const B = TV.extra || {};
const $ = (id) => document.getElementById(id);
applyStrings(document);
document.title = B.title || 'teraviewer';

if (B.epub) {
  startEpub(); // ui/epub.js（S7）
} else if (B.pdf && B.pdf.locked) {
  startPdfLocked(); // ui/pdf.js（S8）: パスワードを尋ね、開けたら startViewer()
} else if (!B.sid) {
  showPlaceholder();
} else {
  startViewer();
}

function showPlaceholder() {
  $('placeholder').hidden = false;
  $('ph-title').textContent = B.title || '';
  $('ph-author').textContent = B.authors || t('book.noAuthor');
  $('ph-kind').textContent = t('kind.' + B.kind);
  $('ph-pages').textContent = B.pages != null ? String(B.pages) : '—';
  $('ph-path').textContent = B.path || '';
  $('ph-opened').textContent = B.opened ? new Intl.DateTimeFormat(UI_LOCALE, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(B.opened)) : '—';
  $('ph-version').textContent = fmt('app.version', { version: TV.version });
  if (B.error) $('ph-note').textContent = fmt('reader.openError', { message: B.error });
  afterNextPaint().then(() => report(`reader_first_paint row=${B.row} placeholder=1`));
  captureWindowSnapshot();
  if (TV.env && TV.env.contrast) {
    sleep(500).then(() => report('contrast_reader ' + JSON.stringify(checkContrast(['h1', '.author', '.note', 'dt', 'dd', '.ph-version']))));
  }
}

function startViewer() {
  const scroller = $('scroller');
  const sheet = $('sheet');
  const thumbsEl = $('thumbs');
  const thumbsSpacer = $('thumbs-spacer');
  const slider = $('slider');
  const env = TV.env || {};
  const PAGE_BASE = convertFileSrc('', 'tvpage'); // macOS: tvpage://localhost/
  const WIRE = env.wire || 'rgba';
  const DEFAULT_DIMS = [1000, 1414];
  const PDF = !!B.pdf;
  // 寸法の 1 単位が画面の何 CSS 画素か: 画像は「画像の 1 画素＝画面の 1 画素」、PDF は「1 点＝1 CSS 画素」（プレビューの実際のサイズ）
  const unit = () => (PDF ? B.pdf.scale : dpr());
  // PDF の重ね表示（ui/pdf.js）へのつなぎ目
  const H = {};
  const placed = new Map(); // page → { x, y, w, h }（シートの CSS 画素）

  const S = {
    sid: B.sid,
    n: B.page_count,
    dims: B.dims || [],
    settings: B.settings, // { layout: null|'single'|…, direction, cover_single, crop }
    L: null, // reader_layout の結果
    si: 0, // 今の組み合わせ（ページ送りのモード）
    page: B.start_page || 0, // 今のページ（連続スクロールでも）
    zoom: { mode: 'fit', factor: 1 },
    preFill: null, // 窓いっぱいにする前の拡大（S8b。もう一度押すと戻す）
    align: null, // 見開きで組み合わせの始めにするページ（S8b。R-059 の 1 ページ送り。窓を閉じると忘れる）
    thumbs: false,
    side: null, // サイドバー: null・'thumbs'・'toc'・'search'（目次と検索は PDF）
    lastSide: 'thumbs',
    fs: false,
    seq: 0,
    pending: false, // 今の組み合わせの画像を待っている
    firstShown: false,
  };

  // ページの画像（ImageBitmap）: page → { bmp, w, h, cw, ch（中身の元の画素）, crop, full }
  const cache = new Map();
  const inflight = new Map(); // key → true
  const errors = new Set();
  const M = { // 計測
    fetch: [], decode: [], render: [], encode: [], wait: [], bytes: 0, requests: 0, stale: 0,
    flips: 0, hits: 0, misses: 0, dom: [], paint: [], missWait: [], pendingFlip: null,
  };

  $('viewer').hidden = false;
  $('title').textContent = B.title || '';
  $('version').textContent = fmt('app.version', { version: TV.version });
  slider.max = String(Math.max(1, S.n));

  // ------------------------------------------------------------ 寸法と並べ方

  const dpr = () => window.devicePixelRatio || 1;
  const viewSize = () => [scroller.clientWidth || 800, scroller.clientHeight || 600];
  const isCont = () => S.L && S.L.layout === 'continuous';

  function contentDims(p) {
    const c = cache.get(p);
    if (c && c.crop === S.settings.crop && c.cw > 0) return [c.cw, c.ch];
    const d = S.dims[p];
    return d ? d : DEFAULT_DIMS;
  }

  /** 余白の削除のときの白いパッド（S8b。R-058）: 中身の幅・高さに対する割合 [左右, 上下]（余白を切らないときは 0） */
  function padFrac() {
    const c = S.settings;
    if (!c.crop || !c.crop_pad) return [0, 0];
    return [Math.max(0, c.crop_pad.x || 0), Math.max(0, c.crop_pad.y || 0)];
  }
  /** 並べるときの 1 ページの大きさ（中身＋パッド） */
  function boxDims(p) {
    const [w, h] = contentDims(p);
    const [fx, fy] = padFrac();
    return [w * (1 + 2 * fx), h * (1 + 2 * fy)];
  }

  // 窓いっぱい（S8b。R-056）: 連続スクロールは窓の幅（'fill'）、ページは 1〜2 ページの全体を窓に（'fit'）
  const fillMode = () => (isCont() ? 'fill' : 'fit');
  const isFilled = () => S.zoom.mode === fillMode() || (!isCont() && S.zoom.mode === 'fill');

  function pageBytesEstimate() {
    const [vw, vh] = viewSize();
    const h = vh * dpr();
    const base = Math.min(vw * dpr(), h * 0.72) * h * 4;
    // 連続スクロールで窓の幅いっぱい（R-056）・幅に合わせるときは 1 ページが大きい（縦長のページを幅 0.7 と見積もる）。
    // 先読みの範囲を予算（48 MiB）から決め直すため
    if (S.L && isCont() && (S.zoom.mode === 'fill' || S.zoom.mode === 'width')) {
      const w = vw * dpr();
      return Math.round(Math.max(base, w * (w / 0.7) * 4));
    }
    return Math.round(base);
  }

  async function relayout() {
    const [vw, vh] = viewSize();
    S.L = await invoke('reader_layout', { sid: S.sid, width: vw, height: vh, pageBytes: pageBytesEstimate(), align: S.align });
    S.si = spreadOf(S.page);
    renderToolbar();
  }

  function spreadOf(page) {
    const sp = S.L.spreads;
    let lo = 0, hi = sp.length - 1;
    while (lo < hi) { // 最後のページが page 以上の最初の組み合わせ
      const mid = (lo + hi) >> 1;
      if (sp[mid][sp[mid].length - 1] < page) lo = mid + 1; else hi = mid;
    }
    return Math.max(0, lo);
  }

  /** 見開き・単ページの 1 組の配置（CSS の画素）。高さを揃えて横に並べる */
  function spreadGeom(si) {
    const pages = S.L.visual[si] || [];
    const ds = pages.map(boxDims);
    const aspects = ds.map(([w, h]) => w / Math.max(1, h));
    const A = aspects.reduce((s, a) => s + a, 0) || 0.7;
    const [vw, vh] = viewSize();
    const fitH = Math.min(vh, vw / A);
    let H;
    switch (S.zoom.mode) {
      case 'width': H = vw / A; break;
      case 'actual': H = ds[0] ? ds[0][1] / unit() : fitH; break;
      case 'custom': H = fitH * S.zoom.factor; break;
      default: H = fitH;
    }
    H = Math.max(40, H);
    const widths = aspects.map((a) => a * H);
    return { pages, H, widths, totalW: widths.reduce((s, w) => s + w, 0), fitH, srcH: ds[0] ? ds[0][1] : 0 };
  }

  /** 連続スクロールの配置（ページごとの位置と大きさ） */
  let CG = null;
  function contGeom() {
    const [vw, vh] = viewSize();
    // 窓いっぱい（R-056）は左右の余白なしで窓の幅に。ページの間は 4 px（白い背景でも影で境が分かる）
    const fill = S.zoom.mode === 'fill';
    const pad = fill ? 0 : 12, gap = fill ? 4 : 10;
    const xs = [], ys = [], ws = [], hs = [];
    let y = pad, maxW = 0;
    for (let p = 0; p < S.n; p++) {
      const [w, h] = boxDims(p);
      const a = w / Math.max(1, h);
      const fit = Math.min(vw - 2 * pad, (vh - 2 * pad) * a);
      let pw;
      switch (S.zoom.mode) {
        case 'fill': pw = vw; break;
        case 'width': pw = vw - 2 * pad; break;
        case 'actual': pw = w / unit(); break;
        case 'custom': pw = fit * S.zoom.factor; break;
        default: pw = fit;
      }
      pw = Math.max(20, pw);
      const ph = pw / a;
      ws.push(pw); hs.push(ph); ys.push(y);
      y += ph + gap;
      maxW = Math.max(maxW, pw);
    }
    const sheetW = Math.max(vw, maxW + 2 * pad);
    for (let p = 0; p < S.n; p++) xs.push((sheetW - ws[p]) / 2);
    CG = { xs, ys, ws, hs, sheetW, sheetH: y - gap + pad, pad };
    return CG;
  }

  function pageAtY(y) {
    if (!CG) return 0;
    let lo = 0, hi = S.n - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (CG.ys[mid] <= y) lo = mid; else hi = mid - 1;
    }
    return lo;
  }

  // ------------------------------------------------------------ 画像の要求

  function windowBounds() {
    if (!S.L) return [S.page, S.page];
    if (isCont()) {
      // 見えている範囲（上下に半画面の余裕）＋先読み（予算から決めた数）。窓いっぱい（R-056）では 1 ページが
      // 大きい（4K のページで 1 枚 33 MB）ので、先 1・前 0〜1 に絞られる（S8b の計測。docs/measurements.md）
      const vis = visibleRange();
      const a = vis.length ? Math.min(vis[0], S.page) : S.page;
      const b = vis.length ? Math.max(vis[vis.length - 1], S.page) : S.page;
      return [Math.max(0, a - Math.max(1, S.L.behind)), Math.min(S.n - 1, b + Math.max(1, S.L.ahead))];
    }
    const sp = S.L.spreads;
    const a = Math.max(0, S.si - S.L.behind), b = Math.min(sp.length - 1, S.si + S.L.ahead);
    return [sp[a][0], sp[b][sp[b].length - 1]];
  }

  function goodEnough(p, needW, needH) {
    const c = cache.get(p);
    if (!c || c.crop !== S.settings.crop) return false;
    return c.full || (c.w >= needW * 0.85 && c.h >= needH * 0.85) || (c.w >= needW * 0.85 && c.h >= needH * 0.5) || (c.h >= needH * 0.85 && c.w >= needW * 0.5);
  }

  function request(p, cssW, cssH) {
    if (p < 0 || p >= S.n || errors.has(p)) return;
    // パッドの分を除いた中身の大きさで描く（R-058）
    const [fx, fy] = padFrac();
    cssW /= 1 + 2 * fx;
    cssH /= 1 + 2 * fy;
    const w = Math.max(16, Math.ceil(cssW * dpr()));
    const h = Math.max(16, Math.ceil(cssH * dpr()));
    if (goodEnough(p, w, h)) return;
    const crop = S.settings.crop;
    const key = `${p}|${crop ? 1 : 0}`;
    const want = inflight.get(key);
    if (want && want.w >= w * 0.85 && want.h >= h * 0.85) return;
    const [lo, hi] = windowBounds();
    const seq = ++S.seq;
    const url = `${PAGE_BASE}${S.sid}/${p}?w=${w}&h=${h}&crop=${crop ? 1 : 0}&fmt=${WIRE}&cur=${S.page}&lo=${lo}&hi=${hi}&seq=${seq}`;
    inflight.set(key, { w, h, seq });
    M.requests++;
    const t0 = performance.now();
    fetch(url).then(async (res) => {
      if (res.status === 409) { M.stale++; return; }
      if (res.status === 404) return;
      if (!res.ok) { errors.add(p); drawCurrent(); return; }
      const hdr = (k) => parseFloat(res.headers.get(k) || 'NaN');
      let bmp, bw, bh;
      let tFetched;
      if (WIRE === 'rgba') {
        const buf = await res.arrayBuffer();
        tFetched = performance.now();
        const dv = new DataView(buf);
        bw = dv.getUint32(4, true); bh = dv.getUint32(8, true);
        bmp = await createImageBitmap(new ImageData(new Uint8ClampedArray(buf, 16, bw * bh * 4), bw, bh));
        M.bytes += buf.byteLength;
      } else {
        const blob = await res.blob();
        tFetched = performance.now();
        bmp = await createImageBitmap(blob);
        bw = bmp.width; bh = bmp.height;
        M.bytes += blob.size;
      }
      const t2 = performance.now();
      M.fetch.push(tFetched - t0); M.decode.push(t2 - tFetched);
      const r = hdr('X-Render-Ms'); if (!isNaN(r)) M.render.push(r);
      const e = hdr('X-Encode-Ms'); if (!isNaN(e)) M.encode.push(e);
      const wt = hdr('X-Wait-Ms'); if (!isNaN(wt)) M.wait.push(wt);
      const cw = hdr('X-Content-W'), ch = hdr('X-Content-H');
      const full = res.headers.get('X-Full') === '1';
      const xc = (res.headers.get('X-Crop') || '').split(',').map(Number);
      const frac = xc.length === 4 && xc.every((v) => isFinite(v)) ? { x: xc[0], y: xc[1], w: xc[2], h: xc[3] } : null;
      if (crop !== S.settings.crop) { bmp.close(); return; }
      const old = cache.get(p);
      if (old && old.bmp !== bmp) {
        // 小さい方を残さない（大きい画像が後から来たら入れ替える）
        if (old.crop === crop && old.w >= bw && old.h >= bh) { bmp.close(); return; }
        old.bmp.close();
      }
      const dimsChanged = !old || old.cw !== cw || old.ch !== ch;
      cache.set(p, { bmp, w: bw, h: bh, cw: isNaN(cw) ? bw : cw, ch: isNaN(ch) ? bh : ch, crop, full, frac });
      onArrive(p, dimsChanged && crop);
    }).catch((err) => {
      report(`js_error page_fetch p=${p} ${err}`);
    }).finally(() => {
      const cur = inflight.get(key);
      if (cur && cur.seq === seq) inflight.delete(key);
    });
  }

  function onArrive(p, aspectChanged) {
    if (isCont()) {
      if (aspectChanged) { const anchor = anchorOf(); relayCont(); restoreAnchor(anchor); }
      drawCont();
      return;
    }
    const cur = S.L.visual[S.si] || [];
    if (cur.includes(p)) drawCurrent();
  }

  /** 今の範囲の画像を、今に近い順（今の組 → 先 → 前）に求め、範囲の外の画像を捨てる */
  function prefetch() {
    if (!S.L) return;
    if (isCont()) {
      const [lo, hi] = windowBounds();
      const order = [];
      for (let p = S.page; p <= hi; p++) order.push(p);
      for (let p = S.page - 1; p >= lo; p--) order.push(p);
      for (const p of order) request(p, CG.ws[p], CG.hs[p]);
    } else {
      const sp = S.L.spreads;
      const order = [S.si];
      for (let k = 1; k <= S.L.ahead; k++) if (S.si + k < sp.length) order.push(S.si + k);
      for (let k = 1; k <= S.L.behind; k++) if (S.si - k >= 0) order.push(S.si - k);
      for (const si of order) {
        const g = spreadGeom(si);
        g.pages.forEach((p, i) => request(p, g.widths[i], g.H));
      }
    }
    evict();
  }

  function evict() {
    const [lo, hi] = windowBounds();
    const keep = new Set(isCont() ? visibleRange() : (S.L.visual[S.si] || []));
    for (const [p, c] of cache) {
      if ((p < lo || p > hi) && !keep.has(p)) { c.bmp.close(); cache.delete(p); }
    }
  }

  // ------------------------------------------------------------ 描画（ページ送り）

  const pagePool = [];
  function canvasFor(i) {
    while (pagePool.length <= i) {
      const c = document.createElement('canvas');
      c.className = 'pg';
      sheet.appendChild(c);
      pagePool.push(c);
    }
    return pagePool[i];
  }

  function paint(cv, p, cssX, cssY, cssW, cssH) {
    // パッド（R-058）は枠の内側に白く足す。PDF の文字・リンクの位置合わせ（placed）は中身の範囲
    const [fx, fy] = padFrac();
    const iw = cssW / (1 + 2 * fx), ih = cssH / (1 + 2 * fy);
    placed.set(p, { x: cssX + iw * fx, y: cssY + ih * fy, w: iw, h: ih });
    cv.style.left = cssX + 'px';
    cv.style.top = cssY + 'px';
    cv.style.width = cssW + 'px';
    cv.style.height = cssH + 'px';
    cv.hidden = false;
    const c = cache.get(p);
    if (!c || c.crop !== S.settings.crop) {
      if (cv.dataset.p !== String(p)) { cv.width = 1; cv.height = 1; cv.dataset.p = String(p); cv.dataset.b = ''; }
      cv.classList.add('blank');
      return false;
    }
    const id = `${p}|${c.w}x${c.h}|${c.crop}|${fx},${fy}`;
    if (cv.dataset.b !== id) {
      const pw = Math.round(c.w * (1 + 2 * fx)), ph = Math.round(c.h * (1 + 2 * fy));
      if (cv.width !== pw || cv.height !== ph) { cv.width = pw; cv.height = ph; }
      const ctx = cv.getContext('2d', { alpha: false });
      if (fx || fy) { ctx.fillStyle = '#ffffff'; ctx.fillRect(0, 0, pw, ph); }
      ctx.drawImage(c.bmp, Math.round(c.w * fx), Math.round(c.h * fy));
      cv.dataset.b = id;
      cv.dataset.p = String(p);
    }
    cv.classList.remove('blank');
    return true;
  }

  function allReady(si) {
    return (S.L.visual[si] || []).every((p) => { const c = cache.get(p); return (c && c.crop === S.settings.crop) || errors.has(p); });
  }

  /** 今の組み合わせを描く。画像が揃っていなければ（揃うまで前の絵を残して）false */
  function drawCurrent(force) {
    if (!S.L || isCont()) return false;
    if (!force && !allReady(S.si)) {
      S.pending = true;
      showMsg(S.firstShown ? '' : t('reader.loading'), 300);
      return false;
    }
    const g = spreadGeom(S.si);
    const [vw, vh] = viewSize();
    const sw = Math.max(vw, g.totalW), sh = Math.max(vh, g.H);
    sheet.style.width = sw + 'px';
    sheet.style.height = sh + 'px';
    let x = (sw - g.totalW) / 2;
    const y = (sh - g.H) / 2;
    let ok = true;
    placed.clear();
    g.pages.forEach((p, i) => { ok = paint(canvasFor(i), p, x, y, g.widths[i], g.H) && ok; x += g.widths[i]; });
    for (let i = g.pages.length; i < pagePool.length; i++) pagePool[i].hidden = true;
    if (H.placed) H.placed(placed);
    S.pending = false;
    const errs = g.pages.filter((p) => errors.has(p));
    showMsg(errs.length ? t('reader.pageError') : '');
    updateZoomLabel(g);
    scroller.classList.toggle('grab', sw > vw + 1 || sh > vh + 1);
    if (!S.firstShown && ok) {
      S.firstShown = true;
      sleep(3000).then(() => report('reader_malloc {malloc}'));
      afterNextPaint().then(() => report(`reader_first_page sid=${S.sid} page=${S.page} layout=${S.L.layout} wire=${WIRE} visibility=${document.visibilityState} dpr=${dpr()} view=${viewSize().join('x')} bmp=${g.pages.map((p) => { const c = cache.get(p); return c ? c.w + 'x' + c.h : '-'; }).join(',')}`));
    }
    if (M.pendingFlip && ok) {
      M.missWait.push(performance.now() - M.pendingFlip);
      M.pendingFlip = null;
    }
    return ok;
  }

  let msgTimer = null;
  function showMsg(text, delay) {
    clearTimeout(msgTimer);
    const el = $('msg');
    if (!text) { el.hidden = true; return; }
    msgTimer = setTimeout(() => { el.textContent = text; el.hidden = false; }, delay || 0);
  }

  // ------------------------------------------------------------ 描画（連続スクロール）

  const contPool = new Map(); // page → canvas
  const contSpare = []; // 使い回す canvas（見えなくなったページの分）
  function layoutSheetCont() {
    sheet.style.width = CG.sheetW + 'px';
    sheet.style.height = CG.sheetH + 'px';
  }
  /** 連続スクロールの配置を計算して当てる。窓いっぱいで、縦のスクロールバー（常に表示の設定）が出て窓の幅が
   *  減ったら、減った幅でもう一度（横にはみ出さない。R-056） */
  function relayCont() {
    contGeom();
    layoutSheetCont();
    if (S.zoom.mode === 'fill' && scroller.clientWidth < CG.sheetW - 0.5) {
      contGeom();
      layoutSheetCont();
    }
  }

  function visibleRange() {
    if (!CG) return [];
    const top = scroller.scrollTop, vh = scroller.clientHeight;
    const a = pageAtY(top - vh * 0.5), b = pageAtY(top + vh * 1.5);
    const out = [];
    for (let p = a; p <= b; p++) out.push(p);
    return out;
  }

  function drawCont() {
    if (!CG) return;
    const vis = visibleRange();
    const set = new Set(vis);
    placed.clear();
    // 見えなくなったページの canvas は使い回す（窓いっぱいの大きなページで、canvas の作り直しのたびに数十 MB の
    // 描画の領域を取り直すと、速いスクロールで WebContent のメモリが膨らんだ。S8b の計測）
    for (const [p, cv] of contPool) {
      if (set.has(p)) continue;
      contPool.delete(p);
      if (contSpare.length < 3) { cv.hidden = true; cv.dataset.p = ''; cv.dataset.b = ''; contSpare.push(cv); }
      else { cv.width = 1; cv.height = 1; cv.remove(); }
    }
    for (const p of vis) {
      let cv = contPool.get(p);
      if (!cv) {
        cv = contSpare.pop();
        if (!cv) { cv = document.createElement('canvas'); cv.className = 'pg'; sheet.appendChild(cv); }
        contPool.set(p, cv);
      }
      paint(cv, p, CG.xs[p], CG.ys[p], CG.ws[p], CG.hs[p]);
      request(p, CG.ws[p], CG.hs[p]);
    }
    if (H.placed) H.placed(placed);
    const g = { H: CG.hs[S.page], srcH: boxDims(S.page)[1] };
    updateZoomLabel(g);
    if (!S.firstShown && cache.has(S.page)) {
      S.firstShown = true;
      afterNextPaint().then(() => report(`reader_first_page sid=${S.sid} page=${S.page} layout=continuous wire=${WIRE} visibility=${document.visibilityState}`));
    }
  }

  function anchorOf() {
    if (!CG) return null;
    const p = pageAtY(scroller.scrollTop);
    return { p, f: (scroller.scrollTop - CG.ys[p]) / Math.max(1, CG.hs[p]) };
  }
  function restoreAnchor(a) {
    if (!a || !CG) return;
    scroller.scrollTop = CG.ys[a.p] + a.f * CG.hs[a.p];
  }

  function onContScroll() {
    if (!CG) return;
    const p = pageAtY(scroller.scrollTop + scroller.clientHeight * 0.3);
    if (p !== S.page) {
      S.page = p;
      updateIndicators();
      savePositionSoon();
      updateThumbCur();
    }
    drawCont();
    prefetch();
  }

  // ------------------------------------------------------------ 移動

  function render() {
    if (!S.L) return;
    if (isCont()) {
      for (const c of pagePool) c.hidden = true;
      const a = anchorOf();
      relayCont();
      if (a) restoreAnchor(a); else scroller.scrollTop = CG.ys[S.page];
      drawCont();
    } else {
      for (const [, cv] of contPool) { cv.width = 1; cv.height = 1; cv.remove(); }
      contPool.clear();
      for (const cv of contSpare.splice(0)) { cv.width = 1; cv.height = 1; cv.remove(); }
      CG = null;
      drawCurrent();
    }
    prefetch();
    updateIndicators();
    syncFillButton();
  }

  /** 組み合わせ si へ（ページ送り）。画像が揃っていればこの場で描いて true */
  function goSpread(si) {
    si = Math.max(0, Math.min(S.L.spreads.length - 1, si));
    if (si === S.si && S.firstShown) return true;
    S.si = si;
    S.page = S.L.spreads[si][0];
    updateIndicators();
    const shown = drawCurrent();
    // 拡大しているときは、右開きなら右上、左開きなら左上から読む
    scroller.scrollTop = 0;
    scroller.scrollLeft = S.settings.direction === 'rtl' ? scroller.scrollWidth : 0;
    prefetch();
    savePositionSoon();
    updateThumcurSoon();
    return shown;
  }

  function goPage(p) {
    p = Math.max(0, Math.min(S.n - 1, p));
    if (isCont()) {
      S.page = p;
      scroller.scrollTop = CG.ys[p] - CG.pad;
      onContScroll();
      return cache.has(p);
    }
    return goSpread(spreadOf(p));
  }

  function step(d) {
    if (!S.L) return false;
    if (isCont()) return goPage(S.page + d);
    return goSpread(S.si + d);
  }

  function updateIndicators() {
    let text;
    const sp = !isCont() && S.L && S.L.spreads[S.si] && S.L.spreads[S.si].length > 1 ? S.L.spreads[S.si] : null;
    if (H.indicator) {
      text = H.indicator(S.page, sp);
    } else if (sp) {
      text = fmt('reader.pageSpread', { first: sp[0] + 1, last: sp[sp.length - 1] + 1, count: S.n });
    } else {
      text = fmt('reader.page', { page: S.page + 1, count: S.n });
    }
    if (H.moved) H.moved();
    $('pageno').textContent = text;
    $('tb-page').textContent = text;
    renderNav();
    if (document.activeElement !== slider) slider.value = String(S.page + 1);
  }

  let saveTimer = null;
  function savePositionSoon() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(savePosition, 500);
  }
  function savePosition() {
    clearTimeout(saveTimer);
    let y = 0;
    if (isCont() && CG) y = Math.max(0, Math.min(1, (scroller.scrollTop - CG.ys[S.page]) / Math.max(1, CG.hs[S.page])));
    invoke('reader_save_position', { sid: S.sid, page: S.page, y }).catch(() => {});
  }
  window.addEventListener('pagehide', savePosition);

  // ------------------------------------------------------------ 拡大縮小（R-030）

  function currentH() {
    if (isCont()) return CG ? CG.hs[S.page] : 0;
    return spreadGeom(S.si).H;
  }
  function fitH() {
    if (isCont()) {
      const [vw, vh] = viewSize();
      const [w, h] = boxDims(S.page);
      const a = w / Math.max(1, h);
      return Math.min(vw - 24, (vh - 24) * a) / a;
    }
    return spreadGeom(S.si).fitH;
  }

  function setZoom(mode, factor, anchor, opts) {
    const vw = scroller.clientWidth, vh = scroller.clientHeight;
    const ax = anchor ? anchor[0] : vw / 2, ay = anchor ? anchor[1] : vh / 2;
    const oldW = sheet.offsetWidth || 1, oldH = sheet.offsetHeight || 1;
    const rx = (scroller.scrollLeft + ax) / oldW, ry = (scroller.scrollTop + ay) / oldH;
    S.zoom = { mode, factor: Math.max(0.1, Math.min(16, factor || 1)) };
    if (isCont()) {
      relayCont();
      scroller.scrollTop = ry * CG.sheetH - ay;
      scroller.scrollLeft = rx * CG.sheetW - ax;
      drawCont();
    } else {
      drawCurrent(true);
      scroller.scrollLeft = rx * sheet.offsetWidth - ax;
      scroller.scrollTop = ry * sheet.offsetHeight - ay;
    }
    clearTimeout(zoomTimer);
    zoomTimer = setTimeout(prefetch, 120); // 拡大に合う解像度で描き直す（止まってから）
    // ほかの拡大（⌘+／⌘-／⌘0／ピンチ・連続スクロールの ⌘9）を選んだら、窓いっぱいは切れる（本ごとの設定も切る）
    if (!(opts && opts.keepFill) && S.settings.fill && !isFilled()) persistFill(false);
    syncFillButton();
  }
  let zoomTimer = null;

  // ------------------------------------------------------------ 窓いっぱい（S8b。R-056）

  async function persistFill(on) {
    try {
      S.settings = await invoke('reader_save_settings', { sid: S.sid, patch: { fill: on } });
    } catch (e) { report(`js_error fill ${e}`); }
    syncFillButton();
  }
  function syncFillButton() {
    const b = $('btn-fill');
    const on = !!S.L && isFilled();
    b.classList.toggle('on', on);
    b.setAttribute('aria-pressed', on ? 'true' : 'false');
    const tip = on ? t('reader.tb.fillOn')
      : t(isCont() ? 'reader.tb.fillOffContinuous' : (S.L && S.L.layout === 'spread' ? 'reader.tb.fillOffSpread' : 'reader.tb.fillOffPage'));
    b.title = tip;
  }
  function toggleFill() {
    if (!S.L) return;
    if (isFilled()) {
      // 前の拡大へ戻す（無ければ、連続スクロールは 1 ページの全体、ページは実際のサイズ）
      const back = S.preFill && S.preFill.mode !== fillMode() && S.preFill.mode !== 'fill' ? S.preFill
        : (isCont() ? { mode: 'fit', factor: 1 } : { mode: 'actual', factor: 1 });
      S.preFill = null;
      setZoom(back.mode, back.factor, null, { keepFill: true });
      persistFill(false);
    } else {
      S.preFill = { ...S.zoom };
      setZoom(fillMode(), 1, null, { keepFill: true });
      persistFill(true);
    }
    // 1 ページの大きさが変わるので、先読みの範囲を決め直す
    relayout().then(() => prefetch()).catch(() => {});
  }
  /** 並べ方が変わったとき: 窓いっぱいなら新しい並べ方の窓いっぱいに */
  function applyFillForLayout() {
    if (S.settings.fill) S.zoom = { mode: fillMode(), factor: 1 };
    else if (S.zoom.mode === 'fill' && !isCont()) S.zoom = { mode: 'fit', factor: 1 };
  }
  $('btn-fill').addEventListener('click', toggleFill);

  // ------------------------------------------------------------ ページを進む／戻る（S8b。R-059）

  /** 1 ページ送り: 見開きでは組み合わせを 1 ページずらす（Rust の spreads_aligned）。ほかは 1 ページ */
  async function stepOne(d) {
    if (!S.L) return;
    if (S.L.layout !== 'spread') { step(d); return; }
    const cur = S.L.spreads[S.si] || [S.page];
    const target = cur[0] + d;
    if (target < 0 || target >= S.n) return;
    S.align = target;
    S.page = target;
    await relayout();
    const si = spreadOf(target);
    S.si = -1;
    goSpread(si);
  }
  function canGo(d, one) {
    if (!S.L) return false;
    if (isCont()) return S.page + d >= 0 && S.page + d < S.n;
    if (one && S.L.layout === 'spread') { const f = (S.L.spreads[S.si] || [S.page])[0] + d; return f >= 0 && f < S.n; }
    return S.si + d >= 0 && S.si + d < S.L.spreads.length;
  }
  function renderNav() {
    if (!S.L) return;
    const spread = S.L.layout === 'spread';
    const left = S.L.arrow_left, right = S.L.arrow_right; // 読む順で進む量（右開きは ← が次）
    const tip = (d, one) => t(spread ? (one ? (d > 0 ? 'reader.nav.next1' : 'reader.nav.prev1') : (d > 0 ? 'reader.nav.next2' : 'reader.nav.prev2'))
      : (d > 0 ? 'reader.nav.next' : 'reader.nav.prev'));
    for (const [id, d, one] of [['nav-l2', left, false], ['nav-l1', left, true], ['nav-r1', right, true], ['nav-r2', right, false]]) {
      const b = $(id);
      if (!one) b.hidden = !spread;
      const s = tip(d, one);
      if (b.title !== s) { b.title = s; b.setAttribute('aria-label', s); }
      b.disabled = !canGo(d, one);
    }
  }
  $('nav-l2').addEventListener('click', () => step(S.L.arrow_left));
  $('nav-r2').addEventListener('click', () => step(S.L.arrow_right));
  $('nav-l1').addEventListener('click', () => stepOne(S.L.arrow_left));
  $('nav-r1').addEventListener('click', () => stepOne(S.L.arrow_right));

  // ------------------------------------------------------------ クロップのパッド（S8b。R-058）

  const padPop = $('pad-pop');
  function renderPad() {
    const b = $('btn-pad');
    b.hidden = !S.settings.crop;
    const p = S.settings.crop_pad || { x: 0, y: 0 };
    b.classList.toggle('on', !padPop.hidden || !!(p.x || p.y));
    const x = Math.round((p.x || 0) * 1000) / 10, y = Math.round((p.y || 0) * 1000) / 10;
    if (document.activeElement !== $('pad-x')) $('pad-x').value = String(x);
    if (document.activeElement !== $('pad-y')) $('pad-y').value = String(y);
    $('pad-x-val').textContent = fmt('reader.pad.value', { percent: x });
    $('pad-y-val').textContent = fmt('reader.pad.value', { percent: y });
    if (!S.settings.crop && !padPop.hidden) togglePad(false);
  }
  function togglePad(open) {
    const b = $('btn-pad');
    open = open != null ? open : padPop.hidden;
    if (open) {
      const br = b.getBoundingClientRect(), body = $('body').getBoundingClientRect();
      padPop.style.left = Math.max(8, Math.min(body.width - 244, br.left - body.left - 100)) + 'px';
    }
    padPop.hidden = !open;
    b.setAttribute('aria-expanded', open ? 'true' : 'false');
    renderPad();
  }
  let padRaf = 0;
  function padLive() {
    const x = Number($('pad-x').value) / 100, y = Number($('pad-y').value) / 100;
    S.settings = { ...S.settings, crop_pad: { x, y } };
    renderPad();
    if (!padRaf) padRaf = requestAnimationFrameOrNow(() => { padRaf = 0; render(); }) || 1;
  }
  async function padSave() {
    const x = Number($('pad-x').value) / 100, y = Number($('pad-y').value) / 100;
    try {
      S.settings = await invoke('reader_save_settings', { sid: S.sid, patch: { crop_pad: { x, y } } });
    } catch (e) { report(`js_error crop_pad ${e}`); }
    renderPad();
    render();
  }
  $('btn-pad').addEventListener('click', () => togglePad());
  for (const id of ['pad-x', 'pad-y']) {
    $(id).addEventListener('input', padLive);
    $(id).addEventListener('change', padSave);
  }
  $('pad-reset').addEventListener('click', () => { $('pad-x').value = '0'; $('pad-y').value = '0'; padLive(); padSave(); });
  document.addEventListener('mousedown', (e) => {
    if (!padPop.hidden && !padPop.contains(e.target) && !$('btn-pad').contains(e.target)) togglePad(false);
  }, true);

  function zoomBy(mult, anchor) {
    const f = currentH() / Math.max(1, fitH());
    setZoom('custom', f * mult, anchor);
  }

  function updateZoomLabel(g) {
    const pct = g && g.srcH ? Math.round((g.H * unit()) / g.srcH * 100) : 100;
    $('zoom-pct').textContent = fmt('reader.zoom', { percent: pct });
  }

  // トラックパッドのピンチ（WebKit の gesture イベント。Chromium 系は ctrl＋ホイール）
  let pinch = null;
  scroller.addEventListener('gesturestart', (e) => {
    e.preventDefault();
    const r = scroller.getBoundingClientRect();
    pinch = { x: e.clientX - r.left, y: e.clientY - r.top, ox: scroller.scrollLeft + (e.clientX - r.left), oy: scroller.scrollTop + (e.clientY - r.top) };
    sheet.style.transformOrigin = `${pinch.ox}px ${pinch.oy}px`;
  });
  scroller.addEventListener('gesturechange', (e) => {
    e.preventDefault();
    if (pinch) sheet.style.transform = `scale(${e.scale})`;
  });
  scroller.addEventListener('gestureend', (e) => {
    e.preventDefault();
    sheet.style.transform = '';
    if (pinch) zoomBy(e.scale, [pinch.x, pinch.y]);
    pinch = null;
  });
  scroller.addEventListener('wheel', (e) => {
    if (!e.ctrlKey) return;
    e.preventDefault();
    const r = scroller.getBoundingClientRect();
    zoomBy(Math.exp(-e.deltaY * 0.01), [e.clientX - r.left, e.clientY - r.top]);
  }, { passive: false });

  // 拡大中のドラッグでの移動。動かさずに離したら、窓の左右のクリックでめくる
  let drag = null;
  scroller.addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    // PDF: 文字の上なら選択（ui/pdf.js が受け持つ）
    if (H.down && H.down(e)) { drag = null; return; }
    drag = { x: e.clientX, y: e.clientY, sl: scroller.scrollLeft, st: scroller.scrollTop, moved: false };
  });
  window.addEventListener('mousemove', (e) => {
    if (S.fs) peek(e.clientY);
    if (!drag) { if (H.move) H.move(e); return; }
    const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
    if (!drag.moved && Math.abs(dx) + Math.abs(dy) < 4) return;
    if (!drag.moved && !scroller.classList.contains('grab')) return;
    drag.moved = true;
    scroller.classList.add('grabbing');
    scroller.scrollLeft = drag.sl - dx;
    scroller.scrollTop = drag.st - dy;
  });
  window.addEventListener('mouseup', (e) => {
    if (!drag) return;
    const d = drag;
    drag = null;
    scroller.classList.remove('grabbing');
    if (d.moved || e.button !== 0 || !S.L) return;
    // PDF: リンク・注釈を押した、選択を解いた
    if (H.click && H.click(e)) return;
    const r = scroller.getBoundingClientRect();
    const x = (e.clientX - r.left) / Math.max(1, r.width);
    if (x < 0.3) step(S.L.arrow_left);
    else if (x > 0.7) step(S.L.arrow_right);
  });

  // ------------------------------------------------------------ キー

  function canScroll(dir) {
    if (dir > 0) return scroller.scrollTop + scroller.clientHeight < scroller.scrollHeight - 2;
    return scroller.scrollTop > 2;
  }

  document.addEventListener('keydown', (e) => {
    if (!S.L) return;
    if (e.key === 'Escape' && !padPop.hidden) { e.preventDefault(); togglePad(false); scroller.focus({ preventScroll: true }); return; }
    if (H.key && H.key(e)) return;
    if (e.target === slider && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) return;
    if (e.target && e.target !== slider && /^(input|textarea)$/i.test(e.target.localName)) return;
    if (e.metaKey) {
      if (e.key === '=' || e.key === '+' || e.key === ';') { e.preventDefault(); zoomBy(1.25); }
      else if (e.key === '-') { e.preventDefault(); zoomBy(0.8); }
      else if (e.key === '0') { e.preventDefault(); setZoom('actual', 1); }
      else if (e.key === '9') { e.preventDefault(); setZoom('fit', 1); }
      return;
    }
    if (e.ctrlKey || e.altKey) return;
    const cont = isCont();
    switch (e.key) {
      case 'ArrowLeft': e.preventDefault(); step(S.L.arrow_left); break;
      case 'ArrowRight': e.preventDefault(); step(S.L.arrow_right); break;
      case ' ':
        e.preventDefault();
        if (cont) scroller.scrollBy(0, (e.shiftKey ? -1 : 1) * scroller.clientHeight * 0.9);
        else step(e.shiftKey ? -1 : 1);
        break;
      case 'PageDown': e.preventDefault(); if (cont) scroller.scrollBy(0, scroller.clientHeight * 0.9); else step(1); break;
      case 'PageUp': e.preventDefault(); if (cont) scroller.scrollBy(0, -scroller.clientHeight * 0.9); else step(-1); break;
      case 'Home': e.preventDefault(); goPage(0); break;
      case 'End': e.preventDefault(); goPage(S.n - 1); break;
      case 'ArrowDown':
        if (cont) return; // そのままスクロール
        e.preventDefault();
        if (canScroll(1)) scroller.scrollBy(0, scroller.clientHeight * 0.15); else step(1);
        break;
      case 'ArrowUp':
        if (cont) return;
        e.preventDefault();
        if (canScroll(-1)) scroller.scrollBy(0, -scroller.clientHeight * 0.15); else step(-1);
        break;
      default:
    }
  });

  // ------------------------------------------------------------ 設定（本ごとに Rust が書く）

  async function setSettings(patch) {
    const before = S.settings;
    S.settings = await invoke('reader_save_settings', { sid: S.sid, patch });
    if (before.crop !== S.settings.crop) {
      for (const [, c] of cache) c.bmp.close();
      cache.clear();
      errors.clear();
    }
    await relayout();
    if (patch.layout != null) {
      applyFillForLayout();
      if (S.settings.fill && isCont()) await relayout(); // 先読みの範囲（1 ページの大きさ）を決め直す
    }
    render();
  }

  function renderToolbar() {
    const lay = S.settings.layout || 'auto';
    for (const k of ['continuous', 'single', 'spread', 'auto']) $('lay-' + k).classList.toggle('on', lay === k);
    $('btn-dir').textContent = t('reader.dir.' + S.settings.direction);
    // 右開きではページのスライダーも右から左へ進む（一般的なコミックビューワーに合わせる）
    slider.dir = S.settings.direction === 'rtl' ? 'rtl' : 'ltr';
    $('btn-crop').classList.toggle('on', !!S.settings.crop);
    $('btn-thumbs').classList.toggle('on', !!S.side);
    renderPad();
    renderNav();
    syncFillButton();
  }

  for (const k of ['continuous', 'single', 'spread', 'auto']) {
    $('lay-' + k).addEventListener('click', () => setSettings({ layout: k }));
  }
  $('btn-dir').addEventListener('click', () => setSettings({ direction: S.settings.direction === 'rtl' ? 'ltr' : 'rtl' }));
  $('btn-crop').addEventListener('click', () => setSettings({ crop: !S.settings.crop }));
  $('zoom-in').addEventListener('click', () => zoomBy(1.25));
  $('zoom-out').addEventListener('click', () => zoomBy(0.8));
  $('zoom-fit').addEventListener('click', () => setZoom('fit', 1));
  $('btn-thumbs').addEventListener('click', () => setSide(S.side ? null : S.lastSide));
  for (const b of document.querySelectorAll('#toolbar button')) b.addEventListener('mouseup', () => setTimeout(() => scroller.focus({ preventScroll: true }), 0));

  slider.addEventListener('input', () => goPage(Number(slider.value) - 1));
  slider.addEventListener('change', () => scroller.focus({ preventScroll: true }));

  listen('menu', (ev) => {
    const id = ev.payload;
    if (H.menu && H.menu(id)) return;
    if (id.startsWith('r-layout-')) setSettings({ layout: id.slice(9) });
    else if (id === 'r-dir-rtl') setSettings({ direction: 'rtl' });
    else if (id === 'r-dir-ltr') setSettings({ direction: 'ltr' });
    else if (id === 'r-cover') { S.align = null; setSettings({ cover_single: !S.settings.cover_single }); }
    else if (id === 'r-crop') setSettings({ crop: !S.settings.crop });
    else if (id === 'r-zoom-actual') setZoom('actual', 1);
    else if (id === 'r-zoom-fit') setZoom('fit', 1);
    else if (id === 'r-zoom-width') setZoom('width', 1);
    else if (id === 'r-zoom-in') zoomBy(1.25);
    else if (id === 'r-zoom-out') zoomBy(0.8);
    else if (id === 'r-thumbs') setSide(S.side === 'thumbs' ? null : 'thumbs');
    else if (id === 'r-next') step(1);
    else if (id === 'r-prev') step(-1);
    else if (id === 'r-first') goPage(0);
    else if (id === 'r-last') goPage(S.n - 1);
  });

  // ------------------------------------------------------------ サムネール（プレビューのサイドバー。仮想スクロール）

  const TH_H = 186;
  const thumbItems = new Map(); // page → element
  /** サイドバー（プレビューと同じく、サムネール・目次（PDF）・検索の結果（PDF）を切り替える） */
  function setSide(mode) {
    const wasOpen = !!S.side;
    S.side = mode || null;
    if (S.side) S.lastSide = S.side === 'search' ? S.lastSide : S.side;
    S.thumbs = S.side === 'thumbs';
    $('side').hidden = !S.side;
    thumbsEl.hidden = !S.thumbs;
    renderToolbar();
    invoke('reader_thumbs', { shown: !!S.side, side: S.side }).catch(() => {});
    if (S.thumbs) {
      thumbsSpacer.style.height = S.n * TH_H + 'px';
      thumbsEl.scrollTop = Math.max(0, S.page * TH_H - thumbsEl.clientHeight / 2 + TH_H / 2);
      drawThumbs();
    } else {
      for (const [, el] of thumbItems) el.remove();
      thumbItems.clear();
    }
    if (H.side) H.side(S.side);
    // サイドバーを出し入れしたときだけ、本文の幅が変わる
    if (wasOpen !== !!S.side) requestAnimationFrameOrNow(() => { render(); });
  }
  function toggleThumbs(force) { setSide((force != null ? force : !S.thumbs) ? 'thumbs' : null); }

  function drawThumbs() {
    if (!S.thumbs) return;
    const top = thumbsEl.scrollTop, h = thumbsEl.clientHeight;
    const a = Math.max(0, Math.floor(top / TH_H) - 3), b = Math.min(S.n - 1, Math.ceil((top + h) / TH_H) + 3);
    for (const [p, el] of thumbItems) if (p < a || p > b) { el.remove(); thumbItems.delete(p); }
    const seq = ++S.seq;
    const cur = new Set(isCont() ? [S.page] : (S.L ? S.L.spreads[S.si] : [S.page]));
    for (let p = a; p <= b; p++) {
      let el = thumbItems.get(p);
      if (!el) {
        el = document.createElement('div');
        el.className = 'th';
        el.style.top = p * TH_H + 'px';
        el.style.height = TH_H + 'px';
        const box = document.createElement('div');
        box.className = 'box';
        const img = document.createElement('img');
        img.className = 'loading';
        img.decoding = 'async';
        img.alt = '';
        img.onload = () => img.classList.remove('loading');
        img.src = `${PAGE_BASE}${S.sid}/${p}?w=240&h=300&crop=${S.settings.crop ? 1 : 0}&fmt=jpeg&pri=thumb&cur=${p}&lo=${a}&hi=${b}&seq=${seq}`;
        box.appendChild(img);
        const num = document.createElement('div');
        num.className = 'num';
        num.textContent = H.label ? H.label(p) : String(p + 1);
        el.append(box, num);
        el.addEventListener('click', () => { goPage(p); scroller.focus({ preventScroll: true }); });
        thumbsSpacer.appendChild(el);
        thumbItems.set(p, el);
      }
      el.classList.toggle('cur', cur.has(p));
      // ページラベル（PDF）は裏で読むので、読めたら付け直す
      const label = H.label ? H.label(p) : String(p + 1);
      if (el.lastChild.textContent !== label) el.lastChild.textContent = label;
    }
  }
  thumbsEl.addEventListener('scroll', () => requestAnimationFrameOrNow(drawThumbs));

  function updateThumbCur() {
    if (!S.thumbs) return;
    const cur = new Set(isCont() ? [S.page] : S.L.spreads[S.si]);
    for (const [p, el] of thumbItems) el.classList.toggle('cur', cur.has(p));
    const y = S.page * TH_H;
    if (y < thumbsEl.scrollTop || y + TH_H > thumbsEl.scrollTop + thumbsEl.clientHeight) {
      thumbsEl.scrollTop = Math.max(0, y - thumbsEl.clientHeight / 2 + TH_H / 2);
      drawThumbs();
    }
  }
  let thumbTimer = null;
  function updateThumcurSoon() {
    if (!S.thumbs) return;
    clearTimeout(thumbTimer);
    thumbTimer = setTimeout(updateThumbCur, 60);
  }

  function requestAnimationFrameOrNow(f) {
    if (document.visibilityState === 'hidden') setTimeout(f, 0); else requestAnimationFrame(f);
  }

  // ------------------------------------------------------------ 全画面（R-013）

  function setFullscreen(on) {
    S.fs = on;
    document.body.classList.toggle('fs', on);
    document.body.classList.remove('peek');
    requestAnimationFrameOrNow(() => render());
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
  listen('fullscreen', (ev) => { if (!!ev.payload !== S.fs) setFullscreen(!!ev.payload); });

  // ------------------------------------------------------------ 窓の大きさ・寸法の読み終わり

  let resizeTimer = null;
  window.addEventListener('resize', () => {
    if (!S.L) return;
    if (!isCont()) drawCurrent(true); // まずは今の画像を引き伸ばして
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(async () => { await relayout(); render(); }, 100);
  });
  listen('reader-dims', async () => {
    const [dims] = await invoke('reader_dims', { sid: S.sid });
    S.dims = dims;
    await relayout();
    render();
    report(`reader_dims_done sid=${S.sid} spreads=${S.L.spreads.length}`);
  });
  scroller.addEventListener('scroll', () => { if (isCont()) requestAnimationFrameOrNow(onContScroll); });

  // ------------------------------------------------------------ 計測（TERAVIEWER_AUTOFLIP。アプリ内のタイマー）

  listen('autoflip', () => {
    M.flips++;
    const t0 = performance.now();
    const before = isCont() ? S.page : S.si;
    const shown = step(1);
    const after = isCont() ? S.page : S.si;
    if (after === before) return; // 最後まで来た
    if (shown) {
      M.hits++;
      M.dom.push(performance.now() - t0);
      if (document.visibilityState === 'visible') afterNextPaint().then(() => M.paint.push(performance.now() - t0));
    } else {
      M.misses++;
      M.pendingFlip = t0;
    }
  });
  listen('autoflip-end', async (ev) => {
    const deadline = performance.now() + 8000;
    while ((S.pending || M.pendingFlip) && performance.now() < deadline) await sleep(50);
    const last = isCont() ? S.n - 1 : S.L.spreads.length - 1;
    const pos = isCont() ? S.page : S.si;
    const expected = Math.min(last, M.startPos + ev.payload);
    let cached = 0, bytes = 0;
    for (const [, c] of cache) { cached++; bytes += c.w * c.h * 4; }
    report('autoflip_malloc {malloc}');
    report('autoflip_done ' + JSON.stringify({
      n: ev.payload, received: M.flips, pos, expected, ok: pos === expected, hits: M.hits, misses: M.misses,
      dom: stats(M.dom), paint: stats(M.paint), missWait: stats(M.missWait),
      fetch: stats(M.fetch), decode: stats(M.decode), render: stats(M.render), encode: stats(M.encode), wait: stats(M.wait),
      requests: M.requests, stale: M.stale, mb: +(M.bytes / 1048576).toFixed(1), cached, cachedMb: +(bytes / 1048576).toFixed(1),
      layout: S.L.layout, wire: WIRE, visibility: document.visibilityState, dpr: dpr(), view: viewSize(),
    }));
  });

  // ------------------------------------------------------------ PDF（S8。ui/pdf.js へのつなぎ目）

  const V = {
    S, H, B, cache, placed, scroller, sheet, isCont, goPage, step, render, drawCurrent, setSide, updateIndicators, drawThumbs,
    viewSize, dpr, unit, contGeom: () => CG, spreadGeom, setZoom, relayout,
    redraw() { for (const [, c] of cache) c.bmp.close(); cache.clear(); errors.clear(); render(); },
  };
  if (PDF) startPdf(V);

  // ------------------------------------------------------------ 画面の中の確認（S8b。TERAVIEWER_READER=uitest=1）
  // 合成の OS のキー・マウスは送らず、ツールバーのボタンの click と関数を画面の中で呼び、並べ方の数で確かめる

  async function uiTest() {
    const out = {};
    const settle = async (ms) => {
      const t0 = performance.now();
      while (S.pending && performance.now() - t0 < 5000) await sleep(30);
      await sleep(ms || 80);
    };
    const click = (id) => $(id).click();
    try {
      // 1. 連続スクロール: 窓の幅いっぱい（R-056）
      await setSettings({ layout: 'continuous' }); await settle(300);
      if (isFilled()) { toggleFill(); await sleep(250); }
      const offW = CG.ws[S.page];
      click('btn-fill'); await sleep(350);
      const vw = viewSize()[0];
      out.contFill = { on: isFilled(), pageW: Math.round(CG.ws[S.page]), viewW: vw, offW: Math.round(offW), saved: !!S.settings.fill, pressed: $('btn-fill').getAttribute('aria-pressed') };
      out.contFill.ok = out.contFill.on && Math.abs(CG.ws[S.page] - vw) < 1 && offW < vw - 1 && out.contFill.saved;
      // ⌘+ と同じ拡大を選ぶと窓いっぱいは切れ、本ごとの設定も切れる
      zoomBy(1.25); await sleep(350);
      out.zoomOff = { on: isFilled(), saved: !!S.settings.fill };
      out.zoomOff.ok = !out.zoomOff.on && !out.zoomOff.saved;
      // 2. 見開き: 2 ページの全体が窓に収まる
      await setSettings({ layout: 'spread' }); await settle(300);
      if (!isFilled()) { click('btn-fill'); await sleep(300); }
      const g = spreadGeom(S.si); const [w2, h2] = viewSize();
      out.spreadFill = { on: isFilled(), H: Math.round(g.H), totalW: Math.round(g.totalW), view: [w2, h2] };
      out.spreadFill.ok = isFilled() && g.H <= h2 + 1 && g.totalW <= w2 + 1 && (Math.abs(g.H - h2) < 1 || Math.abs(g.totalW - w2) < 1);
      // 3. 進む／戻る（R-059）: 2 ページ・1 ページ（組み合わせを 1 ページずらす）
      goPage(0); await settle(200);
      const fwdLeft = S.L.arrow_left > 0;
      const fwd1 = fwdLeft ? 'nav-l1' : 'nav-r1', fwd2 = fwdLeft ? 'nav-l2' : 'nav-r2', back1 = fwdLeft ? 'nav-r1' : 'nav-l1';
      const s0 = [...S.L.spreads[S.si]];
      click(fwd2); await settle(200); const s1 = [...S.L.spreads[S.si]];
      click(fwd1); await sleep(400); await settle(200); const s2 = [...S.L.spreads[S.si]];
      click(back1); await sleep(400); await settle(200); const s3 = [...S.L.spreads[S.si]];
      out.nav = { s0, s1, s2, s3, dir: S.settings.direction, fwd1, tipFwd1: $(fwd1).title, tipFwd2: $(fwd2).title };
      out.nav.ok = s1[0] === s0[s0.length - 1] + 1 && s2[0] === s1[0] + 1 && s3[0] === s2[0] - 1 && !$('nav-l2').hidden;
      await setSettings({ layout: 'single' }); await settle(200);
      const p0 = S.page; click(fwd1); await settle(200);
      out.navSingle = { hidden2: $('nav-l2').hidden && $('nav-r2').hidden, moved: S.page - p0 };
      out.navSingle.ok = out.navSingle.hidden2 && out.navSingle.moved === 1;
      // 4. クロップのパッド（R-058）: 中身の周りに白い枠。PDF の位置合わせは中身の範囲
      await setSettings({ crop: true }); await settle(500);
      togglePad(true);
      $('pad-x').value = '10'; $('pad-y').value = '5';
      $('pad-x').dispatchEvent(new Event('input')); $('pad-x').dispatchEvent(new Event('change'));
      await sleep(500); await settle(200);
      const pl = placed.get(S.page); const cv = pagePool[0];
      const box = { w: parseFloat(cv.style.width), h: parseFloat(cv.style.height) };
      out.pad = { inner: pl && [Math.round(pl.w), Math.round(pl.h)], box: [Math.round(box.w), Math.round(box.h)], saved: S.settings.crop_pad, popOpen: !padPop.hidden };
      out.pad.ok = !!pl && Math.abs(pl.w * 1.2 - box.w) < 1.5 && Math.abs(pl.h * 1.1 - box.h) < 1.5 && Math.abs(S.settings.crop_pad.x - 0.1) < 1e-9;
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
      out.padClose = { ok: padPop.hidden };
    } catch (e) {
      out.error = { ok: false, message: String(e) };
    }
    out.ok = Object.values(out).every((v) => v && v.ok);
    report('reader_uitest ' + JSON.stringify(out));
  }

  // ------------------------------------------------------------ 開始

  (async () => {
    report(`reader_dom_ready sid=${S.sid} pages=${S.n} visibility=${document.visibilityState}`);
    const RX = parseDebug(env.reader); // 確認用（TERAVIEWER_READER。S8b）
    if (env.layout && env.layout !== (S.settings.layout || 'auto')) {
      S.settings = await invoke('reader_save_settings', { sid: S.sid, patch: { layout: env.layout } });
    }
    if (env.crop != null && env.crop !== S.settings.crop) {
      S.settings = await invoke('reader_save_settings', { sid: S.sid, patch: { crop: env.crop } });
    }
    if (RX.pad) {
      const [x, y] = RX.pad.split(':').map((v) => Number(v) / 100);
      S.settings = await invoke('reader_save_settings', { sid: S.sid, patch: { crop_pad: { x: x || 0, y: y || 0 } } });
    }
    if (RX.fill != null) S.settings = await invoke('reader_save_settings', { sid: S.sid, patch: { fill: RX.fill === '1' } });
    if (env.zoom) {
      const z = env.zoom;
      if (z === 'fit' || z === 'width' || z === 'actual') S.zoom = { mode: z, factor: 1 };
      else if (!isNaN(parseFloat(z))) S.zoom = { mode: 'custom', factor: parseFloat(z) };
    }
    await relayout();
    if (S.settings.fill && !env.zoom) {
      S.zoom = { mode: fillMode(), factor: 1 };
      if (isCont()) await relayout(); // 先読みの範囲を窓いっぱいの 1 ページの大きさで決め直す
    }
    S.si = spreadOf(S.page);
    S.page = isCont() ? S.page : S.L.spreads[S.si][0];
    M.startPos = isCont() ? S.page : S.si;
    if (env.thumbs) toggleThumbs(true);
    if (env.fullscreen_ui) { S.fs = true; document.body.classList.add('fs', 'fs-instant'); }
    render();
    if (isCont() && B.start_y && CG) scroller.scrollTop = CG.ys[S.page] + B.start_y * CG.hs[S.page];
    scroller.focus({ preventScroll: true });
    if (RX.padpop) togglePad(true);
    if (env.contrast) {
      await sleep(1500);
      report('contrast_reader ' + JSON.stringify(checkContrast(['#title', '#tb-page', '#pageno', '.version', '#btn-dir', '#zoom-pct', '.th .num',
        '.pad-title', '.pad-label', '.pad-val', '.pad-note', '#pad-reset',
        '#btn-back', '.side-seg button', '#side-head-note', '#side-progress', '.toc-label', '.toc-page', '.hit-ch', '.hit-tx', '#ann-kind', '#ann-meta', '#ann-body'])));
    }
    if (env.snapshot_steps) for (let i = 0; i < env.snapshot_steps; i++) step(1);
    if (RX.shift) { const k = Number(RX.shift) || 0; for (let i = 0; i < Math.abs(k); i++) await stepOne(k > 0 ? 1 : -1); }
    if (RX.uitest) await uiTest();
    if (env.snapshot_delay_ms != null && TV.env.snapshot_delay_ms > 0 && TV.env.measure) {
      // 確認用（TERAVIEWER_SNAPSHOT）: 描き終わるのを待って撮る。Rust が env の撮る先を持つ
      const t0 = performance.now();
      while ((S.pending || !S.firstShown) && performance.now() - t0 < 10000) await sleep(50);
      await sleep(env.snapshot_delay_ms);
      invoke('debug_snapshot').then((p) => report(`snapshot_done ok=1 path=${p}`)).catch((e) => report(`snapshot_done ok=0 ${e}`));
    }
  })().catch((e) => report(`js_error reader_start ${e}`));
}

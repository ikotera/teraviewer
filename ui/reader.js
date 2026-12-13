// 読書の窓（S6。画像の本: 単体の画像・フォルダ・zip・rar。参照アプリ: プレビュー）。
// - 並べ方（単ページ・見開き・連続スクロール・自動）、見開きの組み合わせ、開きの向き、矢印のキーの向き、先読みの範囲は
//   Rust（tv_core::view）が決め、reader_layout で受け取る。ここはその結果を描くだけ。
// - ページの画像は tvpage://localhost/<窓の番号>/<ページ>?w=&h=… で、枠（装置の画素）に縮小済みのものを受け取り、
//   ImageBitmap にして持つ（先読み）。めくりは canvas に drawImage するだけ（1 フレームに収める）。
// - キーの連打: 今のページ（番号の表示）はすぐ進め、画像は最後の要求を優先する（Rust が範囲の外の古い要求を 409 で断る）。
// - メモリ（v0.12.1。docs/steps/v0.12.1.md）: スクロールする要素（#scroller）の中身は大きさを決めるだけの空の
//   #sheet で、何も描かない。ページの canvas はその下の動かない層（#pages）に置き、スクロールの位置だけずらす
//   （syncPages）。スクロールする中身に描く物があると、WebKit が中身を 1024×1024 の画素のタイルで持ち、速く
//   スクロールすると通った所のタイルを数百 MB 抱えた。canvas を合成の層にすると、canvas ごとに表示の大きさの
//   画素の層が 2 枚ずつ付いた。canvas を持つのは見えている所の近くだけで、canvas と先読みの画素の合計に予算
//   （PIXEL_BUDGET）を設ける（ui/page-core.js）。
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
  const sheet = $('sheet'); // スクロールの大きさを決めるだけ（何も描かない）
  const pagesIn = $('pages-in'); // ページの canvas の置き場（#scroller の下。スクロールの位置だけずらす）
  const thumbsEl = $('thumbs');
  const thumbsSpacer = $('thumbs-spacer');
  const slider = $('slider');
  const env = TV.env || {};
  const PAGE_BASE = convertFileSrc('', 'tvpage'); // macOS: tvpage://localhost/
  const WIRE = env.wire || 'rgba';
  const DBG = parseDebug(env.reader); // 確認用（TERAVIEWER_READER。S8b・v0.12.1）
  // 連続スクロールで同時に持つ canvas と先読みの ImageBitmap の画素の合計の上限（v0.12.1。読書中の全体 300 MB の
  // 上限から、ライブラリの窓・本体・WebKit の基本の分を引いた残り。docs/steps/v0.12.1.md）
  const PIXEL_BUDGET = (Number(DBG.budget) > 0 ? Number(DBG.budget) : 80) * 1048576;
  // 連続スクロールで 1 ページを描く画素の上限（v0.12.1。16 MiB の RGBA）。受け渡した画像の本体は、WebKit が画面の側の
  // 応答を GC するまで Rust の側にも残る（4K の窓いっぱいで 21 MB の本体が数十枚残った。docs/steps/v0.12.1.md）
  const MAX_WIRE_PX = 4 * 1048576;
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

  // 色調補正（S9。R-032・R-033）: 動かしている間の値（live）と、動かしている間か（見えているページだけを描き直す）
  const ADJ = { live: null, dragging: false, timer: 0, last: 0, applied: null, chain: null };
  const curAdjust = () => ADJ.live || S.settings.adjust || null;
  const adjKey = () => AdjustCore.toQuery(curAdjust());
  // ページの画像（ImageBitmap）: page → { bmp, w, h, cw, ch（中身の元の画素）, crop, adj（補正の値の URL の形）, full }
  const cache = new Map();
  const inflight = new Map(); // key → true
  const errors = new Set();
  const M = { // 計測
    fetch: [], decode: [], render: [], encode: [], wait: [], bytes: 0, requests: 0, stale: 0,
    flips: 0, hits: 0, misses: 0, dom: [], paint: [], missWait: [], pendingFlip: null, adjust: [],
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
      // canvas を持つ範囲＋先読み。先読みの数は画素の予算の残りから決める（v0.12.1）
      const vis = visibleRange();
      const a = vis.length ? Math.min(vis[0], S.page) : S.page;
      const b = vis.length ? Math.max(vis[vis.length - 1], S.page) : S.page;
      const k = contPrefetchCounts(vis);
      const back = CS.dir < 0 ? k.ahead : k.behind, fwd = CS.dir < 0 ? k.behind : k.ahead;
      return [Math.max(0, a - back), Math.min(S.n - 1, b + fwd)];
    }
    const sp = S.L.spreads;
    const a = Math.max(0, S.si - S.L.behind), b = Math.min(sp.length - 1, S.si + S.L.ahead);
    return [sp[a][0], sp[b][sp[b].length - 1]];
  }

  function fits(w, h, full, needW, needH) {
    return full || (w >= needW * 0.85 && h >= needH * 0.85) || (w >= needW * 0.85 && h >= needH * 0.5) || (h >= needH * 0.85 && w >= needW * 0.5);
  }
  /** canvas に描き終えた絵（v0.12.1。ImageBitmap を捨てた後も、同じページ・余白の削除・パッドなら使える） */
  function paintedSig(p) {
    const cv = isCont() ? contPool.get(p) : null;
    const g = cv && cv._sig;
    return g && g.p === p && g.crop === S.settings.crop && g.pad === padKey() && g.adj === adjKey() ? g : null;
  }
  function goodEnough(p, needW, needH) {
    const c = cache.get(p);
    if (c && c.crop === S.settings.crop && c.adj === adjKey() && fits(c.w, c.h, c.full, needW, needH)) return true;
    const g = paintedSig(p);
    return !!g && fits(g.w, g.h, g.full, needW, needH);
  }

  /** p を枠 cssW×cssH（CSS 画素）に倍率 scale（既定は画面の倍率）で描いた画像を求める */
  function request(p, cssW, cssH, scale) {
    if (p < 0 || p >= S.n || errors.has(p)) return;
    // 補正のスライダーを動かしている間は、見えているページだけ（S9。先読みは離してから）
    if (ADJ.dragging && !shownNow(p)) return;
    // パッドの分を除いた中身の大きさで描く（R-058）
    const [fx, fy] = padFrac();
    cssW /= 1 + 2 * fx;
    cssH /= 1 + 2 * fy;
    let sc = scale || dpr();
    const maxPx = isCont() ? Number(DBG.maxpx) || MAX_WIRE_PX : Infinity;
    if (cssW * sc * cssH * sc > maxPx) sc = Math.sqrt(maxPx / (cssW * cssH));
    const w = Math.max(16, Math.floor(cssW * sc));
    const h = Math.max(16, Math.floor(cssH * sc));
    if (goodEnough(p, w, h)) return;
    const crop = S.settings.crop;
    const ak = adjKey();
    const key = `${p}|${crop ? 1 : 0}|${ak}`;
    const want = inflight.get(key);
    if (want && want.w >= w * 0.85 && want.h >= h * 0.85) return;
    const [lo, hi] = windowBounds();
    const seq = ++S.seq;
    const url = `${PAGE_BASE}${S.sid}/${p}?w=${w}&h=${h}&crop=${crop ? 1 : 0}&fmt=${WIRE}&cur=${S.page}&lo=${lo}&hi=${hi}&seq=${seq}${ak ? '&adj=' + ak : ''}`;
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
      const am = hdr('X-Adjust-Ms'); if (!isNaN(am) && ak) M.adjust.push(am);
      const e = hdr('X-Encode-Ms'); if (!isNaN(e)) M.encode.push(e);
      const wt = hdr('X-Wait-Ms'); if (!isNaN(wt)) M.wait.push(wt);
      const cw = hdr('X-Content-W'), ch = hdr('X-Content-H');
      const full = res.headers.get('X-Full') === '1';
      const xc = (res.headers.get('X-Crop') || '').split(',').map(Number);
      const frac = xc.length === 4 && xc.every((v) => isFinite(v)) ? { x: xc[0], y: xc[1], w: xc[2], h: xc[3] } : null;
      if (crop !== S.settings.crop || ak !== adjKey()) { bmp.close(); return; }
      // canvas に同じか大きい絵がもう描いてあれば要らない（スクロール中の低い解像度が後から届いた等）
      const g = paintedSig(p);
      if (g && g.w >= bw && g.h >= bh) { bmp.close(); return; }
      const old = cache.get(p);
      if (old && old.bmp !== bmp) {
        // 小さい方を残さない（大きい画像が後から来たら入れ替える）
        if (old.crop === crop && old.w >= bw && old.h >= bh) { bmp.close(); return; }
        old.bmp.close();
      }
      const dimsChanged = !old || old.cw !== cw || old.ch !== ch;
      cache.set(p, { bmp, w: bw, h: bh, cw: isNaN(cw) ? bw : cw, ch: isNaN(ch) ? bh : ch, crop, adj: ak, full, frac });
      onArrive(p, dimsChanged && crop);
    }).catch((err) => {
      report(`js_error page_fetch p=${p} ${err}`);
    }).finally(() => {
      const cur = inflight.get(key);
      if (cur && cur.seq === seq) inflight.delete(key);
    });
  }

  function onArrive(p, aspectChanged) {
    if (M.flips) setTimeout(gfxSample, 0);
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
      updateScales();
      const [lo, hi] = windowBounds();
      const order = [];
      if (CS.dir < 0) {
        for (let p = S.page; p >= lo; p--) order.push(p);
        for (let p = S.page + 1; p <= hi; p++) order.push(p);
      } else {
        for (let p = S.page; p <= hi; p++) order.push(p);
        for (let p = S.page - 1; p >= lo; p--) order.push(p);
      }
      for (const p of order) request(p, CG.ws[p], CG.hs[p], scaleFor(p));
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
    enforceBudget();
  }

  // ------------------------------------------------------------ 描画（ページ送り）

  const pagePool = [];
  function canvasFor(i) {
    while (pagePool.length <= i) pagePool.push(newPageEl());
    return pagePool[i];
  }
  function newPageEl() {
    const cv = document.createElement('canvas');
    cv.className = 'pg';
    cv._sig = null; // 描き終えた絵（ページ・画素の大きさ・余白の削除・パッド）
    pagesIn.appendChild(cv);
    return cv;
  }
  function showEl(cv, on) { cv.hidden = !on; }
  /** canvas の中身（裏の画素）を返す */
  function emptyEl(cv) {
    cv.width = 0; cv.height = 0;
    cv._sig = null; cv.dataset.p = ''; cv.dataset.b = '';
  }
  function dropEl(cv) { emptyEl(cv); cv.remove(); }
  /** ページの層を #scroller のスクロールの位置に合わせる（ピンチの途中は拡大も） */
  let pinchScale = 1;
  function syncPages() {
    const t = `translate(${-scroller.scrollLeft}px, ${-scroller.scrollTop}px)`;
    pagesIn.style.transform = pinchScale !== 1 ? `${t} scale(${pinchScale})` : t;
  }
  const padKey = () => padFrac().join(',');

  function paint(cv, p, cssX, cssY, cssW, cssH) {
    // パッド（R-058）は枠の内側に白く足す。PDF の文字・リンクの位置合わせ（placed）は中身の範囲
    const [fx, fy] = padFrac();
    const iw = cssW / (1 + 2 * fx), ih = cssH / (1 + 2 * fy);
    placed.set(p, { x: cssX + iw * fx, y: cssY + ih * fy, w: iw, h: ih });
    cv.style.left = cssX + 'px';
    cv.style.top = cssY + 'px';
    cv.style.width = cssW + 'px';
    cv.style.height = cssH + 'px';
    showEl(cv, true);
    const c = cache.get(p);
    const sig = cv._sig;
    const ak = adjKey();
    const same = sig && sig.p === p && sig.crop === S.settings.crop && sig.pad === `${fx},${fy}` && sig.adj === ak;
    if (!c || c.crop !== S.settings.crop || c.adj !== ak || (same && sig.w >= c.w && sig.h >= c.h)) {
      // 画像がまだ無い（canvas に同じページの絵があれば残す）。同じか大きい絵が描いてあれば描き直さない
      if (same) { cv.classList.remove('blank'); return true; }
      if (cv.dataset.p !== String(p)) { emptyEl(cv); cv.dataset.p = String(p); }
      cv.classList.add('blank');
      return false;
    }
    const id = `${p}|${c.w}x${c.h}|${c.crop}|${fx},${fy}|${c.adj}`;
    if (cv.dataset.b !== id) {
      const pw = Math.round(c.w * (1 + 2 * fx)), ph = Math.round(c.h * (1 + 2 * fy));
      if (cv.width !== pw || cv.height !== ph) { cv.width = pw; cv.height = ph; }
      const ctx = cv.getContext('2d', { alpha: false });
      if (fx || fy) { ctx.fillStyle = '#ffffff'; ctx.fillRect(0, 0, pw, ph); }
      ctx.drawImage(c.bmp, Math.round(c.w * fx), Math.round(c.h * fy));
      cv.dataset.b = id;
      cv.dataset.p = String(p);
      cv._sig = { p, w: c.w, h: c.h, crop: c.crop, pad: `${fx},${fy}`, adj: c.adj, full: c.full };
    }
    cv.classList.remove('blank');
    return true;
  }

  function allReady(si) {
    return (S.L.visual[si] || []).every((p) => { const c = cache.get(p); return (c && c.crop === S.settings.crop && c.adj === adjKey()) || errors.has(p); });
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
    for (let i = g.pages.length; i < pagePool.length; i++) { emptyEl(pagePool[i]); showEl(pagePool[i], false); }
    if (H.placed) H.placed(placed);
    syncPages();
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

  const contPool = new Map(); // page → canvas（canvas を持つ範囲のページだけ）
  const contSpare = []; // 中身を捨てた canvas（DOM の作り直しを避けるため 4 つまで）
  // スクロールの向き（1 下・-1 上。止まっても前の向きを覚える）・止まったか・描く倍率（v0.12.1）
  const CS = { dir: 1, lastTop: 0, settled: true, timer: 0, tight: false, low: 1 };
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

  /** canvas を持つページ（見えている所＋進む向きに 1 画面・戻る向きに 1/4 画面。ui/page-core.js） */
  function visibleRange() {
    if (!CG) return [];
    const r = PageCore.showRange(CG.ys, CG.hs, scroller.scrollTop, scroller.clientHeight, CS.dir);
    const out = [];
    if (r) for (let p = r[0]; p <= r[1]; p++) out.push(p);
    return out;
  }
  function inView(p) {
    const top = scroller.scrollTop;
    return CG.ys[p] < top + scroller.clientHeight && CG.ys[p] + CG.hs[p] > top;
  }
  /** p を倍率 s で描いたときのバイト数（元の画素より大きくは描かない。PDF は上限なし） */
  function bytesAt(p, s) {
    const [fx, fy] = padFrac();
    const d = PDF ? null : S.dims[p];
    return 4 * Math.min(MAX_WIRE_PX, PageCore.pixelsAt(CG.ws[p] / (1 + 2 * fx), CG.hs[p] / (1 + 2 * fy), s, d ? d[0] : 0, d ? d[1] : 0));
  }
  /** 見えている所＋次の 1 ページを画面の倍率で描くと予算を超えるなら、スクロール中は低い解像度（v0.12.1） */
  function updateScales() {
    const d = dpr();
    CS.tight = false; CS.low = d;
    if (!CG || !isCont()) return;
    const vis = visibleRange();
    if (!vis.length) return;
    let need = 0;
    for (const p of vis) need += bytesAt(p, d);
    const next = CS.dir < 0 ? vis[0] - 1 : vis[vis.length - 1] + 1;
    if (next >= 0 && next < S.n) need += bytesAt(next, d);
    CS.low = PageCore.lowScale(need, PIXEL_BUDGET, d);
    CS.tight = CS.low < d;
  }
  /** 描く倍率: 予算に入るなら画面の倍率。入らなければ、止まった後の見えているページだけ画面の倍率 */
  function scaleFor(p) {
    if (!CS.tight) return dpr();
    return CS.settled && CG && inView(p) ? dpr() : CS.low;
  }
  /** 先読みの数（予算の残りから。ui/page-core.js） */
  function contPrefetchCounts(vis) {
    let used = 0;
    for (const p of vis) used += bytesAt(p, scaleFor(p));
    const next = Math.min(S.n - 1, (vis.length ? vis[vis.length - 1] : S.page) + 1);
    return PageCore.prefetchCounts(PIXEL_BUDGET - used, bytesAt(next, CS.tight ? CS.low : dpr()), 4);
  }
  /** canvas と先読みの画素の合計が予算を超えたら、canvas に描き終えたページ → 後ろ → 遠い先の順に ImageBitmap を捨てる */
  function enforceBudget() {
    if (!isCont()) return;
    let fixed = 0;
    for (const [, cv] of contPool) fixed += cv.width * cv.height * 4;
    const list = [];
    for (const [p, c] of cache) {
      const g = contPool.has(p) ? contPool.get(p)._sig : null;
      const redundant = !!g && g.p === p && g.crop === c.crop && g.w >= c.w && g.h >= c.h;
      list.push({ p, bytes: c.w * c.h * 4, redundant, needed: contPool.has(p) && !redundant });
    }
    for (const p of PageCore.planEvict(fixed, list, S.page, PIXEL_BUDGET)) {
      const c = cache.get(p);
      if (c) { c.bmp.close(); cache.delete(p); }
    }
  }
  function releaseCont(cv) {
    emptyEl(cv);
    if (contSpare.length < 4) { showEl(cv, false); contSpare.push(cv); } else dropEl(cv);
  }

  function drawCont() {
    if (!CG) return;
    updateScales();
    const vis = visibleRange();
    const set = new Set(vis);
    placed.clear();
    // 範囲の外の canvas は中身（裏の画素）を返す（窓いっぱいの大きなページで 1 枚 15〜33 MB）
    for (const [p, cv] of contPool) {
      if (set.has(p)) continue;
      contPool.delete(p);
      releaseCont(cv);
    }
    let currentPainted = false;
    for (const p of vis) {
      let cv = contPool.get(p);
      if (!cv) {
        cv = contSpare.pop() || newPageEl();
        contPool.set(p, cv);
      }
      const painted = paint(cv, p, CG.xs[p], CG.ys[p], CG.ws[p], CG.hs[p]);
      if (p === S.page) currentPainted = painted;
      request(p, CG.ws[p], CG.hs[p], scaleFor(p));
    }
    enforceBudget();
    if (H.placed) H.placed(placed);
    syncPages();
    const g = { H: CG.hs[S.page], srcH: boxDims(S.page)[1] };
    updateZoomLabel(g);
    if (!S.firstShown && currentPainted) {
      S.firstShown = true;
      afterNextPaint().then(() => report(`reader_first_page sid=${S.sid} page=${S.page} layout=continuous wire=${WIRE} visibility=${document.visibilityState}`));
    }
  }
  function dropCont() {
    for (const [, cv] of contPool) dropEl(cv);
    contPool.clear();
    for (const cv of contSpare.splice(0)) dropEl(cv);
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

  function onSettled() {
    CS.settled = true;
    if (!isCont()) return;
    drawCont();
    prefetch();
    // 確認用（TERAVIEWER_MEASURE）: 止まった 1 秒後の、見えているページの canvas の画素の大きさ
    if (TV.env && TV.env.measure) {
      sleep(1000).then(() => {
        if (!CS.settled || !isCont()) return;
        const out = [...contPool].filter(([p]) => inView(p)).map(([p, cv]) => [p, cv.width, cv.height, Math.round(CG.ws[p] * dpr())]);
        report(`reader_settled tight=${CS.tight} pages=${JSON.stringify(out)}`);
      });
    }
  }

  function onContScroll() {
    if (!CG) return;
    const top = scroller.scrollTop;
    if (top !== CS.lastTop) {
      CS.dir = top > CS.lastTop ? 1 : -1;
      CS.lastTop = top;
      // 止まってから 0.4 秒で、低い解像度で描いた見えているページを描き直す（予算に入らない大きなページのとき。
      // 0.2 秒では、拾い読みの短い止まりのたびに大きな画像を取り直した）
      CS.settled = false;
      clearTimeout(CS.timer);
      CS.timer = setTimeout(onSettled, 400);
    }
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
      for (const c of pagePool) { emptyEl(c); showEl(c, false); }
      const a = anchorOf();
      relayCont();
      if (a) restoreAnchor(a); else scroller.scrollTop = CG.ys[S.page];
      drawCont();
    } else {
      dropCont();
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
      updateIndicators(); // onContScroll は S.page が変わったときだけ書き直すので、ここで（v0.12.1）
      return cache.has(p) || !!paintedSig(p);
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

  // ------------------------------------------------------------ 色調補正とフィルター（S9。R-032・R-033）
  // 補正は Rust が縮小して復号した後の画素に掛ける（docs/steps/S9.md の比較）。値を変えたら、持っている画像を捨てて
  // 描き直す。canvas には描き直すまで前の絵を残す（ちらつかない）。動かしている間は 0.09 秒に 1 回、見えているページだけ

  function shownNow(p) {
    if (!S.L) return true;
    if (isCont()) return !!CG && inView(p);
    return (S.L.visual[S.si] || []).includes(p);
  }
  function dropImages() {
    for (const [, c] of cache) c.bmp.close();
    cache.clear();
    errors.clear();
  }
  function applyAdjustNow() {
    ADJ.last = performance.now();
    ADJ.applied = adjKey();
    dropImages();
    if (!S.L) return;
    if (isCont()) drawCont(); else drawCurrent();
    prefetch();
  }
  function adjustLive(v) {
    ADJ.live = AdjustCore.isIdentity(v) ? null : v;
    ADJ.dragging = true;
    clearTimeout(ADJ.timer);
    const wait = Math.max(0, 90 - (performance.now() - ADJ.last));
    ADJ.timer = setTimeout(applyAdjustNow, wait);
  }
  // 保存は 1 つずつ順に（続けて変えたとき、先に送った保存が後から終わって新しい値を上書きしないように）
  function adjustCommit(v) {
    clearTimeout(ADJ.timer);
    ADJ.live = AdjustCore.isIdentity(v) ? null : v;
    ADJ.chain = (ADJ.chain || Promise.resolve()).then(() => adjustSave(v));
    return ADJ.chain;
  }
  async function adjustSave(v) {
    try {
      S.settings = await invoke('reader_save_settings', { sid: S.sid, patch: { adjust: AdjustCore.compact(v) } });
    } catch (e) { report(`js_error adjust ${e}`); }
    if (ADJ.live && ADJ.live !== v) return; // もっと新しい値を待っている
    ADJ.live = null;
    ADJ.dragging = false;
    if (adjKey() !== ADJ.applied || !cache.size) applyAdjustNow(); else prefetch();
    adjPanel.render();
    report(`reader_adjust saved=${adjKey() || '-'}`);
  }
  const adjPanel = createAdjustPanel({
    get: () => curAdjust() || {},
    live: adjustLive,
    commit: adjustCommit,
    anchor: $('btn-adjust'),
    host: $('body'),
  });
  $('btn-adjust').addEventListener('click', () => adjPanel.toggle());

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
    pagesIn.style.transformOrigin = `${pinch.ox}px ${pinch.oy}px`;
  });
  scroller.addEventListener('gesturechange', (e) => {
    e.preventDefault();
    if (pinch) { pinchScale = e.scale; syncPages(); }
  });
  scroller.addEventListener('gestureend', (e) => {
    e.preventDefault();
    pinchScale = 1;
    syncPages();
    if (pinch) zoomBy(e.scale, [pinch.x, pinch.y]);
    pinch = null;
  });
  // ホイール・トラックパッド（S11a。R-065。量の扱いは ui/wheel.js）:
  // - ⌃＋ホイール（Chromium 系のピンチ）: 拡大縮小
  // - 連続スクロール: 何もしない（WebKit の既定のスクロール）
  // - 単ページ・見開き: 下へ（上へ）で次（前）のページ。開きの向き（右開き）に関係なく下が次。ページが窓より大きい
  //   （拡大・幅に合わせる）ときは、まずページの中をスクロールし、端に着いてからさらに回すとめくる（プレビューと同じ）。
  //   トラックパッドの 1 回のスワイプ（慣性を含む）で 1 ページだけ。横のスワイプは横の向きで（右開きは逆向き）
  const wheelPager = TvWheel.createEdgePager();
  let wheelLast = -1e9;
  function canScrollToward(horizontal, d) {
    if (horizontal) {
      const max = scroller.scrollWidth - scroller.clientWidth;
      return d > 0 ? scroller.scrollLeft < max - 1 : scroller.scrollLeft > 1;
    }
    const max = scroller.scrollHeight - scroller.clientHeight;
    return d > 0 ? scroller.scrollTop < max - 1 : scroller.scrollTop > 1;
  }
  function onWheel(e) {
    if (e.ctrlKey) {
      e.preventDefault();
      const r = scroller.getBoundingClientRect();
      zoomBy(Math.exp(-e.deltaY * 0.01), [e.clientX - r.left, e.clientY - r.top]);
      return;
    }
    if (!S.L || isCont() || e.metaKey) return;
    const now = performance.now();
    const since = now - wheelLast;
    wheelLast = now;
    const notch = TvWheel.isNotch(e, since);
    const { dx, dy } = TvWheel.normalize(e, scroller.clientHeight);
    const { delta, horizontal } = TvWheel.pagerDelta(dx, dy, S.settings.direction === 'rtl');
    // スクロールの向き（画面の座標）。横は deltaX の向きそのもの（右開きでもスクロールは画面の向き）
    const r = wheelPager.feed(delta, now, notch, canScrollToward(horizontal, horizontal ? dx : dy));
    if (r === 'scroll') return; // 既定のスクロールに任せる
    e.preventDefault();
    if (!r) return;
    const before = S.si;
    step(r);
    if (S.si === before) return;
    // 戻ったときは前のページの終わり（下端・読み終わりの側）から読む（プレビューと同じ）
    if (r < 0) {
      if (horizontal) scroller.scrollLeft = S.settings.direction === 'rtl' ? 0 : scroller.scrollWidth;
      else scroller.scrollTop = scroller.scrollHeight;
    }
    report(`reader_wheel step=${r} si=${S.si} page=${S.page}${notch ? ' notch=1' : ''}`);
  }
  scroller.addEventListener('wheel', onWheel, { passive: false });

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
    adjPanel.render();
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
    else if (id === 'r-adjust') adjPanel.toggle();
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
  scroller.addEventListener('scroll', () => { syncPages(); if (isCont()) requestAnimationFrameOrNow(onContScroll); });

  // ------------------------------------------------------------ 計測（TERAVIEWER_AUTOFLIP。アプリ内のタイマー）

  // 画素の計測（v0.12.1）: 同時に持つ canvas の裏の画素と先読みの ImageBitmap の画素の最大（MiB）
  const G = { canvases: 0, canvasMb: 0, cacheN: 0, cacheMb: 0, totalMb: 0, lowScale: 0 };
  function gfxSample() {
    let n = 0, px = 0, cpx = 0;
    for (const cv of pagesIn.querySelectorAll('canvas')) { if (cv.width * cv.height > 0) { n++; px += cv.width * cv.height; } }
    for (const [, c] of cache) cpx += c.w * c.h;
    const mb = (v) => +(v * 4 / 1048576).toFixed(1);
    G.canvases = Math.max(G.canvases, n); G.canvasMb = Math.max(G.canvasMb, mb(px));
    G.cacheN = Math.max(G.cacheN, cache.size); G.cacheMb = Math.max(G.cacheMb, mb(cpx));
    G.totalMb = Math.max(G.totalMb, mb(px + cpx));
    if (isCont() && CS.tight) G.lowScale = CS.low;
  }

  listen('autoflip', () => {
    M.flips++;
    gfxSample();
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
      fetch: stats(M.fetch), decode: stats(M.decode), render: stats(M.render), adjust: stats(M.adjust), adj: adjKey() || null, encode: stats(M.encode), wait: stats(M.wait),
      requests: M.requests, stale: M.stale, mb: +(M.bytes / 1048576).toFixed(1), cached, cachedMb: +(bytes / 1048576).toFixed(1),
      layout: S.L.layout, wire: WIRE, visibility: document.visibilityState, dpr: dpr(), view: viewSize(), gfx: G, budgetMb: PIXEL_BUDGET / 1048576,
    }));
  });

  // ------------------------------------------------------------ PDF（S8。ui/pdf.js へのつなぎ目）

  const V = {
    S, H, B, cache, placed, scroller, sheet, layer: pagesIn, isCont, goPage, step, render, drawCurrent, setSide, updateIndicators, drawThumbs,
    viewSize, dpr, unit, contGeom: () => CG, spreadGeom, setZoom, relayout,
    redraw() { for (const [, c] of cache) c.bmp.close(); cache.clear(); errors.clear(); render(); },
  };
  if (PDF) startPdf(V);

  // ------------------------------------------------------------ 端末間の同期（S11。R-006）
  // ほかの端末で新しくなった位置は勝手に移らず、帯で尋ねる。「Not Now」は今の位置を書き直す（この端末を新しくする）
  SyncBanner.install({
    kind: 'page',
    go: (loc) => {
      if (!loc || loc.kind !== 'page' || !Number.isFinite(loc.page)) { report('sync_go_invalid'); return; }
      const p = Math.max(0, Math.min(S.n - 1, loc.page));
      goPage(p);
      if (isCont() && CG && loc.y > 0) { scroller.scrollTop = CG.ys[p] + loc.y * CG.hs[p]; onContScroll(); }
      savePositionSoon();
      report(`sync_go page=${p}`);
    },
    stay: () => savePosition(),
    highlights: PDF ? () => { if (V.reloadHighlights) V.reloadHighlights(); } : null,
  });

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

  // 画面の中の確認（S11a。R-065。TERAVIEWER_READER=wheeltest=1）: 合成の DOM の WheelEvent を #scroller に送り、
  // 全ての並べ方（単ページ・見開き・窓いっぱい・幅に合わせた拡大・連続スクロール）でページが進む・戻るかを確かめる。
  // 合成のイベントでは WebKit はスクロールしないので、preventDefault されなかったときは既定の動き（スクロール）を
  // ここで同じように行う。OS の合成の操作は送らない
  async function wheelTest() {
    const out = {};
    const settle = async (ms) => {
      const t0 = performance.now();
      while (S.pending && performance.now() - t0 < 5000) await sleep(30);
      await sleep(ms || 80);
    };
    // トラックパッドの 1 回のスワイプ（指の動き 6 回 → 慣性。ui/wheel.js の試験と同じ形）
    const swipe = (peak, sign) => {
      const a = [];
      for (let i = 1; i <= 6; i++) a.push(sign * peak * i / 6);
      let v = peak;
      for (let i = 0; i < 120; i++) { v *= 0.93; if (v < 0.5) break; a.push(sign * v); }
      return a;
    };
    let prevented = 0, passed = 0;
    const send = async (seq, opt) => {
      opt = opt || {};
      for (const d of seq) {
        const init = { deltaMode: 0, bubbles: true, cancelable: true, clientX: 300, clientY: 300 };
        if (opt.x) init.deltaX = d; else init.deltaY = d;
        if (opt.notch) { if (opt.x) init.wheelDeltaX = -120 * Math.sign(d); else init.wheelDeltaY = -120 * Math.sign(d); }
        const ev = new WheelEvent('wheel', init);
        scroller.dispatchEvent(ev);
        if (ev.defaultPrevented) prevented++;
        else { passed++; if (opt.x) scroller.scrollLeft += d; else scroller.scrollTop += d; }
        await sleep(opt.dt || 16);
      }
      await sleep(250); // 指を離して止まる（gap 180 ms より長く）
      await settle(60);
    };
    const pos = () => ({ si: S.si, page: S.page, top: Math.round(scroller.scrollTop), max: Math.round(scroller.scrollHeight - scroller.clientHeight) });
    const rtl = S.settings.direction === 'rtl';
    try {
      for (const layout of ['single', 'spread']) {
        await setSettings({ layout }); await settle(300);
        setZoom('fit', 1, null, { keepFill: true }); await settle(150);
        goPage(2); await settle(200);
        // 1. ページが窓に収まる（全体を表示・見開きの窓いっぱい）: 1 回のスワイプで 1 組進み、上へで戻る
        const a = pos();
        await send(swipe(30, 1)); const b = pos();
        await send(swipe(30, -1)); const c = pos();
        out[layout + 'Fit'] = { a: a.si, b: b.si, c: c.si, filled: isFilled(), ok: b.si === a.si + 1 && c.si === a.si };
        report(`reader_wheeltest_step ${layout}Fit ${JSON.stringify(out[layout + 'Fit'])}`);
        // 2. マウスの目盛り（3 目盛り・150 ms ごと）で 3 組
        const n0 = S.si;
        await send([4, 4, 4], { notch: true, dt: 150 });
        out[layout + 'Notch'] = { from: n0, to: S.si, ok: S.si === n0 + 3 };
        await send([-4, -4, -4], { notch: true, dt: 150 });
        // 3. 横のスワイプ: 左開きは右へ（deltaX 正）で次、右開きは左へで次
        const h0 = S.si;
        await send(swipe(30, rtl ? -1 : 1), { x: true });
        out[layout + 'Horizontal'] = { from: h0, to: S.si, rtl, ok: S.si === h0 + 1 };
        await send(swipe(30, rtl ? 1 : -1), { x: true });
      }
      // 4. 幅に合わせた拡大（ページが窓より縦に大きい）: スクロールしてから、端でさらに回すと次のページ
      await setSettings({ layout: 'single' }); await settle(300);
      setZoom('width', 1); await settle(300);
      goPage(2); await settle(200);
      scroller.scrollTop = 0; await sleep(50);
      const z0 = pos();
      const trace = [];
      let swipes = 0;
      while (swipes < 12 && S.si === z0.si) { await send(swipe(30, 1)); swipes++; trace.push(pos().top); }
      report(`reader_wheeltest_step zoom ${JSON.stringify(trace)}`);
      const z1 = pos();
      // めくった直後: 次のページの上端（慣性で勝手にスクロールしない）
      out.zoomEdge = { from: z0, to: z1, swipes, scrolledFirst: trace.length > 1 && trace[0] > 0, overflow: z0.max > 0,
        ok: z0.max > 0 && z1.si === z0.si + 1 && z1.top === 0 && trace.length > 1 && trace[0] > 0 };
      // 上へ: 上端でさらに回すと前のページの下端へ
      await send(swipe(30, -1)); const z2 = pos();
      out.zoomBack = { to: z2, ok: z2.si === z0.si && z2.top >= z2.max - 1 && z2.max > 0 };
      setZoom('fit', 1, null, { keepFill: true }); await settle(150);
      // 5. 連続スクロール: ホイールは既定のスクロールのまま（ページ送りの処理は preventDefault しない）
      await setSettings({ layout: 'continuous' }); await settle(400);
      const p0 = prevented, q0 = passed, t0 = scroller.scrollTop;
      await send(swipe(30, 1));
      out.continuous = { prevented: prevented - p0, passed: passed - q0, scrolled: Math.round(scroller.scrollTop - t0), ok: prevented === p0 && scroller.scrollTop > t0 };
    } catch (e) {
      out.error = { ok: false, message: String(e) + ' ' + (e && e.stack) };
    }
    out.ok = Object.values(out).every((v) => v && v.ok);
    report('reader_wheeltest ' + JSON.stringify(out));
  }

  // 画面の中の確認（S9。TERAVIEWER_READER=adjtest=1）: スライダーの input・change を画面の中で送り、Rust が補正した
  // 画像に入れ替わるか・保存されるか・リセットで戻るかを確かめる（OS の合成の操作は送らない）
  async function adjTest() {
    const out = {};
    const settle = async () => { const t0 = performance.now(); while ((S.pending || ![...(isCont() ? visibleRange() : S.L.visual[S.si])].every((p) => cache.has(p) || paintedSig(p))) && performance.now() - t0 < 8000) await sleep(40); await sleep(150); };
    const pageSig = () => { const p = S.page; const c = cache.get(p); return c ? c.adj : (paintedSig(p) || {}).adj; };
    try {
      await settle();
      adjPanel.toggle(true);
      out.open = { ok: adjPanel.isOpen() };
      const el = adjPanel.el.querySelector('input[data-k="contrast"]');
      for (const v of [10, 20, 30, 40]) { el.value = String(v); el.dispatchEvent(new Event('input')); await sleep(30); }
      out.live = { key: adjKey(), dragging: ADJ.dragging, ok: ADJ.dragging && adjKey() === '0,40,0,0,0,0,0,0,0' };
      el.dispatchEvent(new Event('change'));
      await sleep(300); await settle();
      out.commit = { saved: S.settings.adjust, painted: pageSig(), ok: !!S.settings.adjust && S.settings.adjust.contrast === 40 && pageSig() === '0,40,0,0,0,0,0,0,0' };
      const w = adjPanel.el.querySelector('input[data-k="white"]');
      w.value = '70'; w.dispatchEvent(new Event('input')); w.dispatchEvent(new Event('change'));
      adjPanel.el.querySelector('[data-mono="gray"]').click();
      await sleep(400); await settle();
      out.filters = { saved: S.settings.adjust, painted: pageSig(), ok: S.settings.adjust.white === 70 && S.settings.adjust.mono === 'gray' && pageSig() === '0,40,0,0,0,0,0,70,1' };
      // めくっても補正のまま
      const before = S.page;
      step(1); await settle();
      out.flip = { from: before, to: S.page, painted: pageSig(), ok: S.page !== before && pageSig() === '0,40,0,0,0,0,0,70,1' };
      adjPanel.el.querySelector('.adj-reset').click();
      await sleep(400); await settle();
      out.reset = { saved: S.settings.adjust, painted: pageSig(), ok: S.settings.adjust == null && !pageSig() };
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
      out.close = { ok: !adjPanel.isOpen() && !$('btn-adjust').classList.contains('on') };
    } catch (e) {
      out.error = { ok: false, message: String(e) + ' ' + (e && e.stack) };
    }
    out.ok = Object.values(out).every((v) => v && v.ok);
    report('reader_adjtest ' + JSON.stringify(out));
    if (DBG.adjtest === 'pop') { adjPanel.toggle(true); }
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
    if (RX.adjust != null) {
      // 確認・計測用（S9）: adjust=明るさ:コントラスト:ガンマ:彩度:色温度:シャープ:ノイズ除去:白:白黒（0 で補正なし）
      const v = RX.adjust.split(':').map(Number);
      const a = {};
      AdjustCore.KEYS.forEach((k, i) => { if (v[i]) a[k] = v[i]; });
      if (v[8]) a.mono = AdjustCore.MONO[v[8]] || 'none';
      S.settings = await invoke('reader_save_settings', { sid: S.sid, patch: { adjust: a } });
    }
    // 計測用（S9）: 補正を WebView の CSS の filter で掛けた場合と比べる（cssfilter=CSS の値、svgsharp=1 は SVG の畳み込み）
    if (RX.cssfilter) pagesIn.style.filter = RX.cssfilter;
    if (RX.svgsharp === '1') {
      const ns = 'http://www.w3.org/2000/svg';
      const svg = document.createElementNS(ns, 'svg');
      svg.setAttribute('width', '0'); svg.setAttribute('height', '0'); svg.style.position = 'absolute';
      svg.innerHTML = '<filter id="tv-sharp" color-interpolation-filters="sRGB"><feConvolveMatrix order="3" kernelMatrix="0 -1 0 -1 5 -1 0 -1 0" preserveAlpha="true"/></filter>';
      document.body.appendChild(svg);
      pagesIn.style.filter = (RX.cssfilter ? RX.cssfilter + ' ' : '') + 'url(#tv-sharp)';
    }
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
    if (RX.adjpop) adjPanel.toggle(true);
    if (RX.adjtest) await adjTest();
    if (env.contrast) {
      await sleep(1500);
      report('contrast_reader ' + JSON.stringify(checkContrast(['#title', '#tb-page', '#pageno', '.version', '#btn-dir', '#zoom-pct', '.th .num',
        '.pad-title', '.pad-label', '.pad-val', '.pad-note', '#pad-reset',
        '#btn-back', '.side-seg button', '#side-head-note', '#side-progress', '.toc-label', '.toc-page', '.hit-ch', '.hit-tx', '#ann-kind', '#ann-meta', '#ann-body'])));
    }
    if (env.snapshot_steps) for (let i = 0; i < env.snapshot_steps; i++) step(1);
    if (RX.shift) { const k = Number(RX.shift) || 0; for (let i = 0; i < Math.abs(k); i++) await stepOne(k > 0 ? 1 : -1); }
    if (RX.uitest) await uiTest();
    if (RX.wheeltest) await wheelTest();
    if (env.snapshot_delay_ms != null && TV.env.snapshot_delay_ms > 0 && TV.env.measure) {
      // 確認用（TERAVIEWER_SNAPSHOT）: 描き終わるのを待って撮る。Rust が env の撮る先を持つ
      const t0 = performance.now();
      while ((S.pending || !S.firstShown) && performance.now() - t0 < 10000) await sleep(50);
      await sleep(env.snapshot_delay_ms);
      invoke('debug_snapshot').then((p) => report(`snapshot_done ok=1 path=${p}`)).catch((e) => report(`snapshot_done ok=0 ${e}`));
    }
  })().catch((e) => report(`js_error reader_start ${e}`));
}

// teraviewer S0（Tauri）: 画面の切り替え・ページ割り・先読み・計測。バンドラ無しの素の JS。
'use strict';
const { invoke } = window.__TAURI__.core;
let cfg = null;

const wallNow = () => performance.timeOrigin + performance.now();
function sinceStart() { return cfg && cfg.measure_start_ms ? (wallNow() - cfg.measure_start_ms).toFixed(1) : 'NaN'; }
function report(line) { if (cfg && cfg.measure_start_ms) invoke('report', { line }); }
function log(line) { invoke('report', { line: 'log ' + line }); }

// 次のフレームの描画（メインスレッドの style・layout・paint）が終わった直後に解決する
function afterNextPaint() {
  return new Promise((res) => requestAnimationFrame(() => {
    const ch = new MessageChannel();
    ch.port1.onmessage = () => res();
    ch.port2.postMessage(0);
  }));
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ページめくり1回の計測。rAF の中でめくり、(1) JS の時間、(2) そのフレームの描画が終わるまで、
// (3) 次の rAF までの時間と、フレームの間隔を取る
function measureFlip(flip) {
  return new Promise((resolve) => requestAnimationFrame((ts0) => {
    const t0 = performance.now();
    const extra = flip();
    const js = performance.now() - t0;
    const ch = new MessageChannel();
    ch.port1.onmessage = () => {
      const paint = performance.now() - t0;
      requestAnimationFrame((ts1) => resolve({ js, paint, next: performance.now() - t0, interval: ts1 - ts0, extra }));
    };
    ch.port2.postMessage(0);
  }));
}

function stats(arr) {
  const a = [...arr].sort((x, y) => x - y);
  const q = (p) => a[Math.min(a.length - 1, Math.floor(p * a.length))];
  const mean = a.reduce((s, v) => s + v, 0) / a.length;
  return { n: a.length, mean: +mean.toFixed(2), med: +q(0.5).toFixed(2), p95: +q(0.95).toFixed(2), max: +a[a.length - 1].toFixed(2) };
}

async function autoflip(flipNext) {
  if (!cfg.autoflip) return;
  await sleep(cfg.autoflip_delay_ms);
  report(`autoflip_start n=${cfg.autoflip}`);
  const rs = [];
  let miss = 0;
  for (let i = 0; i < cfg.autoflip; i++) {
    await sleep(cfg.flip_interval_ms);
    const r = await measureFlip(flipNext);
    if (r.extra === 'miss') miss++;
    rs.push(r);
  }
  const s = (k) => JSON.stringify(stats(rs.map((r) => r[k])));
  const over = (k, lim) => rs.filter((r) => r[k] > lim).length;
  report(`autoflip_done screen=${cfg.screen} n=${rs.length} miss=${miss} js=${s('js')} paint=${s('paint')} next=${s('next')} interval=${s('interval')} paint_over16=${over('paint', 16.7)} interval_over25=${over('interval', 25)}`);
}

// ------------------------------------------------------------ 空の窓
async function screenEmpty() {
  return { flipNext: null };
}

// ------------------------------------------------------------ EPUB（縦書き・ルビ・段組みのページ割り・右開き）
async function screenEpub(stage) {
  const BASE = 'tvbook://localhost/';
  const chapterUrl = BASE + 'OEBPS/text/ch1.xhtml';
  const t0 = performance.now();
  const xhtml = await (await fetch(chapterUrl)).text();
  const tFetch = performance.now() - t0;
  const doc = new DOMParser().parseFromString(xhtml, 'application/xhtml+xml');
  // 相対の資源の URL を本の URL スキームの絶対 URL にする（iframe は blob: で開くため）
  for (const el of doc.querySelectorAll('link[href]')) el.setAttribute('href', new URL(el.getAttribute('href'), chapterUrl).href);
  for (const el of doc.querySelectorAll('img[src]')) el.setAttribute('src', new URL(el.getAttribute('src'), chapterUrl).href);
  // 本の中のスクリプトは実行しない（sandbox に allow-scripts を付けない）。念のため取り除く
  for (const el of doc.querySelectorAll('script')) el.remove();

  const wrap = document.createElement('div');
  wrap.className = 'book';
  stage.appendChild(wrap);
  const pageno = document.createElement('div');
  pageno.className = 'pageno';
  document.body.appendChild(pageno);
  const W = Math.floor(wrap.clientWidth), H = Math.floor(wrap.clientHeight), G = 40;
  const style = doc.createElementNS('http://www.w3.org/1999/xhtml', 'style');
  // ページ割り: 縦書きでは段（column）が上から下へ並ぶ。1段＝1ページの大きさにし、translateY でめくる
  style.textContent = `
    html { overflow: hidden !important; width: ${W}px; height: ${H}px; }
    body { margin: 0 !important; width: ${W}px !important; height: ${H}px !important;
      column-width: ${H}px; column-gap: ${G}px; column-fill: auto; will-change: transform; }
    img { max-width: 100%; max-height: ${H}px; }`;
  doc.head.appendChild(style);
  const blob = new Blob([new XMLSerializer().serializeToString(doc)], { type: 'application/xhtml+xml' });
  const iframe = document.createElement('iframe');
  iframe.setAttribute('sandbox', 'allow-same-origin');
  const loaded = new Promise((r) => iframe.addEventListener('load', r, { once: true }));
  iframe.src = URL.createObjectURL(blob);
  wrap.appendChild(iframe);
  await loaded;
  const idoc = iframe.contentDocument;
  await idoc.fonts.ready;
  const body = idoc.body;
  const total = Math.max(1, Math.round((body.scrollHeight + G) / (H + G)));
  log(`epub W=${W} H=${H} scrollH=${body.scrollHeight} scrollW=${body.scrollWidth} pages=${total} ruby=${idoc.querySelectorAll('ruby').length} wm=${getComputedStyle(body).writingMode} fetch_ms=${tFetch.toFixed(1)}`);
  let cur = 0;
  const show = (i) => {
    cur = Math.max(0, Math.min(total - 1, i));
    body.style.transform = `translateY(${-cur * (H + G)}px)`;
    pageno.textContent = `${cur + 1} / ${total}`;
  };
  show(cfg.start_page);
  // 右開き: ← で次のページ、→ で前のページ。左半分のクリックで次のページ
  const onKey = (e) => {
    if (e.key === 'ArrowLeft') show(cur + 1);
    else if (e.key === 'ArrowRight') show(cur - 1);
  };
  window.addEventListener('keydown', onKey);
  idoc.addEventListener('keydown', onKey);
  idoc.addEventListener('click', (e) => show(e.clientX < W / 2 ? cur + 1 : cur - 1));
  // 自動めくりは端で折り返す（往復）
  let dir = 1;
  const flipNext = () => {
    if (cur + dir >= total || cur + dir < 0) dir = -dir;
    show(cur + dir);
  };
  window.__tvEpub = { show, total: () => total };
  return { flipNext };
}

// ------------------------------------------------------------ 画像（4K の JPEG／HEIC、先読み）
async function screenImage(stage, ext) {
  const N = 12;
  const files = Array.from({ length: N }, (_, i) => `tvfile://localhost/images/page${String(i + 1).padStart(2, '0')}.${ext}`);
  const box = document.createElement('div');
  box.className = 'img-stage';
  stage.appendChild(box);
  const cache = new Map(); // index → { img, ok }
  const mod = (i) => ((i % N) + N) % N;
  const ensure = (i) => {
    i = mod(i);
    let e = cache.get(i);
    if (!e) {
      const img = new Image();
      img.decoding = 'async';
      img.src = files[i];
      box.appendChild(img);
      e = { img, ok: false, ready: null };
      const t = performance.now();
      e.ready = img.decode().then(() => { e.ok = true; e.ms = performance.now() - t; }, (err) => log(`decode error ${files[i]} ${err}`));
      cache.set(i, e);
    }
    return e;
  };
  let cur = 0;
  const windowSet = (c) => {
    const s = new Set();
    for (let d = -cfg.prefetch_behind; d <= cfg.prefetch_ahead; d++) s.add(mod(c + d));
    return s;
  };
  const show = (i) => {
    cur = mod(i);
    const e = ensure(cur);
    const miss = e.ok ? null : 'miss';
    for (const [k, v] of cache) v.img.classList.toggle('cur', k === cur);
    // 先読みの窓の外は捨てる（上限つきのキャッシュ）
    const keep = windowSet(cur);
    for (const [k, v] of cache) if (!keep.has(k)) { v.img.remove(); v.img.removeAttribute('src'); cache.delete(k); }
    for (const k of keep) ensure(k);
    return miss;
  };
  const first = ensure(0);
  await first.ready;
  report(`image_first_decode_ms=${(first.ms || 0).toFixed(1)}`);
  show(0);
  window.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowLeft') show(cur + 1);
    else if (e.key === 'ArrowRight') show(cur - 1);
  });
  return { flipNext: () => show(cur + 1) };
}

// ------------------------------------------------------------ 画像（方式 2: createImageBitmap で表示の大きさに縮小して復号し、canvas に描く）
// 方式 1（img 要素）では、先読みで decode() 済みでも、めくった直後のフレームで 4K の画像の描画（縮小）に
// 数十 ms かかった。復号と縮小を先読みの側に寄せ、めくりは drawImage だけにする
async function screenImageBitmap(stage, ext, useWorker = false) {
  let worker = null, seq = 0;
  const pending = new Map();
  if (useWorker) {
    worker = new Worker('img-worker.js');
    worker.onmessage = (ev) => {
      const { id, bmp, error } = ev.data;
      const p = pending.get(id);
      pending.delete(id);
      if (p) error ? p.reject(new Error(error)) : p.resolve(bmp);
    };
  }
  const decodeInWorker = (url, maxW, maxH) => new Promise((resolve, reject) => {
    const id = ++seq;
    pending.set(id, { resolve, reject });
    worker.postMessage({ id, url, maxW, maxH });
  });
  const N = 12;
  const files = Array.from({ length: N }, (_, i) => `tvfile://localhost/images/page${String(i + 1).padStart(2, '0')}.${ext}`);
  const box = document.createElement('div');
  box.className = 'pdf-stage';
  box.style.background = '#111';
  stage.appendChild(box);
  const canvas = document.createElement('canvas');
  box.appendChild(canvas);
  const dpr = window.devicePixelRatio || 1;
  const cssW = box.clientWidth, cssH = box.clientHeight;
  canvas.style.width = cssW + 'px';
  canvas.style.height = cssH + 'px';
  canvas.width = Math.round(cssW * dpr);
  canvas.height = Math.round(cssH * dpr);
  const ctx = canvas.getContext('2d');
  const cache = new Map();
  const mod = (i) => ((i % N) + N) % N;
  const load = (i) => {
    i = mod(i);
    let e = cache.get(i);
    if (!e) {
      e = { bmp: null };
      const t = performance.now();
      const src = useWorker
        ? decodeInWorker(files[i], canvas.width, canvas.height)
        : fetch(files[i]).then((r) => r.blob())
        .then(async (blob) => {
          // 全体を一度復号してから枠の大きさに縮小する（どちらも createImageBitmap）。
          // 実測では WKWebView はこの復号でメインスレッドを 100 ms 前後止めた（docs/s0/tauri.md）
          const full = await createImageBitmap(blob);
          const sc = Math.min(canvas.width / full.width, canvas.height / full.height);
          const w = Math.round(full.width * sc), h = Math.round(full.height * sc);
          const bmp = await createImageBitmap(full, { resizeWidth: w, resizeHeight: h, resizeQuality: 'high' });
          full.close();
          return bmp;
        });
      e.ready = src
        .then((bmp) => { e.bmp = bmp; e.ms = performance.now() - t; })
        .catch((err) => log(`bitmap error ${files[i]} ${err}`));
      cache.set(i, e);
    }
    return e;
  };
  let cur = 0;
  const show = (i) => {
    cur = mod(i);
    const e = load(cur);
    let miss = null;
    if (e.bmp) {
      ctx.fillStyle = '#111';
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.drawImage(e.bmp, Math.floor((canvas.width - e.bmp.width) / 2), Math.floor((canvas.height - e.bmp.height) / 2));
    } else miss = 'miss';
    const keep = new Set();
    for (let d = -cfg.prefetch_behind; d <= cfg.prefetch_ahead; d++) keep.add(mod(cur + d));
    for (const [k, v] of cache) if (!keep.has(k)) { if (v.bmp) v.bmp.close(); cache.delete(k); }
    for (const k of keep) load(k);
    return miss;
  };
  const first = load(0);
  await first.ready;
  report(`image_bitmap_first_ms=${(first.ms || 0).toFixed(1)} canvas=${canvas.width}x${canvas.height}`);
  show(0);
  return { flipNext: () => show(cur + 1) };
}

// ------------------------------------------------------------ PDF（PDFium で Rust 側で画像にする）
async function screenPdf(stage) {
  const t0 = performance.now();
  const info = await invoke('pdf_info');
  const tInfo = performance.now() - t0;
  const box = document.createElement('div');
  box.className = 'pdf-stage';
  stage.appendChild(box);
  const canvas = document.createElement('canvas');
  box.appendChild(canvas);
  const dpr = window.devicePixelRatio || 1;
  const [pw, ph] = info.sizes[0];
  const availW = box.clientWidth - 32, availH = box.clientHeight - 32;
  const scale = Math.min(availW / pw, availH / ph);
  const cssW = Math.floor(pw * scale), cssH = Math.floor(ph * scale);
  canvas.style.width = cssW + 'px';
  canvas.style.height = cssH + 'px';
  canvas.width = Math.round(cssW * dpr);
  canvas.height = Math.round(cssH * dpr);
  const ctx = canvas.getContext('2d');
  const N = info.pages;
  const cache = new Map(); // page → { bmp, ready }
  const mod = (i) => ((i % N) + N) % N;
  const load = (i) => {
    i = mod(i);
    let e = cache.get(i);
    if (!e) {
      e = { bmp: null };
      const t = performance.now();
      e.ready = fetch(`tvpdf://localhost/render?page=${i}&w=${canvas.width}&h=${canvas.height}`)
        .then((r) => { if (!r.ok) throw new Error('status ' + r.status); return r.arrayBuffer(); })
        .then((buf) => {
          const dv = new DataView(buf);
          const w = dv.getUint32(0, true), h = dv.getUint32(4, true);
          return createImageBitmap(new ImageData(new Uint8ClampedArray(buf, 8, w * h * 4), w, h));
        })
        .then((bmp) => { e.bmp = bmp; e.ms = performance.now() - t; })
        .catch((err) => log(`pdf render error page ${i}: ${err}`));
      cache.set(i, e);
    }
    return e;
  };
  let cur = 0;
  const show = (i) => {
    cur = mod(i);
    const e = load(cur);
    let miss = null;
    if (e.bmp) {
      ctx.fillStyle = '#fff';
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.drawImage(e.bmp, Math.floor((canvas.width - e.bmp.width) / 2), Math.floor((canvas.height - e.bmp.height) / 2));
    } else miss = 'miss';
    const keep = new Set();
    for (let d = -cfg.prefetch_behind; d <= cfg.prefetch_ahead; d++) keep.add(mod(cur + d));
    for (const [k, v] of cache) if (!keep.has(k)) { if (v.bmp) v.bmp.close(); cache.delete(k); }
    for (const k of keep) load(k);
    return miss;
  };
  const first = load(0);
  await first.ready;
  report(`pdf_info_ms=${tInfo.toFixed(1)} pdfium_load_doc_ms=${info.load_ms.toFixed(1)} pdf_first_page_total_ms=${(first.ms || 0).toFixed(1)} canvas=${canvas.width}x${canvas.height} pages=${N}`);
  show(0);
  window.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowRight' || e.key === 'PageDown') show(cur + 1);
    else if (e.key === 'ArrowLeft' || e.key === 'PageUp') show(cur - 1);
  });
  return { flipNext: () => show(cur + 1) };
}

// ------------------------------------------------------------ PDF（pdf.js。WebView の中で描画。比較用）
async function screenPdfjs(stage) {
  const t0 = performance.now();
  const pdfjs = await import('./vendor/pdfjs/pdf.min.mjs');
  pdfjs.GlobalWorkerOptions.workerSrc = './vendor/pdfjs/pdf.worker.min.mjs';
  const tImport = performance.now() - t0;
  const data = await (await fetch('tvfile://localhost/sample.pdf')).arrayBuffer();
  const doc = await pdfjs.getDocument({ data, cMapUrl: './vendor/pdfjs/cmaps/', cMapPacked: true, isEvalSupported: false }).promise;
  const tLoad = performance.now() - t0;
  const box = document.createElement('div');
  box.className = 'pdf-stage';
  stage.appendChild(box);
  const canvas = document.createElement('canvas');
  box.appendChild(canvas);
  const dpr = window.devicePixelRatio || 1;
  const vp1 = (await doc.getPage(1)).getViewport({ scale: 1 });
  const availW = box.clientWidth - 32, availH = box.clientHeight - 32;
  const fit = Math.min(availW / vp1.width, availH / vp1.height);
  const cssW = Math.floor(vp1.width * fit), cssH = Math.floor(vp1.height * fit);
  canvas.style.width = cssW + 'px';
  canvas.style.height = cssH + 'px';
  canvas.width = Math.round(cssW * dpr);
  canvas.height = Math.round(cssH * dpr);
  const scale = canvas.width / vp1.width;
  const ctx = canvas.getContext('2d');
  const N = doc.numPages;
  const cache = new Map();
  const mod = (i) => ((i % N) + N) % N;
  const load = (i) => {
    i = mod(i);
    let e = cache.get(i);
    if (!e) {
      e = { bmp: null };
      const t = performance.now();
      e.ready = doc.getPage(i + 1).then(async (page) => {
        const vp = page.getViewport({ scale });
        const c = document.createElement('canvas');
        c.width = Math.floor(vp.width);
        c.height = Math.floor(vp.height);
        await page.render({ canvas: c, viewport: vp }).promise;
        e.bmp = await createImageBitmap(c);
        e.ms = performance.now() - t;
        if (cfg.measure_start_ms) report(`pdfjs_render page=${i} js_ms=${e.ms.toFixed(1)} size=${c.width}x${c.height}`);
      }).catch((err) => log(`pdfjs render error page ${i}: ${err}`));
      cache.set(i, e);
    }
    return e;
  };
  let cur = 0;
  const show = (i) => {
    cur = mod(i);
    const e = load(cur);
    let miss = null;
    if (e.bmp) {
      ctx.fillStyle = '#fff';
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.drawImage(e.bmp, 0, 0);
    } else miss = 'miss';
    const keep = new Set();
    for (let d = -cfg.prefetch_behind; d <= cfg.prefetch_ahead; d++) keep.add(mod(cur + d));
    for (const [k, v] of cache) if (!keep.has(k)) { if (v.bmp) v.bmp.close(); cache.delete(k); }
    for (const k of keep) load(k);
    return miss;
  };
  const first = load(0);
  await first.ready;
  report(`pdfjs_import_ms=${tImport.toFixed(1)} pdfjs_load_doc_ms=${tLoad.toFixed(1)} pdfjs_first_page_ms=${(first.ms || 0).toFixed(1)} canvas=${canvas.width}x${canvas.height} pages=${N}`);
  show(0);
  return { flipNext: () => show(cur + 1) };
}

async function main() {
  cfg = await invoke('config');
  document.getElementById('ver').textContent = `v${cfg.version} · S0 Tauri · ${cfg.screen}`;
  report(`dom_ready_ms=${sinceStart()} nav_start_ms=${cfg.measure_start_ms ? (performance.timeOrigin - cfg.measure_start_ms).toFixed(1) : 'NaN'} script_start_rel_ms=${performance.now().toFixed(1)}`);
  const stage = document.getElementById('stage');
  let r;
  try {
    switch (cfg.screen) {
      case 'empty': r = await screenEmpty(stage); break;
      case 'epub': r = await screenEpub(stage); break;
      case 'jpeg': r = await screenImage(stage, 'jpg'); break;
      case 'heic': r = await screenImage(stage, 'heic'); break;
      case 'jpeg-bitmap': r = await screenImageBitmap(stage, 'jpg'); break;
      case 'heic-bitmap': r = await screenImageBitmap(stage, 'heic'); break;
      case 'jpeg-worker': r = await screenImageBitmap(stage, 'jpg', true); break;
      case 'heic-worker': r = await screenImageBitmap(stage, 'heic', true); break;
      case 'pdf': r = await screenPdf(stage); break;
      case 'pdfjs': r = await screenPdfjs(stage); break;
      default: throw new Error('unknown screen ' + cfg.screen);
    }
  } catch (e) {
    log('error ' + e + ' ' + (e && e.stack));
    return;
  }
  report(`content_ready_ms=${sinceStart()}`);
  await afterNextPaint();
  report(`first_paint_ms=${sinceStart()} screen=${cfg.screen}`);
  if (r.flipNext) await autoflip(r.flipNext);
}
main();

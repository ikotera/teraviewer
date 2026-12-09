// teraviewer の画面の共通部分（文言の辞書・計測・コントラスト比の計算）。バンドラ無しの素の JS。
// 文言は Rust が初期化スクリプトで渡す辞書（window.__TV__.strings。正本は ui/strings/en.json）から引く。
'use strict';

const TV = window.__TV__ || { strings: {}, env: {}, state: {}, version: '?' };
const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const UI_LOCALE = 'en-US';
document.documentElement.lang = UI_LOCALE;
const formatNumber = new Intl.NumberFormat(UI_LOCALE).format;

/** 辞書の文言（無ければキーそのもの。抜けが画面で分かるように） */
function t(key) {
  const s = TV.strings && TV.strings[key];
  return typeof s === 'string' ? s : key;
}

/** `{名前}` を置き換えた文言 */
function fmt(key, args) {
  let s = t(key);
  for (const [k, v] of Object.entries(args || {})) s = s.split('{' + k + '}').join(String(v));
  return s;
}

/** data-t（文字）・data-t-title（ツールチップ）・data-t-placeholder（入力欄）を辞書の文言にする */
function applyStrings(root) {
  for (const e of root.querySelectorAll('[data-t]')) e.textContent = t(e.dataset.t);
  for (const e of root.querySelectorAll('[data-t-title]')) e.title = t(e.dataset.tTitle);
  for (const e of root.querySelectorAll('[data-t-aria-label]')) e.setAttribute('aria-label', t(e.dataset.tAriaLabel));
  for (const e of root.querySelectorAll('[data-t-placeholder]')) e.placeholder = t(e.dataset.tPlaceholder);
}

/** 計測の行を Rust に送る（TERAVIEWER_MEASURE のときだけ。Rust が起動からの時刻を付けて標準エラーに出す） */
function report(line) {
  if (TV.env && TV.env.measure) invoke('report', { line }).catch(() => {});
}

// 画面の JS の失敗は、計測のときは標準エラーにも出す（確認の自動化で見落とさないように）
window.addEventListener('error', (e) => report(`js_error ${e.message} at ${e.filename}:${e.lineno}`));
window.addEventListener('unhandledrejection', (e) => report(`js_error unhandled ${e.reason}`));

/** 次のフレームの描画（style・layout・paint）が終わった直後に解決する */
function afterNextPaint() {
  // 窓が見えていない（画面のロック・ディスプレイのスリープ・隠れた窓）と WebKit は描画を止め、rAF が来ない
  if (document.visibilityState === 'hidden') return new Promise((res) => setTimeout(res, 0));
  return new Promise((res) => requestAnimationFrame(() => {
    const ch = new MessageChannel();
    ch.port1.onmessage = () => res();
    ch.port2.postMessage(0);
  }));
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// 合成入力を送らず、確認の対象の WebView だけを撮る。通常の起動では何もしない。
async function captureWindowSnapshot() {
  if (!(TV.snapshot_enabled && TV.env.snapshot_delay_ms > 0 && TV.env.measure)) return;
  await sleep(TV.env.snapshot_delay_ms);
  try {
    const path = await invoke('debug_snapshot');
    report(`snapshot_done ok=1 path=${path}`);
  } catch (e) {
    report(`snapshot_done ok=0 ${e}`);
  }
}

function stats(arr) {
  if (!arr.length) return { n: 0 };
  const a = [...arr].sort((x, y) => x - y);
  const q = (p) => a[Math.min(a.length - 1, Math.floor(p * a.length))];
  const mean = a.reduce((s, v) => s + v, 0) / a.length;
  return { n: a.length, mean: +mean.toFixed(2), med: +q(0.5).toFixed(2), p95: +q(0.95).toFixed(2), max: +a[a.length - 1].toFixed(2) };
}

// ------------------------------------------------------------ コントラスト比（WCAG 2.x）

function parseColor(s) {
  const m = /rgba?\(([^)]+)\)/.exec(s || '');
  if (!m) return null;
  const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number);
  return { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 };
}

function over(fg, bg) {
  const a = fg.a;
  return { r: fg.r * a + bg.r * (1 - a), g: fg.g * a + bg.g * (1 - a), b: fg.b * a + bg.b * (1 - a), a: 1 };
}

function luminance(c) {
  const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); };
  return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b);
}

/** 要素の実際の背景色（透明な祖先を飛ばし、半透明は重ねる） */
function effectiveBg(el) {
  const layers = [];
  for (let e = el; e && e.nodeType === 1; e = e.parentElement) {
    const c = parseColor(getComputedStyle(e).backgroundColor);
    if (c && c.a > 0) { layers.push(c); if (c.a >= 1) break; }
  }
  let bg = { r: 255, g: 255, b: 255, a: 1 };
  const root = parseColor(getComputedStyle(document.documentElement).backgroundColor);
  if (root && root.a > 0) bg = over(root, bg);
  for (let i = layers.length - 1; i >= 0; i--) bg = over(layers[i], bg);
  return bg;
}

function contrastOf(el) {
  const cs = getComputedStyle(el);
  const bg = effectiveBg(el);
  const fg0 = parseColor(cs.color);
  if (!fg0) return null;
  const fg = over(fg0, bg);
  const l1 = luminance(fg), l2 = luminance(bg);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

/** 見えている文字の要素のコントラスト比を調べて、最小と 4.5 未満のものを返す */
function checkContrast(selectors) {
  const out = [];
  for (const sel of selectors) {
    for (const el of document.querySelectorAll(sel)) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0 || !el.textContent.trim()) continue;
      if (getComputedStyle(el).visibility === 'hidden') continue;
      const c = contrastOf(el);
      if (c != null) out.push({ sel, text: el.textContent.trim().slice(0, 16), c: +c.toFixed(2) });
    }
  }
  out.sort((a, b) => a.c - b.c);
  const scheme = matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  return { scheme, n: out.length, min: out.length ? out[0].c : null, below45: out.filter((x) => x.c < 4.5), lowest: out.slice(0, 5) };
}

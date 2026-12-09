// 画像の色調補正とフィルター（S9。R-032・R-033。参照アプリ: プレビューの「カラーを調整」）。画像の本と PDF の読書の窓。
// 補正そのものは Rust（tv_core::adjust）が、縮小して復号した後のページの画素に掛ける（ページの URL の `adj=`）。
// ここは値の形（AdjustCore。scripts/js_tests/adjust.html で試す）と、ツールバーのボタンから出す浮き窓（スライダー）。
// 値は本ごとの表示設定（BookSettings.adjust）に保存する。スライダーを動かしている間は見えているページだけを描き直し、
// 離したら保存して先読みも描き直す。
'use strict';

const AdjustCore = (() => {
  // 項目（並び・範囲）。符号つきは -100〜100、フィルターは 0〜100
  const TONE = ['brightness', 'contrast', 'gamma', 'saturation', 'temperature'];
  const FILTER = ['sharpen', 'denoise', 'white'];
  const KEYS = [...TONE, ...FILTER];
  const MONO = ['none', 'gray', 'bw'];
  const range = (k) => (TONE.includes(k) ? [-100, 100] : [0, 100]);

  /** 全部の項目を持つ形にする（無い・範囲の外・数でない値は 0 に丸める） */
  function normalize(a) {
    const o = {};
    for (const k of KEYS) {
      const [lo, hi] = range(k);
      const v = Math.round(Number(a && a[k]));
      o[k] = Number.isFinite(v) ? Math.max(lo, Math.min(hi, v)) : 0;
    }
    o.mono = a && MONO.includes(a.mono) ? a.mono : 'none';
    return o;
  }
  const isIdentity = (a) => { const n = normalize(a); return KEYS.every((k) => n[k] === 0) && n.mono === 'none'; };
  /** ページの URL の `adj=` の値（Rust の ImageAdjust::to_query と同じ並び）。補正なしは '' */
  function toQuery(a) {
    if (!a || isIdentity(a)) return '';
    const n = normalize(a);
    return [...KEYS.map((k) => n[k]), MONO.indexOf(n.mono)].join(',');
  }
  /** 保存する形（0 の項目は省く。Rust の serde と同じ） */
  function compact(a) {
    const n = normalize(a);
    const o = {};
    for (const k of KEYS) if (n[k]) o[k] = n[k];
    if (n.mono !== 'none') o.mono = n.mono;
    return o;
  }
  /** スライダーの横に出す値（ガンマは指数 2^(値/50)） */
  function label(k, v) {
    if (k === 'gamma') return (2 ** (v / 50)).toFixed(2);
    if (TONE.includes(k)) return v > 0 ? `+${v}` : String(v);
    return String(v);
  }
  return { TONE, FILTER, KEYS, MONO, range, normalize, isIdentity, toQuery, compact, label };
})();

/**
 * 浮き窓を作る。ctx: { get()（今の値）, live(値)（動かしている間）, commit(値)（保存）, anchor（ボタン）, host（置く要素） }
 */
function createAdjustPanel(ctx) {
  const A = AdjustCore;
  const pop = document.createElement('div');
  pop.id = 'adj-pop';
  pop.className = 'popover';
  pop.hidden = true;
  pop.setAttribute('role', 'dialog');
  pop.setAttribute('aria-label', t('adjust.title'));
  const row = (k) => `<div class="adj-row"><span class="adj-label">${t('adjust.' + k)}</span><span class="adj-val" data-v="${k}"></span></div>`
    + `<input type="range" data-k="${k}" min="${A.range(k)[0]}" max="${A.range(k)[1]}" step="1" value="0" aria-label="${t('adjust.' + k)}">`;
  pop.innerHTML = `<div class="adj-title">${t('adjust.title')}</div>${A.TONE.map(row).join('')}`
    + `<div class="adj-title sub">${t('adjust.filters')}</div>${A.FILTER.map(row).join('')}`
    + `<div class="adj-row"><span class="adj-label">${t('adjust.mode')}</span></div>`
    + `<div class="seg adj-mono" role="group" aria-label="${t('adjust.mode')}">${A.MONO.map((m) => `<button type="button" data-mono="${m}">${t('adjust.mono.' + m)}</button>`).join('')}</div>`
    + `<div class="adj-foot"><span class="adj-note">${t('adjust.note')}</span><button type="button" class="adj-reset">${t('adjust.reset')}</button></div>`;
  ctx.host.appendChild(pop);
  let value = A.normalize(ctx.get());

  function render() {
    for (const el of pop.querySelectorAll('input[data-k]')) {
      const k = el.dataset.k;
      if (document.activeElement !== el) el.value = String(value[k]);
      pop.querySelector(`[data-v="${k}"]`).textContent = A.label(k, value[k]);
    }
    for (const b of pop.querySelectorAll('[data-mono]')) b.classList.toggle('on', value.mono === b.dataset.mono);
    pop.querySelector('.adj-reset').disabled = A.isIdentity(value);
    ctx.anchor.classList.toggle('on', !pop.hidden || !A.isIdentity(ctx.get()));
  }
  for (const el of pop.querySelectorAll('input[data-k]')) {
    el.addEventListener('input', () => { value[el.dataset.k] = Number(el.value); render(); ctx.live(A.normalize(value)); });
    el.addEventListener('change', () => { value[el.dataset.k] = Number(el.value); render(); ctx.commit(A.normalize(value)); });
    // ダブルクリックでその項目だけ 0 に（プレビューのスライダーと同じ）
    el.addEventListener('dblclick', () => { value[el.dataset.k] = 0; render(); ctx.commit(A.normalize(value)); });
  }
  for (const b of pop.querySelectorAll('[data-mono]')) {
    b.addEventListener('click', () => { value.mono = b.dataset.mono; render(); ctx.commit(A.normalize(value)); });
  }
  pop.querySelector('.adj-reset').addEventListener('click', () => { value = A.normalize({}); render(); ctx.commit(value); });

  function toggle(open) {
    open = open != null ? open : pop.hidden;
    if (open) {
      value = A.normalize(ctx.get());
      pop.hidden = false;
      const br = ctx.anchor.getBoundingClientRect(), hr = ctx.host.getBoundingClientRect();
      const w = pop.offsetWidth || 260;
      pop.style.left = Math.max(8, Math.min(hr.width - w - 8, br.left - hr.left + br.width / 2 - w / 2)) + 'px';
    } else pop.hidden = true;
    ctx.anchor.setAttribute('aria-expanded', open ? 'true' : 'false');
    render();
  }
  document.addEventListener('mousedown', (e) => {
    if (!pop.hidden && !pop.contains(e.target) && !ctx.anchor.contains(e.target)) toggle(false);
  }, true);
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !pop.hidden) { e.preventDefault(); e.stopPropagation(); toggle(false); }
  }, true);
  return { toggle, render, isOpen: () => !pop.hidden, el: pop, set(v) { value = A.normalize(v); render(); } };
}

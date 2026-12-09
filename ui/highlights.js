// ハイライトとメモ（S9。R-028・R-042。参照アプリ: ブック）の画面の共通部分。EPUB（ui/epub.js）と PDF（ui/pdf.js）が使う。
// - HlCore: DOM に触れない純粋な関数（色・並べ方・CFI の比べ方・浮き窓の置き場所）。scripts/js_tests/highlights.html で試す
// - TvHL: 色を選ぶ小さな浮き窓（ブックと同じく黄・緑・青・ピンク・紫と下線、メモ、コピー／削除）、メモの入力、
//   サイドバーの一覧。保存は Rust（hl_add・hl_update・hl_delete。S4 の形式。本のファイルには書かない）
// 描き方は形式ごと: EPUB は CFI を DOM の範囲に戻して CSS Custom Highlight（::highlight）で塗る（ページ割り・文字の
// 大きさ・縦横を変えても DOM の範囲は同じなので、描き直しの計算が要らない）。PDF は保存した矩形（ページの点）を
// 描画の上の層に重ねる。
'use strict';

const HlCore = (() => {
  const COLORS = ['yellow', 'green', 'blue', 'pink', 'purple'];
  const ALL = [...COLORS, 'underline'];
  // ブックの色に近い値（ライト・ダーク）。文字が読めるよう、ライトは掛け合わせ、ダークは薄く重ねる
  const FILL = {
    yellow: [[255, 214, 10, 0.45], [255, 214, 10, 0.34]],
    green: [[120, 220, 90, 0.42], [110, 210, 90, 0.32]],
    blue: [[90, 170, 255, 0.40], [90, 160, 255, 0.36]],
    pink: [[255, 120, 170, 0.40], [255, 110, 160, 0.34]],
    purple: [[175, 130, 255, 0.40], [170, 125, 255, 0.36]],
  };
  const UNDERLINE = [224, 48, 56];

  const isColor = (c) => ALL.includes(c) || /^#[0-9a-fA-F]{6}$/.test(c || '');

  /** 塗りの色（CSS）。`#rrggbb`（ほかの端末が書いた色）は半透明にする */
  function fill(color, dark) {
    const f = FILL[color];
    if (f) { const [r, g, b, a] = f[dark ? 1 : 0]; return `rgba(${r}, ${g}, ${b}, ${a})`; }
    if (/^#[0-9a-fA-F]{6}$/.test(color || '')) {
      const n = parseInt(color.slice(1), 16);
      return `rgba(${n >> 16}, ${(n >> 8) & 255}, ${n & 255}, ${dark ? 0.34 : 0.42})`;
    }
    return fill('yellow', dark);
  }
  const underline = () => `rgb(${UNDERLINE.join(', ')})`;
  /** 見本の丸の色（不透明） */
  function swatch(color) {
    const f = FILL[color];
    if (f) return `rgb(${f[0].slice(0, 3).join(', ')})`;
    if (color === 'underline') return underline();
    return /^#[0-9a-fA-F]{6}$/.test(color || '') ? color : swatch('yellow');
  }

  /** EPUB の本文の文書に入れる CSS（::highlight の名前は `tv-hl-<色>`。`#rrggbb` は `tv-hl-x<16 進>`） */
  function highlightName(color) {
    if (ALL.includes(color)) return 'tv-hl-' + color;
    if (/^#[0-9a-fA-F]{6}$/.test(color || '')) return 'tv-hl-x' + color.slice(1).toLowerCase();
    return 'tv-hl-yellow';
  }
  function epubCss(dark, extraColors) {
    let css = '';
    for (const c of COLORS) css += `::highlight(${highlightName(c)}) { background-color: ${fill(c, dark)}; color: inherit; }\n`;
    for (const c of extraColors || []) if (!ALL.includes(c)) css += `::highlight(${highlightName(c)}) { background-color: ${fill(c, dark)}; color: inherit; }\n`;
    css += `::highlight(tv-hl-underline) { text-decoration: underline 2px ${underline()}; text-underline-offset: 3px; text-decoration-skip-ink: none; }\n`;
    // 押したハイライト（色の浮き窓を出している間）
    css += `::highlight(tv-hl-focus) { background-color: ${dark ? 'rgba(120, 170, 255, 0.35)' : 'rgba(10, 100, 220, 0.20)'}; }\n`;
    return css;
  }

  /** CFI の始めの位置を数の並びにする（段の番号・文字の位置。比べるため。確認の文字列・逃がしは読み飛ばす） */
  function cfiKey(cfi) {
    let s = String(cfi || '').replace(/^epubcfi\(/, '').replace(/\)$/, '');
    s = s.replace(/\^./g, '').replace(/\[[^\]]*\]/g, '');
    const parts = s.split(',');
    const start = parts.length >= 3 ? parts[0] + parts[1] : parts[0];
    const out = [];
    for (const m of start.matchAll(/[/:](\d+)/g)) out.push(Number(m[1]));
    return out;
  }
  function compareKeys(a, b) {
    for (let i = 0; i < Math.min(a.length, b.length); i++) if (a[i] !== b[i]) return a[i] - b[i];
    return a.length - b.length;
  }
  /** 本の中の順に並べる（EPUB は CFI、PDF はページ・文字の番号）。同じ位置は作った順 */
  function sortHighlights(list) {
    const key = (h) => (h.anchor && h.anchor.kind === 'pdf' ? [h.anchor.page, h.anchor.start, h.anchor.end] : cfiKey(h.anchor && h.anchor.cfi));
    return [...list].sort((a, b) => compareKeys(key(a), key(b)) || (a.created_at || 0) - (b.created_at || 0));
  }
  /** EPUB のハイライトの章（spine の位置。CFI の 2 つめの段 /6/N → N/2 - 1） */
  function chapterOf(cfi) {
    const k = cfiKey(cfi);
    return k.length >= 2 ? k[1] / 2 - 1 : -1;
  }
  /** 一覧に出す抜き書き（空白をまとめて 1 行、長ければ … で切る） */
  function excerpt(text, max) {
    const s = String(text || '').replace(/\s+/g, ' ').trim();
    const chars = [...s];
    return chars.length > max ? chars.slice(0, max).join('') + '…' : s;
  }
  /** 浮き窓の置き場所: 対象の矩形の上（入らなければ下）、左右は領域に収める。座標は同じ座標系の数 */
  function placePopover(rect, w, h, area, gap) {
    gap = gap == null ? 8 : gap;
    const cx = (rect.left + rect.right) / 2;
    const left = Math.max(area.left + 8, Math.min(area.right - w - 8, cx - w / 2));
    let top = rect.top - h - gap;
    let below = false;
    if (top < area.top + 4) { top = rect.bottom + gap; below = true; }
    if (top + h > area.bottom - 4) top = Math.max(area.top + 4, area.bottom - h - 4);
    return { left: Math.round(left), top: Math.round(top), below };
  }
  /** 矩形を領域に切り詰める（見えている所に浮き窓を出すため）。重ならなければ null */
  function clipRect(r, area) {
    const left = Math.max(r.left, area.left), right = Math.min(r.right, area.right);
    const top = Math.max(r.top, area.top), bottom = Math.min(r.bottom, area.bottom);
    return right > left && bottom > top ? { left, top, right, bottom } : null;
  }
  /** PDF の矩形（[x, y, 幅, 高さ]）が縦書きの列か（下線を右に引く） */
  const isVerticalRect = (r) => r[3] > r[2] * 1.6;

  return { COLORS, ALL, isColor, fill, underline, swatch, highlightName, epubCss, cfiKey, compareKeys, sortHighlights, chapterOf, excerpt, placePopover, clipRect, isVerticalRect };
})();

const TvHL = (() => {
  const C = HlCore;
  let pop = null, note = null, cur = null, noteCur = null;
  const LAST = 'tv.hl.lastColor';

  function lastColor() {
    try { const c = localStorage.getItem(LAST); return C.ALL.includes(c) ? c : 'yellow'; } catch (e) { return 'yellow'; }
  }
  function setLastColor(c) { try { if (C.ALL.includes(c)) localStorage.setItem(LAST, c); } catch (e) { /* 保存できなくても続ける */ } }

  function icon(path, vb) {
    return `<svg viewBox="${vb || '0 0 16 16'}" aria-hidden="true">${path}</svg>`;
  }
  function build() {
    if (pop) return;
    pop = document.createElement('div');
    pop.id = 'hl-pop';
    pop.className = 'hl-pop';
    pop.hidden = true;
    pop.setAttribute('role', 'toolbar');
    pop.setAttribute('aria-label', t('hl.popover'));
    let html = '<div class="hl-colors">';
    for (const c of C.ALL) {
      const name = t('hl.color.' + c);
      html += `<button type="button" class="hl-dot hl-c-${c}" data-color="${c}" title="${name}" aria-label="${name}">${c === 'underline' ? '<span>a</span>' : ''}</button>`;
    }
    html += '</div><div class="hl-sep"></div>';
    html += `<button type="button" class="hl-act" data-act="note">${icon('<path d="M3 2.5h10v7.5l-3.5 3.5H3z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M9.5 13.5V10H13" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M5.5 5.5h5M5.5 8h3" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>')}<span></span></button>`;
    html += `<button type="button" class="hl-act" data-act="copy">${icon('<rect x="5" y="5" width="8.5" height="9" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.3"/><path d="M3 10.5V3.5A1.5 1.5 0 0 1 4.5 2h6" fill="none" stroke="currentColor" stroke-width="1.3"/>')}<span></span></button>`;
    html += `<button type="button" class="hl-act" data-act="delete">${icon('<path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.7 9h5.6l.7-9" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>')}<span></span></button>`;
    pop.innerHTML = html;
    pop.querySelector('[data-act=note] span').textContent = t('hl.note');
    pop.querySelector('[data-act=copy] span').textContent = t('hl.copy');
    pop.querySelector('[data-act=delete] span').textContent = t('hl.delete');
    for (const b of pop.querySelectorAll('.hl-dot')) {
      b.addEventListener('mousedown', (e) => e.preventDefault()); // 本文の選択を消さない
      b.addEventListener('click', () => {
        const c = b.dataset.color;
        setLastColor(c);
        const o = cur;
        close();
        if (o && o.onColor) o.onColor(c);
      });
    }
    for (const b of pop.querySelectorAll('.hl-act')) {
      b.addEventListener('mousedown', (e) => e.preventDefault());
      b.addEventListener('click', () => {
        const o = cur;
        const act = b.dataset.act;
        close();
        if (!o) return;
        if (act === 'note' && o.onNote) o.onNote();
        else if (act === 'copy' && o.onCopy) o.onCopy();
        else if (act === 'delete' && o.onDelete) o.onDelete();
      });
    }
    document.body.appendChild(pop);

    note = document.createElement('div');
    note.id = 'hl-note';
    note.className = 'hl-note';
    note.hidden = true;
    note.setAttribute('role', 'dialog');
    note.innerHTML = '<div class="hl-note-quote"></div><textarea rows="5" spellcheck="true"></textarea><div class="hl-note-foot"><button type="button" data-act="cancel"></button><button type="button" data-act="done" class="primary"></button></div>';
    const ta = note.querySelector('textarea');
    ta.placeholder = t('hl.note.placeholder');
    ta.setAttribute('aria-label', t('hl.note.placeholder'));
    note.querySelector('[data-act=cancel]').textContent = t('hl.note.cancel');
    note.querySelector('[data-act=done]').textContent = t('hl.note.done');
    note.querySelector('[data-act=cancel]').addEventListener('click', () => closeNote(false));
    note.querySelector('[data-act=done]').addEventListener('click', () => closeNote(true));
    ta.addEventListener('keydown', (e) => {
      e.stopPropagation(); // ページ送りのキーにしない
      if (e.key === 'Escape') { e.preventDefault(); closeNote(false); }
      else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) { e.preventDefault(); closeNote(true); }
    });
    document.body.appendChild(note);

    document.addEventListener('mousedown', (e) => {
      if (cur && !pop.contains(e.target)) close();
      if (noteCur && !note.contains(e.target)) closeNote(true);
    }, true);
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && cur) { e.preventDefault(); e.stopPropagation(); close(); }
    }, true);
  }

  function area() {
    return { left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight };
  }

  /**
   * 色の浮き窓を出す。rect は窓の座標（client）。
   * opts: { rect, mode: 'new'|'edit', color, hasNote, onColor(c), onNote(), onCopy(), onDelete(), onClose() }
   */
  function open(opts) {
    build();
    closeNote(true);
    cur = opts;
    for (const b of pop.querySelectorAll('.hl-dot')) b.classList.toggle('on', opts.mode === 'edit' && b.dataset.color === opts.color);
    pop.querySelector('[data-act=copy]').hidden = opts.mode === 'edit' || !opts.onCopy;
    pop.querySelector('[data-act=delete]').hidden = opts.mode !== 'edit';
    pop.querySelector('[data-act=note] span').textContent = t(opts.hasNote ? 'hl.editNote' : 'hl.note');
    pop.hidden = false;
    const r = pop.getBoundingClientRect();
    const p = C.placePopover(opts.rect, r.width, r.height, area(), 8);
    pop.style.left = p.left + 'px';
    pop.style.top = p.top + 'px';
    pop.classList.toggle('below', p.below);
  }
  function close() {
    if (!pop || pop.hidden) { cur = null; return; }
    pop.hidden = true;
    const o = cur;
    cur = null;
    if (o && o.onClose) o.onClose();
  }
  const isOpen = () => !!(pop && !pop.hidden);

  /** メモの入力。opts: { rect, text（今のメモ）, quote（抜き書き）, onSave(text), onCancel() } */
  function openNote(opts) {
    build();
    close();
    noteCur = opts;
    const ta = note.querySelector('textarea');
    ta.value = opts.text || '';
    note.querySelector('.hl-note-quote').textContent = C.excerpt(opts.quote || '', 80);
    note.hidden = false;
    const r = note.getBoundingClientRect();
    const p = C.placePopover(opts.rect, r.width, r.height, area(), 10);
    note.style.left = p.left + 'px';
    note.style.top = p.top + 'px';
    setTimeout(() => { ta.focus(); ta.setSelectionRange(ta.value.length, ta.value.length); }, 0);
  }
  function closeNote(save) {
    if (!note || note.hidden) { noteCur = null; return; }
    note.hidden = true;
    const o = noteCur;
    noteCur = null;
    if (!o) return;
    const text = note.querySelector('textarea').value.replace(/\s+$/, '');
    if (save && o.onSave && text !== (o.text || '')) o.onSave(text);
    else if (o.onCancel) o.onCancel();
  }
  const isNoteOpen = () => !!(note && !note.hidden);

  /**
   * サイドバーの一覧。items: [{ h, location }]（本の中の順）。opts: { onClick(h), current（ID） }
   */
  function renderList(container, items, opts) {
    container.textContent = '';
    if (!items.length) {
      const d = document.createElement('div');
      d.className = 'side-empty hl-empty';
      d.textContent = t('hl.list.empty');
      container.appendChild(d);
      return;
    }
    const frag = document.createDocumentFragment();
    for (const { h, location } of items) {
      const el = document.createElement('div');
      el.className = 'hl-item' + (opts.current === h.id ? ' cur' : '');
      el.tabIndex = 0;
      el.dataset.id = h.id;
      const meta = document.createElement('div');
      meta.className = 'hl-meta';
      const sw = document.createElement('span');
      sw.className = 'hl-sw hl-c-' + (C.ALL.includes(h.color) ? h.color : 'x');
      if (!C.ALL.includes(h.color)) sw.style.background = C.swatch(h.color);
      const loc = document.createElement('span');
      loc.className = 'hl-loc';
      loc.textContent = location || '';
      meta.append(sw, loc);
      const tx = document.createElement('div');
      tx.className = 'hl-tx' + (h.color === 'underline' ? ' u' : '');
      tx.textContent = C.excerpt(h.text || '', 160);
      el.append(meta, tx);
      if (h.note) {
        const nt = document.createElement('div');
        nt.className = 'hl-nt';
        nt.textContent = C.excerpt(h.note, 240);
        el.appendChild(nt);
      }
      el.addEventListener('click', () => opts.onClick && opts.onClick(h));
      el.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); opts.onClick && opts.onClick(h); } });
      frag.appendChild(el);
    }
    container.appendChild(frag);
  }
  function headText(n) {
    return n === 1 ? fmt('hl.list.countOne', { count: n }) : fmt('hl.list.count', { count: formatNumber(n) });
  }

  return { open, close, isOpen, openNote, closeNote, isNoteOpen, renderList, headText, lastColor, setLastColor };
})();

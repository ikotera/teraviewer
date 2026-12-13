// PDF の読書の窓（S8。参照アプリ: プレビュー）。描画・並べ方・先読み・拡大・全画面・サムネールは画像の本と
// 共通（ui/reader.js）。ここは PDF だけのもの: パスワード、目次（サイドバー）、ページラベル、リンクと「戻る」、
// 注釈の内容、検索（索引は Rust が裏で作る）、文字の選択とコピー。
// - 描いたページの上に、重ねる層（#ovl）を置き、検索の当たり・選択の矩形を描く。リンク・注釈・文字の当たり判定は
//   ページの点の座標で行う（PdfCore.fromCss）。
// - 文字の選択は、描いた画像の上で「文字ごとの矩形」から計算する（PdfCore.caretAt・rangeRects）。コピーは、選んだ
//   文字を画面の外の要素（#selbuf）に入れて DOM の選択にし、OS の「コピー」（⌘C）で copy イベントに渡す。
'use strict';

/** パスワード付きの PDF（S8）: パスワードを尋ね、開けたら読書の窓を始める。パスワードは保存しない */
function startPdfLocked() {
  const panel = document.getElementById('pwpanel');
  const input = document.getElementById('pw');
  const errEl = document.getElementById('pw-err');
  const env = TV.env || {};
  const dbg = parsePdfDebug(env.pdf);
  panel.hidden = false;
  document.getElementById('pw-title').textContent = fmt('pdf.pw.title', { title: B.title || '' });
  document.getElementById('pw-version').textContent = fmt('app.version', { version: TV.version });
  errEl.hidden = !(B.pdf && B.pdf.wrong_password);
  input.focus();
  report(`pdf_locked row=${B.row}`);
  let busy = false;
  async function submit(pw) {
    if (busy || !pw) return;
    busy = true;
    try {
      const boot = await invoke('pdf_unlock', { password: pw });
      input.value = '';
      if (boot.pdf && boot.pdf.locked) {
        errEl.hidden = false;
        input.focus();
        report('pdf_unlock ok=0');
        if (dbg.pw != null) snap();
        return;
      }
      if (!boot.sid) {
        panel.hidden = true;
        Object.assign(B, boot);
        showPlaceholder();
        return;
      }
      Object.assign(B, boot);
      panel.hidden = true;
      report(`pdf_unlock ok=1 sid=${boot.sid}`);
      startViewer();
    } catch (e) {
      report(`js_error pdf_unlock ${e}`);
    } finally {
      busy = false;
    }
  }
  document.getElementById('pwform').addEventListener('submit', (e) => { e.preventDefault(); submit(input.value); });
  // 確認用（TERAVIEWER_PDF=pw=…）: 違うパスワードを入れた画面・正しいパスワードで開いた画面を撮る
  function snap() {
    if (!(env.snapshot_delay_ms > 0 && env.measure)) return;
    sleep(env.snapshot_delay_ms).then(() => invoke('debug_snapshot')
      .then((p) => report(`snapshot_done ok=1 path=${p}`)).catch((e) => report(`snapshot_done ok=0 ${e}`)));
  }
  if (dbg.pw != null) setTimeout(() => { input.value = dbg.pw; submit(dbg.pw); }, 300);
  else snap();
}

/** 確認用の指定（TERAVIEWER_PDF=`toc=1,search=語,hit=2,sel=0:3:15,annot=1,link=1,goto=iv,pw=…`） */
function parsePdfDebug(s) {
  const o = {};
  for (const kv of String(s || '').split(',')) {
    const i = kv.indexOf('=');
    if (i > 0) o[kv.slice(0, i).trim()] = kv.slice(i + 1);
  }
  return o;
}

function startPdf(V) {
  const { S, H, B: BK, scroller, sheet } = V;
  const $ = (id) => document.getElementById(id);
  const env = TV.env || {};
  const dbg = parsePdfDebug(env.pdf);
  const SIZES = BK.pdf.pages; // ページの大きさ（点）
  const sizeOf = (p) => SIZES[p] || [612, 792];
  const P = {
    labels: null, labelsDone: false, outline: null, flat: [], info: new Map(), text: new Map(),
    sel: null, hits: [], hitSel: -1, query: '', truncated: false, indexed: 0, total: S.n, done: false,
    back: [], annots: true, wantY: null, pinned: null, ver: 0,
  };
  const ovl = document.createElement('div');
  ovl.id = 'ovl';
  (V.layer || sheet).appendChild(ovl); // ページと同じ層（v0.12.1。スクロールする #sheet には描かない）
  const layers = new Map(); // page → { el, key }
  const selbuf = $('selbuf');
  const pop = $('ann-pop');

  // ツールバー・帯の PDF だけの部品を出す
  $('pdf-search').hidden = false;
  $('side-head').hidden = false;
  document.body.classList.add('is-pdf');

  // ------------------------------------------------------------ ページラベル（R-039）

  const labelOf = (p) => (P.labels && P.labels[p]) || String(p + 1);
  H.label = (p) => labelOf(p);
  H.indicator = (page, sp) => {
    if (sp) {
      const a = sp[0], b = sp[sp.length - 1];
      if (P.labels && (P.labels[a] || P.labels[b]) && (labelOf(a) !== String(a + 1) || labelOf(b) !== String(b + 1))) {
        return `${labelOf(a)}–${labelOf(b)}（${a + 1}–${b + 1} / ${S.n}）`;
      }
      return fmt('reader.pageSpread', { first: a + 1, last: b + 1, count: S.n });
    }
    return PdfCore.pageLabel(P.labels, page, S.n);
  };
  async function loadLabels() {
    try {
      const [labels, done] = await invoke('pdf_labels', { sid: S.sid });
      P.labels = labels.length ? labels : null;
      P.labelsDone = done;
      V.updateIndicators();
      if (S.thumbs) V.drawThumbs();
      if (P.side === 'toc') renderToc();
    } catch (e) { report(`js_error pdf_labels ${e}`); }
  }
  listen('pdf-labels', () => loadLabels());
  loadLabels();

  // ------------------------------------------------------------ 重ねる層（検索の当たり・選択）

  function fracOf(p) {
    const c = V.cache.get(p);
    return c && c.crop && c.frac ? c.frac : null;
  }

  function rectEl(cls, r) {
    const d = document.createElement('div');
    d.className = cls;
    d.style.left = r[0] + 'px';
    d.style.top = r[1] + 'px';
    d.style.width = r[2] + 'px';
    d.style.height = r[3] + 'px';
    return d;
  }

  function buildLayer(p, place, el) {
    el.textContent = '';
    const local = { x: 0, y: 0, w: place.w, h: place.h };
    const size = sizeOf(p);
    const frac = fracOf(p);
    // ハイライト（S9）: 保存した矩形（ページの点）を描画の座標に重ねる。拡大・余白の削除・並べ方が変わっても
    // ページの点から計算し直すので、正しい所に出る
    for (const h of HLP.byPage.get(p) || []) {
      const focus = HLP.focus && HLP.focus.id === h.id;
      for (const r of hlRects(h)) {
        const css = PdfCore.toCss(r, local, size, frac);
        let cls = 'hl-mark';
        if (h.color === 'underline') cls += HlCore.isVerticalRect(r) ? ' hl-u v' : ' hl-u';
        else cls += ' hl-c-' + (HlCore.ALL.includes(h.color) ? h.color : 'x');
        if (focus) cls += ' focus';
        const d = rectEl(cls, css);
        if (!HlCore.ALL.includes(h.color)) d.style.background = HlCore.fill(h.color, matchMedia('(prefers-color-scheme: dark)').matches);
        d.dataset.hl = h.id;
        el.appendChild(d);
      }
    }
    const t = P.text.get(p);
    if (!t) return;
    P.hits.forEach((h, i) => {
      if (h.page !== p) return;
      for (const r of PdfCore.rangeRects(t.rects, h.start, h.start + h.len)) {
        el.appendChild(rectEl(i === P.hitSel ? 'hl-hit cur' : 'hl-hit', PdfCore.toCss(r, local, size, frac)));
      }
    });
    if (P.sel && P.sel.p === p) {
      const [s, e] = PdfCore.ordered(P.sel.a, P.sel.b);
      for (const r of PdfCore.rangeRects(t.rects, s, e)) el.appendChild(rectEl('hl-sel', PdfCore.toCss(r, local, size, frac)));
    }
  }

  function syncLayers() {
    for (const [p, l] of layers) if (!V.placed.has(p)) { l.el.remove(); layers.delete(p); }
    for (const [p, place] of V.placed) {
      let l = layers.get(p);
      if (!l) { l = { el: document.createElement('div'), key: '' }; l.el.className = 'po'; ovl.appendChild(l.el); layers.set(p, l); }
      const f = fracOf(p);
      const key = `${place.w.toFixed(1)}x${place.h.toFixed(1)}|${f ? [f.x, f.y, f.w, f.h].join(',') : '-'}|${P.ver}|${P.text.has(p) ? 1 : 0}`;
      l.el.style.left = place.x + 'px';
      l.el.style.top = place.y + 'px';
      l.el.style.width = place.w + 'px';
      l.el.style.height = place.h + 'px';
      if (l.key !== key) { l.key = key; buildLayer(p, place, l.el); }
    }
  }

  H.placed = () => {
    syncLayers();
    if (P.wantY && V.placed.has(P.wantY.p)) {
      const w = P.wantY;
      P.wantY = null;
      const place = V.placed.get(w.p);
      const [, cy] = PdfCore.toCss([0, w.y, 0, 0], place, sizeOf(w.p), fracOf(w.p));
      if (V.isCont() || sheet.offsetHeight > scroller.clientHeight + 2) scroller.scrollTop = Math.max(0, cy - 16);
    }
    loadSoon();
  };
  const bump = () => { P.ver++; syncLayers(); };

  // 見えているページのリンク・注釈・文字を、めくりが止まってから読む（連打のあいだは PDFium を描画に空ける）
  let loadTimer = null;
  function loadSoon() {
    clearTimeout(loadTimer);
    loadTimer = setTimeout(loadVisible, 220);
  }
  async function loadVisible() {
    for (const p of [...V.placed.keys()]) {
      if (!P.info.has(p)) {
        P.info.set(p, null);
        invoke('pdf_page_info', { sid: S.sid, page: p }).then((i) => { P.info.set(p, i); trim(P.info, 24); })
          .catch((e) => { P.info.delete(p); report(`js_error pdf_page_info ${e}`); });
      }
      await ensureText(p);
    }
  }
  function trim(map, n) { while (map.size > n) map.delete(map.keys().next().value); }
  const textWait = new Map();
  function ensureText(p) {
    if (P.text.has(p)) return Promise.resolve(P.text.get(p));
    if (textWait.has(p)) return textWait.get(p);
    const pr = invoke('pdf_page_text', { sid: S.sid, page: p }).then((t) => {
      const v = { chars: PdfCore.chars(t.text), rects: Float32Array.from(t.rects) };
      P.text.set(p, v);
      trim(P.text, 16);
      textWait.delete(p);
      bump();
      return v;
    }).catch((e) => { textWait.delete(p); report(`js_error pdf_page_text ${e}`); return null; });
    textWait.set(p, pr);
    return pr;
  }

  // ------------------------------------------------------------ 位置（マウス → ページの点）

  function hit(e) {
    const r = sheet.getBoundingClientRect();
    const x = e.clientX - r.left, y = e.clientY - r.top;
    for (const [p, place] of V.placed) {
      if (x >= place.x && x <= place.x + place.w && y >= place.y && y <= place.y + place.h) {
        return { p, pt: PdfCore.fromCss(x, y, place, sizeOf(p), fracOf(p)), sx: x, sy: y };
      }
    }
    return null;
  }
  function ptOn(p, e) {
    const r = sheet.getBoundingClientRect();
    const place = V.placed.get(p);
    if (!place) return null;
    return PdfCore.fromCss(e.clientX - r.left, e.clientY - r.top, place, sizeOf(p), fracOf(p));
  }
  function linkAt(h) {
    const i = P.info.get(h.p);
    return i ? i.links.find((l) => PdfCore.contains(l.rect, h.pt[0], h.pt[1], 1)) : null;
  }
  function annotAt(h) {
    const i = P.info.get(h.p);
    if (!i || !P.annots) return null;
    return i.annots.find((a) => (a.quads.length ? a.quads : [a.rect]).some((q) => PdfCore.contains(q, h.pt[0], h.pt[1], 1)));
  }
  function textAt(h, tol) {
    const t = P.text.get(h.p);
    return t ? PdfCore.charAt(t.rects, h.pt[0], h.pt[1], tol) : -1;
  }

  // ------------------------------------------------------------ マウス: カーソル・注釈の内容・リンク・選択

  let moveRaf = 0, hoverAnn = null, hoverTimer = null;
  H.move = (e) => {
    if (moveRaf) return;
    const ev = { clientX: e.clientX, clientY: e.clientY };
    moveRaf = requestAnimationFrame(() => {
      moveRaf = 0;
      const h = hit(ev);
      let cur = '';
      let ann = null;
      scroller.title = '';
      if (h) {
        const l = linkAt(h);
        ann = annotAt(h);
        if (l) {
          cur = 'pointer';
          scroller.title = l.uri ? l.uri : (l.page != null ? fmt('pdf.link.page', { label: labelOf(l.page) }) : t('pdf.link.other'));
        } else if (ann) cur = 'help';
        else if (textAt(h, 1) >= 0) cur = 'text';
      }
      scroller.style.cursor = cur;
      if (ann !== hoverAnn && !P.pinned) {
        hoverAnn = ann;
        clearTimeout(hoverTimer);
        if (ann) hoverTimer = setTimeout(() => showAnnot(ann, h.p), 250);
        else hideAnnot();
      }
    });
  };
  scroller.addEventListener('mouseleave', () => { if (!P.pinned) hideAnnot(); scroller.style.cursor = ''; });

  H.down = (e) => {
    if (e.button !== 0) return false;
    const h = hit(e);
    if (!h || linkAt(h) || annotAt(h)) return false;
    const t = P.text.get(h.p);
    if (!t || textAt(h, 2) < 0) return false;
    hideAnnot(true);
    e.preventDefault();
    scroller.focus({ preventScroll: true });
    const p = h.p;
    if (e.detail >= 2) {
      // ダブルクリックで単語、3 回で行
      const w = PdfCore.textAtPoint(t.chars, t.rects, h.pt[0], h.pt[1]);
      if (w) {
        let a, b;
        if (e.detail >= 3) {
          a = w.index; b = w.index;
          while (a > 0 && t.chars[a - 1] !== '\n') a--;
          while (b < t.chars.length && t.chars[b] !== '\n') b++;
        } else {
          a = w.start;
          b = w.end;
        }
        setSel({ p, a, b });
      }
      return true;
    }
    const a = PdfCore.caretAt(t.rects, h.pt[0], h.pt[1]);
    const onHl = e.shiftKey ? null : hlAt(h); // ハイライトの上を押して離したら、色の変更・メモ・削除（S9）
    if (!e.shiftKey || !P.sel || P.sel.p !== p) setSel({ p, a, b: a });
    else setSel({ p, a: P.sel.a, b: a });
    const onMove = (ev) => {
      const pt = ptOn(p, ev);
      if (!pt) return;
      const b = PdfCore.caretAt(t.rects, pt[0], pt[1]);
      if (b >= 0 && b !== P.sel.b) setSel({ p, a: P.sel.a, b });
    };
    const onUp = () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
      if (P.sel && P.sel.a === P.sel.b) {
        setSel(null);
        if (onHl) openPdfHlEdit(onHl, p);
      } else if (P.sel) {
        report(`pdf_select page=${P.sel.p} chars=${Math.abs(P.sel.b - P.sel.a)}`);
        showSelPop(); // 選び終えたら色の浮き窓（S9。ブックと同じ）
      }
    };
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return true;
  };
  H.click = (e) => {
    const h = hit(e);
    if (h) {
      const l = linkAt(h);
      if (l) { followLink(l); return true; }
      const ann = annotAt(h);
      if (ann) { P.pinned = ann; showAnnot(ann, h.p); return true; }
      const hh = hlAt(h);
      if (hh) { openPdfHlEdit(hh, h.p); return true; }
    }
    if (P.pinned || !pop.hidden) { hideAnnot(true); return true; }
    if (P.sel) { setSel(null); return true; }
    return false;
  };

  // ------------------------------------------------------------ 注釈の内容（R-037。編集はしない）

  function showAnnot(a, p) {
    const place = V.placed.get(p);
    if (!place) return;
    $('ann-kind').textContent = t('pdf.annot.' + a.kind) !== 'pdf.annot.' + a.kind ? t('pdf.annot.' + a.kind) : t('pdf.annot');
    $('ann-meta').textContent = [a.author, a.modified].filter(Boolean).join('　');
    $('ann-body').textContent = a.contents || '';
    pop.hidden = false;
    const r = PdfCore.toCss(a.rect, place, sizeOf(p), fracOf(p));
    const body = $('body').getBoundingClientRect(), sr = sheet.getBoundingClientRect();
    const ax = sr.left - body.left + r[0], ay = sr.top - body.top + r[1] + r[3];
    const w = Math.min(320, body.width - 24);
    pop.style.width = w + 'px';
    pop.style.left = Math.max(12, Math.min(body.width - w - 12, ax)) + 'px';
    const hgt = pop.offsetHeight;
    pop.style.top = (ay + 6 + hgt < body.height - 8 ? ay + 6 : Math.max(8, sr.top - body.top + r[1] - hgt - 6)) + 'px';
    report(`pdf_annot shown kind=${a.kind} chars=${(a.contents || '').length}`);
  }
  function hideAnnot(unpin) {
    if (unpin) P.pinned = null;
    if (P.pinned) return;
    clearTimeout(hoverTimer);
    hoverAnn = null;
    pop.hidden = true;
  }

  // ------------------------------------------------------------ リンク（R-038）と戻る

  function goTo(page, y, pushBack) {
    if (pushBack) {
      P.back.push({ page: S.page, top: scroller.scrollTop });
      if (P.back.length > 50) P.back.shift();
      $('btn-back').hidden = false;
    }
    P.wantY = y != null ? { p: page, y } : null;
    V.goPage(page);
    if (P.wantY && V.placed.has(page)) H.placed();
  }
  function goBack() {
    const b = P.back.pop();
    $('btn-back').hidden = P.back.length === 0;
    if (!b) return;
    V.goPage(b.page);
    if (V.isCont()) scroller.scrollTop = b.top;
    report(`pdf_back page=${b.page}`);
  }
  function followLink(l) {
    if (l.page != null) {
      report(`pdf_link page=${l.page} y=${l.y}`);
      goTo(l.page, l.y, true);
    } else if (l.uri && PdfCore.safeUrl(l.uri)) {
      invoke('open_external', { url: l.uri }).catch((e) => report(`js_error open_external ${e}`));
    } else {
      showMsgBriefly(t('pdf.link.other'));
    }
  }
  $('btn-back').addEventListener('click', () => goBack());

  let msgTimer = null;
  function showMsgBriefly(text) {
    const el = $('toast');
    el.textContent = text;
    el.hidden = false;
    clearTimeout(msgTimer);
    msgTimer = setTimeout(() => { el.hidden = true; }, 2200);
  }

  // ------------------------------------------------------------ 選択とコピー（R-041）

  function selText() {
    if (!P.sel) return '';
    const t = P.text.get(P.sel.p);
    if (!t) return '';
    const [s, e] = PdfCore.ordered(P.sel.a, P.sel.b);
    return PdfCore.rangeText(t.chars, s, e);
  }
  function setSel(sel) {
    P.sel = sel;
    bump();
    const text = selText();
    selbuf.textContent = text;
    const ds = window.getSelection();
    const inField = document.activeElement && /^(input|textarea)$/i.test(document.activeElement.localName);
    if (text && !inField) {
      // OS の「コピー」（⌘C・編集メニュー）が使えるよう、DOM の選択にしておく
      const r = document.createRange();
      r.selectNodeContents(selbuf);
      ds.removeAllRanges();
      ds.addRange(r);
    } else if (ds.rangeCount && selbuf.contains(ds.anchorNode)) {
      ds.removeAllRanges();
    }
  }
  document.addEventListener('copy', (e) => {
    const ds = window.getSelection();
    if (!P.sel || !(ds && ds.anchorNode && selbuf.contains(ds.anchorNode))) return;
    const text = selText();
    if (!text) return;
    e.clipboardData.setData('text/plain', text);
    e.preventDefault();
    report(`pdf_copy chars=${PdfCore.chars(text).length}`);
  });
  function selectAll() {
    const p = S.page;
    ensureText(p).then((t) => {
      if (t && t.chars.length) setSel({ p, a: 0, b: t.chars.length });
    });
  }

  /** 選んでいる範囲（S9 のハイライトで使う）: ページ＋文字の範囲＋矩形（Rust の pdf_anchor と同じ形） */
  async function selectionAnchor() {
    if (!P.sel) return null;
    const [s, e] = PdfCore.ordered(P.sel.a, P.sel.b);
    return invoke('pdf_anchor', { sid: S.sid, page: P.sel.p, start: s, end: e });
  }
  /** マウスの位置の単語（S12 の辞書の連携の下準備。送る処理は S12） */
  function wordAt(clientX, clientY) {
    const h = hit({ clientX, clientY });
    if (!h) return null;
    const t = P.text.get(h.p);
    return t ? PdfCore.textAtPoint(t.chars, t.rects, h.pt[0], h.pt[1]) : null;
  }
  /**
   * どこでもポップアップ辞書への受け渡し（S12。ui/dict-core.js の DictCore.at から呼ぶ）。点（読書の窓の CSS 画素）の
   * 単語。ページの上でない・文字の索引がまだ無い・文字の無い所（スキャンの PDF・図）は null（辞書のアプリは OCR に戻る）
   */
  function dictAt(clientX, clientY) {
    const top = document.elementFromPoint(clientX, clientY);
    if (!top || !scroller.contains(top)) return null;
    const h = hit({ clientX, clientY });
    if (!h) return null;
    const t = P.text.get(h.p);
    if (!t) { ensureText(h.p); return null; }
    const w = PdfCore.hoverAt(t.chars, t.rects, h.pt[0], h.pt[1], DictCore.RADIUS);
    if (!w) return null;
    const place = V.placed.get(h.p);
    const r = sheet.getBoundingClientRect();
    const k = w.index * 4;
    const c = PdfCore.toCss([t.rects[k], t.rects[k + 1], t.rects[k + 2], t.rects[k + 3]], place, sizeOf(h.p), fracOf(h.p));
    return DictCore.result(w.before, w.after, null, { vertical: w.vertical, rect: [r.left + c[0], r.top + c[1], c[2], c[3]] });
  }
  window.__tvPdf = { selectionAnchor, wordAt, dictAt, state: () => ({ page: S.page, sel: P.sel, hits: P.hits.length, back: P.back.length }) };

  // ------------------------------------------------------------ ハイライトとメモ（S9。R-042。参照アプリ: ブック）
  // 保存は Rust（S4 の形式。ページ＋文字の番号の範囲＋矩形（ページの点）。本のファイルには書かない）。描くのは重ねる層
  // （buildLayer）で、矩形をページの点から描画の座標に直す（拡大・余白の削除・並べ方が変わっても正しい所に出る）。

  const HLP = { list: [], byPage: new Map(), focus: null, head: false };
  function hlReindex() {
    HLP.byPage = new Map();
    for (const h of HLP.list) {
      if (!h.anchor || h.anchor.kind !== 'pdf') continue;
      if (!HLP.byPage.has(h.anchor.page)) HLP.byPage.set(h.anchor.page, []);
      HLP.byPage.get(h.anchor.page).push(h);
    }
  }
  /** ハイライトの矩形（ページの点）。保存した矩形が無ければ（ほかの端末の古い記録等）、文字の矩形から作る */
  function hlRects(h) {
    const a = h.anchor;
    if (a.rects && a.rects.length) return a.rects;
    const t = P.text.get(a.page);
    return t ? PdfCore.rangeRects(t.rects, a.start, a.end) : [];
  }
  async function loadHls() {
    const t0 = performance.now();
    try {
      HLP.list = await invoke('hl_list', { kind: 'pdf', sid: S.sid });
    } catch (e) { HLP.list = []; report(`js_error hl_list ${e}`); }
    hlReindex();
    bump();
    if (P.side === 'hls') renderHlList();
    report(`pdf_hl_loaded n=${HLP.list.length} ms=${(performance.now() - t0).toFixed(1)}`);
  }
  loadHls();
  V.reloadHighlights = loadHls; // ほかの端末で変わったハイライトを読み直す（S11）

  /** 押した所（ページの点）のハイライト（重なっていれば後に作った方） */
  function hlAt(h) {
    let best = null;
    for (const x of HLP.byPage.get(h.p) || []) {
      if (hlRects(x).some((r) => PdfCore.contains(r, h.pt[0], h.pt[1], 1)) && (!best || (x.created_at || 0) >= (best.created_at || 0))) best = x;
    }
    return best;
  }
  /** ページの点の矩形の並びを、窓の座標（client）の外接矩形にする（見えている所に切り詰める） */
  function clientRectOfRects(p, rects) {
    const place = V.placed.get(p);
    if (!place || !rects.length) return null;
    const sr = sheet.getBoundingClientRect();
    let box = null;
    for (const r of rects) {
      const [x, y, w, hh] = PdfCore.toCss(r, place, sizeOf(p), fracOf(p));
      const q = { left: sr.left + x, top: sr.top + y, right: sr.left + x + w, bottom: sr.top + y + hh };
      box = box ? { left: Math.min(box.left, q.left), top: Math.min(box.top, q.top), right: Math.max(box.right, q.right), bottom: Math.max(box.bottom, q.bottom) } : q;
    }
    const vr = scroller.getBoundingClientRect();
    return HlCore.clipRect(box, vr) || box;
  }
  function selRects() {
    if (!P.sel) return [];
    const t = P.text.get(P.sel.p);
    if (!t) return [];
    const [s, e] = PdfCore.ordered(P.sel.a, P.sel.b);
    return PdfCore.rangeRects(t.rects, s, e);
  }
  /** 文字を選び終えた: 色の浮き窓 */
  function showSelPop() {
    if (!P.sel || P.sel.a === P.sel.b) return;
    const rect = clientRectOfRects(P.sel.p, selRects());
    if (!rect) return;
    TvHL.open({
      rect, mode: 'new',
      onColor: (c) => { createPdfHl(c, false); },
      onNote: () => { createPdfHl(TvHL.lastColor(), true); },
      onCopy: () => { try { document.execCommand('copy'); } catch (e) { report(`js_error hl_copy ${e}`); } },
    });
    report(`pdf_hl_popover mode=new page=${P.sel.p}`);
  }
  async function createPdfHl(color, withNote) {
    TvHL.close();
    if (!P.sel || P.sel.a === P.sel.b) return null;
    try {
      const a = await selectionAnchor();
      if (!a) return null;
      const h = await invoke('hl_add', { kind: 'pdf', sid: S.sid, anchor: a.anchor, color, note: null, text: a.text });
      TvHL.setLastColor(color);
      HLP.list.push(h);
      hlReindex();
      setSel(null);
      if (P.side === 'hls') renderHlList();
      report(`pdf_hl_added id=${h.id} color=${color} page=${h.anchor.page} rects=${h.anchor.rects ? h.anchor.rects.length : 0}`);
      if (withNote) openPdfHlNote(h);
      return h;
    } catch (e) {
      report(`js_error hl_add ${e}`);
      showMsgBriefly(t('hl.error'));
      return null;
    }
  }
  function setHlFocus(h) { HLP.focus = h || null; bump(); }
  function openPdfHlEdit(h, p) {
    setHlFocus(h);
    const rect = clientRectOfRects(p, hlRects(h));
    if (!rect) return;
    TvHL.open({
      rect, mode: 'edit', color: h.color, hasNote: !!h.note,
      onColor: (c) => pdfHlUpdate(h, { color: c }),
      onNote: () => openPdfHlNote(h),
      onDelete: () => pdfHlDelete(h),
      onClose: () => setHlFocus(null),
    });
    report(`pdf_hl_popover mode=edit id=${h.id}`);
  }
  function openPdfHlNote(h) {
    setHlFocus(h);
    const vr = scroller.getBoundingClientRect();
    const rect = clientRectOfRects(h.anchor.page, hlRects(h)) || { left: vr.left + vr.width / 2 - 1, right: vr.left + vr.width / 2 + 1, top: vr.top + 60, bottom: vr.top + 61 };
    TvHL.openNote({
      rect, text: h.note || '', quote: h.text || '',
      onSave: (text) => { pdfHlUpdate(h, { note: text }); setHlFocus(null); },
      onCancel: () => setHlFocus(null),
    });
  }
  function hlReplace(n) {
    const i = HLP.list.findIndex((x) => x.id === n.id);
    if (i >= 0) HLP.list[i] = n; else HLP.list.push(n);
    if (HLP.focus && HLP.focus.id === n.id) HLP.focus = n;
    hlReindex();
  }
  async function pdfHlUpdate(h, patch) {
    try {
      const n = await invoke('hl_update', { kind: 'pdf', sid: S.sid, id: h.id, color: patch.color || null, note: patch.note != null ? patch.note : null });
      hlReplace(n);
      if (patch.color) TvHL.setLastColor(patch.color);
      bump();
      if (P.side === 'hls') renderHlList();
      report(`pdf_hl_updated id=${n.id} color=${n.color} note=${n.note ? [...n.note].length : 0}`);
      return n;
    } catch (e) { report(`js_error hl_update ${e}`); return null; }
  }
  async function pdfHlDelete(h) {
    try {
      await invoke('hl_delete', { kind: 'pdf', sid: S.sid, id: h.id });
      HLP.list = HLP.list.filter((x) => x.id !== h.id);
      if (HLP.focus && HLP.focus.id === h.id) HLP.focus = null;
      hlReindex();
      bump();
      if (P.side === 'hls') renderHlList();
      report(`pdf_hl_deleted id=${h.id}`);
    } catch (e) { report(`js_error hl_delete ${e}`); }
  }
  function renderHlList() {
    HLP.head = true;
    $('side-head-note').textContent = TvHL.headText(HLP.list.length);
    $('side-progress').hidden = true;
    const items = HlCore.sortHighlights(HLP.list).map((h) => ({ h, location: fmt('hl.page', { label: labelOf(h.anchor.page) }) }));
    TvHL.renderList($('side-list'), items, { current: HLP.focus && HLP.focus.id, onClick: (h) => goToPdfHl(h) });
  }
  function goToPdfHl(h) {
    const rs = hlRects(h);
    const y = rs.length ? Math.max(0, Math.min(...rs.map((r) => r[1])) - 24) : null;
    goTo(h.anchor.page, y, false);
    setHlFocus(h);
    clearTimeout(HLP.flash);
    HLP.flash = setTimeout(() => { if (HLP.focus && HLP.focus.id === h.id && !TvHL.isOpen() && !TvHL.isNoteOpen()) setHlFocus(null); }, 1500);
    scroller.focus({ preventScroll: true });
    report(`pdf_hl_goto id=${h.id} page=${h.anchor.page}`);
  }

  // ------------------------------------------------------------ サイドバー: 目次（R-036）・検索の結果

  function setTabs(mode) {
    $('side-thumbs').classList.toggle('on', mode === 'thumbs');
    $('side-toc').classList.toggle('on', mode === 'toc');
    $('side-hits').classList.toggle('on', mode === 'search');
    $('side-hls').classList.toggle('on', mode === 'hls');
    $('side-hits').hidden = !P.query;
  }
  H.side = (mode) => {
    P.side = mode;
    setTabs(mode);
    const list = $('side-list');
    list.hidden = !(mode === 'toc' || mode === 'search' || mode === 'hls');
    if (mode === 'toc') renderToc();
    if (mode === 'search') renderHits();
    if (mode === 'hls') renderHlList();
    else if (mode !== 'search' && HLP.head) {
      // 一覧の見出し（件数）を、検索の見出しに戻す
      HLP.head = false;
      if (P.query) updateHead(); else $('side-head-note').textContent = '';
    }
  };
  $('side-thumbs').addEventListener('click', () => V.setSide('thumbs'));
  $('side-toc').addEventListener('click', () => V.setSide('toc'));
  $('side-hits').addEventListener('click', () => V.setSide('search'));
  $('side-hls').addEventListener('click', () => V.setSide('hls'));

  async function renderToc() {
    const list = $('side-list');
    if (!P.outline) {
      list.textContent = '';
      try {
        P.outline = await invoke('pdf_outline', { sid: S.sid });
      } catch (e) { P.outline = []; report(`js_error pdf_outline ${e}`); }
      P.flat = PdfCore.flattenOutline(P.outline);
      if (P.side !== 'toc') return;
    }
    list.textContent = '';
    if (!P.flat.length) {
      const d = document.createElement('div');
      d.className = 'side-empty';
      d.textContent = t('pdf.toc.empty');
      list.appendChild(d);
      return;
    }
    P.flat.forEach((it, i) => {
      const el = document.createElement('div');
      el.className = 'toc-item';
      el.style.paddingLeft = 14 + it.depth * 14 + 'px';
      const lb = document.createElement('span');
      lb.className = 'toc-label';
      lb.textContent = it.label || '—';
      el.appendChild(lb);
      if (it.page != null) {
        const pg = document.createElement('span');
        pg.className = 'toc-page';
        pg.textContent = labelOf(it.page);
        el.appendChild(pg);
      }
      if (it.page != null || it.uri) {
        el.tabIndex = 0;
        el.addEventListener('click', () => {
          if (it.uri) { invoke('open_external', { url: it.uri }).catch(() => {}); return; }
          goTo(it.page, it.y, false);
          scroller.focus({ preventScroll: true });
        });
      } else el.classList.add('heading');
      el.dataset.i = String(i);
      list.appendChild(el);
    });
    markToc(true);
  }
  function currentY() {
    // 今のページの、見えている範囲の上から 4 分の 1 の所（点）。ページ全体が見えていれば、上の方にある見出しも
    // 「今の項目」に数える（プレビューに近い）
    const place = V.placed.get(S.page);
    if (!place) return 0;
    const top = Math.max(place.y, scroller.scrollTop);
    const bottom = Math.min(place.y + place.h, scroller.scrollTop + scroller.clientHeight);
    const y = bottom > top ? top + (bottom - top) * 0.25 : top;
    return PdfCore.fromCss(place.x, y, place, sizeOf(S.page), fracOf(S.page))[1];
  }
  function markToc(scroll) {
    if (P.side !== 'toc' || !P.flat.length) return;
    const idx = PdfCore.currentOutline(P.flat, S.page, currentY());
    const items = $('side-list').querySelectorAll('.toc-item');
    items.forEach((el) => el.classList.toggle('cur', Number(el.dataset.i) === idx));
    const cur = idx >= 0 ? $('side-list').querySelector(`.toc-item[data-i="${idx}"]`) : null;
    if (scroll && cur) cur.scrollIntoView({ block: 'center' });
  }
  let markTimer = null;
  H.moved = () => {
    clearTimeout(markTimer);
    markTimer = setTimeout(() => markToc(true), 120);
  };

  // ------------------------------------------------------------ 検索（R-040）

  const searchEl = $('pdf-search');
  function openSearch() { searchEl.focus(); searchEl.select(); }
  searchEl.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      const q = searchEl.value.trim();
      if (q && q === P.query && P.hits.length) nextHit(e.shiftKey ? -1 : 1);
      else runSearch(q);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      searchEl.value = '';
      clearSearch();
      scroller.focus({ preventScroll: true });
    }
  });
  searchEl.addEventListener('search', () => { if (!searchEl.value) clearSearch(); });

  function clearSearch() {
    P.query = '';
    P.hits = [];
    P.hitSel = -1;
    bump();
    if (S.side === 'search') V.setSide(S.lastSide === 'search' ? 'thumbs' : S.lastSide);
    setTabs(S.side);
  }

  let searchSeq = 0;
  async function runSearch(q, keep) {
    q = (q || '').trim();
    if (!q) { clearSearch(); return; }
    const seq = ++searchSeq;
    const t0 = performance.now();
    if (!keep) { P.hitSel = -1; }
    P.query = q;
    if (S.side !== 'search') V.setSide('search');
    $('side-head-note').textContent = t('pdf.searching');
    try {
      const r = await invoke('pdf_search', { sid: S.sid, query: q, max: 500 });
      if (seq !== searchSeq) return;
      P.hits = r.hits;
      P.truncated = r.truncated;
      P.indexed = r.indexed;
      P.total = r.total;
      P.done = r.done;
      report(`pdf_search_ui query_chars=${PdfCore.chars(q).length} hits=${r.hits.length} indexed=${r.indexed}/${r.total} done=${r.done} roundtrip_ms=${(performance.now() - t0).toFixed(1)} search_ms=${r.search_ms.toFixed(2)}`);
    } catch (e) {
      P.hits = [];
      report(`js_error pdf_search ${e}`);
    }
    for (const h of P.hits) if (V.placed.has(h.page)) ensureText(h.page);
    bump();
    renderHits();
    if (!keep && P.hits.length && P.hitSel < 0 && dbg.hit == null) { /* 選ぶまで移らない（プレビューと同じ） */ }
  }

  // 索引づくりの進み具合（Rust の裏のスレッドから）。作れたページから当てるため、途中でも探し直す
  let lastRerun = 0;
  listen('pdf-index', (ev) => {
    const [sid, done, total] = ev.payload;
    if (sid !== S.sid) return;
    P.indexed = done;
    P.total = total;
    P.done = done >= total;
    updateHead();
    const now = performance.now();
    // 当たりが上限（500 件）で打ち切られた後は、索引が進んでも一覧は変わらない（当たりはページの順）ので
    // 探し直さない（めくりの間に 500 件の一覧を作り直さない）
    if (P.query && P.truncated) return;
    if (P.query && (P.done || now - lastRerun > 600)) {
      lastRerun = now;
      runSearch(P.query, true);
    }
  });

  function updateHead() {
    if (P.side === 'hls') { $('side-head-note').textContent = TvHL.headText(HLP.list.length); $('side-progress').hidden = true; return; }
    let s;
    if (!P.query) s = t('pdf.search');
    else s = fmt(P.truncated ? 'pdf.hitsMore' : P.hits.length === 1 ? 'pdf.hitsOne' : 'pdf.hits', { count: formatNumber(P.hits.length), query: P.query });
    $('side-head-note').textContent = s;
    const prog = $('side-progress');
    if (P.query && !P.done) {
      prog.hidden = false;
      prog.textContent = fmt('pdf.indexing', { done: P.indexed, total: P.total });
    } else prog.hidden = true;
  }

  function renderHits() {
    if (P.side !== 'search') return;
    const list = $('side-list');
    list.textContent = '';
    updateHead();
    setTabs('search');
    const frag = document.createDocumentFragment();
    P.hits.forEach((h, i) => {
      const el = document.createElement('div');
      el.className = 'hit' + (i === P.hitSel ? ' cur' : '');
      el.tabIndex = 0;
      const ch = document.createElement('div');
      ch.className = 'hit-ch';
      ch.textContent = fmt('pdf.hitPage', { label: labelOf(h.page) });
      const tx = document.createElement('div');
      tx.className = 'hit-tx';
      const mk = document.createElement('mark');
      mk.textContent = h.matched;
      tx.append(document.createTextNode(h.before), mk, document.createTextNode(h.after));
      el.append(ch, tx);
      el.addEventListener('click', () => goToHit(i));
      frag.appendChild(el);
    });
    list.appendChild(frag);
  }

  async function goToHit(i) {
    const h = P.hits[i];
    if (!h) return;
    P.hitSel = i;
    for (const el of $('side-list').querySelectorAll('.hit.cur')) el.classList.remove('cur');
    const el = $('side-list').children[i];
    if (el) { el.classList.add('cur'); el.scrollIntoView({ block: 'nearest' }); }
    const t0 = await ensureText(h.page);
    let y = null;
    if (t0) {
      const rs = PdfCore.rangeRects(t0.rects, h.start, h.start + h.len);
      if (rs.length) y = Math.max(0, rs[0][1] - 24);
    }
    goTo(h.page, y, false);
    bump();
    report(`pdf_hit_shown page=${h.page} start=${h.start} text=${JSON.stringify(t0 ? PdfCore.rangeText(t0.chars, h.start, h.start + h.len) : '')}`);
  }
  function nextHit(d) {
    if (!P.hits.length) return;
    const i = P.hitSel < 0 ? (d > 0 ? 0 : P.hits.length - 1) : (P.hitSel + d + P.hits.length) % P.hits.length;
    goToHit(i);
  }

  // ------------------------------------------------------------ ページへ移動（ラベルか通し番号。⌥⌘G）

  const pageInput = $('pageinput');
  function openGoto() {
    pageInput.hidden = false;
    $('pageno').hidden = true;
    pageInput.value = labelOf(S.page);
    pageInput.focus();
    pageInput.select();
  }
  function closeGoto() {
    pageInput.hidden = true;
    $('pageno').hidden = false;
  }
  $('pageno').addEventListener('click', openGoto);
  pageInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      const p = PdfCore.resolvePage(pageInput.value, P.labels, S.n);
      if (p < 0) { showMsgBriefly(fmt('pdf.goto.notFound', { input: pageInput.value })); return; }
      closeGoto();
      V.goPage(p);
      scroller.focus({ preventScroll: true });
    } else if (e.key === 'Escape') {
      e.preventDefault();
      closeGoto();
      scroller.focus({ preventScroll: true });
    }
  });
  pageInput.addEventListener('blur', closeGoto);

  // ------------------------------------------------------------ キー・メニュー

  H.key = (e) => {
    const inField = e.target && /^(input|textarea)$/i.test(e.target.localName);
    if (e.metaKey && !e.ctrlKey) {
      const k = e.key.toLowerCase();
      if (k === 'f' && !e.altKey) { e.preventDefault(); openSearch(); return true; }
      if (k === 'g' && e.altKey) { e.preventDefault(); openGoto(); return true; }
      if (k === 'g') { e.preventDefault(); nextHit(e.shiftKey ? -1 : 1); return true; }
      if (e.key === '[') { e.preventDefault(); goBack(); return true; }
      if (k === 'a' && !inField) { e.preventDefault(); selectAll(); return true; }
      return false;
    }
    if (e.key === 'Escape' && !inField) {
      if (!pop.hidden) { hideAnnot(true); return true; }
      if (P.sel) { setSel(null); return true; }
      if (P.query) { searchEl.value = ''; clearSearch(); return true; }
    }
    return false;
  };

  H.menu = (id) => {
    switch (id) {
      case 'r-find': openSearch(); return true;
      case 'r-find-next': nextHit(1); return true;
      case 'r-find-prev': nextHit(-1); return true;
      case 'r-toc': V.setSide(S.side === 'toc' ? null : 'toc'); return true;
      case 'r-goto': openGoto(); return true;
      case 'r-hl': if (P.sel && P.sel.a !== P.sel.b) createPdfHl(TvHL.lastColor(), false); return true;
      case 'r-hl-note':
        if (P.sel && P.sel.a !== P.sel.b) createPdfHl(TvHL.lastColor(), true);
        else if (HLP.focus) openPdfHlNote(HLP.focus);
        return true;
      case 'r-hl-list': V.setSide(S.side === 'hls' ? null : 'hls'); return true;
      case 'r-back': goBack(); return true;
      case 'r-annots':
        P.annots = !P.annots;
        invoke('pdf_annotations', { sid: S.sid, shown: P.annots }).then(() => V.redraw()).catch((e) => report(`js_error pdf_annotations ${e}`));
        if (!P.annots) hideAnnot(true);
        return true;
      default: return false;
    }
  };

  // ------------------------------------------------------------ 確認用（TERAVIEWER_PDF）

  // 計測用（TERAVIEWER_PDF=flipsearch=語）: 自動めくりの最初の 1 回で検索を始め、索引づくりの間のめくりを測る
  if (dbg.flipsearch) {
    let started = false;
    listen('autoflip', () => {
      if (started) return;
      started = true;
      searchEl.value = dbg.flipsearch;
      runSearch(dbg.flipsearch);
    });
  }

  (async () => {
    if (!Object.keys(dbg).length || dbg.flipsearch) return;
    const t0 = performance.now();
    while (!S.firstShown && performance.now() - t0 < 10000) await sleep(50);
    await sleep(300);
    if (dbg.annots === '0') H.menu('r-annots');
    if (dbg.toc === '1') V.setSide('toc');
    if (dbg.goto) {
      const t2 = performance.now();
      while (!P.labelsDone && performance.now() - t2 < 5000) await sleep(50);
      const p = PdfCore.resolvePage(dbg.goto, P.labels, S.n);
      report(`pdf_goto input=${dbg.goto} page=${p}`);
      if (p >= 0) V.goPage(p);
    }
    if (dbg.search) {
      searchEl.value = dbg.search;
      await runSearch(dbg.search);
      if (dbg.wait_index === '1') {
        const t1 = performance.now();
        while (!P.done && performance.now() - t1 < 20000) await sleep(100);
        await runSearch(dbg.search, true);
      }
      if (dbg.hit != null) await goToHit(Number(dbg.hit));
    }
    if (dbg.link) {
      const p = S.page;
      await sleep(400);
      await loadVisible();
      await sleep(200);
      const info = P.info.get(p);
      const l = info && info.links.find((x) => x.page != null);
      report(`pdf_links page=${p} n=${info ? info.links.length : -1}`);
      if (l) followLink(l);
    }
    if (dbg.sel) {
      const [pg, s0, e0] = dbg.sel.split(':').map(Number);
      if (S.page !== pg) V.goPage(pg);
      await sleep(300);
      const tx = await ensureText(pg);
      setSel({ p: pg, a: s0, b: e0 });
      const anchor = await selectionAnchor();
      report('pdf_selcheck ' + JSON.stringify({ text: selText(), dom: String(window.getSelection()), anchor, chars: tx ? tx.chars.length : 0 }));
    }
    if (dbg.word) {
      const [pg, x, y] = dbg.word.split(':').map(Number);
      const tx = await ensureText(pg);
      report('pdf_word ' + JSON.stringify(tx ? PdfCore.textAtPoint(tx.chars, tx.rects, x, y) : null));
    }
    if (dbg.hltest) {
      // 確認用（S9。R-042）: 画面の中の関数とボタンの click で、選択 → 色 → 重ねた矩形が文字の矩形と同じ所か（拡大・連続
      // スクロール・余白の削除の後も）→ 色の変更・メモ → 一覧 → 削除（hltest=keep は削除しない）を確かめる
      const out = {};
      const wait = async (pred, ms) => { const t0 = performance.now(); while (!pred() && performance.now() - t0 < (ms || 4000)) await sleep(40); return pred(); };
      const pg = S.page;
      try {
        await wait(() => V.placed.has(pg));
        const tx = await ensureText(pg);
        const a0 = Math.min(3, Math.max(0, tx.chars.length - 2)), b0 = Math.min(tx.chars.length, a0 + 12);
        setSel({ p: pg, a: a0, b: b0 });
        showSelPop();
        out.popover = { ok: TvHL.isOpen() };
        const n0 = HLP.list.length;
        document.querySelector('#hl-pop [data-color="yellow"]').click();
        await wait(() => HLP.list.length > n0);
        const id = HLP.list[HLP.list.length - 1].id;
        const cur = () => HLP.list.find((x) => x.id === id);
        // 重ねた矩形と、文字の矩形から計算した窓の座標が 1.5 px 以内か
        const check = async (tag) => {
          await sleep(500);
          await wait(() => V.placed.has(pg));
          syncLayers();
          const marks = [...document.querySelectorAll(`#ovl .hl-mark[data-hl="${id}"]`)];
          const t2 = P.text.get(pg) || await ensureText(pg);
          const exp = PdfCore.rangeRects(t2.rects, a0, b0);
          const place = V.placed.get(pg), sr = sheet.getBoundingClientRect();
          let maxd = 0;
          exp.forEach((r, i) => {
            const [x, y, w, hh] = PdfCore.toCss(r, place, sizeOf(pg), fracOf(pg));
            const m = marks[i] && marks[i].getBoundingClientRect();
            if (!m) { maxd = Infinity; return; }
            maxd = Math.max(maxd, Math.abs(m.left - (sr.left + x)), Math.abs(m.top - (sr.top + y)), Math.abs(m.width - w), Math.abs(m.height - hh));
          });
          out[tag] = { marks: marks.length, rects: exp.length, maxDiff: +maxd.toFixed(2), ok: marks.length === exp.length && marks.length > 0 && maxd <= 1.5 };
        };
        out.create = { text: cur().text, rects: (cur().anchor.rects || []).length, ok: cur().color === 'yellow' && cur().anchor.start === a0 && cur().anchor.end === b0 && (cur().text || '').length > 0 };
        await check('placed');
        V.setZoom('custom', 1.8);
        goToPdfHl(cur());
        await check('zoomed');
        $('lay-continuous').click();
        await sleep(900);
        goToPdfHl(cur());
        await check('continuous');
        $('btn-crop').click();
        await sleep(1500);
        goToPdfHl(cur());
        await check('cropped');
        $('btn-crop').click();
        await sleep(800);
        $('lay-single').click();
        await sleep(800);
        V.setZoom('fit', 1);
        goToPdfHl(cur());
        await sleep(500);
        // 押したときの当たり（ハイライトの真ん中の点）と色の変更
        const r0 = hlRects(cur())[0];
        const hitH = hlAt({ p: pg, pt: [r0[0] + r0[2] / 2, r0[1] + r0[3] / 2] });
        openPdfHlEdit(hitH, pg);
        out.hitTest = { ok: !!hitH && hitH.id === id && TvHL.isOpen() };
        document.querySelector('#hl-pop [data-color="pink"]').click();
        await wait(() => cur().color === 'pink');
        out.recolor = { ok: cur().color === 'pink' && !!document.querySelector(`#ovl .hl-mark.hl-c-pink[data-hl="${id}"]`) };
        openPdfHlNote(cur());
        document.querySelector('#hl-note textarea').value = 'pdf note';
        document.querySelector('#hl-note [data-act="done"]').click();
        await wait(() => cur().note === 'pdf note');
        out.note = { ok: cur().note === 'pdf note' };
        V.setSide('hls');
        await sleep(200);
        const items = [...$('side-list').querySelectorAll('.hl-item')];
        out.list = { n: items.length, head: $('side-head-note').textContent, ok: items.length === HLP.list.length && items.some((x) => x.dataset.id === id) };
        if (dbg.hltest !== 'keep') {
          openPdfHlEdit(cur(), pg);
          document.querySelector('#hl-pop [data-act="delete"]').click();
          await wait(() => !cur());
          const stored = await invoke('hl_list', { kind: 'pdf', sid: S.sid });
          out.remove = { ok: !cur() && !stored.some((x) => x.id === id) && !document.querySelector(`#ovl .hl-mark[data-hl="${id}"]`) };
        }
        if (dbg.hlside !== '1') V.setSide(null);
        // 撮影用（S9）: 最後に押したハイライトの浮き窓を開いたままにする
        if (dbg.hlpop === '1' && cur()) openPdfHlEdit(cur(), pg);
      } catch (e) {
        out.error = String(e) + ' ' + (e && e.stack);
      }
      out.ok = Object.values(out).every((x) => !x || typeof x !== 'object' || x.ok !== false) && !out.error;
      report('pdf_hltest ' + JSON.stringify(out));
    }
    if (dbg.annot === '1') {
      await sleep(300);
      await loadVisible();
      await sleep(200);
      const p = S.page;
      const info = P.info.get(p);
      const a = info && info.annots[0];
      report(`pdf_annots page=${p} n=${info ? info.annots.length : -1}`);
      if (a) { P.pinned = a; showAnnot(a, p); }
    }
  })().catch((e) => report(`js_error pdf_debug ${e}`));
}

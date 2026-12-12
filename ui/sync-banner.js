// ほかの端末の新しい読書位置の知らせ（S11。R-006。docs/steps/S11.md）。バンドラ無しの素の JS。
//
// 同期（Rust の tv-sync のスレッド）が、開いている本の位置がほかの端末で新しくなったのを見つけると、窓に
// `sync-position` を送る。ここでは勝手に移らず、窓の上に小さな帯を出して尋ねる（ブックの「最後に読んだ位置へ
// 移動しますか」に倣う）。「Go」で移り、「Not Now」は今の位置を覚え直す（この端末の位置を新しくする）。
// 読書の操作は止めない（帯はモーダルではない）。新しい知らせが来たら差し替える。
'use strict';

const SyncBanner = (() => {
  const timeFmt = new Intl.DateTimeFormat('en-US', { hour: 'numeric', minute: '2-digit' });
  const dayFmt = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });

  /** 知らせの時刻の表記（今日なら時刻だけ） */
  function when(ms, now) {
    const d = new Date(ms), n = new Date(now == null ? Date.now() : now);
    const same = d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate();
    return same ? timeFmt.format(d) : dayFmt.format(d);
  }

  /**
   * 帯の文言（DOM に触れない。試験で使う）。`kind` は `page`（画像・PDF）か `epub`。
   * 戻り値: { title, detail, go }
   */
  function message(n, kind, now) {
    const loc = (n && n.locator) || {};
    const pct = Math.max(0, Math.min(100, Math.round(((n && n.progress) || 0) * 100)));
    let title, go;
    if (kind !== 'epub' && loc.kind === 'page' && Number.isFinite(loc.page)) {
      title = fmt('sync.titlePage', { page: loc.page + 1 });
      go = fmt('sync.goPage', { page: loc.page + 1 });
    } else {
      title = fmt('sync.titlePercent', { percent: pct });
      go = t('sync.go');
    }
    const at = when((n && n.updated_at) || 0, now);
    const dev = n && typeof n.device === 'string' ? n.device.trim().slice(0, 64) : '';
    const detail = dev ? fmt('sync.detail', { device: dev, time: at }) : fmt('sync.detailUnknown', { time: at });
    return { title, detail, go };
  }

  let current = null; // { onGo, onStay }

  function el(id) { return document.getElementById(id); }

  function hide() {
    const b = el('sync-banner');
    if (b) b.hidden = true;
    current = null;
  }

  /** 帯を出す（`handlers.go()` で移る、`handlers.stay()` で今の位置のまま） */
  function show(n, kind, handlers) {
    const b = el('sync-banner');
    if (!b || !n) return;
    const m = message(n, kind);
    el('sync-banner-title').textContent = m.title;
    el('sync-banner-detail').textContent = m.detail;
    el('sync-banner-go').textContent = m.go;
    current = handlers || {};
    b.hidden = false;
    report(`sync_banner_shown kind=${kind} progress=${(n.progress || 0).toFixed(3)} title=${JSON.stringify(m.title)}`);
    // 確認用（TERAVIEWER_SYNC_ANSWER=go|stay）: 撮影の後にボタンを click する（合成の OS の操作は送らない）
    const ans = TV.env && TV.env.sync_answer;
    if (ans === 'go' || ans === 'stay') setTimeout(() => { if (!b.hidden) el(ans === 'go' ? 'sync-banner-go' : 'sync-banner-stay').click(); }, 4000);
  }

  function wire() {
    const go = el('sync-banner-go'), stay = el('sync-banner-stay');
    if (!go || !stay || go.dataset.wired) return;
    go.dataset.wired = '1';
    go.addEventListener('click', () => {
      const h = current; hide();
      if (h && h.go) h.go();
      report('sync_banner_answer go');
    });
    stay.addEventListener('click', () => {
      const h = current; hide();
      if (h && h.stay) h.stay();
      report('sync_banner_answer stay');
    });
  }

  /**
   * 読書の窓につなぐ: `sync-position` を受けて帯を出し、窓ができる前に来た知らせも取りに行く。
   * `opts`: { kind, go(locator), stay(), highlights() }
   */
  function install(opts) {
    wire();
    const onNotice = (n) => { if (n) show(n, opts.kind, { go: () => opts.go(n.locator, n), stay: opts.stay }); };
    const reload = () => { if (opts.highlights) { report('sync_highlights_reload'); opts.highlights(); } };
    listen('sync-position', (ev) => {
      // 窓に残る分は取り出して消す（同じ知らせを 2 回出さない）
      invoke('sync_take_notice').catch(() => {});
      onNotice(ev.payload);
    });
    listen('sync-highlights', () => { invoke('sync_take_notice').catch(() => {}); reload(); });
    // 窓の読み込みの前に来た知らせ（位置・ハイライトの変化）
    invoke('sync_take_notice').then((p) => {
      if (!p) return;
      onNotice(p.position);
      if (p.highlights) reload();
    }).catch(() => {});
  }

  return { message, when, show, hide, install, isShown: () => !!current };
})();

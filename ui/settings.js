// 設定の窓（外観・端末間の同期・データの場所）
'use strict';

/** 同期の状態の表示（DOM に触れない。試験で使う）: { last, msgs: [{text, err}] } */
function syncStatusLines(s, now) {
  const out = { last: '', msgs: [] };
  if (!s || !s.enabled) { out.last = t('settings.syncOff'); return out; }
  if (s.running) out.last = t('settings.syncing');
  else if (s.last) {
    const d = new Date(s.last), n = new Date(now == null ? Date.now() : now);
    const same = d.toDateString() === n.toDateString();
    const f = new Intl.DateTimeFormat('en-US', same
      ? { hour: 'numeric', minute: '2-digit' }
      : { year: 'numeric', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
    out.last = fmt('settings.syncLast', { time: (same ? 'Today, ' : '') + f.format(d) });
  } else out.last = t('settings.syncNever');
  for (const f of s.folders || []) {
    if (!f.ok) out.msgs.push({ text: fmt('settings.syncFolderError', { name: f.name, error: f.error || '' }), err: true });
    if (f.pending === 1) out.msgs.push({ text: fmt('settings.syncPendingOne', { name: f.name }) });
    else if (f.pending > 1) out.msgs.push({ text: fmt('settings.syncPending', { name: f.name, count: f.pending }) });
    if (f.skipped === 1) out.msgs.push({ text: fmt('settings.syncSkippedOne', { name: f.name }) });
    else if (f.skipped > 1) out.msgs.push({ text: fmt('settings.syncSkipped', { name: f.name, count: f.skipped }) });
  }
  return out;
}

(function () {
  if (!document.getElementById('themes')) return; // 試験のページ
  applyStrings(document);
  const box = document.getElementById('themes');
  let current = TV.state.theme || 'system';
  for (const mode of ['system', 'light', 'dark']) {
    const l = document.createElement('label');
    const r = document.createElement('input');
    r.type = 'radio';
    r.name = 'theme';
    r.value = mode;
    r.checked = mode === current;
    r.addEventListener('change', () => { if (r.checked) invoke('set_theme', { mode }); });
    l.appendChild(r);
    l.appendChild(document.createTextNode(t('theme.' + mode)));
    box.appendChild(l);
  }
  // メニューから外観を変えたときも合わせる
  listen('theme', (ev) => {
    current = ev.payload;
    for (const r of box.querySelectorAll('input')) r.checked = r.value === current;
  });

  // 端末間の同期（S11。R-006）
  const on = document.getElementById('sync-on');
  const now = document.getElementById('sync-now');
  const last = document.getElementById('sync-last');
  const msgs = document.getElementById('sync-msgs');
  function showSync(s) {
    on.checked = !!(s && s.enabled);
    now.disabled = !on.checked || !!(s && s.running);
    const v = syncStatusLines(s);
    last.textContent = v.last;
    msgs.textContent = '';
    for (const m of v.msgs) {
      const d = document.createElement('div');
      d.textContent = m.text;
      if (m.err) d.className = 'err';
      msgs.appendChild(d);
    }
  }
  // どこでもポップアップ辞書との連携（S12）
  const dictOn = document.getElementById('dict-on');
  dictOn.checked = TV.state.dict_link !== false;
  dictOn.addEventListener('change', () => { invoke('dict_link_set_enabled', { on: dictOn.checked }).catch(() => {}); });
  on.checked = TV.state.sync !== false;
  on.addEventListener('change', () => { invoke('sync_set_enabled', { on: on.checked }).catch(() => {}); });
  now.addEventListener('click', () => { invoke('sync_now').catch(() => {}); });
  listen('sync-status', (ev) => showSync(ev.payload));
  invoke('sync_status').then((s) => { showSync(s); report(`settings_sync enabled=${s.enabled} last=${s.last || 0} folders=${(s.folders || []).length}`); })
    .catch(() => {});

  document.getElementById('data-dir').textContent = TV.data_dir || '';
  document.title = t('settings.title');
  report('settings_ready');
  if (TV.env.settings) captureWindowSnapshot();
})();

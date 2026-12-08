// 設定の窓（外観・表記の言語・データの場所）
'use strict';
(function () {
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
  const lang = document.getElementById('lang');
  const o = document.createElement('option');
  o.value = TV.lang;
  o.textContent = t('lang.' + TV.lang);
  lang.appendChild(o);
  document.getElementById('data-dir').textContent = TV.data_dir || '';
  document.title = t('settings.title');
  report('settings_ready');
})();

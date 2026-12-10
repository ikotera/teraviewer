// 「Connect to Server」の窓（S10。R-005）。SMB の共有のフォルダにつないでライブラリに加える。
// パスワードは Rust に渡すだけで、画面には残さない（つないだら窓を閉じる。覚えるならキーチェーン）。
'use strict';
(function () {
  applyStrings(document);
  document.title = t('connect.title');
  const $ = (id) => document.getElementById(id);
  const url = $('url'), user = $('user'), pw = $('password'), remember = $('remember');
  const guest = $('as-guest'), named = $('as-user');
  const status = $('status');
  let busy = false;

  function sync() {
    const g = guest.checked;
    for (const e of [user, pw, remember]) e.disabled = g || busy;
    url.disabled = busy;
    $('connect').disabled = busy || !url.value.trim();
  }

  // アドレスに user@ があれば登録ユーザーにして名前を入れる
  url.addEventListener('input', () => {
    const m = /^smb:\/\/(?:([^@/;]+);)?([^@/:]+)@/i.exec(url.value.trim());
    if (m && !m[2].match(/^guest$/i)) {
      named.checked = true;
      if (!user.value) user.value = (m[1] ? m[1] + ';' : '') + decodeURIComponent(m[2]);
    }
    sync();
  });
  for (const r of [guest, named]) r.addEventListener('change', () => { sync(); if (named.checked) (user.value ? pw : user).focus(); });

  function show(msg, error) {
    status.textContent = msg || '';
    status.classList.toggle('error', !!error);
  }

  $('form').addEventListener('submit', async (e) => {
    e.preventDefault();
    if (busy || !url.value.trim()) return;
    busy = true; sync();
    show(t('connect.connecting'), false);
    const req = {
      url: url.value.trim(),
      guest: guest.checked,
      user: user.value.trim(),
      password: guest.checked ? '' : pw.value,
      remember: !guest.checked && remember.checked,
    };
    try {
      await invoke('smb_connect', { req });
      pw.value = '';
      report('connect_ok');
      // 成功したら Rust が窓を閉じる
    } catch (err) {
      busy = false; sync();
      show(String(err), true);
      report('connect_failed');
      (guest.checked ? url : pw).focus();
    }
  });
  $('cancel').addEventListener('click', () => invoke('close_connect'));
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { e.preventDefault(); invoke('close_connect'); }
  });

  if (TV.env.connect_url) { url.value = TV.env.connect_url; url.dispatchEvent(new Event('input')); }
  sync();
  url.focus();
  report('connect_ready');
  if (TV.env.connect) captureWindowSnapshot();
})();
// 読書の窓（S5 は題名と「表示は S6〜S8 で作る」だけの仮の画面。開いた日時は Rust が記録済み）
'use strict';
(function () {
  const b = TV.extra || {};
  applyStrings(document);
  const $ = (id) => document.getElementById(id);
  $('title').textContent = b.title || '';
  $('author').textContent = b.authors || t('book.noAuthor');
  $('kind').textContent = t('kind.' + b.kind);
  $('pages').textContent = b.pages != null ? String(b.pages) : '—';
  $('path').textContent = b.path || '';
  $('opened').textContent = b.opened ? new Intl.DateTimeFormat(TV.lang || 'ja', { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(b.opened)) : '—';
  $('version').textContent = fmt('app.version', { version: TV.version });
  document.title = b.title || 'teraviewer';
  afterNextPaint().then(() => report(`reader_first_paint row=${b.row}`));
  if (TV.env && TV.env.contrast) {
    sleep(500).then(() => report('contrast_reader ' + JSON.stringify(checkContrast(['h1', '.author', '.note', 'dt', 'dd', '.version']))));
  }
})();

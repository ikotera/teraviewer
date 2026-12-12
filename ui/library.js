// ライブラリの窓（R-008 表紙のグリッド、R-009 リスト、R-010 ライト／ダークは CSS）。バンドラ無しの素の JS。
// - 一覧は Rust が並べ替え・絞り込みをして返す（list_books）。ここは見えている分だけ DOM を作る（仮想スクロール）。
// - 表紙は tvcover://localhost/<書籍 ID>（Rust の裏のスレッドが返す。無ければその場で作る）。
// - 主な操作はキーボードで完結する（矢印で選択、Enter で開く、⌘F で検索、⌘1・⌘2 で表示モード）。
'use strict';

const $ = (id) => document.getElementById(id);
const content = $('content');
const spacer = $('spacer');
const app = $('app');

const S = {
  view: TV.state.view || 'grid',
  sort: TV.state.sort || 'title',
  reverse: !!TV.state.reverse,
  section: TV.state.section || 'all',
  sidebarHidden: !!TV.state.sidebar_hidden,
  search: TV.env.search || '',
  books: [],
  total: 0,
  folders: [],
  sel: -1,          // 選んでいる本の位置（books の添字）
  selRow: null,     // 選んでいる本の行の番号（並べ替え・再読み込みの後も保つ）
  seq: 0,           // 一覧の問い合わせの番号（古い答えを捨てる）
  scanning: false,  // 走査中（空のライブラリの表示を「探しています」にする）
  scanText: '',
  scanFolder: null, // 走査中のフォルダの番号（サイドバーのその項目に印。S10a）
  scanName: null,   // 1 つのフォルダだけを走査しているときの名前（S10a）
};

// 格子の寸法（CSS と合わせる）
const G = { tileW: 150, rowH: 268, padX: 28, padTop: 22, minGap: 22, cols: 1, gap: 0, rows: 0 };
const L = { rowH: 24 };
const COLUMNS = [
  { key: 'title', label: 'column.title' },
  { key: 'author', label: 'column.author' },
  { key: 'kind', label: 'column.kind' },
  { key: 'size', label: 'column.size', right: true },
  { key: 'added', label: 'column.added' },
  { key: 'opened', label: 'column.opened' },
];
const SORTS = ['title', 'author', 'kind', 'size', 'added', 'opened'];
const PALETTE = ['#7a4a2b', '#2d5a86', '#3a6741', '#6a3d6c', '#8a3a3a', '#45506b', '#5c5a2a', '#2f6366'];

const sizeWhole = new Intl.NumberFormat(UI_LOCALE, { maximumFractionDigits: 0 });
const sizeDecimal = new Intl.NumberFormat(UI_LOCALE, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const dateFmt = new Intl.DateTimeFormat(UI_LOCALE, { year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' });
const fmtDate = (ms) => (ms ? dateFmt.format(new Date(ms)) : '—');
function fmtSize(n) {
  if (n < 1000) return formatNumber(n) + ' B';
  const u = ['KB', 'MB', 'GB', 'TB'];
  let v = n, i = -1;
  do { v /= 1000; i++; } while (v >= 1000 && i < u.length - 1);
  return (v >= 100 ? sizeWhole : sizeDecimal).format(v) + ' ' + u[i];
}
function hash(s) { let h = 0; for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0; return Math.abs(h); }
const coverUrl = (id) => convertFileSrc(id, 'tvcover');

// ------------------------------------------------------------ 状態の保存

function save(patch) { invoke('save_ui', { patch }).catch(() => {}); }

// ------------------------------------------------------------ サイドバー

function sectionTitle() {
  if (S.section === 'all') return t('sidebar.all');
  if (S.section === 'recent') return t('sidebar.recent');
  const f = S.folders.find((x) => 'folder:' + x.id === S.section);
  return f ? f.name : t('sidebar.all');
}

function renderFolders() {
  const box = $('folder-list');
  box.textContent = '';
  for (const f of S.folders) {
    const d = document.createElement('div');
    d.className = 'nav-item' + (f.missing ? ' missing' : '') + (S.scanFolder === f.id ? ' scanning' : '');
    d.setAttribute('role', 'option');
    d.dataset.section = 'folder:' + f.id;
    d.title = f.path + (f.missing ? ' — ' + t('sidebar.missingFolder') : '') + (f.remote ? ' — ' + t('sidebar.serverFolder') : '');
    d.innerHTML = f.remote
      // SMB の共有のフォルダ（S10）: Finder のサーバーの絵に近い箱
      ? '<svg class="nav-icon" viewBox="0 0 16 16" aria-hidden="true"><rect x="2" y="3" width="12" height="4.2" rx="1" fill="none" stroke="currentColor" stroke-width="1.2"/><rect x="2" y="8.8" width="12" height="4.2" rx="1" fill="none" stroke="currentColor" stroke-width="1.2"/><circle cx="11.5" cy="5.1" r=".8" fill="currentColor"/><circle cx="11.5" cy="10.9" r=".8" fill="currentColor"/></svg><span></span>'
      : '<svg class="nav-icon" viewBox="0 0 16 16" aria-hidden="true"><path d="M1.8 4.2c0-.7.5-1.2 1.2-1.2h3l1.4 1.5h5.6c.7 0 1.2.5 1.2 1.2v6.6c0 .7-.5 1.2-1.2 1.2H3c-.7 0-1.2-.5-1.2-1.2z" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/></svg><span></span>';
    d.querySelector('span').textContent = f.name;
    box.appendChild(d);
  }
  markSection();
}

function markSection() {
  for (const e of document.querySelectorAll('.nav-item')) e.classList.toggle('selected', e.dataset.section === S.section);
  $('section-title').textContent = sectionTitle();
}

function navItems() { return [...document.querySelectorAll('.nav-item')]; }

function setSection(sec, focusContent) {
  if (!sec || sec === S.section) { if (focusContent) content.focus(); return; }
  S.section = sec;
  S.sel = -1; S.selRow = null;
  content.scrollTop = 0;
  markSection();
  renderToolbar();
  save({ section: sec });
  reload();
  if (focusContent) content.focus();
}

// ------------------------------------------------------------ ツールバー

function renderToolbar() {
  $('btn-grid').classList.toggle('on', S.view === 'grid');
  $('btn-list').classList.toggle('on', S.view === 'list');
  const sel = $('sort');
  if (!sel.options.length) {
    for (const k of SORTS) { const o = document.createElement('option'); o.value = k; o.textContent = t('sort.' + k); sel.appendChild(o); }
  }
  // 「最近読んだ本」は最近読んだ順に固定（Rust の list_books と同じ）
  sel.value = effSort().sort;
  sel.disabled = S.section === 'recent';
  $('list-header').hidden = S.view !== 'list';
  app.classList.toggle('no-sidebar', S.sidebarHidden);
  renderHeader();
}

function effSort() {
  return S.section === 'recent' ? { sort: 'opened', reverse: false } : { sort: S.sort, reverse: S.reverse };
}

function renderHeader() {
  const h = $('list-header');
  const eff = effSort();
  h.textContent = '';
  for (const c of COLUMNS) {
    const d = document.createElement('div');
    d.className = 'col' + (c.right ? ' right' : '') + (eff.sort === c.key ? ' active' : '');
    d.dataset.key = c.key;
    const label = document.createElement('span');
    label.textContent = t(c.label);
    d.appendChild(label);
    if (eff.sort === c.key) {
      const a = document.createElement('span');
      a.className = 'arrow';
      a.textContent = eff.reverse ? '▼' : '▲';
      d.appendChild(a);
    }
    h.appendChild(d);
  }
}

function setView(v) {
  if (v === S.view) return;
  const keep = S.sel;
  S.view = v;
  clearPool();
  renderToolbar();
  layout();
  if (keep >= 0) ensureVisible(keep);
  save({ view: v });
}

function setSort(key, reverse) {
  if (S.section === 'recent') return;
  S.sort = key;
  S.reverse = !!reverse;
  renderToolbar();
  save({ sort: key, reverse: S.reverse });
  reload();
}

// ------------------------------------------------------------ 一覧の読み込み

async function reload() {
  const my = ++S.seq;
  const query = { section: S.section, text: S.search || null, sort: S.sort, reverse: S.reverse };
  let r;
  try { r = await invoke('list_books', { query }); } catch (e) { showError(e); return; }
  if (my !== S.seq) return;
  S.books = r.books;
  S.total = r.total;
  // 選択は行の番号で保つ
  S.sel = S.selRow == null ? -1 : S.books.findIndex((b) => b.row === S.selRow);
  if (S.sel < 0) S.selRow = null;
  $('count').textContent = fmt(S.books.length === 1 ? 'toolbar.countOne' : 'toolbar.count', { count: formatNumber(S.books.length) });
  clearPool();
  layout();
  renderEmpty();
}

async function reloadFolders() {
  try { S.folders = await invoke('folders'); } catch (e) { showError(e); return; }
  if (S.section.startsWith('folder:') && !S.folders.some((f) => 'folder:' + f.id === S.section)) {
    // 選んでいたフォルダを外した（S10a）: 「All」に戻して一覧も読み直す
    S.section = 'all';
    S.sel = -1; S.selRow = null;
    save({ section: 'all' });
    renderToolbar();
    reload();
  }
  renderFolders();
}

function renderEmpty() {
  const e = $('empty');
  let title = '', body = '', add = false;
  if (S.total === 0 && S.scanning) { title = S.scanText || fmt('scan.listing', { count: 0 }); }
  else if (S.total === 0) { title = t('empty.library.title'); body = t('empty.library.body'); add = true; }
  else if (S.books.length === 0) {
    if (S.search) title = fmt('empty.search', { query: S.search });
    else if (S.section === 'recent') title = t('empty.recent');
    else title = t('empty.folder');
  }
  e.hidden = !title;
  $('empty-title').textContent = title;
  $('empty-body').textContent = body;
  $('empty-add').hidden = !add;
}

// ------------------------------------------------------------ 仮想スクロール（見えている分だけ DOM を作る）

const pool = new Map(); // 添字 → 要素
const free = [];
let renderQueued = false;

function clearPool() {
  for (const [, n] of pool) { n.style.display = 'none'; n._key = null; free.push(n); }
  pool.clear();
  // 表示モードが変わったら要素の種類も変わるので捨てる
  for (let i = free.length - 1; i >= 0; i--) {
    if (free[i]._view !== S.view) { free[i].remove(); free.splice(i, 1); }
  }
}

function layout() {
  const n = S.books.length;
  if (S.view === 'grid') {
    const w = content.clientWidth;
    G.cols = Math.max(1, Math.floor((w - 2 * G.padX + G.minGap) / (G.tileW + G.minGap)));
    G.gap = G.cols > 1 ? Math.min(64, (w - 2 * G.padX - G.cols * G.tileW) / (G.cols - 1)) : 0;
    G.rows = Math.ceil(n / G.cols);
    spacer.style.height = (G.padTop + G.rows * G.rowH + 20) + 'px';
  } else {
    spacer.style.height = (n * L.rowH + 8) + 'px';
    // 常に出るスクロールバー（マウスをつないだ Mac 等）の幅だけ、見出しの右端を詰めて列を揃える
    $('list-header').style.paddingRight = (12 + content.offsetWidth - content.clientWidth) + 'px';
  }
  render();
}

function schedule() {
  if (renderQueued) return;
  renderQueued = true;
  requestAnimationFrame(() => { renderQueued = false; render(); });
}

function visibleRange() {
  const n = S.books.length;
  if (!n) return [0, -1];
  const top = content.scrollTop, h = content.clientHeight;
  if (S.view === 'grid') {
    const r0 = Math.max(0, Math.floor((top - G.padTop) / G.rowH) - 1);
    const r1 = Math.min(G.rows - 1, Math.floor((top + h - G.padTop) / G.rowH) + 1);
    return [r0 * G.cols, Math.min(n - 1, (r1 + 1) * G.cols - 1)];
  }
  const i0 = Math.max(0, Math.floor(top / L.rowH) - 5);
  const i1 = Math.min(n - 1, Math.ceil((top + h) / L.rowH) + 5);
  return [i0, i1];
}

function render() {
  const [first, last] = visibleRange();
  for (const [i, node] of pool) {
    if (i < first || i > last) { pool.delete(i); node.style.display = 'none'; free.push(node); }
  }
  for (let i = first; i <= last; i++) {
    let node = pool.get(i);
    if (!node) {
      node = free.pop() || (S.view === 'grid' ? makeTile() : makeRow());
      pool.set(i, node);
      node.style.display = '';
    }
    const b = S.books[i];
    const key = b.row + ':' + b.cover + ':' + (b.opened || 0) + ':' + (b.progress || 0);
    if (node._key !== key) { (S.view === 'grid' ? fillTile : fillRow)(node, b); node._key = key; }
    if (node._index !== i) {
      node._index = i;
      if (S.view === 'grid') {
        const r = Math.floor(i / G.cols), c = i % G.cols;
        node.style.transform = `translate(${G.padX + c * (G.tileW + G.gap)}px, ${G.padTop + r * G.rowH}px)`;
      } else {
        node.style.transform = `translateY(${i * L.rowH}px)`;
        node.classList.toggle('alt', i % 2 === 1);
      }
    }
    node.classList.toggle('selected', i === S.sel);
  }
}

function makeTile() {
  const d = document.createElement('div');
  d.className = 'tile';
  d._view = 'grid';
  d.innerHTML = '<div class="cover-box"><div class="ph"><div class="ph-title"></div><div class="ph-author"></div></div><img alt="" decoding="async" draggable="false"></div><div class="title"></div><div class="meta"></div>';
  const img = d.querySelector('img');
  const ph = d.querySelector('.ph');
  img.addEventListener('load', () => { img.classList.remove('loading'); ph.hidden = true; noteCover(); });
  img.addEventListener('error', () => {
    // 表紙なし（404）・作れなかった: 題名入りの代わりの絵
    img.hidden = true; ph.hidden = false; ph.classList.remove('blank'); noteCover();
  });
  spacer.appendChild(d);
  return d;
}

function fillTile(d, b) {
  const img = d.querySelector('img');
  const ph = d.querySelector('.ph');
  d.querySelector('.ph-title').textContent = b.title;
  d.querySelector('.ph-author').textContent = b.authors || '';
  ph.style.background = PALETTE[hash(b.title) % PALETTE.length];
  d.querySelector('.title').textContent = b.title;
  d.title = b.title + (b.authors ? '\n' + b.authors : '');
  // 中身が手元に無い iCloud の本（S10）は「In iCloud」の印（ブックの雲の印に相当）
  // missing は「届かない（Unavailable）」: SMB がつながらない・外付けのディスクが無い（S10a）
  d.querySelector('.meta').textContent = b.missing ? t('book.missing') : b.cloud ? '\u2601\uFE0E ' + t('book.inCloud') : b.error ? t('book.error')
    : b.progress != null ? fmt('book.progress', { percent: Math.round(b.progress * 100) })
    : b.opened ? '' : t('book.new');
  d.classList.toggle('missing', b.missing);
  d.classList.toggle('cloud', !!b.cloud);
  if (b.cover === 2 || b.missing || (b.cloud && b.cover !== 1)) {
    img.hidden = true; img.removeAttribute('src');
    ph.hidden = false; ph.classList.remove('blank');
  } else {
    const url = coverUrl(b.id);
    img.hidden = false;
    if (img.getAttribute('src') !== url) {
      img.classList.add('loading');
      ph.hidden = false; ph.classList.add('blank');
      pendingCovers++;
      img.src = url;
    }
  }
}

function makeRow() {
  const d = document.createElement('div');
  d.className = 'row cols';
  d._view = 'list';
  for (const c of COLUMNS) {
    const e = document.createElement('div');
    e.className = 'cell' + (c.right ? ' right' : '') + (c.key === 'title' ? '' : ' dim');
    d.appendChild(e);
  }
  spacer.appendChild(d);
  return d;
}

function fillRow(d, b) {
  const cells = d.children;
  cells[0].textContent = b.title;
  if (b.cloud) {
    const c = document.createElement('span');
    c.className = 'cloud-badge';
    c.textContent = '\u2601\uFE0E ' + t('book.inCloud');
    cells[0].appendChild(c);
  }
  cells[1].textContent = b.authors || '—';
  cells[2].textContent = t('kind.' + b.kind);
  cells[3].textContent = fmtSize(b.size);
  cells[4].textContent = fmtDate(b.added);
  cells[5].textContent = fmtDate(b.opened);
  d.title = b.missing ? t('book.missing') : b.cloud ? t('book.inCloud') : b.error ? t('book.error') : '';
  d.classList.toggle('missing', b.missing);
}

// ------------------------------------------------------------ 選択と開く

function indexAt(clientX, clientY) {
  const r = content.getBoundingClientRect();
  const x = clientX - r.left, y = clientY - r.top + content.scrollTop;
  if (S.view === 'grid') {
    const row = Math.floor((y - G.padTop) / G.rowH);
    const col = Math.floor((x - G.padX + G.gap / 2) / (G.tileW + G.gap));
    if (row < 0 || col < 0 || col >= G.cols) return -1;
    const i = row * G.cols + col;
    return i < S.books.length ? i : -1;
  }
  const i = Math.floor(y / L.rowH);
  return i >= 0 && i < S.books.length ? i : -1;
}

function select(i) {
  if (!S.books.length) return;
  i = Math.max(0, Math.min(S.books.length - 1, i));
  S.sel = i;
  S.selRow = S.books[i].row;
  ensureVisible(i);
  schedule();
}

function ensureVisible(i) {
  let top, bottom;
  if (S.view === 'grid') {
    const r = Math.floor(i / G.cols);
    top = G.padTop + r * G.rowH - 8; bottom = top + G.rowH;
  } else {
    top = i * L.rowH; bottom = top + L.rowH;
  }
  if (top < content.scrollTop) content.scrollTop = top;
  else if (bottom > content.scrollTop + content.clientHeight) content.scrollTop = bottom - content.clientHeight;
}

function openSelected() {
  if (S.sel < 0 || !S.books[S.sel]) return;
  const b = S.books[S.sel];
  if (b.missing) return;
  invoke('open_book', { row: b.row }).catch(showError);
}

function pageSize() {
  return S.view === 'grid' ? Math.max(1, Math.floor(content.clientHeight / G.rowH)) * G.cols
    : Math.max(1, Math.floor(content.clientHeight / L.rowH));
}

// ------------------------------------------------------------ 走査の進み具合

let scanHideTimer = null;
function onScan(ev) {
  const box = $('scan-status');
  const fill = $('scan-fill');
  clearTimeout(scanHideTimer);
  box.hidden = false;
  box.classList.remove('done');
  $('scan-cancel').hidden = false;
  // 1 つのフォルダだけの走査（右クリックの Refresh Folder・⌘R。S10a）は、文の頭にフォルダの名前を付ける
  const named = (key, args) => S.scanName ? fmt('scan.inFolder', { name: S.scanName, text: fmt(key, args) }) : fmt(key, args);
  if (ev.type === 'started') {
    S.scanName = ev.folder_name || null;
    box.classList.add('indeterminate');
    $('scan-text').textContent = named('scan.listing', { count: 0 });
    markScanning(ev.folder_id != null ? ev.folder_id : null);
  } else if (ev.type === 'progress') {
    if (ev.phase === 'listing') {
      box.classList.add('indeterminate');
      $('scan-text').textContent = named('scan.listing', { count: formatNumber(ev.total) });
    } else {
      box.classList.remove('indeterminate');
      $('scan-text').textContent = named('scan.reading', { done: formatNumber(ev.done), total: formatNumber(ev.total) });
      fill.style.width = (ev.total ? (100 * ev.done / ev.total) : 0) + '%';
    }
    box.title = (ev.folder_name ? ev.folder_name + ' — ' : '') + (ev.current || '');
    markScanning(ev.folder_id != null ? ev.folder_id : null);
  } else if (ev.type === 'done' || ev.type === 'failed') {
    box.classList.remove('indeterminate');
    box.classList.add('done');
    $('scan-cancel').hidden = true;
    // 選んだ 1 つのフォルダに届かなかった（外付けのディスクを外した・NAS が眠っている）: 本は消さずに残す（R-062）
    const oneUnreachable = ev.type === 'done' && S.scanName && ev.folder_id != null && ev.unreachable === 1 && !ev.cancelled;
    let msg = ev.type === 'failed' ? fmt('error.generic', { message: ev.message })
      : oneUnreachable ? fmt('scan.folderUnavailable', { name: S.scanName })
      : ev.cancelled ? t('scan.cancelled') : named(ev.found === 1 ? 'scan.doneOne' : 'scan.done', { found: formatNumber(ev.found) });
    if (ev.removed) msg += ' — ' + fmt(ev.removed === 1 ? 'scan.removedOne' : 'scan.removed', { count: formatNumber(ev.removed) });
    if (ev.errors) msg += ' — ' + fmt(ev.errors === 1 ? 'scan.errorsOne' : 'scan.errors', { count: formatNumber(ev.errors) });
    if (ev.unreachable && !oneUnreachable) msg += ' — ' + fmt(ev.unreachable === 1 ? 'scan.unreachableOne' : 'scan.unreachable', { count: formatNumber(ev.unreachable) });
    $('scan-text').textContent = msg;
    scanHideTimer = setTimeout(() => { box.hidden = true; }, ev.errors || ev.unreachable || ev.type === 'failed' ? 8000 : 3000);
    S.scanName = null;
    markScanning(null);
  }
  S.scanning = ev.type === 'started' || ev.type === 'progress';
  S.scanText = $('scan-text').textContent;
  if (S.total === 0) renderEmpty();
}

/** 走査中のフォルダのサイドバーの項目に印（回る輪）を付ける（S10a） */
function markScanning(id) {
  S.scanFolder = id;
  for (const e of document.querySelectorAll('#folder-list .nav-item')) {
    e.classList.toggle('scanning', id != null && e.dataset.section === 'folder:' + id);
  }
}

function showError(e) {
  const box = $('scan-status');
  box.hidden = false;
  box.classList.add('done');
  $('scan-cancel').hidden = true;
  $('scan-text').textContent = fmt('error.generic', { message: String(e) });
  clearTimeout(scanHideTimer);
  scanHideTimer = setTimeout(() => { box.hidden = true; }, 8000);
}

// ------------------------------------------------------------ 操作

content.addEventListener('scroll', schedule, { passive: true });
new ResizeObserver(() => layout()).observe(content);

content.addEventListener('mousedown', (e) => {
  const i = indexAt(e.clientX, e.clientY);
  if (i >= 0) select(i);
});
content.addEventListener('dblclick', (e) => {
  const i = indexAt(e.clientX, e.clientY);
  if (i >= 0) { select(i); openSelected(); }
});

$('nav').addEventListener('mousedown', (e) => {
  if (e.button !== 0) return; // 右クリックは下の contextmenu（選び直さない。Finder のサイドバーと同じ）
  const item = e.target.closest('.nav-item');
  if (item) setSection(item.dataset.section, false);
});

// 右クリック（S10a。R-061・R-063）: WebKit の既定のメニュー（「Reload」は画面の HTML を読み直すだけで、ライブラリは
// 走査しない）を出さず、サイドバーの項目ではアプリのメニュー（Rust の native のメニュー）を出す。
// 文字の入力欄は OS の編集のメニュー（カット・コピー・ペースト）のまま。
document.addEventListener('contextmenu', (e) => {
  const tgt = e.target;
  if (tgt.closest && tgt.closest('input, textarea, select')) return;
  e.preventDefault();
  const item = tgt.closest && tgt.closest('.nav-item');
  if (!item) return;
  const m = /^folder:(\d+)$/.exec(item.dataset.section || '');
  invoke('folder_menu', { id: m ? Number(m[1]) : null, x: e.clientX, y: e.clientY }).catch(showError);
});
$('add-folder').addEventListener('click', () => invoke('add_folder_dialog').catch(showError));
$('empty-add').addEventListener('click', () => invoke('add_folder_dialog').catch(showError));
$('scan-cancel').addEventListener('click', () => invoke('cancel_scan'));
$('btn-grid').addEventListener('click', () => setView('grid'));
$('btn-list').addEventListener('click', () => setView('list'));
$('sort').addEventListener('change', (e) => setSort(e.target.value, false));
$('list-header').addEventListener('click', (e) => {
  const c = e.target.closest('.col');
  if (!c) return;
  if (c.dataset.key === S.sort) setSort(S.sort, !S.reverse);
  else setSort(c.dataset.key, false);
});

let searchTimer = null;
$('search').addEventListener('input', (e) => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => { S.search = e.target.value.trim(); content.scrollTop = 0; reload(); }, 120);
});

document.addEventListener('keydown', (e) => {
  const tgt = e.target;
  if (tgt.id === 'search') {
    if (e.key === 'Escape') {
      if (tgt.value) { tgt.value = ''; S.search = ''; reload(); }
      content.focus();
      e.preventDefault();
    } else if (e.key === 'Enter' || e.key === 'ArrowDown') {
      content.focus();
      if (S.sel < 0) select(0);
      e.preventDefault();
    }
    return;
  }
  if (tgt.tagName === 'SELECT' || tgt.tagName === 'INPUT') return;
  if (tgt.id === 'nav' || tgt.closest('#nav')) {
    const items = navItems();
    const cur = items.findIndex((x) => x.dataset.section === S.section);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const next = items[Math.max(0, Math.min(items.length - 1, cur + (e.key === 'ArrowDown' ? 1 : -1)))];
      if (next) setSection(next.dataset.section, false);
      e.preventDefault();
    } else if (e.key === 'ArrowRight' || e.key === 'Enter') {
      content.focus();
      if (S.sel < 0) select(0);
      e.preventDefault();
    }
    return;
  }
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  const n = S.books.length;
  if (!n) return;
  const cols = S.view === 'grid' ? G.cols : 1;
  const cur = S.sel < 0 ? -1 : S.sel;
  let next = null;
  switch (e.key) {
    case 'ArrowRight': if (S.view === 'grid') next = cur + 1; break;
    case 'ArrowLeft':
      if (S.view === 'grid') next = Math.max(0, cur - 1);
      else { $('nav').focus(); e.preventDefault(); return; }
      break;
    case 'ArrowDown': next = cur < 0 ? 0 : cur + cols; break;
    case 'ArrowUp': next = cur < 0 ? 0 : cur - cols; break;
    case 'Home': next = 0; break;
    case 'End': next = n - 1; break;
    case 'PageDown': next = cur + pageSize(); break;
    case 'PageUp': next = cur - pageSize(); break;
    case 'Enter': openSelected(); e.preventDefault(); return;
    case 'Escape': S.sel = -1; S.selRow = null; schedule(); return;
    default: return;
  }
  e.preventDefault();
  if (next == null) return;
  if (next >= n && (e.key === 'ArrowDown' || e.key === 'PageDown')) next = n - 1;
  if (next < 0 || next >= n) return;
  select(next);
});

listen('menu', (ev) => {
  const id = ev.payload;
  if (id === 'open') openSelected();
  else if (id === 'find') { const s = $('search'); s.focus(); s.select(); }
  else if (id === 'view-grid') setView('grid');
  else if (id === 'view-list') setView('list');
  else if (id === 'sort-reverse') setSort(S.sort, !S.reverse);
  else if (id.startsWith('sort-')) setSort(id.slice(5), false);
  else if (id === 'toggle-sidebar') {
    S.sidebarHidden = !S.sidebarHidden;
    renderToolbar();
    layout();
    save({ sidebar_hidden: S.sidebarHidden });
  }
});
let changeTimer = null;
listen('library-changed', () => {
  clearTimeout(changeTimer);
  changeTimer = setTimeout(() => { reload(); reloadFolders(); }, 150);
});
listen('scan', (ev) => onScan(ev.payload));

// iCloud Drive の本のダウンロード（S10）: サイドバーの下に進み具合と「Stop Waiting」
let dlHideTimer = null;
listen('cloud-download', (ev) => {
  const e = ev.payload;
  const box = $('download-status');
  clearTimeout(dlHideTimer);
  box.hidden = false;
  box.dataset.row = e.row;
  const done = e.state !== 'progress';
  box.classList.toggle('done', done);
  box.classList.toggle('indeterminate', e.state === 'progress' && e.fraction == null);
  $('download-cancel').hidden = done;
  if (e.state === 'progress') {
    S.dlTitle = e.title;
    $('download-text').textContent = e.fraction == null ? fmt('download.progressUnknown', { title: e.title })
      : fmt('download.progress', { title: e.title, percent: Math.floor(e.fraction * 100) });
    $('download-fill').style.width = e.fraction == null ? '' : (e.fraction * 100) + '%';
  } else if (e.state === 'done') {
    box.hidden = true;
  } else {
    $('download-text').textContent = e.state === 'cancelled' ? t('download.cancelled')
      : fmt('download.failed', { title: S.dlTitle || '', message: e.message });
    dlHideTimer = setTimeout(() => { box.hidden = true; }, 8000);
  }
  report(`cloud_download state=${e.state} row=${e.row}` + (e.fraction != null ? ` fraction=${e.fraction.toFixed(3)}` : ''));
});
$('download-cancel').addEventListener('click', () => {
  const row = Number($('download-status').dataset.row);
  if (row) invoke('cancel_download', { row }).catch(() => {});
});
$('connect-server').addEventListener('click', () => invoke('open_connect').catch(showError));
listen('error', (ev) => showError(ev.payload));

// ------------------------------------------------------------ 計測・確認（TERAVIEWER_MEASURE・TERAVIEWER_CONTRAST・TERAVIEWER_AUTOSCROLL）

let pendingCovers = 0;
let coversReported = false;
function noteCover() {
  pendingCovers = Math.max(0, pendingCovers - 1);
  if (pendingCovers === 0 && firstPainted && !coversReported) {
    coversReported = true;
    afterNextPaint().then(() => report(`covers_visible n=${pool.size}`));
  }
}
let firstPainted = false;

async function autoscroll() {
  const N = TV.env.autoscroll;
  if (!N || !S.books.length) return;
  await sleep(TV.env.autoscroll_delay_ms);
  const px = TV.env.autoscroll_px;
  const max = () => content.scrollHeight - content.clientHeight;
  let dir = 1;
  report(`autoscroll_start frames=${N} px=${px} visibility=${document.visibilityState} max=${max()}`);
  const intervals = [];
  const jsTimes = [];
  await new Promise((done) => {
    let last = null, i = 0;
    const step = (ts) => {
      if (last != null) intervals.push(ts - last);
      last = ts;
      if (i++ >= N) { done(); return; }
      const t0 = performance.now();
      let y = content.scrollTop + dir * px;
      if (y >= max()) { y = max(); dir = -1; } else if (y <= 0) { y = 0; dir = 1; }
      content.scrollTop = y;
      render(); // スクロールのイベントを待たずに同じフレームで描く
      jsTimes.push(performance.now() - t0);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
  const over = (lim) => intervals.filter((x) => x > lim).length;
  report(`autoscroll_done n=${intervals.length} interval=${JSON.stringify(stats(intervals))} js=${JSON.stringify(stats(jsTimes))} over20=${over(20)} over34=${over(34)} nodes=${spacer.children.length} visibility=${document.visibilityState}`);
}

function runContrastCheck() {
  const r = checkContrast(['.nav-heading', '.nav-item span', '.nav-add span', '#version', '#section-title', '#count',
    '.tile .title', '.tile .meta', '.ph-title', '.ph-author', '#list-header .col', '.row .cell', '#empty-title', '#empty-body',
    '#scan-text', '#sort', '#empty-add', '#search']);
  report(`contrast ${JSON.stringify(r)}`);
}

/**
 * 確認用（`TERAVIEWER_LIBRARY=menu=<番号|all>,remove=<番号>,refresh=<番号>,menu_item=<メニューの ID>`。S10a）:
 * 合成の OS の操作を送らずに、サイドバーの項目の右クリック（DOM の contextmenu）・外す確認・フォルダの再読み込み・
 * メニューの項目（⌘R の `rescan` 等）を、本物の経路で起こす。
 */
async function libraryCheck() {
  const spec = TV.env.library;
  if (!spec) return;
  const kv = Object.fromEntries(spec.split(',').map((p) => p.split('=')));
  await sleep(600);
  if (kv.refresh) invoke('refresh_folder', { id: Number(kv.refresh) }).catch(showError);
  if (kv.menu_item) invoke('debug_menu', { id: kv.menu_item }).catch(showError);
  if (kv.remove) invoke('confirm_remove_folder', { id: Number(kv.remove) }).catch(showError);
  if (kv.menu) {
    const sec = kv.menu === 'all' ? 'all' : 'folder:' + kv.menu;
    const item = document.querySelector(`.nav-item[data-section="${sec}"]`);
    if (item) {
      const r = item.getBoundingClientRect();
      const ev = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2, clientX: r.left + 20, clientY: r.top + r.height / 2 });
      item.dispatchEvent(ev);
      report(`library_check menu=${sec} prevented=${ev.defaultPrevented}`);
    }
  }
}

// ------------------------------------------------------------ 起動

async function start() {
  applyStrings(document);
  $('version').textContent = fmt('app.version', { version: TV.version });
  $('search').value = S.search;
  renderToolbar();
  report(`dom_ready visibility=${document.visibilityState} focus=${document.hasFocus()}`);
  const [, folders] = await Promise.all([reload(), invoke('folders').catch(() => [])]);
  S.folders = folders || [];
  renderFolders();
  save({ section: S.section }); // ⌘R・File メニューの文言が今の項目に合うように（S10a。R-064）
  if (TV.env.select != null && S.books.length) select(TV.env.select);
  content.focus({ preventScroll: true });
  await afterNextPaint();
  firstPainted = true;
  report(`first_paint books=${S.books.length} view=${S.view} visibility=${document.visibilityState} scheme=${matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'} version_shown=${$('version').textContent.replace(/\s+/g, '_')}`);
  if (pendingCovers === 0 && !coversReported) { coversReported = true; report(`covers_visible n=${pool.size}`); }
  if (TV.env.contrast) { await sleep(800); runContrastCheck(); }
  if (TV.env.open != null && S.books[TV.env.open]) { select(TV.env.open); openSelected(); }
  if (TV.env.open == null && !TV.env.settings) captureWindowSnapshot();
  libraryCheck();
  autoscroll();
}

start();
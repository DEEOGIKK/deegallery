import { VirtualGrid } from './virtual-grid.js';
import { TimelineScrubber, fmtMonth } from './timeline-scrubber.js';
import { effective, dumpFilters, restoreFilters } from './filters.js';
import { initFilterUI, syncFilterUi, updateFilterMeta } from './filter-ui.js';

const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { open: openDialog } = window.__TAURI__.dialog;
const win = window.__TAURI__.window.getCurrentWindow();

const $ = (s) => document.querySelector(s);
const S = { tab: 'gallery', folderId: null, folders: [], tl: { gallery: null, audio: null }, seq: {} };

// ---------- helpers ----------
const base = (p) => p.split(/[\\/]/).filter(Boolean).pop() || p;
const fmtDate = (ts) => new Date(ts * 1000).toLocaleDateString('id-ID', { day: '2-digit', month: 'short', year: 'numeric' });
const fmtSize = (b) => (b > 1048576 ? (b / 1048576).toFixed(1) + ' MB' : Math.max(1, Math.round(b / 1024)) + ' KB');
const MONTHS = ['Januari', 'Februari', 'Maret', 'April', 'Mei', 'Juni', 'Juli', 'Agustus', 'September', 'Oktober', 'November', 'Desember'];
const fmtDay = (d) => { const [y, m, dd] = d.split('-'); return `${dd} ${MONTHS[+m - 1]} ${y}`; };
const fmtDur = (s) => (s ? `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}` : '');
const openExt = (it) => invoke('open_external', { path: it.file_path }).catch((e) => setStatus('Gagal buka: ' + e));
const setStatus = (t) => ($('#status').textContent = t);

// ---------- ikon placeholder (SVG inline, warna mengikuti CSS) ----------
const SV = (inner) => `<svg viewBox="0 0 48 48" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${inner}</svg>`;
const ICON_VIDEO = SV('<rect x="6" y="9" width="36" height="30" rx="8"/><path d="M20 18.5v11l9-5.5z"/>');
const ICON_PHOTO = SV('<rect x="6" y="9" width="36" height="30" rx="8"/><circle cx="17" cy="19.5" r="3.2"/><path d="M9 35l10-10 7 7 5-5 8 8"/>');

// ---------- cell renderers ----------
function renderGalleryCell(el, item) {
  el._item = item;
  const key = item ? item.id + '|' + (item.thumb_path || '') + '|' + item.duration_sec : 'ph';
  if (el._key === key) return;
  el._key = key;
  el.textContent = '';
  if (!item) { el.className = 'vcell ph'; return; }
  el.className = 'vcell ' + item.media_type;
  el.title = `${item.file_name}\n${fmtDate(item.taken_at)}`;
  if (item.thumb_path) {
    const img = new Image();
    img.decoding = 'async';
    img.draggable = false;
    img.onload = () => img.classList.add('in');
    img.src = convertFileSrc(item.thumb_path);
    el.appendChild(img);
  } else {
    el.classList.add('nothumb');
    el.innerHTML = item.media_type === 'video' ? ICON_VIDEO : ICON_PHOTO;
  }
  if (item.media_type === 'video') {
    const b = document.createElement('span');
    b.className = 'badge';
    b.textContent = '▶ ' + fmtDur(item.duration_sec);
    el.appendChild(b);
  }
}

function renderAudioRow(el, item) {
  el._item = item;
  const key = item ? item.id + '|' + item.duration_sec : 'ph';
  if (el._key === key) return;
  el._key = key;
  el.textContent = '';
  el.className = item ? 'vcell row' : 'vcell row ph';
  if (!item) return;
  el.title = 'Klik dua kali untuk membuka di pemutar bawaan sistem';
  for (const [cls, txt] of [
    ['n', item.file_name],
    ['m', base(item.folder_path)],
    ['m', fmtDate(item.taken_at)],
    ['d', fmtDur(item.duration_sec)],
    ['s', fmtSize(item.file_size)],
  ]) {
    const s = document.createElement('span');
    s.className = cls;
    s.textContent = txt;
    el.appendChild(s);
  }
}

// ---------- grids + scrubber ----------
const scrubber = new TimelineScrubber($('#scrubber'), (idx) => grids[S.tab].scrollToIndex(idx));

function makeGrid(tab, extra) {
  return new VirtualGrid({
    viewport: $(`#${tab}-view`),
    fetchPage: (offset, limit) => invoke('get_items', { tab, folderId: S.folderId, offset, limit, filter: effective(tab) }),
    onScroll: (i) => S.tab === tab && scrubber.setPosition(i),
    onIdle: (i) => S.tab === tab && saveState(i),
    onDblClick: openExt, // foto, video, dan audio dibuka di aplikasi eksternal
    onVisible: (ids) => S.tab === tab && invoke('prioritize', { ids }).catch(() => {}),
    ...extra,
  });
}

const grids = {
  gallery: makeGrid('gallery', { renderCell: renderGalleryCell, minCell: 150, gap: 4, groupLabel: fmtDay }),
  audio: makeGrid('audio', { renderCell: renderAudioRow, list: true, rowHeight: 40 }),
};

// ---------- state ----------
function saveState(idx) {
  const g = grids[S.tab];
  const i = idx ?? g.firstIndex();
  const it = g.peek(i);
  invoke('set_state', {
    entries: {
      active_tab: S.tab,
      selected_folder_id: S.folderId == null ? 'all' : String(S.folderId),
      last_scroll_index: String(i),
      last_year_month: it ? it.year_month : '',
      ...dumpFilters(),
    },
  });
}

async function loadTimeline(tab) {
  const seq = (S.seq[tab] = (S.seq[tab] || 0) + 1);
  const t = await invoke('get_timeline', { tab, folderId: S.folderId, filter: effective(tab) });
  if (seq !== S.seq[tab]) return; // hasil basi (filter berubah lagi)
  S.tl[tab] = t;
  grids[tab].reset(t.total, t.days);
  if (S.tab === tab) {
    scrubber.setData(t.buckets, t.total);
    scrubber.setPosition(grids[tab].firstIndex());
    updateFilterMeta(tab, t.total);
  }
}

let refreshTimer = null;
function scheduleRefresh() {
  if (refreshTimer) return;
  refreshTimer = setTimeout(async () => {
    refreshTimer = null;
    await loadTimeline(S.tab);
  }, 500);
}

// ---------- tabs ----------
function applyTabUi() {
  $('#tabs').dataset.tab = S.tab;
  syncFilterUi(S.tab);
  $('#tab-gallery').classList.toggle('active', S.tab === 'gallery');
  $('#tab-audio').classList.toggle('active', S.tab === 'audio');
  $('#gallery-view').hidden = S.tab !== 'gallery';
  $('#audio-view').hidden = S.tab !== 'audio';
}

async function setTab(tab, restoreIdx) {
  S.tab = tab;
  applyTabUi();
  grids[tab].layout();
  await loadTimeline(tab);
  if (restoreIdx) grids[tab].scrollToIndex(restoreIdx);
  saveState();
}

$('#tab-gallery').onclick = () => S.tab !== 'gallery' && setTab('gallery');
$('#tab-audio').onclick = () => S.tab !== 'audio' && setTab('audio');

// ---------- sidebar: daftar folder ----------
async function selectFolder(id) {
  if (S.folderId === id) return;
  S.folderId = id;
  renderSidebar();
  await loadTimeline(S.tab);
  grids[S.tab].scrollToIndex(0);
  saveState(0);
}

function renderSidebar() {
  if (S.folderId != null && !S.folders.some((f) => f.id === S.folderId)) S.folderId = null;
  const box = $('#folder-list');
  box.textContent = '';
  const mk = (label, count, id, folder) => {
    const el = document.createElement('div');
    el.className = 'f-item' + (S.folderId === id ? ' sel' : '');
    const n = document.createElement('span');
    n.className = 'f-name';
    n.textContent = label;
    const c = document.createElement('span');
    c.className = 'f-count';
    c.textContent = count;
    el.append(n, c);
    if (folder) {
      el.title = folder.path;
      el.oncontextmenu = (e) => {
        e.preventDefault();
        showCtx(e.clientX, e.clientY, folder);
      };
    }
    el.onclick = () => selectFolder(id);
    return el;
  };
  box.appendChild(mk('Semua folder', S.folders.reduce((a, f) => a + f.item_count, 0), null, null));
  for (const f of S.folders) box.appendChild(mk(base(f.path), f.item_count, f.id, f));
}

$('#btn-add-folder').onclick = async () => {
  const sel = await openDialog({ directory: true, multiple: true });
  if (!sel) return;
  setStatus('Memindai…');
  S.folders = await invoke('add_folders', { paths: Array.isArray(sel) ? sel : [sel] });
  renderSidebar();
};

$('#btn-rescan').onclick = () => { setStatus('Memindai…'); invoke('rescan'); };

// ---------- sidebar bisa ditutup ----------
function setSidebar(collapsed, persist = true) {
  $('#sidebar').classList.toggle('collapsed', collapsed);
  if (persist) invoke('set_state', { entries: { sidebar_collapsed: collapsed ? '1' : '0' } });
}
const toggleSidebar = () => setSidebar(!$('#sidebar').classList.contains('collapsed'));
$('#btn-sidebar').onclick = toggleSidebar;
document.addEventListener('keydown', (e) => {
  if (e.ctrlKey && e.key.toLowerCase() === 'b') { e.preventDefault(); toggleSidebar(); }
});

// ---------- klik kanan folder -> keluarkan (dengan konfirmasi ketik nama) ----------
let ctxFolder = null;
let rmFolder = null;

function hideCtx() { $('#ctx').hidden = true; }

function showCtx(x, y, folder) {
  ctxFolder = folder;
  const m = $('#ctx');
  m.hidden = false;
  m.style.left = Math.max(4, Math.min(x, window.innerWidth - m.offsetWidth - 4)) + 'px';
  m.style.top = Math.max(4, Math.min(y, window.innerHeight - m.offsetHeight - 4)) + 'px';
}

$('#ctx-remove').onclick = () => {
  hideCtx();
  if (ctxFolder) askRemove(ctxFolder);
};

function askRemove(f) {
  rmFolder = f;
  $('#rm-name').textContent = base(f.path);
  $('#rm-path').textContent = '(' + f.path + ')';
  const inp = $('#rm-input');
  inp.value = '';
  $('#rm-ok').disabled = true;
  $('#rm-modal').hidden = false;
  inp.focus();
}

function closeRm() {
  $('#rm-modal').hidden = true;
  rmFolder = null;
}

$('#rm-input').oninput = (e) => {
  $('#rm-ok').disabled = !rmFolder || e.target.value !== base(rmFolder.path);
};
$('#rm-input').onkeydown = (e) => {
  if (e.key === 'Enter' && !$('#rm-ok').disabled) $('#rm-ok').click();
};
$('#rm-cancel').onclick = closeRm;
$('#rm-ok').onclick = async () => {
  const f = rmFolder;
  if (!f || $('#rm-input').value !== base(f.path)) return;
  closeRm();
  S.folders = await invoke('remove_folder', { id: f.id });
  if (S.folderId === f.id) S.folderId = null;
  renderSidebar();
  await loadTimeline(S.tab);
  saveState();
};

document.addEventListener('click', hideCtx);
document.addEventListener('contextmenu', (e) => {
  e.preventDefault();
  if (!e.target.closest('.f-item')) hideCtx();
});
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  hideCtx();
  if (!$('#rm-modal').hidden) closeRm();
  if (!$('#quit-modal').hidden) $('#quit-modal').hidden = true;
});

// ---------- window: frameless, selalu fullscreen, konfirmasi tutup ----------
$('#win-min').onclick = () => win.minimize();
$('#win-close').onclick = () => win.close();
$('#watermark').onclick = () => invoke('open_profile').catch(() => {});

win.onCloseRequested((e) => {
  e.preventDefault();
  $('#quit-modal').hidden = false;
});
$('#quit-no').onclick = () => ($('#quit-modal').hidden = true);
$('#quit-yes').onclick = () => win.destroy();

const keepFullscreen = () => win.setFullscreen(true).catch(() => {});
win.onFocusChanged(({ payload }) => payload && keepFullscreen());
keepFullscreen();

// ---------- events dari Rust ----------
listen('media://thumb-progress', (e) => {
  const { pending, total } = e.payload;
  const box = $('#thumb-prog');
  if (!pending || !total) { box.hidden = true; return; }
  const done = total - pending;
  box.hidden = false;
  $('#tp-fill').style.transform = `scaleX(${done / total})`;
  $('#tp-text').textContent = `Thumbnail ${done}/${total}`;
});
listen('media://batch-added', (e) => {
  setStatus(`Memindai… +${e.payload.added_total}`);
  scheduleRefresh();
});
listen('media://scan-done', async (e) => {
  const p = e.payload;
  setStatus(p.skipped ? 'Folder tidak ditemukan' : `Selesai (+${p.added} / -${p.removed})`);
  S.folders = await invoke('list_folders');
  renderSidebar();
  scheduleRefresh();
});
listen('media://thumb-ready', (e) => {
  const { id, thumb_path, duration_sec } = e.payload;
  const patch = {};
  if (thumb_path) patch.thumb_path = thumb_path;
  if (duration_sec != null) patch.duration_sec = duration_sec;
  for (const g of Object.values(grids)) g.patchItem(id, patch);
});

// ---------- filter & pencarian ----------
initFilterUI(async (tab) => {
  if (tab !== S.tab) return;
  await loadTimeline(tab);
  grids[tab].scrollToIndex(0);
  saveState(0);
});
const geoActive = () => {
  const e = effective(S.tab);
  return S.tab === 'gallery' && (e.ratio_min != null || e.ratio_max != null);
};
let geoTimer = null;
listen('media://dims-progress', (e) => {
  if (!geoActive()) return;
  const { pending } = e.payload;
  setStatus(pending > 0 ? `Mengukur dimensi… sisa ${pending.toLocaleString('id-ID')}` : 'Dimensi selesai diukur');
  // refresh daftar dijarangkan (3 dtk) supaya tidak membebani query saat pengukuran berjalan
  if (!geoTimer) geoTimer = setTimeout(() => { geoTimer = null; scheduleRefresh(); }, 3000);
});
listen('media://dims-done', () => {
  if (geoActive()) scheduleRefresh();
});

// ---------- boot: instant session restore ----------
(async function boot() {
  const s = await invoke('init_session');
  S.folders = s.folders;
  S.folderId = s.folder_id;
  S.tab = s.tab;
  restoreFilters(s.state);
  renderSidebar();
  applyTabUi();
  setSidebar(s.state.sidebar_collapsed === '1', false);

  const g = grids[S.tab];
  S.tl[S.tab] = s.timeline;
  g.layout();
  g.reset(s.timeline.total, s.timeline.days);
  g.seed(s.items_offset, s.items);
  scrubber.setData(s.timeline.buckets, s.timeline.total);
  const idx = parseInt(s.state.last_scroll_index || '0', 10) || 0;
  g.scrollToIndex(idx);
  scrubber.setPosition(idx);
  updateFilterMeta(S.tab, s.timeline.total);
  if (s.state.last_year_month) setStatus('Terakhir: ' + fmtMonth(s.state.last_year_month));
})();

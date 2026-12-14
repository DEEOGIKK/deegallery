import { VirtualGrid } from './virtual-grid.js';
import { TimelineScrubber, fmtMonth } from './timeline-scrubber.js';
import { effective, dumpFilters, restoreFilters } from './filters.js';
import { initFilterUI, syncFilterUi, updateFilterMeta } from './filter-ui.js';
import * as ext from './external-import.js';
import { initSettings, openSettings } from './settings-modal.js';

const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { open: openDialog } = window.__TAURI__.dialog;
const win = window.__TAURI__.window.getCurrentWindow();

const $ = (s) => document.querySelector(s);
const S = {
  selId: null, tab: 'gallery', fid: { gallery: null, audio: null }, scroll: { gallery: 0, audio: 0 },
  folders: [], tl: { gallery: null, audio: null }, seq: {}, cps: [],
  // folder terpilih terpisah untuk tiap tab (galeri / audio)
  get folderId() { return this.fid[this.tab] ?? null; },
  set folderId(v) { this.fid[this.tab] = v; },
};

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
function starEl() {
  const s = document.createElement('span');
  s.className = 'fav';
  s.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 1.6l1.9 4.1 4.5.5-3.3 3 .9 4.4L8 11.4 4 13.6l.9-4.4-3.3-3 4.5-.5z" fill="currentColor"/></svg>';
  return s;
}

function renderGalleryCell(el, item) {
  el._item = item;
  const key = item ? item.id + '|' + (item.thumb_path || '') + '|' + item.duration_sec + '|' + (item.id === S.selId ? 1 : 0) + (item.is_fav ? 1 : 0) : 'ph';
  if (el._key === key) return;
  el._key = key;
  el.textContent = '';
  if (!item) { el.className = 'vcell ph'; return; }
  el.className = 'vcell ' + item.media_type + (item.id === S.selId ? ' sel' : '');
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
  if (item.is_fav) el.appendChild(starEl());
}

function renderAudioRow(el, item) {
  el._item = item;
  const key = item ? item.id + '|' + item.duration_sec + '|' + (item.id === S.selId ? 1 : 0) + (item.is_fav ? 1 : 0) : 'ph';
  if (el._key === key) return;
  el._key = key;
  el.textContent = '';
  el.className = item ? 'vcell row' + (item.id === S.selId ? ' sel' : '') : 'vcell row ph';
  if (!item) return;
  el.title = 'Klik dua kali untuk membuka di pemutar bawaan sistem';
  for (const [cls, txt] of [
    ['n', item.file_name],
    ['f', ''],
    ['m', base(item.folder_path)],
    ['m', fmtDate(item.taken_at)],
    ['d', fmtDur(item.duration_sec)],
    ['s', fmtSize(item.file_size)],
  ]) {
    const s = document.createElement('span');
    s.className = cls;
    s.textContent = txt;
    if (cls === 'f' && item.is_fav) s.appendChild(starEl());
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
    onClick: (item) => { S.selId = item.id; grids[tab].render(); },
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
  if (S.tab === 'external') return;
  const g = grids[S.tab];
  const i = idx ?? g.firstIndex();
  const it = g.peek(i);
  S.scroll[S.tab] = i;
  return invoke('set_state', {
    entries: {
      active_tab: S.tab,
      selected_folder_id: S.folderId == null ? 'all' : String(S.folderId),
      folder_gallery: S.fid.gallery == null ? 'all' : String(S.fid.gallery),
      folder_audio: S.fid.audio == null ? 'all' : String(S.fid.audio),
      last_scroll_index: String(i),
      scroll_gallery: String(S.scroll.gallery),
      scroll_audio: String(S.scroll.audio),
      last_date: it ? it.date_group : '',
      last_year_month: it ? it.year_month : '',
      ...dumpFilters(),
    },
  });
}

async function loadTimeline(tab) {
  if (!grids[tab]) return;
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
  const isExt = S.tab === 'external';
  $('#tabs').dataset.tab = S.tab;
  if (!isExt) { syncFilterUi(S.tab); renderSidebar(); }
  $('#tab-gallery').classList.toggle('active', S.tab === 'gallery');
  $('#tab-audio').classList.toggle('active', S.tab === 'audio');
  $('#tab-external').classList.toggle('active', isExt);
  $('#gallery-view').hidden = S.tab !== 'gallery';
  $('#audio-view').hidden = S.tab !== 'audio';
  $('#sidebar').hidden = isExt;
  $('#center').hidden = isExt;
  $('#ext').hidden = !isExt;
}

async function setTab(tab, restoreIdx) {
  S.tab = tab;
  applyTabUi();
  if (tab === 'external') return ext.onShow();
  grids[tab].layout();
  await loadTimeline(tab);
  const ri = restoreIdx ?? S.scroll[tab] ?? 0;
  if (ri) grids[tab].scrollToIndex(ri);
  scrubber.setPosition(ri);
  saveState(ri);
}

$('#tab-gallery').onclick = () => S.tab !== 'gallery' && setTab('gallery');
$('#tab-audio').onclick = () => S.tab !== 'audio' && setTab('audio');
$('#tab-external').onclick = () => S.tab !== 'external' && setTab('external');
$('#btn-settings').onclick = openSettings;

// ---------- sidebar: daftar folder ----------
async function selectFolder(id) {
  if (S.folderId === id) return;
  S.folderId = id;
  renderSidebar();
  await loadTimeline(S.tab);
  grids[S.tab].scrollToIndex(0);
  saveState(0);
}

const tabFolders = () => S.folders.filter((f) => f.kind === 'both' || f.kind === S.tab);
const cnt = (f) => (S.tab === 'audio' ? f.audio_count : f.gallery_count);

function renderSidebar() {
  const tf = tabFolders();
  if (S.folderId != null && !tf.some((f) => f.id === S.folderId)) S.folderId = null;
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
  box.appendChild(mk('Semua folder', tf.reduce((a, f) => a + cnt(f), 0), null, null));
  for (const f of tf) box.appendChild(mk(base(f.path), cnt(f), f.id, f));
}

$('#btn-add-folder').onclick = async () => {
  const sel = await openDialog({ directory: true, multiple: true });
  if (!sel) return;
  setStatus('Memindai…');
  S.folders = await invoke('add_folders', { paths: Array.isArray(sel) ? sel : [sel], kind: S.tab });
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
let ctxItem = null;
let rmFolder = null;

function hideCtx() { $('#ctx').hidden = true; }

function showCtx(x, y, folder, item) {
  ctxFolder = folder || null;
  ctxItem = item || null;
  const m = $('#ctx');
  $('#ctx-remove').hidden = !folder;
  for (const id of ['#ctx-fav', '#ctx-copypath', '#ctx-copyfile']) $(id).hidden = !item;
  if (item) $('#ctx-fav').textContent = item.is_fav ? 'Hapus dari favorit' : 'Favoritkan';
  m.hidden = false;
  m.style.left = Math.max(4, Math.min(x, window.innerWidth - m.offsetWidth - 4)) + 'px';
  m.style.top = Math.max(4, Math.min(y, window.innerHeight - m.offsetHeight - 4)) + 'px';
}

async function copyText(t) {
  try { await navigator.clipboard.writeText(t); return; } catch {}
  const ta = document.createElement('textarea');
  ta.value = t;
  ta.style.cssText = 'position:fixed;left:-9999px;top:0';
  document.body.appendChild(ta);
  ta.select();
  document.execCommand('copy');
  ta.remove();
}

$('#ctx-fav').onclick = async () => {
  const it = ctxItem;
  hideCtx();
  if (!it) return;
  const fav = !it.is_fav;
  try {
    await invoke('set_favorite', { path: it.file_path, fav });
  } catch (e) { return setStatus('Gagal favorit: ' + e); }
  for (const g of Object.values(grids)) g.patchItem(it.id, { is_fav: fav });
  setStatus(fav ? 'Ditambahkan ke favorit' : 'Dihapus dari favorit');
  if (effective(S.tab).fav) scheduleRefresh();
};
$('#ctx-copypath').onclick = async () => {
  const it = ctxItem;
  hideCtx();
  if (!it) return;
  await copyText(it.file_path);
  setStatus('Path disalin');
};
$('#ctx-copyfile').onclick = async () => {
  const it = ctxItem;
  hideCtx();
  if (!it) return;
  try {
    await invoke('copy_file_to_clipboard', { path: it.file_path });
    setStatus('File disalin — siap di-paste');
  } catch (e) { setStatus('Gagal menyalin file: ' + e); }
};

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
  S.folders = await invoke('remove_folder', { id: f.id, tab: S.tab });
  if (S.folderId === f.id) S.folderId = null;
  renderSidebar();
  await loadTimeline(S.tab);
  saveState();
};

document.addEventListener('click', hideCtx);
document.addEventListener('contextmenu', (e) => {
  e.preventDefault();
  if (e.target.closest('.f-item')) return;
  const cell = e.target.closest('.vcell');
  const it = cell && cell._item;
  if (it && it.file_path && (cell.closest('#gallery-view') || cell.closest('#audio-view'))) {
    S.selId = it.id;
    grids[S.tab].render();
    showCtx(e.clientX, e.clientY, null, it);
    return;
  }
  hideCtx();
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
  $('#quit-note').hidden = !ext.isBackupActive();
  $('#quit-modal').hidden = false;
});
$('#quit-no').onclick = () => ($('#quit-modal').hidden = true);
// auto-pause backup: tunggu chunk berjalan berhenti & status 'paused' tersimpan, baru tutup
$('#quit-yes').onclick = async () => {
  $('#quit-yes').disabled = true;
  try { await saveState(); } catch {} // simpan posisi scroll terakhir
  await ext.pauseForExit();
  win.destroy();
};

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
  if (S.tab !== 'gallery') return false;
  const e = effective('gallery');
  return e.ratio_min != null || e.ratio_max != null;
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
  initSettings(s.state);
  ext.init({ setStatus, state: s.state });
  S.folders = s.folders;
  S.tab = s.tab;
  const pf = (v) => (v && v !== 'all' && !isNaN(+v) ? +v : null);
  S.fid.gallery = pf(s.state.folder_gallery);
  S.fid.audio = pf(s.state.folder_audio);
  S.folderId = s.folder_id;
  S.scroll.gallery = parseInt(s.state.scroll_gallery || '0', 10) || 0;
  S.scroll.audio = parseInt(s.state.scroll_audio || '0', 10) || 0;
  try { S.cps = JSON.parse(s.state.checkpoints || '[]'); } catch { S.cps = []; }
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
  S.scroll[S.tab] = idx;
  g.scrollToIndex(idx);
  scrubber.setPosition(idx);
  updateFilterMeta(S.tab, s.timeline.total);
  if (s.state.last_date) setStatus('Terakhir: ' + fmtDay(s.state.last_date));
  else if (s.state.last_year_month) setStatus('Terakhir: ' + fmtMonth(s.state.last_year_month));
})();

// ---------- jam, tanggal & hari (realtime) di tengah header ----------
(function clock() {
  const d = $('#clk-date');
  const t = $('#clk-time');
  const tick = () => {
    const n = new Date();
    d.textContent = n.toLocaleDateString('id-ID', { weekday: 'long', day: '2-digit', month: 'long', year: 'numeric' });
    t.textContent = n.toLocaleTimeString('id-ID', { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false }).replace(/\./g, ':');
  };
  tick();
  setInterval(tick, 1000);
})();

// ---------- checkpoint posisi scroll (tahun / bulan / hari) ----------
const dayName = (d) => {
  const [y, m, dd] = d.split('-').map(Number);
  return new Date(y, m - 1, dd).toLocaleDateString('id-ID', { weekday: 'long', day: '2-digit', month: 'long', year: 'numeric' });
};
const saveCps = () => invoke('set_state', { entries: { checkpoints: JSON.stringify(S.cps) } }).catch(() => {});

function renderCps() {
  const box = $('#cp-list');
  box.textContent = '';
  if (!S.cps.length) {
    const e = document.createElement('div');
    e.className = 'cp-empty';
    e.textContent = 'Belum ada checkpoint. Scroll ke posisi yang diinginkan lalu klik "Simpan posisi sekarang".';
    box.appendChild(e);
    return;
  }
  for (const c of S.cps) {
    const row = document.createElement('div');
    row.className = 'cp-row';
    const info = document.createElement('div');
    info.className = 'cp-info';
    const n = document.createElement('b');
    n.textContent = c.name;
    const m = document.createElement('span');
    m.textContent = `${c.tab === 'audio' ? 'Audio' : 'Galeri'} · ${dayName(c.date)}`;
    info.append(n, m);
    const del = document.createElement('button');
    del.className = 'ghost cp-del';
    del.title = 'Hapus checkpoint';
    del.textContent = '✕';
    del.onclick = (e) => {
      e.stopPropagation();
      S.cps = S.cps.filter((x) => x.id !== c.id);
      saveCps();
      renderCps();
    };
    row.append(info, del);
    row.onclick = () => gotoCp(c);
    box.appendChild(row);
  }
}

async function gotoCp(c) {
  $('#cp-modal').hidden = true;
  if (S.tab !== c.tab) await setTab(c.tab);
  const off = await invoke('day_offset', { tab: c.tab, folderId: S.folderId, filter: effective(c.tab), date: c.date });
  const total = (S.tl[c.tab] && S.tl[c.tab].total) || 0;
  const idx = Math.max(0, Math.min(off + (c.rank || 0), Math.max(0, total - 1)));
  grids[c.tab].scrollToIndex(idx);
  scrubber.setPosition(idx);
  saveState(idx);
  setStatus('Checkpoint: ' + dayName(c.date));
}

async function addCp() {
  const g = grids[S.tab];
  const i = g.firstIndex();
  const it = g.peek(i);
  if (!it) return setStatus('Tidak ada posisi untuk disimpan');
  const off = await invoke('day_offset', { tab: S.tab, folderId: S.folderId, filter: effective(S.tab), date: it.date_group });
  const nm = $('#cp-name').value.trim();
  S.cps.unshift({
    id: Date.now(),
    name: nm || fmtDay(it.date_group),
    tab: S.tab,
    date: it.date_group,
    rank: Math.max(0, i - off),
    created: Date.now(),
  });
  $('#cp-name').value = '';
  saveCps();
  renderCps();
  setStatus('Checkpoint disimpan: ' + fmtDay(it.date_group));
}

$('#btn-cp').onclick = () => {
  if (S.tab === 'external') return;
  renderCps();
  $('#cp-modal').hidden = false;
};
$('#cp-close').onclick = () => ($('#cp-modal').hidden = true);
$('#cp-add').onclick = addCp;
$('#cp-name').addEventListener('keydown', (e) => { if (e.key === 'Enter') addCp(); });
$('#cp-modal').addEventListener('mousedown', (e) => { if (e.target.id === 'cp-modal') e.currentTarget.hidden = true; });
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') $('#cp-modal').hidden = true; });

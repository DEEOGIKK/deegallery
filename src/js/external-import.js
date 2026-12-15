// Tab External Import: deteksi perangkat (USB / MTP), grid media dengan seleksi, panel backup (pause/resume/batal).
import { VirtualGrid } from './virtual-grid.js';
import { createExplorer } from './device-explorer.js';
import { TimelineScrubber } from './timeline-scrubber.js';
import { parseQuery } from './filters.js';
import { getBackupPrefs, setLastBackupDir } from './settings-modal.js';
import { enhanceSelect, enhanceDate, refreshSelect, refreshDate } from './ui-controls.js';

const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { open: openDialog } = window.__TAURI__.dialog;
const $ = (s) => document.querySelector(s);

const X = {
  dev: null, devices: [], items: [], byId: new Map(), sel: new Set(), kind: '', scanId: 0, scanning: false,
  selMode: false, job: null, view: [], tried: new Set(), loaded: new Set(), q: [], busy: 0, ready: false, setStatus: () => {}, rb: 0,
  cache: new Map(), deferred: null, userPaused: new Set(), seenGone: false, resuming: false, polling: false, idx: new Map(), dayIdx: new Map(), monthIdx: new Map(), bk: { s: new Set(), k: new Set() }, bkT: 0, bkAt: 0, dragged: false, paused: false, sub: 'media', fq: '', fp: { smin: null, smax: null, dfrom: '', dto: '' }, opening: new Set(), ft: 0,
};
let grid = null;
let scrub = null;
let explorer = null;
const BADGE = { ios: 'Apple iOS / File Sharing', mtp: 'MTP Device', usb: 'USB Drive' };

const MONTHS = ['Januari', 'Februari', 'Maret', 'April', 'Mei', 'Juni', 'Juli', 'Agustus', 'September', 'Oktober', 'November', 'Desember'];
const DAYS = ['Minggu', 'Senin', 'Selasa', 'Rabu', 'Kamis', 'Jumat', 'Sabtu'];
const fmtDay = (d) => {
  const [y, m, dd] = d.split('-');
  const w = new Date(+y, +m - 1, +dd).getDay();
  return `${Number.isNaN(w) ? '' : DAYS[w] + ', '}${dd} ${MONTHS[+m - 1]} ${y}`;
};
const fmtSize = (b) => (b > 1073741824 ? (b / 1073741824).toFixed(2) + ' GB' : b > 1048576 ? (b / 1048576).toFixed(1) + ' MB' : Math.max(1, Math.round(b / 1024)) + ' KB');
const SV = (i) => `<svg viewBox="0 0 48 48" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${i}</svg>`;
const ICON_BK = SV('<rect x="8" y="9" width="32" height="10" rx="3"/><path d="M10 19v15a4 4 0 004 4h20a4 4 0 004-4V19M18 29l5 5 9-10"/>');
const isBacked = (it) => X.bk.s.has(it.id) || X.bk.k.has(it.file_name.toLowerCase() + '|' + it.file_size);
const ICON = {
  video: SV('<rect x="6" y="9" width="36" height="30" rx="8"/><path d="M20 18.5v11l9-5.5z"/>'),
  photo: SV('<rect x="6" y="9" width="36" height="30" rx="8"/><circle cx="17" cy="19.5" r="3.2"/><path d="M9 35l10-10 7 7 5-5 8 8"/>'),
  audio: SV('<path d="M18 33V12l18-4v21"/><circle cx="13" cy="34" r="5"/><circle cx="31" cy="30" r="5"/>'),
  usb: SV('<rect x="10" y="18" width="28" height="22" rx="6"/><path d="M17 18v-8h14v8M20 14h1M27 14h1"/>'),
  mtp: SV('<rect x="14" y="5" width="20" height="38" rx="6"/><path d="M21 38h6"/>'),
};

const jobRunning = () => !!X.job && X.job.status === 'running';
export const isBackupActive = jobRunning;

export async function pauseForExit() {
  try { await invoke('pause_active_backup'); } catch { /* tetap lanjut menutup */ }
}

// ---------------------------------------------------------------- grid
function renderCell(el, item) {
  el._item = item;
  const picked = !!item && X.sel.has(item.id);
  const backed = !!item && isBacked(item);
  const key = item ? item.id + '|' + (item.thumb_path || '') + '|' + (picked ? 1 : 0) + (X.selMode ? 1 : 0) + (backed ? 1 : 0) : 'ph';
  if (el._key === key) return;
  el._key = key;
  el.textContent = '';
  if (!item) { el.className = 'vcell ph'; return; }
  el.className = 'vcell ' + item.media_type + (picked ? ' picked' : '');
  el.title = `${item.file_name}\n${fmtSize(item.file_size)}${backed ? '\nSudah ada di backup' : ''}`;
  if (item.thumb_path) {
    const url = convertFileSrc(item.thumb_path);
    const img = new Image();
    img.decoding = 'async';
    img.draggable = false;
    if (X.loaded.has(url)) img.classList.add('in');
    else img.onload = () => { X.loaded.add(url); img.classList.add('in'); };
    img.src = url;
    el.appendChild(img);
  } else {
    el.classList.add('nothumb');
    el.innerHTML = ICON[item.media_type] || ICON.photo;
  }
  if (item.media_type !== 'photo') {
    const b = document.createElement('span');
    b.className = 'badge';
    b.textContent = item.extension.toUpperCase();
    el.appendChild(b);
  }
  if (item.media_type === 'audio') {
    const n = document.createElement('span');
    n.className = 'xname';
    n.textContent = item.file_name;
    el.appendChild(n);
  }
  if (backed) {
    const k = document.createElement('span');
    k.className = 'xbk';
    k.title = 'Sudah ada di backup';
    k.innerHTML = ICON_BK;
    el.appendChild(k);
  }
  if (X.selMode) {
    const c = document.createElement('span');
    c.className = 'xchk';
    el.appendChild(c);
  }
}

function onItemClick(item) {
  if (X.dragged) return;
  if (X.selMode) toggle(item);
  else openOnDevice(item);
}

// Buka file di aplikasi bawaan sistem (USB: langsung; MTP: disalin sementara ke cache lalu dibuka).
async function openOnDevice(item) {
  if (!item || !X.dev || X.opening.has(item.id)) return;
  X.opening.add(item.id);
  X.setStatus(X.dev.kind === 'mtp' ? `Mengambil ${item.file_name} dari perangkat…` : `Membuka ${item.file_name}…`);
  try {
    await invoke('open_external_device_file', { deviceId: X.dev.id, sourceId: item.id, fileName: item.file_name });
    X.setStatus('Dibuka: ' + item.file_name);
  } catch (e) {
    X.setStatus('Gagal membuka: ' + e);
  } finally {
    X.opening.delete(item.id);
  }
}

// ---------------------------------------------------------------- filter & pencarian (sisi klien, data sudah di memori)
function buildFilter() {
  let kq = null;
  const qs = X.fq.replace(/(^|\s)(?:type|tipe|jenis):(audio|musik)(?=\s|$)/gi, (_, sp) => { kq = 'audio'; return sp; });
  const r = parseQuery(qs);
  const kind = r.kind || kq;
  const none = !!(X.kind && kind && X.kind !== kind); // seg Foto + type:video -> kosong
  const k = X.kind || kind || null;
  const p = X.fp;
  const mx = (a, b) => (a == null ? b : b == null ? a : Math.max(a, b));
  const mn = (a, b) => (a == null ? b : b == null ? a : Math.min(a, b));
  const smin = mx(p.smin, r.size_min);
  const smax = mn(p.smax, r.size_max);
  const df = [p.dfrom || null, r.date_from].filter(Boolean).sort().pop() || null;
  const dt = [p.dto || null, r.date_to].filter(Boolean).sort()[0] || null;
  const exts = r.exts;
  const text = r.text.map((t) => t.toLowerCase());
  const active = !!(X.fq.trim() || X.kind || p.smin != null || p.smax != null || p.dfrom || p.dto);
  const fn = (it) => {
    if (none) return false;
    if (k && it.media_type !== k) return false;
    if (exts.length && !exts.includes(it.extension.toLowerCase())) return false;
    if (smin != null && it.file_size < smin) return false;
    if (smax != null && it.file_size > smax) return false;
    if (df && !(it.date_group && it.date_group >= df)) return false;
    if (dt && !(it.date_group && it.date_group <= dt)) return false;
    if (text.length) {
      const n = it.file_name.toLowerCase();
      for (const t of text) if (!n.includes(t)) return false;
    }
    return true;
  };
  return { fn, active };
}

function readFp() {
  const u = +$('#ext-f-unit').value;
  const num = (el) => { const v = parseFloat(el.value); return Number.isFinite(v) && v >= 0 ? Math.round(v * u) : null; };
  X.fp.smin = num($('#ext-f-smin'));
  X.fp.smax = num($('#ext-f-smax'));
  X.fp.dfrom = $('#ext-f-dfrom').value || '';
  X.fp.dto = $('#ext-f-dto').value || '';
}

function refreshFilterUi() {
  const n = (X.fp.smin != null || X.fp.smax != null ? 1 : 0) + (X.fp.dfrom || X.fp.dto ? 1 : 0);
  const b = $('#ext-f-badge');
  b.hidden = !n;
  b.textContent = n;
  $('#ext-filter').classList.toggle('on', n > 0 || !$('#ext-fpanel').hidden);
  $('#ext-q-clear').hidden = !X.fq;
  $('#ext-reset').hidden = !buildFilter().active;
}

function applyFilter() {
  clearTimeout(X.ft);
  X.ft = setTimeout(() => { refreshFilterUi(); rebuild(); }, 200);
}

function setMode(on) {
  X.selMode = on;
  $('#ext-grid').classList.toggle('selmode', on);
  $('#ext-mode').classList.toggle('on', on);
  grid.render();
}

function onVisible(ids) {
  X.q = ids.filter((id) => !X.tried.has(id));
  pump();
}

function pump() {
  while (X.busy < (jobRunning() ? 1 : 3) && X.q.length && X.dev) {
    const id = X.q.shift();
    if (X.tried.has(id)) continue;
    const it = X.byId.get(id);
    if (!it || it.media_type === 'audio') continue;
    X.tried.add(id);
    X.busy++;
    const dev = X.dev.id;
    invoke('get_external_thumb', { deviceId: dev, sourceId: id })
      .then((p) => { if (p && X.dev && X.dev.id === dev) grid.patchItem(id, { thumb_path: p }); })
      .catch(() => {})
      .finally(() => { X.busy--; pump(); });
  }
}

function toggle(item) {
  if (X.sel.has(item.id)) X.sel.delete(item.id);
  else X.sel.add(item.id);
  updateInfo();
  grid.render();
}

// ---------------------------------------------------------------- penanda "sudah ada di backup"
async function refreshBackedUp() {
  if (!X.dev) return;
  const dev = X.dev.id;
  X.bkAt = Date.now();
  try {
    const r = await invoke('get_backed_up', { deviceId: dev });
    if (!X.dev || X.dev.id !== dev) return;
    X.bk = { s: new Set(r.sources), k: new Set(r.keys) };
    grid.render();
  } catch { /* abaikan */ }
}

// selama backup berjalan, perbarui penanda paling sering tiap 4 dtk
function refreshBackedUpSoon() {
  if (X.bkT || Date.now() - X.bkAt < 4000) return;
  X.bkT = setTimeout(() => { X.bkT = 0; refreshBackedUp(); }, 500);
}

// ---------------------------------------------------------------- seleksi per hari & drag-select
// Mode Seleksi: klik teks tanggal = pilih semua file hari itu; Shift+klik = sebulan penuh (klik lagi = batal pilih).
function toggleDay(label, e) {
  if (!X.selMode) return;
  // Shift+klik tanggal = seluruh bulan itu
  const r = e && e.shiftKey ? X.monthIdx.get(label.slice(0, 7)) : X.dayIdx.get(label);
  if (!r) return;
  let all = true;
  for (let i = r[0]; i < r[1]; i++) if (!X.sel.has(X.view[i].id)) { all = false; break; }
  for (let i = r[0]; i < r[1]; i++) {
    const id = X.view[i].id;
    if (all) X.sel.delete(id);
    else X.sel.add(id);
  }
  updateInfo();
  grid.render();
}

// Klik-tahan di atas file lalu seret: memilih rentang dari file awal sampai file di bawah kursor
// (urut seperti di grid). Kalau file awal sudah terpilih, seretan = batal pilih. Ada auto-scroll di tepi.
function initDragSelect() {
  const vp = $('#ext-grid');
  const D = { on: false, active: false, a: -1, cur: -1, add: true, base: null, x: 0, y: 0, sx: 0, sy: 0, raf: 0 };

  const apply = () => {
    const lo = Math.min(D.a, D.cur);
    const hi = Math.max(D.a, D.cur);
    const s = new Set(D.base);
    for (let i = lo; i <= hi; i++) {
      const id = X.view[i].id;
      if (D.add) s.add(id);
      else s.delete(id);
    }
    X.sel = s;
    updateInfo();
    grid.render();
  };

  const probe = () => {
    const r = vp.getBoundingClientRect();
    const x = Math.min(r.right - 70, Math.max(r.left + 2, D.x)); // 70px kanan = scrubber
    const y = Math.min(r.bottom - 2, Math.max(r.top + 2, D.y));
    const el = document.elementFromPoint(x, y);
    const c = el && el.closest ? el.closest('.vcell') : null;
    const i = c && c._item ? X.idx.get(c._item.id) : undefined;
    if (i !== undefined && i !== D.cur) { D.cur = i; apply(); }
  };

  const tick = () => {
    if (!D.active) return;
    const r = vp.getBoundingClientRect();
    const z = 48;
    let dy = 0;
    if (D.y < r.top + z) dy = -Math.ceil((r.top + z - D.y) / 3);
    else if (D.y > r.bottom - z) dy = Math.ceil((D.y - (r.bottom - z)) / 3);
    if (dy) { vp.scrollTop += dy; probe(); }
    D.raf = requestAnimationFrame(tick);
  };

  vp.addEventListener('pointerdown', (e) => {
    if (!X.selMode || e.button !== 0) return;
    const c = e.target.closest('.vcell');
    const i = c && c._item ? X.idx.get(c._item.id) : undefined;
    if (i === undefined) return;
    Object.assign(D, { on: true, active: false, a: i, cur: i, add: !X.sel.has(c._item.id), base: new Set(X.sel), sx: e.clientX, sy: e.clientY, x: e.clientX, y: e.clientY });
  });

  document.addEventListener('pointermove', (e) => {
    if (!D.on) return;
    D.x = e.clientX;
    D.y = e.clientY;
    if (!D.active) {
      if (Math.hypot(D.x - D.sx, D.y - D.sy) < 5) return;
      D.active = true;
      apply();
      D.raf = requestAnimationFrame(tick);
    }
    probe();
  });

  const end = () => {
    if (!D.on) return;
    if (D.active) {
      X.dragged = true; // telan klik/dblclick susulan di akhir seretan
      setTimeout(() => { X.dragged = false; }, 60);
    }
    cancelAnimationFrame(D.raf);
    D.on = false;
    D.active = false;
    D.base = null;
  };
  document.addEventListener('pointerup', end);
  document.addEventListener('pointercancel', end);
}

// ---------------------------------------------------------------- view / daftar
function rebuild() {
  X.items.sort((a, b) => b.taken_at - a.taken_at || (a.id < b.id ? 1 : -1));
  const flt = buildFilter();
  X.view = flt.active ? X.items.filter(flt.fn) : X.items.slice();
  const days = [];
  for (const it of X.view) {
    const l = days[days.length - 1];
    if (l && l.date === it.date_group) l.count++;
    else days.push({ date: it.date_group, count: 1 });
  }
  X.idx = new Map();
  X.view.forEach((it, i) => X.idx.set(it.id, i));
  X.dayIdx = new Map();
  let off = 0;
  X.monthIdx = new Map();
  for (const d of days) {
    X.dayIdx.set(d.date, [off, off + d.count]);
    const ym = d.date.slice(0, 7);
    const m = X.monthIdx.get(ym);
    if (m) m[1] = off + d.count;
    else X.monthIdx.set(ym, [off, off + d.count]);
    off += d.count;
  }
  grid.reset(X.view.length, days);
  for (let o = 0; o < X.view.length; o += grid.pageSize) grid.seed(o, X.view.slice(o, o + grid.pageSize));
  const bk = [];
  X.view.forEach((it, i) => {
    const l = bk[bk.length - 1];
    if (l && l.year_month === it.year_month) l.count++;
    else bk.push({ year_month: it.year_month, count: 1, offset: i });
  });
  scrub.setData(bk, X.view.length);
  scrub.setPosition(grid.firstIndex());
  updateInfo();
  renderEmpty();
}

function scheduleRebuild() {
  if (X.rb) return;
  X.rb = setTimeout(() => { X.rb = 0; rebuild(); }, 600);
}

function selBytes() {
  let t = 0;
  for (const id of X.sel) { const it = X.byId.get(id); if (it) t += it.file_size; }
  return t;
}

function updateInfo() {
  $('#ext-info').textContent = X.scanning
    ? `${X.paused ? 'Pemindaian dijeda' : 'Memindai…'} ${X.items.length.toLocaleString('id-ID')} file`
    : `${X.view.length.toLocaleString('id-ID')}${X.view.length !== X.items.length ? ' dari ' + X.items.length.toLocaleString('id-ID') : ''} item · ${X.sel.size.toLocaleString('id-ID')} dipilih${X.sel.size ? ' · ± ' + fmtSize(selBytes()) : ''}`;
  const busy = !!X.job && (X.job.status === 'running' || X.job.status === 'paused');
  $('#ext-go').disabled = !X.sel.size || busy;
  renderHead();
}

// Header kontekstual perangkat aktif + indikator scan (tetap ter-update saat sub-tab Explorer terbuka).
function renderHead() {
  const h = $('#ext-devhead');
  if (!h) return;
  h.hidden = !X.dev;
  if (!X.dev) return;
  $('#ext-dh-name').textContent = X.dev.name;
  $('#ext-dh-badge').textContent = BADGE[X.dev.kind] || X.dev.kind;
  $('#ext-dh-scan').textContent = X.scanning
    ? (X.paused ? 'Pemindaian dijeda' : `Memindai media: ${X.items.length.toLocaleString('id-ID')} item…`)
    : X.deferred ? 'Pemindaian ditunda (backup berjalan)' : X.items.length ? `${X.items.length.toLocaleString('id-ID')} media ditemukan` : '';
  const pb = $('#ext-pause');
  pb.hidden = !X.scanning;
  pb.textContent = X.paused ? 'Lanjutkan Scan' : 'Pause Scan';
}

// Ganti sub-tab TIDAK menghentikan / menjeda scan; worker backend jalan terus.
function setSub(v) {
  X.sub = v;
  $('#ext-media').hidden = v !== 'media';
  $('#ext-explorer').hidden = v !== 'explorer';
  for (const b of $('#ext-sub').children) b.classList.toggle('on', b.dataset.v === v);
  if (v === 'explorer') explorer.show();
  else grid.layout();
}

async function togglePause() {
  if (!X.dev || !X.scanning) return;
  const cmd = X.paused ? 'resume_external_scan' : 'pause_external_scan';
  try {
    await invoke(cmd, { deviceId: X.dev.id });
  } catch (e) {
    X.setStatus('Gagal mengubah status scan: ' + e);
  }
}

function renderEmpty() {
  const e = $('#ext-empty');
  if (!X.dev) {
    e.textContent = X.devices.length ? 'Pilih perangkat di atas' : 'Tidak ada perangkat terdeteksi. Colok flashdisk / HP, lalu klik Refresh Perangkat.';
    e.hidden = false;
  } else if (X.view.length) {
    e.hidden = true;
  } else if (X.deferred && X.deferred.id === X.dev.id) {
    e.textContent = 'Backup sedang berjalan. Perangkat ini akan dipindai otomatis setelah transfer selesai.';
    e.hidden = false;
  } else if (X.scanning) {
    e.textContent = 'Memindai perangkat…';
    e.hidden = false;
  } else if (X.items.length) {
    e.textContent = 'Tidak ada media yang cocok dengan filter';
    e.hidden = false;
  } else {
    e.textContent = X.dev.kind === 'mtp'
      ? "Tidak ada media ditemukan. Pastikan layar HP terbuka (unlocked) dan pilih 'Transfer File' / 'Trust' pada perangkat."
      : 'Tidak ada media ditemukan di perangkat ini.';
    e.hidden = false;
  }
}

function clearItems() {
  X.items = []; X.byId = new Map(); X.sel = new Set(); X.tried = new Set(); X.q = []; X.view = [];
  grid.reset(0, []);
}

// Cache per perangkat: pindah perangkat / tab tidak menghilangkan hasil scan & seleksi (tanpa scan ulang).
function stash() {
  if (X.dev && X.items.length) X.cache.set(X.dev.id, { items: X.items, sel: X.sel, complete: !X.scanning });
}
function restore(c) {
  X.items = c.items;
  X.byId = new Map(c.items.map((i) => [i.id, i]));
  X.sel = c.sel;
  X.tried = new Set();
  X.q = [];
  X.scanning = false;
  rebuild();
  renderDevices();
  renderEmpty();
}

// ---------------------------------------------------------------- perangkat
function renderDevices() {
  const box = $('#ext-devlist');
  box.textContent = '';
  if (!X.devices.length) {
    const m = document.createElement('span');
    m.className = 'xmuted';
    m.textContent = 'Tidak ada perangkat terdeteksi';
    box.appendChild(m);
  }
  for (const d of X.devices) {
    const b = document.createElement('button');
    b.className = 'xdev' + (X.dev && X.dev.id === d.id ? ' on' : '');
    b.innerHTML = (d.kind === 'usb' ? ICON.usb : ICON.mtp) + '<span></span><small></small>';
    b.children[1].textContent = d.name;
    b.children[2].textContent = d.detail || '';
    b.onclick = () => selectDevice(d);
    box.appendChild(b);
  }
}

async function refreshDevices() {
  const btn = $('#ext-refresh');
  btn.disabled = true;
  let ok = true;
  try {
    X.devices = await invoke('list_external_devices');
  } catch (e) {
    ok = false;
    X.setStatus('Gagal membaca perangkat: ' + e);
    if (!jobRunning()) X.devices = [];
  }
  btn.disabled = false;
  // Saat transfer berjalan, tampilan perangkat TIDAK direset walau daftar sesaat tidak lengkap.
  if (ok && !jobRunning()) {
    for (const id of [...X.cache.keys()]) if (!X.devices.some((d) => d.id === id)) X.cache.delete(id);
    if (X.dev && !X.devices.some((d) => d.id === X.dev.id)) { X.dev = null; X.scanning = false; X.paused = false; X.deferred = null; clearItems(); explorer.setDevice(null); setSub('media'); }
  }
  renderDevices();
  if (!X.dev && X.devices.length === 1) selectDevice(X.devices[0]);
  else { updateInfo(); renderEmpty(); }
  tryResume(X.devices);
}

function selectDevice(d) {
  if (X.dev && X.dev.id === d.id) return;
  // hanya di sini (ganti perangkat) scan lama dibatalkan; pindah sub-tab tidak pernah membatalkan
  if (X.dev && X.scanning) invoke('cancel_external_scan', { deviceId: X.dev.id }).catch(() => {});
  stash();
  X.dev = d;
  X.deferred = null;
  X.scanning = false;
  X.paused = false;
  explorer.setDevice(d);
  setSub('media');
  X.bk = { s: new Set(), k: new Set() };
  clearItems();
  refreshBackedUp();
  const c = X.cache.get(d.id);
  if (c && c.complete) return restore(c);
  startScan(d);
}

function rescanDevice() {
  if (!X.dev) return;
  X.cache.delete(X.dev.id);
  clearItems();
  startScan(X.dev);
}

// Scan perangkat baru DITUNDA selama transfer berjalan (antrean MTP tunggal: scan akan menahan penyalinan).
function startScan(d) {
  if (jobRunning()) {
    X.deferred = d;
    X.scanning = false;
    renderDevices();
    updateInfo();
    renderEmpty();
    X.setStatus('Backup berjalan, scan perangkat ditunda sampai selesai');
    return;
  }
  X.deferred = null;
  X.scanId = Math.max(Date.now(), X.scanId + 1);
  X.scanning = true;
  X.paused = false;
  renderDevices();
  updateInfo();
  renderEmpty();
  invoke('scan_external_device', { deviceId: d.id, scanId: X.scanId }).catch((e) => {
    X.scanning = false;
    if (String(e).startsWith('DEFER')) X.deferred = d;
    else X.setStatus('Gagal memindai: ' + e);
    renderEmpty();
  });
}

function runDeferred() {
  if (!X.deferred || jobRunning() || !X.dev || X.dev.id !== X.deferred.id) return;
  const d = X.deferred;
  X.deferred = null;
  startScan(d);
}

// ---------------------------------------------------------------- lanjut otomatis (app sempat ditutup / kabel terlepas)
const setUserPaused = (id) => {
  if (id == null) X.userPaused.clear();
  else X.userPaused.add(id);
  invoke('set_state', { entries: { backup_user_paused: id == null ? '' : String(id) } }).catch(() => {});
};

async function tryResume(list) {
  const j = X.job;
  if (!j || j.status !== 'paused' || X.userPaused.has(j.id) || X.resuming) return;
  if (!list.some((d) => d.id === j.device_id)) { X.seenGone = true; return; }
  // dijeda karena error (HP terkunci / kabel): tunggu perangkat dicabut lalu dicolok lagi supaya tidak berulang-ulang
  if (j.errors > 0 && !X.seenGone) return;
  X.resuming = true;
  try {
    await invoke('resume_backup', { jobId: j.id });
    X.seenGone = false;
    if (X.job && X.job.id === j.id) X.job.status = 'running';
    renderJob();
    X.setStatus('Backup dilanjutkan otomatis');
  } catch { /* coba lagi di putaran berikutnya */ } finally {
    X.resuming = false;
  }
}

// Selama transfer berjalan: perangkat yang baru dicolok tetap muncul di daftar (tanpa auto-scan / auto-pilih).
async function pollDevices() {
  if (X.polling || !jobRunning()) return;
  X.polling = true;
  try {
    const l = await invoke('list_external_devices');
    if (l.map((d) => d.id).join('|') !== X.devices.map((d) => d.id).join('|')) {
      X.devices = l;
      renderDevices();
    }
  } catch { /* abaikan */ } finally {
    X.polling = false;
  }
}

async function pollResume() {
  if (X.polling || !X.job || X.job.status !== 'paused' || X.userPaused.has(X.job.id)) return;
  X.polling = true;
  try {
    tryResume(await invoke('list_external_devices'));
  } catch { /* abaikan */ } finally {
    X.polling = false;
  }
}

// ---------------------------------------------------------------- panel job (banner resume / progres / ringkasan)
const fmtSpeed = (b) => (b > 0 ? (b / 1048576).toFixed(1) + ' MB/s' : '—');
const setTxt = (sel, t) => { const e = $(sel); if (e) e.textContent = t; };
let cancelArm = 0;

function bindJob(id, fn) { const b = $(id); if (b) b.onclick = fn; }

function renderJob() {
  const j = X.job;
  const box = $('#ext-job');
  if (!j || j.status === 'cancelled') { X.job = null; box.hidden = true; box.dataset.st = ''; updateInfo(); runDeferred(); return; }
  box.hidden = false;
  if (box.dataset.st !== j.status) {
    box.dataset.st = j.status;
    cancelArm = 0;
    if (j.status === 'running') {
      box.innerHTML = `<div class="xj-main"><b id="xj-title"></b><div class="xp-bar"><i id="xj-fill"></i></div><div class="xmuted" id="xj-line"></div></div>
        <button id="xj-pause">Pause</button><button id="xj-cancel" class="danger">Batal</button>`;
      bindJob('#xj-pause', () => { setUserPaused(X.job.id); invoke('pause_backup', { jobId: X.job.id }).catch((e) => X.setStatus('Gagal pause: ' + e)); });
      bindJob('#xj-cancel', cancelClick);
    } else if (j.status === 'paused') {
      box.innerHTML = `<div class="xj-main"><b id="xj-title"></b><div class="xmuted" id="xj-line"></div></div>
        <button id="xj-resume" class="primary">Lanjutkan</button><button id="xj-cancel" class="danger">Batalkan</button>`;
      bindJob('#xj-resume', () => invoke('resume_backup', { jobId: X.job.id }).then(() => { setUserPaused(null); X.job.status = 'running'; renderJob(); }).catch((e) => X.setStatus('Gagal melanjutkan: ' + e)));
      bindJob('#xj-cancel', cancelClick);
    } else {
      box.innerHTML = `<div class="xj-main"><b id="xj-title"></b><div class="xmuted" id="xj-line"></div></div><button id="xj-close">Tutup</button>`;
      bindJob('#xj-close', () => { X.job = null; renderJob(); });
    }
  }
  const pct = j.total_bytes ? Math.min(1, j.done_bytes / j.total_bytes) : 0;
  const cnt = `${(j.done_files || 0).toLocaleString('id-ID')}/${(j.total_files || 0).toLocaleString('id-ID')} file`;
  if (j.status === 'running') {
    setTxt('#xj-title', `Mencadangkan dari ${j.device_name}`);
    const f = $('#xj-fill'); if (f) f.style.transform = `scaleX(${pct})`;
    setTxt('#xj-line', `${j.file || '…'} · ${cnt} · ${fmtSpeed(j.speed)} · dilewati ${j.skipped || 0}${j.errors ? ' · gagal ' + j.errors : ''}`);
  } else if (j.status === 'paused') {
    setTxt('#xj-title', `Transfer tertunda dari ${j.device_name} (${cnt} selesai)`);
    setTxt('#xj-line', j.errors ? 'Dijeda karena beberapa file gagal (kabel terlepas / HP terkunci?). Sambungkan ulang lalu Lanjutkan.' : 'Dijeda. Sambungkan perangkat yang sama lalu Lanjutkan.');
  } else {
    setTxt('#xj-title', `Backup selesai dari ${j.device_name}`);
    setTxt('#xj-line', `${cnt} · dilewati ${j.skipped || 0}${j.errors ? ' · gagal ' + j.errors : ''}`);
  }
  updateInfo();
  runDeferred();
}

function cancelClick() {
  const b = $('#xj-cancel');
  if (!cancelArm) {
    cancelArm = setTimeout(() => { cancelArm = 0; if (b) b.textContent = X.job && X.job.status === 'paused' ? 'Batalkan' : 'Batal'; }, 3000);
    b.textContent = 'Yakin batalkan?';
    return;
  }
  clearTimeout(cancelArm);
  cancelArm = 0;
  invoke('cancel_backup', { jobId: X.job.id }).catch((e) => X.setStatus('Gagal membatalkan: ' + e));
}

async function refreshJob() {
  try {
    const j = await invoke('get_pending_backup_job');
    if (j) X.job = { skipped: 0, errors: 0, speed: 0, file: '', ...X.job, ...j };
    else if (X.job && X.job.status !== 'completed') X.job = null;
  } catch { /* abaikan */ }
  renderJob();
}

// Tujuan backup SELALU ditanya. Pilihan cepat: folder terakhir, di dalam parent default (subfolder nama perangkat), atau pilih lain.
const safeName = (n) => (n || 'Perangkat').replace(/[<>:"/\\|?*\x00-\x1f]/g, '_').trim().replace(/\.+$/, '') || 'Perangkat';
const joinPath = (a, b) => a.replace(/[\\/]+$/, '') + (a.includes('\\') ? '\\' : '/') + b;

function askDest() {
  const { parent, last } = getBackupPrefs();
  const pick = async () => {
    const d = await openDialog({ directory: true, multiple: false, title: 'Pilih folder tujuan backup', defaultPath: last || parent || undefined });
    return Array.isArray(d) ? d[0] : d || null;
  };
  if (!last && !parent) return pick();
  return new Promise((resolve) => {
    const m = $('#dest-modal');
    const box = $('#dest-opts');
    box.textContent = '';
    const done = (v) => { m.hidden = true; resolve(v); };
    const opt = (title, sub, fn) => {
      const b = document.createElement('button');
      b.className = 'dest-opt';
      const t = document.createElement('b');
      t.textContent = title;
      const s = document.createElement('small');
      s.textContent = sub;
      b.append(t, s);
      b.onclick = fn;
      box.appendChild(b);
    };
    if (last) opt('Folder backup terakhir', last, () => done(last));
    if (parent) {
      const sub = joinPath(parent, safeName(X.dev.name));
      opt('Di dalam folder parent default', sub, () => done(sub));
    }
    opt('Pilih folder lain…', 'Buka dialog pilih folder', async () => { m.hidden = true; resolve(await pick()); });
    $('#dest-cancel').onclick = () => done(null);
    m.onpointerdown = (e) => e.target === m && done(null);
    m.hidden = false;
  });
}

async function startImport() {
  if (!X.dev || !X.sel.size) return;
  const dest = await askDest();
  if (!dest) return;
  const items = X.items
    .filter((i) => X.sel.has(i.id))
    .map(({ source_id, file_name, media_type, extension, file_size, taken_at, year_month, date_group }) => ({
      source_id, file_name, media_type, extension, file_size, taken_at, year_month, date_group,
    }));
  try {
    const id = await invoke('start_backup', { deviceId: X.dev.id, deviceName: X.dev.name, destDir: dest, items });
    X.job = { id, status: 'running', device_id: X.dev.id, device_name: X.dev.name, done_files: 0, total_files: items.length, done_bytes: 0, total_bytes: items.reduce((a, i) => a + i.file_size, 0), skipped: 0, errors: 0, speed: 0, file: '' };
    setLastBackupDir(dest);
    X.sel.clear();
    grid.render();
    renderJob();
  } catch (e) {
    X.setStatus('Gagal memulai backup: ' + e);
  }
}

// ---------------------------------------------------------------- init
export function init({ setStatus, state = {} }) {
  if (X.ready) return;
  X.ready = true;
  X.setStatus = setStatus;
  if (state.backup_user_paused) X.userPaused.add(parseInt(state.backup_user_paused, 10));
  $('#ext').innerHTML = `
    <div id="dest-modal" class="overlay" hidden>
      <div class="dlg">
        <h3>Backup ke mana?</h3>
        <p class="xmuted">Pilih folder tujuan. Subfolder bulan &amp; 7 hari dibuat otomatis dari tanggal media.</p>
        <div id="dest-opts" class="dest-opts"></div>
        <div class="btns"><button id="dest-cancel">Batal</button></div>
      </div>
    </div>
    <div id="ext-job" class="xbar" hidden></div>
    <div class="xbar">
      <div id="ext-devlist" class="xlist"></div>
      <button id="ext-refresh" class="ghost">Refresh Perangkat</button>
      <button id="ext-rescan" class="ghost" title="Pindai ulang isi perangkat yang dipilih">Scan Ulang</button>
    </div>
    <div id="ext-devhead" class="xbar" hidden>
      <b id="ext-dh-name"></b><span id="ext-dh-badge" class="xbadge"></span><span id="ext-dh-scan" class="xmuted"></span>
      <span class="xgrow"></span>
      <div id="ext-sub" class="seg" role="group"><button data-v="media" class="on">Media Scan</button><button data-v="explorer">Explorer</button></div>
    </div>
    <div id="ext-media" class="xpane">
    <div class="xbar">
      <label id="ext-search" class="xsearch">
        <svg viewBox="0 0 16 16" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5L14 14"/></svg>
        <input id="ext-q" type="text" autocomplete="off" spellcheck="false" placeholder="Cari nama… (type:video ext:mp4 size:>50mb date:2025)" />
        <button id="ext-q-clear" class="win" title="Hapus pencarian" aria-label="Hapus" hidden>
          <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M4 4l8 8M12 4l-8 8"/></svg>
        </button>
      </label>
      <button id="ext-filter">Filter<span id="ext-f-badge" hidden></span></button>
      <button id="ext-reset" class="ghost" hidden>Reset</button>
    </div>
    <div id="ext-fpanel" class="xbar xfp" hidden>
      <div class="fgrp">
        <label>Ukuran file</label>
        <div class="frow">
          <input id="ext-f-smin" type="number" min="0" step="any" placeholder="Min" />
          <span>–</span>
          <input id="ext-f-smax" type="number" min="0" step="any" placeholder="Maks" />
          <select id="ext-f-unit"><option value="1024">KB</option><option value="1048576" selected>MB</option><option value="1073741824">GB</option></select>
        </div>
      </div>
      <div class="fgrp">
        <label>Tanggal</label>
        <div class="frow">
          <input id="ext-f-dfrom" type="hidden" />
          <span>–</span>
          <input id="ext-f-dto" type="hidden" />
        </div>
      </div>
      <p class="fhelp xhelp">Kolom cari: teks = nama file; <code>"frasa"</code>; <code>type:foto</code> / <code>video</code> / <code>audio</code>; <code>ext:jpg,mp4</code> atau <code>.mp3</code>; <code>size:&gt;5mb</code> <code>size:1mb-10mb</code>; <code>date:2025</code> <code>date:2025-01..2025-06</code>. Semua bisa digabung dan berlaku untuk "Pilih Semua".</p>
    </div>
    <div class="xbar">
      <div id="ext-kind" class="seg" role="group">
        <button data-v="" class="on">Semua</button><button data-v="photo">Foto</button><button data-v="video">Video</button><button data-v="audio">Audio</button>
      </div>
      <button id="ext-mode" title="Klik item untuk memilih (klik/seret untuk memilih; klik tanggal = pilih sehari; tanpa mode ini, klik = buka di aplikasi eksternal)">Mode Seleksi</button>
      <button id="ext-all">Pilih Semua</button>
      <button id="ext-new" title="Pilih hanya file yang belum ada di backup (sesuai filter yang aktif)">Pilih yang Belum Backup</button>
      <button id="ext-none" class="ghost">Batal Pilih</button>
      <button id="ext-pause" class="ghost" hidden>Pause Scan</button>
      <span id="ext-info" class="xmuted"></span>
      <span class="xgrow"></span>
      <button id="ext-go" class="primary" disabled>Import &amp; Backup ke Folder…</button>
    </div>
    <div class="xwrap"><div id="ext-grid" class="view"></div><div id="ext-empty" class="xempty"></div><aside id="ext-scrubber"></aside></div>
    </div>
    <div id="ext-explorer" class="xpane" hidden></div>
`;
  scrub = new TimelineScrubber($('#ext-scrubber'), (idx) => grid.scrollToIndex(idx));

  grid = new VirtualGrid({
    viewport: $('#ext-grid'),
    fetchPage: (offset, limit) => Promise.resolve(X.view.slice(offset, offset + limit)),
    renderCell,
    minCell: 150,
    gap: 4,
    groupLabel: fmtDay,
    onClick: onItemClick,
    onDblClick: (it) => X.selMode && !X.dragged && openOnDevice(it),
    onHeadClick: toggleDay,
    onScroll: (i) => scrub.setPosition(i),
    onVisible,
  });

  explorer = createExplorer($('#ext-explorer'), { setStatus });
  $('#ext-sub').onclick = (e) => { const b = e.target.closest('button'); if (b && X.dev) setSub(b.dataset.v); };
  $('#ext-pause').onclick = togglePause;
  initDragSelect();
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && !$('#dest-modal').hidden) $('#dest-cancel').click(); });
  $('#ext-refresh').onclick = refreshDevices;
  $('#ext-rescan').onclick = rescanDevice;
  $('#ext-mode').onclick = () => setMode(!X.selMode);
  $('#ext-all').onclick = () => { setMode(true); for (const i of X.view) X.sel.add(i.id); updateInfo(); grid.render(); };
  $('#ext-new').onclick = async () => {
    if (!X.dev) return;
    await refreshBackedUp(); // pastikan penanda terbaru
    setMode(true);
    X.sel = new Set();
    for (const i of X.view) if (!isBacked(i)) X.sel.add(i.id);
    updateInfo();
    grid.render();
    X.setStatus(X.sel.size ? `${X.sel.size.toLocaleString('id-ID')} file belum ada di backup dipilih` : 'Semua file sudah ada di backup');
  };
  $('#ext-none').onclick = () => { X.sel.clear(); updateInfo(); grid.render(); };
  $('#ext-go').onclick = startImport;
  $('#ext-kind').onclick = (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    X.kind = b.dataset.v;
    for (const x of $('#ext-kind').children) x.classList.toggle('on', x === b);
    rebuild();
    refreshFilterUi();
  };

  // pencarian & filter
  enhanceSelect($('#ext-f-unit'));
  enhanceDate($('#ext-f-dfrom'), { placeholder: 'Dari', max: () => X.fp.dto || '' });
  enhanceDate($('#ext-f-dto'), { placeholder: 'Sampai', align: 'right', min: () => X.fp.dfrom || '' });
  const q = $('#ext-q');
  q.addEventListener('input', () => { X.fq = q.value; applyFilter(); refreshFilterUi(); });
  q.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    if (q.value) { q.value = ''; q.dispatchEvent(new Event('input')); } else q.blur();
  });
  $('#ext-q-clear').onclick = () => { q.value = ''; X.fq = ''; applyFilter(); refreshFilterUi(); q.focus(); };
  for (const id of ['#ext-f-smin', '#ext-f-smax', '#ext-f-unit', '#ext-f-dfrom', '#ext-f-dto']) {
    const on = () => { readFp(); applyFilter(); };
    $(id).addEventListener('input', on);
    $(id).addEventListener('change', on);
  }
  $('#ext-filter').onclick = () => { $('#ext-fpanel').hidden = !$('#ext-fpanel').hidden; refreshFilterUi(); };
  $('#ext-reset').onclick = () => {
    X.fq = ''; q.value = '';
    X.fp = { smin: null, smax: null, dfrom: '', dto: '' };
    $('#ext-f-smin').value = ''; $('#ext-f-smax').value = '';
    $('#ext-f-dfrom').value = ''; $('#ext-f-dto').value = '';
    X.kind = '';
    for (const x of $('#ext-kind').children) x.classList.toggle('on', !x.dataset.v);
    refreshSelect($('#ext-f-unit')); refreshDate($('#ext-f-dfrom')); refreshDate($('#ext-f-dto'));
    refreshFilterUi();
    rebuild();
  };
  document.addEventListener('keydown', (e) => {
    if (e.ctrlKey && e.key.toLowerCase() === 'f' && !$('#ext').hidden) { e.preventDefault(); q.focus(); q.select(); }
  });

  listen('external://batch-items', (e) => {
    const p = e.payload;
    if (!X.dev || p.scan_id !== X.scanId) return;
    for (const it of p.items) {
      it.id = it.source_id;
      it.thumb_path = null;
      X.items.push(it);
      X.byId.set(it.id, it);
    }
    updateInfo();
    scheduleRebuild();
  });
  listen('external://scan-paused', (e) => {
    const p = e.payload;
    if (!X.dev || p.device_id !== X.dev.id) return;
    X.paused = !!p.paused;
    updateInfo();
  });
  listen('external://scan-done', (e) => {
    const p = e.payload;
    if (!X.dev || p.scan_id !== X.scanId) return;
    X.scanning = false;
    X.paused = false;
    if (p.error) X.setStatus('Pemindaian gagal: ' + p.error);
    clearTimeout(X.rb);
    X.rb = 0;
    rebuild();
    refreshBackedUp();
  });
  listen('backup://progress', (e) => {
    const p = e.payload;
    X.job = { ...(X.job || {}), ...p, id: p.job_id };
    renderJob();
    refreshBackedUpSoon();
  });
  listen('backup://state', (e) => {
    const p = e.payload;
    X.job = { ...(X.job || {}), ...p, id: p.job_id };
    renderJob();
    if (p.status === 'completed') X.setStatus(`Backup selesai: ${p.done_files}/${p.total_files} file`);
    refreshBackedUp();
  });

  renderDevices();
  renderEmpty();
  refreshFilterUi();
  refreshJob().then(pollResume); // app dibuka lagi: lanjutkan job tertunda bila perangkatnya tersambung
  setInterval(() => { pollResume(); pollDevices(); }, 5000); // job tertunda: tunggu kabel dicolok lagi; job berjalan: deteksi perangkat baru
}

export function onShow() {
  if (X.sub === 'explorer') explorer.layout();
  else grid.layout();
  refreshJob();
  refreshDevices();
}

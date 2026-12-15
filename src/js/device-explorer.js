// Sub-tab Explorer: iOS App File Sharing (gaya iTunes) / penyimpanan USB / MTP.
// Tidak pernah menyentuh pemindaian media: scan tetap berjalan di backend saat tab ini aktif.
import { VirtualGrid } from './virtual-grid.js';

const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { open: openDialog } = window.__TAURI__.dialog;

const fmtSize = (b) => (b > 1073741824 ? (b / 1073741824).toFixed(2) + ' GB' : b > 1048576 ? (b / 1048576).toFixed(1) + ' MB' : b > 0 ? Math.max(1, Math.round(b / 1024)) + ' KB' : '');
const fmtDate = (t) => (t ? new Date(t * 1000).toLocaleString('id-ID', { dateStyle: 'medium', timeStyle: 'short' }) : '');
const IC_DIR = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 012-2h4l2 2h8a2 2 0 012 2v8a2 2 0 01-2 2H5a2 2 0 01-2-2z"/></svg>';
const IC_FILE = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6 3h8l5 5v13H6z"/><path d="M14 3v5h5"/></svg>';
const IC_APP = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="4" width="16" height="16" rx="5"/></svg>';

const IMG = ['jpg', 'jpeg', 'png', 'webp', 'gif'];
const VID = ['mp4', 'mov', 'mkv', 'webm', 'avi', 'heic'];
const extOf = (n) => { const i = n.lastIndexOf('.'); return i < 0 ? '' : n.slice(i + 1).toLowerCase(); };
const joinPath = (base, name) => (base.includes('\\') ? base.replace(/[\\/]+$/, '') + '\\' + name : base.replace(/\/+$/, '') + '/' + name);
const kindOf = (d) => (d ? d.kind : '');

// Dialog sederhana (pengganti prompt/confirm yang tidak andal di WebView).
function dialog({ title, text, input, ok = 'OK', danger = false }) {
  return new Promise((resolve) => {
    const ov = document.createElement('div');
    ov.className = 'overlay';
    const dlg = document.createElement('div');
    dlg.className = 'dlg';
    const h = document.createElement('h3');
    h.textContent = title;
    dlg.appendChild(h);
    if (text) {
      const p = document.createElement('p');
      p.textContent = text;
      dlg.appendChild(p);
    }
    let inp = null;
    if (input != null) {
      inp = document.createElement('input');
      inp.type = 'text';
      inp.value = input;
      inp.spellcheck = false;
      dlg.appendChild(inp);
    }
    const btns = document.createElement('div');
    btns.className = 'btns';
    const no = document.createElement('button');
    no.textContent = 'Batal';
    const yes = document.createElement('button');
    yes.textContent = ok;
    yes.className = danger ? 'danger' : 'primary';
    btns.append(no, yes);
    dlg.appendChild(btns);
    ov.appendChild(dlg);
    document.body.appendChild(ov);
    const done = (v) => { ov.remove(); document.removeEventListener('keydown', key, true); resolve(v); };
    const key = (e) => {
      if (e.key === 'Escape') { e.stopPropagation(); done(null); }
      else if (e.key === 'Enter') { e.stopPropagation(); yes.click(); }
    };
    document.addEventListener('keydown', key, true);
    no.onclick = () => done(null);
    yes.onclick = () => done(inp ? inp.value.trim() || null : true);
    ov.onpointerdown = (e) => e.target === ov && done(null);
    (inp || yes).focus();
    if (inp) inp.select();
  });
}

export function createExplorer(root, { setStatus = () => {} } = {}) {
  const E = {
    dev: null, roots: [], root: null, crumbs: [], entries: [], sel: new Set(), anchor: -1,
    loaded: false, seq: 0, busy: false, idx: new Map(), hideT: 0,
    selMode: false, view: 'grid', thumbs: new Map(), tried: new Set(), q: [], tb: 0, opening: false,
  };

  try { const sv = localStorage.getItem('xe-view'); if (sv === 'list' || sv === 'grid') E.view = sv; } catch { /* abaikan */ }
  root.className = 'xpane xe-pane';
  root.innerHTML = `
    <div class="xe-side xbar">
      <div class="xe-side-t" id="xe-side-t">Aplikasi</div>
      <div id="xe-roots" class="xe-roots"></div>
    </div>
    <div class="xe-main">
      <div class="xbar xe-bar">
        <nav id="xe-crumbs" class="xe-crumbs"></nav>
        <span class="xgrow"></span>
        <div id="xe-view" class="seg" role="group"><button data-v="grid">Grid</button><button data-v="list">List</button></div>
        <button id="xe-mode" title="Nyalakan untuk memilih beberapa file (klik = pilih). Dimatikan: klik folder = masuk, klik file = buka.">Mode Seleksi</button>
        <button id="xe-all">Pilih Semua</button>
        <button id="xe-none" class="ghost">Batal Pilih</button>
        <button id="xe-add" class="primary">+ Tambah File dari PC…</button>
        <button id="xe-save">Simpan ke PC…</button>
        <button id="xe-mkdir">Folder Baru</button>
        <button id="xe-del" class="danger">Hapus</button>
        <button id="xe-refresh" class="ghost">Refresh</button>
      </div>
      <div id="xe-prog" class="xbar xe-prog" hidden>
        <div class="xj-main"><b id="xe-prog-t"></b><div class="xp-bar"><i id="xe-prog-fill"></i></div><div class="xmuted" id="xe-prog-l"></div></div>
        <button id="xe-prog-cancel" class="danger">Batal</button>
      </div>
      <div class="xwrap xe-wrap"><div id="xe-list" class="view xe-list"></div><div id="xe-empty" class="xempty"></div><div id="xe-drop" class="xe-drop" hidden>Lepas file di sini untuk mengunggah</div></div>
    </div>`;
  const $ = (s) => root.querySelector(s);

  const grid = new VirtualGrid({
    viewport: $('#xe-list'),
    fetchPage: (o, n) => Promise.resolve(E.entries.slice(o, o + n)),
    renderCell,
    list: E.view === 'list',
    rowHeight: 40,
    minCell: 130,
    gap: 8,
    onVisible: (ids) => { if (E.view === 'grid') { E.q = ids.filter((id) => !E.tried.has(id)); pump(); } },
  });

  const canWrite = () => kindOf(E.dev) !== 'mtp';
  const curPath = () => (E.crumbs.length ? E.crumbs[E.crumbs.length - 1].path : '');
  const selItems = () => E.entries.filter((e) => E.sel.has(e.path));

  const thumbOk = (it) => !!it.thumb_path && it.thumb_path !== '-';
  const thumbable = (it) => {
    if (it.is_dir) return false;
    const x = extOf(it.name);
    return IMG.includes(x) || (kindOf(E.dev) === 'mtp' && VID.includes(x));
  };

  function renderCell(el, it) {
    const on = !!it && E.sel.has(it.path);
    const gv = E.view === 'grid';
    const key = it ? `${it.path}|${on ? 1 : 0}|${E.selMode ? 1 : 0}|${gv ? 'g' : 'l'}|${thumbOk(it) ? it.thumb_path : ''}` : 'ph';
    if (el._key === key) return;
    el._key = key;
    el._item = it;
    el.textContent = '';
    if (!it) { el.className = 'vcell xe-row ph'; return; }
    if (gv) {
      el.className = 'vcell xe-cell' + (on ? ' picked' : '') + (it.is_dir ? ' dir' : '');
      if (thumbOk(it)) {
        const img = new Image();
        img.draggable = false;
        img.decoding = 'async';
        img.src = convertFileSrc(it.thumb_path);
        el.appendChild(img);
      } else {
        const ic = document.createElement('span');
        ic.className = 'xe-bigico';
        ic.innerHTML = it.is_dir ? IC_DIR : IC_FILE;
        el.appendChild(ic);
      }
      const nm = document.createElement('span');
      nm.className = 'xe-cname';
      nm.textContent = it.name;
      el.title = it.name + (it.is_dir ? '' : '\n' + fmtSize(it.size));
      el.appendChild(nm);
      if (E.selMode) {
        const c = document.createElement('span');
        c.className = 'xe-chk';
        el.appendChild(c);
      }
      return;
    }
    el.className = 'vcell xe-row' + (on ? ' picked' : '') + (it.is_dir ? ' dir' : '');
    if (E.selMode) {
      const chk = document.createElement('span');
      chk.className = 'xe-chk';
      el.appendChild(chk);
    }
    const ic = document.createElement('span');
    ic.className = 'xe-ico';
    ic.innerHTML = it.is_dir ? IC_DIR : IC_FILE;
    const nm = document.createElement('span');
    nm.className = 'xe-name';
    nm.textContent = it.name;
    nm.title = it.name;
    const sz = document.createElement('span');
    sz.className = 'xe-size';
    sz.textContent = it.is_dir ? '' : fmtSize(it.size);
    const dt = document.createElement('span');
    dt.className = 'xe-date';
    dt.textContent = fmtDate(it.modified_at);
    el.append(ic, nm, sz, dt);
  }

  // ---- antrean thumbnail (hanya tampilan Grid)
  function pump() {
    const lim = kindOf(E.dev) === 'ios' ? 2 : 3;
    while (E.tb < lim && E.q.length && E.dev && E.root) {
      const id = E.q.shift();
      if (E.tried.has(id)) continue;
      const i = E.idx.get(id);
      const it = i === undefined ? null : E.entries[i];
      if (!it || it.thumb_path !== null) continue;
      E.tried.add(id);
      E.tb++;
      const seq = E.seq;
      const ck = `${E.root.id}|${it.path}|${it.size}`;
      invoke('explorer_thumb', { deviceId: E.dev.id, rootId: E.root.id, path: it.path, size: it.size })
        .then((p) => {
          if (seq !== E.seq) return;
          const v = p || '-';
          E.thumbs.set(ck, v);
          grid.patchItem(id, { thumb_path: v });
        })
        .catch((e) => {
          if (seq !== E.seq) return;
          E.thumbs.set(ck, '-');
          grid.patchItem(id, { thumb_path: '-' });
          if (!E.thumbErr) { E.thumbErr = true; setStatus('Thumbnail gagal: ' + e); }
        })
        .finally(() => { E.tb--; pump(); });
    }
  }

  function setMode(on) {
    E.selMode = on;
    $('#xe-mode').classList.toggle('on', on);
    grid.render();
    refreshButtons();
  }

  function setView(v) {
    E.view = v;
    try { localStorage.setItem('xe-view', v); } catch { /* abaikan */ }
    $('#xe-list').classList.toggle('grid', v === 'grid');
    for (const b of $('#xe-view').children) b.classList.toggle('on', b.dataset.v === v);
    grid.list = v === 'list';
    grid._lastIds = '';
    E.q = [];
    grid.layout();
    rebuildList();
  }

  function refreshButtons() {
    const w = canWrite();
    const ready = !!E.root && !E.busy;
    $('#xe-add').disabled = !ready || !w;
    $('#xe-mkdir').disabled = !ready || !w;
    $('#xe-save').disabled = !ready || !E.sel.size;
    $('#xe-del').disabled = !ready || !w || !E.sel.size;
    $('#xe-refresh').disabled = !E.root;
    $('#xe-all').disabled = !E.root || !E.entries.length;
    $('#xe-none').disabled = !E.sel.size;
    const tip = w ? '' : 'Perangkat MTP hanya mendukung baca';
    for (const id of ['#xe-add', '#xe-mkdir', '#xe-del']) $(id).title = tip;
  }

  function setEmpty(t) {
    const e = $('#xe-empty');
    e.textContent = t || '';
    e.hidden = !t;
  }

  function rebuildList() {
    E.idx = new Map();
    E.entries.forEach((e, i) => E.idx.set(e.path, i));
    grid.reset(E.entries.length, []);
    for (let o = 0; o < E.entries.length; o += grid.pageSize) grid.seed(o, E.entries.slice(o, o + grid.pageSize));
    setEmpty(E.entries.length ? '' : E.root ? 'Folder ini kosong' : '');
    refreshButtons();
  }

  function renderCrumbs() {
    const n = $('#xe-crumbs');
    n.textContent = '';
    E.crumbs.forEach((c, i) => {
      if (i) {
        const sep = document.createElement('span');
        sep.className = 'xe-sep';
        sep.textContent = '›';
        n.appendChild(sep);
      }
      const b = document.createElement('button');
      b.className = 'xe-crumb' + (i === E.crumbs.length - 1 ? ' on' : '');
      b.textContent = c.name;
      b.onclick = () => { E.crumbs = E.crumbs.slice(0, i + 1); load(); };
      n.appendChild(b);
    });
  }

  async function load() {
    if (!E.dev || !E.root) return;
    const seq = ++E.seq;
    E.sel.clear();
    E.anchor = -1;
    renderCrumbs();
    setEmpty('Memuat…');
    try {
      const list = await invoke('explorer_list_dir', { deviceId: E.dev.id, rootId: E.root.id, path: curPath() });
      if (seq !== E.seq) return;
      E.tried = new Set();
      E.q = [];
      for (const it of list) {
        it.id = it.path;
        const c = E.thumbs.get(`${E.root.id}|${it.path}|${it.size}`);
        it.thumb_path = c !== undefined ? c : thumbable(it) ? null : '-';
      }
      E.entries = list;
      rebuildList();
    } catch (e) {
      if (seq !== E.seq) return;
      E.entries = [];
      rebuildList();
      setEmpty('Gagal membaca folder: ' + e);
    }
  }

  function openRoot(r) {
    E.root = r;
    const start = kindOf(E.dev) === 'ios' ? '/' : r.id;
    E.crumbs = [{ name: r.name, path: start }];
    renderRoots();
    load();
  }

  function renderRoots() {
    const box = $('#xe-roots');
    box.textContent = '';
    for (const r of E.roots) {
      const b = document.createElement('button');
      b.className = 'xe-root' + (E.root && E.root.id === r.id ? ' on' : '');
      const ic = document.createElement('span');
      ic.className = 'xe-root-ic';
      if (r.icon) {
        const img = new Image();
        img.src = r.icon;
        img.draggable = false;
        ic.appendChild(img);
      } else ic.innerHTML = IC_APP;
      const t = document.createElement('span');
      t.className = 'xe-root-t';
      t.textContent = r.name;
      t.title = r.name;
      b.append(ic, t);
      b.onclick = () => openRoot(r);
      box.appendChild(b);
    }
  }

  async function loadRoots() {
    if (!E.dev) return;
    const dev = E.dev;
    E.loaded = true;
    $('#xe-side-t').textContent = dev.kind === 'ios' ? 'Aplikasi (File Sharing)' : 'Penyimpanan';
    setEmpty('Membaca perangkat…');
    try {
      const roots = await invoke('explorer_list_roots', { deviceId: dev.id });
      if (E.dev !== dev) return;
      E.roots = roots;
      renderRoots();
      if (!roots.length) {
        setEmpty(dev.kind === 'ios'
          ? 'Tidak ada aplikasi yang mengaktifkan File Sharing, atau layanan Apple (iTunes / Apple Devices) belum terdeteksi.'
          : 'Tidak ada penyimpanan yang bisa dijelajahi. Pastikan layar HP terbuka dan mode Transfer File aktif.');
      } else openRoot(roots[0]);
    } catch (e) {
      if (E.dev !== dev) return;
      E.loaded = false; // coba lagi saat tab dibuka berikutnya
      setEmpty(String(e));
    }
    refreshButtons();
  }

  // ---------------------------------------------------------------- seleksi
  function selectAt(i, e) {
    const it = E.entries[i];
    if (!it) return;
    if (e.shiftKey && E.anchor >= 0) {
      const [a, b] = [Math.min(E.anchor, i), Math.max(E.anchor, i)];
      if (!e.ctrlKey) E.sel.clear();
      for (let k = a; k <= b; k++) E.sel.add(E.entries[k].path);
    } else if (e.ctrlKey || e.metaKey) {
      if (E.sel.has(it.path)) E.sel.delete(it.path);
      else E.sel.add(it.path);
      E.anchor = i;
    } else {
      E.sel.clear();
      E.sel.add(it.path);
      E.anchor = i;
    }
    grid.render();
    refreshButtons();
  }

  const enter = (it) => { E.crumbs.push({ name: it.name, path: it.path }); load(); };

  async function openFile(it) {
    if (E.opening || !E.dev || !E.root) return;
    E.opening = true;
    setStatus(`Membuka ${it.name}…`);
    try {
      await invoke('explorer_open_file', { deviceId: E.dev.id, rootId: E.root.id, path: it.path, name: it.name });
      setStatus('Dibuka: ' + it.name);
    } catch (e) {
      setStatus('Gagal membuka: ' + e);
    }
    E.opening = false;
  }

  $('#xe-list').addEventListener('click', (e) => {
    const c = e.target.closest('.vcell');
    if (!c || !c._item) return;
    const it = c._item;
    const i = E.idx.get(it.path);
    if (i === undefined) return;
    if (!E.selMode) return it.is_dir ? enter(it) : openFile(it);
    if (e.shiftKey && E.anchor >= 0) selectAt(i, e);
    else selectAt(i, { ctrlKey: true }); // mode seleksi: klik = pilih / batal pilih
  });
  $('#xe-list').addEventListener('dblclick', (e) => {
    const c = e.target.closest('.vcell');
    const it = c && c._item;
    if (E.selMode && it && it.is_dir) enter(it);
  });
  $('#xe-mode').onclick = () => setMode(!E.selMode);
  $('#xe-all').onclick = () => { setMode(true); E.entries.forEach((x) => E.sel.add(x.path)); grid.render(); refreshButtons(); };
  $('#xe-none').onclick = () => { E.sel.clear(); grid.render(); refreshButtons(); };
  $('#xe-view').onclick = (e) => { const b = e.target.closest('button'); if (b && b.dataset.v !== E.view) setView(b.dataset.v); };

  document.addEventListener('keydown', (e) => {
    if (root.offsetParent === null || !E.root || document.querySelector('.overlay:not([hidden])')) return;
    if (e.target && /^(INPUT|TEXTAREA)$/.test(e.target.tagName)) return;
    if (e.ctrlKey && e.key.toLowerCase() === 'a') {
      e.preventDefault();
      $('#xe-all').click();
    } else if (e.key === 'Backspace' && E.crumbs.length > 1) {
      E.crumbs.pop();
      load();
    } else if (e.key === 'Delete' && E.sel.size) $('#xe-del').click();
  });

  // ---------------------------------------------------------------- transfer
  function setBusy(b) {
    E.busy = b;
    refreshButtons();
  }

  const prog = (p) => {
    if (!E.dev || p.device_id !== E.dev.id) return;
    const box = $('#xe-prog');
    clearTimeout(E.hideT);
    box.hidden = false;
    const up = p.op === 'import';
    $('#xe-prog-t').textContent = (up ? 'Mengunggah ke perangkat' : 'Menyimpan ke PC') + (p.finished ? ' — selesai' : '…');
    $('#xe-prog-fill').style.transform = `scaleX(${p.total_bytes ? Math.min(1, p.done_bytes / p.total_bytes) : p.finished ? 1 : 0})`;
    $('#xe-prog-l').textContent = `${p.file || ''} · ${p.done_files}/${p.total_files} file · ${fmtSize(p.done_bytes) || '0 KB'} / ${fmtSize(p.total_bytes) || '0 KB'}${p.error ? ' · ' + p.error : ''}`;
    $('#xe-prog-cancel').hidden = p.finished;
    if (p.finished) E.hideT = setTimeout(() => { box.hidden = true; }, 3500);
  };
  listen('explorer://transfer-progress', (e) => prog(e.payload));
  $('#xe-prog-cancel').onclick = () => invoke('explorer_cancel_transfer').catch(() => {});

  const summarize = (r, verb) => {
    const parts = [`${r.files} file ${verb}`];
    if (r.skipped) parts.push(`${r.skipped} dilewati (sudah ada)`);
    if (r.errors) parts.push(`${r.errors} gagal${r.last_error ? ': ' + r.last_error : ''}`);
    if (r.cancelled) parts.push('dibatalkan');
    setStatus(parts.join(' · '));
  };

  async function upload(paths) {
    if (!E.dev || !E.root || !paths || !paths.length || E.busy || !canWrite()) return;
    setBusy(true);
    try {
      const r = await invoke('explorer_import_from_pc', { deviceId: E.dev.id, rootId: E.root.id, localPaths: paths, remoteDir: curPath() });
      summarize(r, 'diunggah');
    } catch (e) {
      setStatus('Gagal mengunggah: ' + e);
    }
    setBusy(false);
    load();
  }

  $('#xe-add').onclick = async () => {
    const p = await openDialog({ multiple: true, directory: false, title: 'Pilih file untuk ditambahkan ke perangkat' });
    if (p) upload(Array.isArray(p) ? p : [p]);
  };

  $('#xe-save').onclick = async () => {
    const items = selItems();
    if (!items.length || E.busy) return;
    const d = await openDialog({ directory: true, multiple: false, title: 'Simpan ke folder di PC' });
    const dest = Array.isArray(d) ? d[0] : d;
    if (!dest) return;
    setBusy(true);
    try {
      const r = await invoke('explorer_export_to_pc', {
        deviceId: E.dev.id, rootId: E.root.id, destDir: dest,
        items: items.map((x) => ({ path: x.path, name: x.name, is_dir: x.is_dir, size: x.size })),
      });
      summarize(r, 'disimpan');
    } catch (e) {
      setStatus('Gagal menyimpan: ' + e);
    }
    setBusy(false);
  };

  $('#xe-mkdir').onclick = async () => {
    if (!canWrite() || !E.root) return;
    const name = await dialog({ title: 'Folder baru', input: 'Folder Baru', ok: 'Buat' });
    if (!name || /[\\/:*?"<>|]/.test(name)) { if (name) setStatus('Nama folder tidak valid'); return; }
    try {
      await invoke('explorer_mkdir', { deviceId: E.dev.id, rootId: E.root.id, path: joinPath(curPath(), name) });
    } catch (e) {
      setStatus('Gagal membuat folder: ' + e);
    }
    load();
  };

  $('#xe-del').onclick = async () => {
    const items = selItems();
    if (!items.length || !canWrite()) return;
    const ok = await dialog({
      title: 'Hapus dari perangkat?',
      text: items.length === 1 ? `"${items[0].name}" akan dihapus permanen dari perangkat.` : `${items.length} item akan dihapus permanen dari perangkat.`,
      ok: 'Hapus', danger: true,
    });
    if (!ok) return;
    try {
      await invoke('explorer_delete', { deviceId: E.dev.id, rootId: E.root.id, paths: items.map((x) => x.path) });
      setStatus(`${items.length} item dihapus`);
    } catch (e) {
      setStatus('Gagal menghapus: ' + e);
    }
    load();
  };

  $('#xe-refresh').onclick = load;

  // ---------------------------------------------------------------- drag & drop dari Windows Explorer
  try {
    const wv = window.__TAURI__.webview && window.__TAURI__.webview.getCurrentWebview();
    if (wv && wv.onDragDropEvent) {
      wv.onDragDropEvent((ev) => {
        const p = ev.payload;
        const active = root.offsetParent !== null && !!E.root && canWrite();
        const drop = $('#xe-drop');
        if (!active) { drop.hidden = true; return; }
        if (p.type === 'enter' || p.type === 'over') drop.hidden = false;
        else if (p.type === 'leave') drop.hidden = true;
        else if (p.type === 'drop') { drop.hidden = true; upload(p.paths); }
      });
    }
  } catch { /* drag-drop tidak tersedia */ }

  $('#xe-list').classList.toggle('grid', E.view === 'grid');
  for (const b of $('#xe-view').children) b.classList.toggle('on', b.dataset.v === E.view);
  refreshButtons();

  // ---------------------------------------------------------------- API
  return {
    /** Dipanggil saat perangkat aktif berganti (null = tidak ada). */
    setDevice(d) {
      if (E.dev === d || (d && E.dev && E.dev.id === d.id)) return;
      E.dev = d;
      E.roots = []; E.root = null; E.crumbs = []; E.entries = []; E.sel.clear();
      E.loaded = false; E.seq++;
      E.thumbs = new Map(); E.tried = new Set(); E.q = [];
      $('#xe-prog').hidden = true;
      $('#xe-roots').textContent = '';
      renderCrumbs();
      rebuildList();
      setEmpty('');
    },
    /** Sub-tab Explorer dibuka: muat root bila belum. */
    show() {
      grid.layout();
      if (E.dev && !E.loaded) loadRoots();
    },
    layout() { grid.layout(); },
  };
}

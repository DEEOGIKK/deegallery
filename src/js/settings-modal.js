// Modal Pengaturan. Tab pertama: Backup. Tab lain mudah ditambah lewat array TABS.
const { invoke } = window.__TAURI__.core;
const { open: openDialog } = window.__TAURI__.dialog;
const $ = (s) => document.querySelector(s);

const st = { split: '1', auto: '1', parent: '', last: '' };
let root = null;

const save = () =>
  invoke('set_state', {
    entries: { backup_split_folders: st.split, backup_auto_index: st.auto, backup_default_parent: st.parent, backup_last_dir: st.last },
  }).catch(() => {});

/** Dipakai tab External Import: folder parent default & folder backup terakhir. */
export const getBackupPrefs = () => ({ parent: st.parent, last: st.last });
export function setLastBackupDir(p) {
  st.last = p || '';
  if (root) sync();
  save();
}

const TABS = [
  {
    id: 'backup',
    label: 'Backup',
    html: `
      <label class="t">Struktur folder tujuan</label>
      <div id="set-split" class="seg" role="group">
        <button data-v="1">Pecah per Bulan &amp; 7 Hari</button>
        <button data-v="0">Tanpa Pecah (Flat)</button>
      </div>
      <div id="set-preview" class="set-code"></div>
      <p class="set-info">Folder bulan &amp; 7 hari mengikuti <b>tanggal media</b> (EXIF / tanggal di nama file / tanggal file di perangkat), bukan tanggal backup.</p>
      <label class="t">Folder parent default backup</label>
      <div class="set-path"><span id="set-parent" class="set-code"></span><button id="set-parent-pick">Pilih…</button><button id="set-parent-clear" class="ghost">Hapus</button></div>
      <label class="t">Folder backup terakhir</label>
      <div class="set-path"><span id="set-last" class="set-code"></span><button id="set-last-clear" class="ghost">Hapus</button></div>
      <p class="set-info">Tujuan backup tetap ditanya setiap kali. Folder parent dan folder terakhir muncul sebagai pilihan cepat di dialog tujuan.</p>
      <label class="chk"><input id="set-auto" type="checkbox" />
        <span>Otomatis tambahkan &amp; pindai folder tujuan ke Galeri setelah backup selesai.</span></label>
      <p class="set-info"><b>Anti-double:</b> file yang sudah ada di folder tujuan (nama dan ukuran sama) otomatis dilewati saat
        mem-backup ulang ke folder yang sama, jadi aman diulang setelah kabel terputus atau backup berulang.</p>`,
  },
];

function sync() {
  for (const b of root.querySelectorAll('#set-split button')) b.classList.toggle('on', b.dataset.v === st.split);
  $('#set-auto').checked = st.auto !== '0';
  $('#set-preview').textContent =
    st.split === '0' ? 'Folder Tujuan / IMG_001.jpg' : 'Folder Tujuan / 2025-03 / 15-21 / IMG_001.jpg  (foto bertanggal 17 Mar 2025)';
  $('#set-parent').textContent = st.parent || '(belum diatur)';
  $('#set-last').textContent = st.last || '(belum ada)';
  $('#set-parent-clear').hidden = !st.parent;
  $('#set-last-clear').hidden = !st.last;
}

export function initSettings(state = {}) {
  st.split = state.backup_split_folders === '0' ? '0' : '1';
  st.auto = state.backup_auto_index === '0' ? '0' : '1';
  st.parent = state.backup_default_parent || '';
  st.last = state.backup_last_dir || '';
  if (root) return sync();

  root = document.createElement('div');
  root.id = 'set-modal';
  root.className = 'overlay';
  root.hidden = true;
  root.innerHTML = `
    <div class="dlg dlg-wide">
      <h3>Pengaturan</h3>
      <div class="set-body">
        <nav class="set-nav">${TABS.map((t, i) => `<button data-t="${t.id}" class="${i ? '' : 'on'}">${t.label}</button>`).join('')}</nav>
        <div class="set-pane">${TABS[0].html}</div>
      </div>
      <div class="btns"><button id="set-close" class="primary">Selesai</button></div>
    </div>`;
  document.body.appendChild(root);

  root.querySelector('#set-split').onclick = (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    st.split = b.dataset.v;
    sync();
    save();
  };
  root.querySelector('#set-auto').onchange = (e) => {
    st.auto = e.target.checked ? '1' : '0';
    save();
  };
  root.querySelector('#set-parent-pick').onclick = async () => {
    const d = await openDialog({ directory: true, multiple: false, title: 'Pilih folder parent default backup', defaultPath: st.parent || st.last || undefined });
    if (d) { st.parent = Array.isArray(d) ? d[0] : d; sync(); save(); }
  };
  root.querySelector('#set-parent-clear').onclick = () => { st.parent = ''; sync(); save(); };
  root.querySelector('#set-last-clear').onclick = () => { st.last = ''; sync(); save(); };
  root.querySelector('#set-close').onclick = closeSettings;
  root.addEventListener('pointerdown', (e) => e.target === root && closeSettings());
  document.addEventListener('keydown', (e) => e.key === 'Escape' && !root.hidden && closeSettings());
  sync();
}

export function openSettings() {
  if (!root) initSettings();
  sync();
  root.hidden = false;
}
export function closeSettings() {
  if (root) root.hidden = true;
}

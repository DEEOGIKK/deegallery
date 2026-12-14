import { F, emptyPanel, effective, hasFilter, panelCount } from './filters.js';
import { enhanceSelect, refreshSelect, enhanceDate, refreshDate } from './ui-controls.js';

const $ = (s) => document.querySelector(s);
const MB = 1048576;
const GB = 1073741824;
const SELECTS = ['#f-size-unit', '#f-dur-unit', '#f-ratio-tol'];

let tab = 'gallery';
let onChange = () => {};
let timer = 0;

const toNum = (el, mul) => {
  const v = parseFloat(el.value);
  return Number.isFinite(v) && v >= 0 ? Math.round(v * mul) : null;
};
const fmt = (v, unit) => (v == null ? '' : String(+(v / unit).toFixed(2)));

function fire() {
  clearTimeout(timer);
  const t = tab;
  timer = setTimeout(() => {
    refreshBadge();
    onChange(t);
  }, 250);
}

function readPanel() {
  const p = F[tab].panel;
  const su = +$('#f-size-unit').value;
  const du = +$('#f-dur-unit').value;
  p.size_min = toNum($('#f-size-min'), su);
  p.size_max = toNum($('#f-size-max'), su);
  p.date_from = $('#f-date-from').value || null;
  p.date_to = $('#f-date-to').value || null;
  p.dur_min = toNum($('#f-dur-min'), du);
  p.dur_max = toNum($('#f-dur-max'), du);
  const rw = parseFloat($('#f-ratio-w').value);
  const rh = parseFloat($('#f-ratio-h').value);
  p.ratio_w = rw > 0 ? rw : null;
  p.ratio_h = rh > 0 ? rh : null;
  p.ratio_tol = +$('#f-ratio-tol').value || 2;
}

function markSegs() {
  const p = F[tab].panel;
  for (const [sel, val] of [['#seg-kind', p.kind], ['#seg-orient', p.orient]]) {
    for (const b of document.querySelectorAll(sel + ' button')) b.classList.toggle('on', (b.dataset.v || null) === (val ?? null));
  }
  for (const b of document.querySelectorAll('#seg-fav button')) b.classList.toggle('on', !!b.dataset.v === !!p.fav);
  $('#fg-dur').hidden = !(tab === 'audio' || p.kind === 'video'); // durasi: audio, atau galeri saat "Video" dipilih
  const fx = p.exts || [];
  for (const b of document.querySelectorAll('#seg-fmt button')) {
    b.classList.toggle('on', b.dataset.v ? fx.includes(b.dataset.v) : !fx.length);
  }
  const cur = p.ratio_w > 0 && p.ratio_h > 0 ? `${p.ratio_w}:${p.ratio_h}` : '';
  for (const b of document.querySelectorAll('#seg-ratio button')) b.classList.toggle('on', b.dataset.v === cur);
}

function refreshBadge() {
  const n = panelCount(tab);
  const b = $('#f-badge');
  b.hidden = !n;
  b.textContent = n;
  $('#btn-filter').classList.toggle('on', n > 0 || !$('#fpanel').hidden);
  $('#btn-reset').hidden = !hasFilter(effective(tab));
}

/** Isi ulang seluruh kontrol dari state tab (dipanggil saat ganti tab / restore sesi / reset). */
export function syncFilterUi(t) {
  tab = t;
  const f = F[t];
  const p = f.panel;
  const audio = t === 'audio';
  $('#q').value = f.q;
  $('#q').placeholder = audio
    ? 'Cari audio… (ext:mp3 dur:>3m size:<10mb date:2025)'
    : 'Cari nama… (type:video ratio:16:9 size:>50mb date:2025 orient:portrait)';
  $('#q-clear').hidden = !f.q;
  $('#seg-kind').hidden = audio;
  $('#fg-orient').hidden = audio;
  $('#fg-ratio').hidden = audio;
  $('#fg-tol').hidden = audio;
  $('#fg-fmt').hidden = !audio;
  $('#help-gallery').hidden = audio;
  $('#help-audio').hidden = !audio;

  const sv = [p.size_min, p.size_max].filter((v) => v != null && v > 0);
  const su = !sv.length ? +$('#f-size-unit').value : Math.min(...sv) >= GB ? GB : Math.min(...sv) >= MB ? MB : 1024;
  $('#f-size-unit').value = String(su);
  $('#f-size-min').value = fmt(p.size_min, su);
  $('#f-size-max').value = fmt(p.size_max, su);

  const dv = [p.dur_min, p.dur_max].filter((v) => v != null && v > 0);
  const du = !dv.length ? +$('#f-dur-unit').value : Math.min(...dv) >= 60 ? 60 : 1;
  $('#f-dur-unit').value = String(du);
  $('#f-dur-min').value = fmt(p.dur_min, du);
  $('#f-dur-max').value = fmt(p.dur_max, du);

  $('#f-date-from').value = p.date_from || '';
  $('#f-date-to').value = p.date_to || '';
  $('#f-ratio-w').value = p.ratio_w ?? '';
  $('#f-ratio-h').value = p.ratio_h ?? '';
  $('#f-ratio-tol').value = String(p.ratio_tol ?? 2);

  for (const id of SELECTS) refreshSelect($(id));
  refreshDate($('#f-date-from'));
  refreshDate($('#f-date-to'));
  markSegs();
  refreshBadge();
}

/** Jumlah hasil + pesan kosong. Dipanggil setiap timeline selesai dimuat. */
export function updateFilterMeta(t, total) {
  if (t !== tab) return;
  $('#result-count').textContent = total.toLocaleString('id-ID') + ' item';
  const em = $('#empty');
  em.hidden = total > 0;
  em.textContent = hasFilter(effective(t))
    ? 'Tidak ada media yang cocok dengan filter'
    : 'Belum ada media — tambahkan folder lewat sidebar';
  refreshBadge();
}

export function initFilterUI(cb) {
  onChange = cb;
  const q = $('#q');
  const panel = $('#fpanel');

  // kontrol kustom (dropdown + date picker); elemen aslinya tetap jadi sumber nilai
  for (const id of SELECTS) enhanceSelect($(id));
  enhanceDate($('#f-date-from'), { placeholder: 'Dari', max: () => F[tab].panel.date_to || '' });
  enhanceDate($('#f-date-to'), { placeholder: 'Sampai', align: 'right', min: () => F[tab].panel.date_from || '' });

  q.addEventListener('input', () => {
    F[tab].q = q.value;
    $('#q-clear').hidden = !q.value;
    fire();
  });
  $('#q-clear').onclick = () => {
    q.value = '';
    F[tab].q = '';
    $('#q-clear').hidden = true;
    fire();
    q.focus();
  };
  q.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    if (q.value) { q.value = ''; q.dispatchEvent(new Event('input')); } else q.blur();
  });

  const inputs = [
    '#f-size-min', '#f-size-max', '#f-size-unit', '#f-date-from', '#f-date-to',
    '#f-dur-min', '#f-dur-max', '#f-dur-unit', '#f-ratio-w', '#f-ratio-h', '#f-ratio-tol',
  ];
  for (const id of inputs) {
    const on = () => { readPanel(); markSegs(); fire(); };
    $(id).addEventListener('input', on);
    $(id).addEventListener('change', on);
  }

  $('#seg-fav').addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    F[tab].panel.fav = !!b.dataset.v;
    markSegs();
    fire();
  });

  for (const [sel, key] of [['#seg-kind', 'kind'], ['#seg-orient', 'orient']]) {
    $(sel).addEventListener('click', (e) => {
      const b = e.target.closest('button');
      if (!b) return;
      F[tab].panel[key] = b.dataset.v || null;
      markSegs();
      fire();
    });
  }

  // chip format audio: boleh pilih lebih dari satu; "Semua" = tanpa filter format
  $('#seg-fmt').addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    const p = F[tab].panel;
    const v = b.dataset.v;
    const cur = p.exts || [];
    p.exts = !v ? [] : cur.includes(v) ? cur.filter((x) => x !== v) : [...cur, v];
    markSegs();
    fire();
  });

  // chip rasio preset -> mengisi kolom W:H (bisa disesuaikan lagi secara manual)
  $('#seg-ratio').addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    const p = F[tab].panel;
    if (!b.dataset.v) {
      p.ratio_w = null;
      p.ratio_h = null;
    } else {
      const [w, hh] = b.dataset.v.split(':').map(Number);
      p.ratio_w = w;
      p.ratio_h = hh;
    }
    $('#f-ratio-w').value = p.ratio_w ?? '';
    $('#f-ratio-h').value = p.ratio_h ?? '';
    markSegs();
    fire();
  });

  // bantuan kolom cari: collapse/expand (ingat pilihan terakhir)
  const hb = $('#help-body');
  const ht = $('#help-toggle');
  const setHelp = (open) => {
    hb.hidden = !open;
    ht.setAttribute('aria-expanded', String(open));
    ht.classList.toggle('open', open);
    try { localStorage.setItem('help_open', open ? '1' : '0'); } catch { /* abaikan */ }
  };
  let savedOpen = false;
  try { savedOpen = localStorage.getItem('help_open') === '1'; } catch { /* abaikan */ }
  setHelp(savedOpen);
  ht.onclick = () => setHelp(hb.hidden);

  $('#btn-filter').onclick = (e) => {
    e.stopPropagation();
    panel.hidden = !panel.hidden;
    refreshBadge();
  };
  $('#f-close').onclick = () => { panel.hidden = true; refreshBadge(); };
  $('#btn-reset').onclick = () => {
    F[tab].panel = emptyPanel();
    F[tab].q = '';
    syncFilterUi(tab);
    fire();
  };

  // composedPath: elemen yang diklik bisa sudah lepas dari DOM (kalender di-render ulang), closest() jadi tidak andal
  document.addEventListener('click', (e) => {
    if (panel.hidden) return;
    const inside = e.composedPath().some((n) => n.id === 'fpanel' || n.id === 'btn-filter');
    if (!inside) { panel.hidden = true; refreshBadge(); }
  });
  document.addEventListener('keydown', (e) => {
    if (e.ctrlKey && e.key.toLowerCase() === 'f') { e.preventDefault(); q.focus(); q.select(); }
    if (e.key === 'Escape' && !panel.hidden) { panel.hidden = true; refreshBadge(); }
  });
}

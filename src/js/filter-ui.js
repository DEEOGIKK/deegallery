import { F, emptyPanel, effective, hasFilter, panelCount } from './filters.js';

const $ = (s) => document.querySelector(s);
const MB = 1048576;
const GB = 1073741824;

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
}

function markSegs() {
  const p = F[tab].panel;
  for (const [sel, val] of [['#seg-kind', p.kind], ['#seg-orient', p.orient]]) {
    for (const b of document.querySelectorAll(sel + ' button')) b.classList.toggle('on', (b.dataset.v || null) === (val ?? null));
  }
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
    : 'Cari nama… (type:video size:>50mb date:2025 orient:portrait)';
  $('#q-clear').hidden = !f.q;
  $('#seg-kind').hidden = audio;
  $('#fg-orient').hidden = audio;
  $('#fg-dur').hidden = !audio;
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

  for (const id of ['#f-size-min', '#f-size-max', '#f-size-unit', '#f-date-from', '#f-date-to', '#f-dur-min', '#f-dur-max', '#f-dur-unit']) {
    $(id).addEventListener('input', () => { readPanel(); fire(); });
    $(id).addEventListener('change', () => { readPanel(); fire(); });
  }

  for (const [sel, key] of [['#seg-kind', 'kind'], ['#seg-orient', 'orient']]) {
    $(sel).addEventListener('click', (e) => {
      const b = e.target.closest('button');
      if (!b) return;
      F[tab].panel[key] = b.dataset.v || null;
      markSegs();
      fire();
    });
  }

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

  document.addEventListener('click', (e) => {
    if (!panel.hidden && !e.target.closest('#fpanel, #btn-filter')) { panel.hidden = true; refreshBadge(); }
  });
  document.addEventListener('keydown', (e) => {
    if (e.ctrlKey && e.key.toLowerCase() === 'f') { e.preventDefault(); q.focus(); q.select(); }
    if (e.key === 'Escape' && !panel.hidden) { panel.hidden = true; refreshBadge(); }
  });
}

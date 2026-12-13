// Logika filter murni (tanpa DOM). Filter efektif = panel (UI) + query (kolom cari) digabung.
export const emptyPanel = () => ({
  kind: null, size_min: null, size_max: null, date_from: null, date_to: null, orient: null, dur_min: null, dur_max: null,
});
export const F = {
  gallery: { panel: emptyPanel(), q: '' },
  audio: { panel: emptyPanel(), q: '' },
};

const SIZE_U = { b: 1, k: 1024, kb: 1024, m: 1048576, mb: 1048576, g: 1073741824, gb: 1073741824 };
const DUR_U = { s: 1, sec: 1, dtk: 1, detik: 1, m: 60, min: 60, mnt: 60, menit: 60, h: 3600, jam: 3600 };

const mx = (a, b) => (a == null ? b : b == null ? a : Math.max(a, b));
const mn = (a, b) => (a == null ? b : b == null ? a : Math.min(a, b));
const smax = (a, b) => (a == null ? b : b == null ? a : a > b ? a : b);
const smin = (a, b) => (a == null ? b : b == null ? a : a < b ? a : b);

function num(s, units, def) {
  const m = /^(\d+(?:[.,]\d+)?)([a-z]*)$/.exec(s);
  if (!m) return null;
  const mul = units[m[2] || def];
  return mul ? Math.round(parseFloat(m[1].replace(',', '.')) * mul) : null;
}

// ">5mb" | "<=1gb" | "1mb-10mb" | "1mb..10mb" -> [min, max]
function range(v, units, def) {
  let m;
  if ((m = /^>=?(.+)$/.exec(v))) { const a = num(m[1], units, def); return a == null ? null : [a, null]; }
  if ((m = /^<=?(.+)$/.exec(v))) { const b = num(m[1], units, def); return b == null ? null : [null, b]; }
  if ((m = /^(.+?)(?:-|\.\.)(.+)$/.exec(v))) {
    const a = num(m[1], units, def);
    const b = num(m[2], units, def);
    return a == null || b == null ? null : [a, b];
  }
  return null;
}

function dpart(s, end) {
  const m = /^(\d{4})(?:-(\d{2})(?:-(\d{2}))?)?$/.exec(s);
  if (!m) return null;
  if (m[3]) return s;
  if (m[2]) return `${m[1]}-${m[2]}-${end ? '31' : '01'}`;
  return `${m[1]}-${end ? '12-31' : '01-01'}`;
}

// "2025" | "2025-08" | "2025-08-14" | ">2025-03" | "<2025-03" | "2025-01..2025-06"
function drange(v) {
  let m;
  if ((m = /^>=?(.+)$/.exec(v))) { const a = dpart(m[1], false); return a ? [a, null] : null; }
  if ((m = /^<=?(.+)$/.exec(v))) { const b = dpart(m[1], true); return b ? [null, b] : null; }
  if ((m = /^(.+?)\.\.(.+)$/.exec(v))) {
    const a = dpart(m[1], false);
    const b = dpart(m[2], true);
    return a && b ? [a, b] : null;
  }
  const a = dpart(v, false);
  return a ? [a, dpart(v, true)] : null;
}

const KIND = { photo: 'photo', foto: 'photo', gambar: 'photo', image: 'photo', img: 'photo', video: 'video', vid: 'video', film: 'video' };
const ORIENT = { landscape: 'landscape', lanskap: 'landscape', horizontal: 'landscape', portrait: 'portrait', potret: 'portrait', vertikal: 'portrait' };

function applyKey(r, k, v, raw) {
  let g;
  switch (k) {
    case 'type': case 'tipe': case 'jenis':
      if (!KIND[v]) return false;
      r.kind = KIND[v];
      return true;
    case 'ext': case 'format': case 'fmt': {
      const l = v.split(',').map((x) => x.replace(/^\./, '')).filter(Boolean);
      if (!l.length) return false;
      r.exts.push(...l);
      return true;
    }
    case 'size': case 'ukuran':
      if (!(g = range(v, SIZE_U, 'mb'))) return false;
      r.size_min = mx(r.size_min, g[0]);
      r.size_max = mn(r.size_max, g[1]);
      return true;
    case 'date': case 'tanggal': case 'tgl':
      if (!(g = drange(v))) return false;
      r.date_from = smax(r.date_from, g[0]);
      r.date_to = smin(r.date_to, g[1]);
      return true;
    case 'orient': case 'bentuk': case 'orientasi':
      if (!ORIENT[v]) return false;
      r.orient = ORIENT[v];
      return true;
    case 'dur': case 'durasi': case 'duration':
      if (!(g = range(v, DUR_U, 's'))) return false;
      r.dur_min = mx(r.dur_min, g[0]);
      r.dur_max = mn(r.dur_max, g[1]);
      return true;
    case 'name': case 'nama':
      r.text.push(raw);
      return true;
    default:
      return false;
  }
}

export function parseQuery(q) {
  const r = { kind: null, size_min: null, size_max: null, date_from: null, date_to: null, orient: null, dur_min: null, dur_max: null, exts: [], text: [] };
  const toks = q.match(/"[^"]*"|\S+/g) || [];
  for (const t of toks) {
    if (!t.startsWith('"')) {
      const m = /^([a-zA-Z]+):(.+)$/.exec(t);
      if (m && applyKey(r, m[1].toLowerCase(), m[2].toLowerCase(), m[2])) continue;
      if (/^\.[a-zA-Z0-9]{1,5}$/.test(t)) { r.exts.push(t.slice(1).toLowerCase()); continue; }
    }
    const s = t.replace(/^"+|"+$/g, '').trim();
    if (s) r.text.push(s);
  }
  return r;
}

/** Filter yang dikirim ke backend (panel ∩ query). */
export function effective(tab) {
  const { panel: p, q } = F[tab];
  const r = parseQuery(q);
  const audio = tab === 'audio';
  return {
    kind: audio ? null : r.kind ?? p.kind,
    size_min: mx(p.size_min, r.size_min),
    size_max: mn(p.size_max, r.size_max),
    date_from: smax(p.date_from, r.date_from),
    date_to: smin(p.date_to, r.date_to),
    orient: audio ? null : r.orient ?? p.orient,
    dur_min: mx(p.dur_min, r.dur_min),
    dur_max: mn(p.dur_max, r.dur_max),
    exts: r.exts,
    text: r.text,
  };
}

export const hasFilter = (e) =>
  !!(e.kind || e.orient || e.size_min != null || e.size_max != null || e.date_from || e.date_to || e.dur_min != null || e.dur_max != null || e.exts.length || e.text.length);

/** Jumlah grup filter aktif di popover (ukuran, tanggal, bentuk/durasi). */
export function panelCount(tab) {
  const p = F[tab].panel;
  return (
    (p.size_min != null || p.size_max != null ? 1 : 0) +
    (p.date_from || p.date_to ? 1 : 0) +
    (tab === 'audio' ? (p.dur_min != null || p.dur_max != null ? 1 : 0) : p.orient ? 1 : 0)
  );
}

export function dumpFilters() {
  const o = {};
  for (const t of ['gallery', 'audio']) {
    o['filter_' + t] = JSON.stringify(effective(t));
    o['ui_' + t] = JSON.stringify(F[t]);
  }
  return o;
}

export function restoreFilters(state) {
  for (const t of ['gallery', 'audio']) {
    try {
      const u = JSON.parse(state['ui_' + t] || 'null');
      if (u && typeof u.q === 'string') F[t] = { q: u.q, panel: { ...emptyPanel(), ...(u.panel || {}) } };
    } catch { /* abaikan state rusak */ }
  }
}

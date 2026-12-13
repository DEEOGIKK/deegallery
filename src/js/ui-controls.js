// Kontrol kustom (pengganti <select> dan <input type=date> bawaan WebView yang tidak bisa di-styling).
// Elemen asli tetap dipakai sebagai sumber nilai: .value + event 'change' tetap bekerja seperti biasa.

const MONTHS = ['Januari', 'Februari', 'Maret', 'April', 'Mei', 'Juni', 'Juli', 'Agustus', 'September', 'Oktober', 'November', 'Desember'];
const MON = ['Jan', 'Feb', 'Mar', 'Apr', 'Mei', 'Jun', 'Jul', 'Agu', 'Sep', 'Okt', 'Nov', 'Des'];
const DOW = ['Sen', 'Sel', 'Rab', 'Kam', 'Jum', 'Sab', 'Min']; // minggu dimulai Senin

const NS = 'http://www.w3.org/2000/svg';
const CHEV = 'M4 6l4 4 4-4';
const PREV = 'M10 3.5L5.5 8l4.5 4.5';
const NEXT = 'M6 3.5L10.5 8 6 12.5';
const CAL = 'M3.5 4h9a1 1 0 011 1v7.5a1 1 0 01-1 1h-9a1 1 0 01-1-1V5a1 1 0 011-1zM2.5 7h11M5.5 2.5v2.5M10.5 2.5v2.5';
const XX = 'M4 4l8 8M12 4l-8 8';

const h = (tag, cls, txt) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (txt != null) e.textContent = txt;
  return e;
};
const icon = (d, size = 14) => {
  const s = document.createElementNS(NS, 'svg');
  s.setAttribute('viewBox', '0 0 16 16');
  s.setAttribute('width', size);
  s.setAttribute('height', size);
  s.setAttribute('fill', 'none');
  s.setAttribute('stroke', 'currentColor');
  s.setAttribute('stroke-width', '1.7');
  s.setAttribute('stroke-linecap', 'round');
  s.setAttribute('stroke-linejoin', 'round');
  s.setAttribute('aria-hidden', 'true');
  s.classList.add('ico');
  const p = document.createElementNS(NS, 'path');
  p.setAttribute('d', d);
  s.appendChild(p);
  return s;
};

// ---------- registri popup: hanya satu terbuka; klik di luar menutup ----------
const widgets = new Set();
const closeOthers = (me) => { for (const w of widgets) if (w !== me) w.close(); };
document.addEventListener('pointerdown', (e) => {
  for (const w of widgets) if (!w.root.contains(e.target)) w.close();
}, true);

// =====================================================================
// Dropdown
// =====================================================================
export function enhanceSelect(sel) {
  if (sel._ddRefresh) return;
  const root = h('div', 'dd');
  const btn = h('button', 'dd-btn');
  btn.type = 'button';
  btn.setAttribute('aria-haspopup', 'listbox');
  btn.setAttribute('aria-expanded', 'false');
  const label = h('span', 'dd-label');
  btn.append(label, icon(CHEV));
  const list = h('div', 'dd-list');
  list.setAttribute('role', 'listbox');
  list.hidden = true;

  sel.parentNode.insertBefore(root, sel);
  root.append(sel, btn, list);
  sel.classList.add('dd-native');
  sel.tabIndex = -1;

  const opts = [...sel.options];
  const items = opts.map((o, i) => {
    const d = h('div', 'dd-opt', o.textContent);
    d.dataset.i = i;
    d.setAttribute('role', 'option');
    list.appendChild(d);
    return d;
  });

  let hl = -1;
  let spaceHandled = false;
  const isOpen = () => !list.hidden;
  const refresh = () => {
    label.textContent = sel.selectedOptions[0] ? sel.selectedOptions[0].textContent : '';
    items.forEach((d, i) => {
      const on = i === sel.selectedIndex;
      d.classList.toggle('on', on);
      d.setAttribute('aria-selected', String(on));
    });
  };
  const mark = (i) => {
    hl = i;
    items.forEach((d, k) => d.classList.toggle('hl', k === i));
    if (items[i]) items[i].scrollIntoView({ block: 'nearest' });
  };
  const close = () => {
    if (!isOpen()) return;
    list.hidden = true;
    root.classList.remove('open', 'up');
    btn.setAttribute('aria-expanded', 'false');
  };
  const w = { root, close };
  widgets.add(w);
  const open = () => {
    closeOthers(w);
    list.hidden = false;
    root.classList.add('open');
    btn.setAttribute('aria-expanded', 'true');
    if (list.getBoundingClientRect().bottom > window.innerHeight - 8) root.classList.add('up');
    mark(sel.selectedIndex);
  };
  const pick = (i) => {
    if (i < 0 || i >= opts.length) return;
    const changed = sel.selectedIndex !== i;
    sel.selectedIndex = i;
    refresh();
    close();
    btn.focus();
    if (changed) sel.dispatchEvent(new Event('change', { bubbles: true }));
  };

  btn.addEventListener('click', () => (isOpen() ? close() : open()));
  list.addEventListener('click', (e) => {
    const d = e.target.closest('.dd-opt');
    if (d) pick(+d.dataset.i);
  });
  list.addEventListener('mouseover', (e) => {
    const d = e.target.closest('.dd-opt');
    if (d) mark(+d.dataset.i);
  });
  btn.addEventListener('keydown', (e) => {
    const k = e.key;
    if (k === 'Escape' && isOpen()) {
      e.preventDefault();
      e.stopPropagation(); // jangan ikut menutup panel filter
      close();
    } else if (k === 'ArrowDown' || k === 'ArrowUp') {
      e.preventDefault();
      if (!isOpen()) open();
      else mark(Math.min(items.length - 1, Math.max(0, hl + (k === 'ArrowDown' ? 1 : -1))));
    } else if ((k === 'Enter' || k === ' ') && isOpen()) {
      e.preventDefault();
      if (k === ' ') spaceHandled = true;
      pick(hl);
    }
  });
  btn.addEventListener('keyup', (e) => {
    if (e.key === ' ' && spaceHandled) {
      e.preventDefault(); // cegah klik sintetis yang membuka ulang daftar
      spaceHandled = false;
    }
  });

  sel._ddRefresh = refresh;
  refresh();
}

export const refreshSelect = (sel) => sel && sel._ddRefresh && sel._ddRefresh();

// =====================================================================
// Date picker
// =====================================================================
const pad = (n) => String(n).padStart(2, '0');
const iso = (y, m, d) => `${y}-${pad(m + 1)}-${pad(d)}`;
const parse = (s) => {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(s || '');
  return m ? { y: +m[1], m: +m[2] - 1, d: +m[3] } : null;
};
const fmtDate = (s) => {
  const p = parse(s);
  return p ? `${p.d} ${MON[p.m]} ${p.y}` : '';
};
const todayIso = () => {
  const t = new Date();
  return iso(t.getFullYear(), t.getMonth(), t.getDate());
};

/**
 * opt: { placeholder, align: 'right', min: () => 'YYYY-MM-DD'|'', max: () => 'YYYY-MM-DD'|'' }
 * Nilai disimpan di `input.value` (format YYYY-MM-DD, kosong = tidak ada).
 */
export function enhanceDate(input, opt = {}) {
  if (input._dpRefresh) return;
  const root = h('div', 'dp' + (opt.align === 'right' ? ' right' : ''));
  const btn = h('button', 'dp-btn');
  btn.type = 'button';
  btn.setAttribute('aria-haspopup', 'dialog');
  const txt = h('span', 'dp-txt');
  btn.append(icon(CAL, 14), txt);
  const clr = h('button', 'dp-x');
  clr.type = 'button';
  clr.title = 'Hapus tanggal';
  clr.setAttribute('aria-label', 'Hapus tanggal');
  clr.append(icon(XX, 11));
  clr.hidden = true;
  const pop = h('div', 'dp-pop');
  pop.setAttribute('role', 'dialog');
  pop.hidden = true;

  input.parentNode.insertBefore(root, input);
  root.append(input, btn, clr, pop);

  let mode = 'days'; // days | months | years
  let vy = 0;
  let vm = 0;

  const lo = () => (opt.min && opt.min()) || '';
  const hi = () => (opt.max && opt.max()) || '';
  const allowed = (s) => (!lo() || s >= lo()) && (!hi() || s <= hi());
  const isOpen = () => !pop.hidden;

  const refresh = () => {
    const v = input.value;
    txt.textContent = v ? fmtDate(v) : opt.placeholder || 'Pilih tanggal';
    txt.classList.toggle('ph', !v);
    clr.hidden = !v;
  };
  const close = () => {
    if (!isOpen()) return;
    pop.hidden = true;
    root.classList.remove('open', 'up');
  };
  const w = { root, close };
  widgets.add(w);

  const setVal = (v) => {
    const changed = input.value !== v;
    input.value = v;
    refresh();
    close();
    if (changed) input.dispatchEvent(new Event('change', { bubbles: true }));
  };

  const nav = (d, label) => {
    const b = h('button', 'dp-nav');
    b.type = 'button';
    b.setAttribute('aria-label', label);
    b.dataset.a = d < 0 ? 'prev' : 'next';
    b.appendChild(icon(d < 0 ? PREV : NEXT, 14));
    return b;
  };

  function render() {
    pop.textContent = '';
    const head = h('div', 'dp-head');
    const title = h('button', 'dp-title');
    title.type = 'button';
    title.dataset.a = 'title';
    const yStart = Math.floor(vy / 12) * 12;
    title.textContent = mode === 'days' ? `${MONTHS[vm]} ${vy}` : mode === 'months' ? String(vy) : `${yStart} – ${yStart + 11}`;
    title.appendChild(icon(CHEV, 11));
    head.append(title, nav(-1, 'Sebelumnya'), nav(1, 'Berikutnya'));
    pop.appendChild(head);

    const sel = parse(input.value);
    const tdy = todayIso();

    if (mode === 'days') {
      const grid = h('div', 'dp-grid');
      for (const n of DOW) grid.appendChild(h('span', 'dp-dow', n));
      const first = (new Date(vy, vm, 1).getDay() + 6) % 7;
      for (let i = 0; i < 42; i++) {
        const d = new Date(vy, vm, 1 - first + i);
        const s = iso(d.getFullYear(), d.getMonth(), d.getDate());
        const b = h('button', 'dp-d', String(d.getDate()));
        b.type = 'button';
        b.dataset.d = s;
        if (d.getMonth() !== vm) b.classList.add('out');
        if (s === input.value) b.classList.add('sel');
        if (s === tdy) b.classList.add('today');
        if (!allowed(s)) b.disabled = true;
        grid.appendChild(b);
      }
      pop.appendChild(grid);
    } else if (mode === 'months') {
      const grid = h('div', 'dp-grid3');
      MON.forEach((n, m) => {
        const b = h('button', 'dp-c', n);
        b.type = 'button';
        b.dataset.m = m;
        if (sel && sel.y === vy && sel.m === m) b.classList.add('sel');
        if (!allowed(iso(vy, m, 1)) && !allowed(iso(vy, m, 28))) b.disabled = true;
        grid.appendChild(b);
      });
      pop.appendChild(grid);
    } else {
      const grid = h('div', 'dp-grid3');
      for (let y = yStart; y < yStart + 12; y++) {
        const b = h('button', 'dp-c', String(y));
        b.type = 'button';
        b.dataset.y = y;
        if (sel && sel.y === y) b.classList.add('sel');
        if ((lo() && iso(y, 11, 31) < lo()) || (hi() && iso(y, 0, 1) > hi())) b.disabled = true;
        grid.appendChild(b);
      }
      pop.appendChild(grid);
    }

    const foot = h('div', 'dp-foot');
    const bc = h('button', 'dp-link', 'Hapus');
    bc.type = 'button';
    bc.dataset.a = 'clear';
    const bt = h('button', 'dp-link', 'Hari ini');
    bt.type = 'button';
    bt.dataset.a = 'today';
    if (!allowed(tdy)) bt.disabled = true;
    foot.append(bc, bt);
    pop.appendChild(foot);
  }

  const open = () => {
    closeOthers(w);
    const t = todayIso();
    const base = parse(input.value) || parse(hi() && hi() < t ? hi() : lo() && lo() > t ? lo() : t);
    vy = base.y;
    vm = base.m;
    mode = 'days';
    render();
    pop.hidden = false;
    root.classList.add('open');
    if (pop.getBoundingClientRect().bottom > window.innerHeight - 8) root.classList.add('up');
  };

  btn.addEventListener('click', () => (isOpen() ? close() : open()));
  clr.addEventListener('click', () => setVal(''));

  pop.addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b || b.disabled) return;
    const a = b.dataset.a;
    if (b.dataset.d) return setVal(b.dataset.d);
    if (b.dataset.m != null) { vm = +b.dataset.m; mode = 'days'; return render(); }
    if (b.dataset.y != null) { vy = +b.dataset.y; mode = 'months'; return render(); }
    if (a === 'clear') return setVal('');
    if (a === 'today') return setVal(todayIso());
    if (a === 'title') { mode = mode === 'days' ? 'months' : mode === 'months' ? 'years' : 'days'; return render(); }
    if (a === 'prev' || a === 'next') {
      const d = a === 'prev' ? -1 : 1;
      if (mode === 'days') {
        vm += d;
        if (vm < 0) { vm = 11; vy--; }
        if (vm > 11) { vm = 0; vy++; }
      } else if (mode === 'months') vy += d;
      else vy += d * 12;
      render();
    }
  });

  root.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && isOpen()) {
      e.preventDefault();
      e.stopPropagation(); // jangan ikut menutup panel filter
      close();
      btn.focus();
    }
  });

  input._dpRefresh = refresh;
  refresh();
}

export const refreshDate = (input) => input && input._dpRefresh && input._dpRefresh();

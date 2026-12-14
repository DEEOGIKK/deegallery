// Virtual scrolling: DOM hanya untuk baris yang terlihat (+buffer), node di-recycle.
// Mode grid mendukung header grup harian (opts.groupLabel); mode list/tanpa hari memakai baris seragam.
export class VirtualGrid {
  constructor(opts) {
    Object.assign(
      this,
      { gap: 4, buffer: 2, pageSize: 200, minCell: 150, rowHeight: 44, headHeight: 34, list: false, groupLabel: null, onVisible: null },
      opts
    );
    this.total = 0;
    this.cols = 0;
    this.days = [];
    this.rows = []; // mode grup: [{y, h, label} | {y, start, n}]
    this.dayStarts = []; // index item pertama tiap hari
    this.dayRows = []; // index baris header tiap hari
    this.uniform = true;
    this.cache = new Map();
    this.pending = new Set();
    this.gen = 0;
    this.nodes = new Map(); // item index -> el
    this.hnodes = new Map(); // row index -> header el
    this.pool = [];

    this.spacer = document.createElement('div');
    this.spacer.style.position = 'relative';
    this.viewport.appendChild(this.spacer);

    this.spacer.addEventListener('dblclick', (e) => {
      const el = e.target.closest('.vcell');
      if (el && el._item && this.onDblClick) this.onDblClick(el._item);
    });
    this.spacer.addEventListener('click', (e) => {
      const hd = e.target.closest('.vhead');
      if (hd && this.onHeadClick) return this.onHeadClick(hd._lab, e);
      const el = e.target.closest('.vcell');
      if (el && el._item && this.onClick) this.onClick(el._item);
    });

    this.viewport.addEventListener('scroll', () => {
      if (!this._raf) {
        this._raf = requestAnimationFrame(() => {
          this._raf = 0;
          this.render();
          if (this.onScroll) this.onScroll(this.firstIndex());
        });
      }
      clearTimeout(this._idleT);
      this._idleT = setTimeout(() => this.onIdle && this.onIdle(this.firstIndex()), 500);
    });
    new ResizeObserver(() => this.layout()).observe(this.viewport);
  }

  layout() {
    const w = this.viewport.clientWidth;
    if (!w) return;
    const prevCols = this.cols;
    const prevIdx = prevCols ? this.firstIndex() : 0;
    if (this.list) {
      this.cols = 1;
      this.cellW = w;
      this.cellH = this.rowHeight;
      this.rowH = this.rowHeight;
    } else {
      this.cols = Math.max(1, Math.floor((w + this.gap) / (this.minCell + this.gap)));
      this.cellW = (w - this.gap * (this.cols - 1)) / this.cols;
      this.cellH = this.cellW;
      this.rowH = this.cellH + this.gap;
    }
    this._clearNodes();
    this._build();
    if (prevCols && prevCols !== this.cols) this.scrollToIndex(prevIdx);
    else this.render();
  }

  /** Bangun model baris (header hari + baris item) dan tinggi total. */
  _build() {
    this.rows = [];
    this.dayStarts = [];
    this.dayRows = [];
    if (!this.days.length) {
      this.uniform = true;
      this.spacer.style.height = Math.ceil(this.total / this.cols) * this.rowH + 'px';
      return;
    }
    this.uniform = false;
    let y = 0;
    let start = 0;
    for (const d of this.days) {
      this.dayStarts.push(start);
      this.dayRows.push(this.rows.length);
      this.rows.push({ y, h: this.headHeight, label: d.date });
      y += this.headHeight;
      for (let s = 0; s < d.count; s += this.cols) {
        this.rows.push({ y, start: start + s, n: Math.min(this.cols, d.count - s) });
        y += this.rowH;
      }
      start += d.count;
    }
    this.spacer.style.height = y + 'px';
  }

  _rowAt(y) {
    const rows = this.rows;
    let lo = 0;
    let hi = rows.length - 1;
    if (hi < 0) return -1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (rows[mid].y <= y) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }

  _clearNodes() {
    for (const el of this.nodes.values()) {
      el.remove();
      this.pool.push(el);
    }
    this.nodes.clear();
    for (const el of this.hnodes.values()) el.remove();
    this.hnodes.clear();
  }

  _make() {
    const el = document.createElement('div');
    el.className = 'vcell';
    return el;
  }

  /** Dipanggil saat total / data berubah (scan batch, ganti folder, dll.). days: [{date, count}] urut terbaru dulu. */
  reset(total, days = []) {
    this.gen++;
    this.cache.clear();
    this.pending.clear();
    this.days = this.list ? [] : days || [];
    this.total = this.days.length ? this.days.reduce((a, d) => a + d.count, 0) : total;
    if (!this.cols) return this.layout();
    this._build();
    this.render();
  }

  seed(offset, items) {
    this.cache.set(Math.floor(offset / this.pageSize), items);
    this.render();
  }

  peek(i) {
    const arr = this.cache.get(Math.floor(i / this.pageSize));
    return (arr && arr[i % this.pageSize]) || null;
  }

  getItem(i) {
    const p = Math.floor(i / this.pageSize);
    const arr = this.cache.get(p);
    if (arr) return arr[i % this.pageSize] || null;
    this._load(p);
    return null;
  }

  _load(p) {
    if (this.pending.has(p)) return;
    this.pending.add(p);
    const gen = this.gen;
    this.fetchPage(p * this.pageSize, this.pageSize)
      .then((items) => {
        if (gen !== this.gen) return;
        this.cache.set(p, items);
        this.pending.delete(p);
        this.render();
      })
      .catch(() => {
        if (gen === this.gen) this.pending.delete(p);
      });
  }

  _place(el, top, left) {
    if (el._top !== top) {
      el.style.top = top + 'px';
      el._top = top;
    }
    if (el._left !== left) {
      el.style.left = left + 'px';
      el._left = left;
    }
  }

  _cell(i, top, col) {
    let el = this.nodes.get(i);
    if (!el) {
      el = this.pool.pop() || this._make();
      this.nodes.set(i, el);
      this.spacer.appendChild(el);
      el.style.width = this.cellW + 'px';
      el.style.height = this.cellH + 'px';
      el._key = null;
    }
    this._place(el, top, col * (this.cellW + this.gap));
    this.renderCell(el, this.getItem(i), i);
  }

  _head(r, w) {
    let el = this.hnodes.get(r);
    if (!el) {
      el = document.createElement('div');
      el.className = 'vhead';
      el.style.height = w.h + 'px';
      this.hnodes.set(r, el);
      this.spacer.appendChild(el);
    }
    if (el._top !== w.y) {
      el.style.top = w.y + 'px';
      el._top = w.y;
    }
    if (el._lab !== w.label) {
      el._lab = w.label;
      el.textContent = this.groupLabel ? this.groupLabel(w.label) : w.label;
    }
  }

  render() {
    if (!this.cols) return;
    if (!this.total) {
      this._clearNodes();
      return;
    }
    const st = this.viewport.scrollTop;
    const vh = this.viewport.clientHeight;
    const pad = this.buffer * this.rowH;
    const y0 = Math.max(0, st - pad);
    const y1 = st + vh + pad;

    let r0, r1, i0, i1;
    if (this.uniform) {
      const nr = Math.ceil(this.total / this.cols);
      r0 = Math.min(nr - 1, Math.floor(y0 / this.rowH));
      r1 = Math.min(nr - 1, Math.floor(y1 / this.rowH));
      i0 = r0 * this.cols;
      i1 = Math.min(this.total, (r1 + 1) * this.cols);
    } else {
      r0 = this._rowAt(y0);
      r1 = this._rowAt(y1);
      i0 = Infinity;
      i1 = 0;
      for (let r = r0; r <= r1; r++) {
        const w = this.rows[r];
        if (w.label === undefined) {
          if (w.start < i0) i0 = w.start;
          if (w.start + w.n > i1) i1 = w.start + w.n;
        }
      }
      if (i0 === Infinity) i0 = 0;
    }

    for (const [i, el] of this.nodes) {
      if (i < i0 || i >= i1) {
        el.remove();
        this.pool.push(el);
        this.nodes.delete(i);
      }
    }
    for (const [r, el] of this.hnodes) {
      if (this.uniform || r < r0 || r > r1) {
        el.remove();
        this.hnodes.delete(r);
      }
    }

    if (this.uniform) {
      for (let i = i0; i < i1; i++) this._cell(i, Math.floor(i / this.cols) * this.rowH, i % this.cols);
    } else {
      for (let r = r0; r <= r1; r++) {
        const w = this.rows[r];
        if (w.label !== undefined) this._head(r, w);
        else for (let k = 0; k < w.n; k++) this._cell(w.start + k, w.y, k);
      }
    }
    this._range = [i0, i1];
    this._notify();
  }

  /** Laporkan item yang sedang terlihat (belum punya thumbnail) ke backend, di-throttle 80ms. */
  _notify() {
    if (!this.onVisible || this._vt) return;
    this._vt = setTimeout(() => {
      this._vt = 0;
      const [a, b] = this._range;
      const mid = (a + b) / 2;
      const found = [];
      for (let i = a; i < b; i++) {
        const it = this.peek(i);
        if (it && !it.thumb_path) found.push([Math.abs(i - mid), it.id]);
      }
      found.sort((x, y) => x[0] - y[0]);
      const ids = found.slice(0, 240).map((x) => x[1]);
      const key = ids.join(',');
      if (key === this._lastIds) return;
      this._lastIds = key;
      this.onVisible(ids);
    }, 80);
  }

  patchItem(id, patch) {
    for (const arr of this.cache.values()) {
      for (const it of arr) if (it.id === id) Object.assign(it, patch);
    }
    for (const el of this.nodes.values()) if (el._item && el._item.id === id) el._key = null;
    this.render();
  }

  firstIndex() {
    if (!this.cols) return 0;
    const st = this.viewport.scrollTop;
    if (this.uniform) return Math.floor(st / this.rowH) * this.cols;
    let r = this._rowAt(st);
    if (r < 0) return 0;
    while (r < this.rows.length && this.rows[r].label !== undefined) r++; // lewati header
    return r < this.rows.length ? this.rows[r].start : Math.max(0, this.total - 1);
  }

  scrollToIndex(i) {
    if (!this.cols) return;
    i = Math.min(Math.max(0, i), Math.max(0, this.total - 1));
    let top = 0;
    if (this.uniform) {
      top = Math.floor(i / this.cols) * this.rowH;
    } else {
      let lo = 0;
      let hi = this.dayStarts.length - 1;
      while (lo < hi) {
        const mid = (lo + hi + 1) >> 1;
        if (this.dayStarts[mid] <= i) lo = mid;
        else hi = mid - 1;
      }
      const local = i - this.dayStarts[lo];
      const hr = this.dayRows[lo];
      // item di baris pertama hari -> tampilkan juga header harinya
      top = this.rows[local < this.cols ? hr : hr + 1 + Math.floor(local / this.cols)].y;
    }
    this.viewport.scrollTop = top;
    this.render();
  }
}

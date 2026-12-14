const MON = ['Jan', 'Feb', 'Mar', 'Apr', 'Mei', 'Jun', 'Jul', 'Agu', 'Sep', 'Okt', 'Nov', 'Des'];

export const fmtMonth = (ym) => {
  const [y, m] = ym.split('-');
  return `${MON[+m - 1]} ${y}`;
};

// Scrollbar kustom: tinggi track dipetakan proporsional ke jumlah item, hover/drag menampilkan bulan.
export class TimelineScrubber {
  constructor(root, onJump) {
    this.root = root;
    this.onJump = onJump;
    this.buckets = [];
    this.total = 0;
    this.pos = 0;
    this.dragging = false;
    root.innerHTML = '<div class="ts-track"></div><div class="ts-handle"></div><div class="ts-tip" hidden></div>';
    this.track = root.querySelector('.ts-track');
    this.handle = root.querySelector('.ts-handle');
    this.tip = root.querySelector('.ts-tip');

    root.addEventListener('pointerdown', (e) => {
      this.dragging = true;
      this.handle.classList.add('drag');
      root.setPointerCapture(e.pointerId);
      this._at(e, true);
    });
    root.addEventListener('pointermove', (e) => this._at(e, this.dragging));
    root.addEventListener('pointerup', (e) => {
      this.dragging = false;
      this.handle.classList.remove('drag');
      root.releasePointerCapture(e.pointerId);
      this.tip.hidden = true;
    });
    root.addEventListener('pointerleave', () => {
      if (!this.dragging) this.tip.hidden = true;
    });
    new ResizeObserver(() => this._draw()).observe(root);
  }

  setData(buckets, total) {
    this.buckets = buckets;
    this.total = total;
    this._draw();
    this.setPosition(this.pos);
  }

  setPosition(index) {
    if (this.dragging) return; // saat drag, handle mengikuti kursor persis
    this.pos = index;
    const h = this.track.clientHeight;
    const y = this.total ? (index / this.total) * h : 0;
    this.handle.style.transform = `translateY(${this.track.offsetTop + y}px)`;
  }

  _draw() {
    this.track.innerHTML = '';
    const h = this.track.clientHeight;
    if (!this.total || !h) return;
    let lastY = -99;
    let lastYear = null;
    for (const b of this.buckets) {
      const yr = b.year_month.slice(0, 4);
      if (yr !== lastYear) {
        const y = (b.offset / this.total) * h;
        if (y - lastY >= 14) {
          const l = document.createElement('div');
          l.className = 'ts-label';
          l.textContent = yr;
          l.style.top = y + 'px';
          this.track.appendChild(l);
          lastY = y;
        }
        lastYear = yr;
      }
    }
  }

  _bucketAt(y) {
    const h = this.track.clientHeight;
    const idx = Math.min(this.total - 1, Math.max(0, Math.floor((y / h) * this.total)));
    let lo = 0, hi = this.buckets.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (this.buckets[mid].offset <= idx) lo = mid;
      else hi = mid - 1;
    }
    return this.buckets[lo];
  }

  _at(e, jump) {
    if (!this.total || !this.buckets.length) return;
    const r = this.track.getBoundingClientRect();
    const y = Math.min(r.height, Math.max(0, e.clientY - r.top));
    const idx = Math.min(this.total - 1, Math.max(0, Math.round((y / r.height) * this.total)));
    const b = this._bucketAt(y);
    this.tip.hidden = false;
    this.tip.textContent = fmtMonth(b.year_month);
    this.tip.style.transform = `translateY(${this.track.offsetTop + y}px)`;
    if (jump) {
      // handle persis di posisi kursor; grid lompat ke indeks di titik itu (bukan ke awal bulan)
      this.pos = idx;
      this.handle.style.transform = `translateY(${this.track.offsetTop + y}px)`;
      this.onJump(idx);
    }
  }
}

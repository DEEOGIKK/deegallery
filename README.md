# deeGallery - revisi filter (rasio, dropdown, date picker)

Struktur folder = struktur proyek Tauri. Timpa file yang sama di proyek Anda
(icons/, build.rs, dll. tidak disertakan karena tidak ada di unggahan).

Berubah: src/index.html, src/style.css, src/js/{app,filters,filter-ui}.js,
src/js/ui-controls.js (BARU), src-tauri/src/db.rs
Tidak berubah (disertakan agar lengkap): sisanya.

Orientasi (lebar vs tinggi, sudah memperhitungkan rotasi EXIF/video):
- landscape: lebar > tinggi x 1,02
- portrait : tinggi > lebar x 1,02
- square   : selisih lebar/tinggi <= 2%
Rasio: lebar/tinggi dengan toleransi (Eksak 0,5% / Normal 2% / Longgar 5%).
Query: ratio:16:9  ratio:1.5  ratio:>1.7  ratio:1.3-1.8  orient:square

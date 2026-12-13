# deeGallery

Galeri media lokal: Tauri v2 (Rust) + Vanilla JS + SQLite. Desain lengkap: `arsitektur_local_media_gallery_tauri_rust_vanilla_js.md`.

## Menjalankan
Prasyarat: Rust toolchain, Node.js, dependensi sistem Tauri v2 (https://v2.tauri.app/start/prerequisites/).

```
npm install
npm run dev      # mode development
npm run build    # installer release
```

**Opsional:** `ffmpeg` + `ffprobe` di PATH, untuk thumbnail video/HEIC dan durasi video/audio. Tanpa keduanya aplikasi tetap jalan (placeholder, tanpa durasi).

## Catatan
- Header grup harian dibuat di `virtual-grid.js` (row model dengan prefix-sum; data hari dari `Store::days`).
- Thumbnail: `image` -> Windows Shell thumbnail API (HEIC dll; butuh HEIF/HEVC Extensions terpasang) -> ffmpeg. Gagal semua = placeholder.
- Durasi audio/video diambil `ffprobe` di worker thumbnail, dikirim lewat event `media://thumb-ready`.
- `persisted-scope` tidak punya feature `protocol-asset`; feature itu diaktifkan di crate `tauri`. Scope folder juga di-allow ulang tiap `init_session`.

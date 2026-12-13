# deeGallery

**deeGallery** adalah aplikasi galeri dan pengelola media lokal yang ringan, cepat, dan hemat penyimpanan, dibangun menggunakan **Tauri v2 (Rust)**, **SQLite (WAL Mode)**, dan **Vanilla HTML/CSS/JS** tanpa *bundler* atau dependensi *node_modules*.

Dirancang dengan antarmuka **Liquid Glass** minimalis yang *frameless* dan *fullscreen*, aplikasi ini mampu mengelola puluhan ribu foto, video, dan audio lokal secara instan dengan sistem *zero-copy*, *instant session restore*, *timeline scrubber* interaktif, serta sistem filter media tingkat lanjut.

## Fitur Utama

### 1. Manajemen Media Zero-Copy & Multi-Folder

* **Tanpa Duplikasi File:** Media tidak disalin ke penyimpanan internal aplikasi. Aplikasi hanya menyimpan *path* absolut di SQLite dan merender thumbnail WebP langsung melalui protokol `asset://`.

* **Multi-Folder Watchlist:** Impor dan gabungkan koleksi media dari berbagai folder sekaligus (mendukung penyimpanan lintas *drive*), lengkap dengan penghitung jumlah item per folder serta fitur *Rescan*.

* **Keluarkan Folder dengan Aman:** Klik kanan pada folder di *sidebar* untuk mengeluarkannya dari daftar galeri (dilengkapi konfirmasi ketik nama folder) tanpa menghapus file asli di disk.

* **Pemisahan Tampilan:** Tab **Galeri** menggabungkan foto dan video secara kronologis lengkap dengan *header* grup harian, sedangkan tab **Audio** memisahkan koleksi musik dan rekaman dalam tampilan daftar (*list view*).

### 2. Performa Tinggi & Caching Hemat Storage

* **Virtual Scrolling Engine:** DOM hanya merender sel atau baris yang terlihat di *viewport* (ditambah buffer) dan mendaur ulang elemen DOM saat menggulir, menjaga penggunaan RAM dan CPU tetap rendah meski memuat puluhan ribu file.

* **Progressive Loading & Prioritas Viewport:** Pemindaian berjalan di *background thread* (per *batch* 100 file) sambil mengirim progres ke UI secara *real-time*. Pembuatan thumbnail WebP (`320px`) otomatis memprioritaskan item yang sedang terlihat di layar terlebih dahulu.

* **Instant Session Restore & Incremental Sync:** Menyimpan tab aktif, folder terpilih, indeks *scroll* terakhir, kondisi *sidebar*, serta seluruh pengaturan filter ke SQLite. Saat dibuka kembali, sesi langsung dipulihkan dalam hitungan milidetik sambil menyinkronkan file baru maupun file yang terhapus dari disk secara senyap di latar belakang.

### 3. Navigasi Timeline, Shortcut & Preview Eksternal

* **Interactive Timeline Scrubber:** *Scrollbar* kronologis di sisi kanan viewport (tersedia di tab Galeri maupun Audio) yang memetakan proporsi item berdasarkan bulan/tahun dan menampilkan *floating tooltip* saat digeser.

* **External App Integration:** Klik dua kali (*double-click*) pada foto, video, atau audio untuk langsung membukanya menggunakan aplikasi bawaan sistem operasi (seperti Microsoft Photos, VLC Media Player, dll.).

* **Pintasan Keyboard (Shortcuts):**
  * `Ctrl + F` — Fokus langsung ke kolom pencarian
  * `Ctrl + B` — Tampilkan / sembunyikan *sidebar* folder
  * `Esc` — Bersihkan pencarian atau tutup panel filter / dialog

### 4. Sistem Filter Lanjutan & Smart Search Syntax

Panel filter dan kolom pencarian bekerja secara terpadu (*irisan*), memungkinkan penyaringan ribuan media secara presisi:

* **Filter Jenis & Format:**
  * **Tab Galeri:** `Semua`, `Gambar`, atau `Video`.
  * **Tab Audio:** Filter multi-pilihan untuk format `MP3`, `FLAC`, `WAV`, `M4A`, `OGG`, dan `AAC`.

* **Filter Bentuk (Orientasi) & Rasio Aspek (Sadar Rotasi EXIF/Video):**
  * **Bentuk:** `Semua`, `Landscape`, `Portrait`, dan `Persegi` (*Square*).
  * **Preset Rasio (Lebar : Tinggi):** `1:1`, `5:4`, `4:3`, `3:2`, `16:9`, `21:9`, `3:4`, `2:3`, `9:16`, serta input rasio kustom (`Lebar : Tinggi`).
  * **Toleransi Rasio & Batas Persegi:** Tersedia 3 preset toleransi: **Eksak ($\pm 0{,}5\%$)**, **Normal ($\pm 2\%$)**, dan **Longgar ($\pm 5\%$)**.

* **Filter Metadata:**
  * **Ukuran File:** Rentang minimum dan maksimum dalam satuan `KB`, `MB`, atau `GB`.
  * **Rentang Tanggal:** Kalender kustom (*Dari* – *Sampai*).
  * **Durasi:** Rentang durasi dalam `Detik` atau `Menit` (untuk tab Audio maupun filter `Video` di Galeri).

* **Smart Search Operators:** Mendukung penggabungan kata kunci dan operator langsung di kolom pencarian:
  * **Nama & Frasa:** `liburan` atau `"liburan bali"`
  * **Tipe & Ekstensi:** `type:foto`, `type:video`, `ext:jpg,png`, atau `.mp4`
  * **Ukuran File:** `size:>5mb`, `size:<500kb`, `size:1mb-10mb`
  * **Tanggal:** `date:2025`, `date:2025-08`, `date:2025-01..2025-06`, `date:>2025-03`
  * **Orientasi & Rasio:** `orient:portrait`, `orient:landscape`, `orient:square`, `ratio:16:9`, `ratio:1.5`, `ratio:>1.7`, `ratio:1.3-1.8`
  * **Durasi Media:** `dur:<5m`, `dur:30s-2m`

## Format Media yang Didukung

* **Foto:** `.jpg`, `.jpeg`, `.png`, `.webp`, `.gif`, `.heic`
* **Video:** `.mp4`, `.mkv`, `.mov`, `.webm`, `.avi`
* **Audio:** `.mp3`, `.flac`, `.wav`, `.m4a`, `.ogg`, `.aac`

## Tech Stack

* **Backend & Core:** Rust (Edition 2021), Tauri v2 (`protocol-asset`)
* **Database:** SQLite via `rusqlite` (fitur `bundled`, WAL mode)
* **Media & Metadata Processing:** `image`, `kamadak-exif`, `walkdir`, `chrono`, Windows Shell (`IShellItemImageFactory`), serta CLI `ffmpeg` / `ffprobe`
* **Frontend:** Vanilla HTML5, CSS3, ES Modules JavaScript (Tanpa *build step*)
* **Tauri Plugins:** `opener`, `dialog`, `fs`, `persisted-scope`

## Prasyarat Sistem

1. **Rust & Cargo:** Unduh dan pasang melalui [rustup.rs](https://rustup.rs/).
2. **Tauri System Dependencies:**
   * **Windows:** Microsoft C++ Build Tools & WebView2 (terpasang bawaan di Windows 10/11).
   * **Linux / macOS:** Ikuti panduan resmi [Tauri Prerequisites](https://v2.tauri.app/start/prerequisites/).
3. **Tauri CLI v2:**
   ```bash
   cargo install tauri-cli --locked
   ```
4. **FFmpeg & FFprobe (Opsional namun Direkomendasikan):** Pastikan `ffmpeg` dan `ffprobe` tersedia di `PATH` sistem untuk pembuatan thumbnail video, deteksi durasi audio/video, serta pembacaan dimensi/rotasi video secara akurat. *(Di Windows, aplikasi juga memiliki fallback menggunakan Windows Shell Thumbnail).*

## Instalasi & Cara Menjalankan (Clone)

1. **Clone repositori ini:**
   ```bash
   git clone https://github.com/DEEOGIKK/deegallery.git
   cd deegallery
   ```

2. **Jalankan dalam mode Development:**
   ```bash
   cargo tauri dev
   ```
   *(Kompilasi pertama akan mengunduh dan membangun crate Rust yang dibutuhkan; proses build berikutnya akan jauh lebih cepat).*

3. **Build Aplikasi Production (Installer / Executable):**
   ```bash
   cargo tauri build
   ```
   Hasil kompilasi binary dan *installer* akan tersimpan di direktori `src-tauri/target/release/bundle/`.

## Struktur Proyek

```text
deegallery/
├── src/                        # Frontend (Vanilla HTML, CSS, ES Modules JS)
│   ├── index.html              # Layout utama, header, sidebar, panel filter, & modal
│   ├── style.css               # Tema Liquid Glass, grid responsif, & kontrol kustom
│   └── js/
│       ├── app.js              # Manajemen state, session restore, & Tauri IPC events
│       ├── virtual-grid.js     # Virtual scrolling & DOM recycling engine
│       ├── timeline-scrubber.js# Scrollbar kronologis interaktif di sisi kanan
│       ├── filters.js          # Parser sintaks kolom cari & kalkulasi toleransi rasio
│       ├── filter-ui.js        # Sinkronisasi kontrol panel filter & badge aktif
│       └── ui-controls.js      # Komponen dropdown & date picker kustom
└── src-tauri/                  # Backend Rust & Konfigurasi Tauri v2
    ├── Cargo.toml              # Daftar dependensi crate & profil optimasi release
    ├── tauri.conf.json         # Konfigurasi window fullscreen, CSP, & assetProtocol
    ├── capabilities/           # Konfigurasi izin plugin & akses path
    └── src/
        ├── main.rs             # Entry point aplikasi desktop
        ├── lib.rs              # Setup Tauri, registrasi plugin, & Tauri commands
        ├── db.rs               # Skema SQLite, migrasi, query filter, & app_state
        ├── scanner.rs          # Recursive folder walker, EXIF reader, & incremental sync
        └── thumbnailer.rs      # Worker paralel thumbnail WebP & pengukuran dimensi media
```

## Kredit

Dibuat oleh [@GDeeOgikk](https://www.instagram.com/GDeeOgikk/).
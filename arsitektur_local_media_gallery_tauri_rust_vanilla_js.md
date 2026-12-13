# Arsitektur Aplikasi Local Media Gallery

**Tech Stack:** Tauri v2 (Rust) + Vanilla HTML/CSS/JS + SQLite  
**Target Sistem:** Aplikasi galeri lokal ultra-ringan, zero-copy storage, *instant session restore*, *timeline scrubber*, dan integrasi aplikasi eksternal bawaan OS.

---

## 1. Prinsip Desain Utama

1. **Zero-Copy File Management:** Aplikasi tidak pernah menyalin file media ke internal folder. Aplikasi hanya menyimpan *absolute path* dan merender media langsung dari disk lokal via protokol `asset://`.
2. **Progressive Loading & Streaming:** Saat proses *scanning* folder berjalan di *background thread* Rust, item yang sudah terindeks langsung dikirim bertahap ke frontend via Tauri Events (`app.emit`) sehingga pengguna bisa langsung menjelajah tanpa menunggu seluruh proses selesai.
3. **Lightweight Caching:** Database metadata menggunakan SQLite (hanya beberapa MB untuk puluhan ribu file) dan thumbnail dikompres ke format **WebP** ukuran kecil (`320px`).
4. **Instant Session Restore:** Kondisi terakhir (tab aktif, folder terpilih, tanggal/posisi scroll terakhir) disimpan ke SQLite sehingga sesi berikutnya langsung terbuka pada kondisi terakhir dalam hitungan milidetik.

---

## 2. Struktur Folder Proyek

```text
media-gallery/
├── src-tauri/
│   ├── Cargo.toml               # Dependencies (tauri, rusqlite, walkdir, image, chrono, dll.)
│   ├── tauri.conf.json          # Konfigurasi assetProtocol & CSP
│   ├── capabilities/
│   │   └── default.json         # Izin dialog, opener, asset protocol, persisted-scope
│   └── src/
│       ├── main.rs
│       ├── lib.rs               # Setup Tauri & registrasi Tauri Commands
│       ├── db.rs                # Inisialisasi SQLite, migrasi, query timeline & state
│       ├── scanner.rs           # Recursive walker, incremental sync & progressive emit
│       └── thumbnailer.rs       # Generator thumbnail WebP untuk foto & video
└── src/
    ├── index.html               # Layout utama (Header, Tabs, Main Viewport, Timeline Scrubber)
    ├── style.css                # CSS Grid, Virtual Scroll container, Custom Scrubber UI
    └── js/
        ├── app.js               # State management, session restore, Tauri IPC bridge
        ├── virtual-grid.js      # Virtual scrolling engine untuk ribuan foto/video & audio
        └── timeline-scrubber.js # Logika timeline scrollbar interaktif di sisi kanan
```

---

## 3. Konfigurasi Tauri & Keamanan (`persisted-scope` & `opener`)

### A. Plugin yang Dibutuhkan (`Cargo.toml`)
* `tauri-plugin-dialog`: Memilih satu atau banyak folder sekaligus (`multiple: true, directory: true`).
* `tauri-plugin-persisted-scope` (dengan fitur `protocol-asset`): Menyimpan izin baca protokol `asset://` secara permanen lintas sesi agar file media di folder pilihan user tetap bisa dimuat setelah aplikasi di-restart.
* `tauri-plugin-opener`: Membuka file media dengan aplikasi default OS (Microsoft Photos, VLC, Windows Media Player, dll.) saat di-*double-click*.
* `rusqlite` (dengan fitur `bundled`): Database lokal tanpa dependensi eksternal.
* `walkdir`: Traversal folder secara rekursif dan cepat.
* `image`: Generate thumbnail WebP untuk foto.

### B. `tauri.conf.json` (Asset Protocol)
```json
{
  "app": {
    "security": {
      "csp": "default-src 'self'; img-src 'self' asset: http://asset.localhost blob: data:; media-src 'self' asset: http://asset.localhost;",
      "assetProtocol": {
        "enable": true,
        "scope": ["$APPCACHE/thumbnails/**"]
      }
    }
  }
}
```
*(Catatan: Folder tambahan milik user akan otomatis ditambahkan ke `assetProtocol.scope` secara dinamis saat runtime dan dipertahankan oleh `persisted-scope`).*

---

## 4. Skema Database SQLite (`gallery.db`)

Database dioptimalkan menggunakan indeks pada kolom `timestamp` dan `media_type` agar query *timeline scrubber* dan filter tab berjalan instan (< 20ms).

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;

-- 1. Daftar folder sumber yang dipilih pengguna
CREATE TABLE IF NOT EXISTS watched_folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT UNIQUE NOT NULL,
    added_at INTEGER NOT NULL,
    last_scanned_at INTEGER DEFAULT 0
);

-- 2. Indeks seluruh file media (Foto, Video, Audio)
CREATE TABLE IF NOT EXISTS media_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    folder_id INTEGER NOT NULL,
    file_path TEXT UNIQUE NOT NULL,
    file_name TEXT NOT NULL,
    media_type TEXT NOT NULL CHECK(media_type IN ('photo', 'video', 'audio')),
    extension TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    -- Timestamp utama untuk pengurutan timeline (diambil dari EXIF DateTaken atau file modified_at)
    taken_at INTEGER NOT NULL,
    -- Format 'YYYY-MM' (contoh: '2026-12') untuk pengelompokan cepat di Timeline Scrubber
    year_month TEXT NOT NULL,
    -- Format 'YYYY-MM-DD' untuk header grup harian
    date_group TEXT NOT NULL,
    -- Path relatif thumbnail WebP di folder cache (NULL untuk audio)
    thumb_path TEXT,
    duration_sec INTEGER DEFAULT 0,
    FOREIGN KEY(folder_id) REFERENCES watched_folders(id) ON DELETE CASCADE
);

-- Indeks krusial untuk performa Virtual Scroll & Timeline Scrubber
CREATE INDEX IF NOT EXISTS idx_media_type_time ON media_items(media_type, taken_at DESC);
CREATE INDEX IF NOT EXISTS idx_media_year_month ON media_items(media_type, year_month);

-- 3. Menyimpan kondisi sesi terakhir (Key-Value Store)
CREATE TABLE IF NOT EXISTS app_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
-- Contoh key yang disimpan:
-- 'active_tab'         -> 'gallery' | 'audio'
-- 'selected_folder_id' -> 'all' | '1' | '2'
-- 'last_scroll_index'  -> '1420'
-- 'last_year_month'    -> '2025-08'
```

---

## 5. Alur Kerja Sistem (Backend Rust & Frontend JS)

### A. Sesi Pertama & Progressive Import (Sambil Load Tetap Bisa Dipakai)
1. Pengguna memilih beberapa folder lewat `dialog.open({ directory: true, multiple: true })`.
2. Rust menyimpan path folder ke tabel `watched_folders` dan menjalankan `tokio::spawn` / `std::thread::spawn` untuk proses pemindaian di latar belakang.
3. Scanner berjalan rekursif menggunakan `walkdir`:
   * Menyaring ekstensi yang didukung:
     * **Gallery (`photo` & `video`):** `.jpg`, `.jpeg`, `.png`, `.webp`, `.gif`, `.heic`, `.mp4`, `.mkv`, `.mov`, `.webm`, `.avi`
     * **Audio (`audio`):** `.mp3`, `.flac`, `.wav`, `.m4a`, `.ogg`, `.aac`
   * Mengekstrak timestamp (`taken_at`) dan menyisipkannya ke SQLite secara batch (misal per 100 file).
   * Setiap 1 batch masuk ke database, Rust memancarkan event `media://batch-added` ke frontend.
4. Frontend menerima event tersebut dan langsung memperbarui total tinggi *Virtual Scroll* serta *Timeline Scrubber* secara *real-time*. Pengguna sudah bisa menggulir dan membuka file bahkan saat proses scan ribuan file sisanya masih berjalan.
5. Worker terpisah di Rust memproses antrean pembuatan thumbnail WebP (`320px`) untuk item yang terlihat lebih dulu atau secara berurutan di latar belakang, lalu mengirim event `media://thumb-ready` untuk mengganti *placeholder* menjadi gambar asli.

### B. Next Session Restore & Incremental Sync
1. Saat aplikasi dibuka ulang, frontend memanggil command `init_session()`.
2. Rust langsung mengembalikan state terakhir dari tabel `app_state` beserta daftar bucket timeline (`year_month` + jumlah item) dan potongan data awal di sekitar `last_scroll_index`.
3. UI langsung ter-render pada tab dan tanggal terakhir dalam hitungan milidetik.
4. Secara senyap di latar belakang, Rust melakukan **Incremental Sync**:
   * Mengecek apakah ada file baru di `watched_folders` yang belum ada di `media_items`.
   * Mengecek file yang dihapus user dari File Explorer untuk dihapus juga barisnya dari `media_items` beserta file thumbnail WebP-nya (agar cache tidak menumpuk sampah).

---

## 6. Desain Fitur Utama UI (Vanilla JS)

### A. Pemisahan Tab & Virtual Scrolling
* **Tab 1: Galeri (Foto + Video):** Menampilkan grid responsif yang menggabungkan foto dan video berdasarkan kronologi waktu (`taken_at DESC`). Video diberi badge durasi kecil dan ikon *play* di sudut thumbnail.
* **Tab 2: Audio:** Menampilkan daftar/list kompak khusus file audio dengan informasi nama file, folder asal, tanggal, ukuran/durasi, serta mini *audio player bar* di bagian bawah jika ingin memutar langsung di dalam app.
* **Virtualization Engine:** DOM hanya merender elemen yang masuk dalam area layar (*viewport*) ditambah buffer ±2 baris di atas dan bawah. Saat user *scroll*, elemen DOM di-recycle datanya sehingga RAM tetap rendah meski menampung 50.000+ file.

### B. Interactive Timeline Scrubber (Sisi Kanan)
Komponen khusus di sisi kanan viewport yang menggantikan scrollbar standar, tersedia baik di **Tab Galeri** maupun **Tab Audio**:

```text
+-------------------------------------------------------+-------+
|  [Galeri (Foto & Video)]   [Audio]      [+ Folder]    | 2026  |
+-------------------------------------------------------+   |   |
|  12 Desember 2026                                     | 2025  |
|  +-------+  +-------+  +-------+  +-------+           |  [●]  | <-- Tooltip:
|  | Foto  |  | Video |  | Foto  |  | Foto  |           |   |   |     "Agu 2025"
|  +-------+  +-------+  +-------+  +-------+           | 2024  |
|                                                       |   |   |
|  05 November 2026                                     |   |   |
|  +-------+  +-------+  +-------+  +-------+           | 2023  |
+-------------------------------------------------------+-------+
```

* **Pemetaan Proporsional:** Tinggi track scrubber dipetakan berdasarkan jumlah total item di tab aktif (menggunakan query `SELECT year_month, COUNT(*) FROM media_items WHERE media_type ... GROUP BY year_month ORDER BY year_month DESC`).
* **Hover & Drag Scrubbing:**
  * Saat kursor diarahkan atau digeser (*pointerdown* + *pointermove*) naik turun di track kanan, muncul *floating pill/tooltip* yang menampilkan **Bulan & Tahun** (misal: `Agu 2025`).
  * Saat digeser atau diklik, frontend langsung menghitung *offset index* pertama dari bulan tersebut dan melompat (*jump*) ke baris/item pada tanggal itu tanpa harus memuat seluruh item di antaranya.
  * Setiap kali berhenti menggulir (*debounced 500ms*), posisi indeks dan bulan terakhir disimpan ke tabel `app_state`.

### C. Double-Click External Preview (`tauri-plugin-opener`)
Baik item di **Tab Galeri** (foto/video) maupun **Tab Audio**, setiap kartu/baris memiliki event listener `dblclick`:

1. Frontend memanggil command Rust `open_external(file_path)`.
2. Rust menggunakan `tauri_plugin_opener::OpenerExt::opener(&app).open_path(file_path, None::<&str>)`.
3. Sistem operasi akan otomatis membuka file tersebut menggunakan aplikasi default pilihan pengguna (misalnya **Microsoft Photos** untuk foto, dan **VLC Media Player** untuk video maupun audio).
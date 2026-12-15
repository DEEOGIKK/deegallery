mod backup;
mod db;
mod devices;
mod explorer;
mod ios_explorer;
mod scanner;
mod thumbnailer;

use db::{Bucket, Day, Filter, Folder, Item, Store};
use serde::Serialize;
use std::{collections::HashMap, path::Path};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

const PAGE: i64 = 200;

fn err<E: ToString>(e: E) -> String {
    e.to_string()
}

fn allow_dir(app: &AppHandle, path: &str) {
    let _ = app.asset_protocol_scope().allow_directory(path, true);
}

fn parse_folder(v: Option<&String>) -> Option<i64> {
    v.and_then(|s| s.parse().ok())
}

#[derive(Serialize)]
struct Timeline {
    total: i64,
    buckets: Vec<Bucket>,
    days: Vec<Day>,
}

#[derive(Serialize)]
struct Session {
    state: HashMap<String, String>,
    folders: Vec<Folder>,
    tab: String,
    folder_id: Option<i64>,
    timeline: Timeline,
    items: Vec<Item>,
    items_offset: i64,
    page_size: i64,
}

fn build_timeline(store: &Store, tab: &str, folder: Option<i64>, f: &Filter) -> Result<Timeline, String> {
    let buckets = store.buckets(tab, folder, f).map_err(err)?;
    let total = buckets.iter().map(|b| b.count).sum();
    let days = if tab == "audio" { Vec::new() } else { store.days(tab, folder, f).map_err(err)? };
    Ok(Timeline { total, buckets, days })
}

/// Instant session restore + memicu incremental sync di latar belakang.
#[tauri::command]
async fn init_session(app: AppHandle, store: State<'_, Store>) -> Result<Session, String> {
    let folders = store.list_folders().map_err(err)?;
    for f in &folders {
        allow_dir(&app, &f.path);
        scanner::spawn_scan(app.clone(), f.id, f.path.clone());
    }
    thumbnailer::wake(&app);

    let state = store.get_state().map_err(err)?;
    let tab = match state.get("active_tab").map(|s| s.as_str()) {
        Some("audio") => "audio".to_string(),
        _ => "gallery".to_string(),
    };
    let folder_id = parse_folder(state.get("selected_folder_id"));
    let filter: Filter = state
        .get(&format!("filter_{tab}"))
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let timeline = build_timeline(&store, &tab, folder_id, &filter)?;
    let idx: i64 = state.get("last_scroll_index").and_then(|v| v.parse().ok()).unwrap_or(0);
    let items_offset = (idx.max(0) / PAGE) * PAGE;
    let items = store.items(&tab, folder_id, &filter, items_offset, PAGE).map_err(err)?;

    Ok(Session { state, folders, tab, folder_id, timeline, items, items_offset, page_size: PAGE })
}

#[tauri::command]
async fn list_folders(store: State<'_, Store>) -> Result<Vec<Folder>, String> {
    store.list_folders().map_err(err)
}

#[tauri::command]
async fn add_folders(app: AppHandle, store: State<'_, Store>, paths: Vec<String>, kind: String) -> Result<Vec<Folder>, String> {
    for p in paths {
        if !Path::new(&p).is_dir() {
            continue;
        }
        allow_dir(&app, &p);
        let id = store.add_folder(&p, &kind).map_err(err)?;
        scanner::spawn_scan(app.clone(), id, p);
    }
    store.list_folders().map_err(err)
}

#[tauri::command]
async fn remove_folder(store: State<'_, Store>, id: i64, tab: String) -> Result<Vec<Folder>, String> {
    let thumbs = store.remove_folder(id, &tab).map_err(err)?;
    for t in thumbs {
        let _ = std::fs::remove_file(store.thumb_dir.join(t));
    }
    store.list_folders().map_err(err)
}

#[tauri::command]
async fn day_offset(
    store: State<'_, Store>,
    tab: String,
    folder_id: Option<i64>,
    filter: Option<Filter>,
    date: String,
) -> Result<i64, String> {
    store.day_offset(&tab, folder_id, &filter.unwrap_or_default(), &date).map_err(err)
}

#[tauri::command]
async fn rescan(app: AppHandle, store: State<'_, Store>) -> Result<(), String> {
    for f in store.list_folders().map_err(err)? {
        scanner::spawn_scan(app.clone(), f.id, f.path);
    }
    Ok(())
}

#[tauri::command]
async fn get_timeline(
    store: State<'_, Store>,
    tab: String,
    folder_id: Option<i64>,
    filter: Option<Filter>,
) -> Result<Timeline, String> {
    build_timeline(&store, &tab, folder_id, &filter.unwrap_or_default())
}

#[tauri::command]
async fn get_items(
    store: State<'_, Store>,
    tab: String,
    folder_id: Option<i64>,
    offset: i64,
    limit: i64,
    filter: Option<Filter>,
) -> Result<Vec<Item>, String> {
    store
        .items(&tab, folder_id, &filter.unwrap_or_default(), offset.max(0), limit.clamp(1, 1000))
        .map_err(err)
}

#[tauri::command]
async fn set_state(store: State<'_, Store>, entries: HashMap<String, String>) -> Result<(), String> {
    store.set_state(&entries).map_err(err)
}

#[tauri::command]
async fn open_external(app: AppHandle, store: State<'_, Store>, path: String) -> Result<(), String> {
    if !store.has_path(&path) {
        return Err("file tidak terdaftar di galeri".into());
    }
    app.opener().open_path(path, None::<&str>).map_err(err)
}

#[tauri::command]
async fn set_favorite(store: State<'_, Store>, path: String, fav: bool) -> Result<(), String> {
    if !store.has_path(&path) {
        return Err("file tidak terdaftar di galeri".into());
    }
    store.set_favorite(&path, fav).map_err(err)
}

/// Salin file (bukan path) ke clipboard Windows sehingga bisa di-paste ke aplikasi lain.
#[tauri::command]
async fn copy_file_to_clipboard(app: AppHandle, store: State<'_, Store>, path: String) -> Result<(), String> {
    if !store.has_path(&path) || !Path::new(&path).is_file() {
        return Err("file tidak ditemukan".into());
    }
    #[cfg(windows)]
    {
        let hwnd = app
            .get_webview_window("main")
            .ok_or("jendela utama tidak ditemukan")?
            .hwnd()
            .map_err(err)?
            .0 as usize;
        tauri::async_runtime::spawn_blocking(move || clip::copy_file(hwnd, &path))
            .await
            .map_err(err)?
    }
    #[cfg(not(windows))]
    {
        let _ = (app, path);
        Err("salin file hanya didukung di Windows".into())
    }
}

#[cfg(windows)]
mod clip {
    use std::ffi::c_void;
    use windows::core::w;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};

    const CF_HDROP: u32 = 15;

    unsafe fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
        let h: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()).map_err(|e| e.to_string())?;
        let p = GlobalLock(h);
        if p.is_null() {
            let _ = GlobalFree(h);
            return Err("GlobalLock gagal".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
        let _ = GlobalUnlock(h);
        // Jika berhasil, kepemilikan memori pindah ke sistem.
        match SetClipboardData(format, HANDLE(h.0)) {
            Ok(_) => Ok(()),
            Err(e) => {
                let _ = GlobalFree(h);
                Err(e.to_string())
            }
        }
    }

    pub fn copy_file(hwnd: usize, path: &str) -> Result<(), String> {
        // DROPFILES: pFiles=20, pt=(0,0), fNC=0, fWide=1, lalu path UTF-16 + NUL ganda.
        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(&20u32.to_le_bytes());
        buf.extend_from_slice(&[0u8; 12]);
        buf.extend_from_slice(&1u32.to_le_bytes());
        for u in path.encode_utf16().chain([0u16, 0u16]) {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        let effect = 1u32.to_le_bytes(); // DROPEFFECT_COPY
        unsafe {
            let owner = HWND(hwnd as *mut c_void);
            let mut opened = false;
            for _ in 0..10 {
                if OpenClipboard(owner).is_ok() {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            if !opened {
                return Err("clipboard sedang dipakai aplikasi lain".into());
            }
            let r = (|| {
                EmptyClipboard().map_err(|e| e.to_string())?;
                put(CF_HDROP, &buf)?;
                let fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
                if fmt != 0 {
                    let _ = put(fmt, &effect);
                }
                Ok(())
            })();
            let _ = CloseClipboard();
            r
        }
    }
}

/// Frontend melaporkan id item yang sedang terlihat; thumbnail-nya dikerjakan lebih dulu.
#[tauri::command]
async fn prioritize(app: AppHandle, store: State<'_, Store>, ids: Vec<i64>) -> Result<(), String> {
    store.set_priority(ids);
    thumbnailer::wake(&app);
    Ok(())
}

#[tauri::command]
async fn open_profile(app: AppHandle) -> Result<(), String> {
    app.opener()
        .open_url("https://www.instagram.com/GDeeOgikk/", None::<&str>)
        .map_err(err)
}

// ---------- External Import & Backup ----------
#[derive(Serialize, Clone)]
struct ExtBatch {
    scan_id: u64,
    device_id: String,
    items: Vec<db::ExtItem>,
}

#[derive(Serialize, Clone)]
struct ExtScanDone {
    scan_id: u64,
    device_id: String,
    total: usize,
    error: Option<String>,
}

#[tauri::command]
async fn list_external_devices(app: AppHandle) -> Result<Vec<devices::DeviceInfo>, String> {
    let busy = backup::is_active(&app);
    tauri::async_runtime::spawn_blocking(move || devices::list(busy)).await.map_err(err)?
}

/// scan_id dibuat frontend (naik terus); scan lama otomatis berhenti saat scan baru dimulai.
#[tauri::command]
async fn scan_external_device(app: AppHandle, device_id: String, scan_id: u64) -> Result<(), String> {
    // Selama transfer berjalan, scan (antrean WPD tunggal) akan menahan penyalinan -> tunda sampai selesai.
    if backup::is_active(&app) {
        return Err("DEFER: backup sedang berjalan, pemindaian ditunda".into());
    }
    let ctl = devices::begin_scan(scan_id, &device_id);
    tauri::async_runtime::spawn_blocking(move || {
        let (a, dev) = (app.clone(), device_id.clone());
        let cb: devices::OnBatch = Box::new(move |items| {
            let _ = a.emit("external://batch-items", ExtBatch { scan_id, device_id: dev.clone(), items });
        });
        let (total, error) = match devices::scan(&device_id, scan_id, &ctl, cb) {
            Ok(n) => (n, None),
            Err(e) => (0, Some(e)),
        };
        devices::end_scan(&device_id, scan_id);
        let _ = app.emit("external://scan-done", ExtScanDone { scan_id, device_id, total, error });
    });
    Ok(())
}

#[derive(Serialize, Clone)]
struct ExtPaused {
    device_id: String,
    paused: bool,
}

/// Jeda pemindaian media (worker tidur di Condvar, tidak memakai CPU). Explorer tetap bisa dipakai.
#[tauri::command]
async fn pause_external_scan(app: AppHandle, device_id: String) -> Result<(), String> {
    if devices::set_paused(&device_id, true) {
        let _ = app.emit("external://scan-paused", ExtPaused { device_id, paused: true });
    }
    Ok(())
}

#[tauri::command]
async fn resume_external_scan(app: AppHandle, device_id: String) -> Result<(), String> {
    if devices::set_paused(&device_id, false) {
        let _ = app.emit("external://scan-paused", ExtPaused { device_id, paused: false });
    }
    Ok(())
}

/// Hanya dipanggil saat ganti perangkat / menutup aplikasi. Pindah sub-tab TIDAK boleh memanggil ini.
#[tauri::command]
async fn cancel_external_scan(device_id: String) -> Result<(), String> {
    devices::cancel_scan(&device_id);
    Ok(())
}

// ---------- Explorer (iOS File Sharing / USB / MTP) ----------
#[tauri::command]
async fn explorer_list_roots(device_id: String) -> Result<Vec<explorer::Root>, String> {
    tauri::async_runtime::spawn_blocking(move || explorer::list_roots(&device_id)).await.map_err(err)?
}

#[tauri::command]
async fn explorer_list_dir(device_id: String, root_id: String, path: String) -> Result<Vec<explorer::Entry>, String> {
    tauri::async_runtime::spawn_blocking(move || explorer::list_dir(&device_id, &root_id, &path)).await.map_err(err)?
}

#[tauri::command]
async fn explorer_export_to_pc(
    app: AppHandle,
    device_id: String,
    root_id: String,
    items: Vec<explorer::Sel>,
    dest_dir: String,
) -> Result<explorer::Summary, String> {
    tauri::async_runtime::spawn_blocking(move || explorer::export(&app, &device_id, &root_id, items, &dest_dir))
        .await
        .map_err(err)?
}

#[tauri::command]
async fn explorer_import_from_pc(
    app: AppHandle,
    device_id: String,
    root_id: String,
    local_paths: Vec<String>,
    remote_dir: String,
) -> Result<explorer::Summary, String> {
    tauri::async_runtime::spawn_blocking(move || explorer::import(&app, &device_id, &root_id, local_paths, &remote_dir))
        .await
        .map_err(err)?
}

#[tauri::command]
async fn explorer_mkdir(device_id: String, root_id: String, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || explorer::mkdir(&device_id, &root_id, &path)).await.map_err(err)?
}

#[tauri::command]
async fn explorer_delete(device_id: String, root_id: String, paths: Vec<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || explorer::delete(&device_id, &root_id, paths)).await.map_err(err)?
}

#[tauri::command]
async fn explorer_cancel_transfer() -> Result<(), String> {
    explorer::cancel_transfer();
    Ok(())
}

#[tauri::command]
async fn explorer_thumb(
    store: State<'_, Store>,
    device_id: String,
    root_id: String,
    path: String,
    size: u64,
) -> Result<Option<String>, String> {
    let dir = store.thumb_dir.join("ext");
    tauri::async_runtime::spawn_blocking(move || explorer::thumb(&dir, &device_id, &root_id, &path, size))
        .await
        .map_err(err)?
}

#[tauri::command]
async fn explorer_open_file(
    app: AppHandle,
    store: State<'_, Store>,
    device_id: String,
    root_id: String,
    path: String,
    name: String,
) -> Result<(), String> {
    let dir = store.thumb_dir.join("ext");
    let p = tauri::async_runtime::spawn_blocking(move || explorer::open_path(&dir, &device_id, &root_id, &path, &name))
        .await
        .map_err(err)??;
    app.opener().open_path(p, None::<&str>).map_err(err)
}

#[tauri::command]
async fn get_external_thumb(store: State<'_, Store>, device_id: String, source_id: String) -> Result<Option<String>, String> {
    let dir = store.thumb_dir.join("ext");
    tauri::async_runtime::spawn_blocking(move || devices::thumb(&device_id, &source_id, &dir))
        .await
        .map_err(err)
}

/// Buka file dari perangkat di aplikasi eksternal bawaan sistem.
/// USB: langsung dari path aslinya. MTP: disalin dulu ke cache sementara (dibersihkan saat aplikasi dibuka lagi).
#[tauri::command]
async fn open_external_device_file(
    app: AppHandle,
    store: State<'_, Store>,
    device_id: String,
    source_id: String,
    file_name: String,
) -> Result<(), String> {
    let dir = store.thumb_dir.join("ext");
    let path = tauri::async_runtime::spawn_blocking(move || devices::preview(&device_id, &source_id, &file_name, &dir))
        .await
        .map_err(err)??;
    app.opener().open_path(path, None::<&str>).map_err(err)
}

/// Daftar item perangkat yang sudah ada di backup (untuk ikon penanda di kartu media).
#[tauri::command]
async fn get_backed_up(store: State<'_, Store>, device_id: String) -> Result<db::BackedUp, String> {
    store.backed_up(&device_id).map_err(err)
}

#[tauri::command]
async fn start_backup(
    app: AppHandle,
    device_id: String,
    device_name: String,
    dest_dir: String,
    items: Vec<db::ExtItem>,
) -> Result<i64, String> {
    tauri::async_runtime::spawn_blocking(move || backup::start(&app, device_id, device_name, dest_dir, items))
        .await
        .map_err(err)?
}

#[tauri::command]
async fn pause_backup(app: AppHandle, job_id: i64) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || backup::pause(&app, Some(job_id))).await.map_err(err)?
}

/// Dipanggil saat aplikasi akan ditutup: jeda job aktif apa pun dan tunggu sampai aman.
#[tauri::command]
async fn pause_active_backup(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || backup::pause(&app, None)).await.map_err(err)?
}

#[tauri::command]
async fn resume_backup(app: AppHandle, job_id: i64) -> Result<(), String> {
    backup::resume(&app, job_id)
}

#[tauri::command]
async fn cancel_backup(app: AppHandle, job_id: i64) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || backup::cancel(&app, job_id)).await.map_err(err)?
}

#[tauri::command]
async fn get_pending_backup_job(app: AppHandle) -> Result<Option<db::BackupJob>, String> {
    backup::pending(&app)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init()) // wajib sebelum persisted_scope
        .plugin(tauri_plugin_persisted_scope::init())
        .setup(|app| {
            let data = app.path().app_data_dir()?;
            let thumbs = app.path().app_cache_dir()?.join("thumbnails");
            std::fs::create_dir_all(&data)?;
            std::fs::create_dir_all(&thumbs)?;
            let store = Store::open(&data.join("gallery.db"), thumbs)?;
            let _ = store.pause_stale_jobs();
            let _ = std::fs::remove_dir_all(store.thumb_dir.join("ext"));
            app.manage(store);
            app.manage(backup::Backup::default());
            thumbnailer::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            init_session,
            list_folders,
            add_folders,
            remove_folder,
            rescan,
            get_timeline,
            get_items,
            day_offset,
            set_state,
            open_external,
            set_favorite,
            copy_file_to_clipboard,
            open_profile,
            prioritize,
            list_external_devices,
            scan_external_device,
            pause_external_scan,
            resume_external_scan,
            cancel_external_scan,
            explorer_list_roots,
            explorer_list_dir,
            explorer_export_to_pc,
            explorer_import_from_pc,
            explorer_mkdir,
            explorer_delete,
            explorer_cancel_transfer,
            explorer_thumb,
            explorer_open_file,
            get_external_thumb,
            open_external_device_file,
            get_backed_up,
            start_backup,
            pause_backup,
            pause_active_backup,
            resume_backup,
            cancel_backup,
            get_pending_backup_job
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

mod db;
mod scanner;
mod thumbnailer;

use db::{Bucket, Day, Filter, Folder, Item, Store};
use serde::Serialize;
use std::{collections::HashMap, path::Path};
use tauri::{AppHandle, Manager, State};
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
async fn add_folders(app: AppHandle, store: State<'_, Store>, paths: Vec<String>) -> Result<Vec<Folder>, String> {
    for p in paths {
        if !Path::new(&p).is_dir() {
            continue;
        }
        allow_dir(&app, &p);
        let id = store.add_folder(&p).map_err(err)?;
        scanner::spawn_scan(app.clone(), id, p);
    }
    store.list_folders().map_err(err)
}

#[tauri::command]
async fn remove_folder(store: State<'_, Store>, id: i64) -> Result<Vec<Folder>, String> {
    let thumbs = store.remove_folder(id).map_err(err)?;
    for t in thumbs {
        let _ = std::fs::remove_file(store.thumb_dir.join(t));
    }
    store.list_folders().map_err(err)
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
            app.manage(store);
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
            set_state,
            open_external,
            open_profile,
            prioritize
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

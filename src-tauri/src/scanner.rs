use crate::{
    db::{NewItem, Store},
    thumbnailer,
};
use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};
use serde::Serialize;
use std::{collections::HashSet, fs, io::BufReader, path::Path, time::UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use walkdir::WalkDir;

const PHOTO: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "heic"];
const VIDEO: &[&str] = &["mp4", "mkv", "mov", "webm", "avi"];
const AUDIO: &[&str] = &["mp3", "flac", "wav", "m4a", "ogg", "aac"];
const BATCH: usize = 100;

#[derive(Serialize, Clone)]
struct BatchAdded {
    folder_id: i64,
    added_total: usize,
    batch: usize,
}

#[derive(Serialize, Clone)]
struct ScanDone {
    folder_id: i64,
    added: usize,
    removed: usize,
    skipped: bool,
}

pub fn classify(ext: &str) -> Option<&'static str> {
    if PHOTO.contains(&ext) {
        Some("photo")
    } else if VIDEO.contains(&ext) {
        Some("video")
    } else if AUDIO.contains(&ext) {
        Some("audio")
    } else {
        None
    }
}

pub fn exif_time(path: &Path) -> Option<i64> {
    let file = fs::File::open(path).ok()?;
    let mut rd = BufReader::new(file);
    let exif = exif::Reader::new().read_from_container(&mut rd).ok()?;
    let f = exif
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .or_else(|| exif.get_field(exif::Tag::DateTime, exif::In::PRIMARY))?;
    let s = f.display_value().to_string();
    let s = s.trim_matches('"');
    let dt = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S"))
        .ok()?;
    let ts = Local.from_local_datetime(&dt).single()?.timestamp();
    if ts > 0 { Some(ts) } else { None }
}

/// Tanggal dari nama file kamera/WA/screenshot: IMG_20241231_153012.jpg, VID-20241231-WA0001.mp4,
/// PXL_20241231_..., Screenshot_2024-12-31-15-30-12.png, 2024-12-31 15.30.45.mp4. Tanpa jam -> 12:00 lokal.
pub fn name_date(name: &str) -> Option<i64> {
    let b = name.as_bytes();
    let dig = |i: usize| b.get(i).map_or(false, |c| c.is_ascii_digit());
    let num = |i: usize, n: usize| -> Option<u32> {
        if (i..i + n).all(|k| dig(k)) {
            std::str::from_utf8(&b[i..i + n]).ok()?.parse().ok()
        } else {
            None
        }
    };
    let is_sep = |c: u8| matches!(c, b'-' | b'_' | b'.');
    for i in 0..b.len() {
        if i > 0 && dig(i - 1) {
            continue;
        }
        let Some(y) = num(i, 4) else { continue };
        if !(1990..=2100).contains(&y) {
            continue;
        }
        let (m, d, end) = if let (Some(m), Some(d)) = (num(i + 4, 2), num(i + 6, 2)) {
            (m, d, i + 8)
        } else if b.get(i + 4).map_or(false, |&c| is_sep(c)) && b.get(i + 7) == b.get(i + 4) {
            match (num(i + 5, 2), num(i + 8, 2)) {
                (Some(m), Some(d)) => (m, d, i + 10),
                _ => continue,
            }
        } else {
            continue;
        };
        if dig(end) {
            continue; // bagian dari angka yang lebih panjang (mis. epoch)
        }
        let Some(date) = NaiveDate::from_ymd_opt(y as i32, m, d) else { continue };
        let mut t = (12u32, 0u32, 0u32);
        if end < b.len() && (is_sep(b[end]) || b[end] == b'T' || b[end] == b' ') {
            let j = end + 1;
            if let (Some(h), Some(mi), Some(s)) = (num(j, 2), num(j + 2, 2), num(j + 4, 2)) {
                if h < 24 && mi < 60 && s < 60 {
                    t = (h, mi, s);
                }
            } else if let (Some(h), Some(mi), Some(s)) = (num(j, 2), num(j + 3, 2), num(j + 6, 2)) {
                if b.get(j + 2) == b.get(j + 5) && h < 24 && mi < 60 && s < 60 {
                    t = (h, mi, s);
                }
            }
        }
        let Some(dt) = date.and_hms_opt(t.0, t.1, t.2) else { continue };
        let Some(ts) = Local.from_local_datetime(&dt).earliest().map(|x| x.timestamp()) else { continue };
        if ts > 0 {
            return Some(ts);
        }
    }
    None
}

pub fn month_day(ts: i64) -> (String, String) {
    let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0)
        .unwrap_or_default()
        .with_timezone(&Local);
    (dt.format("%Y-%m").to_string(), dt.format("%Y-%m-%d").to_string())
}

pub fn spawn_scan(app: AppHandle, folder_id: i64, root: String) {
    std::thread::spawn(move || scan(&app, folder_id, &root));
}

fn scan(app: &AppHandle, folder_id: i64, root: &str) {
    let store = app.state::<Store>();
    let root_path = Path::new(root);

    if !root_path.exists() {
        let _ = app.emit("media://scan-done", ScanDone { folder_id, added: 0, removed: 0, skipped: true });
        return;
    }

    let fkind = store.folder_kind(folder_id);
    let existing = store.existing_paths(folder_id).unwrap_or_default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut batch: Vec<NewItem> = Vec::with_capacity(BATCH);
    let mut added = 0usize;

    let flush = |batch: &mut Vec<NewItem>, added: &mut usize| {
        if batch.is_empty() {
            return;
        }
        let n = store.insert_batch(batch).unwrap_or(0);
        *added += n;
        batch.clear();
        let _ = app.emit("media://batch-added", BatchAdded { folder_id, added_total: *added, batch: n });
        thumbnailer::wake(app);
    };

    for entry in WalkDir::new(root_path).follow_links(false).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some(e) => e.to_lowercase(),
            None => continue,
        };
        let Some(kind) = classify(&ext) else { continue };
        // Daftar galeri & audio dipisah: folder 'gallery' hanya foto/video, folder 'audio' hanya audio.
        if (fkind == "gallery" && kind == "audio") || (fkind == "audio" && kind != "audio") {
            continue;
        }
        let p = path.to_string_lossy().to_string();
        seen.insert(p.clone());
        if existing.contains_key(&p) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let taken_at = if kind == "photo" { exif_time(path).unwrap_or(modified) } else { modified };
        let (year_month, date_group) = month_day(taken_at);

        batch.push(NewItem {
            folder_id,
            file_path: p,
            file_name: entry.file_name().to_string_lossy().to_string(),
            media_type: kind,
            extension: ext,
            file_size: meta.len() as i64,
            taken_at,
            year_month,
            date_group,
        });
        if batch.len() >= BATCH {
            flush(&mut batch, &mut added);
        }
    }
    flush(&mut batch, &mut added);

    // Incremental sync: file yang sudah dihapus dari disk
    let mut removed = 0usize;
    if root_path.exists() {
        let mut ids = Vec::new();
        let mut thumbs = Vec::new();
        for (path, (id, thumb)) in &existing {
            if !seen.contains(path) {
                ids.push(*id);
                if let Some(t) = thumb {
                    if !t.is_empty() {
                        thumbs.push(t.clone());
                    }
                }
            }
        }
        if !ids.is_empty() && store.delete_items(&ids).is_ok() {
            removed = ids.len();
            for t in thumbs {
                let _ = fs::remove_file(store.thumb_dir.join(t));
            }
        }
    }

    let _ = store.touch_scanned(folder_id);
    thumbnailer::wake(app);
    let _ = app.emit("media://scan-done", ScanDone { folder_id, added, removed, skipped: false });
}

//! Transfer engine: copy atomik (.part -> rename), anti-double, pause/resume lintas sesi.
use crate::{
    db::{BackupJob, ExtItem, Store},
    devices::{self, CopyEnd, Ctl},
    scanner,
};
use chrono::{Datelike, Local, NaiveDate};
use serde::Serialize;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager};

struct Active {
    job_id: i64,
    pause: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct Backup {
    active: Mutex<Option<Active>>,
}

/// Ada transfer yang sedang berjalan? (dipakai untuk menunda scan perangkat lain & mencegah antrean WPD tersumbat)
pub fn is_active(app: &AppHandle) -> bool {
    app.state::<Backup>().active.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

fn err<E: ToString>(e: E) -> String {
    e.to_string()
}

// ---------------------------------------------------------------- path tujuan
fn sanitize(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let n = n.trim().trim_end_matches('.').to_string();
    if n.is_empty() { "file".into() } else { n }
}

fn days_in_month(y: i32, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    NaiveDate::from_ymd_opt(ny, nm, 1)
        .and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(30)
}

/// split=false -> `file`; split=true -> `YYYY-MM/DD-DD/file` (kelompok 7 hari: 01-07, 08-14, 15-21, 22-28, 29-akhir).
pub fn compute_dest_rel_path(file_name: &str, taken_at: i64, split: bool) -> String {
    let name = sanitize(file_name);
    if !split {
        return name;
    }
    // Folder SELALU dari tanggal media (bukan tanggal backup). Bila tanggal tidak diketahui, coba dari nama file.
    let taken_at = if taken_at > 0 { taken_at } else { scanner::name_date(file_name).unwrap_or(0) };
    if taken_at <= 0 {
        return format!("Tanpa Tanggal/{name}");
    }
    let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(taken_at, 0)
        .unwrap_or_default()
        .with_timezone(&Local);
    let (y, m, d) = (dt.year(), dt.month(), dt.day());
    let bucket = (d - 1) / 7;
    let start = bucket * 7 + 1;
    let end = (start + 6).min(days_in_month(y, m));
    format!("{y:04}-{m:02}/{start:02}-{end:02}/{name}")
}

// ---------------------------------------------------------------- anti-double
enum Plan {
    Skip,
    Write(PathBuf),
}

fn mtime(p: &Path) -> Option<i64> {
    fs::metadata(p).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

fn suffixed(base: &Path, n: u32) -> PathBuf {
    let stem = base.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let name = match base.extension() {
        Some(e) => format!("{stem} ({n}).{}", e.to_string_lossy()),
        None => format!("{stem} ({n})"),
    };
    base.with_file_name(name)
}

fn part_path(target: &Path) -> PathBuf {
    let mut o: OsString = target.as_os_str().to_owned();
    o.push(".part");
    PathBuf::from(o)
}

fn plan(dest: &Path, rel: &str, size: i64, taken_at: i64, file_name: &str) -> Plan {
    let base = dest.join(rel);
    // iPhone: HEIC ditranskode ke JPG saat disalin -> anggap sudah ada bila JPG sama (timestamp +-5 dtk)
    if file_name.to_lowercase().ends_with(".heic") {
        if let (Some(parent), Some(stem)) = (base.parent(), base.file_stem()) {
            let stem = stem.to_string_lossy().to_string();
            for ext in ["jpg", "jpeg"] {
                let cand = parent.join(format!("{stem}.{ext}"));
                if cand.is_file() && mtime(&cand).map(|t| (t - taken_at).abs() <= 5).unwrap_or(false) {
                    return Plan::Skip;
                }
            }
        }
    }
    // Nama sama + ukuran sama -> sudah ter-backup. Nama sama tapi ukuran beda -> jangan timpa, pakai " (n)".
    let mut n = 0u32;
    loop {
        let cand = if n == 0 { base.clone() } else { suffixed(&base, n) };
        match fs::metadata(&cand) {
            Ok(md) if md.is_file() => {
                if md.len() as i64 == size {
                    return Plan::Skip;
                }
                n += 1;
                if n > 999 {
                    return Plan::Write(cand);
                }
            }
            _ => return Plan::Write(cand),
        }
    }
}

// ---------------------------------------------------------------- progres
#[derive(Serialize, Clone)]
struct Payload {
    job_id: i64,
    status: String,
    device_name: String,
    file: String,
    done_files: i64,
    total_files: i64,
    done_bytes: i64,
    total_bytes: i64,
    skipped: i64,
    errors: i64,
    speed: f64,
}

struct Prog {
    job_id: i64,
    device_name: String,
    file: String,
    done_files: i64,
    total_files: i64,
    done_bytes: i64,
    total_bytes: i64,
    cur: u64,
    moved: u64,
    skipped: i64,
    errors: i64,
    last_emit: Instant,
    win_t: Instant,
    win_b: u64,
    speed: f64,
}

impl Prog {
    fn payload(&self, status: &str) -> Payload {
        Payload {
            job_id: self.job_id,
            status: status.into(),
            device_name: self.device_name.clone(),
            file: self.file.clone(),
            done_files: self.done_files,
            total_files: self.total_files,
            done_bytes: (self.done_bytes + self.cur as i64).min(self.total_bytes.max(self.done_bytes)),
            total_bytes: self.total_bytes,
            skipped: self.skipped,
            errors: self.errors,
            speed: self.speed,
        }
    }
}

fn lock(p: &Arc<Mutex<Prog>>) -> std::sync::MutexGuard<'_, Prog> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit(app: &AppHandle, p: &Prog, event: &str, status: &str) {
    let _ = app.emit(event, p.payload(status));
}

// ---------------------------------------------------------------- start / resume / pause / cancel
pub fn start(
    app: &AppHandle,
    device_id: String,
    device_name: String,
    dest_dir: String,
    items: Vec<ExtItem>,
) -> Result<i64, String> {
    let store = app.state::<Store>();
    let b = app.state::<Backup>();
    if b.active.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return Err("Masih ada transfer yang berjalan".into());
    }
    if store.find_resumable_job().map_err(err)?.is_some() {
        return Err("Ada transfer tertunda — lanjutkan atau batalkan dulu".into());
    }
    if items.is_empty() {
        return Err("Tidak ada file yang dipilih".into());
    }
    fs::create_dir_all(&dest_dir).map_err(err)?;
    let split = store
        .get_state()
        .map_err(err)?
        .get("backup_split_folders")
        .map(|v| v != "0")
        .unwrap_or(true);
    let rows: Vec<(ExtItem, String)> = items
        .into_iter()
        .map(|it| {
            let rel = compute_dest_rel_path(&it.file_name, it.taken_at, split);
            (it, rel)
        })
        .collect();
    let id = store.create_job(&device_id, &device_name, &dest_dir, split, &rows).map_err(err)?;
    launch(app, id)?;
    Ok(id)
}

pub fn resume(app: &AppHandle, job_id: i64) -> Result<(), String> {
    let store = app.state::<Store>();
    let job = store.job(job_id).map_err(err)?.ok_or("job tidak ditemukan")?;
    if job.status != "paused" {
        return Err("job tidak dalam keadaan tertunda".into());
    }
    store.reset_job_errors(job_id).map_err(err)?;
    store.set_job_status(job_id, "running").map_err(err)?;
    launch(app, job_id)
}

fn launch(app: &AppHandle, job_id: i64) -> Result<(), String> {
    let pause = Arc::new(AtomicBool::new(false));
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let b = app.state::<Backup>();
        let mut g = b.active.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() {
            return Err("Masih ada transfer yang berjalan".into());
        }
        *g = Some(Active { job_id, pause: pause.clone(), cancel: cancel.clone() });
    }
    let a = app.clone();
    std::thread::spawn(move || run(a, job_id, pause, cancel));
    Ok(())
}

fn wait_idle(app: &AppHandle) {
    let b = app.state::<Backup>();
    for _ in 0..200 {
        if b.active.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// job_id = None -> jeda job aktif apa pun (dipakai saat aplikasi ditutup). Menunggu chunk berjalan berhenti.
pub fn pause(app: &AppHandle, job_id: Option<i64>) -> Result<(), String> {
    {
        let b = app.state::<Backup>();
        let g = b.active.lock().unwrap_or_else(|e| e.into_inner());
        match &*g {
            Some(a) if job_id.map_or(true, |j| j == a.job_id) => a.pause.store(true, Ordering::SeqCst),
            _ => return Ok(()),
        }
    }
    wait_idle(app);
    Ok(())
}

pub fn cancel(app: &AppHandle, job_id: i64) -> Result<(), String> {
    let is_active = {
        let b = app.state::<Backup>();
        let g = b.active.lock().unwrap_or_else(|e| e.into_inner());
        match &*g {
            Some(a) if a.job_id == job_id => {
                a.cancel.store(true, Ordering::SeqCst);
                true
            }
            _ => false,
        }
    };
    if is_active {
        wait_idle(app);
        return Ok(());
    }
    // job tertunda (mis. dari sesi sebelumnya): bersihkan sisa .part, file 'done' dipertahankan
    let store = app.state::<Store>();
    if let Some(job) = store.job(job_id).map_err(err)? {
        for rel in store.pending_rels(job_id).map_err(err)? {
            let _ = fs::remove_file(part_path(&Path::new(&job.dest_dir).join(rel)));
        }
        store.set_job_status(job_id, "cancelled").map_err(err)?;
        let _ = app.emit(
            "backup://state",
            Payload {
                job_id,
                status: "cancelled".into(),
                device_name: job.device_name,
                file: String::new(),
                done_files: job.done_files,
                total_files: job.total_files,
                done_bytes: job.done_bytes,
                total_bytes: job.total_bytes,
                skipped: 0,
                errors: 0,
                speed: 0.0,
            },
        );
    }
    Ok(())
}

/// Job terakhir yang berjalan/tertunda (untuk banner & panel progres).
pub fn pending(app: &AppHandle) -> Result<Option<BackupJob>, String> {
    app.state::<Store>().find_resumable_job().map_err(err)
}

// ---------------------------------------------------------------- worker
fn run(app: AppHandle, job_id: i64, pause: Arc<AtomicBool>, cancel: Arc<AtomicBool>) {
    let store = app.state::<Store>();
    let Ok(Some(job)) = store.job(job_id) else {
        *app.state::<Backup>().active.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return;
    };
    let dest = PathBuf::from(&job.dest_dir);
    let (sk, er) = store.job_counts(job_id).unwrap_or((0, 0));
    let prog = Arc::new(Mutex::new(Prog {
        job_id,
        device_name: job.device_name.clone(),
        file: String::new(),
        done_files: job.done_files,
        total_files: job.total_files,
        done_bytes: job.done_bytes,
        total_bytes: job.total_bytes,
        cur: 0,
        moved: 0,
        skipped: sk,
        errors: er,
        last_emit: Instant::now() - Duration::from_secs(1),
        win_t: Instant::now(),
        win_b: 0,
        speed: 0.0,
    }));
    let ctl = Ctl { pause: pause.clone(), cancel: cancel.clone() };
    let mut consecutive_err = 0;

    let final_status: &str = loop {
        if cancel.load(Ordering::SeqCst) {
            break "cancelled";
        }
        if pause.load(Ordering::SeqCst) {
            break "paused";
        }
        let it = match store.next_pending_item(job_id) {
            Ok(Some(it)) => it,
            Ok(None) => break "completed",
            Err(_) => break "paused",
        };
        {
            let mut p = lock(&prog);
            p.file = it.file_name.clone();
            p.cur = 0;
            emit(&app, &p, "backup://progress", "running");
        }
        match plan(&dest, &it.dest_rel_path, it.file_size, it.taken_at, &it.file_name) {
            Plan::Skip => {
                let _ = store.finish_item(it.id, "skipped", None);
                let _ = store.bump_job(job_id, 1, it.file_size);
                let mut p = lock(&prog);
                p.skipped += 1;
                p.done_files += 1;
                p.done_bytes += it.file_size;
                consecutive_err = 0;
            }
            Plan::Write(target) => {
                let part = part_path(&target);
                let cb_prog = prog.clone();
                let cb_app = app.clone();
                let on_bytes: devices::OnBytes = Box::new(move |n| {
                    let mut p = cb_prog.lock().unwrap_or_else(|e| e.into_inner());
                    p.cur += n;
                    p.moved += n;
                    if p.win_t.elapsed() >= Duration::from_secs(1) {
                        p.speed = (p.moved - p.win_b) as f64 / p.win_t.elapsed().as_secs_f64();
                        p.win_t = Instant::now();
                        p.win_b = p.moved;
                    }
                    if p.last_emit.elapsed() >= Duration::from_millis(150) {
                        p.last_emit = Instant::now();
                        emit(&cb_app, &p, "backup://progress", "running");
                    }
                });
                match devices::copy(&job.device_id, &it.source_id, &part, &ctl, on_bytes) {
                    Ok(CopyEnd::Done) => {
                        // pertahankan tanggal asli file, lalu rename atomik
                        if it.taken_at > 0 {
                            if let Ok(f) = fs::OpenOptions::new().write(true).open(&part) {
                                let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(it.taken_at as u64));
                            }
                        }
                        match fs::rename(&part, &target) {
                            Ok(_) => {
                                let _ = store.finish_item(it.id, "done", None);
                                let _ = store.bump_job(job_id, 1, it.file_size);
                                let mut p = lock(&prog);
                                p.done_files += 1;
                                p.done_bytes += it.file_size;
                                p.cur = 0;
                                consecutive_err = 0;
                            }
                            Err(e) => {
                                let _ = fs::remove_file(&part);
                                let _ = store.finish_item(it.id, "error", Some(&e.to_string()));
                                lock(&prog).errors += 1;
                                consecutive_err += 1;
                            }
                        }
                    }
                    Ok(CopyEnd::Paused) => break "paused", // item tetap 'pending'
                    Ok(CopyEnd::Cancelled) => {
                        let _ = fs::remove_file(&part);
                        break "cancelled";
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&part);
                        let _ = store.finish_item(it.id, "error", Some(&e));
                        let mut p = lock(&prog);
                        p.errors += 1;
                        p.cur = 0;
                        consecutive_err += 1;
                    }
                }
                if consecutive_err >= 3 {
                    break "paused"; // kemungkinan kabel terlepas / HP terkunci: tunggu dilanjutkan manual
                }
            }
        }
        let p = lock(&prog);
        emit(&app, &p, "backup://progress", "running");
    };

    let _ = store.set_job_status(job_id, final_status);
    {
        let mut p = lock(&prog);
        p.cur = 0;
        p.speed = 0.0;
        emit(&app, &p, "backup://state", final_status);
    }

    if final_status == "completed" {
        let auto = store.get_state().ok().and_then(|s| s.get("backup_auto_index").cloned()).map(|v| v != "0").unwrap_or(true);
        if auto && dest.is_dir() {
            let _ = app.asset_protocol_scope().allow_directory(&job.dest_dir, true);
            if let Ok(id) = store.add_folder(&job.dest_dir, "both") {
                scanner::spawn_scan(app.clone(), id, job.dest_dir.clone());
            }
        }
    }
    *app.state::<Backup>().active.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = SystemTime::now();
}

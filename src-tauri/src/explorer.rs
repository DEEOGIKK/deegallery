//! Backend Explorer terpadu: iOS App File Sharing, flashdisk (USB), dan MTP Android.
//! Path entri bersifat "opak" bagi frontend: iOS = path AFC ("/Movies"), USB = path Windows, MTP = Object ID WPD.
//! MTP saat ini baca-saja (handle WPD dibuka GENERIC_READ): list + Simpan ke PC; tulis/hapus ditolak dengan pesan jelas.
use crate::{
    devices::{self, CopyEnd, Ctl, OnBytes, IOS, MTP, USB},
    ios_explorer::{self as ios, Afc},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter};
use walkdir::WalkDir;

#[derive(Serialize, Clone)]
pub struct Root {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
}

#[derive(Serialize, Clone, Default)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_at: i64,
}

/// Item terpilih di UI yang akan disimpan ke PC.
#[derive(Deserialize)]
pub struct Sel {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    #[serde(default)]
    pub size: u64,
}

#[derive(Serialize, Default)]
pub struct Summary {
    pub files: usize,
    pub skipped: usize,
    pub errors: usize,
    pub cancelled: bool,
    pub last_error: Option<String>,
}

fn s<E: ToString>(e: E) -> String {
    e.to_string()
}

enum Kind {
    Ios(String),
    Usb(String),
    Mtp(String),
}

fn kind(dev: &str) -> Result<Kind, String> {
    if let Some(x) = dev.strip_prefix(IOS) {
        Ok(Kind::Ios(x.to_string()))
    } else if let Some(x) = dev.strip_prefix(USB) {
        Ok(Kind::Usb(x.to_string()))
    } else if let Some(x) = dev.strip_prefix(MTP) {
        Ok(Kind::Mtp(x.to_string()))
    } else {
        Err("id perangkat tidak dikenal".into())
    }
}

fn usb_check(root: &str, path: &str) -> Result<(), String> {
    if Path::new(path).components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("path tidak valid".into());
    }
    if !path.to_lowercase().starts_with(&root.to_lowercase()) {
        return Err("path di luar perangkat".into());
    }
    Ok(())
}

fn safe(n: &str) -> String {
    let r: String = n.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 32 { '_' } else { c }).collect();
    let r = r.trim().trim_end_matches('.').to_string();
    if r.is_empty() { "_".into() } else { r }
}

const MTP_RO: &str = "Perangkat MTP hanya mendukung baca & Simpan ke PC (tulis/hapus belum didukung).";

// ---------------------------------------------------------------- jelajah
pub fn list_roots(dev: &str) -> Result<Vec<Root>, String> {
    match kind(dev)? {
        Kind::Ios(u) => ios::list_apps(&u),
        Kind::Usb(root) => Ok(vec![Root { id: root.clone(), name: root, icon: None }]),
        Kind::Mtp(id) => devices::mtp_roots(&id),
    }
}

fn list_with(k: &Kind, root: &str, afc: &mut Option<Afc>, path: &str) -> Result<Vec<Entry>, String> {
    match k {
        Kind::Ios(_) => ios::list_entries(afc.as_mut().ok_or("sesi iOS belum dibuka")?, path),
        Kind::Usb(r) => {
            let p = if path.is_empty() { root } else { path };
            usb_check(r, p)?;
            let mut v = Vec::new();
            for e in fs::read_dir(p).map_err(s)?.filter_map(|e| e.ok()) {
                let Ok(m) = e.metadata() else { continue };
                let modified_at = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                v.push(Entry {
                    name: e.file_name().to_string_lossy().to_string(),
                    path: e.path().to_string_lossy().to_string(),
                    is_dir: m.is_dir(),
                    size: if m.is_dir() { 0 } else { m.len() },
                    modified_at,
                });
            }
            Ok(v)
        }
        Kind::Mtp(id) => devices::mtp_list(id, if path.is_empty() { root } else { path }),
    }
}

pub fn list_dir(dev: &str, root: &str, path: &str) -> Result<Vec<Entry>, String> {
    let k = kind(dev)?;
    let mut afc = match &k {
        Kind::Ios(u) => Some(Afc::app(u, root)?),
        _ => None,
    };
    let mut v = list_with(&k, root, &mut afc, path)?;
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(v)
}

pub fn mkdir(dev: &str, root: &str, path: &str) -> Result<(), String> {
    match kind(dev)? {
        Kind::Ios(u) => Afc::app(&u, root)?.mkdir(path),
        Kind::Usb(r) => {
            usb_check(&r, path)?;
            fs::create_dir(path).map_err(s)
        }
        Kind::Mtp(_) => Err(MTP_RO.into()),
    }
}

pub fn delete(dev: &str, root: &str, paths: Vec<String>) -> Result<(), String> {
    match kind(dev)? {
        Kind::Ios(u) => {
            let mut a = Afc::app(&u, root)?;
            for p in paths {
                if p.trim_matches('/').is_empty() {
                    return Err("tidak boleh menghapus folder root".into());
                }
                a.rm(&p)?;
            }
            Ok(())
        }
        Kind::Usb(r) => {
            for p in paths {
                usb_check(&r, &p)?;
                if p.to_lowercase().trim_end_matches(['\\', '/']) == r.to_lowercase().trim_end_matches(['\\', '/']) {
                    return Err("tidak boleh menghapus root drive".into());
                }
                let pb = Path::new(&p);
                if pb.is_dir() {
                    fs::remove_dir_all(pb).map_err(s)?;
                } else {
                    fs::remove_file(pb).map_err(s)?;
                }
            }
            Ok(())
        }
        Kind::Mtp(_) => Err(MTP_RO.into()),
    }
}

// ---------------------------------------------------------------- kontrol & progres transfer
static ACTIVE: Mutex<Option<Ctl>> = Mutex::new(None);

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn begin() -> Result<(Ctl, Guard), String> {
    let mut a = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if a.is_some() {
        return Err("Masih ada transfer Explorer yang berjalan".into());
    }
    let ctl = Ctl { pause: Arc::new(AtomicBool::new(false)), cancel: Arc::new(AtomicBool::new(false)) };
    *a = Some(ctl.clone());
    Ok((ctl, Guard))
}

pub fn cancel_transfer() {
    if let Some(c) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        c.cancel.store(true, Ordering::SeqCst);
    }
}

#[derive(Serialize, Clone)]
struct Progress {
    device_id: String,
    op: &'static str,
    file: String,
    done_files: usize,
    total_files: usize,
    done_bytes: u64,
    total_bytes: u64,
    finished: bool,
    error: Option<String>,
}

struct Tracker {
    app: AppHandle,
    device_id: String,
    op: &'static str,
    total_files: usize,
    total_bytes: u64,
    done_files: AtomicUsize,
    done_bytes: AtomicU64,
    file: Mutex<String>,
    last: Mutex<Instant>,
}

impl Tracker {
    fn new(app: &AppHandle, device_id: &str, op: &'static str, total_files: usize, total_bytes: u64) -> Arc<Self> {
        Arc::new(Self {
            app: app.clone(),
            device_id: device_id.to_string(),
            op,
            total_files,
            total_bytes,
            done_files: AtomicUsize::new(0),
            done_bytes: AtomicU64::new(0),
            file: Mutex::new(String::new()),
            last: Mutex::new(Instant::now() - Duration::from_secs(1)),
        })
    }
    fn emit(&self, finished: bool, error: Option<String>) {
        let _ = self.app.emit(
            "explorer://transfer-progress",
            Progress {
                device_id: self.device_id.clone(),
                op: self.op,
                file: self.file.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                done_files: self.done_files.load(Ordering::Relaxed),
                total_files: self.total_files,
                done_bytes: self.done_bytes.load(Ordering::Relaxed),
                total_bytes: self.total_bytes,
                finished,
                error,
            },
        );
    }
    fn set_file(&self, n: &str) {
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = n.to_string();
        self.emit(false, None);
    }
    fn add(&self, n: u64) {
        self.done_bytes.fetch_add(n, Ordering::Relaxed);
        let mut l = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if l.elapsed() >= Duration::from_millis(150) {
            *l = Instant::now();
            drop(l);
            self.emit(false, None);
        }
    }
    fn file_done(&self) {
        self.done_files.fetch_add(1, Ordering::Relaxed);
    }
    fn cb(self: &Arc<Self>) -> OnBytes {
        let t = self.clone();
        Box::new(move |n| t.add(n))
    }
}

fn finish_part(part: &Path, out: &Path) -> Result<(), String> {
    let _ = fs::remove_file(out);
    fs::rename(part, out).map_err(s)
}

fn part_of(out: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part", out.display()))
}

// ---------------------------------------------------------------- perangkat -> PC
struct Job {
    remote: String,
    rel: PathBuf,
    size: u64,
}

#[allow(clippy::too_many_arguments)]
fn plan(k: &Kind, root: &str, afc: &mut Option<Afc>, path: &str, is_dir: bool, size: u64, rel: PathBuf, dest: &Path, jobs: &mut Vec<Job>) -> Result<(), String> {
    if !is_dir {
        jobs.push(Job { remote: path.to_string(), rel, size });
        return Ok(());
    }
    fs::create_dir_all(dest.join(&rel)).map_err(s)?;
    for e in list_with(k, root, afc, path)? {
        plan(k, root, afc, &e.path, e.is_dir, e.size, rel.join(safe(&e.name)), dest, jobs)?;
    }
    Ok(())
}

pub fn export(app: &AppHandle, dev: &str, root: &str, items: Vec<Sel>, dest: &str) -> Result<Summary, String> {
    let k = kind(dev)?;
    let (ctl, _g) = begin()?;
    let dest = PathBuf::from(dest);
    fs::create_dir_all(&dest).map_err(s)?;
    let mut afc = match &k {
        Kind::Ios(u) => Some(Afc::app(u, root)?),
        _ => None,
    };
    let mut jobs: Vec<Job> = Vec::new();
    for it in &items {
        if let Kind::Usb(r) = &k {
            usb_check(r, &it.path)?;
        }
        plan(&k, root, &mut afc, &it.path, it.is_dir, it.size, PathBuf::from(safe(&it.name)), &dest, &mut jobs)?;
    }
    let tr = Tracker::new(app, dev, "export", jobs.len(), jobs.iter().map(|j| j.size).sum());
    let mut sum = Summary::default();
    for j in jobs {
        if ctl.cancel.load(Ordering::SeqCst) {
            sum.cancelled = true;
            break;
        }
        let out = dest.join(&j.rel);
        tr.set_file(&j.rel.to_string_lossy());
        // anti-double: file dengan nama & ukuran sama dilewati
        if j.size > 0 && fs::metadata(&out).map_or(false, |m| m.len() == j.size) {
            tr.done_bytes.fetch_add(j.size, Ordering::Relaxed);
            tr.file_done();
            sum.skipped += 1;
            continue;
        }
        if let Some(p) = out.parent() {
            fs::create_dir_all(p).map_err(s)?;
        }
        let part = part_of(&out);
        let r = match (&k, afc.as_mut()) {
            (Kind::Ios(_), Some(a)) => a.read_to(&j.remote, &part, &ctl, &mut tr.cb()),
            _ => devices::copy(dev, &j.remote, &part, &ctl, tr.cb()),
        };
        match r {
            Ok(CopyEnd::Done) => match finish_part(&part, &out) {
                Ok(()) => {
                    tr.file_done();
                    sum.files += 1;
                }
                Err(e) => {
                    sum.errors += 1;
                    sum.last_error = Some(e);
                }
            },
            Ok(_) => {
                let _ = fs::remove_file(&part);
                sum.cancelled = true;
                break;
            }
            Err(e) => {
                let _ = fs::remove_file(&part);
                sum.errors += 1;
                sum.last_error = Some(e);
            }
        }
    }
    tr.emit(true, sum.last_error.clone());
    Ok(sum)
}

// ---------------------------------------------------------------- PC -> perangkat
struct UpJob {
    local: PathBuf,
    rel: Vec<String>,
    size: u64,
}

pub fn import(app: &AppHandle, dev: &str, root: &str, local_paths: Vec<String>, remote_dir: &str) -> Result<Summary, String> {
    let k = kind(dev)?;
    if let Kind::Mtp(_) = k {
        return Err(MTP_RO.into());
    }
    let (ctl, _g) = begin()?;
    let mut dirs: Vec<Vec<String>> = Vec::new();
    let mut jobs: Vec<UpJob> = Vec::new();
    for lp in &local_paths {
        let base = Path::new(lp);
        let parent = base.parent().unwrap_or(base);
        for e in WalkDir::new(base).follow_links(false).into_iter().filter_map(|e| e.ok()) {
            let rel: Vec<String> = match e.path().strip_prefix(parent) {
                Ok(r) => r.components().map(|c| safe(&c.as_os_str().to_string_lossy())).collect(),
                Err(_) => continue,
            };
            if rel.is_empty() {
                continue;
            }
            if e.file_type().is_dir() {
                dirs.push(rel);
            } else if e.file_type().is_file() {
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                jobs.push(UpJob { local: e.path().to_path_buf(), rel, size });
            }
        }
    }
    let remote_of = |rel: &[String]| -> String {
        match &k {
            Kind::Ios(_) => rel.iter().fold(if remote_dir.is_empty() { "/".to_string() } else { remote_dir.to_string() }, |a, n| ios::join(&a, n)),
            _ => {
                let mut p = PathBuf::from(if remote_dir.is_empty() { root } else { remote_dir });
                for n in rel {
                    p.push(n);
                }
                p.to_string_lossy().to_string()
            }
        }
    };
    let mut afc = match &k {
        Kind::Ios(u) => Some(Afc::app(u, root)?),
        _ => None,
    };
    if let Kind::Usb(r) = &k {
        usb_check(r, if remote_dir.is_empty() { root } else { remote_dir })?;
    }
    for d in &dirs {
        let rp = remote_of(d);
        match (&k, afc.as_mut()) {
            (Kind::Ios(_), Some(a)) => {
                let _ = a.mkdir(&rp); // sudah ada = abaikan
            }
            _ => fs::create_dir_all(&rp).map_err(s)?,
        }
    }
    let tr = Tracker::new(app, dev, "import", jobs.len(), jobs.iter().map(|j| j.size).sum());
    let mut sum = Summary::default();
    for j in jobs {
        if ctl.cancel.load(Ordering::SeqCst) {
            sum.cancelled = true;
            break;
        }
        tr.set_file(&j.rel.join("/"));
        let rp = remote_of(&j.rel);
        let r = match (&k, afc.as_mut()) {
            (Kind::Ios(_), Some(a)) => a.write_from(&j.local, &rp, &ctl, &mut tr.cb()),
            _ => {
                let out = PathBuf::from(&rp);
                let part = part_of(&out);
                let r = devices::copy(dev, &j.local.to_string_lossy(), &part, &ctl, tr.cb());
                match &r {
                    Ok(CopyEnd::Done) => finish_part(&part, &out).map(|_| CopyEnd::Done),
                    _ => {
                        let _ = fs::remove_file(&part);
                        r
                    }
                }
            }
        };
        match r {
            Ok(CopyEnd::Done) => {
                tr.file_done();
                sum.files += 1;
            }
            Ok(_) => {
                sum.cancelled = true;
                break;
            }
            Err(e) => {
                sum.errors += 1;
                sum.last_error = Some(e);
            }
        }
    }
    tr.emit(true, sum.last_error.clone());
    Ok(sum)
}

// ---------------------------------------------------------------- thumbnail & buka file
fn hash_of(parts: &[&str]) -> String {
    let mut h = DefaultHasher::new();
    for p in parts {
        p.hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

/// Sesi AFC iOS yang dipakai ulang untuk thumbnail (menghindari handshake house_arrest per gambar).
static THUMB_AFC: Mutex<Option<(String, Afc)>> = Mutex::new(None);

/// Thumbnail ~160px untuk file di Explorer (di-cache). USB: gambar; MTP: thumbnail bawaan perangkat (termasuk video);
/// iOS: JPG/PNG/WebP/GIF (HEIC & video tidak didekode). Ok(None) = jenis file tidak didukung; Err = gagal (ditampilkan di UI).
pub fn thumb(dir: &Path, dev: &str, root: &str, path: &str, size: u64) -> Result<Option<String>, String> {
    match kind(dev)? {
        Kind::Usb(r) => {
            usb_check(&r, path)?;
            Ok(devices::thumb(dev, path, dir))
        }
        Kind::Mtp(_) => Ok(devices::thumb(dev, path, dir)),
        Kind::Ios(u) => {
            let ext = Path::new(path).extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).unwrap_or_default();
            if !["jpg", "jpeg", "png", "webp", "gif"].contains(&ext.as_str()) {
                return Ok(None);
            }
            fs::create_dir_all(dir).map_err(s)?;
            let out = dir.join(format!("xe_{}.jpg", hash_of(&[dev, root, path, &size.to_string()])));
            if out.is_file() {
                return Ok(Some(out.to_string_lossy().to_string()));
            }
            let key = format!("{dev}|{root}");
            let data = {
                let mut g = THUMB_AFC.lock().unwrap_or_else(|e| e.into_inner());
                let mut last = String::new();
                let mut got = None;
                for _ in 0..2 {
                    if !matches!(&*g, Some((k, _)) if *k == key) {
                        *g = Some((key.clone(), Afc::app(&u, root)?));
                    }
                    match g.as_mut().map(|x| x.1.read_all(path, 40 * 1024 * 1024)) {
                        Some(Ok(d)) => {
                            got = Some(d);
                            break;
                        }
                        Some(Err(e)) => {
                            last = e;
                            *g = None; // sesi mungkin kedaluwarsa -> sambung ulang sekali
                        }
                        None => {}
                    }
                }
                got.ok_or_else(|| format!("baca file gagal: {last}"))?
            };
            let img = image::load_from_memory(&data).map_err(|e| format!("dekode gambar gagal: {e}"))?;
            img.thumbnail(160, 160)
                .to_rgb8()
                .save_with_format(&out, image::ImageFormat::Jpeg)
                .map_err(|e| format!("simpan thumbnail gagal: {e}"))?;
            Ok(Some(out.to_string_lossy().to_string()))
        }
    }
}

/// Siapkan file agar bisa dibuka aplikasi bawaan sistem. USB: path asli; MTP/iOS: disalin ke cache sementara.
pub fn open_path(dir: &Path, dev: &str, root: &str, path: &str, name: &str) -> Result<String, String> {
    match kind(dev)? {
        Kind::Usb(r) => {
            usb_check(&r, path)?;
            Ok(path.to_string())
        }
        Kind::Mtp(_) => devices::preview(dev, path, name, dir),
        Kind::Ios(u) => {
            fs::create_dir_all(dir).map_err(s)?;
            let out = dir.join(format!("pv_{}_{}", hash_of(&[dev, root, path]), safe(name)));
            if out.is_file() {
                return Ok(out.to_string_lossy().to_string());
            }
            let part = part_of(&out);
            let ctl = Ctl { pause: Arc::new(AtomicBool::new(false)), cancel: Arc::new(AtomicBool::new(false)) };
            let mut cb: OnBytes = Box::new(|_| {});
            match Afc::app(&u, root)?.read_to(path, &part, &ctl, &mut cb) {
                Ok(CopyEnd::Done) => {
                    finish_part(&part, &out)?;
                    Ok(out.to_string_lossy().to_string())
                }
                Ok(_) => {
                    let _ = fs::remove_file(&part);
                    Err("dibatalkan".into())
                }
                Err(e) => {
                    let _ = fs::remove_file(&part);
                    Err(e)
                }
            }
        }
    }
}

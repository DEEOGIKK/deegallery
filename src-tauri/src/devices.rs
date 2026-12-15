//! Abstraksi perangkat eksternal: flashdisk/SD (DRIVE_REMOVABLE) dan MTP/PTP (WPD: Android, iPhone/iPad).
//! Semua operasi WPD berjalan di SATU thread pekerja (antrean) supaya driver MTP tidak diakses paralel.
use crate::{
    db::ExtItem,
    explorer::{Entry, Root},
    ios_explorer, scanner,
};
use serde::Serialize;
use std::{
    collections::{hash_map::DefaultHasher, HashMap},
    fs,
    hash::{Hash, Hasher},
    io::{Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    time::{Duration, UNIX_EPOCH},
};
use walkdir::WalkDir;

pub const USB: &str = "usb:";
pub const MTP: &str = "mtp:";
pub const IOS: &str = "ios:";
const CHUNK: usize = 256 * 1024;
const BATCH: usize = 100;

#[derive(Serialize, Clone)]
pub struct DeviceInfo {
    pub id: String,
    pub kind: String, // "usb" | "mtp"
    pub name: String,
    pub detail: String,
}

pub enum CopyEnd {
    Done,
    Paused,
    Cancelled,
}

#[derive(Clone)]
pub struct Ctl {
    pub pause: Arc<AtomicBool>,
    pub cancel: Arc<AtomicBool>,
}

impl Ctl {
    pub fn stop(&self) -> Option<CopyEnd> {
        if self.cancel.load(Ordering::SeqCst) {
            Some(CopyEnd::Cancelled)
        } else if self.pause.load(Ordering::SeqCst) {
            Some(CopyEnd::Paused)
        } else {
            None
        }
    }
}

pub type OnBatch = Box<dyn FnMut(Vec<ExtItem>) + Send>;
pub type OnBytes = Box<dyn FnMut(u64) + Send>;

static CURRENT_SCAN: AtomicU64 = AtomicU64::new(0);
fn scan_alive(id: u64) -> bool {
    CURRENT_SCAN.load(Ordering::SeqCst) == id
}

/// Kontrol pause/resume/cancel untuk satu sesi pemindaian media perangkat.
/// Worker menunggu di Condvar saat dijeda (tanpa memakan CPU) dan tetap melayani pekerjaan lain (Explorer) lewat `tick`.
pub struct ScanControl {
    pub scan_id: u64,
    paused: AtomicBool,
    cancelled: AtomicBool,
    m: Mutex<()>,
    cv: Condvar,
}

impl ScanControl {
    fn new(scan_id: u64) -> Self {
        Self { scan_id, paused: AtomicBool::new(false), cancelled: AtomicBool::new(false), m: Mutex::new(()), cv: Condvar::new() }
    }
    fn set_paused(&self, p: bool) {
        self.paused.store(p, Ordering::Release);
        if !p {
            self.cv.notify_all();
        }
    }
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        self.cv.notify_all();
    }
    /// true = lanjut memindai; false = berhenti (dibatalkan / digantikan scan baru).
    /// Saat dijeda: tidur di Condvar, dibangunkan tiap 120 ms hanya untuk menjalankan `tick`.
    pub fn gate(&self, scan_id: u64, tick: &mut dyn FnMut()) -> bool {
        loop {
            if self.cancelled.load(Ordering::Acquire) || !scan_alive(scan_id) {
                return false;
            }
            if !self.paused.load(Ordering::Acquire) {
                return true;
            }
            tick();
            let g = self.m.lock().unwrap_or_else(|e| e.into_inner());
            let _ = self.cv.wait_timeout(g, Duration::from_millis(120));
        }
    }
}

static CONTROLS: OnceLock<Mutex<HashMap<String, Arc<ScanControl>>>> = OnceLock::new();
fn controls() -> std::sync::MutexGuard<'static, HashMap<String, Arc<ScanControl>>> {
    CONTROLS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Mulai sesi scan baru; scan lama (perangkat mana pun) dihentikan.
pub fn begin_scan(scan_id: u64, device_id: &str) -> Arc<ScanControl> {
    CURRENT_SCAN.store(scan_id, Ordering::SeqCst);
    let c = Arc::new(ScanControl::new(scan_id));
    let mut m = controls();
    for (_, old) in m.drain() {
        old.cancel();
    }
    m.insert(device_id.to_string(), c.clone());
    c
}
pub fn end_scan(device_id: &str, scan_id: u64) {
    let mut m = controls();
    if m.get(device_id).map_or(false, |c| c.scan_id == scan_id) {
        m.remove(device_id);
    }
}
/// true bila ada sesi scan aktif untuk perangkat itu.
pub fn set_paused(device_id: &str, paused: bool) -> bool {
    match controls().get(device_id) {
        Some(c) => {
            c.set_paused(paused);
            true
        }
        None => false,
    }
}
pub fn cancel_scan(device_id: &str) {
    if let Some(c) = controls().remove(device_id) {
        c.cancel();
    }
}

fn s<E: ToString>(e: E) -> String {
    e.to_string()
}

/// exact=true bila tanggal berasal dari EXIF. Selain itu, tanggal di nama file (IMG_20241231_...) lebih dipercaya
/// daripada tanggal file di perangkat, karena yang terakhir sering berisi waktu salin/unduh, bukan waktu ambil.
pub(crate) fn make_item(source_id: String, file_name: String, size: i64, taken_at: i64, exact: bool) -> Option<ExtItem> {
    let ext = Path::new(&file_name).extension()?.to_str()?.to_lowercase();
    let kind = scanner::classify(&ext)?;
    let taken_at = if exact { taken_at } else { scanner::name_date(&file_name).unwrap_or(taken_at) };
    let (year_month, date_group) = scanner::month_day(taken_at);
    Some(ExtItem {
        source_id,
        file_name,
        media_type: kind.to_string(),
        extension: ext,
        file_size: size,
        taken_at,
        year_month,
        date_group,
    })
}

// ---------------------------------------------------------------- daftar perangkat
/// busy=true (backup berjalan): daftar MTP tidak boleh menunggu antrean WPD yang sedang menyalin file besar,
/// jadi pakai cache terakhir bila tidak segera dijawab (cache diperbarui begitu antrean sempat memprosesnya).
pub fn list(busy: bool) -> Result<Vec<DeviceInfo>, String> {
    let mut v = usb_list();
    let mut ios = ios_explorer::list_devices().unwrap_or_default();
    if let Ok(mut m) = wpd::list(busy) {
        if !ios.is_empty() {
            // iPhone/iPad yang sudah terdeteksi via usbmuxd tidak ditampilkan dobel sebagai MTP (WPD)
            m.retain(|x| {
                let t = format!("{} {}", x.name, x.detail).to_lowercase();
                !(t.contains("apple") || t.contains("iphone") || t.contains("ipad"))
            });
        }
        v.append(&mut m);
    }
    v.append(&mut ios);
    Ok(v)
}

pub fn mtp_roots(id: &str) -> Result<Vec<Root>, String> {
    wpd::roots(id.to_string())
}
pub fn mtp_list(id: &str, oid: &str) -> Result<Vec<Entry>, String> {
    wpd::list_dir(id.to_string(), oid.to_string())
}

#[cfg(windows)]
fn usb_list() -> Vec<DeviceInfo> {
    use windows::{
        core::PCWSTR,
        Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW},
    };
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{letter}:\\");
        let w: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
        if unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } != 2 {
            continue; // DRIVE_REMOVABLE
        }
        let mut label = [0u16; 261];
        let ok = unsafe { GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut label), None, None, None, None) }.is_ok();
        if !ok {
            continue; // slot kosong (card reader tanpa kartu)
        }
        let n = label.iter().position(|&c| c == 0).unwrap_or(0);
        let label = String::from_utf16_lossy(&label[..n]);
        let mut free = 0u64;
        let _ = unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), None, None) };
        let name = if label.is_empty() { format!("Disk Removable ({letter}:)") } else { format!("{label} ({letter}:)") };
        out.push(DeviceInfo {
            id: format!("{USB}{root}"),
            kind: "usb".into(),
            name,
            detail: format!("{:.1} GB kosong", free as f64 / 1073741824.0),
        });
    }
    out
}
#[cfg(not(windows))]
fn usb_list() -> Vec<DeviceInfo> {
    Vec::new()
}

// ---------------------------------------------------------------- scan
pub fn scan(device_id: &str, scan_id: u64, ctl: &Arc<ScanControl>, mut on_batch: OnBatch) -> Result<usize, String> {
    if let Some(root) = device_id.strip_prefix(USB) {
        let mut batch = Vec::with_capacity(BATCH);
        let mut total = 0usize;
        let it = WalkDir::new(root).follow_links(false).into_iter().filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            !(e.depth() > 0 && (n == "System Volume Information" || n.starts_with("$RECYCLE")))
        });
        for entry in it.filter_map(|e| e.ok()) {
            if !ctl.gate(scan_id, &mut || {}) {
                return Ok(total);
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let ext = match path.extension().and_then(|e| e.to_str()) {
                Some(e) => e.to_lowercase(),
                None => continue,
            };
            let Some(kind) = scanner::classify(&ext) else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let exif = if kind == "photo" { scanner::exif_time(path) } else { None };
            let taken = exif.unwrap_or(modified);
            if let Some(item) = make_item(path.to_string_lossy().to_string(), name, meta.len() as i64, taken, exif.is_some()) {
                batch.push(item);
                total += 1;
                if batch.len() >= BATCH {
                    on_batch(std::mem::take(&mut batch));
                }
            }
        }
        if !batch.is_empty() {
            on_batch(batch);
        }
        Ok(total)
    } else if let Some(id) = device_id.strip_prefix(MTP) {
        wpd::scan(id.to_string(), scan_id, ctl.clone(), on_batch)
    } else if let Some(udid) = device_id.strip_prefix(IOS) {
        ios_explorer::scan_media(udid, scan_id, ctl, &mut on_batch)
    } else {
        Err("id perangkat tidak dikenal".into())
    }
}

// ---------------------------------------------------------------- thumbnail kecil
fn thumb_name(dev: &str, src: &str) -> String {
    let mut h = DefaultHasher::new();
    dev.hash(&mut h);
    src.hash(&mut h);
    format!("{:016x}.jpg", h.finish())
}

/// Thumbnail ~160px ke cache; mengembalikan path file atau None bila tidak tersedia.
pub fn thumb(device_id: &str, source_id: &str, out_dir: &Path) -> Option<String> {
    let _ = fs::create_dir_all(out_dir);
    let out = out_dir.join(thumb_name(device_id, source_id));
    if out.is_file() {
        return Some(out.to_string_lossy().to_string());
    }
    let ok = if device_id.starts_with(USB) {
        let ext = Path::new(source_id).extension()?.to_str()?.to_lowercase();
        if !["jpg", "jpeg", "png", "webp", "gif"].contains(&ext.as_str()) {
            return None; // video/HEIC USB: pakai ikon placeholder
        }
        let img = image::open(source_id).ok()?;
        img.thumbnail(160, 160).to_rgb8().save_with_format(&out, image::ImageFormat::Jpeg).is_ok()
    } else if let Some(id) = device_id.strip_prefix(MTP) {
        wpd::thumb(id.to_string(), source_id.to_string(), out.clone())
    } else if let Some(udid) = device_id.strip_prefix(IOS) {
        ios_explorer::thumb(udid, source_id, &out)
    } else {
        false
    };
    if ok && out.is_file() {
        Some(out.to_string_lossy().to_string())
    } else {
        let _ = fs::remove_file(&out);
        None
    }
}

// ---------------------------------------------------------------- copy
pub fn copy(device_id: &str, source_id: &str, out: &Path, ctl: &Ctl, mut on_bytes: OnBytes) -> Result<CopyEnd, String> {
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(s)?;
    }
    if device_id.starts_with(USB) {
        let mut src = fs::File::open(source_id).map_err(s)?;
        let mut dst = fs::File::create(out).map_err(s)?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if let Some(e) = ctl.stop() {
                return Ok(e);
            }
            let n = src.read(&mut buf).map_err(s)?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).map_err(s)?;
            on_bytes(n as u64);
        }
        dst.flush().map_err(s)?;
        Ok(CopyEnd::Done)
    } else if let Some(id) = device_id.strip_prefix(MTP) {
        wpd::copy(id.to_string(), source_id.to_string(), out.to_path_buf(), ctl.clone(), on_bytes)
    } else if let Some(udid) = device_id.strip_prefix(IOS) {
        ios_explorer::copy_media(udid, source_id, out, ctl, on_bytes)
    } else {
        Err("id perangkat tidak dikenal".into())
    }
}

// =====================================================================================
// WPD (Windows Portable Devices) — satu thread pekerja yang memegang semua handle COM
// =====================================================================================
#[cfg(windows)]
mod wpd {
    use super::*;
    use std::{
        collections::VecDeque,
        ffi::c_void,
        path::PathBuf,
        sync::{
            mpsc::{channel, Receiver, Sender},
            Mutex, OnceLock,
        },
    };
    use windows::{
        core::{w, PCWSTR, PWSTR},
        Win32::{
            Devices::PortableDevices::*,
            System::Com::*,
            UI::Shell::PropertiesSystem::PROPERTYKEY,
        },
    };

    enum Job {
        List(Sender<Result<Vec<DeviceInfo>, String>>),
        Scan { dev: String, id: u64, ctl: Arc<ScanControl>, on_batch: OnBatch, done: Sender<Result<usize, String>> },
        Roots { dev: String, done: Sender<Result<Vec<Root>, String>> },
        Dir { dev: String, oid: String, done: Sender<Result<Vec<Entry>, String>> },
        Thumb { dev: String, oid: String, out: PathBuf, done: Sender<bool> },
        Copy { dev: String, oid: String, out: PathBuf, ctl: Ctl, on_bytes: OnBytes, done: Sender<Result<CopyEnd, String>> },
    }

    static TX: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    fn tx() -> Sender<Job> {
        TX.get_or_init(|| {
            let (t, r) = channel();
            std::thread::spawn(move || worker(r));
            Mutex::new(t)
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    }

    static LIST_CACHE: Mutex<Vec<DeviceInfo>> = Mutex::new(Vec::new());
    fn cache_get() -> Vec<DeviceInfo> {
        LIST_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn cache_set(v: &[DeviceInfo]) {
        *LIST_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = v.to_vec();
    }

    pub fn list(busy: bool) -> Result<Vec<DeviceInfo>, String> {
        let (t, r) = channel();
        tx().send(Job::List(t)).map_err(s)?;
        if busy {
            return match r.recv_timeout(std::time::Duration::from_secs(2)) {
                Ok(Ok(v)) => {
                    cache_set(&v);
                    Ok(v)
                }
                Ok(Err(_)) => Ok(cache_get()),
                Err(_) => {
                    // antrean sedang menyalin file: tunggu hasilnya di latar belakang, kembalikan cache dulu
                    std::thread::spawn(move || {
                        if let Ok(Ok(v)) = r.recv() {
                            cache_set(&v);
                        }
                    });
                    Ok(cache_get())
                }
            };
        }
        let v = r.recv().map_err(s)??;
        cache_set(&v);
        Ok(v)
    }
    pub fn scan(dev: String, id: u64, ctl: Arc<ScanControl>, on_batch: OnBatch) -> Result<usize, String> {
        let (t, r) = channel();
        tx().send(Job::Scan { dev, id, ctl, on_batch, done: t }).map_err(s)?;
        r.recv().map_err(s)?
    }
    pub fn roots(dev: String) -> Result<Vec<Root>, String> {
        let (t, r) = channel();
        tx().send(Job::Roots { dev, done: t }).map_err(s)?;
        r.recv().map_err(s)?
    }
    pub fn list_dir(dev: String, oid: String) -> Result<Vec<Entry>, String> {
        let (t, r) = channel();
        tx().send(Job::Dir { dev, oid, done: t }).map_err(s)?;
        r.recv().map_err(s)?
    }
    pub fn thumb(dev: String, oid: String, out: PathBuf) -> bool {
        let (t, r) = channel();
        if tx().send(Job::Thumb { dev, oid, out, done: t }).is_err() {
            return false;
        }
        r.recv().unwrap_or(false)
    }
    pub fn copy(dev: String, oid: String, out: PathBuf, ctl: Ctl, on_bytes: OnBytes) -> Result<CopyEnd, String> {
        let (t, r) = channel();
        tx().send(Job::Copy { dev, oid, out, ctl, on_bytes, done: t }).map_err(s)?;
        r.recv().map_err(s)?
    }

    type Cur = Option<(String, IPortableDevice)>;

    fn worker(rx: Receiver<Job>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut cur: Cur = None;
        let mut pending: VecDeque<Job> = VecDeque::new();
        loop {
            let job = match pending.pop_front() {
                Some(j) => j,
                None => match rx.recv() {
                    Ok(j) => j,
                    Err(_) => break,
                },
            };
            run(job, &mut cur, &rx, &mut pending);
        }
    }

    /// Dipanggil dari dalam loop scan (tiap batch, dan terus-menerus saat dijeda): pekerjaan lain
    /// (Explorer, thumbnail, backup) disisipkan di sini; scan baru ditunda sampai scan berjalan selesai.
    fn interleave(rx: &Receiver<Job>, cur: &mut Cur, pending: &mut VecDeque<Job>) {
        while let Ok(job) = rx.try_recv() {
            if matches!(job, Job::Scan { .. }) {
                pending.push_back(job);
            } else {
                run(job, cur, rx, pending);
            }
        }
    }

    fn run(job: Job, cur: &mut Cur, rx: &Receiver<Job>, pending: &mut VecDeque<Job>) {
        match job {
            Job::List(done) => {
                let _ = done.send(unsafe { list_devices() });
            }
            Job::Scan { dev, id, ctl, mut on_batch, done } => {
                let r = get_dev(cur, &dev).and_then(|d| unsafe {
                    scan_dev(&d, id, &ctl, &mut on_batch, &mut || interleave(rx, &mut *cur, &mut *pending))
                });
                if r.is_err() {
                    *cur = None;
                }
                let _ = done.send(r);
            }
            Job::Roots { dev, done } => {
                let r = get_dev(cur, &dev).and_then(|d| unsafe { roots_dev(&d) });
                if r.is_err() {
                    *cur = None;
                }
                let _ = done.send(r);
            }
            Job::Dir { dev, oid, done } => {
                let r = get_dev(cur, &dev).and_then(|d| unsafe { children(&d, &oid) });
                if r.is_err() {
                    *cur = None;
                }
                let _ = done.send(r);
            }
            Job::Thumb { dev, oid, out, done } => {
                let ok = get_dev(cur, &dev).map(|d| unsafe { thumb_dev(&d, &oid, &out) }).unwrap_or(false);
                let _ = done.send(ok);
            }
            Job::Copy { dev, oid, out, ctl, mut on_bytes, done } => {
                let r = get_dev(cur, &dev).and_then(|d| unsafe { copy_dev(&d, &oid, &out, &ctl, &mut on_bytes) });
                if r.is_err() {
                    *cur = None; // sesi mungkin terputus -> buka ulang pada percobaan berikutnya
                }
                let _ = done.send(r);
            }
        }
    }

    fn wide(x: &str) -> Vec<u16> {
        x.encode_utf16().chain(Some(0)).collect()
    }

    fn get_dev(cur: &mut Option<(String, IPortableDevice)>, id: &str) -> Result<IPortableDevice, String> {
        if let Some((cid, d)) = cur {
            if cid == id {
                return Ok(d.clone());
            }
        }
        *cur = None;
        let d = unsafe { open_dev(id)? };
        *cur = Some((id.to_string(), d.clone()));
        Ok(d)
    }

    unsafe fn open_dev(id: &str) -> Result<IPortableDevice, String> {
        let dev: IPortableDevice = CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER).map_err(s)?;
        let info: IPortableDeviceValues = CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER).map_err(s)?;
        info.SetStringValue(&WPD_CLIENT_NAME, w!("deeGallery")).map_err(s)?;
        info.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 1).map_err(s)?;
        info.SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 0).map_err(s)?;
        info.SetUnsignedIntegerValue(&WPD_CLIENT_REVISION, 0).map_err(s)?;
        let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, 0x8000_0000); // GENERIC_READ saja
        let wid = wide(id);
        dev.Open(PCWSTR(wid.as_ptr()), &info).map_err(|e| format!("Gagal membuka perangkat (buka kunci layar / pilih Transfer File): {e}"))?;
        Ok(dev)
    }

    unsafe fn wq(f: impl Fn(PWSTR, *mut u32) -> windows::core::Result<()>) -> Option<String> {
        let mut len = 0u32;
        f(PWSTR::null(), &mut len).ok()?;
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        f(PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
        Some(String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string())
    }

    unsafe fn list_devices() -> Result<Vec<DeviceInfo>, String> {
        let mgr: IPortableDeviceManager = CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER).map_err(s)?;
        let _ = mgr.RefreshDeviceList();
        let mut n = 0u32;
        mgr.GetDevices(std::ptr::null_mut(), &mut n).map_err(s)?;
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut ids = vec![PWSTR::null(); n as usize];
        mgr.GetDevices(ids.as_mut_ptr(), &mut n).map_err(s)?;
        let mut out = Vec::new();
        for p in ids.iter().take(n as usize) {
            let id = p.to_string().unwrap_or_default();
            let name = wq(|b, l| mgr.GetDeviceFriendlyName(PCWSTR(p.0), b, l)).unwrap_or_else(|| "Perangkat Portable".into());
            let maker = wq(|b, l| mgr.GetDeviceManufacturer(PCWSTR(p.0), b, l)).unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const c_void));
            if !id.is_empty() {
                out.push(DeviceInfo { id: format!("{MTP}{id}"), kind: "mtp".into(), name, detail: maker });
            }
        }
        Ok(out)
    }

    unsafe fn gs(v: &IPortableDeviceValues, k: &PROPERTYKEY) -> Option<String> {
        let p = v.GetStringValue(k).ok()?;
        let out = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        out
    }

    /// VT_DATE (hari sejak 1899-12-30) -> unix detik (dianggap waktu lokal).
    unsafe fn gdate(v: &IPortableDeviceValues, k: &PROPERTYKEY) -> Option<i64> {
        use chrono::{Local, NaiveDate, TimeZone};
        let pv = v.GetValue(k).ok()?;
        // PROPVARIANT: vt (u16) di offset 0, nilai VT_DATE (f64) di offset 8
        let raw = &pv as *const _ as *const u8;
        if std::ptr::read_unaligned(raw as *const u16) != 7 {
            return None;
        }
        let d = std::ptr::read_unaligned(raw.add(8) as *const f64);
        if !d.is_finite() || d < 1.0 {
            return None;
        }
        let base = NaiveDate::from_ymd_opt(1899, 12, 30)?.and_hms_opt(0, 0, 0)?;
        let dt = base + chrono::Duration::milliseconds((d * 86_400_000.0).round() as i64);
        let ts = Local.from_local_datetime(&dt).earliest()?.timestamp();
        if ts > 0 { Some(ts) } else { None }
    }

    unsafe fn scan_dev(
        dev: &IPortableDevice,
        scan_id: u64,
        ctl: &ScanControl,
        on_batch: &mut OnBatch,
        tick: &mut dyn FnMut(),
    ) -> Result<usize, String> {
        let content = dev.Content().map_err(s)?;
        let props = content.Properties().map_err(s)?;
        let keys: IPortableDeviceKeyCollection =
            CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER).map_err(s)?;
        for k in [
            &WPD_OBJECT_CONTENT_TYPE,
            &WPD_OBJECT_ORIGINAL_FILE_NAME,
            &WPD_OBJECT_NAME,
            &WPD_OBJECT_SIZE,
            &WPD_OBJECT_DATE_CREATED,
            &WPD_OBJECT_DATE_MODIFIED,
        ] {
            keys.Add(k).map_err(s)?;
        }
        let mut stack: Vec<String> = vec!["DEVICE".to_string()];
        let mut batch: Vec<ExtItem> = Vec::new();
        let mut total = 0usize;
        while let Some(parent) = stack.pop() {
            tick();
            if !ctl.gate(scan_id, tick) {
                break;
            }
            let wp = wide(&parent);
            let en = match content.EnumObjects(0, PCWSTR(wp.as_ptr()), None::<&IPortableDeviceValues>) {
                Ok(e) => e,
                Err(_) => continue,
            };
            loop {
                let mut ids = [PWSTR::null(); 32];
                let mut got = 0u32;
                let hr = en.Next(&mut ids, &mut got);
                if hr.is_err() || got == 0 {
                    break;
                }
                for p in ids.iter().take(got as usize) {
                    let oid = p.to_string().unwrap_or_default();
                    let vals = props.GetValues(PCWSTR(p.0), &keys);
                    CoTaskMemFree(Some(p.0 as *const c_void));
                    let Ok(vals) = vals else { continue };
                    let ctype = vals.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).ok();
                    let name = gs(&vals, &WPD_OBJECT_ORIGINAL_FILE_NAME).or_else(|| gs(&vals, &WPD_OBJECT_NAME)).unwrap_or_default();
                    if ctype == Some(WPD_CONTENT_TYPE_FOLDER) || ctype == Some(WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT) {
                        if name != "Android" && !name.starts_with('.') {
                            stack.push(oid);
                        }
                        continue;
                    }
                    let size = vals.GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE).unwrap_or(0) as i64;
                    // Android: "created" bisa = waktu file disalin ke HP; ambil yang paling awal dari created/modified
                    let taken = match (gdate(&vals, &WPD_OBJECT_DATE_CREATED), gdate(&vals, &WPD_OBJECT_DATE_MODIFIED)) {
                        (Some(a), Some(b)) => a.min(b),
                        (Some(a), None) | (None, Some(a)) => a,
                        _ => 0,
                    };
                    if let Some(it) = make_item(oid, name, size, taken, false) {
                        batch.push(it);
                        total += 1;
                        if batch.len() >= BATCH {
                            on_batch(std::mem::take(&mut batch));
                        }
                    }
                }
                tick();
                if !ctl.gate(scan_id, tick) {
                    break;
                }
            }
        }
        if !batch.is_empty() {
            on_batch(batch);
        }
        Ok(total)
    }

    /// Isi satu folder (atau objek DEVICE) untuk Explorer; path entri = Object ID WPD.
    unsafe fn children(dev: &IPortableDevice, parent: &str) -> Result<Vec<Entry>, String> {
        let content = dev.Content().map_err(s)?;
        let props = content.Properties().map_err(s)?;
        let keys: IPortableDeviceKeyCollection =
            CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER).map_err(s)?;
        for k in [
            &WPD_OBJECT_CONTENT_TYPE,
            &WPD_OBJECT_ORIGINAL_FILE_NAME,
            &WPD_OBJECT_NAME,
            &WPD_OBJECT_SIZE,
            &WPD_OBJECT_DATE_MODIFIED,
        ] {
            keys.Add(k).map_err(s)?;
        }
        let wp = wide(parent);
        let en = content.EnumObjects(0, PCWSTR(wp.as_ptr()), None::<&IPortableDeviceValues>).map_err(s)?;
        let mut out = Vec::new();
        loop {
            let mut ids = [PWSTR::null(); 32];
            let mut got = 0u32;
            let hr = en.Next(&mut ids, &mut got);
            if hr.is_err() || got == 0 {
                break;
            }
            for p in ids.iter().take(got as usize) {
                let oid = p.to_string().unwrap_or_default();
                let vals = props.GetValues(PCWSTR(p.0), &keys);
                CoTaskMemFree(Some(p.0 as *const c_void));
                let Ok(vals) = vals else { continue };
                let ct = vals.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).ok();
                let mut name = gs(&vals, &WPD_OBJECT_ORIGINAL_FILE_NAME).or_else(|| gs(&vals, &WPD_OBJECT_NAME)).unwrap_or_default();
                if name.is_empty() {
                    name = "Penyimpanan".into();
                }
                let is_dir = ct == Some(WPD_CONTENT_TYPE_FOLDER) || ct == Some(WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT);
                let size = vals.GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE).unwrap_or(0);
                let modified_at = gdate(&vals, &WPD_OBJECT_DATE_MODIFIED).unwrap_or(0);
                out.push(Entry { name, path: oid, is_dir, size, modified_at });
            }
        }
        Ok(out)
    }

    /// Root Explorer MTP = storage (mis. "Internal shared storage", "SD card") di bawah objek fungsional perangkat.
    unsafe fn roots_dev(dev: &IPortableDevice) -> Result<Vec<Root>, String> {
        let top = children(dev, "DEVICE")?;
        let mut out = Vec::new();
        for fo in &top {
            for st in children(dev, &fo.path).unwrap_or_default() {
                if st.is_dir {
                    out.push(Root { id: st.path, name: st.name, icon: None });
                }
            }
        }
        if out.is_empty() {
            for fo in top {
                out.push(Root { id: fo.path, name: fo.name, icon: None });
            }
        }
        Ok(out)
    }

    unsafe fn open_stream(dev: &IPortableDevice, oid: &str, key: &PROPERTYKEY) -> Result<IStream, String> {
        let res = dev.Content().map_err(s)?.Transfer().map_err(s)?;
        let w = wide(oid);
        let mut opt = 0u32;
        let mut st: Option<IStream> = None;
        res.GetStream(PCWSTR(w.as_ptr()), key, 0, &mut opt, &mut st).map_err(s)?;
        st.ok_or_else(|| "stream kosong".to_string())
    }

    unsafe fn thumb_dev(dev: &IPortableDevice, oid: &str, out: &std::path::Path) -> bool {
        let Ok(st) = open_stream(dev, oid, &WPD_RESOURCE_THUMBNAIL) else { return false };
        let mut data: Vec<u8> = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut n = 0u32;
            let hr = st.Read(buf.as_mut_ptr() as *mut c_void, buf.len() as u32, Some(&mut n as *mut u32));
            if hr.is_err() || n == 0 {
                break;
            }
            data.extend_from_slice(&buf[..n as usize]);
            if data.len() > 4 * 1024 * 1024 {
                return false;
            }
        }
        !data.is_empty() && fs::write(out, data).is_ok()
    }

    unsafe fn copy_dev(
        dev: &IPortableDevice,
        oid: &str,
        out: &std::path::Path,
        ctl: &Ctl,
        on_bytes: &mut OnBytes,
    ) -> Result<CopyEnd, String> {
        let st = open_stream(dev, oid, &WPD_RESOURCE_DEFAULT)?;
        let mut f = fs::File::create(out).map_err(s)?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if let Some(e) = ctl.stop() {
                return Ok(e);
            }
            let mut n = 0u32;
            let hr = st.Read(buf.as_mut_ptr() as *mut c_void, buf.len() as u32, Some(&mut n as *mut u32));
            if hr.is_err() {
                return Err(format!("gagal membaca dari perangkat: {hr:?}"));
            }
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n as usize]).map_err(s)?;
            on_bytes(n as u64);
        }
        f.flush().map_err(s)?;
        Ok(CopyEnd::Done)
    }
}

#[cfg(not(windows))]
mod wpd {
    use super::*;
    use std::path::PathBuf;
    pub fn list(_busy: bool) -> Result<Vec<DeviceInfo>, String> {
        Ok(Vec::new())
    }
    pub fn scan(_: String, _: u64, _: Arc<ScanControl>, _: OnBatch) -> Result<usize, String> {
        Err("MTP hanya didukung di Windows".into())
    }
    pub fn roots(_: String) -> Result<Vec<Root>, String> {
        Err("MTP hanya didukung di Windows".into())
    }
    pub fn list_dir(_: String, _: String) -> Result<Vec<Entry>, String> {
        Err("MTP hanya didukung di Windows".into())
    }
    pub fn thumb(_: String, _: String, _: PathBuf) -> bool {
        false
    }
    pub fn copy(_: String, _: String, _: PathBuf, _: Ctl, _: OnBytes) -> Result<CopyEnd, String> {
        Err("MTP hanya didukung di Windows".into())
    }
}

// ---------------------------------------------------------------- pratinjau
/// USB: path asli (diizinkan di asset scope oleh command). MTP: file disalin ke cache sementara lalu path cache dikembalikan.
pub fn preview(device_id: &str, source_id: &str, file_name: &str, dir: &Path) -> Result<String, String> {
    if let Some(root) = device_id.strip_prefix(USB) {
        if !source_id.starts_with(root) {
            return Err("path di luar perangkat".into());
        }
        return Ok(source_id.to_string());
    }
    fs::create_dir_all(dir).map_err(s)?;
    let stem = thumb_name(device_id, source_id);
    let stem = stem.trim_end_matches(".jpg");
    let safe: String = file_name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let out = dir.join(format!("pv_{stem}_{safe}"));
    if out.is_file() {
        return Ok(out.to_string_lossy().to_string());
    }
    let part = dir.join(format!("pv_{stem}.part"));
    let ctl = Ctl { pause: Arc::new(AtomicBool::new(false)), cancel: Arc::new(AtomicBool::new(false)) };
    match copy(device_id, source_id, &part, &ctl, Box::new(|_| {})) {
        Ok(CopyEnd::Done) => {
            fs::rename(&part, &out).map_err(s)?;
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

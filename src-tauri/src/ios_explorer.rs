//! Akses perangkat Apple (iPhone/iPad) setara iTunes File Sharing, memakai crate pure-Rust `idevice`:
//! usbmuxd -> lockdownd -> installation_proxy -> house_arrest -> afc. Tidak butuh libimobiledevice (C).
//! Butuh iTunes / Apple Devices (Apple Mobile Device Service di 127.0.0.1:27015) terpasang di Windows.
//!
//! Semua panggilan `idevice` (async) dikurung di file ini dan dibungkus fungsi sinkron (`rt`), karena pemanggilnya
//! berjalan di thread `spawn_blocking`. Bila API `idevice` versi Anda sedikit berbeda, cukup sesuaikan file ini.
use crate::{
    devices::{make_item, CopyEnd, Ctl, DeviceInfo, OnBatch, OnBytes, ScanControl, IOS},
    explorer::{Entry, Root},
    scanner,
};
use base64::Engine;
use idevice::{
    afc::{opcode::AfcFopenMode, AfcClient},
    house_arrest::HouseArrestClient,
    installation_proxy::InstallationProxyClient,
    lockdown::LockdownClient,
    provider::IdeviceProvider,
    springboardservices::SpringBoardServicesClient,
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice},
    IdeviceService,
};
use tokio::io::AsyncWriteExt;
use std::{
    fs,
    future::Future,
    io::{Read, Write},
    path::Path,
    sync::Arc,
};

const LABEL: &str = "deeGallery";
const TRUST: &str = "Buka kunci iPhone dan ketuk 'Percayai' (Trust) pada layar perangkat";
const NO_MUX: &str = "Layanan Apple tidak ditemukan. Pasang iTunes atau Apple Devices dari Microsoft Store.";
const CHUNK: usize = 1024 * 1024;
const BATCH: usize = 100;

fn rt<F: Future>(f: F) -> F::Output {
    tauri::async_runtime::block_on(f)
}
fn s<E: ToString>(e: E) -> String {
    e.to_string()
}
fn friendly<E: ToString>(e: E) -> String {
    let m = e.to_string();
    let l = m.to_lowercase();
    if ["pair", "trust", "password", "lockdown", "hostid", "session"].iter().any(|k| l.contains(k)) {
        TRUST.into()
    } else {
        m
    }
}

pub fn join(base: &str, name: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), name)
}

async fn provider(udid: &str) -> Result<Box<dyn IdeviceProvider>, String> {
    let mut mux = UsbmuxdConnection::default().await.map_err(|_| NO_MUX.to_string())?;
    let dev = mux.get_device(udid).await.map_err(|_| "iPhone tidak ditemukan. Periksa kabel USB.".to_string())?;
    Ok(Box::new(dev.to_provider(UsbmuxdAddr::default(), LABEL)))
}

// ---------------------------------------------------------------- daftar perangkat
async fn device_name(mux: &mut UsbmuxdConnection, d: &UsbmuxdDevice) -> Result<String, String> {
    let prov = d.to_provider(UsbmuxdAddr::default(), LABEL);
    let mut lk = LockdownClient::connect(&prov).await.map_err(s)?;
    let pf = mux.get_pair_record(&d.udid).await.map_err(s)?;
    lk.start_session(&pf).await.map_err(s)?;
    // CATATAN API: pada beberapa versi idevice, get_value menerima (Option<&str>, Option<&str>).
    let v = lk.get_value(Some("DeviceName"), None).await.map_err(s)?;
    v.as_string().map(str::to_string).ok_or_else(|| "nama kosong".to_string())
}

pub fn list_devices() -> Result<Vec<DeviceInfo>, String> {
    rt(async {
        let mut mux = UsbmuxdConnection::default().await.map_err(|_| NO_MUX.to_string())?;
        let devs = mux.get_devices().await.map_err(s)?;
        let mut out = Vec::new();
        for d in devs {
            if !matches!(d.connection_type, Connection::Usb) {
                continue;
            }
            let (name, detail) = match device_name(&mut mux, &d).await {
                Ok(n) => (n, "Apple iOS".to_string()),
                Err(e) => ("iPhone / iPad".to_string(), friendly(e)),
            };
            out.push(DeviceInfo { id: format!("{IOS}{}", d.udid), kind: "ios".into(), name, detail });
        }
        Ok(out)
    })
}

/// Aplikasi pengguna dengan UIFileSharingEnabled == true (+ ikon bila tersedia).
pub fn list_apps(udid: &str) -> Result<Vec<Root>, String> {
    rt(async {
        let p = provider(udid).await?;
        let mut ip = InstallationProxyClient::connect(&*p).await.map_err(friendly)?;
        let apps = ip.get_apps(Some("User"), None).await.map_err(friendly)?;
        let mut sb = SpringBoardServicesClient::connect(&*p).await.ok();
        let mut out = Vec::new();
        for (bid, v) in apps {
            let Some(d) = v.as_dictionary() else { continue };
            if d.get("UIFileSharingEnabled").and_then(|x| x.as_boolean()) != Some(true) {
                continue;
            }
            let name = ["CFBundleDisplayName", "CFBundleName"]
                .iter()
                .find_map(|k| d.get(k).and_then(|x| x.as_string()))
                .unwrap_or(bid.as_str())
                .to_string();
            let icon = match sb.as_mut() {
                Some(c) => c
                    .get_icon_pngdata(bid.clone())
                    .await
                    .ok()
                    .map(|b| format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(b))),
                None => None,
            };
            out.push(Root { id: bid, name, icon });
        }
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(out)
    })
}

// ---------------------------------------------------------------- klien AFC
pub struct St {
    pub dir: bool,
    pub size: u64,
    pub mtime: i64,
}

pub struct Afc {
    c: AfcClient,
    /// Akar fisik AFC: "/" atau "/Documents" (tergantung versi iOS / jenis layanan). Path di luar modul ini selalu logis (mulai dari "/").
    root: String,
}

impl Afc {
    /// Root media perangkat (DCIM dll.).
    pub fn media(udid: &str) -> Result<Self, String> {
        rt(async {
            let p = provider(udid).await?;
            Ok(Afc { c: AfcClient::connect(&*p).await.map_err(friendly)?, root: "/".into() })
        })
    }

    /// Sandbox /Documents milik satu aplikasi (house_arrest).
    pub fn app(udid: &str, bundle_id: &str) -> Result<Self, String> {
        rt(async {
            let p = provider(udid).await?;
            let ha = HouseArrestClient::connect(&*p).await.map_err(friendly)?;
            let c = ha.vend_documents(bundle_id.to_string()).await.map_err(s)?;
            let mut a = Afc { c, root: "/".into() };
            // Deteksi akar: sebagian iOS menolak "/" (Permission Denied) tetapi mengizinkan "/Documents".
            let first = a.c.list_dir("/".to_string()).await.err();
            if let Some(e1) = first {
                if a.c.list_dir("/Documents".to_string()).await.is_ok() {
                    a.root = "/Documents".into();
                } else {
                    return Err(format!("{} (akar \"/\" dan \"/Documents\" sama-sama ditolak; pastikan aplikasi mengaktifkan File Sharing)", s(e1)));
                }
            }
            Ok(a)
        })
    }

    /// path logis -> path fisik di AFC.
    fn p(&self, path: &str) -> String {
        let l = path.trim_end_matches('/');
        if self.root == "/" {
            if l.is_empty() { "/".into() } else { path.to_string() }
        } else {
            format!("{}{}", self.root, if l.is_empty() { String::new() } else if l.starts_with('/') { l.to_string() } else { format!("/{l}") })
        }
    }

    pub fn list(&mut self, path: &str) -> Result<Vec<String>, String> {
        let v = rt(self.c.list_dir(self.p(path))).map_err(s)?;
        Ok(v.into_iter().filter(|n| n != "." && n != "..").collect())
    }

    pub fn stat(&mut self, path: &str) -> Result<St, String> {
        let fi = rt(self.c.get_file_info(self.p(path))).map_err(s)?;
        // CATATAN API: `modified` bertipe chrono::NaiveDateTime pada versi terbaru.
        Ok(St { dir: fi.st_ifmt == "S_IFDIR", size: fi.size as u64, mtime: fi.modified.and_utc().timestamp() })
    }

    pub fn mkdir(&mut self, path: &str) -> Result<(), String> {
        rt(self.c.mk_dir(self.p(path))).map_err(s)
    }

    pub fn rm(&mut self, path: &str) -> Result<(), String> {
        rt(self.c.remove_all(self.p(path))).map_err(s)
    }

    /// iPhone -> PC. Menulis per potongan; berhenti cepat bila dijeda/dibatalkan.
    pub fn read_to(&mut self, remote: &str, out: &Path, ctl: &Ctl, on_bytes: &mut OnBytes) -> Result<CopyEnd, String> {
        if let Some(e) = ctl.stop() {
            return Ok(e);
        }
        let phys = self.p(remote);
        let size = self.stat(remote)?.size;
        let mut f = fs::File::create(out).map_err(s)?;
        rt(async {
            let mut fd = self.c.open(phys.clone(), AfcFopenMode::RdOnly).await.map_err(s)?;
            let mut done = 0u64;
            let mut end = CopyEnd::Done;
            while done < size {
                if let Some(e) = ctl.stop() {
                    end = e;
                    break;
                }
                let b = fd.read_n(CHUNK).await.map_err(s)?;
                if b.is_empty() {
                    break;
                }
                f.write_all(&b).map_err(s)?;
                done += b.len() as u64;
                on_bytes(b.len() as u64);
            }
            let _ = fd.close().await;
            Ok::<CopyEnd, String>(end)
        })
        .and_then(|e| f.flush().map(|_| e).map_err(s))
    }

    /// PC -> iPhone.
    pub fn write_from(&mut self, local: &Path, remote: &str, ctl: &Ctl, on_bytes: &mut OnBytes) -> Result<CopyEnd, String> {
        if let Some(e) = ctl.stop() {
            return Ok(e);
        }
        let phys = self.p(remote);
        let mut f = fs::File::open(local).map_err(s)?;
        let r = rt(async {
            let mut fd = self.c.open(phys.clone(), AfcFopenMode::WrOnly).await.map_err(s)?;
            let mut buf = vec![0u8; CHUNK];
            let mut end = CopyEnd::Done;
            loop {
                if let Some(e) = ctl.stop() {
                    end = e;
                    break;
                }
                let n = f.read(&mut buf).map_err(s)?;
                if n == 0 {
                    break;
                }
                fd.write_all(&buf[..n]).await.map_err(s)?;
                on_bytes(n as u64);
            }
            let _ = fd.close().await;
            Ok::<CopyEnd, String>(end)
        });
        if !matches!(r, Ok(CopyEnd::Done)) {
            let _ = self.rm(remote); // jangan tinggalkan file setengah jadi di iPhone
        }
        r
    }

    /// Baca seluruh file ke memori (untuk thumbnail; dibatasi `limit` byte).
    pub fn read_all(&mut self, remote: &str, limit: u64) -> Result<Vec<u8>, String> {
        let phys = self.p(remote);
        let size = self.stat(remote)?.size;
        if size == 0 || size > limit {
            return Err("ukuran tidak sesuai".into());
        }
        rt(async {
            let mut fd = self.c.open(phys.clone(), AfcFopenMode::RdOnly).await.map_err(s)?;
            let mut all: Vec<u8> = Vec::with_capacity(size as usize);
            while (all.len() as u64) < size {
                let b = fd.read_n(CHUNK).await.map_err(s)?;
                if b.is_empty() {
                    break;
                }
                all.extend_from_slice(&b);
            }
            let _ = fd.close().await;
            Ok(all)
        })
    }
}

/// Isi satu direktori untuk Explorer (path root = "/").
pub fn list_entries(afc: &mut Afc, path: &str) -> Result<Vec<Entry>, String> {
    let base = if path.is_empty() { "/" } else { path };
    let mut out = Vec::new();
    for n in afc.list(base)? {
        let p = join(base, &n);
        let st = afc.stat(&p).ok();
        out.push(Entry {
            name: n,
            path: p,
            is_dir: st.as_ref().map_or(false, |x| x.dir),
            size: st.as_ref().map_or(0, |x| x.size),
            modified_at: st.as_ref().map_or(0, |x| x.mtime),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- media (DCIM) untuk tab Media Scan
pub fn scan_media(udid: &str, scan_id: u64, ctl: &Arc<ScanControl>, on_batch: &mut OnBatch) -> Result<usize, String> {
    let mut afc = Afc::media(udid)?;
    let mut stack = vec!["/DCIM".to_string()];
    let mut batch = Vec::with_capacity(BATCH);
    let mut total = 0usize;
    while let Some(dir) = stack.pop() {
        let names = match afc.list(&dir) {
            Ok(n) => n,
            Err(_) => continue,
        };
        for n in names {
            if !ctl.gate(scan_id, &mut || {}) {
                return Ok(total);
            }
            let p = join(&dir, &n);
            let ext = Path::new(&n).extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase());
            match ext {
                Some(e) if scanner::classify(&e).is_some() => {
                    let Ok(st) = afc.stat(&p) else { continue };
                    if let Some(it) = make_item(p, n, st.size as i64, st.mtime, false) {
                        batch.push(it);
                        total += 1;
                        if batch.len() >= BATCH {
                            on_batch(std::mem::take(&mut batch));
                        }
                    }
                }
                Some(_) => {}
                None => {
                    if afc.stat(&p).map_or(false, |x| x.dir) {
                        stack.push(p);
                    }
                }
            }
        }
    }
    if !batch.is_empty() {
        on_batch(batch);
    }
    Ok(total)
}

/// Thumbnail 160px untuk JPG/PNG (HEIC/video memakai ikon placeholder).
pub fn thumb(udid: &str, remote: &str, out: &Path) -> bool {
    let ext = Path::new(remote).extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).unwrap_or_default();
    if !["jpg", "jpeg", "png"].contains(&ext.as_str()) {
        return false;
    }
    let Ok(mut afc) = Afc::media(udid) else { return false };
    let Ok(data) = afc.read_all(remote, 40 * 1024 * 1024) else { return false };
    let Ok(img) = image::load_from_memory(&data) else { return false };
    img.thumbnail(160, 160).to_rgb8().save_with_format(out, image::ImageFormat::Jpeg).is_ok()
}

pub fn copy_media(udid: &str, remote: &str, out: &Path, ctl: &Ctl, mut on_bytes: OnBytes) -> Result<CopyEnd, String> {
    Afc::media(udid)?.read_to(remote, out, ctl, &mut on_bytes)
}

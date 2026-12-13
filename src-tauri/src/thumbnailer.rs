use crate::db::Store;
use image::{DynamicImage, ImageFormat};
use serde::Serialize;
use std::{
    fs,
    io::BufWriter,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Receiver, Sender},
        Mutex,
    },
    thread,
};
use tauri::{AppHandle, Emitter, Manager};

const THUMB: u32 = 320;

pub struct ThumbTx(pub Mutex<Sender<()>>);

/// thumb_path = None untuk audio (hanya durasi) atau thumbnail yang gagal dibuat.
#[derive(Serialize, Clone)]
struct ThumbReady {
    id: i64,
    thumb_path: Option<String>,
    duration_sec: Option<i64>,
}

#[derive(Serialize, Clone)]
struct ThumbProgress {
    pending: i64,
    total: i64,
}

pub fn start(app: &AppHandle) {
    let (tx, rx) = channel::<()>();
    app.manage(ThumbTx(Mutex::new(tx)));
    let handle = app.clone();
    thread::spawn(move || worker(handle, rx));
}

pub fn wake(app: &AppHandle) {
    if let Some(t) = app.try_state::<ThumbTx>() {
        if let Ok(tx) = t.0.lock() {
            let _ = tx.send(());
        }
    }
}

fn worker(app: AppHandle, rx: Receiver<()>) {
    while rx.recv().is_ok() {
        loop {
            while rx.try_recv().is_ok() {}
            thumbs_pass(&app);
            // true = ada wake baru (mis. user scroll) -> kerjakan thumbnail dulu, lalu lanjut ukur dimensi
            if !dims_pass(&app, &rx) {
                break;
            }
        }
    }
}

fn threads() -> usize {
    thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(2, 6)
}

fn thumbs_pass(app: &AppHandle) {
    loop {
        let (pending, counts) = {
            let store = app.state::<Store>();
            (store.pending_thumbs(16).unwrap_or_default(), store.thumb_counts().unwrap_or((0, 0)))
        };
        let _ = app.emit("media://thumb-progress", ThumbProgress { pending: counts.0, total: counts.1 });
        if pending.is_empty() {
            break;
        }
        let n = threads();
        let chunk = (pending.len() + n - 1) / n;
        let progress = AtomicBool::new(false);
        thread::scope(|s| {
            for part in pending.chunks(chunk) {
                let progress = &progress;
                s.spawn(move || {
                    for job in part {
                        if process(app, job) {
                            progress.store(true, Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        if !progress.load(Ordering::Relaxed) {
            break;
        }
    }
}

/// Ukur lebar/tinggi (sadar rotasi EXIF/video) di latar belakang untuk filter landscape/portrait.
fn dims_pass(app: &AppHandle, rx: &Receiver<()>) -> bool {
    let mut did = false;
    loop {
        if rx.try_recv().is_ok() {
            return true;
        }
        let jobs = {
            let store = app.state::<Store>();
            store.pending_dims(48).unwrap_or_default()
        };
        if jobs.is_empty() {
            break;
        }
        did = true;
        let n = threads();
        let chunk = (jobs.len() + n - 1) / n;
        let progress = AtomicBool::new(false);
        thread::scope(|s| {
            for part in jobs.chunks(chunk) {
                let progress = &progress;
                s.spawn(move || {
                    for (id, path, kind) in part {
                        let (w, h) = probe_dims(path, kind).unwrap_or((-1, -1));
                        if app.state::<Store>().set_dims(*id, w, h).is_ok() {
                            progress.store(true, Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        if !progress.load(Ordering::Relaxed) {
            break;
        }
    }
    if did {
        let _ = app.emit("media://dims-done", ());
    }
    false
}

fn exif_orientation(path: &str) -> Option<u32> {
    let f = fs::File::open(path).ok()?;
    let mut rd = std::io::BufReader::new(f);
    let ex = exif::Reader::new().read_from_container(&mut rd).ok()?;
    ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?.value.get_uint(0)
}

fn probe_dims(path: &str, kind: &str) -> Option<(i64, i64)> {
    if kind == "photo" {
        if let Ok((w, h)) = image::image_dimensions(path) {
            let swap = exif_orientation(path).map(|o| (5..=8).contains(&o)).unwrap_or(false);
            let (w, h) = (w as i64, h as i64);
            return Some(if swap { (h, w) } else { (w, h) });
        }
        if let Some(d) = ffprobe_dims(path) {
            return Some(d);
        }
        return shell_dims(path);
    }
    ffprobe_dims(path)
}

fn ffprobe_dims(path: &str) -> Option<(i64, i64)> {
    let mut c = Command::new("ffprobe");
    c.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height:stream_tags=rotate:stream_side_data=rotation",
        "-of",
        "default=noprint_wrappers=1",
        path,
    ])
    .stdin(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    let (mut w, mut h, mut rot) = (0i64, 0i64, 0i64);
    for line in s.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("width=") {
            w = v.parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("height=") {
            h = v.parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("TAG:rotate=").or_else(|| line.strip_prefix("rotation=")) {
            rot = v.parse::<f64>().map(|r| r as i64).unwrap_or(0);
        }
    }
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(if rot.abs() % 180 == 90 { (h, w) } else { (w, h) })
}

/// Fallback HEIC dll: rasio thumbnail Shell sudah cukup untuk menentukan orientasi.
fn shell_dims(path: &str) -> Option<(i64, i64)> {
    #[cfg(windows)]
    {
        if let Some(img) = shell::thumb(path, 256) {
            return Some((img.width() as i64, img.height() as i64));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
    None
}

fn process(app: &AppHandle, job: &(i64, String, String)) -> bool {
    let (id, path, kind) = (job.0, job.1.as_str(), job.2.as_str());
    let store = app.state::<Store>();
    let name = format!("{id}.webp");
    let out = store.thumb_dir.join(&name);

    let mut duration: Option<i64> = None;
    let ok = match kind {
        "photo" => photo_thumb(path, &out, &store.thumb_dir, id),
        "video" => {
            duration = probe_duration(path);
            ffmpeg_frame(path, &out, &store.thumb_dir, id, &["1", "0"]) || shell_thumb(path, &out)
        }
        // audio: hanya durasi, tidak ada thumbnail (thumb_path '' = sudah diproses)
        "audio" => {
            duration = probe_duration(path);
            false
        }
        _ => false,
    };
    if let Some(d) = duration {
        let _ = store.set_duration(id, d);
    }

    let value = if ok { name } else { String::new() };
    let saved = store.set_thumb(id, &value).is_ok();
    if saved && (ok || duration.is_some()) {
        let _ = app.emit(
            "media://thumb-ready",
            ThumbReady {
                id,
                thumb_path: if ok { Some(out.to_string_lossy().to_string()) } else { None },
                duration_sec: duration,
            },
        );
    }
    saved
}

/// Urutan: decoder `image` -> thumbnail Windows Shell (HEIC dll, sama dengan Explorer/Photos) -> ffmpeg.
fn photo_thumb(path: &str, out: &Path, tmp_dir: &Path, id: i64) -> bool {
    if let Ok(img) = image::open(path) {
        return save_webp(&img, out);
    }
    if shell_thumb(path, out) {
        return true;
    }
    ffmpeg_frame(path, out, tmp_dir, id, &[""])
}

fn save_webp(img: &DynamicImage, out: &Path) -> bool {
    let t = DynamicImage::ImageRgba8(img.thumbnail(THUMB, THUMB).to_rgba8());
    let Ok(f) = fs::File::create(out) else { return false };
    let mut w = BufWriter::new(f);
    let ok = t.write_to(&mut w, ImageFormat::WebP).is_ok();
    drop(w);
    if !ok {
        let _ = fs::remove_file(out);
    }
    ok
}

fn cmd(name: &str) -> Command {
    let mut c = Command::new(name);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Ambil 1 frame via ffmpeg. `seeks`: daftar offset -ss yang dicoba berurutan ("" = tanpa seek).
fn ffmpeg_frame(path: &str, out: &Path, tmp_dir: &Path, id: i64, seeks: &[&str]) -> bool {
    let tmp = tmp_dir.join(format!("{id}.tmp.png"));
    for &ss in seeks {
        let _ = fs::remove_file(&tmp);
        let mut c = cmd("ffmpeg");
        c.args(["-v", "error"]);
        if !ss.is_empty() {
            c.args(["-ss", ss]);
        }
        c.args(["-i", path, "-frames:v", "1", "-vf", "scale=320:-2", "-y"]).arg(&tmp);
        let status = c.status();
        let produced = tmp.metadata().map(|m| m.len() > 0).unwrap_or(false);
        if matches!(status, Ok(s) if s.success()) && produced {
            let ok = image::open(&tmp).map(|i| save_webp(&i, out)).unwrap_or(false);
            let _ = fs::remove_file(&tmp);
            return ok;
        }
    }
    let _ = fs::remove_file(&tmp);
    false
}

fn probe_duration(path: &str) -> Option<i64> {
    let mut c = Command::new("ffprobe");
    c.args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", path])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    s.trim().parse::<f64>().ok().map(|d| d.round() as i64)
}

/// Thumbnail dari Windows Shell (butuh codec terpasang di Windows, mis. HEIF/HEVC Extensions untuk HEIC).
fn shell_thumb(path: &str, out: &Path) -> bool {
    #[cfg(windows)]
    {
        if let Some(img) = shell::thumb(path, THUMB as i32) {
            return save_webp(&img, out);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, out);
    }
    false
}

#[cfg(windows)]
mod shell {
    use image::{DynamicImage, RgbaImage};
    use std::{ffi::c_void, mem::size_of};
    use windows::{
        core::HSTRING,
        Win32::{
            Foundation::SIZE,
            Graphics::Gdi::{
                DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP,
                HGDIOBJ,
            },
            System::Com::{CoInitializeEx, IBindCtx, COINIT_APARTMENTTHREADED},
            UI::Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY,
            },
        },
    };

    pub fn thumb(path: &str, size: i32) -> Option<DynamicImage> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(&HSTRING::from(path), None::<&IBindCtx>).ok()?;
            let hbmp = factory
                .GetImage(SIZE { cx: size, cy: size }, SIIGBF_BIGGERSIZEOK | SIIGBF_THUMBNAILONLY)
                .ok()?;
            let img = read_bitmap(hbmp);
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            img
        }
    }

    unsafe fn read_bitmap(hbmp: HBITMAP) -> Option<DynamicImage> {
        let hdc = GetDC(None);
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        // panggilan pertama tanpa buffer: mengisi ukuran bitmap ke header
        if GetDIBits(hdc, hbmp, 0, 0, None, &mut bi, DIB_RGB_COLORS) == 0 {
            ReleaseDC(None, hdc);
            return None;
        }
        let w = bi.bmiHeader.biWidth;
        let h = bi.bmiHeader.biHeight.abs();
        if w <= 0 || h <= 0 {
            ReleaseDC(None, hdc);
            return None;
        }
        bi.bmiHeader.biHeight = -h; // top-down
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = 0; // BI_RGB
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        let lines = GetDIBits(
            hdc,
            hbmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut bi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, hdc);
        if lines == 0 {
            return None;
        }
        // BGRA (premultiplied) -> RGBA
        let has_alpha = buf.chunks_exact(4).any(|p| p[3] != 0);
        for p in buf.chunks_exact_mut(4) {
            let (b, g, r, a) = (p[0], p[1], p[2], p[3]);
            if !has_alpha {
                p[0] = r;
                p[1] = g;
                p[2] = b;
                p[3] = 255;
            } else if a == 0 || a == 255 {
                p[0] = r;
                p[1] = g;
                p[2] = b;
            } else {
                let un = |c: u8| (((c as u32) * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                p[0] = un(r);
                p[1] = un(g);
                p[2] = un(b);
            }
        }
        RgbaImage::from_raw(w as u32, h as u32, buf).map(DynamicImage::ImageRgba8)
    }
}

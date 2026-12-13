use rusqlite::{params, params_from_iter, types::Value, Connection};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS watched_folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT UNIQUE NOT NULL,
    added_at INTEGER NOT NULL,
    last_scanned_at INTEGER DEFAULT 0
);

CREATE TABLE IF NOT EXISTS media_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    folder_id INTEGER NOT NULL,
    file_path TEXT UNIQUE NOT NULL,
    file_name TEXT NOT NULL,
    media_type TEXT NOT NULL CHECK(media_type IN ('photo','video','audio')),
    extension TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    taken_at INTEGER NOT NULL,
    year_month TEXT NOT NULL,
    date_group TEXT NOT NULL,
    thumb_path TEXT,
    duration_sec INTEGER DEFAULT 0,
    width INTEGER NOT NULL DEFAULT 0,
    height INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(folder_id) REFERENCES watched_folders(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_media_type_time ON media_items(media_type, taken_at DESC);
CREATE INDEX IF NOT EXISTS idx_media_year_month ON media_items(media_type, year_month);
CREATE INDEX IF NOT EXISTS idx_media_folder ON media_items(folder_id);
CREATE INDEX IF NOT EXISTS idx_media_date ON media_items(media_type, date_group);
CREATE INDEX IF NOT EXISTS idx_media_pending ON media_items(taken_at DESC) WHERE thumb_path IS NULL;

CREATE TABLE IF NOT EXISTS app_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

pub struct Store {
    conn: Mutex<Connection>,
    pub thumb_dir: PathBuf,
    prio: Mutex<Vec<i64>>,
}

pub struct NewItem {
    pub folder_id: i64,
    pub file_path: String,
    pub file_name: String,
    pub media_type: &'static str,
    pub extension: String,
    pub file_size: i64,
    pub taken_at: i64,
    pub year_month: String,
    pub date_group: String,
}

#[derive(Serialize, Clone)]
pub struct Folder {
    pub id: i64,
    pub path: String,
    pub added_at: i64,
    pub last_scanned_at: i64,
    pub item_count: i64,
}

#[derive(Serialize, Clone)]
pub struct Item {
    pub id: i64,
    pub folder_id: i64,
    pub file_path: String,
    pub file_name: String,
    pub media_type: String,
    pub extension: String,
    pub file_size: i64,
    pub taken_at: i64,
    pub year_month: String,
    pub date_group: String,
    pub thumb_path: Option<String>,
    pub duration_sec: i64,
    pub folder_path: String,
}

#[derive(Serialize, Clone)]
pub struct Day {
    pub date: String,
    pub count: i64,
}

#[derive(Serialize, Clone)]
pub struct Bucket {
    pub year_month: String,
    pub count: i64,
    pub offset: i64,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Deserialize, Serialize, Default, Clone)]
#[serde(default)]
pub struct Filter {
    pub kind: Option<String>,      // "photo" | "video" (tab galeri)
    pub size_min: Option<i64>,     // byte
    pub size_max: Option<i64>,
    pub date_from: Option<String>, // YYYY-MM-DD (inklusif)
    pub date_to: Option<String>,
    pub orient: Option<String>,    // "landscape" | "portrait" | "square" (selisih lebar/tinggi <= 2%)
    pub ratio_min: Option<f64>,    // lebar/tinggi setelah rotasi (inklusif)
    pub ratio_max: Option<f64>,
    pub dur_min: Option<i64>,      // detik
    pub dur_max: Option<i64>,
    pub exts: Vec<String>,
    pub text: Vec<String>,         // potongan nama file (semua harus cocok)
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn filter(tab: &str, folder: Option<i64>, f: &Filter) -> (String, Vec<Value>) {
    let audio = tab == "audio";
    let base: &str = if audio {
        "m.media_type = 'audio'"
    } else {
        match f.kind.as_deref() {
            Some("photo") => "m.media_type = 'photo'",
            Some("video") => "m.media_type = 'video'",
            _ => "m.media_type IN ('photo','video')",
        }
    };
    let mut sql = base.to_string();
    let mut p: Vec<Value> = Vec::new();
    if let Some(x) = folder {
        sql.push_str(" AND m.folder_id = ?");
        p.push(Value::Integer(x));
    }
    if let Some(v) = f.size_min {
        sql.push_str(" AND m.file_size >= ?");
        p.push(Value::Integer(v));
    }
    if let Some(v) = f.size_max {
        sql.push_str(" AND m.file_size <= ?");
        p.push(Value::Integer(v));
    }
    if let Some(v) = &f.date_from {
        sql.push_str(" AND m.date_group >= ?");
        p.push(Value::Text(v.clone()));
    }
    if let Some(v) = &f.date_to {
        sql.push_str(" AND m.date_group <= ?");
        p.push(Value::Text(v.clone()));
    }
    if !audio {
        match f.orient.as_deref() {
            Some("landscape") => sql.push_str(" AND m.height > 0 AND m.width > m.height * 1.02"),
            Some("portrait") => sql.push_str(" AND m.width > 0 AND m.height > m.width * 1.02"),
            Some("square") => sql.push_str(
                " AND m.width > 0 AND m.height > 0 AND m.width <= m.height * 1.02 AND m.height <= m.width * 1.02",
            ),
            _ => {}
        }
    }
    if !audio && (f.ratio_min.is_some() || f.ratio_max.is_some()) {
        sql.push_str(" AND m.width > 0 AND m.height > 0");
        if let Some(v) = f.ratio_min {
            sql.push_str(" AND (m.width * 1.0 / m.height) >= ?");
            p.push(Value::Real(v));
        }
        if let Some(v) = f.ratio_max {
            sql.push_str(" AND (m.width * 1.0 / m.height) <= ?");
            p.push(Value::Real(v));
        }
    }
    if let Some(v) = f.dur_min {
        sql.push_str(" AND m.duration_sec >= ?");
        p.push(Value::Integer(v));
    }
    if let Some(v) = f.dur_max {
        sql.push_str(" AND m.duration_sec <= ?");
        p.push(Value::Integer(v));
    }
    if !f.exts.is_empty() {
        let ph = vec!["?"; f.exts.len()].join(",");
        sql.push_str(&format!(" AND m.extension IN ({ph})"));
        for e in &f.exts {
            p.push(Value::Text(e.trim_start_matches('.').to_lowercase()));
        }
    }
    for t in &f.text {
        sql.push_str(" AND m.file_name LIKE ? ESCAPE '\\'");
        p.push(Value::Text(format!("%{}%", like_escape(t))));
    }
    (sql, p)
}

impl Store {
    pub fn open(db_path: &Path, thumb_dir: PathBuf) -> rusqlite::Result<Store> {
        let conn = Connection::open(db_path)?;
        conn.execute_batch(SCHEMA)?;
        // Migrasi: kolom dimensi (untuk filter landscape/portrait). 0 = belum diukur, -1 = gagal.
        let has_dims = {
            let mut st = conn.prepare("SELECT 1 FROM pragma_table_info('media_items') WHERE name = 'width'")?;
            st.exists([])?
        };
        if !has_dims {
            conn.execute_batch(
                "ALTER TABLE media_items ADD COLUMN width INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE media_items ADD COLUMN height INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_media_nodims ON media_items(media_type, taken_at DESC) WHERE width = 0;",
        )?;
        // Sekali saja: coba ulang thumbnail yang sebelumnya gagal (mis. HEIC) karena jalur Shell baru ditambahkan.
        let retried = conn
            .query_row("SELECT 1 FROM app_state WHERE key = 'thumb_retry_v1'", [], |_| Ok(()))
            .is_ok();
        if !retried {
            conn.execute(
                "UPDATE media_items SET thumb_path = NULL WHERE thumb_path = '' AND media_type IN ('photo','video')",
                [],
            )?;
            conn.execute("INSERT OR REPLACE INTO app_state(key, value) VALUES('thumb_retry_v1', '1')", [])?;
        }
        // Sekali saja: ukur ulang dimensi video (logika rotasi/SAR baru) dan yang sebelumnya gagal.
        let dims_done = conn
            .query_row("SELECT 1 FROM app_state WHERE key = 'dims_retry_v2'", [], |_| Ok(()))
            .is_ok();
        if !dims_done {
            conn.execute(
                "UPDATE media_items SET width = 0, height = 0 WHERE media_type = 'video' OR width < 0",
                [],
            )?;
            conn.execute("INSERT OR REPLACE INTO app_state(key, value) VALUES('dims_retry_v2', '1')", [])?;
        }
        // Sekali saja (v3): ukur ulang semua video dengan jalur probe baru (ffprobe penuh -> ffmpeg -> thumbnail).
        let dims_v3 = conn
            .query_row("SELECT 1 FROM app_state WHERE key = 'dims_retry_v3'", [], |_| Ok(()))
            .is_ok();
        if !dims_v3 {
            conn.execute("UPDATE media_items SET width = 0, height = 0 WHERE media_type = 'video'", [])?;
            conn.execute("INSERT OR REPLACE INTO app_state(key, value) VALUES('dims_retry_v3', '1')", [])?;
        }
        // Setiap peluncuran: coba lagi yang pernah gagal (-1), supaya tidak "terkunci" selamanya.
        conn.execute("UPDATE media_items SET width = 0, height = 0 WHERE width < 0", [])?;
        Ok(Store { conn: Mutex::new(conn), thumb_dir, prio: Mutex::new(Vec::new()) })
    }

    fn c(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---------- folders ----------
    pub fn add_folder(&self, path: &str) -> rusqlite::Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT OR IGNORE INTO watched_folders(path, added_at) VALUES(?1, ?2)",
            params![path, now()],
        )?;
        c.query_row("SELECT id FROM watched_folders WHERE path = ?1", [path], |r| r.get(0))
    }

    pub fn list_folders(&self) -> rusqlite::Result<Vec<Folder>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT f.id, f.path, f.added_at, f.last_scanned_at,
                    (SELECT COUNT(*) FROM media_items m WHERE m.folder_id = f.id)
             FROM watched_folders f ORDER BY f.id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Folder {
                id: r.get(0)?,
                path: r.get(1)?,
                added_at: r.get(2)?,
                last_scanned_at: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                item_count: r.get(4)?,
            })
        })?;
        rows.collect()
    }

    /// Menghapus folder (rows ikut terhapus via CASCADE). Mengembalikan nama file thumbnail yang harus dihapus.
    pub fn remove_folder(&self, id: i64) -> rusqlite::Result<Vec<String>> {
        let c = self.c();
        let names: Vec<String> = {
            let mut st = c.prepare(
                "SELECT thumb_path FROM media_items
                 WHERE folder_id = ?1 AND thumb_path IS NOT NULL AND thumb_path != ''",
            )?;
            let rows = st.query_map([id], |r| r.get::<_, String>(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        c.execute("DELETE FROM watched_folders WHERE id = ?1", [id])?;
        Ok(names)
    }

    pub fn touch_scanned(&self, id: i64) -> rusqlite::Result<()> {
        self.c().execute(
            "UPDATE watched_folders SET last_scanned_at = ?1 WHERE id = ?2",
            params![now(), id],
        )?;
        Ok(())
    }

    // ---------- scanner ----------
    pub fn existing_paths(&self, folder_id: i64) -> rusqlite::Result<HashMap<String, (i64, Option<String>)>> {
        let c = self.c();
        let mut st = c.prepare("SELECT file_path, id, thumb_path FROM media_items WHERE folder_id = ?1")?;
        let rows = st.query_map([folder_id], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?))))?;
        let mut m = HashMap::new();
        for r in rows {
            let (k, v) = r?;
            m.insert(k, v);
        }
        Ok(m)
    }

    pub fn insert_batch(&self, items: &[NewItem]) -> rusqlite::Result<usize> {
        let mut g = self.c();
        let tx = g.transaction()?;
        let mut n = 0;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR IGNORE INTO media_items
                 (folder_id, file_path, file_name, media_type, extension, file_size, taken_at, year_month, date_group)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            )?;
            for i in items {
                n += st.execute(params![
                    i.folder_id, i.file_path, i.file_name, i.media_type, i.extension,
                    i.file_size, i.taken_at, i.year_month, i.date_group
                ])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    pub fn delete_items(&self, ids: &[i64]) -> rusqlite::Result<()> {
        let mut g = self.c();
        let tx = g.transaction()?;
        for id in ids {
            tx.execute("DELETE FROM media_items WHERE id = ?1", [id])?;
        }
        tx.commit()
    }

    // ---------- thumbnails ----------
    /// Antrean thumbnail: item yang sedang terlihat di layar (set_priority) didahulukan, sisanya terbaru dulu.
    pub fn pending_thumbs(&self, limit: i64) -> rusqlite::Result<Vec<(i64, String, String)>> {
        let prio: Vec<i64> = self.prio.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let c = self.c();
        let mut out: Vec<(i64, String, String)> = Vec::new();
        if !prio.is_empty() {
            let ph = vec!["?"; prio.len()].join(",");
            let sql = format!(
                "SELECT id, file_path, media_type FROM media_items WHERE thumb_path IS NULL AND id IN ({ph})"
            );
            let mut st = c.prepare(&sql)?;
            let rows = st.query_map(params_from_iter(prio.iter()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            let mut found: Vec<(i64, String, String)> = rows.collect::<rusqlite::Result<_>>()?;
            let pos: HashMap<i64, usize> = prio.iter().enumerate().map(|(i, &id)| (id, i)).collect();
            found.sort_by_key(|r| pos.get(&r.0).copied().unwrap_or(usize::MAX));
            found.truncate(limit as usize);
            out = found;
        }
        if (out.len() as i64) < limit {
            let mut st = c.prepare(
                "SELECT id, file_path, media_type FROM media_items
                 WHERE thumb_path IS NULL ORDER BY taken_at DESC LIMIT ?1",
            )?;
            let rows = st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            for r in rows {
                let r: (i64, String, String) = r?;
                if out.len() as i64 >= limit {
                    break;
                }
                if !out.iter().any(|o| o.0 == r.0) {
                    out.push(r);
                }
            }
        }
        Ok(out)
    }

    pub fn set_priority(&self, ids: Vec<i64>) {
        *self.prio.lock().unwrap_or_else(|e| e.into_inner()) = ids;
    }

    /// (thumbnail foto/video yang belum dibuat, total foto/video)
    pub fn thumb_counts(&self) -> rusqlite::Result<(i64, i64)> {
        let c = self.c();
        let pending = c.query_row(
            "SELECT COUNT(*) FROM media_items WHERE thumb_path IS NULL AND media_type IN ('photo','video')",
            [],
            |r| r.get(0),
        )?;
        let total = c.query_row(
            "SELECT COUNT(*) FROM media_items WHERE media_type IN ('photo','video')",
            [],
            |r| r.get(0),
        )?;
        Ok((pending, total))
    }

    /// name kosong = gagal / tidak didukung / audio (sudah diproses, tidak dicoba ulang)
    pub fn set_thumb(&self, id: i64, name: &str) -> rusqlite::Result<()> {
        self.c().execute("UPDATE media_items SET thumb_path = ?1 WHERE id = ?2", params![name, id])?;
        Ok(())
    }

    pub fn set_duration(&self, id: i64, sec: i64) -> rusqlite::Result<()> {
        self.c().execute("UPDATE media_items SET duration_sec = ?1 WHERE id = ?2", params![sec, id])?;
        Ok(())
    }

    // ---------- dimensi (orientasi) ----------
    /// Foto dan video dicampur (terbaru dulu) supaya keduanya cepat terukur.
    pub fn pending_dims(&self, limit: i64) -> rusqlite::Result<Vec<(i64, String, String)>> {
        let c = self.c();
        let mut st = c.prepare_cached(
            "SELECT id, file_path, media_type FROM media_items
             WHERE width = 0 AND media_type IN ('photo','video') ORDER BY taken_at DESC LIMIT ?1",
        )?;
        let rows = st.query_map(params![limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let out: Vec<(i64, String, String)> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(out)
    }

    pub fn set_dims(&self, id: i64, w: i64, h: i64) -> rusqlite::Result<()> {
        self.c().execute("UPDATE media_items SET width = ?1, height = ?2 WHERE id = ?3", params![w, h, id])?;
        Ok(())
    }

    /// (belum diukur, total foto+video) untuk indikator progres filter bentuk/rasio.
    pub fn dims_counts(&self) -> rusqlite::Result<(i64, i64)> {
        self.c().query_row(
            "SELECT COALESCE(SUM(width = 0), 0), COUNT(*) FROM media_items WHERE media_type IN ('photo','video')",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
    }

    // ---------- query timeline / items ----------
    pub fn buckets(&self, tab: &str, folder: Option<i64>, f: &Filter) -> rusqlite::Result<Vec<Bucket>> {
        let (w, p) = filter(tab, folder, f);
        let sql = format!(
            "SELECT m.year_month, COUNT(*) FROM media_items m WHERE {w}
             GROUP BY m.year_month ORDER BY m.year_month DESC"
        );
        let c = self.c();
        let mut st = c.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(p), |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = Vec::new();
        let mut off = 0;
        for r in rows {
            let (ym, cnt) = r?;
            out.push(Bucket { year_month: ym, count: cnt, offset: off });
            off += cnt;
        }
        Ok(out)
    }

    /// Jumlah item per hari (urutan sama dengan items(): terbaru dulu) untuk header grup harian.
    pub fn days(&self, tab: &str, folder: Option<i64>, f: &Filter) -> rusqlite::Result<Vec<Day>> {
        let (w, p) = filter(tab, folder, f);
        let sql = format!(
            "SELECT m.date_group, COUNT(*) FROM media_items m WHERE {w}
             GROUP BY m.date_group ORDER BY m.date_group DESC"
        );
        let c = self.c();
        let mut st = c.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(p), |r| Ok(Day { date: r.get(0)?, count: r.get(1)? }))?;
        rows.collect()
    }

    pub fn items(&self, tab: &str, folder: Option<i64>, f: &Filter, offset: i64, limit: i64) -> rusqlite::Result<Vec<Item>> {
        let (w, mut p) = filter(tab, folder, f);
        p.push(Value::Integer(limit));
        p.push(Value::Integer(offset));
        let sql = format!(
            "SELECT m.id, m.folder_id, m.file_path, m.file_name, m.media_type, m.extension, m.file_size,
                    m.taken_at, m.year_month, m.date_group, m.thumb_path, m.duration_sec, f.path
             FROM media_items m JOIN watched_folders f ON f.id = m.folder_id
             WHERE {w} ORDER BY m.taken_at DESC, m.id DESC LIMIT ? OFFSET ?"
        );
        let c = self.c();
        let mut st = c.prepare(&sql)?;
        let dir = &self.thumb_dir;
        let rows = st.query_map(params_from_iter(p), |r| {
            let t: Option<String> = r.get(10)?;
            Ok(Item {
                id: r.get(0)?,
                folder_id: r.get(1)?,
                file_path: r.get(2)?,
                file_name: r.get(3)?,
                media_type: r.get(4)?,
                extension: r.get(5)?,
                file_size: r.get(6)?,
                taken_at: r.get(7)?,
                year_month: r.get(8)?,
                date_group: r.get(9)?,
                thumb_path: t.filter(|s| !s.is_empty()).map(|s| dir.join(s).to_string_lossy().to_string()),
                duration_sec: r.get::<_, Option<i64>>(11)?.unwrap_or(0),
                folder_path: r.get(12)?,
            })
        })?;
        rows.collect()
    }

    pub fn has_path(&self, path: &str) -> bool {
        self.c()
            .query_row("SELECT 1 FROM media_items WHERE file_path = ?1", [path], |_| Ok(()))
            .is_ok()
    }

    // ---------- app_state ----------
    pub fn set_state(&self, entries: &HashMap<String, String>) -> rusqlite::Result<()> {
        let mut g = self.c();
        let tx = g.transaction()?;
        for (k, v) in entries {
            tx.execute(
                "INSERT INTO app_state(key, value) VALUES(?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, v],
            )?;
        }
        tx.commit()
    }

    pub fn get_state(&self) -> rusqlite::Result<HashMap<String, String>> {
        let c = self.c();
        let mut st = c.prepare("SELECT key, value FROM app_state")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect()
    }
}

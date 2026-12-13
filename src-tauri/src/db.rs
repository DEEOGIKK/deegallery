use rusqlite::{params, params_from_iter, types::Value, Connection};
use serde::Serialize;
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

fn filter(tab: &str, folder: Option<i64>) -> (String, Vec<Value>) {
    let mut sql = if tab == "audio" {
        "m.media_type = 'audio'".to_string()
    } else {
        "m.media_type IN ('photo','video')".to_string()
    };
    let mut p = Vec::new();
    if let Some(f) = folder {
        sql.push_str(" AND m.folder_id = ?");
        p.push(Value::Integer(f));
    }
    (sql, p)
}

impl Store {
    pub fn open(db_path: &Path, thumb_dir: PathBuf) -> rusqlite::Result<Store> {
        let conn = Connection::open(db_path)?;
        conn.execute_batch(SCHEMA)?;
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

    // ---------- query timeline / items ----------
    pub fn buckets(&self, tab: &str, folder: Option<i64>) -> rusqlite::Result<Vec<Bucket>> {
        let (w, p) = filter(tab, folder);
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
    pub fn days(&self, tab: &str, folder: Option<i64>) -> rusqlite::Result<Vec<Day>> {
        let (w, p) = filter(tab, folder);
        let sql = format!(
            "SELECT m.date_group, COUNT(*) FROM media_items m WHERE {w}
             GROUP BY m.date_group ORDER BY m.date_group DESC"
        );
        let c = self.c();
        let mut st = c.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(p), |r| Ok(Day { date: r.get(0)?, count: r.get(1)? }))?;
        rows.collect()
    }

    pub fn items(&self, tab: &str, folder: Option<i64>, offset: i64, limit: i64) -> rusqlite::Result<Vec<Item>> {
        let (w, mut p) = filter(tab, folder);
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

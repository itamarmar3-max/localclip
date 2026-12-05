//! SQLite storage: clips, file lists, full-text index, exclusions and settings.
//!
//! Large payloads (images) live as files under `<data>/blobs`; the database only
//! keeps their names. The FTS5 index uses the trigram tokenizer so that any
//! substring matches — needed for Hebrew, where prefixes (ו/ה/ב/ל/מ/ש) are glued
//! to words.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params, params_from_iter};

use crate::model::*;

/// Default password-manager processes excluded on first run.
pub const DEFAULT_EXCLUSIONS: &[&str] = &[
    "keepass.exe",
    "keepassxc.exe",
    "1password.exe",
    "bitwarden.exe",
    "lastpass.exe",
    "dashlane.exe",
    "enpass.exe",
    "nordpass.exe",
    "roboform.exe",
    "keeperpasswordmanager.exe",
    "proton pass.exe",
    "protonpass.exe",
    "pwsafe.exe",
];

const FTS_TEXT_LIMIT: usize = 100_000;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS clips(
    id             INTEGER PRIMARY KEY,
    kind           INTEGER NOT NULL,
    flags          INTEGER NOT NULL DEFAULT 0,
    hash           BLOB NOT NULL,
    created_at     INTEGER NOT NULL,
    last_copied_at INTEGER NOT NULL,
    copy_count     INTEGER NOT NULL DEFAULT 1,
    use_count      INTEGER NOT NULL DEFAULT 0,
    pinned         INTEGER NOT NULL DEFAULT 0,
    title          TEXT,
    text           TEXT,
    html           BLOB,
    rtf            BLOB,
    blob_name      TEXT,
    thumb_name     TEXT,
    width          INTEGER NOT NULL DEFAULT 0,
    height         INTEGER NOT NULL DEFAULT 0,
    byte_size      INTEGER NOT NULL DEFAULT 0,
    file_count     INTEGER NOT NULL DEFAULT 0,
    source_exe     TEXT,
    source_title   TEXT,
    UNIQUE(kind, hash)
);
CREATE INDEX IF NOT EXISTS clips_recent ON clips(last_copied_at DESC);
CREATE INDEX IF NOT EXISTS clips_pinned ON clips(pinned) WHERE pinned=1;
CREATE TABLE IF NOT EXISTS clip_files(
    clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
    idx     INTEGER NOT NULL,
    path    TEXT NOT NULL,
    size    INTEGER,
    is_dir  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(clip_id, idx)
);
CREATE VIRTUAL TABLE IF NOT EXISTS clips_fts USING fts5(
    body, tokenize='trigram', content='', contentless_delete=1
);
CREATE TABLE IF NOT EXISTS folders(
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    sort INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS clip_folders(
    clip_id   INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    PRIMARY KEY(clip_id, folder_id)
);
CREATE INDEX IF NOT EXISTS clip_folders_folder ON clip_folders(folder_id);
CREATE TABLE IF NOT EXISTS exclusions(exe_name TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT);
"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    All,
    Text,
    Images,
    Files,
    Pinned,
    /// A user-created folder tab.
    Folder(i64),
}

#[derive(Clone, Debug)]
pub struct Query {
    pub text: String,
    pub filter: Filter,
    pub pinned_first: bool,
    pub sort_by_use: bool,
    pub limit: i64,
    pub offset: i64,
}

impl Default for Query {
    fn default() -> Self {
        Query { text: String::new(), filter: Filter::All, pinned_first: false, sort_by_use: false, limit: 200, offset: 0 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub max_items: i64,
    pub max_age_days: i64,
    pub max_disk_bytes: i64,
    pub pinned_exempt: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub count: i64,
    pub pinned: i64,
    pub bytes: i64,
}

pub struct Db {
    pub conn: Connection,
    blobs: PathBuf,
}

/// Adds columns introduced after the first release.
fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let has_trash: bool = conn
        .prepare("SELECT 1 FROM pragma_table_info('clips') WHERE name='deleted_at'")?
        .exists([])?;
    if !has_trash {
        // Deleted items wait here until the history window closes, so Ctrl+Z can undo.
        conn.execute_batch("ALTER TABLE clips ADD COLUMN deleted_at INTEGER;")?;
    }
    let has_col = |table: &str, col: &str| -> rusqlite::Result<bool> {
        conn.prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name='{col}'"))?.exists([])
    };
    if !has_col("clips", "unpinned_at")? {
        // An unpinned item gets a fresh retention period counted from the unpin.
        conn.execute_batch("ALTER TABLE clips ADD COLUMN unpinned_at INTEGER;")?;
    }
    if !has_col("folders", "exclusive")? {
        // Items of an "exclusive" folder are hidden from the All tab.
        conn.execute_batch("ALTER TABLE folders ADD COLUMN exclusive INTEGER NOT NULL DEFAULT 0;")?;
    }
    Ok(())
}

/// The backup has real data (an epoch and at least some settings or items).
pub fn backup_usable(data_dir: &Path) -> bool {
    let path = data_dir.join("backup").join("localclip-backup.db");
    let Ok(c) = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY) else { return false };
    let has_epoch = Db::epoch(&c).is_some();
    let content: i64 = c
        .query_row("SELECT (SELECT count(*) FROM clips) + (SELECT count(*) FROM settings)", [], |r| r.get(0))
        .unwrap_or(0);
    has_epoch && content > 1
}

/// Moves the current database aside (kept for inspection) and puts the backup in its place.
pub fn restore_backup(data_dir: &Path) -> std::io::Result<PathBuf> {
    let db = db_path(data_dir);
    let stamp = crate::model::now_ms();
    let aside = data_dir.join(format!("localclip-suspect-{stamp}.db"));
    if db.exists() {
        fs::rename(&db, &aside)?;
    }
    for ext in ["db-wal", "db-shm", "db-journal"] {
        let f = data_dir.join(format!("localclip.{ext}"));
        if f.exists() {
            let _ = fs::rename(&f, data_dir.join(format!("localclip-suspect-{stamp}.{ext}")));
        }
    }
    fs::copy(data_dir.join("backup").join("localclip-backup.db"), &db)?;
    Ok(aside)
}

pub fn blobs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("blobs")
}

pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("localclip.db")
}

const ROW_COLS: &str = "c.id, c.kind, c.flags, \
    CASE WHEN c.kind=3 THEN substr(c.text,1,2000) ELSE substr(c.text,1,600) END, \
    c.title, c.source_exe, c.created_at, c.last_copied_at, c.copy_count, c.use_count, c.pinned, \
    c.thumb_name, c.width, c.height, c.byte_size, c.file_count";

fn map_row(r: &Row) -> rusqlite::Result<ClipRow> {
    Ok(ClipRow {
        id: r.get(0)?,
        kind: Kind::from_i64(r.get(1)?),
        flags: r.get(2)?,
        preview: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
        title: r.get(4)?,
        source_exe: r.get(5)?,
        created_at: r.get(6)?,
        last_copied_at: r.get(7)?,
        copy_count: r.get(8)?,
        use_count: r.get(9)?,
        pinned: r.get::<_, i64>(10)? != 0,
        thumb: r.get(11)?,
        width: r.get(12)?,
        height: r.get(13)?,
        byte_size: r.get(14)?,
        file_count: r.get(15)?,
    })
}

fn truncate_chars(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

fn fts_body(text: Option<&str>, title: Option<&str>, source: Option<&str>) -> String {
    let mut body = String::new();
    if let Some(t) = text {
        body.push_str(truncate_chars(t, FTS_TEXT_LIMIT));
    }
    for extra in [title, source].into_iter().flatten() {
        body.push('\n');
        body.push_str(extra);
    }
    body
}

/// Splits a user query into FTS phrases (>=3 chars) and short substring tokens.
pub fn split_query(q: &str) -> (Vec<String>, Vec<String>) {
    let mut long = Vec::new();
    let mut short = Vec::new();
    for tok in q.split_whitespace() {
        let lower = tok.to_lowercase();
        if lower.chars().count() >= 3 {
            long.push(format!("\"{}\"", lower.replace('"', "\"\"")));
        } else {
            short.push(lower);
        }
    }
    (long, short)
}

impl Db {
    pub fn open(data_dir: &Path) -> rusqlite::Result<Db> {
        let blobs = blobs_dir(data_dir);
        let _ = fs::create_dir_all(&blobs);
        let conn = Connection::open(db_path(data_dir))?;
        conn.busy_timeout(std::time::Duration::from_millis(2000))?;
        conn.execute_batch(
            // Rollback-journal mode (no -wal/-shm files): a stale WAL left behind after a
            // forced shutdown could be replayed over the real data, so it is not used.
            "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; \
             PRAGMA cache_size=-512; PRAGMA temp_store=MEMORY;",
        )?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        let db = Db { conn, blobs };
        db.seed_exclusions()?;
        Ok(db)
    }

    /// Read-only connection for the UI thread (searches while the writer works).
    pub fn open_reader(data_dir: &Path) -> rusqlite::Result<Connection> {
        let conn = Connection::open_with_flags(
            db_path(data_dir),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_millis(500))?;
        conn.execute_batch("PRAGMA cache_size=-512;")?;
        Ok(conn)
    }

    fn seed_exclusions(&self) -> rusqlite::Result<()> {
        let seeded: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE key='exclusions_seeded'", [], |r| r.get(0))
            .optional()?;
        if seeded.is_none() {
            let tx = self.conn.unchecked_transaction()?;
            for e in DEFAULT_EXCLUSIONS {
                tx.execute("INSERT OR IGNORE INTO exclusions(exe_name) VALUES(?1)", [e])?;
            }
            tx.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('exclusions_seeded','1')", [])?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Identity of this database. A database that suddenly has no epoch while the
    /// backup has one was recreated unexpectedly (not cleared by the user).
    pub fn epoch(conn: &Connection) -> Option<String> {
        conn.query_row("SELECT value FROM settings WHERE key='db_epoch'", [], |r| r.get(0)).optional().ok().flatten()
    }

    /// Gives an existing database an epoch (also done for databases from older versions).
    pub fn ensure_epoch(&self) -> rusqlite::Result<()> {
        if Db::epoch(&self.conn).is_none() {
            let epoch = format!("{:x}", crate::model::now_ms() ^ ((std::process::id() as i64) << 20));
            self.conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('db_epoch', ?1)", [epoch])?;
        }
        Ok(())
    }

    /// True if this database has no epoch and no content: a brand-new or recreated file.
    pub fn looks_fresh(&self) -> bool {
        let clips: i64 = self.conn.query_row("SELECT count(*) FROM clips", [], |r| r.get(0)).unwrap_or(0);
        let settings: i64 = self
            .conn
            .query_row("SELECT count(*) FROM settings WHERE key NOT IN ('exclusions_seeded')", [], |r| r.get(0))
            .unwrap_or(0);
        clips == 0 && settings == 0 && Db::epoch(&self.conn).is_none()
    }

    pub fn blob_path(&self, name: &str) -> PathBuf {
        self.blobs.join(name)
    }

    /// If an identical item exists, bump it to the top and return its id.
    pub fn touch_existing(&self, kind: Kind, hash: &[u8; 16], ts: i64) -> rusqlite::Result<Option<i64>> {
        let id: Option<i64> = self
            .conn
            .query_row("SELECT id FROM clips WHERE kind=?1 AND hash=?2", params![kind as i64, &hash[..]], |r| r.get(0))
            .optional()?;
        if let Some(id) = id {
            self.conn.execute(
                "UPDATE clips SET last_copied_at=?2, copy_count=copy_count+1, deleted_at=NULL WHERE id=?1",
                params![id, ts],
            )?;
        }
        Ok(id)
    }

    /// Inserts a new clip (or bumps an identical one). Returns (id, was_new).
    pub fn insert(&self, clip: &NewClip) -> rusqlite::Result<(i64, bool)> {
        if let Some(id) = self.touch_existing(clip.kind, &clip.hash, clip.ts)? {
            return Ok((id, false));
        }
        let hex_hash = hex(&clip.hash);
        let mut blob_name = None;
        let mut thumb_name = None;
        let mut byte_size: i64 = 0;
        let (mut width, mut height) = (0i64, 0i64);
        if let Some(img) = &clip.image {
            let name = format!("{hex_hash}.png");
            fs::write(self.blobs.join(&name), &img.png).map_err(io_err)?;
            byte_size += img.png.len() as i64;
            blob_name = Some(name);
            if let Some(t) = &img.thumb_png {
                let tname = format!("{hex_hash}_t.png");
                fs::write(self.blobs.join(&tname), t).map_err(io_err)?;
                byte_size += t.len() as i64;
                thumb_name = Some(tname);
            }
            width = img.width as i64;
            height = img.height as i64;
        }
        byte_size += clip.text.as_ref().map_or(0, |t| t.len() as i64);
        byte_size += clip.html.as_ref().map_or(0, |t| t.len() as i64);
        byte_size += clip.rtf.as_ref().map_or(0, |t| t.len() as i64);

        // Allow callers (bulk import, benchmarks) to wrap many inserts in one transaction.
        let own_tx = if self.conn.is_autocommit() { Some(self.conn.unchecked_transaction()?) } else { None };
        let tx = &self.conn;
        tx.execute(
            "INSERT INTO clips(kind, flags, hash, created_at, last_copied_at, text, html, rtf, blob_name, thumb_name, \
             width, height, byte_size, file_count, source_exe, source_title) \
             VALUES(?1,?2,?3,?4,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
            params![
                clip.kind as i64,
                clip.flags,
                &clip.hash[..],
                clip.ts,
                clip.text,
                clip.html,
                clip.rtf,
                blob_name,
                thumb_name,
                width,
                height,
                byte_size,
                clip.files.len() as i64,
                clip.source_exe,
                clip.source_title,
            ],
        )?;
        let id = tx.last_insert_rowid();
        for (i, f) in clip.files.iter().enumerate() {
            tx.execute(
                "INSERT INTO clip_files(clip_id, idx, path, size, is_dir) VALUES(?1,?2,?3,?4,?5)",
                params![id, i as i64, f.path, f.size, f.is_dir as i64],
            )?;
        }
        tx.execute(
            "INSERT INTO clips_fts(rowid, body) VALUES(?1, ?2)",
            params![id, fts_body(clip.text.as_deref(), None, clip.source_exe.as_deref())],
        )?;
        if let Some(t) = own_tx {
            t.commit()?;
        }
        Ok((id, true))
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) -> rusqlite::Result<()> {
        if pinned {
            self.conn.execute("UPDATE clips SET pinned=1 WHERE id=?1", [id])?;
        } else {
            self.conn.execute(
                "UPDATE clips SET pinned=0, unpinned_at=?2 WHERE id=?1 AND pinned=1",
                params![id, crate::model::now_ms()],
            )?;
        }
        Ok(())
    }

    pub fn set_title(&self, id: i64, title: Option<&str>) -> rusqlite::Result<()> {
        let title = title.map(str::trim).filter(|t| !t.is_empty());
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("UPDATE clips SET title=?2 WHERE id=?1", params![id, title])?;
        let (text, source): (Option<String>, Option<String>) =
            tx.query_row("SELECT text, source_exe FROM clips WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        tx.execute("DELETE FROM clips_fts WHERE rowid=?1", [id])?;
        tx.execute(
            "INSERT INTO clips_fts(rowid, body) VALUES(?1, ?2)",
            params![id, fts_body(text.as_deref(), title, source.as_deref())],
        )?;
        tx.commit()
    }

    /// Called after the user pasted an item: count it and move it to the top.
    pub fn mark_used(&self, id: i64, ts: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE clips SET use_count=use_count+1, last_copied_at=?2 WHERE id=?1",
            params![id, ts],
        )?;
        Ok(())
    }

    pub fn delete_ids(&self, ids: &[i64]) -> rusqlite::Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut files = Vec::new();
        let tx = self.conn.unchecked_transaction()?;
        for chunk in ids.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(",");
            {
                let mut st = tx.prepare(&format!("SELECT blob_name, thumb_name FROM clips WHERE id IN ({marks})"))?;
                let rows = st.query_map(params_from_iter(chunk.iter()), |r| {
                    Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
                })?;
                for r in rows {
                    let (b, t) = r?;
                    files.extend(b);
                    files.extend(t);
                }
            }
            tx.execute(&format!("DELETE FROM clip_files WHERE clip_id IN ({marks})"), params_from_iter(chunk.iter()))?;
            tx.execute(&format!("DELETE FROM clip_folders WHERE clip_id IN ({marks})"), params_from_iter(chunk.iter()))?;
            tx.execute(&format!("DELETE FROM clips_fts WHERE rowid IN ({marks})"), params_from_iter(chunk.iter()))?;
            tx.execute(&format!("DELETE FROM clips WHERE id IN ({marks})"), params_from_iter(chunk.iter()))?;
        }
        tx.commit()?;
        for f in files {
            let _ = fs::remove_file(self.blobs.join(f));
        }
        Ok(ids.len())
    }

    /// Moves items to the trash (hidden everywhere, recoverable with `restore`).
    pub fn trash(&self, ids: &[i64], now: i64) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for id in ids {
            tx.execute("UPDATE clips SET deleted_at=?2 WHERE id=?1", params![id, now])?;
        }
        tx.commit()
    }

    pub fn restore(&self, id: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE clips SET deleted_at=NULL WHERE id=?1", [id])?;
        Ok(())
    }

    /// Permanently removes everything in the trash. Returns how many items.
    pub fn purge_trash(&self) -> rusqlite::Result<usize> {
        let ids: Vec<i64> = {
            let mut st = self.conn.prepare("SELECT id FROM clips WHERE deleted_at IS NOT NULL")?;
            st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        self.delete_ids(&ids)
    }

    /// Writes a consistent copy of the database (history, settings, folders) to
    /// `backup/localclip-backup.db`, at most once per `min_age_ms`. Images are not copied.
    pub fn backup_if_due(&self, data_dir: &Path, min_age_ms: i64) -> rusqlite::Result<Option<u64>> {
        let dir = data_dir.join("backup");
        let target = dir.join("localclip-backup.db");
        let fresh = fs::metadata(&target)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| (age.as_millis() as i64) < min_age_ms);
        if fresh {
            return Ok(None);
        }
        let _ = fs::create_dir_all(&dir);
        let tmp = dir.join("localclip-backup.tmp");
        let _ = fs::remove_file(&tmp);
        self.conn.execute("VACUUM INTO ?1", [tmp.to_string_lossy().to_string()])?;
        // Keep the previous backup as well, so one bad day never overwrites the only copy.
        let prev = dir.join("localclip-backup-previous.db");
        if target.exists() {
            let _ = fs::remove_file(&prev);
            let _ = fs::rename(&target, &prev);
        }
        fs::rename(&tmp, &target).map_err(io_err)?;
        Ok(fs::metadata(&target).ok().map(|m| m.len()))
    }

    /// Deletes everything, or everything except pinned items.
    pub fn clear(&self, keep_pinned: bool) -> rusqlite::Result<usize> {
        let sql = if keep_pinned {
            "SELECT id FROM clips WHERE pinned=0 AND id NOT IN (SELECT clip_id FROM clip_folders)"
        } else {
            "SELECT id FROM clips"
        };
        let ids: Vec<i64> = {
            let mut st = self.conn.prepare(sql)?;
            st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        let n = self.delete_ids(&ids)?;
        if !keep_pinned {
            // Contentless FTS tables can keep stale index data; rebuild from scratch when empty.
            self.conn.execute_batch("DELETE FROM clips_fts; INSERT INTO clips_fts(clips_fts) VALUES('optimize');")?;
        }
        Ok(n)
    }

    /// Applies the retention policy; returns how many items were removed.
    pub fn apply_retention(&self, p: &Policy, now: i64) -> rusqlite::Result<usize> {
        // Items saved into a folder are always kept; pinned ones when pinned_exempt.
        let kept_cond = if p.pinned_exempt {
            "(pinned=1 OR id IN (SELECT clip_id FROM clip_folders))"
        } else {
            "(id IN (SELECT clip_id FROM clip_folders))"
        };
        let pinned_bytes: i64 =
            self.conn.query_row(&format!("SELECT coalesce(sum(byte_size),0) FROM clips WHERE {kept_cond}"), [], |r| r.get(0))?;
        let sql = format!(
            "SELECT id, max(last_copied_at, coalesce(unpinned_at, 0)), byte_size FROM clips WHERE NOT {kept_cond} \
             ORDER BY last_copied_at DESC, id DESC"
        );
        let cutoff = if p.max_age_days > 0 { now - p.max_age_days * 86_400_000 } else { i64::MIN };
        let mut doomed = Vec::new();
        {
            let mut st = self.conn.prepare(&sql)?;
            let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?;
            let mut kept = 0i64;
            let mut bytes = pinned_bytes;
            for r in rows {
                let (id, ts, size) = r?;
                if kept >= p.max_items || ts < cutoff || bytes + size > p.max_disk_bytes {
                    doomed.push(id);
                } else {
                    kept += 1;
                    bytes += size;
                }
            }
        }
        self.delete_ids(&doomed)
    }

    /// Removes blob files that no row references (e.g. after a crash).
    pub fn sweep_orphans(&self) -> rusqlite::Result<usize> {
        let mut known = HashSet::new();
        {
            let mut st = self.conn.prepare("SELECT blob_name, thumb_name FROM clips WHERE blob_name IS NOT NULL")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)))?;
            for r in rows {
                let (b, t) = r?;
                known.extend(b);
                known.extend(t);
            }
        }
        let mut removed = 0;
        if let Ok(entries) = fs::read_dir(&self.blobs) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if !known.contains(&name) && fs::remove_file(e.path()).is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    pub fn create_folder(&self, name: &str) -> rusqlite::Result<i64> {
        let sort: i64 = self.conn.query_row("SELECT coalesce(max(sort),0)+1 FROM folders", [], |r| r.get(0))?;
        self.conn.execute("INSERT INTO folders(name, sort) VALUES(?1, ?2)", params![name.trim(), sort])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_folder(&self, id: i64, name: &str) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE folders SET name=?2 WHERE id=?1", params![id, name.trim()])?;
        Ok(())
    }

    /// Deletes a folder. Its items stay in the history (and become subject to cleanup again).
    pub fn delete_folder(&self, id: i64) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM clip_folders WHERE folder_id=?1", [id])?;
        tx.execute("DELETE FROM folders WHERE id=?1", [id])?;
        tx.commit()
    }

    pub fn set_folder_exclusive(&self, id: i64, exclusive: bool) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE folders SET exclusive=?2 WHERE id=?1", params![id, exclusive as i64])?;
        Ok(())
    }

    pub fn set_in_folder(&self, clip_id: i64, folder_id: i64, inside: bool) -> rusqlite::Result<()> {
        if inside {
            self.conn.execute("INSERT OR IGNORE INTO clip_folders(clip_id, folder_id) VALUES(?1, ?2)", params![clip_id, folder_id])?;
        } else {
            self.conn.execute("DELETE FROM clip_folders WHERE clip_id=?1 AND folder_id=?2", params![clip_id, folder_id])?;
        }
        Ok(())
    }

    pub fn exclusions(&self) -> rusqlite::Result<Vec<String>> {
        list_exclusions(&self.conn)
    }

    pub fn add_exclusion(&self, exe: &str) -> rusqlite::Result<()> {
        let exe = exe.trim().to_lowercase();
        if !exe.is_empty() {
            self.conn.execute("INSERT OR IGNORE INTO exclusions(exe_name) VALUES(?1)", [exe])?;
        }
        Ok(())
    }

    pub fn set_exclusions(&self, list: &[String]) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM exclusions", [])?;
        for e in list {
            let e = e.trim().to_lowercase();
            if !e.is_empty() {
                tx.execute("INSERT OR IGNORE INTO exclusions(exe_name) VALUES(?1)", [e])?;
            }
        }
        tx.commit()
    }
}

fn io_err(e: std::io::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(e))
}

pub fn list_exclusions(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut st = conn.prepare("SELECT exe_name FROM exclusions ORDER BY exe_name")?;
    st.query_map([], |r| r.get(0))?.collect()
}

pub fn folders(conn: &Connection) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut st = conn.prepare("SELECT id, name FROM folders ORDER BY sort, id")?;
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

pub fn folder_exclusive(conn: &Connection, id: i64) -> bool {
    conn.query_row("SELECT exclusive FROM folders WHERE id=?1", [id], |r| r.get::<_, i64>(0)).map(|v| v != 0).unwrap_or(false)
}

pub fn folders_of(conn: &Connection, clip_id: i64) -> rusqlite::Result<Vec<i64>> {
    let mut st = conn.prepare("SELECT folder_id FROM clip_folders WHERE clip_id=?1")?;
    st.query_map([clip_id], |r| r.get(0))?.collect()
}

pub fn stats(conn: &Connection) -> rusqlite::Result<Stats> {
    conn.query_row(
        "SELECT count(*), coalesce(sum(pinned),0), coalesce(sum(byte_size),0) FROM clips WHERE deleted_at IS NULL",
        [],
        |r| Ok(Stats { count: r.get(0)?, pinned: r.get(1)?, bytes: r.get(2)? }),
    )
}

pub fn search(conn: &Connection, q: &Query) -> rusqlite::Result<Vec<ClipRow>> {
    let (long, short) = split_query(&q.text);
    let mut sql = format!("SELECT {ROW_COLS} FROM clips c WHERE c.deleted_at IS NULL");
    let mut args: Vec<String> = Vec::new();
    match q.filter {
        Filter::All => sql.push_str(
            " AND c.id NOT IN (SELECT cf.clip_id FROM clip_folders cf JOIN folders f ON f.id=cf.folder_id WHERE f.exclusive=1)",
        ),
        Filter::Text => sql.push_str(" AND c.kind=1"),
        Filter::Images => sql.push_str(" AND c.kind=2"),
        Filter::Files => sql.push_str(" AND c.kind=3"),
        Filter::Pinned => sql.push_str(" AND c.pinned=1"),
        Filter::Folder(id) => sql.push_str(&format!(" AND c.id IN (SELECT clip_id FROM clip_folders WHERE folder_id={id})")),
    }
    if !long.is_empty() {
        sql.push_str(" AND c.id IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?)");
        args.push(long.join(" AND "));
    }
    for s in short {
        sql.push_str(
            " AND instr(lower(coalesce(substr(c.text,1,20000),'') || ' ' || coalesce(c.title,'') || ' ' || \
             coalesce(c.source_exe,'')), ?) > 0",
        );
        args.push(s);
    }
    sql.push_str(" ORDER BY ");
    if q.pinned_first && q.filter == Filter::All {
        sql.push_str("c.pinned DESC, ");
    }
    if q.sort_by_use {
        sql.push_str("(c.use_count + c.copy_count) DESC, ");
    }
    sql.push_str(&format!("c.created_at DESC, c.id DESC LIMIT {} OFFSET {}", q.limit.max(1), q.offset.max(0)));
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map(params_from_iter(args.iter()), map_row)?;
    rows.collect()
}

pub fn get_full(conn: &Connection, id: i64) -> rusqlite::Result<Option<ClipFull>> {
    let sql = format!("SELECT {ROW_COLS}, c.text, c.html, c.rtf, c.blob_name, c.source_title FROM clips c WHERE c.id=?1");
    let full = conn
        .query_row(&sql, [id], |r| {
            Ok(ClipFull {
                row: map_row(r)?,
                text: r.get(16)?,
                html: r.get(17)?,
                rtf: r.get(18)?,
                blob: r.get(19)?,
                files: Vec::new(),
                source_title: r.get(20)?,
            })
        })
        .optional()?;
    let Some(mut full) = full else { return Ok(None) };
    if full.row.kind == Kind::Files {
        let mut st = conn.prepare("SELECT path, size, is_dir FROM clip_files WHERE clip_id=?1 ORDER BY idx")?;
        full.files = st
            .query_map([id], |r| Ok(FileEntry { path: r.get(0)?, size: r.get(1)?, is_dir: r.get::<_, i64>(2)? != 0 }))?
            .collect::<Result<_, _>>()?;
    }
    Ok(Some(full))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(name: &str) -> (Db, PathBuf) {
        let dir = std::env::temp_dir().join(format!("localclip-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        (Db::open(&dir).unwrap(), dir)
    }

    fn q(text: &str) -> Query {
        Query { text: text.into(), ..Default::default() }
    }

    #[test]
    fn insert_and_dedupe() {
        let (db, dir) = temp_db("dedupe");
        let (a, new_a) = db.insert(&NewClip::text("hello".into(), 1000)).unwrap();
        let (b, new_b) = db.insert(&NewClip::text("hello".into(), 2000)).unwrap();
        assert!(new_a && !new_b);
        assert_eq!(a, b);
        let rows = search(&db.conn, &q("")).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].copy_count, 2);
        assert_eq!(rows[0].last_copied_at, 2000);
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn hebrew_substring_search() {
        let (db, dir) = temp_db("hebrew");
        db.insert(&NewClip::text("ראיתי את והבית הגדול".into(), 1)).unwrap();
        db.insert(&NewClip::text("Hello World from Tel Aviv".into(), 2)).unwrap();
        db.insert(&NewClip::text("ב".into(), 3)).unwrap();
        assert_eq!(search(&db.conn, &q("בית")).unwrap().len(), 1, "prefix-glued Hebrew word must match");
        assert_eq!(search(&db.conn, &q("WORLD")).unwrap().len(), 1, "case-insensitive");
        assert_eq!(search(&db.conn, &q("tel aviv")).unwrap().len(), 1, "multi-word AND");
        assert_eq!(search(&db.conn, &q("tel xyz")).unwrap().len(), 0);
        assert_eq!(search(&db.conn, &q("ב")).unwrap().len(), 2, "short token uses substring scan");
        assert_eq!(search(&db.conn, &q("Av")).unwrap().len(), 1);
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn title_is_searchable_and_ordering() {
        let (db, dir) = temp_db("title");
        let (id1, _) = db.insert(&NewClip::text("aaa first".into(), 1)).unwrap();
        let (id2, _) = db.insert(&NewClip::text("bbb second".into(), 2)).unwrap();
        db.set_title(id1, Some("כתובת הבית")).unwrap();
        let r = search(&db.conn, &q("כתובת")).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].id, id1);
        let all = search(&db.conn, &q("")).unwrap();
        assert_eq!(all[0].id, id2, "newest first");
        db.set_pinned(id1, true).unwrap();
        let pf = search(&db.conn, &Query { pinned_first: true, ..Default::default() }).unwrap();
        assert_eq!(pf[0].id, id1);
        let pinned = search(&db.conn, &Query { filter: Filter::Pinned, ..Default::default() }).unwrap();
        assert_eq!(pinned.len(), 1);
        db.mark_used(id1, 10).unwrap();
        assert_eq!(search(&db.conn, &q("")).unwrap()[0].id, id2, "using an item never reorders the list");
        db.insert(&NewClip::text("aaa first".into(), 20)).unwrap();
        assert_eq!(search(&db.conn, &q("")).unwrap()[0].id, id2, "re-copying an item keeps its place");
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn retention_respects_pins_age_and_disk() {
        let (db, dir) = temp_db("retention");
        let day = 86_400_000i64;
        let now = 100 * day;
        let mut ids = Vec::new();
        for i in 0..20 {
            let (id, _) = db.insert(&NewClip::text(format!("item number {i}"), now - (20 - i) * 1000)).unwrap();
            ids.push(id);
        }
        db.set_pinned(ids[0], true).unwrap(); // oldest, pinned
        let p = Policy { max_items: 5, max_age_days: 0, max_disk_bytes: i64::MAX, pinned_exempt: true };
        db.apply_retention(&p, now).unwrap();
        let s = stats(&db.conn).unwrap();
        assert_eq!(s.count, 6, "5 unpinned + 1 pinned");
        assert_eq!(s.pinned, 1);
        // Age: everything is a few seconds old, so a 1-day limit keeps all; push one far back.
        db.insert(&NewClip::text("ancient".into(), now - 40 * day)).unwrap();
        let p = Policy { max_items: 100, max_age_days: 30, max_disk_bytes: i64::MAX, pinned_exempt: true };
        db.apply_retention(&p, now).unwrap();
        assert_eq!(search(&db.conn, &q("ancient")).unwrap().len(), 0);
        // Not exempt: pinned item (oldest) goes too when over the cap.
        let p = Policy { max_items: 3, max_age_days: 0, max_disk_bytes: i64::MAX, pinned_exempt: false };
        db.apply_retention(&p, now).unwrap();
        assert_eq!(stats(&db.conn).unwrap().count, 3);
        assert_eq!(stats(&db.conn).unwrap().pinned, 0);
        // Disk budget.
        let p = Policy { max_items: 100, max_age_days: 0, max_disk_bytes: 15, pinned_exempt: true };
        db.apply_retention(&p, now).unwrap();
        assert_eq!(stats(&db.conn).unwrap().count, 1, "only one ~14-byte item fits in 15 bytes");
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn images_files_and_delete_cleanup() {
        let (db, dir) = temp_db("blobs");
        let mut clip = NewClip::text(String::new(), 5);
        clip.kind = Kind::Image;
        clip.text = None;
        clip.hash = hash_parts(Kind::Image, &[b"pixels"]);
        clip.image = Some(NewImage { png: vec![1, 2, 3], thumb_png: Some(vec![4]), width: 10, height: 20 });
        let (img_id, _) = db.insert(&clip).unwrap();
        let mut files = NewClip::text("C:\\a\\report.pdf\nC:\\b".into(), 6);
        files.kind = Kind::Files;
        files.hash = hash_parts(Kind::Files, &[b"c:\\a\\report.pdf|c:\\b"]);
        files.files = vec![
            FileEntry { path: "C:\\a\\report.pdf".into(), size: Some(10), is_dir: false },
            FileEntry { path: "C:\\b".into(), size: None, is_dir: true },
        ];
        let (fid, _) = db.insert(&files).unwrap();
        let full = get_full(&db.conn, fid).unwrap().unwrap();
        assert_eq!(full.files.len(), 2);
        assert!(full.files[1].is_dir);
        assert_eq!(search(&db.conn, &q("report")).unwrap().len(), 1, "file names are searchable");
        let imgs = search(&db.conn, &Query { filter: Filter::Images, ..Default::default() }).unwrap();
        assert_eq!(imgs.len(), 1);
        let blob = db.blob_path(imgs[0].thumb.as_ref().unwrap());
        assert!(blob.exists());
        fs::write(db.blob_path("orphan.png"), b"x").unwrap();
        assert_eq!(db.sweep_orphans().unwrap(), 1);
        db.delete_ids(&[img_id]).unwrap();
        assert!(!blob.exists(), "blob files removed with the row");
        db.clear(false).unwrap();
        assert_eq!(stats(&db.conn).unwrap(), Stats::default());
        assert_eq!(search(&db.conn, &q("report")).unwrap().len(), 0);
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn folders_filter_and_keep_items() {
        let (db, dir) = temp_db("folders");
        let (a, _) = db.insert(&NewClip::text("in a folder".into(), 1)).unwrap();
        db.insert(&NewClip::text("loose item".into(), 2)).unwrap();
        let f = db.create_folder("עבודה").unwrap();
        db.set_in_folder(a, f, true).unwrap();
        assert_eq!(folders(&db.conn).unwrap(), vec![(f, "עבודה".to_string())]);
        assert_eq!(folders_of(&db.conn, a).unwrap(), vec![f]);
        let r = search(&db.conn, &Query { filter: Filter::Folder(f), ..Default::default() }).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].id, a);
        // Retention never removes folder items, even when they are the oldest.
        let p = Policy { max_items: 0, max_age_days: 0, max_disk_bytes: i64::MAX, pinned_exempt: true };
        db.apply_retention(&p, 100).unwrap();
        let all = search(&db.conn, &q("")).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, a);
        // "Clear (keep pinned)" keeps folder items too.
        db.insert(&NewClip::text("another".into(), 3)).unwrap();
        db.clear(true).unwrap();
        assert_eq!(search(&db.conn, &q("")).unwrap().len(), 1);
        // Deleting the folder keeps the item in history.
        db.delete_folder(f).unwrap();
        assert!(folders(&db.conn).unwrap().is_empty());
        assert_eq!(search(&db.conn, &q("in a folder")).unwrap().len(), 1);
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn trash_restore_purge_and_backup() {
        let (db, dir) = temp_db("trash");
        let (a, _) = db.insert(&NewClip::text("keep me".into(), 1)).unwrap();
        let (b, _) = db.insert(&NewClip::text("delete me".into(), 2)).unwrap();
        db.trash(&[b], 10).unwrap();
        assert_eq!(search(&db.conn, &q("")).unwrap().len(), 1, "trashed item hidden");
        assert_eq!(stats(&db.conn).unwrap().count, 1);
        db.restore(b).unwrap();
        assert_eq!(search(&db.conn, &q("")).unwrap().len(), 2, "undo brings it back");
        db.trash(&[b], 11).unwrap();
        // Copying the same content again un-trashes it instead of duplicating.
        db.insert(&NewClip::text("delete me".into(), 12)).unwrap();
        assert_eq!(search(&db.conn, &q("")).unwrap().len(), 2);
        db.trash(&[b], 13).unwrap();
        assert_eq!(db.purge_trash().unwrap(), 1);
        assert!(get_full(&db.conn, b).unwrap().is_none(), "purged for real");
        assert!(get_full(&db.conn, a).unwrap().is_some());
        let size = db.backup_if_due(&dir, 86_400_000).unwrap();
        assert!(size.unwrap() > 0);
        assert!(db.backup_if_due(&dir, 86_400_000).unwrap().is_none(), "at most once per day");
        let copy = Connection::open(dir.join("backup").join("localclip-backup.db")).unwrap();
        let n: i64 = copy.query_row("SELECT count(*) FROM clips", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        drop(copy);
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn exclusive_folder_and_unpin_grace() {
        let (db, dir) = temp_db("exclusive");
        let day = 86_400_000i64;
        let now = 100 * day;
        let (a, _) = db.insert(&NewClip::text("secret recipe".into(), now - 1000)).unwrap();
        let (b, _) = db.insert(&NewClip::text("normal".into(), now - 900)).unwrap();
        let f = db.create_folder("מתכונים").unwrap();
        db.set_in_folder(a, f, true).unwrap();
        db.set_folder_exclusive(f, true).unwrap();
        assert!(folder_exclusive(&db.conn, f));
        let all = search(&db.conn, &q("")).unwrap();
        assert_eq!(all.len(), 1, "exclusive folder items are hidden from All");
        assert_eq!(all[0].id, b);
        assert_eq!(search(&db.conn, &Query { filter: Filter::Folder(f), ..Default::default() }).unwrap().len(), 1);
        assert_eq!(search(&db.conn, &Query { filter: Filter::Text, ..Default::default() }).unwrap().len(), 2, "still in type tabs");
        db.set_folder_exclusive(f, false).unwrap();
        assert_eq!(search(&db.conn, &q("")).unwrap().len(), 2);
        // Unpin grace: an old item that was pinned survives 30 days from the unpin.
        let (old, _) = db.insert(&NewClip::text("pinned long ago".into(), now - 60 * day)).unwrap();
        db.set_pinned(old, true).unwrap();
        db.set_pinned(old, false).unwrap(); // unpinned "now" (real clock), far later than `now - 60 days`
        let p = Policy { max_items: 100, max_age_days: 30, max_disk_bytes: i64::MAX, pinned_exempt: true };
        db.apply_retention(&p, crate::model::now_ms()).unwrap();
        assert!(get_full(&db.conn, old).unwrap().is_some(), "kept for 30 days after unpinning");
        db.apply_retention(&p, crate::model::now_ms() + 31 * day).unwrap();
        assert!(get_full(&db.conn, old).unwrap().is_none(), "removed once 30 days passed since the unpin");
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn recreated_database_is_detected_and_restored() {
        let (db, dir) = temp_db("restore");
        assert!(db.looks_fresh(), "brand-new database");
        db.ensure_epoch().unwrap();
        db.insert(&NewClip::text("precious".into(), 1)).unwrap();
        assert!(!db.looks_fresh());
        db.backup_if_due(&dir, 1).unwrap();
        assert!(backup_usable(&dir));
        drop(db);
        // Simulate the failure: the database file is replaced by an empty one.
        fs::remove_file(db_path(&dir)).unwrap();
        let db = Db::open(&dir).unwrap();
        assert!(db.looks_fresh(), "recreated database looks fresh");
        drop(db);
        restore_backup(&dir).unwrap();
        let db = Db::open(&dir).unwrap();
        assert!(!db.looks_fresh());
        assert_eq!(search(&db.conn, &q("precious")).unwrap().len(), 1, "data restored from the backup");
        // A user who clears the history keeps the epoch, so nothing is restored.
        db.clear(false).unwrap();
        assert!(!db.looks_fresh());
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bench_10k_search() {
        let (db, dir) = temp_db("bench");
        let words = ["שלום", "עולם", "בית", "הספר", "קפה", "hello", "world", "rust", "clipboard", "json", "https://example.com/page"];
        db.conn.execute_batch("BEGIN").unwrap();
        for i in 0..10_000u32 {
            let mut s = String::new();
            for j in 0..40u32 {
                s.push_str(words[((i * 7 + j * 13) % words.len() as u32) as usize]);
                s.push(' ');
            }
            s.push_str(&i.to_string());
            db.insert(&NewClip::text(s, i as i64)).unwrap();
        }
        db.conn.execute_batch("COMMIT").unwrap();
        for query in ["בית", "clipboard", "9999", "ש", "עולם hello"] {
            let t = std::time::Instant::now();
            let r = search(&db.conn, &q(query)).unwrap();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            println!("search {query:?}: {} rows in {ms:.1} ms", r.len());
            assert!(ms < 300.0, "search too slow even in debug: {ms}ms");
        }
        drop(db);
        let _ = fs::remove_dir_all(dir);
    }
}

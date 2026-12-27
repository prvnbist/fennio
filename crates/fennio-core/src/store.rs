//! History, checkpoints and job records, kept in one private folder.
//!
//! ```text
//! index.db        SQLite index
//! blobs/ab/abcd…  file contents, named by hash
//! checkpoints/    one folder per checkpoint
//! logs/           one file per job
//! ```

use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    Error, ErrorCode, Result,
    contract::{ChangeSummary, Checkpoint, ClearResponse, Job, JobStatus},
    fsio,
    limits::MAX_SNAPSHOT_BYTES,
    timefmt,
};

pub const MAX_AGE_SECS: i64 = 30 * 24 * 60 * 60;
pub const MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// Nothing younger than this is pruned, so work in progress is safe.
const GRACE_SECS: i64 = 60 * 60;
const PRUNE_EVERY_SECS: i64 = 6 * 60 * 60;
/// How long to wait for another fennio process.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
CREATE TABLE blob (hash TEXT PRIMARY KEY, size INTEGER NOT NULL, used INTEGER NOT NULL);
CREATE TABLE change (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  time INTEGER NOT NULL,
  operation TEXT NOT NULL,
  summary TEXT NOT NULL,
  finished INTEGER NOT NULL DEFAULT 0,
  undoes INTEGER,
  undone_by INTEGER
);
CREATE TABLE change_item (
  change_id INTEGER NOT NULL REFERENCES change(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  path TEXT NOT NULL,
  before TEXT NOT NULL,
  after TEXT NOT NULL,
  before_blob TEXT,
  after_blob TEXT,
  PRIMARY KEY (change_id, seq)
);
CREATE INDEX change_item_path ON change_item(path);
CREATE INDEX change_item_before ON change_item(before_blob);
CREATE INDEX change_item_after ON change_item(after_blob);
CREATE TABLE checkpoint (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  time INTEGER NOT NULL,
  root TEXT NOT NULL,
  label TEXT,
  files INTEGER NOT NULL,
  bytes INTEGER NOT NULL,
  copied_bytes INTEGER NOT NULL,
  all_files INTEGER NOT NULL,
  dir TEXT NOT NULL
);
CREATE TABLE job (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  time INTEGER NOT NULL,
  command TEXT NOT NULL,
  cwd TEXT NOT NULL,
  status TEXT NOT NULL,
  pid INTEGER,
  duration_ms INTEGER,
  exit_code INTEGER,
  signal INTEGER
);
";

/// What was at a path at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum PathState {
    Absent,
    File {
        hash: String,
        size: u64,
        mode: u32,
        /// False when the file was too large to keep, so it cannot be restored.
        saved: bool,
    },
    Dir {
        mode: u32,
    },
    Symlink {
        target: PathBuf,
    },
    /// Moved to the Trash, from where it can be put back.
    Trashed {
        location: PathBuf,
    },
}

impl PathState {
    fn blob(&self) -> Option<&str> {
        match self {
            Self::File {
                hash, saved: true, ..
            } => Some(hash),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeItem {
    pub path: PathBuf,
    pub before: PathState,
    pub after: PathState,
}

#[derive(Debug, Clone)]
pub struct NewChange {
    /// The command, such as `edit`.
    pub operation: String,
    /// One line for people.
    pub summary: String,
    pub items: Vec<ChangeItem>,
    /// Set when this change undoes another.
    pub undoes: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ChangeRecord {
    pub id: i64,
    pub time: i64,
    pub operation: String,
    pub summary: String,
    pub items: Vec<ChangeItem>,
    /// False when fennio was interrupted, so only part of it may be on disk.
    pub finished: bool,
    pub undoes: Option<i64>,
    pub undone_by: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct NewCheckpoint {
    pub root: PathBuf,
    pub label: Option<String>,
    pub files: usize,
    pub bytes: u64,
    pub copied_bytes: u64,
    pub all: bool,
    /// From [`Store::new_checkpoint_dir`].
    pub dir: PathBuf,
}

/// The end of a job.
#[derive(Debug, Clone, Copy)]
pub struct JobEnd {
    pub status: JobStatus,
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
}

pub struct Store {
    dir: PathBuf,
    db: Connection,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        for sub in ["", "blobs", "checkpoints", "logs"] {
            create_private_dir(&dir.join(sub))?;
        }
        let dir = fs::canonicalize(dir).map_err(|e| Error::io(dir, &e))?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| Error::io(&dir, &e))?;

        let mut db = Connection::open(dir.join("index.db"))?;
        db.busy_timeout(BUSY_TIMEOUT)?;
        // SQLite does not wait for others here, whatever the timeout is.
        let deadline = Instant::now() + BUSY_TIMEOUT;
        while let Err(e) = db.pragma_update(None, "journal_mode", "WAL") {
            let e = Error::from(e);
            if !e.retryable || Instant::now() > deadline {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        db.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut db)?;

        let mut store = Self { dir, db };
        // Cleaning up must never stop real work.
        let _ = store.prune_if_due(timefmt::now());
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    // ------------------------------------------------------------ contents

    pub fn put_blob(&self, bytes: &[u8]) -> Result<String> {
        let hash = fsio::hash_bytes(bytes);
        let size = to_i64(bytes.len() as u64);
        // Recorded first: the fresh `used` time keeps a prune in another
        // process from deleting the file between these steps.
        self.db.execute(
            "INSERT INTO blob (hash, size, used) VALUES (?1, ?2, ?3)
             ON CONFLICT(hash) DO UPDATE SET used = excluded.used",
            params![hash, size, timefmt::now()],
        )?;
        let path = self.blob_path(&hash);
        if !path.exists() {
            create_private_dir(path.parent().unwrap_or(&self.dir))?;
            match fsio::write_atomic(&path, bytes, Some(0o600)) {
                Err(e) if e.code != ErrorCode::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        Ok(hash)
    }

    pub fn get_blob(&self, hash: &str) -> Result<Vec<u8>> {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(damaged("a stored hash is invalid"));
        }
        let bytes = fs::read(self.blob_path(hash))
            .map_err(|_| damaged("the saved contents are no longer stored"))?;
        if fsio::hash_bytes(&bytes) != hash {
            return Err(damaged("the saved contents are damaged"));
        }
        Ok(bytes)
    }

    /// Records what is at a path now, saving a file's contents. Folders are
    /// recorded without what is inside them.
    pub fn capture(&self, path: &Path) -> Result<PathState> {
        let fail = |e: &io::Error| Error::io(path, e);
        let meta = match fs::symlink_metadata(path) {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(PathState::Absent);
            }
            other => other.map_err(|e| fail(&e))?,
        };
        let mode = meta.permissions().mode() & 0o7777;
        if meta.is_symlink() {
            let target = fs::read_link(path).map_err(|e| fail(&e))?;
            return Ok(PathState::Symlink { target });
        }
        if meta.is_dir() {
            return Ok(PathState::Dir { mode });
        }
        if !meta.is_file() {
            return Err(Error::new(
                ErrorCode::WrongKind,
                format!("{} is not a file or folder", path.display()),
            ));
        }
        if meta.len() > MAX_SNAPSHOT_BYTES {
            return Ok(PathState::File {
                hash: fsio::hash_file(path)?,
                size: meta.len(),
                mode,
                saved: false,
            });
        }
        let bytes = fs::read(path).map_err(|e| fail(&e))?;
        Ok(PathState::File {
            hash: self.put_blob(&bytes)?,
            size: bytes.len() as u64,
            mode,
            saved: true,
        })
    }

    fn blob_path(&self, hash: &str) -> PathBuf {
        self.dir.join("blobs").join(&hash[..2]).join(hash)
    }

    // ------------------------------------------------------------- changes

    /// Records a change before it is made, so that a crash part way through
    /// can still be undone. Follow with [`Self::finish_change`] or
    /// [`Self::abandon_change`].
    pub fn begin_change(&mut self, change: &NewChange) -> Result<i64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO change (time, operation, summary, undoes) VALUES (?1, ?2, ?3, ?4)",
            params![
                timefmt::now(),
                change.operation,
                change.summary,
                change.undoes
            ],
        )?;
        let id = tx.last_insert_rowid();
        insert_items(&tx, id, &change.items)?;
        tx.commit()?;
        Ok(id)
    }

    /// Marks a change as complete. Pass `items` when the final states were not
    /// known before, such as where the Trash put something.
    pub fn finish_change(&mut self, id: i64, items: Option<&[ChangeItem]>) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(items) = items {
            tx.execute("DELETE FROM change_item WHERE change_id = ?1", [id])?;
            insert_items(&tx, id, items)?;
        }
        let undoes: Option<i64> = tx
            .query_row("SELECT undoes FROM change WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| no_such("change", id))?;
        tx.execute("UPDATE change SET finished = 1 WHERE id = ?1", [id])?;
        if let Some(original) = undoes {
            tx.execute(
                "UPDATE change SET undone_by = ?2 WHERE id = ?1",
                params![original, id],
            )?;
            // Undoing an undo puts the first change back in force.
            tx.execute(
                "UPDATE change SET undone_by = NULL
                 WHERE id = (SELECT undoes FROM change WHERE id = ?1)",
                [original],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets a change that was fully rolled back.
    pub fn abandon_change(&mut self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM change WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn change(&self, id: i64) -> Result<ChangeRecord> {
        let mut record = self
            .db
            .query_row(
                "SELECT id, time, operation, summary, finished, undoes, undone_by
                 FROM change WHERE id = ?1",
                [id],
                |r| {
                    Ok(ChangeRecord {
                        id: r.get(0)?,
                        time: r.get(1)?,
                        operation: r.get(2)?,
                        summary: r.get(3)?,
                        finished: r.get(4)?,
                        undoes: r.get(5)?,
                        undone_by: r.get(6)?,
                        items: Vec::new(),
                    })
                },
            )
            .optional()?
            .ok_or_else(|| no_such("change", id))?;
        let mut query = self.db.prepare(
            "SELECT path, before, after FROM change_item WHERE change_id = ?1 ORDER BY seq",
        )?;
        let rows = query.query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (path, before, after) = row?;
            record.items.push(ChangeItem {
                path: path.into(),
                before: from_json(&before)?,
                after: from_json(&after)?,
            });
        }
        Ok(record)
    }

    /// Newest first.
    pub fn changes(&self) -> Result<Vec<ChangeSummary>> {
        let mut query = self.db.prepare(
            "SELECT id, time, operation, summary, undone_by,
                    (SELECT COUNT(*) FROM change_item WHERE change_id = change.id)
             FROM change ORDER BY id DESC",
        )?;
        let rows = query.query_map([], |r| {
            Ok(ChangeSummary {
                id: r.get(0)?,
                time: timefmt::rfc3339(r.get(1)?),
                operation: r.get(2)?,
                summary: r.get(3)?,
                undone_by: r.get(4)?,
                files: r.get::<_, i64>(5)?.try_into().unwrap_or(0),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest change that touched something inside `folder`, is not
    /// undone, and is not itself an undo.
    pub fn latest_undoable(&self, folder: &Path) -> Result<Option<i64>> {
        let folder = text_path(folder)?;
        let prefix = if folder == "/" {
            folder.clone()
        } else {
            format!("{folder}/")
        };
        Ok(self.db.query_row(
            "SELECT MAX(change.id) FROM change
                 JOIN change_item ON change_item.change_id = change.id
                 WHERE undone_by IS NULL AND undoes IS NULL
                   AND (path = ?1 OR substr(path, 1, length(?2)) = ?2)",
            [folder, prefix],
            |r| r.get(0),
        )?)
    }

    // --------------------------------------------------------- checkpoints

    /// An empty private folder to fill before [`Self::add_checkpoint`].
    pub fn new_checkpoint_dir(&self) -> Result<PathBuf> {
        let parent = self.dir.join("checkpoints");
        let dir = tempfile::Builder::new()
            .prefix("cp-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&parent)
            .map_err(|e| Error::io(&parent, &e))?;
        Ok(dir.keep())
    }

    pub fn add_checkpoint(&self, new: &NewCheckpoint) -> Result<Checkpoint> {
        self.owned("checkpoints", &new.dir)?;
        self.db.execute(
            "INSERT INTO checkpoint (time, root, label, files, bytes, copied_bytes, all_files, dir)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                timefmt::now(),
                text_path(&new.root)?,
                new.label,
                to_i64(new.files as u64),
                to_i64(new.bytes),
                to_i64(new.copied_bytes),
                new.all,
                text_path(&new.dir)?,
            ],
        )?;
        Ok(self.checkpoint(self.db.last_insert_rowid())?.0)
    }

    /// The record and the folder that holds the copies.
    pub fn checkpoint(&self, id: i64) -> Result<(Checkpoint, PathBuf)> {
        self.db
            .query_row(
                "SELECT id, time, root, label, files, bytes, copied_bytes, all_files, dir
                 FROM checkpoint WHERE id = ?1",
                [id],
                |r| Ok((read_checkpoint(r)?, PathBuf::from(r.get::<_, String>(8)?))),
            )
            .optional()?
            .ok_or_else(|| no_such("checkpoint", id))
    }

    /// Newest first.
    pub fn checkpoints(&self) -> Result<Vec<Checkpoint>> {
        let mut query = self.db.prepare(
            "SELECT id, time, root, label, files, bytes, copied_bytes, all_files
             FROM checkpoint ORDER BY id DESC",
        )?;
        let rows = query.query_map([], read_checkpoint)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn remove_checkpoint(&self, id: i64) -> Result<()> {
        let (_, dir) = self.checkpoint(id)?;
        self.discard_checkpoint_dir(&dir)?;
        self.db
            .execute("DELETE FROM checkpoint WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Deletes a folder made by [`Self::new_checkpoint_dir`].
    pub fn discard_checkpoint_dir(&self, dir: &Path) -> Result<()> {
        self.owned("checkpoints", dir)?;
        match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::io(dir, &e)),
            _ => Ok(()),
        }
    }

    // ---------------------------------------------------------------- jobs

    /// Records a job and creates its empty log.
    pub fn add_job(&self, command: &[String], cwd: &Path) -> Result<Job> {
        self.db.execute(
            "INSERT INTO job (time, command, cwd, status) VALUES (?1, ?2, ?3, ?4)",
            params![
                timefmt::now(),
                to_json(&command)?,
                text_path(cwd)?,
                to_json(&JobStatus::Running)?,
            ],
        )?;
        let id = self.db.last_insert_rowid();
        let log = self.log_path(id);
        fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&log)
            .map_err(|e| Error::io(&log, &e))?;
        self.job(id)
    }

    pub fn log_path(&self, id: i64) -> PathBuf {
        self.dir.join("logs").join(format!("{id}.log"))
    }

    pub fn set_job_pid(&self, id: i64, pid: u32) -> Result<()> {
        self.db
            .execute("UPDATE job SET pid = ?2 WHERE id = ?1", params![id, pid])?;
        Ok(())
    }

    /// Records how a job ended. Only the first call counts, so a stop and a
    /// natural exit cannot overwrite each other. Returns whether this one did.
    pub fn end_job(&self, id: i64, end: &JobEnd) -> Result<bool> {
        let changed = self.db.execute(
            "UPDATE job SET status = ?2, duration_ms = ?3, exit_code = ?4, signal = ?5
             WHERE id = ?1 AND status = ?6",
            params![
                id,
                to_json(&end.status)?,
                to_i64(end.duration_ms),
                end.exit_code,
                end.signal,
                to_json(&JobStatus::Running)?,
            ],
        )?;
        Ok(changed == 1)
    }

    pub fn job(&self, id: i64) -> Result<Job> {
        self.read_jobs("WHERE id = ?1", [id])?
            .pop()
            .ok_or_else(|| no_such("job", id))
    }

    /// Newest first.
    pub fn jobs(&self) -> Result<Vec<Job>> {
        self.read_jobs("ORDER BY id DESC", [])
    }

    fn read_jobs(&self, tail: &str, args: impl rusqlite::Params) -> Result<Vec<Job>> {
        let mut query = self.db.prepare(&format!(
            "SELECT id, time, command, cwd, status, pid, duration_ms, exit_code, signal
             FROM job {tail}"
        ))?;
        let mut rows = query.query(args)?;
        let mut jobs = Vec::new();
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            jobs.push(Job {
                id,
                started: timefmt::rfc3339(r.get(1)?),
                command: from_json(&r.get::<_, String>(2)?)?,
                cwd: r.get::<_, String>(3)?.into(),
                status: from_json(&r.get::<_, String>(4)?)?,
                pid: r.get(5)?,
                duration_ms: r
                    .get::<_, Option<i64>>(6)?
                    .map(|v| v.try_into().unwrap_or(0)),
                exit_code: r.get(7)?,
                signal: r.get(8)?,
                log: self.log_path(id),
            });
        }
        Ok(jobs)
    }

    // ------------------------------------------------------------ clean up

    fn prune_if_due(&mut self, now: i64) -> Result<()> {
        let last: Option<i64> = self
            .db
            .query_row("SELECT value FROM meta WHERE key = 'pruned'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if last.is_some_and(|t| now - t < PRUNE_EVERY_SECS) {
            return Ok(());
        }
        self.db.execute(
            "INSERT INTO meta (key, value) VALUES ('pruned', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [now],
        )?;
        self.prune(now, MAX_AGE_SECS, MAX_BYTES)
    }

    /// Drops records older than `max_age` seconds, then the oldest ones until
    /// the total is below `max_bytes`.
    pub fn prune(&mut self, now: i64, max_age: i64, max_bytes: u64) -> Result<()> {
        let records = self.records()?;
        let cutoff = now - max_age.max(GRACE_SECS);
        let (old, mut kept): (Vec<_>, Vec<_>) = records.into_iter().partition(|r| r.time < cutoff);
        for record in &old {
            self.drop_record(record)?;
        }
        self.drop_unused_blobs(now - GRACE_SECS)?;

        kept.retain(|r| r.time < now - GRACE_SECS);
        for record in kept {
            if self.stored_bytes()? <= max_bytes {
                break;
            }
            self.drop_record(&record)?;
            self.drop_unused_blobs(now - GRACE_SECS)?;
        }
        Ok(())
    }

    /// Deletes everything except jobs that are still running.
    pub fn clear(&mut self) -> Result<ClearResponse> {
        let before = self.stored_bytes()?;
        let mut done = ClearResponse {
            changes: 0,
            checkpoints: 0,
            jobs: 0,
            bytes_freed: 0,
        };
        for record in self.records()? {
            self.drop_record(&record)?;
            match record.table {
                Table::Change => done.changes += 1,
                Table::Checkpoint => done.checkpoints += 1,
                Table::Job => done.jobs += 1,
            }
        }
        self.drop_unused_blobs(i64::MAX)?;
        done.bytes_freed = before.saturating_sub(self.stored_bytes()?);
        Ok(done)
    }

    /// Bytes used by contents, logs and copied checkpoints. Cloned checkpoints
    /// count as nothing, since they share storage with the originals.
    pub fn stored_bytes(&self) -> Result<u64> {
        let indexed: i64 = self.db.query_row(
            "SELECT (SELECT COALESCE(SUM(size), 0) FROM blob)
                  + (SELECT COALESCE(SUM(copied_bytes), 0) FROM checkpoint)",
            [],
            |r| r.get(0),
        )?;
        let logs = self.dir.join("logs");
        let logged: u64 = fs::read_dir(&logs)
            .map_err(|e| Error::io(&logs, &e))?
            .filter_map(|entry| entry.ok()?.metadata().ok())
            .map(|meta| meta.len())
            .sum();
        Ok(u64::try_from(indexed).unwrap_or(0) + logged)
    }

    /// Everything that may be dropped, oldest first.
    fn records(&self) -> Result<Vec<Record>> {
        let mut query = self.db.prepare(
            "SELECT time, 0, id FROM change
             UNION ALL SELECT time, 1, id FROM checkpoint
             UNION ALL SELECT time, 2, id FROM job WHERE status <> ?1
             ORDER BY 1, 2, 3",
        )?;
        let rows = query.query_map([to_json(&JobStatus::Running)?], |r| {
            Ok(Record {
                time: r.get(0)?,
                table: match r.get::<_, i64>(1)? {
                    0 => Table::Change,
                    1 => Table::Checkpoint,
                    _ => Table::Job,
                },
                id: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn drop_record(&mut self, record: &Record) -> Result<()> {
        match record.table {
            Table::Change => self.abandon_change(record.id),
            Table::Checkpoint => self.remove_checkpoint(record.id),
            Table::Job => {
                let log = self.log_path(record.id);
                match fs::remove_file(&log) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => {
                        return Err(Error::io(&log, &e));
                    }
                    _ => {}
                }
                self.db
                    .execute("DELETE FROM job WHERE id = ?1", [record.id])?;
                Ok(())
            }
        }
    }

    fn drop_unused_blobs(&mut self, used_before: i64) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let unused: Vec<String> = tx
            .prepare(
                "SELECT hash FROM blob WHERE used < ?1
                   AND NOT EXISTS (SELECT 1 FROM change_item WHERE before_blob = hash)
                   AND NOT EXISTS (SELECT 1 FROM change_item WHERE after_blob = hash)",
            )?
            .query_map([used_before], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for hash in unused {
            let path = self.dir.join("blobs").join(&hash[..2]).join(&hash);
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(Error::io(&path, &e)),
                _ => {}
            }
            tx.execute("DELETE FROM blob WHERE hash = ?1", [hash])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Guards deletions: `path` must be directly inside one of our folders.
    fn owned(&self, sub: &str, path: &Path) -> Result<()> {
        if path.parent() == Some(&self.dir.join(sub)) && path.file_name().is_some() {
            return Ok(());
        }
        Err(damaged("a stored path is outside fennio's folder"))
    }
}

#[derive(Debug, Clone, Copy)]
enum Table {
    Change,
    Checkpoint,
    Job,
}

#[derive(Debug)]
struct Record {
    time: i64,
    table: Table,
    id: i64,
}

fn migrate(db: &mut Connection) -> Result<()> {
    let version = |db: &Connection| db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
    if version(db)? == 1 {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Another process may have done it while this one waited.
    match version(&tx)? {
        0 => {
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "user_version", 1)?;
            tx.commit()?;
            Ok(())
        }
        1 => Ok(()),
        _ => Err(Error::new(
            ErrorCode::Storage,
            "the history was written by a newer fennio",
        )
        .hint("Update fennio, or set FENNIO_DATA_DIR to another folder.")),
    }
}

fn insert_items(db: &Connection, id: i64, items: &[ChangeItem]) -> Result<()> {
    let mut insert = db.prepare(
        "INSERT INTO change_item (change_id, seq, path, before, after, before_blob, after_blob)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for (seq, item) in items.iter().enumerate() {
        insert.execute(params![
            id,
            to_i64(seq as u64),
            text_path(&item.path)?,
            to_json(&item.before)?,
            to_json(&item.after)?,
            item.before.blob(),
            item.after.blob(),
        ])?;
    }
    Ok(())
}

fn read_checkpoint(r: &Row<'_>) -> rusqlite::Result<Checkpoint> {
    Ok(Checkpoint {
        id: r.get(0)?,
        time: timefmt::rfc3339(r.get(1)?),
        root: r.get::<_, String>(2)?.into(),
        label: r.get(3)?,
        files: r.get::<_, i64>(4)?.try_into().unwrap_or(0),
        bytes: r.get::<_, i64>(5)?.try_into().unwrap_or(0),
        copied_bytes: r.get::<_, i64>(6)?.try_into().unwrap_or(0),
        all: r.get(7)?,
    })
}

fn create_private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| Error::io(path, &e))
}

fn text_path(path: &Path) -> Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        Error::new(
            ErrorCode::Unsupported,
            format!("{} is not a UTF-8 path", path.display()),
        )
    })
}

fn to_json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| damaged(&e.to_string()))
}

fn from_json<T: for<'a> Deserialize<'a>>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|e| damaged(&e.to_string()))
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn damaged(why: &str) -> Error {
    Error::new(ErrorCode::Storage, format!("fennio storage: {why}"))
}

fn no_such(what: &str, id: i64) -> Error {
    Error::new(ErrorCode::NotFound, format!("there is no {what} {id}"))
        .hint("It may have been pruned. List the ones that exist.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        (dir, store)
    }

    fn record(store: &mut Store, path: &str, text: &str, undoes: Option<i64>) -> i64 {
        let hash = store.put_blob(text.as_bytes()).unwrap();
        let after = PathState::File {
            hash,
            size: text.len() as u64,
            mode: 0o644,
            saved: true,
        };
        let id = store
            .begin_change(&NewChange {
                operation: "write".into(),
                summary: format!("write {path}"),
                items: vec![ChangeItem {
                    path: path.into(),
                    before: PathState::Absent,
                    after,
                }],
                undoes,
            })
            .unwrap();
        store.finish_change(id, None).unwrap();
        id
    }

    #[test]
    fn the_folder_is_private() {
        let (_d, store) = store();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(store.dir()), 0o700);
        let hash = store.put_blob(b"secret").unwrap();
        assert_eq!(mode(&store.blob_path(&hash)), 0o600);
        let job = store.add_job(&["ls".into()], Path::new("/")).unwrap();
        assert_eq!(mode(&job.log), 0o600);
    }

    #[test]
    fn contents_round_trip_and_damage_is_noticed() {
        let (_d, store) = store();
        let hash = store.put_blob(b"hello").unwrap();
        assert_eq!(store.put_blob(b"hello").unwrap(), hash);
        assert_eq!(store.get_blob(&hash).unwrap(), b"hello");
        fs::write(store.blob_path(&hash), "other").unwrap();
        assert_eq!(store.get_blob(&hash).unwrap_err().code, ErrorCode::Storage);
        assert!(store.get_blob("../../etc/passwd").is_err());
    }

    #[test]
    fn capture_covers_every_kind() {
        let (d, store) = store();
        let at = |name: &str| d.path().join(name);
        fs::write(at("f"), "x").unwrap();
        std::os::unix::fs::symlink("f", at("l")).unwrap();
        assert_eq!(store.capture(&at("none")).unwrap(), PathState::Absent);
        assert!(matches!(
            store.capture(&at("f")).unwrap(),
            PathState::File {
                size: 1,
                saved: true,
                ..
            }
        ));
        assert!(matches!(
            store.capture(d.path()).unwrap(),
            PathState::Dir { .. }
        ));
        assert_eq!(
            store.capture(&at("l")).unwrap(),
            PathState::Symlink { target: "f".into() }
        );
    }

    #[test]
    fn undo_and_redo_are_tracked() {
        let (_d, mut store) = store();
        let first = record(&mut store, "/p/a", "1", None);
        let second = record(&mut store, "/p/b", "2", None);
        record(&mut store, "/other/c", "3", None);
        let p = Path::new("/p");
        assert_eq!(store.latest_undoable(p).unwrap(), Some(second));
        assert_eq!(store.latest_undoable(Path::new("/pp")).unwrap(), None);

        let undo = record(&mut store, "/p/b", "", Some(second));
        assert_eq!(store.change(second).unwrap().undone_by, Some(undo));
        assert_eq!(store.latest_undoable(p).unwrap(), Some(first));

        let redo = record(&mut store, "/p/b", "2", Some(undo));
        assert_eq!(store.change(undo).unwrap().undone_by, Some(redo));
        assert_eq!(store.change(second).unwrap().undone_by, None);
        assert_eq!(store.latest_undoable(p).unwrap(), Some(second));
    }

    #[test]
    fn unfinished_changes_stay_visible() {
        let (_d, mut store) = store();
        let id = store
            .begin_change(&NewChange {
                operation: "apply".into(),
                summary: "s".into(),
                items: vec![],
                undoes: None,
            })
            .unwrap();
        assert!(!store.change(id).unwrap().finished);
        store.abandon_change(id).unwrap();
        assert_eq!(store.change(id).unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn only_the_first_end_of_a_job_counts() {
        let (_d, store) = store();
        let job = store
            .add_job(&["sleep".into(), "9".into()], Path::new("/"))
            .unwrap();
        let end = |status| JobEnd {
            status,
            duration_ms: 5,
            exit_code: None,
            signal: Some(15),
        };
        assert!(store.end_job(job.id, &end(JobStatus::Stopped)).unwrap());
        assert!(!store.end_job(job.id, &end(JobStatus::Exited)).unwrap());
        assert_eq!(store.job(job.id).unwrap().status, JobStatus::Stopped);
    }

    #[test]
    fn pruning_removes_old_records_and_their_files() {
        let (_d, mut store) = store();
        let old = record(&mut store, "/p/a", "old contents", None);
        let blob = store.change(old).unwrap().items[0]
            .after
            .blob()
            .unwrap()
            .to_owned();
        let dir = store.new_checkpoint_dir().unwrap();
        fs::write(dir.join("f"), "x").unwrap();
        store
            .add_checkpoint(&NewCheckpoint {
                root: "/p".into(),
                label: None,
                files: 1,
                bytes: 1,
                copied_bytes: 1,
                all: false,
                dir: dir.clone(),
            })
            .unwrap();
        let running = store.add_job(&["x".into()], Path::new("/")).unwrap();

        let now = timefmt::now();
        store.prune(now, MAX_AGE_SECS, 0).unwrap();
        assert!(store.change(old).is_ok(), "recent records survive");

        store
            .prune(now + MAX_AGE_SECS + 10, MAX_AGE_SECS, MAX_BYTES)
            .unwrap();
        assert!(store.change(old).is_err());
        assert!(!store.blob_path(&blob).exists());
        assert!(!dir.exists());
        assert!(store.job(running.id).is_ok(), "running jobs survive");
    }

    #[test]
    fn pruning_by_size_drops_the_oldest_first() {
        let (_d, mut store) = store();
        let first = record(&mut store, "/p/a", &"a".repeat(1000), None);
        let second = record(&mut store, "/p/b", &"b".repeat(1000), None);
        store
            .prune(timefmt::now() + 2 * GRACE_SECS, MAX_AGE_SECS, 1500)
            .unwrap();
        assert!(store.change(first).is_err());
        assert!(store.change(second).is_ok());
    }

    #[test]
    fn clearing_empties_everything() {
        let (_d, mut store) = store();
        record(&mut store, "/p/a", "contents", None);
        let cleared = store.clear().unwrap();
        assert_eq!((cleared.changes, cleared.bytes_freed), (1, 8));
        assert!(store.changes().unwrap().is_empty());
    }

    #[test]
    fn deletions_stay_inside_the_folder() {
        let (d, store) = store();
        let precious = d.path().join("precious");
        fs::create_dir(&precious).unwrap();
        for path in [
            precious.clone(),
            store.dir().join("checkpoints"),
            store.dir().join("checkpoints/../../precious"),
        ] {
            assert!(
                store.discard_checkpoint_dir(&path).is_err(),
                "{}",
                path.display()
            );
        }
        assert!(precious.exists());
    }

    #[test]
    fn many_processes_can_share_it() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::thread::scope(|scope| {
            for t in 0..8 {
                let data = &data;
                scope.spawn(move || {
                    let mut store = Store::open(data).unwrap();
                    for i in 0..10 {
                        record(&mut store, &format!("/p/{t}-{i}"), "same", None);
                    }
                });
            }
        });
        assert_eq!(Store::open(&data).unwrap().changes().unwrap().len(), 80);
    }
}

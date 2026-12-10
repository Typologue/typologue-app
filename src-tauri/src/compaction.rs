use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::{Failure, Result};

const IDLE_FOR: Duration = Duration::from_secs(15);
const CHECK_INTERVAL: Duration = Duration::from_secs(3);
const ERROR_BACKOFF: Duration = Duration::from_secs(60);
const MIN_FREE: u64 = 4 * 1024 * 1024;
const LEGACY_FREE: u64 = 64 * 1024 * 1024;
const BATCH: u64 = 2 * 1024 * 1024;
const LARGE_WAL: u64 = 8 * 1024 * 1024;

pub(crate) struct Activity(Mutex<Live>);

struct Live {
    users: usize,
    last_finished: Instant,
    stopped: bool,
}

impl Activity {
    fn new() -> Self {
        Self(Mutex::new(Live {
            users: 0,
            last_finished: Instant::now(),
            stopped: false,
        }))
    }

    fn state(&self) -> MutexGuard<'_, Live> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn enter(&self) -> InUse<'_> {
        self.state().users += 1;
        InUse(self)
    }

    fn idle(&self) -> bool {
        let live = self.state();
        !live.stopped && live.users == 0 && live.last_finished.elapsed() >= IDLE_FOR
    }
}

pub(crate) struct InUse<'a>(&'a Activity);

impl Drop for InUse<'_> {
    fn drop(&mut self) {
        let mut live = self.0.state();
        live.users -= 1;
        live.last_finished = Instant::now();
    }
}

struct Pages {
    mode: u32,
    size: u64,
    count: u64,
    free: u64,
}

impl Pages {
    fn read(db: &Connection) -> rusqlite::Result<Self> {
        Ok(Self {
            mode: db.pragma_query_value(None, "auto_vacuum", |row| row.get(0))?,
            size: db.pragma_query_value(None, "page_size", |row| row.get(0))?,
            count: db.pragma_query_value(None, "page_count", |row| row.get(0))?,
            free: db.pragma_query_value(None, "freelist_count", |row| row.get(0))?,
        })
    }

    fn eligible(&self) -> bool {
        let free_bytes = self.free.saturating_mul(self.size);
        free_bytes >= MIN_FREE
            && (self.mode == 2 || self.free >= self.count.div_ceil(4) || free_bytes >= LEGACY_FREE)
    }

    fn compact(&self, db: &Connection) -> rusqlite::Result<()> {
        if self.mode == 0 {
            db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
            return db.execute_batch("VACUUM");
        }
        if self.mode == 1 {
            db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }

        let pages = (BATCH / self.size).max(1);
        let mut command = db.prepare(&format!("PRAGMA incremental_vacuum({pages})"))?;
        let mut rows = command.query([])?;
        // SQLite emits one row for each vacuum step.
        while rows.next()?.is_some() {}
        Ok(())
    }
}

pub(crate) fn configure_empty_database(db: &Connection) -> rusqlite::Result<()> {
    let pages: u64 = db.pragma_query_value(None, "page_count", |row| row.get(0))?;
    if pages == 0 {
        db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    }
    Ok(())
}

pub(crate) struct Maintenance {
    activity: Arc<Activity>,
    checkpoint_pending: Arc<AtomicBool>,
    wal: PathBuf,
    worker: Option<JoinHandle<()>>,
}

impl Maintenance {
    pub(crate) fn start(database: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(Failure::storage)?;
        db.busy_timeout(Duration::ZERO).map_err(Failure::storage)?;
        // Checkpoint explicitly so a large legacy migration can yield to foreground work.
        db.pragma_update(None, "wal_autocheckpoint", 0)
            .map_err(Failure::storage)?;
        let activity = Arc::new(Activity::new());
        let checkpoint_pending = Arc::new(AtomicBool::new(false));
        let wal = database.with_file_name("study.sqlite3-wal");
        let worker_activity = Arc::clone(&activity);
        let worker_pending = Arc::clone(&checkpoint_pending);
        let worker_wal = wal.clone();
        let progress_activity = Arc::clone(&activity);
        db.progress_handler(512, Some(move || !progress_activity.idle()));
        let worker = thread::Builder::new()
            .name("study-compaction".into())
            .spawn(move || {
                while !worker_activity.state().stopped {
                    let mut next = CHECK_INTERVAL;
                    if worker_activity.idle() {
                        match wal_bytes(&worker_wal) {
                            Ok(bytes) => {
                                if let Err(error) =
                                    maintain(&db, &worker_activity, &worker_pending, bytes)
                                    && !matches!(
                                        error.sqlite_error_code(),
                                        Some(
                                            ErrorCode::DatabaseBusy
                                                | ErrorCode::DatabaseLocked
                                                | ErrorCode::OperationInterrupted
                                        )
                                    )
                                {
                                    eprintln!("study database compaction: {error}");
                                    next = ERROR_BACKOFF;
                                }
                            }
                            Err(error) => {
                                eprintln!("study database WAL size: {error}");
                                next = ERROR_BACKOFF;
                            }
                        }
                    }
                    thread::park_timeout(next);
                }
            })
            .map_err(Failure::storage)?;
        Ok(Self {
            activity,
            checkpoint_pending,
            wal,
            worker: Some(worker),
        })
    }

    pub(crate) fn activity(&self) -> Arc<Activity> {
        Arc::clone(&self.activity)
    }

    pub(crate) fn enter(&self) -> InUse<'_> {
        self.activity.enter()
    }

    pub(crate) fn pending(&self, db: &Connection) -> Result<bool> {
        Ok(self.checkpoint_pending.load(Ordering::Acquire)
            || wal_bytes(&self.wal).map_err(Failure::storage)? >= LARGE_WAL
            || Pages::read(db).map_err(Failure::storage)?.eligible())
    }
    pub(crate) fn stop(&mut self) {
        self.activity.state().stopped = true;
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            if worker.join().is_err() {
                eprintln!("study database compaction worker stopped unexpectedly");
            }
        }
    }
}

impl Drop for Maintenance {
    fn drop(&mut self) {
        self.stop();
    }
}

fn wal_bytes(wal: &Path) -> io::Result<u64> {
    match wal.metadata() {
        Ok(file) => Ok(file.len()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error),
    }
}

fn maintain(
    db: &Connection,
    activity: &Activity,
    checkpoint_pending: &AtomicBool,
    wal_size: u64,
) -> rusqlite::Result<()> {
    let pages = Pages::read(db)?;
    if pages.eligible() && activity.idle() {
        checkpoint_pending.store(true, Ordering::Release);
        pages.compact(db)?;
    }
    if (checkpoint_pending.load(Ordering::Acquire) || wal_size >= LARGE_WAL) && activity.idle() {
        let (busy, frames, copied): (u32, i64, i64) =
            db.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        if busy == 0 && frames == copied && activity.idle() {
            let busy: u32 =
                db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
            if busy == 0 {
                checkpoint_pending.store(false, Ordering::Release);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::atomic::AtomicUsize};

    use super::*;

    struct Profile {
        path: PathBuf,
        db: Option<Connection>,
    }

    impl Profile {
        fn with_free_pages(incremental: bool) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let directory = std::env::temp_dir().join(format!(
                "typologue-compaction-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&directory).unwrap();
            let path = directory.join("study.sqlite3");
            let db = Connection::open(&path).unwrap();
            if incremental {
                configure_empty_database(&db).unwrap();
            }
            db.execute_batch(
                "PRAGMA journal_mode=WAL;
                 PRAGMA wal_autocheckpoint=0;
                 CREATE TABLE source (id TEXT PRIMARY KEY, body TEXT NOT NULL);
                 CREATE TABLE checkpoints (id TEXT PRIMARY KEY, cursor INTEGER NOT NULL);
                 CREATE TABLE cache (payload BLOB NOT NULL);
                 INSERT INTO source VALUES ('article', 'The library opens tomorrow.');
                 INSERT INTO checkpoints VALUES ('session', 7);
                 INSERT INTO cache VALUES (zeroblob(10485760));
                 DELETE FROM cache;
                 PRAGMA wal_checkpoint(TRUNCATE);",
            )
            .unwrap();
            Self { path, db: Some(db) }
        }

        fn connection(&self) -> &Connection {
            self.db.as_ref().unwrap()
        }

        fn wal(&self) -> PathBuf {
            self.path.with_file_name("study.sqlite3-wal")
        }

        fn check_study(&self) {
            let db = Connection::open(&self.path).unwrap();
            assert_eq!(
                db.query_row("SELECT body FROM source", [], |row| row.get::<_, String>(0))
                    .unwrap(),
                "The library opens tomorrow."
            );
            assert_eq!(
                db.query_row("SELECT cursor FROM checkpoints", [], |row| row
                    .get::<_, u32>(0))
                    .unwrap(),
                7
            );
            assert_eq!(
                db.pragma_query_value(None, "integrity_check", |row| row.get::<_, String>(0))
                    .unwrap(),
                "ok"
            );
        }
    }

    impl Drop for Profile {
        fn drop(&mut self) {
            drop(self.db.take());
            fs::remove_dir_all(self.path.parent().unwrap()).unwrap();
        }
    }

    fn idle(activity: &Activity) {
        activity.state().last_finished = Instant::now() - IDLE_FOR;
    }

    #[test]
    fn compacts_free_pages_in_bounded_batches_only_after_idle() {
        let profile = Profile::with_free_pages(true);
        let db = profile.connection();
        let activity = Activity::new();
        let pending = AtomicBool::new(false);
        let before = Pages::read(db).unwrap();
        let before_bytes = profile.path.metadata().unwrap().len();
        assert_eq!(before.mode, 2);
        assert!(before.eligible());

        idle(&activity);
        let active = activity.enter();
        maintain(db, &activity, &pending, 0).unwrap();
        assert_eq!(Pages::read(db).unwrap().free, before.free);
        drop(active);
        maintain(db, &activity, &pending, 0).unwrap();
        assert_eq!(Pages::read(db).unwrap().free, before.free);

        idle(&activity);
        maintain(db, &activity, &pending, 0).unwrap();
        let after = Pages::read(db).unwrap();
        let removed_bytes = before_bytes - profile.path.metadata().unwrap().len();
        assert_eq!(before.free - after.free, BATCH / before.size);
        assert!(removed_bytes >= BATCH && after.eligible());
        assert!(!pending.load(Ordering::Acquire));
        profile.check_study();
    }

    #[test]
    fn legacy_profile_compacts_and_enables_incremental_mode() {
        let profile = Profile::with_free_pages(false);
        let db = profile.connection();
        let activity = Activity::new();
        let pending = AtomicBool::new(false);
        let before = profile.path.metadata().unwrap().len();
        assert_eq!(Pages::read(db).unwrap().mode, 0);
        idle(&activity);

        maintain(db, &activity, &pending, 0).unwrap();
        let after = Pages::read(db).unwrap();
        assert_eq!(after.mode, 2);
        assert_eq!(after.free, 0);
        assert!(before - profile.path.metadata().unwrap().len() >= MIN_FREE);
        assert_eq!(wal_bytes(&profile.wal()).unwrap(), 0);
        profile.check_study();
    }

    #[test]
    fn waits_for_a_reader_before_truncating_the_wal() {
        let profile = Profile::with_free_pages(true);
        let db = profile.connection();
        let reader = Connection::open(&profile.path).unwrap();
        let read = reader.unchecked_transaction().unwrap();
        let _: u32 = read
            .query_row("SELECT cursor FROM checkpoints", [], |row| row.get(0))
            .unwrap();
        let activity = Activity::new();
        let pending = AtomicBool::new(false);
        idle(&activity);

        maintain(db, &activity, &pending, 0).unwrap();
        let blocked = wal_bytes(&profile.wal()).unwrap();
        assert!(pending.load(Ordering::Acquire));
        assert!(blocked > 0);
        drop(read);
        maintain(db, &activity, &pending, blocked).unwrap();
        assert!(!pending.load(Ordering::Acquire));
        assert_eq!(wal_bytes(&profile.wal()).unwrap(), 0);
        profile.check_study();
    }

    #[test]
    fn resumed_activity_interrupts_a_legacy_rewrite() {
        let profile = Profile::with_free_pages(false);
        let db = profile.connection();
        db.execute_batch(
            "CREATE TABLE durable_fixture (id INTEGER PRIMARY KEY);
             WITH RECURSIVE rows(n) AS (VALUES (1) UNION ALL SELECT n + 1 FROM rows WHERE n < 1000)
             INSERT INTO durable_fixture SELECT n FROM rows;",
        )
        .unwrap();
        let before = Pages::read(db).unwrap();
        let activity = Arc::new(Activity::new());
        idle(&activity);
        let foreground = Arc::clone(&activity);
        let calls = AtomicUsize::new(0);
        db.progress_handler(
            1,
            Some(move || {
                if calls.fetch_add(1, Ordering::Relaxed) == 500 {
                    let _request = foreground.enter();
                }
                !foreground.idle()
            }),
        );
        let error = before.compact(db).unwrap_err();
        db.progress_handler(0, None::<fn() -> bool>);
        assert_eq!(
            error.sqlite_error_code(),
            Some(ErrorCode::OperationInterrupted)
        );
        assert_eq!(Pages::read(db).unwrap().free, before.free);
        profile.check_study();
    }
}

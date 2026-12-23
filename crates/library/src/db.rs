use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::LibraryError;

/// A versioned SQL migration embedded in the binary.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: u32,
    pub sql: &'static str,
}

/// Built-in schema migrations applied in ascending version order.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("../migrations/0001_init.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("../migrations/0002_add_track_genre.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("../migrations/0003_add_track_lyrics.sql"),
    },
    Migration {
        version: 4,
        sql: include_str!("../migrations/0004_add_yt_video_id.sql"),
    },
];

/// Thread-safe handle to the SQLite library database (WAL + FTS5).
pub struct LibraryDb {
    pub(crate) conn: Mutex<Connection>,
    path: Option<PathBuf>,
}

impl LibraryDb {
    /// Opens (or creates) a persistent SQLite database at `path`, applies required
    /// PRAGMAs, and runs any pending versioned migrations with backup/restore safety.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, LibraryError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(&path)?;
        let db = Self {
            conn: Mutex::new(conn),
            path: Some(path),
        };
        db.configure_pragmas(true)?;
        db.run_migrations(MIGRATIONS)?;
        Ok(db)
    }

    /// Opens an isolated in-memory SQLite database suitable for unit tests.
    pub fn open_in_memory() -> Result<Self, LibraryError> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Mutex::new(conn),
            path: None,
        };
        db.configure_pragmas(false)?;
        db.run_migrations(MIGRATIONS)?;
        Ok(db)
    }

    /// Returns the filesystem path for file-backed databases, or `None` for in-memory DBs.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Returns the current schema version stored in `schema_meta`.
    pub fn schema_version(&self) -> Result<u32, LibraryError> {
        let conn = self.lock_conn()?;
        Ok(read_schema_version(&conn)?)
    }

    /// Executes a sequence of versioned migrations.
    ///
    /// For file-backed databases, copies `<db_path>` to `<db_path>.bak.<version>`
    /// before executing each migration in a single transaction, and restores the
    /// backup on failure.
    pub fn run_migrations(&self, migrations: &[Migration]) -> Result<(), LibraryError> {
        let mut conn = self.lock_conn()?;
        let mut current = read_schema_version(&conn)?;

        let mut ordered: Vec<Migration> = migrations.to_vec();
        ordered.sort_by_key(|m| m.version);

        for migration in ordered {
            if migration.version <= current {
                continue;
            }

            let backup_path = self.create_backup_if_file(&conn, migration.version)?;

            let tx = conn.transaction()?;
            let result = (|| -> Result<(), rusqlite::Error> {
                tx.execute_batch(migration.sql)?;
                tx.execute(
                    "CREATE TABLE IF NOT EXISTS schema_meta (
                        key TEXT PRIMARY KEY,
                        value TEXT NOT NULL
                    )",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO schema_meta(key, value) VALUES('schema_version', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![migration.version.to_string()],
                )?;
                tx.commit()
            })();

            if let Err(err) = result {
                if let (Some(db_path), Some(bak_path)) =
                    (self.path.as_deref(), backup_path.as_deref())
                {
                    if bak_path.exists() {
                        for suffix in ["-wal", "-shm"] {
                            let _ = fs::remove_file(format!("{}{}", db_path.display(), suffix));
                        }
                        let _ = fs::copy(bak_path, db_path);
                    }
                }
                return Err(LibraryError::Migration {
                    version: migration.version,
                    message: err.to_string(),
                });
            }

            current = migration.version;
        }

        Ok(())
    }

    pub(crate) fn lock_conn(&self) -> Result<MutexGuard<'_, Connection>, LibraryError> {
        self.conn.lock().map_err(|_| LibraryError::Migration {
            version: 0,
            message: "database mutex poisoned".to_string(),
        })
    }

    fn configure_pragmas(&self, file_backed: bool) -> Result<(), LibraryError> {
        let conn = self.lock_conn()?;
        if file_backed {
            let _: String = conn.query_row("PRAGMA journal_mode = WAL;", [], |r| r.get(0))?;
        }
        conn.execute_batch(
            "PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -16000;
             PRAGMA foreign_keys = ON;",
        )?;
        Ok(())
    }

    fn create_backup_if_file(
        &self,
        conn: &Connection,
        version: u32,
    ) -> Result<Option<PathBuf>, LibraryError> {
        let Some(db_path) = self.path.as_deref() else {
            return Ok(None);
        };
        if !db_path.exists() {
            return Ok(None);
        }
        let backup_name = format!("{}.bak.{version}", db_path.display());
        let backup_path = PathBuf::from(backup_name);
        if backup_path.exists() {
            fs::remove_file(&backup_path)?;
        }
        // Snapshot via VACUUM INTO so WAL pages are included consistently.
        conn.execute(
            "VACUUM INTO ?1",
            params![backup_path.to_string_lossy().as_ref()],
        )?;
        Ok(Some(backup_path))
    }
}

fn read_schema_version(conn: &Connection) -> Result<u32, rusqlite::Error> {
    let table_exists: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'schema_meta'",
            [],
            |r| r.get(0),
        )
        .optional()?;

    if table_exists.is_none() {
        return Ok(0);
    }

    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM schema_meta WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        )
        .optional()?;

    Ok(raw.and_then(|v| v.parse::<u32>().ok()).unwrap_or(0))
}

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
        read_schema_version(&conn)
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

            let result = {
                let tx = conn.transaction()?;
                let inner = (|| -> Result<(), rusqlite::Error> {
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
                    Ok(())
                })();
                match inner {
                    Ok(()) => tx.commit(),
                    Err(err) => Err(err),
                }
            };

            if let Err(err) = result {
                if let (Some(db_path), Some(bak_path)) =
                    (self.path.as_deref(), backup_path.as_deref())
                {
                    if bak_path.exists() {
                        // Release open SQLite file handles (including -wal/-shm) before restoring
                        // so Windows file locks do not block backup restoration.
                        if let Ok(mem_conn) = Connection::open_in_memory() {
                            *conn = mem_conn;
                        }
                        for suffix in ["-wal", "-shm"] {
                            let _ = fs::remove_file(append_path_suffix(db_path, suffix));
                        }
                        if fs::copy(bak_path, db_path).is_ok() {
                            if let Ok(reopened) = Connection::open(db_path) {
                                let _ = configure_conn_pragmas(&reopened, true);
                                *conn = reopened;
                            }
                        }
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
        configure_conn_pragmas(&conn, file_backed)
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
        let backup_path = append_path_suffix(db_path, &format!(".bak.{version}"));
        if backup_path.exists() {
            fs::remove_file(&backup_path)?;
        }
        let backup_str = backup_path.to_str().ok_or_else(|| {
            LibraryError::InvalidPath(format!(
                "non-UTF8 database backup path is unsupported by VACUUM INTO: {}",
                backup_path.display()
            ))
        })?;
        // Snapshot via VACUUM INTO so WAL pages are included consistently.
        conn.execute("VACUUM INTO ?1", params![backup_str])?;
        Ok(Some(backup_path))
    }
}

pub(crate) fn append_path_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn configure_conn_pragmas(conn: &Connection, file_backed: bool) -> Result<(), LibraryError> {
    if file_backed {
        let _: String = conn.query_row("PRAGMA journal_mode = WAL;", [], |r| r.get(0))?;
    }
    conn.execute_batch(
        "PRAGMA busy_timeout = 5000;
         PRAGMA synchronous = NORMAL;
         PRAGMA cache_size = -16000;
         PRAGMA foreign_keys = ON;",
    )?;
    Ok(())
}

fn read_schema_version(conn: &Connection) -> Result<u32, LibraryError> {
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

    match raw {
        None => Ok(0),
        Some(v) => v
            .trim()
            .parse::<u32>()
            .map_err(|_| LibraryError::Migration {
                version: 0,
                message: format!("corrupt schema_version value in schema_meta: '{v}'"),
            }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn migrates_v1_database_through_v4_preserving_data_and_integrity() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("v1_library.db");

        // Build an authentic v1 database using 0001_init.sql only.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA foreign_keys = ON;",
            )
            .unwrap();
            let tx = conn.unchecked_transaction().unwrap();
            tx.execute_batch(MIGRATIONS[0].sql).unwrap();
            tx.execute(
                "INSERT INTO schema_meta(key, value) VALUES('schema_version', '1')",
                [],
            )
            .unwrap();

            tx.execute(
                "INSERT INTO tracks
                    (id, title, artist, album, file_path, duration_ms,
                     file_size_bytes, modified_at_ms, format, content_hash, added_at_ms)
                 VALUES
                    ('t1', 'Digital Love', 'Daft Punk', 'Discovery', 'daft/digital_love.flac',
                     298000, 32000000, 1700000000100, 'flac', 'hash-v1-t1', 1700000000000),
                    ('t2', 'Midnight City', 'M83', 'Hurry Up', 'm83/midnight_city.mp3',
                     243000, 9800000, 1700000000200, 'mp3', NULL, 1700000000050)",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO track_artists (track_id, artist_name, position) VALUES
                    ('t1', 'Daft Punk', 0),
                    ('t2', 'M83', 0)",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO playlists (id, name, description, source_json, created_at_ms, updated_at_ms)
                 VALUES ('p1', 'V1 Favorites', 'Migrated from v1', '{\"type\":\"local\"}', 1000, 2000)",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, position, added_at_ms) VALUES
                    ('p1', 't2', 0, 1100),
                    ('p1', 't1', 1, 1200)",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO play_history
                    (id, track_id, artist, started_at_ms, listened_ms, duration_ms, completed, skipped)
                 VALUES
                    ('e1', 't1', 'Daft Punk', 1700000005000, 298000, 298000, 1, 0),
                    ('e2', 't2', 'M83', 1700000009000, 45000, 243000, 0, 1)",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO download_queue
                    (id, url, target_filename, status_json, attempts, progress, created_at_ms, updated_at_ms)
                 VALUES
                    ('d1', 'https://music.youtube.com/watch?v=abc123', 'song.m4a', '{\"state\":\"queued\"}', 1, 0.25, 500, 600)",
                [],
            )
            .unwrap();
            tx.commit().unwrap();
        }

        // Open through LibraryDb::open to apply 0002, 0003, and 0004.
        let db = LibraryDb::open(&db_path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 4);

        // Migration backups for v2, v3, v4 should all exist.
        for version in 2..=4 {
            let bak = PathBuf::from(format!("{}.bak.{version}", db_path.display()));
            assert!(bak.exists(), "missing migration backup {}", bak.display());
        }

        // Verify schema additions from 0002, 0003, 0004 + SQLite integrity checks.
        {
            let conn = db.lock_conn().unwrap();
            let mut cols_stmt = conn.prepare("PRAGMA table_info(tracks)").unwrap();
            let cols: HashSet<String> = cols_stmt
                .query_map([], |r| r.get::<_, String>(1))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            assert!(cols.contains("genre"));
            assert!(cols.contains("yt_video_id"));

            let objects: HashSet<String> = conn
                .prepare("SELECT name FROM sqlite_master WHERE type IN ('table', 'index')")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            assert!(objects.contains("track_lyrics"));
            assert!(objects.contains("idx_tracks_genre"));
            assert!(objects.contains("idx_tracks_yt_video_id"));

            let integrity: String = conn
                .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(integrity, "ok");

            let fk_violations: Vec<String> = conn
                .prepare("PRAGMA foreign_key_check;")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            assert!(fk_violations.is_empty(), "fk violations: {fk_violations:?}");
        }

        // Verify all v1 data survived accurately.
        let tracks = db.list_tracks(0, 10).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id, "t1");
        assert_eq!(tracks[0].title, "Digital Love");
        assert_eq!(tracks[0].artists, vec!["Daft Punk"]);
        assert_eq!(tracks[0].content_hash.as_deref(), Some("hash-v1-t1"));
        assert_eq!(tracks[0].genre, None);
        assert_eq!(tracks[1].id, "t2");
        assert_eq!(tracks[1].title, "Midnight City");

        // FTS5 index populated in v1 still works after migrations.
        let searched = db.search_tracks("Digital", 10).unwrap();
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].id, "t1");

        // Playlists & track ordering survived.
        let playlists = db.list_playlists().unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].name, "V1 Favorites");
        assert_eq!(playlists[0].track_ids, vec!["t2", "t1"]);

        // Play history survived in newest-first order.
        let events = db.list_play_events(10).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].id, "e2");
        assert!(events[0].skipped);
        assert_eq!(events[1].id, "e1");
        assert!(events[1].completed);

        // Download queue survived.
        let downloads = db.list_download_queue().unwrap();
        assert_eq!(downloads.len(), 1);
        assert_eq!(downloads[0].id, "d1");

        // New v3/v4 features work on migrated v1 rows.
        db.upsert_track_lyrics("t1", Some("[00:01.00]Last night"), None, "lrclib", 999)
            .unwrap();
        assert!(db.get_track_lyrics("t1").unwrap().is_some());

        db.set_track_yt_video_id("t2", "dX3k_QDnzHE").unwrap();
        assert_eq!(
            db.find_track_by_yt_video_id("dX3k_QDnzHE")
                .unwrap()
                .map(|t| t.id),
            Some("t2".to_string())
        );

        drop(db);

        // Reopening an already-migrated DB is idempotent.
        let reopened = LibraryDb::open(&db_path).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), 4);
        assert_eq!(reopened.list_tracks(0, 10).unwrap().len(), 2);
    }

    #[test]
    fn rejects_corrupt_database_and_corrupt_schema_meta() {
        let dir = tempdir().unwrap();
        let corrupt_path = dir.path().join("corrupt.db");
        fs::write(&corrupt_path, b"not-a-sqlite-database-at-all").unwrap();
        assert!(LibraryDb::open(&corrupt_path).is_err());

        let bad_meta_path = dir.path().join("bad_meta.db");
        {
            let conn = Connection::open(&bad_meta_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO schema_meta (key, value) VALUES ('schema_version', 'not_a_number');",
            )
            .unwrap();
        }
        assert!(matches!(
            LibraryDb::open(&bad_meta_path),
            Err(LibraryError::Migration { .. })
        ));
    }
}

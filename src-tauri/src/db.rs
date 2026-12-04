use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error initializing database directory: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Database mutex poisoned")]
    LockPoisoned,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MoveRecord {
    pub id: i64,
    pub original_path: String,
    pub destination_path: String,
    pub created_dirs: Vec<PathBuf>,
    pub timestamp: String,
    pub undone: bool,
}

/// Thread-safe SQLite audit and undo log for Fold move operations.
pub struct MoveDb {
    conn: Mutex<Connection>,
}

impl MoveDb {
    /// Opens or creates the SQLite database at `path` and ensures schema initialization.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    /// Creates an in-memory SQLite database (primarily for unit testing).
    pub fn in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS moves (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                original_path TEXT NOT NULL,
                destination_path TEXT NOT NULL,
                created_dirs_json TEXT NOT NULL,
                timestamp TEXT NOT NULL,
                undone INTEGER NOT NULL DEFAULT 0
            );",
        )?;
        Ok(())
    }

    /// Records a completed move along with all directories Fold created for it.
    pub fn record_move(
        &self,
        original_path: &Path,
        destination_path: &Path,
        created_dirs: &[PathBuf],
    ) -> Result<i64, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let created_dirs_json = serde_json::to_string(
            &created_dirs
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
        )?;
        let ts = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO moves (original_path, destination_path, created_dirs_json, timestamp, undone)
             VALUES (?1, ?2, ?3, ?4, 0)",
            params![
                original_path.to_string_lossy().as_ref(),
                destination_path.to_string_lossy().as_ref(),
                created_dirs_json,
                ts
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Returns the most recent move record that has not yet been undone.
    pub fn latest_undoable(&self) -> Result<Option<MoveRecord>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let row = conn
            .query_row(
                "SELECT id, original_path, destination_path, created_dirs_json, timestamp, undone
                 FROM moves
                 WHERE undone = 0
                 ORDER BY id DESC
                 LIMIT 1",
                [],
                |r| {
                    let id: i64 = r.get(0)?;
                    let original_path: String = r.get(1)?;
                    let destination_path: String = r.get(2)?;
                    let created_dirs_json: String = r.get(3)?;
                    let timestamp: String = r.get(4)?;
                    let undone_int: i64 = r.get(5)?;
                    Ok((
                        id,
                        original_path,
                        destination_path,
                        created_dirs_json,
                        timestamp,
                        undone_int != 0,
                    ))
                },
            )
            .optional()?;

        match row {
            None => Ok(None),
            Some((id, original_path, destination_path, created_dirs_json, timestamp, undone)) => {
                let raw_dirs: Vec<String> = serde_json::from_str(&created_dirs_json)?;
                Ok(Some(MoveRecord {
                    id,
                    original_path,
                    destination_path,
                    created_dirs: raw_dirs.into_iter().map(PathBuf::from).collect(),
                    timestamp,
                    undone,
                }))
            }
        }
    }

    /// Marks the given move ID as undone.
    pub fn mark_undone(&self, id: i64) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute("UPDATE moves SET undone = 1 WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Returns the basename of the latest undoable moved file for Tray menu display.
    pub fn latest_undoable_filename(&self) -> Result<Option<String>, DbError> {
        let latest = self.latest_undoable()?;
        Ok(latest.and_then(|rec| {
            Path::new(&rec.destination_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_record_and_undo_lifecycle() {
        let db = MoveDb::in_memory().unwrap();
        assert!(db.latest_undoable().unwrap().is_none());

        let id1 = db
            .record_move(
                Path::new("/tmp/Downloads/a.pdf"),
                Path::new("/tmp/Archive/Finance/a.pdf"),
                &[PathBuf::from("/tmp/Archive/Finance")],
            )
            .unwrap();
        let id2 = db
            .record_move(
                Path::new("/tmp/Downloads/b.pdf"),
                Path::new("/tmp/Archive/Work/b.pdf"),
                &[],
            )
            .unwrap();

        let latest = db.latest_undoable().unwrap().unwrap();
        assert_eq!(latest.id, id2);
        assert_eq!(db.latest_undoable_filename().unwrap().as_deref(), Some("b.pdf"));

        db.mark_undone(id2).unwrap();
        let next = db.latest_undoable().unwrap().unwrap();
        assert_eq!(next.id, id1);

        db.mark_undone(id1).unwrap();
        assert!(db.latest_undoable().unwrap().is_none());
    }
}

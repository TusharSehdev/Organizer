use crate::db::{DbError, MoveDb};
use crate::sanitizer::{resolve_collision, resolve_destination, SanitizeError};
use crate::tree_indexer::TreeCache;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use thiserror::Error;

const RECENT_TTL: Duration = Duration::from_secs(10);

#[derive(Debug, Error)]
pub enum RouterError {
    #[error("Path validation failed: {0}")]
    Sanitize(#[from] SanitizeError),
    #[error("Database error: {0}")]
    Db(#[from] DbError),
    #[error("Source file no longer exists: {0}")]
    SourceMissing(String),
    #[error("Cannot move across volumes without OS support: {0}")]
    CrossVolume(String),
    #[error("Filesystem move failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("Nothing to undo")]
    NothingToUndo,
    #[error("Moved file no longer exists at destination: {0}")]
    UndoTargetMissing(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveOutcome {
    pub move_id: i64,
    pub original_path: String,
    pub destination_path: String,
    pub final_filename: String,
    pub created_dirs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoOutcome {
    pub restored_path: String,
    pub restored_filename: String,
    pub removed_dirs: Vec<String>,
}

/// Thread-safe TTL cache of paths recently moved by Fold so the filesystem watcher
/// ignores self-induced move events and avoids popup loops.
#[derive(Debug, Default)]
pub struct RecentlyMovedCache {
    entries: Mutex<HashMap<PathBuf, Instant>>,
}

impl RecentlyMovedCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark(&self, path: &Path) {
        let key = normalize_cache_key(path);
        if let Ok(mut guard) = self.entries.lock() {
            let now = Instant::now();
            guard.retain(|_, ts| now.duration_since(*ts) < RECENT_TTL);
            guard.insert(key, now);
        }
    }

    pub fn is_recent(&self, path: &Path) -> bool {
        let key = normalize_cache_key(path);
        if let Ok(mut guard) = self.entries.lock() {
            let now = Instant::now();
            guard.retain(|_, ts| now.duration_since(*ts) < RECENT_TTL);
            return guard.contains_key(&key);
        }
        false
    }
}

fn normalize_cache_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Executes a zero-read file move via `std::fs::rename`, with an OS-native cross-volume
/// fallback on Windows (`MoveFileExW`) that never opens or reads user file bytes in Fold.
fn move_file_zero_read(src: &Path, dst: &Path) -> Result<(), RouterError> {
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) => {
            #[cfg(windows)]
            {
                // ERROR_NOT_SAME_DEVICE (17)
                if err.raw_os_error() == Some(17) {
                    return move_file_windows_cross_volume(src, dst);
                }
            }
            #[cfg(not(windows))]
            {
                // EXDEV (18)
                if err.raw_os_error() == Some(18) {
                    return Err(RouterError::CrossVolume(format!(
                        "'{}' and '{}' are on different volumes; please move manually or set Archive Root on the same drive.",
                        src.display(),
                        dst.display()
                    )));
                }
            }
            Err(RouterError::Io(err))
        }
    }
}

#[cfg(windows)]
fn move_file_windows_cross_volume(src: &Path, dst: &Path) -> Result<(), RouterError> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_COPY_ALLOWED: u32 = 0x2;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    extern "system" {
        fn MoveFileExW(
            lpExistingFileName: *const u16,
            lpNewFileName: *const u16,
            dwFlags: u32,
        ) -> i32;
    }

    let src_wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_wide: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let ok = unsafe {
        MoveFileExW(
            src_wide.as_ptr(),
            dst_wide.as_ptr(),
            MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH,
        )
    };

    if ok != 0 {
        Ok(())
    } else {
        let os_err = std::io::Error::last_os_error();
        Err(RouterError::CrossVolume(format!(
            "OS cross-volume move failed ({}): {} -> {}",
            os_err,
            src.display(),
            dst.display()
        )))
    }
}

/// Collects and creates missing directories from `canonical_root` down to `target_dir`,
/// returning the exact list of directories created by Fold so Undo can remove them safely.
fn create_missing_dirs(canonical_root: &Path, target_dir: &Path) -> Result<Vec<PathBuf>, std::io::Error> {
    let rel = target_dir
        .strip_prefix(canonical_root)
        .unwrap_or_else(|_| Path::new(""));
    let mut created = Vec::new();
    let mut cursor = canonical_root.to_path_buf();

    for comp in rel.components() {
        cursor.push(comp);
        if std::fs::symlink_metadata(&cursor).is_err() {
            std::fs::create_dir(&cursor)?;
            created.push(cursor.clone());
        }
    }
    Ok(created)
}

/// Removes newly created empty directories deepest-first on error rollback or Undo.
fn cleanup_empty_dirs_reverse(dirs: &[PathBuf]) -> Vec<String> {
    let mut removed = Vec::new();
    for dir in dirs.iter().rev() {
        if std::fs::remove_dir(dir).is_ok() {
            removed.push(dir.to_string_lossy().into_owned());
        }
    }
    removed
}

/// Moves `source_path` safely inside `archive_root/relative_dir/proposed_filename`,
/// tracking created directories, updating the tree cache, and recording an Undo entry.
pub fn execute_move(
    source_path: &Path,
    archive_root: &Path,
    relative_dir: &str,
    proposed_filename: &str,
    allow_ext_override: bool,
    db: &MoveDb,
    tree_cache: &TreeCache,
    recent_cache: &RecentlyMovedCache,
) -> Result<MoveOutcome, RouterError> {
    if std::fs::symlink_metadata(source_path).is_err() {
        return Err(RouterError::SourceMissing(
            source_path.to_string_lossy().into_owned(),
        ));
    }

    let original_ext = source_path
        .extension()
        .map(|e| e.to_string_lossy().into_owned());

    let (canonical_root, target_dir, final_filename) = resolve_destination(
        archive_root,
        relative_dir,
        proposed_filename,
        original_ext.as_deref(),
        allow_ext_override,
    )?;

    let created_dirs = create_missing_dirs(&canonical_root, &target_dir)?;
    let destination_path = target_dir.join(&final_filename);

    // Mark destination before rename so watcher events fired immediately are suppressed.
    recent_cache.mark(&destination_path);

    if let Err(err) = move_file_zero_read(source_path, &destination_path) {
        cleanup_empty_dirs_reverse(&created_dirs);
        return Err(err);
    }

    if !created_dirs.is_empty() {
        tree_cache.invalidate();
    }

    let move_id = db.record_move(source_path, &destination_path, &created_dirs)?;

    Ok(MoveOutcome {
        move_id,
        original_path: source_path.to_string_lossy().into_owned(),
        destination_path: destination_path.to_string_lossy().into_owned(),
        final_filename,
        created_dirs: created_dirs
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
    })
}

/// Undoes the latest recorded move, restoring the file (resolving any collision at the original
/// location) and removing any newly created directories that remain empty.
pub fn undo_last_move(
    db: &MoveDb,
    tree_cache: &TreeCache,
    recent_cache: &RecentlyMovedCache,
) -> Result<UndoOutcome, RouterError> {
    let record = db.latest_undoable()?.ok_or(RouterError::NothingToUndo)?;

    let dst = PathBuf::from(&record.destination_path);
    if std::fs::symlink_metadata(&dst).is_err() {
        return Err(RouterError::UndoTargetMissing(record.destination_path));
    }

    let orig = PathBuf::from(&record.original_path);
    let orig_parent = orig
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if std::fs::symlink_metadata(&orig_parent).is_err() {
        std::fs::create_dir_all(&orig_parent)?;
    }

    let orig_name = orig
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "restored_file".to_string());
    let resolved_name = resolve_collision(&orig_parent, &orig_name);
    let restore_path = orig_parent.join(&resolved_name);

    // Suppress watcher re-trigger when moving file back into the watched folder!
    recent_cache.mark(&restore_path);
    move_file_zero_read(&dst, &restore_path)?;

    let removed_dirs = cleanup_empty_dirs_reverse(&record.created_dirs);
    if !removed_dirs.is_empty() {
        tree_cache.invalidate();
    }

    db.mark_undone(record.id)?;

    Ok(UndoOutcome {
        restored_path: restore_path.to_string_lossy().into_owned(),
        restored_filename: resolved_name,
        removed_dirs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_move_and_undo_roundtrip_cleans_empty_created_dirs() {
        let dir = tempdir().unwrap();
        let watched = dir.path().join("Downloads");
        let archive = dir.path().join("Archive");
        std::fs::create_dir_all(&watched).unwrap();
        std::fs::create_dir_all(archive.join("Finance")).unwrap();

        let src_file = watched.join("aws_nov.pdf");
        std::fs::write(&src_file, b"metadata test").unwrap();

        let db = MoveDb::in_memory().unwrap();
        let cache = TreeCache::new();
        let recent = RecentlyMovedCache::new();

        // `Finance` already exists, `Invoices/2026` must be created by Fold.
        let outcome = execute_move(
            &src_file,
            &archive,
            "Finance/Invoices/2026",
            "2026-11_AWS.pdf",
            false,
            &db,
            &cache,
            &recent,
        )
        .unwrap();

        assert!(!src_file.exists());
        let moved_path = PathBuf::from(&outcome.destination_path);
        assert!(moved_path.exists());
        assert_eq!(outcome.created_dirs.len(), 2);
        assert!(recent.is_recent(&moved_path));

        // Undo should restore to Downloads and remove `Invoices/2026` and `Invoices`, leaving `Finance`.
        let undo = undo_last_move(&db, &cache, &recent).unwrap();
        assert_eq!(undo.restored_filename, "aws_nov.pdf");
        assert!(src_file.exists());
        assert!(!moved_path.exists());
        assert!(!archive.join("Finance/Invoices/2026").exists());
        assert!(!archive.join("Finance/Invoices").exists());
        assert!(archive.join("Finance").exists());
        assert!(recent.is_recent(&src_file));
    }

    #[test]
    fn test_undo_preserves_non_empty_created_dir() {
        let dir = tempdir().unwrap();
        let watched = dir.path().join("Downloads");
        let archive = dir.path().join("Archive");
        std::fs::create_dir_all(&watched).unwrap();
        std::fs::create_dir_all(&archive).unwrap();

        let src_file = watched.join("invoice.pdf");
        std::fs::write(&src_file, b"").unwrap();

        let db = MoveDb::in_memory().unwrap();
        let cache = TreeCache::new();
        let recent = RecentlyMovedCache::new();

        let outcome = execute_move(
            &src_file,
            &archive,
            "Finance/2026",
            "invoice.pdf",
            false,
            &db,
            &cache,
            &recent,
        )
        .unwrap();

        // User drops another file in `Finance/2026` before undoing.
        let extra = PathBuf::from(&outcome.destination_path)
            .parent()
            .unwrap()
            .join("other.pdf");
        std::fs::write(&extra, b"").unwrap();

        undo_last_move(&db, &cache, &recent).unwrap();
        assert!(src_file.exists());
        // `Finance/2026` was not empty, so it must NOT be deleted.
        assert!(extra.exists());
        assert!(archive.join("Finance/2026").exists());
    }
}

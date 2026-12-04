use crate::config::FoldConfig;
use crate::router::RecentlyMovedCache;
use chrono::{DateTime, Utc};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use notify::event::{ModifyKind, RenameMode};
use notify::{Config as NotifyConfig, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::sync::mpsc;
use tokio::time::Instant;

const SMALL_STABILITY_GAP: Duration = Duration::from_millis(500);
const LARGE_STABILITY_GAP: Duration = Duration::from_millis(1000);
const LARGE_FILE_THRESHOLD_BYTES: u64 = 5 * 1024 * 1024; // 5 MiB
const MAX_DOWNLOAD_WAIT: Duration = Duration::from_secs(4 * 60 * 60); // 4 hours
const BURST_WINDOW: Duration = Duration::from_millis(1200);
const MAX_BURST_WAIT: Duration = Duration::from_millis(4500);

const PARTIAL_SUFFIXES: &[&str] = &[
    ".part",
    ".crdownload",
    ".download",
    ".opdownload",
    ".aria2",
    ".!qb",
    ".!ut",
    ".fdmdownload",
    ".partial",
    ".bc!",
    ".tmp",
];

const LARGE_MEDIA_OR_ARCHIVE_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "m4v", "wmv", "flv", "iso", "img", "zip", "rar", "7z",
    "tar", "gz", "xz", "exe", "msi", "dmg", "pkg", "appimage",
];

/// Zero-read file metadata sent to the frontend and local LLM.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileMetadata {
    pub file_path: String,
    pub file_name: String,
    pub extension: Option<String>,
    pub size_bytes: u64,
    pub created_at: String,
    pub source_folder: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatcherStatusPayload {
    pub paused: bool,
    pub watched_count: usize,
}

/// Builds a case-insensitive `GlobSet` from user ignore patterns.
pub fn build_ignore_globset(patterns: &[String]) -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for raw in patterns {
        let pat = raw.trim();
        if pat.is_empty() {
            continue;
        }
        if let Ok(glob) = GlobBuilder::new(pat).case_insensitive(true).build() {
            builder.add(glob);
        }
    }
    builder.build().unwrap_or_else(|_| GlobSet::empty())
}

/// Returns true if the path's filename matches any ignore pattern or active download partial suffix.
pub fn is_ignored_path(path: &Path, ignore_set: &GlobSet) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    let lower = name.to_ascii_lowercase();
    if PARTIAL_SUFFIXES.iter().any(|suf| lower.ends_with(suf)) {
        return true;
    }
    ignore_set.is_match(name)
}

/// Returns true if `candidate` is located inside `archive_root`.
fn is_inside_archive(candidate: &Path, archive_root: &Path) -> bool {
    if archive_root.as_os_str().is_empty() {
        return false;
    }
    let canon_arch = std::fs::canonicalize(archive_root).unwrap_or_else(|_| archive_root.to_path_buf());
    let canon_cand = candidate
        .parent()
        .and_then(|p| std::fs::canonicalize(p).ok())
        .unwrap_or_else(|| candidate.to_path_buf());

    #[cfg(windows)]
    {
        let a = canon_arch.to_string_lossy().to_ascii_lowercase();
        let c = canon_cand.to_string_lossy().to_ascii_lowercase();
        c == a || c.starts_with(&(a + "\\"))
    }
    #[cfg(not(windows))]
    {
        canon_cand.starts_with(&canon_arch)
    }
}

/// Checks whether a file is still held open by a writer without reading any file bytes.
fn is_file_unlocked_zero_read(path: &Path, is_readonly: bool) -> bool {
    if is_readonly {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // ZERO-READ: open with write(true) + FILE_SHARE_READ (1) only (no read, no truncate).
        // Unlike default sharing (7), excluding FILE_SHARE_WRITE causes Windows to return
        // ERROR_SHARING_VIOLATION (32) whenever ANY downloader holds an active write handle
        // (even if that downloader opened with FILE_SHARE_READ | FILE_SHARE_WRITE), while
        // still allowing read-only handles from Windows Explorer or Search Indexer.
        match std::fs::OpenOptions::new()
            .write(true)
            .share_mode(1)
            .open(path)
        {
            Ok(_) => true,
            Err(err) => !matches!(err.raw_os_error(), Some(32 | 33)),
        }
    }
    #[cfg(not(windows))]
    {
        // ZERO-READ: open write-only without read or truncate permissions to probe OS write availability.
        match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(_) => true,
            Err(err) => err.kind() != std::io::ErrorKind::WouldBlock,
        }
    }
}

/// Checks whether a browser or download-manager partial sibling (e.g. `movie.mkv.part`,
/// `movie.mkv.aria2`, `movie.mkv.!qb`) is still active alongside the target file.
fn has_active_partial_sibling(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(parent) = path.parent() else {
        return false;
    };
    let stem = path.file_stem().and_then(|s| s.to_str());

    for suffix in PARTIAL_SUFFIXES {
        if std::fs::symlink_metadata(parent.join(format!("{}{}", name, suffix))).is_ok() {
            return true;
        }
        if let Some(st) = stem {
            if std::fs::symlink_metadata(parent.join(format!("{}{}", st, suffix))).is_ok() {
                return true;
            }
        }
    }
    false
}

fn is_large_or_media_candidate(path: &Path, size_bytes: u64) -> bool {
    if size_bytes >= LARGE_FILE_THRESHOLD_BYTES {
        return true;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| LARGE_MEDIA_OR_ARCHIVE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Extracts OS metadata only (never opens or reads file bytes).
pub fn extract_file_metadata(path: &Path) -> Option<FileMetadata> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }

    let file_name = path.file_name()?.to_string_lossy().into_owned();
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty());

    let ts: DateTime<Utc> = meta
        .created()
        .or_else(|_| meta.modified())
        .unwrap_or_else(|_| std::time::SystemTime::now())
        .into();

    let source_folder = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Folder".to_string());

    Some(FileMetadata {
        file_path: path.to_string_lossy().into_owned(),
        file_name,
        extension,
        size_bytes: meta.len(),
        created_at: ts.to_rfc3339(),
        source_folder,
    })
}

/// Waits until a newly arrived file finishes downloading/writing cleanly without ever reading bytes.
/// Tracks size + mtime stability across multiple consecutive probes, ensures no partial download
/// sibling exists, and confirms no process holds an active write handle. Continues waiting calmly
/// across multi-minute or multi-hour large file downloads instead of timing out early.
async fn wait_for_file_stability(path: &Path) -> Option<FileMetadata> {
    let started = Instant::now();
    let mut prev_snapshot: Option<(u64, Option<SystemTime>)> = None;
    let mut stable_streak: u8 = 0;
    let mut backoff_ms: u64 = 400;

    while started.elapsed() < MAX_DOWNLOAD_WAIT {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return None;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            return None;
        }

        let size = meta.len();
        let mtime = meta.modified().ok();
        let unlocked =
            !has_active_partial_sibling(path) && is_file_unlocked_zero_read(path, meta.permissions().readonly());

        let snapshot = (size, mtime);
        let unchanged = prev_snapshot == Some(snapshot);

        if unlocked && unchanged {
            stable_streak = stable_streak.saturating_add(1);
        } else {
            stable_streak = if unlocked { 1 } else { 0 };
        }
        prev_snapshot = Some(snapshot);

        // Required consecutive clean probes:
        // - 0-byte file: 5 checks (~2.5s) to skip pre-created placeholders while downloader initializes
        // - Large/media/archive file (>=5 MiB or video/iso/archive ext): 3 checks (~2.0-3.0s stillness)
        // - Normal small files: 2 checks (~500ms stillness)
        let required_streak: u8 = if size == 0 {
            5
        } else if is_large_or_media_candidate(path, size) {
            3
        } else {
            2
        };

        if unlocked && stable_streak >= required_streak {
            return extract_file_metadata(path);
        }

        let sleep_dur = if unlocked && stable_streak > 0 {
            backoff_ms = 400;
            if is_large_or_media_candidate(path, size) && size > 0 {
                LARGE_STABILITY_GAP
            } else {
                SMALL_STABILITY_GAP
            }
        } else {
            // Still actively writing / locked / partial sibling exists: poll calmly up to 5s.
            let wait = Duration::from_millis(backoff_ms);
            backoff_ms = (backoff_ms * 2).min(5000);
            wait
        };

        tokio::time::sleep(sleep_dur).await;
    }

    None
}

/// Collects stabilized files across a 1200ms sliding window (capped at 4.5s max wait)
/// and emits a single batch vector to `on_batch`.
pub async fn run_burst_aggregator<F>(
    mut rx: mpsc::UnboundedReceiver<FileMetadata>,
    mut on_batch: F,
) where
    F: FnMut(Vec<FileMetadata>) + Send + 'static,
{
    let mut buffer: Vec<FileMetadata> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut window_deadline: Option<Instant> = None;
    let mut hard_deadline: Option<Instant> = None;

    loop {
        if buffer.is_empty() {
            match rx.recv().await {
                Some(item) => {
                    seen_paths.insert(item.file_path.clone());
                    buffer.push(item);
                    let now = Instant::now();
                    window_deadline = Some(now + BURST_WINDOW);
                    hard_deadline = Some(now + MAX_BURST_WAIT);
                }
                None => break,
            }
        } else {
            let next_wake = match (window_deadline, hard_deadline) {
                (Some(w), Some(h)) => w.min(h),
                (Some(w), None) => w,
                _ => Instant::now() + BURST_WINDOW,
            };

            tokio::select! {
                maybe_item = rx.recv() => {
                    match maybe_item {
                        Some(item) => {
                            if seen_paths.insert(item.file_path.clone()) {
                                buffer.push(item);
                            }
                            window_deadline = Some(Instant::now() + BURST_WINDOW);
                        }
                        None => {
                            if !buffer.is_empty() {
                                on_batch(std::mem::take(&mut buffer));
                            }
                            break;
                        }
                    }
                }
                _ = tokio::time::sleep_until(next_wake) => {
                    seen_paths.clear();
                    window_deadline = None;
                    hard_deadline = None;
                    let batch = std::mem::take(&mut buffer);
                    if !batch.is_empty() {
                        on_batch(batch);
                    }
                }
            }
        }
    }
}

/// Manages the OS filesystem watcher, ignore filters, stability tasks, and pause state.
pub struct WatcherManager {
    paused: Arc<AtomicBool>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    ignore_set: Arc<Mutex<GlobSet>>,
    archive_root: Arc<Mutex<PathBuf>>,
    watched_dirs: Arc<Mutex<Vec<PathBuf>>>,
    in_flight: Arc<Mutex<HashSet<PathBuf>>>,
    recent_cache: Arc<RecentlyMovedCache>,
    stabilized_tx: mpsc::UnboundedSender<FileMetadata>,
    rt_handle: tokio::runtime::Handle,
}

impl WatcherManager {
    pub fn start<F>(
        initial_config: &FoldConfig,
        recent_cache: Arc<RecentlyMovedCache>,
        on_batch: F,
    ) -> Arc<Self>
    where
        F: FnMut(Vec<FileMetadata>) + Send + 'static,
    {
        let rt_handle = tokio::runtime::Handle::current();
        let (stabilized_tx, stabilized_rx) = mpsc::unbounded_channel();
        rt_handle.spawn(run_burst_aggregator(stabilized_rx, on_batch));

        let manager = Arc::new(Self {
            paused: Arc::new(AtomicBool::new(false)),
            watcher: Mutex::new(None),
            ignore_set: Arc::new(Mutex::new(build_ignore_globset(&initial_config.ignore_patterns))),
            archive_root: Arc::new(Mutex::new(PathBuf::from(initial_config.archive_root.trim()))),
            watched_dirs: Arc::new(Mutex::new(Vec::new())),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            recent_cache,
            stabilized_tx,
            rt_handle,
        });

        manager.reconfigure(initial_config);
        manager
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn set_paused(&self, pause: bool) {
        self.paused.store(pause, Ordering::SeqCst);
    }

    pub fn toggle_paused(&self) -> bool {
        let prev = self.paused.fetch_xor(true, Ordering::SeqCst);
        !prev
    }

    pub fn watched_count(&self) -> usize {
        self.watched_dirs
            .lock()
            .map(|d| d.len())
            .unwrap_or(0)
    }

    /// Rebuilds the OS watcher and ignore rules whenever configuration changes.
    pub fn reconfigure(self: &Arc<Self>, config: &FoldConfig) {
        if let Ok(mut ig) = self.ignore_set.lock() {
            *ig = build_ignore_globset(&config.ignore_patterns);
        }
        if let Ok(mut arch) = self.archive_root.lock() {
            *arch = PathBuf::from(config.archive_root.trim());
        }

        let valid_dirs: Vec<PathBuf> = config
            .watched_folders
            .iter()
            .map(|s| PathBuf::from(s.trim()))
            .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
            .collect();

        if let Ok(mut wd) = self.watched_dirs.lock() {
            *wd = valid_dirs.clone();
        }

        // Drop old watcher before binding new paths.
        if let Ok(mut guard) = self.watcher.lock() {
            *guard = None;
        }

        if valid_dirs.is_empty() {
            return;
        }

        let weak = Arc::downgrade(self);
        let rt_handle = self.rt_handle.clone();

        let watcher_res = RecommendedWatcher::new(
            move |res: notify::Result<Event>| {
                let Ok(event) = res else {
                    return;
                };
                let Some(mgr) = weak.upgrade() else {
                    return;
                };
                if mgr.is_paused() {
                    return;
                }

                let candidate_paths = extract_candidate_paths(&event);
                for path in candidate_paths {
                    mgr.handle_candidate_event(path, &rt_handle);
                }
            },
            NotifyConfig::default(),
        );

        if let Ok(mut watcher) = watcher_res {
            for dir in &valid_dirs {
                let _ = watcher.watch(dir, RecursiveMode::NonRecursive);
            }
            if let Ok(mut guard) = self.watcher.lock() {
                *guard = Some(watcher);
            }
        }
    }

    fn handle_candidate_event(
        self: &Arc<Self>,
        path: PathBuf,
        rt_handle: &tokio::runtime::Handle,
    ) {
        if self.recent_cache.is_recent(&path) {
            return;
        }

        if let Ok(arch) = self.archive_root.lock() {
            if is_inside_archive(&path, &arch) {
                return;
            }
        }

        if let Ok(ig) = self.ignore_set.lock() {
            if is_ignored_path(&path, &ig) {
                return;
            }
        }

        {
            let Ok(mut flight) = self.in_flight.lock() else {
                return;
            };
            if !flight.insert(path.clone()) {
                return;
            }
        }

        let in_flight = Arc::clone(&self.in_flight);
        let recent_cache = Arc::clone(&self.recent_cache);
        let tx = self.stabilized_tx.clone();

        rt_handle.spawn(async move {
            let meta = wait_for_file_stability(&path).await;
            if let Ok(mut flight) = in_flight.lock() {
                flight.remove(&path);
            }
            if let Some(file_meta) = meta {
                if !recent_cache.is_recent(&path) {
                    let _ = tx.send(file_meta);
                }
            }
        });
    }
}

fn extract_candidate_paths(event: &Event) -> Vec<PathBuf> {
    match event.kind {
        EventKind::Create(_) => event.paths.clone(),
        EventKind::Modify(ModifyKind::Name(RenameMode::To | RenameMode::Any)) => {
            event.paths.clone()
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            event.paths.last().cloned().into_iter().collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_ignore_patterns;
    use tokio::sync::Mutex as AsyncMutex;

    #[test]
    fn test_ignore_globs_filter_temp_and_system_files() {
        let set = build_ignore_globset(&default_ignore_patterns());
        assert!(is_ignored_path(Path::new("/tmp/file.crdownload"), &set));
        assert!(is_ignored_path(Path::new("/tmp/file.tmp"), &set));
        assert!(is_ignored_path(Path::new("/tmp/file.part"), &set));
        assert!(is_ignored_path(Path::new("/tmp/~$Budget.xlsx"), &set));
        assert!(is_ignored_path(Path::new("/tmp/.DS_Store"), &set));
        assert!(is_ignored_path(Path::new("/tmp/Thumbs.db"), &set));
        assert!(is_ignored_path(Path::new("/tmp/desktop.ini"), &set));

        assert!(!is_ignored_path(Path::new("/tmp/AWS_Invoice.pdf"), &set));
    }

    #[tokio::test]
    async fn test_burst_aggregator_groups_rapid_arrivals() {
        let (tx, rx) = mpsc::unbounded_channel();
        let batches: Arc<AsyncMutex<Vec<Vec<FileMetadata>>>> =
            Arc::new(AsyncMutex::new(Vec::new()));
        let batches_clone = Arc::clone(&batches);

        let handle = tokio::spawn(run_burst_aggregator(rx, move |batch| {
            let b = Arc::clone(&batches_clone);
            tokio::spawn(async move {
                b.lock().await.push(batch);
            });
        }));

        for i in 1..=3 {
            tx.send(FileMetadata {
                file_path: format!("/tmp/Downloads/file_{}.pdf", i),
                file_name: format!("file_{}.pdf", i),
                extension: Some("pdf".to_string()),
                size_bytes: 1024 * i,
                created_at: "2026-12-04T00:00:00Z".to_string(),
                source_folder: "Downloads".to_string(),
            })
            .unwrap();
            tokio::time::sleep(Duration::from_millis(120)).await;
        }

        // Wait past the 1200ms burst window
        tokio::time::sleep(Duration::from_millis(1500)).await;
        drop(tx);
        let _ = handle.await;

        let captured = batches.lock().await;
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].len(), 3);
    }

    #[tokio::test]
    async fn test_reconfigure_from_non_tokio_thread_detects_crdownload_rename() {
        let dir = tempfile::tempdir().unwrap();
        let watched = dir.path().join("Downloads");
        let archive = dir.path().join("Archive");
        std::fs::create_dir_all(&watched).unwrap();
        std::fs::create_dir_all(&archive).unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let recent = Arc::new(RecentlyMovedCache::new());

        // Start with empty config (onboarding state)
        let manager = WatcherManager::start(&FoldConfig::default(), recent, move |batch| {
            let _ = tx.send(batch);
        });

        // Reconfigure from a non-Tokio OS thread (mimics Tauri sync IPC command `save_config`)
        let updated_cfg = FoldConfig {
            watched_folders: vec![watched.to_string_lossy().into_owned()],
            archive_root: archive.to_string_lossy().into_owned(),
            ..FoldConfig::default()
        };
        let mgr_clone = Arc::clone(&manager);
        std::thread::spawn(move || {
            mgr_clone.reconfigure(&updated_cfg);
        })
        .join()
        .unwrap();

        assert_eq!(manager.watched_count(), 1);

        // Give OS watcher brief registration time, then simulate Chrome `.crdownload` -> `.pdf`
        tokio::time::sleep(Duration::from_millis(150)).await;
        let tmp_dl = watched.join("Unconfirmed 101.crdownload");
        let final_dl = watched.join("AWS_Invoice.pdf");
        std::fs::write(&tmp_dl, b"pdf-bytes-placeholder").unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        std::fs::rename(&tmp_dl, &final_dl).unwrap();

        let batch = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("timed out waiting for renamed file batch")
            .expect("channel closed");
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].file_name, "AWS_Invoice.pdf");
    }

    #[tokio::test]
    async fn test_waits_for_active_writer_and_partial_sibling_before_emitting() {
        let dir = tempfile::tempdir().unwrap();
        let watched = dir.path().join("Downloads");
        let archive = dir.path().join("Archive");
        std::fs::create_dir_all(&watched).unwrap();
        std::fs::create_dir_all(&archive).unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let recent = Arc::new(RecentlyMovedCache::new());
        let cfg = FoldConfig {
            watched_folders: vec![watched.to_string_lossy().into_owned()],
            archive_root: archive.to_string_lossy().into_owned(),
            ..FoldConfig::default()
        };
        let _manager = WatcherManager::start(&cfg, recent, move |batch| {
            let _ = tx.send(batch);
        });

        tokio::time::sleep(Duration::from_millis(150)).await;

        let movie_path = watched.join("big_movie.mkv");
        let part_path = watched.join("big_movie.mkv.part");
        std::fs::write(&part_path, b"partial-chunk").unwrap();

        // Simulate a downloader holding an open shared-write handle (`FILE_SHARE_READ | FILE_SHARE_WRITE`)
        #[cfg(windows)]
        let mut writer = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .share_mode(3)
                .open(&movie_path)
                .unwrap()
        };
        #[cfg(not(windows))]
        let mut writer = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .open(&movie_path)
            .unwrap();

        use std::io::Write;
        writer.write_all(b"chunk1").unwrap();
        writer.flush().unwrap();

        // While writer + .part sibling are active, Fold must NOT emit early
        let early = tokio::time::timeout(Duration::from_millis(1800), rx.recv()).await;
        assert!(early.is_err(), "Fold emitted before download finished!");

        // Finish writing, close handle, and remove `.part` sibling
        writer.write_all(b"chunk2-complete").unwrap();
        writer.flush().unwrap();
        drop(writer);
        std::fs::remove_file(&part_path).unwrap();

        let batch = tokio::time::timeout(Duration::from_secs(8), rx.recv())
            .await
            .expect("timed out waiting after download completed")
            .expect("channel closed");
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].file_name, "big_movie.mkv");
        assert_eq!(batch[0].size_bytes, b"chunk1chunk2-complete".len() as u64);
    }
}

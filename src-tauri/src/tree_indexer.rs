use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_DEPTH: usize = 3;
const MAX_DIRS: usize = 120;

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "__pycache__",
    "dist",
    "build",
    "$recycle.bin",
    "system volume information",
];

/// Metadata-only representation of a folder inside `archive_root`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DirEntryMeta {
    rel_path: String,
    depth: usize,
    modified_secs: u64,
}

/// Cached directory tree snapshot for LLM prompt injection and fuzzy folder search.
#[derive(Debug, Clone, Default)]
pub struct TreeSnapshot {
    pub archive_root: PathBuf,
    pub prompt_tree: String,
    pub flat_folders: Vec<String>,
}

/// Thread-safe in-memory cache of the archive directory hierarchy.
#[derive(Debug, Default)]
pub struct TreeCache {
    inner: RwLock<Option<TreeSnapshot>>,
}

impl TreeCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Invalidates the cached directory tree so the next lookup rescans `archive_root`.
    pub fn invalidate(&self) {
        if let Ok(mut guard) = self.inner.write() {
            *guard = None;
        }
    }

    /// Returns a cached snapshot if it matches `archive_root`, otherwise scans and caches it.
    pub fn get_or_refresh(&self, archive_root: &Path) -> TreeSnapshot {
        if let Ok(guard) = self.inner.read() {
            if let Some(snap) = guard.as_ref() {
                if snap.archive_root == archive_root {
                    return snap.clone();
                }
            }
        }

        let snap = build_tree_snapshot(archive_root);
        if let Ok(mut guard) = self.inner.write() {
            *guard = Some(snap.clone());
        }
        snap
    }

    /// Forces a fresh scan of `archive_root` and updates the cache.
    pub fn refresh(&self, archive_root: &Path) -> TreeSnapshot {
        let snap = build_tree_snapshot(archive_root);
        if let Ok(mut guard) = self.inner.write() {
            *guard = Some(snap.clone());
        }
        snap
    }
}

fn should_skip_dir(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    IGNORED_DIRS.contains(&lower.as_str())
}

fn modified_epoch_secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Scans `archive_root` for directories only (max depth 3, capped at 120 directories).
/// Never opens or reads any user files.
pub fn build_tree_snapshot(archive_root: &Path) -> TreeSnapshot {
    if archive_root.as_os_str().is_empty() || !archive_root.is_dir() {
        return TreeSnapshot {
            archive_root: archive_root.to_path_buf(),
            prompt_tree: String::new(),
            flat_folders: Vec::new(),
        };
    }

    let mut collected: Vec<DirEntryMeta> = Vec::new();
    collect_dirs_recursive(archive_root, archive_root, 1, &mut collected);

    // Prioritize depth-1 directories first, then most recently modified deeper folders up to MAX_DIRS.
    collected.sort_by(|a, b| {
        let a_top = a.depth == 1;
        let b_top = b.depth == 1;
        b_top
            .cmp(&a_top)
            .then_with(|| b.modified_secs.cmp(&a.modified_secs))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    collected.truncate(MAX_DIRS);

    // Re-sort alphabetically by relative path for clean hierarchical rendering and fuzzy listing.
    collected.sort_by(|a, b| a.rel_path.to_lowercase().cmp(&b.rel_path.to_lowercase()));

    let flat_folders: Vec<String> = collected.iter().map(|d| d.rel_path.clone()).collect();
    let prompt_tree = format_indented_tree(&flat_folders);

    TreeSnapshot {
        archive_root: archive_root.to_path_buf(),
        prompt_tree,
        flat_folders,
    }
}

fn collect_dirs_recursive(
    root: &Path,
    current: &Path,
    depth: usize,
    out: &mut Vec<DirEntryMeta>,
) {
    if depth > MAX_DEPTH {
        return;
    }

    let Ok(entries) = std::fs::read_dir(current) else {
        return;
    };

    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Strict directory-only and no-symlink-loop guarantee.
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if should_skip_dir(&name) {
            continue;
        }

        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_posix = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");

        let modified_secs = entry
            .metadata()
            .map(|m| modified_epoch_secs(&m))
            .unwrap_or_else(|_| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            });

        out.push(DirEntryMeta {
            rel_path: rel_posix,
            depth,
            modified_secs,
        });

        if depth < MAX_DEPTH {
            collect_dirs_recursive(root, &path, depth + 1, out);
        }
    }
}

#[derive(Default)]
struct TrieNode {
    children: BTreeMap<String, TrieNode>,
}

fn format_indented_tree(paths: &[String]) -> String {
    let mut root = TrieNode::default();
    for path in paths {
        let mut cursor = &mut root;
        for seg in path.split('/') {
            if !seg.is_empty() {
                cursor = cursor.children.entry(seg.to_string()).or_default();
            }
        }
    }

    let mut lines = Vec::new();
    render_trie(&root, 0, &mut lines);
    lines.join("\n")
}

fn render_trie(node: &TrieNode, indent: usize, lines: &mut Vec<String>) {
    for (name, child) in &node.children {
        lines.push(format!("{}{}/", "  ".repeat(indent), name));
        render_trie(child, indent + 1, lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_depth_limit_and_ignored_dirs() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        std::fs::create_dir_all(root.join("Finance/Invoices/2026/Q4")).unwrap();
        std::fs::create_dir_all(root.join("Work/Projects")).unwrap();
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        // Regular files must never appear in tree output.
        std::fs::write(root.join("Finance/secret.pdf"), b"").unwrap();

        let snap = build_tree_snapshot(root);
        assert!(snap.flat_folders.contains(&"Finance".to_string()));
        assert!(snap.flat_folders.contains(&"Finance/Invoices".to_string()));
        assert!(snap.flat_folders.contains(&"Finance/Invoices/2026".to_string()));
        // Depth 4 is excluded.
        assert!(!snap
            .flat_folders
            .contains(&"Finance/Invoices/2026/Q4".to_string()));
        // Hidden & build dirs are excluded.
        assert!(!snap.flat_folders.iter().any(|p| p.contains(".git")));
        assert!(!snap.flat_folders.iter().any(|p| p.contains("node_modules")));
        assert!(!snap.flat_folders.iter().any(|p| p.contains("target")));
        assert!(!snap.prompt_tree.contains("secret.pdf"));

        assert_eq!(
            snap.prompt_tree,
            "Finance/\n  Invoices/\n    2026/\nWork/\n  Projects/"
        );
    }

    #[test]
    fn test_caps_at_120_directories() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        for i in 0..145 {
            std::fs::create_dir_all(root.join(format!("Folder_{:03}", i))).unwrap();
        }
        let snap = build_tree_snapshot(root);
        assert_eq!(snap.flat_folders.len(), MAX_DIRS);
    }

    #[test]
    fn test_cache_invalidation_picks_up_new_folder() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Finance")).unwrap();

        let cache = TreeCache::new();
        let snap1 = cache.get_or_refresh(root);
        assert_eq!(snap1.flat_folders, vec!["Finance".to_string()]);

        std::fs::create_dir_all(root.join("Personal")).unwrap();
        // Still cached before invalidation.
        let snap_cached = cache.get_or_refresh(root);
        assert_eq!(snap_cached.flat_folders, vec!["Finance".to_string()]);

        cache.invalidate();
        let snap2 = cache.get_or_refresh(root);
        assert_eq!(
            snap2.flat_folders,
            vec!["Finance".to_string(), "Personal".to_string()]
        );
    }
}

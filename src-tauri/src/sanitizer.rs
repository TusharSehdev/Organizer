use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

/// Errors raised when validating or sanitizing untrusted destination paths and filenames.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SanitizeError {
    #[error("Path traversal segments ('..') are not allowed")]
    PathTraversal,
    #[error("Absolute or rooted destination paths are not allowed")]
    AbsolutePath,
    #[error("Archive root does not exist or could not be canonicalized: {0}")]
    InvalidArchiveRoot(String),
    #[error("Resolved destination escaped archive root")]
    EscapeAttempt,
    #[error("Filename is empty after sanitization")]
    EmptyFilename,
}

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_illegal_os_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'
        )
}

/// Returns true if the base stem (before the first `.`) matches a Windows reserved DOS device name.
pub fn is_windows_reserved_name(segment: &str) -> bool {
    let base = segment
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.']);
    if base.is_empty() {
        return false;
    }
    let upper = base.to_ascii_uppercase();
    WINDOWS_RESERVED_NAMES.contains(&upper.as_str())
}

/// Sanitizes a single path segment (folder name or stem).
/// Strips illegal OS characters, control characters, trailing dots/spaces, and neutralizes Windows reserved names.
pub fn sanitize_segment(raw: &str) -> Option<String> {
    let mut cleaned: String = raw.chars().filter(|&c| !is_illegal_os_char(c)).collect();
    cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_string();

    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return None;
    }

    if is_windows_reserved_name(&cleaned) {
        cleaned = format!("_{}", cleaned);
    }

    Some(cleaned)
}

/// Validates and sanitizes a relative destination directory path from untrusted LLM or UI input.
/// Rejects absolute paths, drive prefixes, UNC paths, and `..` traversal attempts.
pub fn sanitize_relative_dir(raw: &str) -> Result<PathBuf, SanitizeError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Ok(PathBuf::new());
    }

    // Reject Unix roots, UNC prefixes, and Windows drive prefixes (e.g. `C:foo`, `C:\foo`).
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(SanitizeError::AbsolutePath);
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(SanitizeError::AbsolutePath);
    }
    if Path::new(trimmed).is_absolute() {
        return Err(SanitizeError::AbsolutePath);
    }

    let mut rel = PathBuf::new();
    for raw_part in trimmed.split(['/', '\\']) {
        let part = raw_part.trim();
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains("..") && part.trim_matches('.') == "" {
            return Err(SanitizeError::PathTraversal);
        }
        // Also verify OS component interpretation does not sneak in RootDir/Prefix/ParentDir.
        for comp in Path::new(part).components() {
            match comp {
                Component::ParentDir => return Err(SanitizeError::PathTraversal),
                Component::RootDir | Component::Prefix(_) => return Err(SanitizeError::AbsolutePath),
                Component::CurDir => {}
                Component::Normal(_) => {}
            }
        }
        if let Some(clean_seg) = sanitize_segment(part) {
            rel.push(clean_seg);
        }
    }

    Ok(rel)
}

/// Sanitizes a proposed filename while preserving `original_ext` unless `allow_ext_override` is true.
pub fn sanitize_filename(
    raw: &str,
    original_ext: Option<&str>,
    allow_ext_override: bool,
) -> Result<String, SanitizeError> {
    // Never accept path traversal or nested paths inside a filename field.
    let trimmed = raw.trim();
    if trimmed.contains("..") {
        let candidate_no_dots = trimmed.replace("..", "");
        return sanitize_filename_inner(&candidate_no_dots, original_ext, allow_ext_override);
    }
    sanitize_filename_inner(trimmed, original_ext, allow_ext_override)
}

fn sanitize_filename_inner(
    raw: &str,
    original_ext: Option<&str>,
    allow_ext_override: bool,
) -> Result<String, SanitizeError> {
    // Strip illegal OS characters and control characters across the entire filename string.
    let stripped: String = raw
        .chars()
        .filter(|&c| !is_illegal_os_char(c))
        .collect::<String>()
        .trim()
        .trim_end_matches(['.', ' '])
        .to_string();

    let clean_orig_ext = original_ext
        .map(|e| {
            e.trim_start_matches('.')
                .chars()
                .filter(|&c| !is_illegal_os_char(c) && c != '.')
                .collect::<String>()
                .trim()
                .to_string()
        })
        .filter(|e| !e.is_empty());

    let (mut stem, chosen_ext) = if let Some((s, e)) = stripped.rsplit_once('.') {
        let s_clean = s.trim().trim_end_matches(['.', ' ']).to_string();
        let e_clean = e.trim().trim_end_matches(['.', ' ']).to_string();
        if s_clean.is_empty() && !e_clean.is_empty() && clean_orig_ext.is_none() {
            // e.g. dotfile-like rename when no original extension exists
            (stripped.clone(), None)
        } else if allow_ext_override && !e_clean.is_empty() {
            (s_clean, Some(e_clean))
        } else if let Some(orig) = &clean_orig_ext {
            // If LLM returned the same extension (case-insensitive), keep it; otherwise enforce original_ext.
            if e_clean.eq_ignore_ascii_case(orig) {
                (s_clean, Some(orig.clone()))
            } else if !e_clean.is_empty() {
                // Keep stem without mismatched LLM extension and reattach original extension.
                (s_clean, Some(orig.clone()))
            } else {
                (s_clean, Some(orig.clone()))
            }
        } else if !e_clean.is_empty() {
            (s_clean, Some(e_clean))
        } else {
            (s_clean, None)
        }
    } else {
        (stripped, clean_orig_ext)
    };

    stem = stem.trim().trim_end_matches(['.', ' ']).to_string();
    if stem.is_empty() {
        return Err(SanitizeError::EmptyFilename);
    }

    if is_windows_reserved_name(&stem) {
        stem = format!("_{}", stem);
    }

    let final_name = match chosen_ext {
        Some(ext) if !ext.is_empty() => format!("{}.{}", stem, ext),
        _ => stem,
    };

    if is_windows_reserved_name(&final_name) {
        Ok(format!("_{}", final_name))
    } else {
        Ok(final_name)
    }
}

/// Resolves collision by appending `_v2`, `_v3`, ... before the extension if the file already exists.
/// Uses metadata/symlink_metadata only (zero file reads).
pub fn resolve_collision(target_dir: &Path, filename: &str) -> String {
    let candidate = target_dir.join(filename);
    if std::fs::symlink_metadata(&candidate).is_err() {
        return filename.to_string();
    }

    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("file");
    let ext = path.extension().and_then(OsStr::to_str);

    for idx in 2..=9999 {
        let next_name = match ext {
            Some(e) if !e.is_empty() => format!("{}_v{}.{}", stem, idx, e),
            _ => format!("{}_v{}", stem, idx),
        };
        if std::fs::symlink_metadata(target_dir.join(&next_name)).is_err() {
            return next_name;
        }
    }

    let fallback_id = uuid::Uuid::new_v4().simple().to_string();
    match ext {
        Some(e) if !e.is_empty() => format!("{}_{}.{}", stem, &fallback_id[..8], e),
        _ => format!("{}_{}", stem, &fallback_id[..8]),
    }
}

/// Verifies `target_dir` inside `archive_root` cannot escape `canonical_root` (including via symlinks)
/// and returns `(canonical_archive_root, verified_target_dir, resolved_filename)`.
pub fn resolve_destination(
    archive_root: &Path,
    relative_dir: &str,
    proposed_filename: &str,
    original_ext: Option<&str>,
    allow_ext_override: bool,
) -> Result<(PathBuf, PathBuf, String), SanitizeError> {
    let canonical_root = std::fs::canonicalize(archive_root)
        .map_err(|e| SanitizeError::InvalidArchiveRoot(e.to_string()))?;

    let rel_dir = sanitize_relative_dir(relative_dir)?;

    let mut current = canonical_root.clone();
    for component in rel_dir.components() {
        if let Component::Normal(seg) = component {
            current.push(seg);
            if let Ok(meta) = std::fs::symlink_metadata(&current) {
                if meta.file_type().is_symlink() {
                    let target = std::fs::canonicalize(&current)
                        .map_err(|_| SanitizeError::EscapeAttempt)?;
                    if !target.starts_with(&canonical_root) {
                        return Err(SanitizeError::EscapeAttempt);
                    }
                }
                if let Ok(canon_existing) = std::fs::canonicalize(&current) {
                    if !canon_existing.starts_with(&canonical_root) {
                        return Err(SanitizeError::EscapeAttempt);
                    }
                }
            }
        }
    }

    if !current.starts_with(&canonical_root) {
        return Err(SanitizeError::EscapeAttempt);
    }

    let clean_filename = sanitize_filename(proposed_filename, original_ext, allow_ext_override)?;
    let resolved_filename = resolve_collision(&current, &clean_filename);

    Ok((canonical_root, current, resolved_filename))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_rejects_path_traversal_and_absolute_paths() {
        assert_eq!(
            sanitize_relative_dir("../../etc/passwd"),
            Err(SanitizeError::PathTraversal)
        );
        assert_eq!(
            sanitize_relative_dir("Finance/../../Secret"),
            Err(SanitizeError::PathTraversal)
        );
        assert_eq!(
            sanitize_relative_dir("/etc/passwd"),
            Err(SanitizeError::AbsolutePath)
        );
        assert_eq!(
            sanitize_relative_dir(r"C:\Windows\System32"),
            Err(SanitizeError::AbsolutePath)
        );
        assert_eq!(
            sanitize_relative_dir(r"\\server\share\dir"),
            Err(SanitizeError::AbsolutePath)
        );
    }

    #[test]
    fn test_sanitizes_windows_reserved_names_and_illegal_chars() {
        assert_eq!(
            sanitize_filename("CON.pdf", Some("pdf"), false).unwrap(),
            "_CON.pdf"
        );
        assert_eq!(
            sanitize_filename("nul.txt", Some("txt"), false).unwrap(),
            "_nul.txt"
        );
        assert_eq!(
            sanitize_filename("LPT9", Some("docx"), false).unwrap(),
            "_LPT9.docx"
        );
        assert_eq!(
            sanitize_filename("Invoice<>:\"/\\|?*\x01_2026.pdf", Some("pdf"), false).unwrap(),
            "Invoice_2026.pdf"
        );
        let dir = sanitize_relative_dir("Finance/CON/2026?*/Invoices..").unwrap();
        assert_eq!(
            dir,
            PathBuf::from("Finance")
                .join("_CON")
                .join("2026")
                .join("Invoices")
        );
    }

    #[test]
    fn test_preserves_original_extension_unless_overridden() {
        assert_eq!(
            sanitize_filename("2026_AWS_Bill", Some("pdf"), false).unwrap(),
            "2026_AWS_Bill.pdf"
        );
        assert_eq!(
            sanitize_filename("2026_AWS_Bill.exe", Some("pdf"), false).unwrap(),
            "2026_AWS_Bill.pdf"
        );
        assert_eq!(
            sanitize_filename("2026_AWS_Bill.txt", Some("pdf"), true).unwrap(),
            "2026_AWS_Bill.txt"
        );
    }

    #[test]
    fn test_collision_versioning_v2_v3() {
        let dir = tempdir().unwrap();
        let target = dir.path();

        // Create empty placeholder files via std::fs::write (test fixture only)
        std::fs::write(target.join("report.pdf"), b"").unwrap();
        assert_eq!(resolve_collision(target, "report.pdf"), "report_v2.pdf");

        std::fs::write(target.join("report_v2.pdf"), b"").unwrap();
        assert_eq!(resolve_collision(target, "report.pdf"), "report_v3.pdf");
    }

    #[test]
    fn test_resolve_destination_stays_inside_archive_root() {
        let dir = tempdir().unwrap();
        let archive = dir.path().join("Archive");
        std::fs::create_dir_all(&archive).unwrap();

        let (root, target_dir, filename) =
            resolve_destination(&archive, "Finance/Invoices/2026", "AWS.pdf", Some("pdf"), false)
                .unwrap();

        assert!(target_dir.starts_with(&root));
        assert_eq!(filename, "AWS.pdf");

        assert_eq!(
            resolve_destination(&archive, "../Outside", "AWS.pdf", Some("pdf"), false),
            Err(SanitizeError::PathTraversal)
        );
    }
}

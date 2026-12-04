use globset::Glob;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;
use url::Url;

/// Errors returned when loading, saving, or validating Fold configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Failed to determine application configuration directory")]
    NoConfigDir,
    #[error("I/O error accessing configuration file: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid JSON in configuration file: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Configuration validation failed: {0}")]
    Validation(String),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PopupPosition {
    #[default]
    BottomRight,
    TopRight,
}

/// Persistent user configuration for Fold.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FoldConfig {
    pub watched_folders: Vec<String>,
    pub archive_root: String,
    pub ignore_patterns: Vec<String>,
    pub ollama_url: String,
    pub ollama_model: String,
    pub ollama_enabled: bool,
    pub autostart: bool,
    pub shortcut: String,
    pub popup_position: PopupPosition,
}

impl Default for FoldConfig {
    fn default() -> Self {
        Self {
            watched_folders: Vec::new(),
            archive_root: String::new(),
            ignore_patterns: default_ignore_patterns(),
            ollama_url: "http://127.0.0.1:11434".to_string(),
            ollama_model: "qwen2.5:3b".to_string(),
            ollama_enabled: true,
            autostart: false,
            shortcut: default_shortcut(),
            popup_position: PopupPosition::BottomRight,
        }
    }
}

/// Default ignore globs to skip incomplete downloads, temporary office locks, and OS metadata.
pub fn default_ignore_patterns() -> Vec<String> {
    vec![
        "*.tmp".to_string(),
        "*.crdownload".to_string(),
        "*.part".to_string(),
        "*.download".to_string(),
        "*.opdownload".to_string(),
        "*.aria2".to_string(),
        "*.!qb".to_string(),
        "*.!ut".to_string(),
        "*.fdmdownload".to_string(),
        "*.partial".to_string(),
        "*.bc!".to_string(),
        "~$*".to_string(),
        ".*".to_string(),
        "desktop.ini".to_string(),
        "Thumbs.db".to_string(),
    ]
}

/// Default platform global shortcut to summon Fold.
pub fn default_shortcut() -> String {
    #[cfg(target_os = "macos")]
    {
        "CommandOrControl+Shift+O".to_string()
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Alt+Space".to_string()
    }
}

impl FoldConfig {
    /// Returns true when the initial setup (archive root and at least one watched folder) is incomplete.
    pub fn needs_onboarding(&self) -> bool {
        self.archive_root.trim().is_empty() || self.watched_folders.is_empty()
    }
}

/// Returns the default OS-appropriate path to Fold's own `config.json`.
pub fn default_config_path() -> Result<PathBuf, ConfigError> {
    let base = dirs::config_dir().ok_or(ConfigError::NoConfigDir)?;
    Ok(base.join("fold").join("config.json"))
}

/// Returns the default OS-appropriate path to Fold's SQLite undo database.
pub fn default_db_path() -> Result<PathBuf, ConfigError> {
    let base = dirs::data_local_dir()
        .or_else(dirs::config_dir)
        .ok_or(ConfigError::NoConfigDir)?;
    Ok(base.join("fold").join("fold_history.db"))
}

/// Returns true if an IPv4 address is loopback, private RFC 1918 LAN, or RFC 6598 Tailscale/CGNAT.
fn is_local_or_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_cgnat_tailscale = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
    ip.is_loopback() || ip.is_private() || is_cgnat_tailscale
}

/// Returns true if an IPv6 address is loopback (`::1`) or Unique Local (`fc00::/7`).
fn is_local_or_private_ipv6(ip: std::net::Ipv6Addr) -> bool {
    let is_ula = (ip.segments()[0] & 0xfe00) == 0xfc00;
    ip.is_loopback() || is_ula
}

/// Validates that `ollama_url` targets loopback, LAN, or private Tailscale IP ranges only,
/// blocking external internet hosts and cloud APIs.
pub fn validate_local_ollama_url(raw: &str) -> Result<Url, ConfigError> {
    let parsed = Url::parse(raw.trim()).map_err(|e| {
        ConfigError::Validation(format!("Invalid Ollama URL '{}': {}", raw, e))
    })?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(ConfigError::Validation(format!(
                "Unsupported Ollama URL scheme '{}'; only http/https to local/private hosts is permitted",
                other
            )));
        }
    }

    let allowed = match parsed.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(v4)) => is_local_or_private_ipv4(v4),
        Some(url::Host::Ipv6(v6)) => is_local_or_private_ipv6(v6),
        None => false,
    };

    if !allowed {
        let host = parsed.host_str().unwrap_or_default();
        return Err(ConfigError::Validation(format!(
            "External Ollama host '{}' is forbidden; Fold permits localhost, private LAN, or Tailscale (100.64.0.0/10) endpoints only",
            host
        )));
    }

    Ok(parsed)
}

/// Normalizes a filesystem path for equality comparison without touching file contents.
fn normalize_for_compare(path_str: &str) -> PathBuf {
    let p = PathBuf::from(path_str.trim());
    let resolved = std::fs::canonicalize(&p).unwrap_or(p);
    #[cfg(windows)]
    {
        PathBuf::from(resolved.to_string_lossy().to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        resolved
    }
}

/// Validates configuration invariants before saving or activating.
pub fn validate_config(cfg: &FoldConfig) -> Result<(), ConfigError> {
    validate_local_ollama_url(&cfg.ollama_url)?;

    if cfg.ollama_model.trim().is_empty() {
        return Err(ConfigError::Validation(
            "Ollama model name cannot be empty".to_string(),
        ));
    }

    for pattern in &cfg.ignore_patterns {
        let trimmed = pattern.trim();
        if trimmed.is_empty() {
            continue;
        }
        Glob::new(trimmed).map_err(|e| {
            ConfigError::Validation(format!("Invalid ignore glob '{}': {}", trimmed, e))
        })?;
    }

    let archive_trimmed = cfg.archive_root.trim();
    if !archive_trimmed.is_empty() {
        let archive_norm = normalize_for_compare(archive_trimmed);
        for watched in &cfg.watched_folders {
            let watched_trimmed = watched.trim();
            if watched_trimmed.is_empty() {
                continue;
            }
            let watched_norm = normalize_for_compare(watched_trimmed);
            if archive_norm == watched_norm {
                return Err(ConfigError::Validation(
                    "Archive Root cannot be identical to a Watched Folder".to_string(),
                ));
            }
        }
    }

    Ok(())
}

/// Loads Fold's own `config.json` (never user files), returning defaults if absent.
pub fn load_config_from(path: &Path) -> Result<FoldConfig, ConfigError> {
    if !path.exists() {
        return Ok(FoldConfig::default());
    }
    // Fold's own application settings JSON only — never called on user files.
    let raw = std::fs::read_to_string(path)?;
    let mut cfg: FoldConfig = serde_json::from_str(&raw)?;
    if cfg.ignore_patterns.is_empty() {
        cfg.ignore_patterns = default_ignore_patterns();
    }
    if cfg.shortcut.trim().is_empty() {
        cfg.shortcut = default_shortcut();
    }
    Ok(cfg)
}

/// Validates and persists Fold's `config.json` atomically via temp file + rename in the config dir.
pub fn save_config_to(path: &Path, cfg: &FoldConfig) -> Result<(), ConfigError> {
    validate_config(cfg)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)?;
    let tmp_path = path.with_extension("json.tmp");
    std::fs::write(&tmp_path, json)?;
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_default_config_roundtrip() {
        let dir = tempdir().expect("tempdir");
        let cfg_path = dir.path().join("fold").join("config.json");

        let loaded_missing = load_config_from(&cfg_path).expect("load default");
        assert!(loaded_missing.needs_onboarding());
        assert_eq!(loaded_missing.ollama_url, "http://127.0.0.1:11434");
        assert_eq!(loaded_missing.ollama_model, "qwen2.5:3b");

        let mut cfg = loaded_missing;
        let watched = dir.path().join("Downloads");
        let archive = dir.path().join("Archive");
        std::fs::create_dir_all(&watched).unwrap();
        std::fs::create_dir_all(&archive).unwrap();

        cfg.watched_folders = vec![watched.to_string_lossy().into_owned()];
        cfg.archive_root = archive.to_string_lossy().into_owned();

        save_config_to(&cfg_path, &cfg).expect("save config");
        let reloaded = load_config_from(&cfg_path).expect("reload config");
        assert_eq!(reloaded, cfg);
        assert!(!reloaded.needs_onboarding());
    }

    #[test]
    fn test_local_ollama_url_validation_blocks_public_hosts() {
        assert!(validate_local_ollama_url("http://127.0.0.1:11434").is_ok());
        assert!(validate_local_ollama_url("http://localhost:11434").is_ok());
        assert!(validate_local_ollama_url("http://[::1]:11434").is_ok());
        assert!(validate_local_ollama_url("http://100.64.0.10:11434/").is_ok());
        assert!(validate_local_ollama_url("http://192.168.1.25:11434").is_ok());

        assert!(validate_local_ollama_url("https://api.openai.com/v1").is_err());
        assert!(validate_local_ollama_url("http://8.8.8.8:11434").is_err());
        assert!(validate_local_ollama_url("ftp://localhost:11434").is_err());
    }

    #[test]
    fn test_rejects_archive_equal_to_watched() {
        let dir = tempdir().unwrap();
        let folder = dir.path().join("Shared");
        std::fs::create_dir_all(&folder).unwrap();
        let path_str = folder.to_string_lossy().into_owned();

        let cfg = FoldConfig {
            watched_folders: vec![path_str.clone()],
            archive_root: path_str,
            ..FoldConfig::default()
        };
        assert!(validate_config(&cfg).is_err());
    }
}

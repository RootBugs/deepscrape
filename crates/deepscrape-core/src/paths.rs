use std::path::PathBuf;

/// Centralized path resolution for deepscrape.
/// Replaces all hardcoded HOME/USERPROFILE patterns with platform-aware paths.

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DEEPSCRAPE_CONFIG_DIR") {
        return PathBuf::from(dir);
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Application Support").join("deepscrape");
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join("deepscrape");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("deepscrape");
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("deepscrape");
        }
    }

    fallback_home_dir().join(".deepscrape")
}

pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DEEPSCRAPE_DATA_DIR") {
        return PathBuf::from(dir);
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Application Support").join("deepscrape");
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("deepscrape");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".local").join("share").join("deepscrape");
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("deepscrape");
        }
    }

    fallback_home_dir().join(".deepscrape")
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

pub fn adapters_dir() -> PathBuf {
    data_dir().join("adapters")
}

pub fn external_clis_file() -> PathBuf {
    config_dir().join("external-clis.yaml")
}

pub fn legacy_config_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))?;
    let legacy = PathBuf::from(home).join(".deepscrape");
    if legacy.exists() {
        Some(legacy)
    } else {
        None
    }
}

pub fn migrate_legacy_if_needed() -> bool {
    let Some(legacy) = legacy_config_dir() else {
        return false;
    };

    let new_dir = config_dir();
    if new_dir.exists() {
        return false;
    }

    if let Err(e) = std::fs::create_dir_all(&new_dir) {
        tracing::warn!(error = %e, "Failed to create new config dir");
        return false;
    }

    if let Err(e) = copy_dir_recursive(&legacy, &new_dir) {
        tracing::warn!(error = %e, "Failed to migrate legacy config");
        return false;
    }

    let _ = std::fs::remove_dir_all(&legacy);

    tracing::info!(from = ?legacy, to = ?new_dir, "Migrated config");
    true
}

fn fallback_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if !dst_path.exists() {
            std::fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_dir_is_not_empty() {
        let dir = config_dir();
        assert!(!dir.as_os_str().is_empty());
    }

    #[test]
    fn test_data_dir_is_not_empty() {
        let dir = data_dir();
        assert!(!dir.as_os_str().is_empty());
    }

    #[test]
    fn test_config_file_has_json_extension() {
        let file = config_file();
        assert_eq!(file.extension().unwrap(), "json");
    }

    #[test]
    fn test_adapters_dir_ends_with_adapters() {
        let dir = adapters_dir();
        assert_eq!(dir.file_name().unwrap(), "adapters");
    }
}

use std::path::PathBuf;

/// Where Kumo keeps its session, chat cache, settings and downloaded images.
/// `KUMO_DATA_DIR` overrides it (tests, a second account).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("KUMO_DATA_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Kumo")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("Kumo")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("kumo")
    }
}

pub fn image_cache_dir() -> PathBuf {
    data_dir().join("cache").join("images")
}

use std::path::PathBuf;

/// Where Kumo keeps its session, chat cache, settings and downloaded images.
/// `KUMO_DATA_DIR` overrides it (tests, a second account).
pub fn data_dir() -> PathBuf {
    // Shared with `kumo-cli desktop`, which finds the running app's `instance` file there.
    kumo_core::desktop::control::data_dir()
}

pub fn image_cache_dir() -> PathBuf {
    data_dir().join("cache").join("images")
}

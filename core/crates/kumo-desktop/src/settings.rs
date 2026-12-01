use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_json::{Value, json};

const KEEP_KUMOSPACE_OPEN: &str = "keep_kumospace_open";
const SETUP_GUIDE_DONE: &str = "setup_guide_done";
const SETTINGS_WINDOW_SIZE: &str = "settings_window_size";

pub fn path() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_default()
        .join(".config")
        .join("kumowatch")
        .join("better-kumo.json")
}

fn read(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

pub fn keep_kumospace_open(path: &Path) -> bool {
    read(path)
        .get(KEEP_KUMOSPACE_OPEN)
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

pub fn set_keep_kumospace_open(path: &Path, keep: bool) -> anyhow::Result<()> {
    set(path, KEEP_KUMOSPACE_OPEN, Value::Bool(keep))
}

pub fn set_setup_guide_done(path: &Path) -> anyhow::Result<()> {
    set(path, SETUP_GUIDE_DONE, Value::Bool(true))
}

/// The Settings window as it was closed: inner size in logical pixels, outer corner in the
/// desktop coordinates of `windows::per_physical`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowFrame {
    pub width: f64,
    pub height: f64,
    /// Absent in older settings files.
    pub position: Option<(f64, f64)>,
}

pub fn settings_window(path: &Path) -> Option<WindowFrame> {
    let frame = read(path);
    let frame = frame.get(SETTINGS_WINDOW_SIZE)?;
    let width = frame.get("width")?.as_f64()?;
    let height = frame.get("height")?.as_f64()?;
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return None;
    }
    let position = frame
        .get("x")
        .and_then(Value::as_f64)
        .zip(frame.get("y").and_then(Value::as_f64))
        .filter(|(x, y)| x.is_finite() && y.is_finite());
    Some(WindowFrame {
        width,
        height,
        position,
    })
}

pub fn set_settings_window(path: &Path, frame: WindowFrame) -> anyhow::Result<()> {
    let mut value = json!({ "width": frame.width.round(), "height": frame.height.round() });
    if let Some((x, y)) = frame.position {
        value["x"] = json!(x.round());
        value["y"] = json!(y.round());
    }
    set(path, SETTINGS_WINDOW_SIZE, value)
}

/// Whether the Setup guide opens by itself. The first run writes `false`, so the relay.toml that
/// run creates is not mistaken for a computer set up before the guide existed, which is marked done.
pub fn guide_at_start(path: &Path, relay_configured: bool) -> anyhow::Result<bool> {
    match read(path).get(SETUP_GUIDE_DONE).and_then(Value::as_bool) {
        Some(done) => Ok(!done),
        None if relay_configured => set(path, SETUP_GUIDE_DONE, Value::Bool(true)).map(|()| false),
        None => set(path, SETUP_GUIDE_DONE, Value::Bool(false)).map(|()| true),
    }
}

/// Settings and the guide write this file from different threads; each write reads the whole file and
/// renames the same temporary file over it.
static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn set(path: &Path, key: &str, value: Value) -> anyhow::Result<()> {
    let _write = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    // A file that can't be read or parsed is left alone rather than replaced by this one key.
    let mut settings = match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .ok()
            .filter(Value::is_object)
            .with_context(|| format!("{} is not a JSON object", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    settings[key] = value;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, serde_json::to_string_pretty(&settings)?)?;
    std::fs::rename(&temp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "better-kumo-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("better-kumo.json")
    }

    #[test]
    fn keeps_kumospace_open_by_default() {
        assert!(keep_kumospace_open(&temp_path("default")));
    }

    #[test]
    fn remembers_the_choice() {
        let path = temp_path("choice");
        set_keep_kumospace_open(&path, false).unwrap();
        assert!(!keep_kumospace_open(&path));
        set_keep_kumospace_open(&path, true).unwrap();
        assert!(keep_kumospace_open(&path));
    }

    #[test]
    fn the_guide_opens_by_itself_until_it_is_done() {
        let path = temp_path("guide-new");
        assert!(guide_at_start(&path, false).unwrap(), "a new computer");
        assert!(
            guide_at_start(&path, true).unwrap(),
            "interrupted after its own first run wrote relay.toml"
        );
        set_setup_guide_done(&path).unwrap();
        assert!(!guide_at_start(&path, true).unwrap());
    }

    #[test]
    fn a_computer_set_up_before_the_guide_never_sees_it_unasked() {
        let older = temp_path("guide-older");
        assert!(!guide_at_start(&older, true).unwrap());
        assert!(
            !guide_at_start(&older, false).unwrap(),
            "remembered, even if relay.toml goes away"
        );
    }

    #[test]
    fn remembers_the_settings_window() {
        let path = temp_path("window");
        assert_eq!(settings_window(&path), None);
        let frame = |position| WindowFrame {
            width: 1000.0,
            height: 720.0,
            position,
        };
        set_settings_window(
            &path,
            WindowFrame {
                width: 1000.4,
                ..frame(Some((-1200.4, 30.0)))
            },
        )
        .unwrap();
        assert_eq!(settings_window(&path), Some(frame(Some((-1200.0, 30.0)))));
        set_settings_window(&path, frame(None)).unwrap();
        assert_eq!(settings_window(&path), Some(frame(None)));
        std::fs::write(
            &path,
            r#"{"settings_window_size": {"width": -1, "height": 5}}"#,
        )
        .unwrap();
        assert_eq!(settings_window(&path), None);
    }

    #[test]
    fn never_replaces_a_file_it_cannot_parse() {
        let path = temp_path("broken");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ \"keep_kumospace_open\": false,").unwrap();
        assert!(
            set_settings_window(
                &path,
                WindowFrame {
                    width: 900.0,
                    height: 700.0,
                    position: None
                }
            )
            .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{ \"keep_kumospace_open\": false,"
        );
    }

    #[test]
    fn keeps_other_keys() {
        let path = temp_path("other");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"other": 1}"#).unwrap();
        set_keep_kumospace_open(&path, false).unwrap();
        assert_eq!(read(&path)["other"], json!(1));
        assert!(!path.with_extension("json.tmp").exists());
    }
}

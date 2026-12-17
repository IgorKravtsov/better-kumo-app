//! `position.log` in the data folder: what each connection to the office did to your spot.
//! Floor ids and coordinates only; at [`MAX`] the previous file becomes `position.old.log`.

#[cfg(not(target_arch = "wasm32"))]
const MAX: u64 = 1 << 20;

#[cfg(not(target_arch = "wasm32"))]
pub fn log(line: impl std::fmt::Display) {
    use std::io::Write;
    let dir = crate::paths::data_dir();
    let path = dir.join("position.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX) {
        let _ = std::fs::rename(&path, dir.join("position.old.log"));
    }
    let now = jiff::Zoned::now().strftime("%Y-%m-%d %H:%M:%S%.3f %:z");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{now} {line}");
    }
}

/// The browser has no data folder: the console.
#[cfg(target_arch = "wasm32")]
pub fn log(line: impl std::fmt::Display) {
    web_sys::console::log_1(&format!("position: {line}").into());
}

pub fn spot(s: Option<(f64, f64)>) -> String {
    s.map_or("-".into(), |(x, y)| format!("({x:.0}, {y:.0})"))
}

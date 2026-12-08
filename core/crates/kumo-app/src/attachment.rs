//! A chat attachment's menu (a right click on a picture, video or file in a message): copy it
//! to the clipboard, or download it to the Downloads folder.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    /// The authorized link.
    pub url: String,
    /// The file's name as sent (may be empty).
    pub name: String,
    /// Its MIME type as sent (may be empty).
    pub mime: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Copy,
    Download,
}

#[derive(Debug, Clone)]
pub enum Done {
    CopiedPicture,
    CopiedFile,
    Saved(PathBuf),
}

/// The longest name kept, in bytes: most file systems allow 255, and ` (n)` may be added.
const MAX_NAME: usize = 200;

/// Safe as a file name in any folder, on any system.
pub fn file_name(file: &File) -> String {
    let name: String = file
        .name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() || hides_text(c) => '_',
            c => c,
        })
        .collect();
    // Windows drops a trailing dot or space, so the name written would not be the one checked.
    let name = name
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' '])
        .trim();
    let name = if name.is_empty() {
        fallback_name(&file.mime)
    } else {
        name.to_string()
    };
    let stem = name.split('.').next().unwrap_or_default();
    let name = if reserved_on_windows(stem) {
        format!("_{name}")
    } else {
        name
    };
    shorten(&name)
}

/// Characters that reorder or hide text: `invoice\u{202E}fdp.exe` would show as `invoiceexe.pdf`.
fn hides_text(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

fn reserved_on_windows(stem: &str) -> bool {
    let stem = stem.trim_end().to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|n| {
            let mut c = n.chars();
            matches!(
                (c.next(), c.next()),
                (Some('0'..='9' | '¹' | '²' | '³'), None)
            )
        })
    })
}

fn fallback_name(mime: &str) -> String {
    let ext = match mime.rsplit('/').next().unwrap_or("") {
        "jpeg" => "jpg",
        "svg+xml" => "svg",
        "quicktime" => "mov",
        e if !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()) => e,
        _ => "",
    };
    if ext.is_empty() {
        "Attachment".to_string()
    } else {
        format!("Attachment.{ext}")
    }
}

/// Cut to [`MAX_NAME`] bytes, keeping a short extension.
fn shorten(name: &str) -> String {
    if name.len() <= MAX_NAME {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    let mut end = MAX_NAME - ext.len();
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let stem = stem[..end].trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return fallback_name("");
    }
    format!("{stem}{ext}")
}

/// The file name a link ends in (`…/giphy.gif?cid=…` → `giphy.gif`).
pub fn name_in_link(link: &str) -> String {
    let Ok(url) = url::Url::parse(link) else {
        return String::new();
    };
    let last = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .unwrap_or_default();
    percent_decoded(last)
}

fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(Some(h)), Some(Some(l))) =
                (b.get(i + 1).map(|&c| hex(c)), b.get(i + 2).map(|&c| hex(c)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Writes `bytes` to a new file, `name` or `name (2)`…: never over another file, even one
/// written at the same moment.
fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    for n in 1..1000 {
        let path = if n == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{stem} ({n}){ext}"))
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes) {
                    let _ = std::fs::remove_file(&path);
                    return Err(e.to_string());
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("too many files of that name".into())
}

/// The Downloads folder (the home folder if there is none).
fn downloads_dir() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

/// Blocking.
pub fn save(bytes: &[u8], name: &str) -> Result<PathBuf, String> {
    let path = write_new(&downloads_dir(), name, bytes)?;
    mark_downloaded(&path);
    Ok(path)
}

/// Marks the file as downloaded (macOS quarantine, Windows Mark of the Web), so the system
/// asks before opening it, as for a browser's download.
fn mark_downloaded(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _ = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "com.apple.quarantine", &format!("0083;{now:x};Kumo;")])
            .arg(path)
            .status();
    }
    #[cfg(windows)]
    {
        let mut zone = path.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        let _ = std::fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = path;
}

/// Puts the attachment on the clipboard: a still picture as a picture, anything else as the
/// file. Blocking.
#[cfg(not(target_arch = "wasm32"))]
pub fn copy(bytes: &[u8], name: &str) -> Result<Done, String> {
    let gif = bytes.starts_with(b"GIF8");
    if !gif && let Ok(img) = image::load_from_memory(bytes) {
        let rgba = img.into_rgba8();
        let (width, height) = (rgba.width() as usize, rgba.height() as usize);
        with_clipboard(|c| {
            c.set_image(arboard::ImageData {
                width,
                height,
                bytes: rgba.into_raw().into(),
            })
        })?;
        return Ok(Done::CopiedPicture);
    }
    let copied = crate::paths::data_dir().join("cache").join("copied");
    // Older copies go, once a minute old: a paste may still be reading the last one.
    if let Ok(entries) = std::fs::read_dir(&copied) {
        for e in entries.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > 60);
            if old {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    // Its own folder, so the pasted file keeps its own name.
    let dir = copied.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = write_new(&dir, name, bytes)?;
    mark_downloaded(&path);
    with_clipboard(|c| c.set().file_list(&[path]))?;
    Ok(Done::CopiedFile)
}

/// On Linux the copy lives only as long as a `Clipboard` does, so one is kept for the whole
/// run (and is not handed to a clipboard manager when Kumo quits).
#[cfg(not(target_arch = "wasm32"))]
fn with_clipboard(
    set: impl FnOnce(&mut arboard::Clipboard) -> Result<(), arboard::Error>,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        static KEPT: std::sync::Mutex<Option<arboard::Clipboard>> = std::sync::Mutex::new(None);
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if kept.is_none() {
            *kept = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
        }
        set(kept.as_mut().expect("kept")).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
        set(&mut clipboard).map_err(|e| e.to_string())
    }
}

/// Shows the file in Finder / Explorer / the file manager.
#[cfg(not(target_arch = "wasm32"))]
pub fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    let shown = std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn()
        .is_ok();
    // Explorer misreads `/select,` when the whole argument is quoted, as `arg` would.
    #[cfg(windows)]
    let shown = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .is_ok()
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let shown = false;
    if !shown && let Some(dir) = path.parent() {
        let _ = open::that_detached(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, mime: &str) -> File {
        File {
            url: String::new(),
            name: name.into(),
            mime: mime.into(),
        }
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(file_name(&file("photo.png", "image/png")), "photo.png");
        assert_eq!(file_name(&file("../a/b.txt", "")), "_a_b.txt");
        assert_eq!(file_name(&file("", "image/jpeg")), "Attachment.jpg");
        assert_eq!(file_name(&file("  ", "")), "Attachment");
        assert_eq!(file_name(&file("notes. ", "")), "notes");
        assert_eq!(file_name(&file("con.txt", "")), "_con.txt");
        assert_eq!(file_name(&file("COM1", "")), "_COM1");
        assert_eq!(file_name(&file("console.txt", "")), "console.txt");
        assert_eq!(file_name(&file("conout$.log", "")), "_conout$.log");
        assert_eq!(file_name(&file("LPT\u{b9}", "")), "_LPT\u{b9}");
        assert_eq!(file_name(&file("COM10", "")), "COM10");
        let dotted = file_name(&file(
            &format!("{}. {}", "a".repeat(199), "b".repeat(40)),
            "",
        ));
        assert_eq!(dotted, "a".repeat(199));
        assert_eq!(
            file_name(&file("invoice\u{202E}fdp.exe", "")),
            "invoice_fdp.exe"
        );
        let long = file_name(&file(&format!("{}.pdf", "é".repeat(300)), ""));
        assert!(long.len() <= MAX_NAME && long.ends_with(".pdf"), "{long}");
    }

    #[test]
    fn names_from_links() {
        assert_eq!(
            name_in_link("https://media.giphy.com/media/x/giphy.gif?cid=1&rid=giphy.gif"),
            "giphy.gif"
        );
        assert_eq!(
            name_in_link("https://a.b/c/My%20cat%28s%29.png"),
            "My cat(s).png"
        );
        assert_eq!(name_in_link("not a link"), "");
    }

    #[test]
    fn taken_names_get_a_number() {
        let dir = std::env::temp_dir().join(format!("kumo-attach-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(write_new(&dir, "a.png", b"1").unwrap(), dir.join("a.png"));
        assert_eq!(
            write_new(&dir, "a.png", b"2").unwrap(),
            dir.join("a (2).png")
        );
        assert_eq!(write_new(&dir, "b", b"3").unwrap(), dir.join("b"));
        assert_eq!(std::fs::read(dir.join("a.png")).unwrap(), b"1");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Uses the real clipboard: `cargo test -p kumo-app clipboard -- --ignored`.
    #[test]
    #[ignore]
    fn copies_to_the_clipboard() {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(3, 2))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(matches!(copy(&png, "a.png"), Ok(Done::CopiedPicture)));
        let img = arboard::Clipboard::new().unwrap().get_image().unwrap();
        assert_eq!((img.width, img.height), (3, 2));
        assert!(matches!(
            copy(b"PK\x03\x04zip", "plan.zip"),
            Ok(Done::CopiedFile)
        ));
        let files = arboard::Clipboard::new()
            .unwrap()
            .get()
            .file_list()
            .unwrap();
        assert!(files[0].ends_with("plan.zip"), "{files:?}");
        assert_eq!(std::fs::read(&files[0]).unwrap(), b"PK\x03\x04zip");
    }
}

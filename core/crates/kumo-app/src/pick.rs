//! "Choose a photo" with the system's own file dialog, through the tools every desktop has
//! (AppleScript, zenity/kdialog, PowerShell), so Kumo needs no GUI toolkit for one dialog.
//! Dropping an image on the window works too.

use std::path::PathBuf;
use std::process::Command;

/// What the dialog offers.
#[derive(Clone, Copy)]
enum Kind {
    Image,
    Csv,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Audio,
}

/// Blocks until the user picks an image or cancels; run it off the UI thread.
pub fn image() -> Result<Option<PathBuf>, String> {
    pick(Kind::Image)
}

/// Blocks until the user picks a `.csv` file or cancels (invites from a CSV list).
pub fn csv() -> Result<Option<PathBuf>, String> {
    pick(Kind::Csv)
}

/// Blocks until the user picks a sound file or cancels (Settings → Sounds).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn audio() -> Result<Option<PathBuf>, String> {
    pick(Kind::Audio)
}

fn pick(kind: Kind) -> Result<Option<PathBuf>, String> {
    let out = command(kind).output().map_err(|e| match kind {
        Kind::Image => {
            format!("No file dialog is available ({e}). Drop the photo on the window instead.")
        }
        Kind::Csv | Kind::Audio => format!("No file dialog is available ({e})."),
    })?;
    if !out.status.success() {
        // Cancelled (osascript exits 1, zenity 1, kdialog 1).
        return Ok(None);
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok((!path.is_empty()).then(|| PathBuf::from(path)))
}

#[cfg(target_os = "macos")]
fn command(kind: Kind) -> Command {
    let mut c = Command::new("osascript");
    c.args([
        "-e",
        match kind {
            Kind::Image => {
                r#"POSIX path of (choose file with prompt "Choose a photo" of type {"public.image"})"#
            }
            Kind::Csv => {
                r#"POSIX path of (choose file with prompt "Choose a .csv file" of type {"public.comma-separated-values-text", "csv"})"#
            }
            Kind::Audio => {
                r#"POSIX path of (choose file with prompt "Choose a sound" of type {"public.audio"})"#
            }
        },
    ]);
    c
}

#[cfg(target_os = "windows")]
fn command(kind: Kind) -> Command {
    let filter = match kind {
        Kind::Image => "Images|*.png;*.jpg;*.jpeg;*.webp;*.gif",
        Kind::Csv => "CSV files|*.csv",
        Kind::Audio => "Sounds|*.mp3;*.wav;*.ogg;*.flac",
    };
    let mut c = Command::new("powershell");
    c.args([
        "-NoProfile",
        "-STA",
        "-Command",
        &format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Filter = '{filter}'; \
             if ($d.ShowDialog() -eq 'OK') {{ $d.FileName }} else {{ exit 1 }}"
        ),
    ]);
    c
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn command(kind: Kind) -> Command {
    let zenity = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("zenity").is_file()));
    let (title, filter, mime) = match kind {
        Kind::Image => (
            "--title=Choose a photo",
            "--file-filter=Images | *.png *.jpg *.jpeg *.webp *.gif",
            "image/png image/jpeg image/webp image/gif",
        ),
        Kind::Csv => (
            "--title=Choose a .csv file",
            "--file-filter=CSV files | *.csv",
            "text/csv",
        ),
        Kind::Audio => (
            "--title=Choose a sound",
            "--file-filter=Sounds | *.mp3 *.wav *.ogg *.flac",
            "audio/mpeg audio/wav audio/ogg audio/flac",
        ),
    };
    if zenity {
        let mut c = Command::new("zenity");
        c.args(["--file-selection", title, filter]);
        c
    } else {
        let mut c = Command::new("kdialog");
        c.args(["--getopenfilename", ".", mime]);
        c
    }
}

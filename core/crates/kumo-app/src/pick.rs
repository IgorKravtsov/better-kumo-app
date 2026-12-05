//! The system's own "open file" dialog. On macOS it is AppKit's `NSOpenPanel`, opened at once
//! on the main thread (see [`crate::macos::open_panel`]); elsewhere it comes from the tools
//! every desktop has (zenity/kdialog, PowerShell), so Kumo needs no GUI toolkit for it.
//! Dropping files on the window works too.
//!
//! Call these from `update`: the macOS panel must be opened on the main thread.

use std::path::PathBuf;
#[cfg(not(target_os = "macos"))]
use std::process::Command;

use iced::Task;

/// What the dialog offers.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Image,
    Csv,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Audio,
    /// Any files, several at once (chat attachments).
    Files,
}

impl Kind {
    /// The Uniform Type Identifiers it allows (macOS); empty: anything.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn types(self) -> &'static [&'static str] {
        match self {
            Kind::Image => &["public.image"],
            Kind::Csv => &["public.comma-separated-values-text", "csv"],
            Kind::Audio => &["public.audio"],
            Kind::Files => &[],
        }
    }
}

/// An image, or `None` if the user cancels.
pub fn image() -> Task<Result<Option<PathBuf>, String>> {
    one(Kind::Image)
}

/// A `.csv` file (invites from a CSV list), or `None`.
pub fn csv() -> Task<Result<Option<PathBuf>, String>> {
    one(Kind::Csv)
}

/// A sound file (Settings → Sounds), or `None`.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn audio() -> Task<Result<Option<PathBuf>, String>> {
    one(Kind::Audio)
}

/// Files to attach to a chat message: photos, videos, anything; none if the user cancels.
pub fn files() -> Task<Result<Vec<PathBuf>, String>> {
    pick(Kind::Files)
}

fn one(kind: Kind) -> Task<Result<Option<PathBuf>, String>> {
    pick(kind).map(|r| r.map(|paths| paths.into_iter().next()))
}

#[cfg(target_os = "macos")]
fn pick(kind: Kind) -> Task<Result<Vec<PathBuf>, String>> {
    let chosen = crate::macos::open_panel(kind.types(), kind == Kind::Files);
    Task::perform(async move { Ok(chosen.await.unwrap_or_default()) }, |r| r)
}

#[cfg(not(target_os = "macos"))]
fn pick(kind: Kind) -> Task<Result<Vec<PathBuf>, String>> {
    Task::perform(
        async move { crate::os::blocking(move || run(kind)).await.and_then(|r| r) },
        |r| r,
    )
}

/// Blocks until the user picks or cancels; off the UI thread.
#[cfg(not(target_os = "macos"))]
fn run(kind: Kind) -> Result<Vec<PathBuf>, String> {
    let out = command(kind).output().map_err(|e| match kind {
        Kind::Image => {
            format!("No file dialog is available ({e}). Drop the photo on the window instead.")
        }
        Kind::Files => {
            format!("No file dialog is available ({e}). Drop the files on the window instead.")
        }
        Kind::Csv | Kind::Audio => format!("No file dialog is available ({e})."),
    })?;
    if !out.status.success() {
        // Cancelled (zenity and kdialog exit 1, the PowerShell script too).
        return Ok(Vec::new());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect())
}

#[cfg(target_os = "windows")]
fn command(kind: Kind) -> Command {
    let filter = match kind {
        Kind::Image => "Images|*.png;*.jpg;*.jpeg;*.webp;*.gif",
        Kind::Csv => "CSV files|*.csv",
        Kind::Audio => "Sounds|*.mp3;*.wav;*.ogg;*.flac",
        Kind::Files => "All files|*.*",
    };
    let multiple = if kind == Kind::Files {
        "$true"
    } else {
        "$false"
    };
    let mut c = Command::new("powershell");
    c.args([
        "-NoProfile",
        "-STA",
        "-Command",
        &format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Filter = '{filter}'; $d.Multiselect = {multiple}; \
             if ($d.ShowDialog() -eq 'OK') {{ $d.FileNames }} else {{ exit 1 }}"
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
        Kind::Files => ("--title=Attach files", "--file-filter=All files | *", ""),
    };
    let multiple = kind == Kind::Files;
    if zenity {
        let mut c = Command::new("zenity");
        c.args(["--file-selection", title, filter]);
        if multiple {
            c.args(["--multiple", "--separator=\n"]);
        }
        c
    } else {
        let mut c = Command::new("kdialog");
        c.args(["--getopenfilename", ".", mime]);
        if multiple {
            c.args(["--multiple", "--separate-output"]);
        }
        c
    }
}

//! "Choose a photo" with the system's own file dialog, through the tools every desktop has
//! (AppleScript, zenity/kdialog, PowerShell), so Kumo needs no GUI toolkit for one dialog.
//! Dropping an image on the window works too.

use std::path::PathBuf;
use std::process::Command;

/// Blocks until the user picks an image or cancels; run it off the UI thread.
pub fn image() -> Result<Option<PathBuf>, String> {
    let out = command().output().map_err(|e| {
        format!("No file dialog is available ({e}). Drop the photo on the window instead.")
    })?;
    if !out.status.success() {
        // Cancelled (osascript exits 1, zenity 1, kdialog 1).
        return Ok(None);
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok((!path.is_empty()).then(|| PathBuf::from(path)))
}

#[cfg(target_os = "macos")]
fn command() -> Command {
    let mut c = Command::new("osascript");
    c.args([
        "-e",
        r#"POSIX path of (choose file with prompt "Choose a photo" of type {"public.image"})"#,
    ]);
    c
}

#[cfg(target_os = "windows")]
fn command() -> Command {
    let mut c = Command::new("powershell");
    c.args([
        "-NoProfile",
        "-STA",
        "-Command",
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.OpenFileDialog; \
         $d.Filter = 'Images|*.png;*.jpg;*.jpeg;*.webp;*.gif'; \
         if ($d.ShowDialog() -eq 'OK') { $d.FileName } else { exit 1 }",
    ]);
    c
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn command() -> Command {
    let zenity = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("zenity").is_file()));
    if zenity {
        let mut c = Command::new("zenity");
        c.args([
            "--file-selection",
            "--title=Choose a photo",
            "--file-filter=Images | *.png *.jpg *.jpeg *.webp *.gif",
        ]);
        c
    } else {
        let mut c = Command::new("kdialog");
        c.args([
            "--getopenfilename",
            ".",
            "image/png image/jpeg image/webp image/gif",
        ]);
        c
    }
}

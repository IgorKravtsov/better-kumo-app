//! The tray app's log: where it lives, keeping it small, and a redacted tail for problem reports.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use regex::Regex;
use serde::{Deserialize, Serialize};

pub const ISSUES_NEW: &str = "https://github.com/IgorKravtsov/better-kumo-app/issues/new";
pub const REPORT_LINES: usize = 300;
/// Stands for the meetings folder in a report.
pub const MEETINGS: &str = "<meetings>";
/// Redacted excerpts handed to reports as files, beside the log itself: `better-kumo-log-….txt`.
const EXPORT_STEM: &str = "better-kumo-log-";
/// GitHub refuses longer new-issue links.
const MAX_URL: usize = 7_000;
const MB: u64 = 1024 * 1024;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogsConfig {
    pub keep_days: u64,
    pub max_mb: u64,
}

impl Default for LogsConfig {
    fn default() -> Self {
        Self {
            keep_days: 7,
            max_mb: 20,
        }
    }
}

impl LogsConfig {
    pub fn validated(self) -> anyhow::Result<Self> {
        if !(1..=365).contains(&self.keep_days) {
            anyhow::bail!("Keep logs must be 1 to 365 days");
        }
        if !(1..=1_000).contains(&self.max_mb) {
            anyhow::bail!("The log size limit must be 1 to 1000 MB");
        }
        Ok(self)
    }

    /// The current file moves aside past this, so one busy day cannot use the whole budget.
    fn part_bytes(&self) -> u64 {
        // A quarter even at the 1 MB minimum, so a moved part always fits the budget.
        self.max_bytes() / 4
    }

    fn max_bytes(&self) -> u64 {
        self.max_mb.saturating_mul(MB)
    }
}

pub fn log_path() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Logs/kumowatch/better-kumo.log")
    } else {
        home.join(".local/share/kumowatch-relay/better-kumo.log")
    }
}

fn day_of(time: SystemTime) -> String {
    jiff::Timestamp::try_from(time)
        .map(|t| t.to_zoned(jiff::tz::TimeZone::system()).date().to_string())
        .unwrap_or_default()
}

fn rotated(path: &Path) -> Vec<(PathBuf, std::fs::Metadata)> {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Only names `rotate` gives: a copy saved by hand beside the log is not ours to delete.
    let Ok(ours) = Regex::new(&format!(
        r"^{}\.(?:\d{{4}}-\d{{2}}-\d{{2}})?(?:-\d+)?\.log$|^{}\.old\.log$",
        regex::escape(&stem),
        regex::escape(&stem)
    )) else {
        return Vec::new();
    };
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, std::fs::Metadata)> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    ours.is_match(&name) && e.path() != path
                })
                // DirEntry metadata does not follow links: a linked file is skipped, not read or deleted.
                .filter_map(|e| Some((e.path(), e.metadata().ok()?)))
                .filter(|(_, meta)| meta.is_file())
                .collect()
        })
        .unwrap_or_default();
    files.sort_by_key(|(_, m)| std::cmp::Reverse(m.modified().ok()));
    files
}

/// True when the log moved aside and the caller must reopen it.
pub fn rotate(path: &Path, config: &LogsConfig, now: SystemTime) -> bool {
    let moved = std::fs::metadata(path).is_ok_and(|meta| {
        let born = meta.created().or_else(|_| meta.modified()).unwrap_or(now);
        let day = day_of(born);
        if day == day_of(now) && meta.len() <= config.part_bytes() {
            return false;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let target = (1..)
            .map(|n| {
                let suffix = if n == 1 {
                    String::new()
                } else {
                    format!("-{n}")
                };
                path.with_file_name(format!("{stem}.{day}{suffix}.log"))
            })
            .find(|p| !p.exists())
            .unwrap_or_else(|| path.with_extension("old.log"));
        std::fs::rename(path, target).is_ok()
    });
    prune(path, config, now);
    moved
}

/// A new file for each report, so a draft opened earlier keeps the excerpt it was made with.
pub fn export_path(log: &Path, now: SystemTime) -> PathBuf {
    let stamp = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    (0..)
        .map(|n| {
            let suffix = if n == 0 {
                String::new()
            } else {
                format!("-{n}")
            };
            log.with_file_name(format!("{EXPORT_STEM}{stamp}{suffix}.txt"))
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| log.with_file_name(format!("{EXPORT_STEM}{stamp}.txt")))
}

fn prune(path: &Path, config: &LogsConfig, now: SystemTime) {
    // A report's copy is for attaching right away; a day later it goes.
    if let Some(dir) = path.parent()
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let stale = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > DAY));
            if name.starts_with(EXPORT_STEM) && name.ends_with(".txt") && stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let oldest = now.checked_sub(Duration::from_secs(
        config.keep_days.saturating_mul(DAY.as_secs()),
    ));
    let mut used = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    // Newest first; once one does not fit, it and everything older goes, so no gap is left.
    let mut full = false;
    for (n, (file, meta)) in rotated(path).into_iter().enumerate() {
        let expired = match (meta.modified(), oldest) {
            (Ok(modified), Some(oldest)) => modified < oldest,
            _ => false,
        };
        let room = config.max_bytes().saturating_sub(used);
        if !full && !expired && meta.len() > room && n == 0 && room > 0 {
            // The newest part alone is over the budget (a busy hour, or a lowered limit): its
            // end is the most useful part, so that much of it stays.
            if keep_end(&file, room).is_ok() {
                used += room;
                full = true;
                continue;
            }
        }
        full |= meta.len() > room;
        if expired || full {
            let _ = std::fs::remove_file(file);
        } else {
            used += meta.len();
        }
    }
}

/// Cuts `file` down to its last `bytes`, from a line start; its age stays.
fn keep_end(file: &Path, bytes: u64) -> std::io::Result<()> {
    let mut f = std::fs::File::open(file)?;
    let meta = f.metadata()?;
    let len = meta.len();
    f.seek(SeekFrom::Start(len.saturating_sub(bytes)))?;
    let mut end = Vec::new();
    f.take(bytes).read_to_end(&mut end)?;
    let from = end.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    let part = file.with_extension("log.part");
    std::fs::write(&part, &end[from..])?;
    if let Ok(modified) = meta.modified() {
        std::fs::File::options()
            .write(true)
            .open(&part)?
            .set_modified(modified)?;
    }
    std::fs::rename(&part, file)
}

pub fn log_bytes(path: &Path) -> u64 {
    let current = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    current + rotated(path).iter().map(|(_, m)| m.len()).sum::<u64>()
}

pub fn tail(path: &Path, lines: usize) -> String {
    let mut parts = Vec::new();
    let mut have = 0;
    let files =
        std::iter::once(path.to_path_buf()).chain(rotated(path).into_iter().map(|(p, _)| p));
    for file in files {
        if have >= lines {
            break;
        }
        let text = tail_of(&file, lines - have);
        if !text.is_empty() {
            have += text.lines().count();
            parts.push(text);
        }
    }
    parts.reverse();
    parts.join("\n")
}

fn tail_of(path: &Path, lines: usize) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    // About 400 bytes a line is plenty; logs are mostly short status lines.
    let window = (lines as u64 * 400).max(4096);
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(len.saturating_sub(window)));
    let mut bytes = Vec::new();
    // `take`: lines appended meanwhile must not make the read longer than the window.
    let _ = file.take(window).read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.trim_end().lines().collect();
    let skip_partial = usize::from(len > window);
    let from = all
        .len()
        .saturating_sub(lines)
        .max(skip_partial.min(all.len()));
    all[from..].join("\n")
}

#[derive(Default)]
pub struct Redactor {
    literals: Vec<(String, String)>,
    /// All literals in one pattern, replaced in one pass: a placeholder put in by one literal
    /// (`<meetings>`) is never rewritten by another (a topic named `meetings`).
    literal: Option<Regex>,
    /// The meetings folder with whatever path follows it, matched before anything else changes
    /// the text (an email-like folder name, a topic named like part of it).
    meetings: Option<Regex>,
    names: Option<Regex>,
    me: Option<String>,
}

impl Redactor {
    pub fn new(
        literals: Vec<(String, String)>,
        names: impl IntoIterator<Item = String>,
        me: Option<String>,
    ) -> Self {
        let mut names: Vec<String> = names
            .into_iter()
            .chain(me.clone())
            .map(|n| n.trim().to_string())
            .filter(|n| n.chars().count() >= 2)
            .collect();
        names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        names.dedup();
        // Not \b: it never matches after a name that ends in punctuation, like "Amy (QA)".
        let names = (!names.is_empty())
            .then(|| {
                let alternation: Vec<String> = names.iter().map(|n| regex::escape(n)).collect();
                Regex::new(&alternation.join("|")).ok()
            })
            .flatten();
        let home = std::env::home_dir()
            .map(|h| h.to_string_lossy().into_owned())
            .filter(|h| h.len() > 1);
        let (folders, literals): (Vec<_>, Vec<_>) =
            literals.into_iter().partition(|(_, to)| to == MEETINGS);
        let folders: Vec<String> = folders
            .into_iter()
            .map(|(from, _)| regex::escape(from.trim_end_matches(['/', '\\'])))
            .filter(|from| from.len() >= 3)
            .collect();
        let meetings = (!folders.is_empty())
            .then(|| Regex::new(&format!(r"(?:{})([/\\][^:\n]*)?", folders.join("|"))).ok())
            .flatten();
        let mut literals: Vec<(String, String)> = literals
            .into_iter()
            .filter(|(from, _)| from.len() >= 3)
            .chain(home.map(|h| (h, "~".into())))
            .collect();
        literals.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        let literal = (!literals.is_empty())
            .then(|| {
                // A placeholder already in the text matches first and is left as it is.
                let alternation: Vec<String> = std::iter::once(r"<[\w -]+>".to_string())
                    .chain(literals.iter().map(|(from, _)| regex::escape(from)))
                    .collect();
                Regex::new(&alternation.join("|")).ok()
            })
            .flatten();
        Self {
            literals,
            literal,
            meetings,
            names,
            me: me.map(|m| m.trim().to_string()),
        }
    }

    pub fn apply(&self, text: &str) -> String {
        static EMAIL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+").unwrap());
        static QUERY: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(https?://[^\s?#]+)[?#][^\s)]*").unwrap());
        static UUID: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
            )
            .unwrap()
        });
        static TOKEN: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\b[A-Za-z0-9_-]{20,}\b").unwrap());
        static IPV4: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\b").unwrap()
        });

        // Alert titles (logged by older versions) hold names in many shapes and chat text, and
        // name people the directory may no longer list: the kind is enough for a report.
        static NOTICE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?m)^(desktop: [A-Z]\w* \().*\)$").unwrap());
        // A meeting folder is named after its room: keep only that it was one. Also under a
        // folder used before the current one, by its default name.
        static MEETING: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?:[A-Za-z]:)?[/\\][^:\n]*?[/\\]Meetings([/\\][^:\n]*)?").unwrap()
        });

        // Covers a space renamed since, or a relay.toml that is missing or unreadable.
        static STARTUP: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?m)^(kumo-relay: space )\S+ as [^\s,]+").unwrap());

        // On the original text: names put in later as `<person 1>` would break these matches.
        static NTFY_LINE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?m)^ntfy: .*$").unwrap());
        static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://\S+").unwrap());
        // Everything that recognizes a record's shape runs on the original text, before any
        // configurable replacement can change it (a topic named `desktop`, say).
        let mut text = NTFY_LINE
            .replace_all(text, |c: &regex::Captures| {
                URL.replace_all(&c[0], "<url>").into_owned()
            })
            .into_owned();
        text = NOTICE.replace_all(&text, "${1}<title>)").into_owned();
        let meeting = |c: &regex::Captures| {
            if c.get(1).is_some() {
                format!("{MEETINGS}/<meeting>")
            } else {
                MEETINGS.to_string()
            }
        };
        if let Some(meetings) = &self.meetings {
            text = meetings.replace_all(&text, meeting).into_owned();
        }
        text = MEETING.replace_all(&text, meeting).into_owned();
        text = EMAIL.replace_all(&text, "<email>").into_owned();
        text = QUERY.replace_all(&text, "$1?…").into_owned();
        if let Some(literal) = &self.literal {
            text = literal
                .replace_all(&text, |c: &regex::Captures| {
                    self.literals
                        .iter()
                        .find(|(from, _)| from == &c[0])
                        .map_or_else(|| c[0].to_string(), |(_, to)| to.clone())
                })
                .into_owned();
        }
        if let Some(names) = &self.names {
            text = self.replace_names(names, &text);
        }
        static HOME: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(/Users/|/home/|\\Users\\)[^/\\\s]+").unwrap());
        text = STARTUP
            .replace_all(&text, "${1}<space> as <my-id>")
            .into_owned();
        // Lines from before ntfy errors kept only the status carry the server's reply.
        static NTFY: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?m)^(ntfy: ntfy \d{3}[^:\n]*): .*$").unwrap());
        text = NTFY.replace_all(&text, "${1}: <reply>").into_owned();
        text = HOME.replace_all(&text, "${1}<user>").into_owned();
        text = UUID.replace_all(&text, "<uuid>").into_owned();
        text = TOKEN
            .replace_all(&text, |c: &regex::Captures| {
                let token = &c[0];
                // Ids mix digits in; long-hyphenated words like file names do not get eaten.
                if token.bytes().any(|b| b.is_ascii_digit())
                    && token.bytes().any(|b| b.is_ascii_alphabetic())
                {
                    "<id>".to_string()
                } else {
                    token.to_string()
                }
            })
            .into_owned();
        IPV4.replace_all(&text, |c: &regex::Captures| {
            let ip = &c[0];
            let private = ip.starts_with("127.") || ip == "0.0.0.0";
            if private {
                ip.to_string()
            } else {
                "<ip>".to_string()
            }
        })
        .into_owned()
    }
}

impl Redactor {
    fn replace_names(&self, names: &Regex, text: &str) -> String {
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let mut seen: HashMap<String, String> = HashMap::new();
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        let mut at = 0;
        while let Some(m) = names.find_at(text, at) {
            let before = text[..m.start()].chars().next_back();
            let after = text[m.end()..].chars().next();
            if word(before) || word(after) {
                at = m.start() + text[m.start()..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
            let name = m.as_str();
            let label = if self.me.as_deref() == Some(name) {
                "<me>".to_string()
            } else {
                let next = seen.len() + 1;
                seen.entry(name.to_string())
                    .or_insert_with(|| format!("<person {next}>"))
                    .clone()
            };
            out.push_str(&text[copied..m.start()]);
            out.push_str(&label);
            copied = m.end();
            at = m.end();
        }
        out.push_str(&text[copied..]);
        out
    }
}

/// Asks the system once: the version cannot change while the app runs.
pub fn os() -> String {
    static OS: LazyLock<String> = LazyLock::new(describe_os);
    OS.clone()
}

fn describe_os() -> String {
    let version = os_version().unwrap_or_default();
    let name = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    format!("{name} {version} ({})", std::env::consts::ARCH).replace("  ", " ")
}

fn os_version() -> Option<String> {
    let output = if cfg!(target_os = "macos") {
        std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
    } else if cfg!(target_os = "linux") {
        std::process::Command::new("uname").arg("-r").output()
    } else {
        return None;
    };
    let text = String::from_utf8(output.ok()?.stdout).ok()?;
    Some(text.trim().to_string())
}

/// What the person wrote on the report form, and the log excerpt they chose to include.
pub struct IssueDraft<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub environment: &'a str,
    pub log: &'a str,
    /// The excerpt saved beside the log, to name in the draft.
    pub log_file: Option<&'a str>,
}

/// GitHub keeps 256 characters of a title.
const TITLE_CHARS: usize = 256;
/// The title's share of the link, in encoded bytes.
const TITLE_BUDGET: usize = 1_500;

pub fn issue_url(draft: &IssueDraft) -> String {
    let title = match draft.title.trim() {
        "" => "Problem: ".to_string(),
        title => capped_title(title),
    };
    let lines: Vec<&str> = draft.log.lines().collect();
    let url = |description: &str, shown: &[&str]| {
        format!(
            "{ISSUES_NEW}?title={}&body={}",
            encode(&title),
            encode(&issue_body(draft, description, shown))
        )
    };
    let description = draft.description.trim();
    // The description comes first: when even it does not fit, it is cut and no log goes.
    if url(description, &[]).len() > MAX_URL {
        let chars: Vec<char> = description.chars().collect();
        let (mut low, mut high) = (0, chars.len());
        while low < high {
            let mid = (low + high).div_ceil(2);
            let cut: String = chars[..mid].iter().collect::<String>() + "…";
            if url(&cut, &[]).len() <= MAX_URL {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        return url(&(chars[..low].iter().collect::<String>() + "…"), &[]);
    }
    // The newest lines that fit: each costs its encoded length plus an encoded newline, so one
    // long old line drops only itself and what is older.
    let mut used = url(description, &lines[lines.len().saturating_sub(1)..]).len();
    let mut from = lines.len();
    for (i, line) in lines.iter().enumerate().rev() {
        let cost = if i + 1 == lines.len() {
            0
        } else {
            encode(line).len() + "%0A".len()
        };
        if used + cost > MAX_URL {
            break;
        }
        used += cost;
        from = i;
    }
    // The summary's line count can add a digit or two.
    loop {
        let full = url(description, &lines[from..]);
        if full.len() <= MAX_URL || from == lines.len() {
            return full;
        }
        from += 1;
    }
}

/// Whole characters, up to GitHub's limit and the title's share of the link.
fn capped_title(title: &str) -> String {
    let mut left = TITLE_BUDGET;
    let mut kept = String::new();
    for c in title.chars().take(TITLE_CHARS) {
        let cost = encode(c.encode_utf8(&mut [0; 4])).len();
        if cost > left {
            break;
        }
        left -= cost;
        kept.push(c);
    }
    kept
}

fn issue_body(draft: &IssueDraft, description: &str, lines: &[&str]) -> String {
    let screenshots = match draft.log_file {
        Some(file) => format!(
            "Paste or drop screenshots here, and {file} (just shown in the file manager), the same \
             log excerpt as a file."
        ),
        _ => "Paste or drop screenshots here.".to_string(),
    };
    let what = if description.is_empty() {
        format!(
            "<!-- What did you do, what did you expect, what happened instead? {screenshots} -->"
        )
    } else {
        format!("{description}\n<!-- {screenshots} -->")
    };
    let mut body = format!(
        "**What happened**\n{what}\n\n**Environment**\n{}\n",
        draft.environment
    );
    if !lines.is_empty() {
        body.push_str(&format!(
            "\n<details><summary>Computer log (last {} lines, redacted, check before submitting)</summary>\n\n\
             ```text\n{}\n```\n</details>\n",
            lines.len(),
            lines.join("\n")
        ));
    }
    body
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn reveal(path: &Path) {
    let result = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .map(drop)
    } else if cfg!(windows) {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
            .map(drop)
    } else {
        open::that(path.parent().unwrap_or(path))
    };
    if let Err(e) = result {
        eprintln!("report: cannot show {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yesterdays_or_oversized_log_moves_aside_and_old_ones_go() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("better-kumo.log");
        let config = LogsConfig {
            keep_days: 2,
            max_mb: 4,
        };
        let now = SystemTime::now();
        let saved = dir.path().join("better-kumo.backup.log");
        std::fs::write(&saved, vec![b'x'; 5_000_000]).unwrap();
        std::fs::write(&log, "one\ntwo\nthree\n").unwrap();
        assert!(!rotate(&log, &config, now));
        assert!(rotate(&log, &config, now + DAY));
        assert!(!log.exists());
        assert_eq!(rotated(&log).len(), 1);
        std::fs::write(&log, "four\nfive\n").unwrap();
        assert_eq!(tail(&log, 3), "three\nfour\nfive");
        assert_eq!(tail(&log, 1), "five");
        assert_eq!(log_bytes(&log), 14 + 10);

        std::fs::write(&log, vec![b'x'; 1_100_000]).unwrap();
        assert!(rotate(&log, &config, now + DAY));
        assert_eq!(rotated(&log).len(), 2);

        let (newest, _) = rotated(&log)
            .into_iter()
            .find(|(p, _)| p.to_string_lossy().ends_with("-2.log"))
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&newest)
            .unwrap()
            .set_modified(now + DAY * 2)
            .unwrap();
        assert!(!rotate(&log, &config, now + DAY * 3));
        assert_eq!(rotated(&log).len(), 1);

        let tight = LogsConfig {
            keep_days: 30,
            max_mb: 1,
        };
        // Older than the part about to be made, so the new one is the newest.
        std::fs::File::options()
            .write(true)
            .open(&newest)
            .unwrap()
            .set_modified(now - Duration::from_secs(60))
            .unwrap();
        std::fs::write(&log, "new\n").unwrap();
        assert!(rotate(&log, &tight, now + DAY * 3));
        let left = rotated(&log);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].1.len(), 4);
        assert_eq!(tail(&dir.path().join("missing.log"), 5), "");
        assert!(saved.exists());

        let least = LogsConfig {
            keep_days: 30,
            max_mb: 1,
        };
        std::fs::write(&log, vec![b'y'; 300_000]).unwrap();
        assert!(rotate(&log, &least, now + DAY * 3));
        assert!(rotated(&log).iter().any(|(_, m)| m.len() == 300_000));

        // A part bigger than the whole budget keeps its end, and the older ones go.
        let big: String = (0..200_000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&log, &big).unwrap();
        assert!(rotate(&log, &least, now + DAY * 4));
        let left = rotated(&log);
        assert_eq!(left.len(), 1);
        assert!(left[0].1.len() <= MB);
        assert!(tail(&left[0].0, 1).ends_with("line 199999"));
        assert!(
            std::fs::read_to_string(&left[0].0)
                .unwrap()
                .starts_with("line ")
        );

        let export = export_path(&log, now);
        assert_ne!(export, export_path(&dir.path().join("x.log"), now + DAY));
        std::fs::write(&export, "report").unwrap();
        assert_ne!(export_path(&log, now), export);
        std::fs::File::options()
            .write(true)
            .open(&export)
            .unwrap()
            .set_modified(now + DAY * 3)
            .unwrap();
        assert!(!rotate(&log, &least, now + DAY * 4));
        assert!(export.exists());
        rotate(&log, &least, now + DAY * 5);
        assert!(!export.exists());
    }

    #[test]
    fn a_part_that_does_not_fit_takes_the_older_ones_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("better-kumo.log");
        let now = SystemTime::now();
        // Newest to oldest: 600 KB, 300 KB (does not fit a 1 MB budget with the first), 100 KB.
        for (day, size) in [(1, 600_000), (2, 300_000), (3, 100_000)] {
            let file = dir.path().join(format!("better-kumo.2026-01-0{day}.log"));
            std::fs::write(&file, vec![b'z'; size]).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(now - DAY * day)
                .unwrap();
        }
        std::fs::write(&log, vec![b'z'; 200_000]).unwrap();
        let config = LogsConfig {
            keep_days: 30,
            max_mb: 1,
        };
        assert!(!rotate(&log, &config, now));
        let left: Vec<u64> = rotated(&log).iter().map(|(_, m)| m.len()).collect();
        assert_eq!(left, [600_000]);
    }

    #[test]
    fn tail_skips_a_line_cut_by_the_read_window() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("better-kumo.log");
        let text: String = (0..2_000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&log, text).unwrap();
        let got = tail(&log, 3);
        assert_eq!(got, "line 1997\nline 1998\nline 1999");
    }

    #[test]
    fn redacts_people_ids_and_the_office() {
        let redactor = Redactor::new(
            vec![
                ("gobabygo".into(), "<space>".into()),
                ("kumospace_ihor".into(), "<topic>".into()),
                ("/srv/notes/Meetings".into(), MEETINGS.into()),
                ("meetings".into(), "<topic>".into()),
            ],
            [
                "Roman Honcharov".to_string(),
                "Pinto".into(),
                "Al".into(),
                "Sándor Kovács".into(),
                "Amy (QA)".into(),
                "王伟".into(),
            ],
            Some("Ihor Kravtsov".into()),
        );
        let log = "kumo-relay: space gobabygo as e4iPZ8cIrKb4KKV2kkF8cXiH0wp2, topic kumospace_ihor\n\
                   desktop: Nudge (Roman Honcharov nudged you)\n\
                   desktop: FloorEntry (Pinto joined) then Sándor Kovács, Roman Honcharov again; Al, Alice, Pintos\n\
                   Amy (QA) said hi to 王伟.\n\
                   meeting with Ihor Kravtsov in 01-86282603-2ff7-4b9b-a406-e3e474b61ab4.wav\n\
                   desktop: FloorEntry (Kseniia Muzyka joined the Floor)\n\
                   desktop: Knock (Amy is knocking)\n\
                   desktop: NearbyChat (Amy · Nearby Chat)\n\
             desktop: connected to ws://127.0.0.1:9222/devtools/page/57E68A6FEAD0EE919F466A8D9F5D50BF\n\
                   saved /Users/someone/Documents/x.md and C:\\Users\\Ann\\log.txt\n\
                   mail a.b@example.com from 192.168.1.20, fetch https://x.io/a?token=secret ok\n\
                   meetings: cannot compress /srv/notes/Meetings/2026-11-27 Board room: disk full\n\
                   meetings: deleted the audio of /Users/ann/Documents/Better Kumo/Meetings/Old room\n\
                   ntfy: ntfy 400 Bad Request: {\"message\":\"Amy: lunch?\"}\n\
                   ntfy: error sending request for url (https://ntfy.example/private-path)\n\
                   alert https://x.io/a?who=Roman&k=1 to Roman.Honcharov@x.io";
        let got = redactor.apply(log);
        assert_eq!(
            got,
            "kumo-relay: space <space> as <my-id>, topic <topic>\n\
             desktop: Nudge (<title>)\n\
             desktop: FloorEntry (<person 1> joined) then <person 2>, <person 3> again; <person 4>, Alice, Pintos\n\
             <person 5> said hi to <person 6>.\n\
             meeting with <me> in 01-<uuid>.wav\n\
             desktop: FloorEntry (<title>)\n\
             desktop: Knock (<title>)\n\
             desktop: NearbyChat (<title>)\n\
             desktop: connected to ws://127.0.0.1:9222/devtools/page/<id>\n\
             saved /Users/<user>/Documents/x.md and C:\\Users\\<user>\\log.txt\n\
             mail <email> from <ip>, fetch https://x.io/a?… ok\n\
             <topic>: cannot compress <meetings>/<meeting>: disk full\n\
             <topic>: deleted the audio of <meetings>/<meeting>\n\
             ntfy: ntfy 400 Bad Request: <reply>\n\
             ntfy: error sending request for url (<url>\n\
             alert https://x.io/a?… to <email>"
        );
    }

    #[test]
    fn the_startup_line_loses_its_space_without_any_config() {
        let got = Redactor::new(Vec::new(), Vec::new(), None)
            .apply("kumo-relay: space oldoffice as e4iPZ8, ntfy=true, apns=false, mirroring=true");
        assert_eq!(
            got,
            "kumo-relay: space <space> as <my-id>, ntfy=true, apns=false, mirroring=true"
        );
    }

    #[test]
    fn record_shapes_are_found_before_anything_configurable_changes_them() {
        let redactor = Redactor::new(
            vec![
                ("desktop".into(), "<topic>".into()),
                ("/srv/alex@example.com/Recordings/".into(), MEETINGS.into()),
            ],
            Vec::<String>::new(),
            None,
        );
        let got = redactor.apply(
            "desktop: Knock (Former Colleague is knocking)\n\
             meetings: recording into /srv/alex@example.com/Recordings/2026-11-27 Board room\n\
             meetings: folder /srv/alex@example.com/Recordings",
        );
        assert_eq!(
            got,
            "<topic>: Knock (<title>)\n\
             meetings: recording into <meetings>/<meeting>\n\
             meetings: folder <meetings>"
        );
    }

    fn draft<'a>(title: &'a str, description: &'a str, log: &'a str) -> IssueDraft<'a> {
        IssueDraft {
            title,
            description,
            environment: "- Computer: Better Kumo 1.0 on macOS",
            log,
            log_file: None,
        }
    }

    fn decoded(url: &str) -> (String, String) {
        let query = url.split_once('?').unwrap().1;
        let field = |name: &str| {
            let raw = query
                .split('&')
                .find_map(|p| p.strip_prefix(&format!("{name}=")))
                .unwrap();
            let bytes = raw.as_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%' {
                    out.push(u8::from_str_radix(&raw[i + 1..i + 3], 16).unwrap());
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            String::from_utf8(out).unwrap()
        };
        (field("title"), field("body"))
    }

    #[test]
    fn the_issue_link_fits_by_dropping_the_oldest_lines() {
        let log: String = (0..500).map(|i| format!("log line number {i}\n")).collect();
        let url = issue_url(&draft("", "", &log));
        assert!(url.len() <= MAX_URL, "{}", url.len());
        assert!(url.starts_with(ISSUES_NEW));
        assert!(url.contains("log%20line%20number%20499"));
        assert!(!url.contains("log%20line%20number%2010%0A"));
        let long_first = format!("{}\nrecent one\nrecent two", "x".repeat(10_000));
        let url = issue_url(&draft("", "", &long_first));
        assert!(url.len() <= MAX_URL);
        assert!(url.contains("recent%20one%0Arecent%20two"));
        assert!(!url.contains("xxxx"));
        let short = issue_url(&draft("", "", ""));
        assert!(!short.contains("details"));
        assert!(short.contains("%2A%2AWhat%20happened%2A%2A"));
        assert_eq!(decoded(&short).0, "Problem: ");
    }

    #[test]
    fn the_form_text_fills_the_issue_and_names_the_saved_file() {
        let mut report = draft("  Calls drop  ", "It hung up.\nTwice.", "one\ntwo");
        report.log_file = Some("better-kumo-log-17.txt");
        let (title, body) = decoded(&issue_url(&report));
        assert_eq!(title, "Calls drop");
        assert!(
            body.starts_with("**What happened**\nIt hung up.\nTwice.\n<!-- Paste"),
            "{body}"
        );
        assert!(body.contains("better-kumo-log-17.txt"));
        assert!(!body.contains("better-kumo-log.txt"));
        assert!(body.contains("```text\none\ntwo\n```"));
        let (_, plain) = decoded(&issue_url(&draft("", "", "")));
        assert!(plain.contains("What did you do"));
        assert!(!plain.contains("better-kumo-log"));
    }

    #[test]
    fn a_long_description_is_cut_before_anything_else_overflows() {
        let long = "é".repeat(5_000);
        let url = issue_url(&draft(&"t".repeat(400), &long, "a log line"));
        assert!(url.len() <= MAX_URL, "{}", url.len());
        let (title, body) = decoded(&url);
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(body.contains("é…\n"));
        assert!(!body.contains("a log line"));
        let fits = issue_url(&draft("t", &"é".repeat(300), &"line\n".repeat(2_000)));
        assert!(fits.len() <= MAX_URL);
        assert!(decoded(&fits).1.contains(&"é".repeat(300)));
    }
}

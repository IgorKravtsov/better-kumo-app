//! Opening links that come from the server or other people (calendar events, furniture, chat,
//! downloads) in the browser.

/// Opens `link` only if it is an http(s) URL: the system opens any scheme it has a handler for,
/// and a `file:`, `search-ms:` or `ms-officecmd:` link from someone else's calendar event or
/// furniture must not reach those handlers. Returns whether it was opened.
pub fn open(link: &str) -> bool {
    match url::Url::parse(link.trim()) {
        Ok(url) if matches!(url.scheme(), "https" | "http") => {
            crate::os::open_url(url.as_str());
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_web_links_are_opened() {
        for bad in [
            "file://zoom.us/share",
            "search-ms://zoom.us/?crumb=location:\\\\attacker\\share",
            "ms-officecmd://zoom.us/x",
            "javascript:alert(1)",
            "not a url",
        ] {
            assert!(!super::open(bad), "{bad}");
        }
    }
}

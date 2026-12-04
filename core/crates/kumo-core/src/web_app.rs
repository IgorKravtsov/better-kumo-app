//! Kumospace's own web app, read as any browser loads it: the page, then its scripts. Kumo looks
//! up what the official client takes from them (the Giphy key, the alert sounds' file names),
//! so it follows a redeploy instead of pinning hashed file names.

use std::collections::HashMap;

use url::Url;

use crate::http::HttpClient;

pub const KUMOSPACE_APP_URL: &str = "https://www.kumospace.com/app";
const MAX_BODY_BYTES: usize = 6 * 1024 * 1024;
/// Scripts read at most when looking for something, and their bytes together.
const MAX_SCRIPTS: usize = 60;
const MAX_TOTAL_BYTES: usize = 24 * 1024 * 1024;

/// Whether `url` is Kumospace's own, over https.
pub fn on_kumospace(url: &Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|h| h == "kumospace.com" || h.ends_with(".kumospace.com"))
}

/// A Kumospace page or script as text. The answer must come from Kumospace too: a redirect
/// elsewhere is not read.
pub async fn get_text(http: &HttpClient, url: &Url) -> Option<String> {
    let res = http
        .get(url.as_str())
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    if !on_kumospace(res.url()) {
        return None;
    }
    let body = crate::http::body_up_to(res, MAX_BODY_BYTES).await.ok()??;
    String::from_utf8(body).ok()
}

pub fn script_urls(page: &Url, html: &str) -> Vec<Url> {
    let mut found: Vec<Url> = Vec::new();
    for (at, _) in html.match_indices('<') {
        let rest = &html[at + 1..];
        let Some(tag) = rest.find('>').map(|end| &rest[..end]) else {
            continue;
        };
        let value = match tag.split_ascii_whitespace().next() {
            Some("script") => attribute(tag, "src"),
            Some("link") if attribute(tag, "rel").is_some_and(|rel| rel.contains("preload")) => {
                attribute(tag, "href")
            }
            _ => None,
        };
        let Some(url) = value.and_then(|v| page.join(v).ok()) else {
            continue;
        };
        // Only Kumospace's own scripts can hold its key; anything else is a wasted download.
        if on_kumospace(&url) && url.path().ends_with(".js") && !found.contains(&url) {
            found.push(url);
        }
    }
    found
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    tag.match_indices(name).find_map(|(at, _)| {
        if !tag[..at].ends_with(|c: char| c.is_ascii_whitespace()) {
            return None;
        }
        let rest = tag[at + name.len()..]
            .trim_start()
            .strip_prefix('=')?
            .trim_start();
        let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let body = &rest[1..];
        Some(&body[..body.find(quote)?])
    })
}

/// The web app's own files (`/assets/<name>-<hash>.<ext>`) for each of `names`, as its scripts
/// name them now; names not found are left out.
pub async fn find_assets(http: &HttpClient, names: &[&str], ext: &str) -> HashMap<String, Url> {
    let mut found = HashMap::new();
    let Ok(page) = Url::parse(KUMOSPACE_APP_URL) else {
        return found;
    };
    let Some(html) = get_text(http, &page).await else {
        return found;
    };
    let mut read = 0;
    for script in script_urls(&page, &html).into_iter().take(MAX_SCRIPTS) {
        if found.len() == names.len() || read > MAX_TOTAL_BYTES {
            break;
        }
        let Some(js) = get_text(http, &script).await else {
            continue;
        };
        read += js.len();
        for (name, path) in asset_paths(&js, names, ext) {
            if let Ok(url) = page.join(&path) {
                found.entry(name).or_insert(url);
            }
        }
    }
    found
}

/// Vite's content hash: 8 characters of URL-safe base64.
const HASH_LEN: usize = 8;

/// `/assets/<name>-<hash>.<ext>` paths in a script, by name. The hash may hold `-`, so its
/// length tells `enter-<hash>` from `enter-audio-range-<hash>`.
fn asset_paths(js: &str, names: &[&str], ext: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for name in names {
        let prefix = format!("/assets/{name}-");
        for (at, _) in js.match_indices(&prefix) {
            let rest = &js.as_bytes()[at + prefix.len()..];
            let Some(hash) = rest.get(..HASH_LEN) else {
                continue;
            };
            let hashed = hash
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-');
            let tail = &rest[HASH_LEN..];
            let ends = tail
                .get(1 + ext.len())
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            if hashed
                && tail.first() == Some(&b'.')
                && tail[1..].starts_with(ext.as_bytes())
                && ends
            {
                let hash = std::str::from_utf8(hash).unwrap_or_default();
                out.push((name.to_string(), format!("/assets/{name}-{hash}.{ext}")));
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_hashed_sound_files() {
        let js = r#"var SF=`/assets/door-close-DkP7ZQDm.mp3`,CF=`/assets/door-knock-CZrdByFf.mp3`,x=`/assets/door-open-CxOL92tG.js`"#;
        let mut found = asset_paths(js, &["door-close", "door-knock", "door-open"], "mp3");
        found.sort();
        assert_eq!(
            found,
            [
                (
                    "door-close".to_string(),
                    "/assets/door-close-DkP7ZQDm.mp3".to_string()
                ),
                (
                    "door-knock".to_string(),
                    "/assets/door-knock-CZrdByFf.mp3".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_longer_name_or_extension_is_not_taken_for_the_file() {
        let js = r#"a=`/assets/enter-audio-range-AbCd1234.mp3`,b=`/assets/message-sent-Xy_z9876.mp3`,c=`/assets/nudge-D7gQYSxp.mp3x`,d=`/assets/enter-BtGrNtKu.mp3`"#;
        let found = asset_paths(js, &["enter", "message", "nudge"], "mp3");
        assert_eq!(
            found,
            [(
                "enter".to_string(),
                "/assets/enter-BtGrNtKu.mp3".to_string()
            )]
        );
    }

    #[test]
    fn only_kumospace_over_https_counts_as_kumospace() {
        let on = |u: &str| on_kumospace(&Url::parse(u).unwrap());
        assert!(on("https://www.kumospace.com/assets/a.js"));
        assert!(on("https://kumospace.com/"));
        assert!(!on("http://www.kumospace.com/"));
        assert!(!on("https://kumospace.com.evil.example/"));
        assert!(!on("https://notkumospace.com/"));
    }
}

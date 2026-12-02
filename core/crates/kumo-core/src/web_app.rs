//! Kumospace's own web app, read as any browser loads it: the page, then its scripts. Kumo looks
//! up what the official client takes from them (the Giphy key, the alert sounds' file names),
//! so it follows a redeploy instead of pinning hashed file names.

use std::collections::HashMap;

use url::Url;

use crate::http::HttpClient;

pub const KUMOSPACE_APP_URL: &str = "https://www.kumospace.com/app";
const MAX_BODY_BYTES: usize = 6 * 1024 * 1024;
/// Scripts read at most when looking for something.
const MAX_SCRIPTS: usize = 60;

pub async fn get_text(http: &HttpClient, url: &Url) -> Option<String> {
    let res = http
        .get(url.as_str())
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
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
        let same_site = url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|h| h == "kumospace.com" || h.ends_with(".kumospace.com"));
        if same_site && url.path().ends_with(".js") && !found.contains(&url) {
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
    for script in script_urls(&page, &html).into_iter().take(MAX_SCRIPTS) {
        if found.len() == names.len() {
            break;
        }
        let Some(js) = get_text(http, &script).await else {
            continue;
        };
        for (name, path) in asset_paths(&js, names, ext) {
            if let Ok(url) = page.join(&path) {
                found.entry(name).or_insert(url);
            }
        }
    }
    found
}

/// `/assets/<name>-<hash>.<ext>` paths in a script, by name.
fn asset_paths(js: &str, names: &[&str], ext: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for name in names {
        let prefix = format!("/assets/{name}-");
        for (at, _) in js.match_indices(&prefix) {
            let rest = &js[at + prefix.len()..];
            let hash: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            let tail = &rest[hash.len()..];
            if !hash.is_empty() && tail.starts_with('.') && tail[1..].starts_with(ext) {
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
}

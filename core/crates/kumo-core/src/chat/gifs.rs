//! Mirrors the desktop composer's Giphy picker (`SpacePage-*.js`, read 2026-11-24) so GIFs sent from the
//! phone look exactly like the desktop's to every other Kumospace client. The Giphy client is
//! `giphy-client`; Kumo supplies the key the official web app uses and writes GIFs as Kumospace's markdown.

use std::time::Duration;

pub use giphy_client::{GIF_PAGE_SIZE, Gif, GifPage, KeySource};
use url::Url;

use crate::error::CoreError;
use crate::web_app::{KUMOSPACE_APP_URL, get_text, script_urls};

/// Only used when Kumospace's web app can't be fetched or parsed (copy read 2026-11-24).
const FALLBACK_GIPHY_KEY: &str = "ZtsAdUbDe9TR0ZJm2GmG6Iz2lgNsfU5f";
const KEY_NAME: &str = "REACT_APP_GIPHY_KEY";
const RESOLVE_DEADLINE: Duration = Duration::from_secs(6);
const MAX_CHUNKS: usize = 12;

/// Giphy with the official web app's key.
pub type Giphy = giphy_client::Giphy<WebAppKey>;

pub fn giphy(http: reqwest::Client) -> Giphy {
    giphy_client::Giphy::new(http.clone(), WebAppKey(http))
}

/// The Giphy key in Kumospace's web app bundles, or the fallback copy.
pub struct WebAppKey(reqwest::Client);

impl KeySource for WebAppKey {
    async fn key(&self) -> String {
        crate::platform::time::timeout(RESOLVE_DEADLINE, web_app_key(&self.0))
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| FALLBACK_GIPHY_KEY.into())
    }
}

impl From<giphy_client::Error> for CoreError {
    fn from(e: giphy_client::Error) -> Self {
        match e {
            giphy_client::Error::Http(e) => e.into(),
            e @ giphy_client::Error::Refused => CoreError::Invalid(e.to_string()),
        }
    }
}

/// How Kumospace messages carry a GIF.
pub trait GifMarkdown {
    fn markdown(&self) -> String;
}

impl GifMarkdown for Gif {
    fn markdown(&self) -> String {
        let title: String = self
            .title
            .chars()
            .map(|c| match c {
                '[' | ']' | '`' | '\n' | '\r' => ' ',
                c => c,
            })
            .collect();
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = if title.is_empty() {
            "GIF".into()
        } else {
            title
        };
        let url = self.url.replace('(', "%28").replace(')', "%29");
        format!("![{title} {},{}]({url})", self.width, self.height)
    }
}

async fn web_app_key(http: &reqwest::Client) -> Option<String> {
    let page = Url::parse(KUMOSPACE_APP_URL).ok()?;
    let html = get_text(http, &page).await?;
    let mut chunks = script_urls(&page, &html);
    // Deployments can move the env literal to another chunk, so the rest are searched too.
    chunks.sort_by_key(|url| !url.path().starts_with("/assets/useFetch-"));
    for url in chunks.into_iter().take(MAX_CHUNKS) {
        if let Some(key) = get_text(http, &url).await.and_then(|js| find_key(&js)) {
            return Some(key);
        }
    }
    None
}

fn find_key(js: &str) -> Option<String> {
    js.match_indices(KEY_NAME).find_map(|(at, _)| {
        let rest = js[at + KEY_NAME.len()..].trim_start_matches(['"', '\'']);
        let rest = rest.trim_start().strip_prefix(':')?.trim_start();
        let quote = rest
            .chars()
            .next()
            .filter(|c| matches!(c, '`' | '"' | '\''))?;
        let body = &rest[1..];
        let key = &body[..body.find(quote)?];
        let valid =
            (16..=64).contains(&key.len()) && key.chars().all(|c| c.is_ascii_alphanumeric());
        valid.then(|| key.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::markdown::parse;

    fn gif(title: &str, url: &str, width: u32, height: u32) -> Gif {
        Gif {
            id: "x".into(),
            title: title.into(),
            url: url.into(),
            width,
            height,
            preview_url: String::new(),
            preview_width: 0,
            preview_height: 0,
        }
    }

    #[test]
    fn a_giphy_gif_is_written_as_kumospace_markdown() {
        let gif = gif(
            "Happy Dance GIF",
            "https://media0.giphy.com/media/abc/giphy.gif?cid=1&rid=giphy.gif&ct=g",
            480,
            342,
        );
        assert_eq!(
            gif.markdown(),
            "![Happy Dance GIF 480,342](https://media0.giphy.com/media/abc/giphy.gif?cid=1&rid=giphy.gif&ct=g)"
        );
        let parsed = parse(&gif.markdown());
        assert_eq!(parsed.images, vec![gif.url.clone()]);
    }

    #[test]
    fn finds_script_urls_on_the_app_page() {
        let page = Url::parse(KUMOSPACE_APP_URL).unwrap();
        let html = r#"<img data-src="/assets/lazy-1.js"><a href="/assets/doc.js">x</a> src="/assets/text.js"
            <link rel="modulepreload" crossorigin href="/assets/Auth-VO2cnKqP.js"><script type="module" src='/assets/main-DFV3TZ-0.js'></script>
            <link data-href="/assets/lazy-2.js" rel="modulepreload" href="https://cdn.kumospace.com/assets/useFetch-CAj8CxNN.js?v=2">
            <script src="assets/rel-1.js"></script><link rel="stylesheet" href="/assets/index-x.js">
            <script src="https://evil.example/assets/x.js"></script><script src="//other.example/y.js"></script>
            <link rel="modulepreload" href="/assets/Auth-VO2cnKqP.js">"#;
        let urls: Vec<String> = script_urls(&page, html)
            .iter()
            .map(Url::to_string)
            .collect();
        assert_eq!(
            urls,
            vec![
                "https://www.kumospace.com/assets/Auth-VO2cnKqP.js",
                "https://www.kumospace.com/assets/main-DFV3TZ-0.js",
                "https://cdn.kumospace.com/assets/useFetch-CAj8CxNN.js?v=2",
                "https://www.kumospace.com/assets/rel-1.js",
            ]
        );
    }

    #[test]
    fn finds_key_in_bundle_text() {
        let key = Some("ZtsAdUbDe9TR0ZJm2GmG6Iz2lgNsfU5f");
        let js = "e={REACT_APP_API:`x`,REACT_APP_GIPHY_KEY:`ZtsAdUbDe9TR0ZJm2GmG6Iz2lgNsfU5f`,REACT_APP_MICROSOFT:`y`}";
        assert_eq!(find_key(js).as_deref(), key);
        assert_eq!(
            find_key(r#"{"REACT_APP_GIPHY_KEY": "ZtsAdUbDe9TR0ZJm2GmG6Iz2lgNsfU5f"}"#).as_deref(),
            key
        );
        assert_eq!(
            find_key("new GiphyFetch(tn.REACT_APP_GIPHY_KEY??``);env={REACT_APP_GIPHY_KEY : 'ZtsAdUbDe9TR0ZJm2GmG6Iz2lgNsfU5f'}")
                .as_deref(),
            key
        );
        assert_eq!(find_key("REACT_APP_GIPHY_KEY:e.key"), None);
        assert_eq!(find_key("REACT_APP_GIPHY_KEY:``"), None);
        assert_eq!(find_key("REACT_APP_GIPHY_KEY:`short`"), None);
        assert_eq!(find_key("no key here"), None);
    }

    #[test]
    fn markdown_cleans_title() {
        let g = gif(" a [b]\nc ", "https://media.giphy.com/x.gif", 1, 2);
        assert_eq!(g.markdown(), "![a b c 1,2](https://media.giphy.com/x.gif)");
        let blank = Gif {
            title: String::new(),
            ..g
        };
        assert_eq!(
            blank.markdown(),
            "![GIF 1,2](https://media.giphy.com/x.gif)"
        );
    }

    #[test]
    fn markdown_survives_code_fences_and_parentheses() {
        let g = gif("```a``` ```b```", "https://media.giphy.com/x(1).gif", 1, 2);
        let markdown = g.markdown();
        assert_eq!(markdown, "![a b 1,2](https://media.giphy.com/x%281%29.gif)");
        assert_eq!(
            parse(&markdown).images,
            vec!["https://media.giphy.com/x%281%29.gif".to_string()]
        );
    }
}

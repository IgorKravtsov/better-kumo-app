//! An unofficial client for Giphy's GIF API: a page of trending GIFs, or of a search.
//!
//! The API key comes from a [`KeySource`]. A refused key (401/403) is asked for again once per request, and at most
//! once a minute, so a key that went stale is replaced without hammering wherever keys come from.

use std::future::Future;
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::Mutex;
use web_time::Instant;

const GIPHY_BASE_URL: &str = "https://api.giphy.com/v1/gifs";
pub const GIF_PAGE_SIZE: u32 = 24;
const MAX_EMPTY_PAGES: usize = 3;
const REFRESH_COOLDOWN: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error("Giphy refused the request")]
    Refused,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Where API keys come from. Asked when no key is cached yet, and again after Giphy refuses the cached one (outside
/// the cooldown). It should always return something, e.g. a fallback key when its own source fails.
pub trait KeySource {
    fn key(&self) -> impl Future<Output = String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gif {
    pub id: String,
    pub title: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub preview_url: String,
    pub preview_width: u32,
    pub preview_height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifPage {
    pub gifs: Vec<Gif>,
    /// Giphy's offsets count raw results, including ones dropped here for lacking a usable rendition.
    pub next_offset: u32,
    pub reached_end: bool,
}

pub struct Giphy<K> {
    http: reqwest::Client,
    keys: K,
    key: Mutex<KeyCache>,
}

#[derive(Default)]
struct KeyCache {
    key: Option<String>,
    refreshed_at: Option<Instant>,
}

impl KeyCache {
    /// `None` means ask the key source again. Only refreshes start the cooldown, so a fallback cached during an
    /// offline start is replaced on its first refusal.
    fn after_refusal(&self, refused: &str, now: Instant) -> Option<String> {
        let key = self.key.as_ref()?;
        let cooling = self
            .refreshed_at
            .is_some_and(|at| now.duration_since(at) < REFRESH_COOLDOWN);
        (key != refused || cooling).then(|| key.clone())
    }
}

impl<K: KeySource> Giphy<K> {
    pub fn new(http: reqwest::Client, keys: K) -> Self {
        Self {
            http,
            keys,
            key: Mutex::new(KeyCache::default()),
        }
    }

    /// A page of GIFs: trending when `query` is blank. Skips up to three pages with nothing usable on them.
    pub async fn search(&self, query: &str, offset: u32) -> Result<GifPage> {
        let mut key = self.key().await;
        let mut refreshed = false;
        let mut page = self.page(&mut key, &mut refreshed, query, offset).await?;
        // Pickers usually only page when a last cell scrolls into view, so a page with nothing usable would stall them.
        for _ in 0..MAX_EMPTY_PAGES {
            if !page.gifs.is_empty() || page.reached_end {
                break;
            }
            page = self
                .page(&mut key, &mut refreshed, query, page.next_offset)
                .await?;
        }
        Ok(page)
    }

    async fn page(
        &self,
        key: &mut String,
        refreshed: &mut bool,
        query: &str,
        offset: u32,
    ) -> Result<GifPage> {
        if let Some(page) = fetch_page(&self.http, key, query, offset).await? {
            return Ok(page);
        }
        if !*refreshed {
            *refreshed = true;
            *key = self.refresh(key).await;
            if let Some(page) = fetch_page(&self.http, key, query, offset).await? {
                return Ok(page);
            }
        }
        Err(Error::Refused)
    }

    async fn key(&self) -> String {
        let mut cache = self.key.lock().await;
        if let Some(key) = cache.key.as_ref() {
            return key.clone();
        }
        let key = self.keys.key().await;
        cache.key = Some(key.clone());
        key
    }

    async fn refresh(&self, refused: &str) -> String {
        let mut cache = self.key.lock().await;
        if let Some(key) = cache.after_refusal(refused, Instant::now()) {
            return key;
        }
        let key = self.keys.key().await;
        cache.key = Some(key.clone());
        cache.refreshed_at = Some(Instant::now());
        key
    }
}

/// `None` when Giphy refused the key.
async fn fetch_page(
    http: &reqwest::Client,
    key: &str,
    query: &str,
    offset: u32,
) -> Result<Option<GifPage>> {
    let query = query.trim();
    let offset_param = offset.to_string();
    let limit = GIF_PAGE_SIZE.to_string();
    let mut params = vec![
        ("api_key", key),
        ("rating", "pg-13"),
        ("offset", offset_param.as_str()),
        ("limit", limit.as_str()),
    ];
    let endpoint = if query.is_empty() {
        "trending"
    } else {
        params.push(("q", query));
        "search"
    };
    let res = http
        .get(format!("{GIPHY_BASE_URL}/{endpoint}"))
        .query(&params)
        .send()
        .await?;
    if matches!(res.status().as_u16(), 401 | 403) {
        return Ok(None);
    }
    let page: Page = res.error_for_status()?.json().await?;
    Ok(Some(page.into_gif_page(offset)))
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    data: Vec<RawGif>,
}

impl Page {
    fn into_gif_page(self, offset: u32) -> GifPage {
        let raw = self.data.len() as u32;
        GifPage {
            gifs: self.data.into_iter().filter_map(RawGif::into_gif).collect(),
            next_offset: offset + raw,
            reached_end: raw == 0,
        }
    }
}

#[derive(Deserialize)]
struct RawGif {
    id: String,
    #[serde(default)]
    title: String,
    images: Images,
}

#[derive(Deserialize)]
struct Images {
    original: Option<Rendition>,
    fixed_width_downsampled: Option<Rendition>,
    fixed_width: Option<Rendition>,
    fixed_width_small: Option<Rendition>,
}

#[derive(Deserialize)]
struct Rendition {
    #[serde(default)]
    url: String,
    #[serde(default)]
    width: Number,
    #[serde(default)]
    height: Number,
}

/// Giphy sends sizes as strings ("480"); accept numbers too.
#[derive(Deserialize, Default)]
#[serde(untagged)]
enum Number {
    Text(String),
    Int(u32),
    #[default]
    Missing,
}

impl Number {
    fn value(&self) -> u32 {
        match self {
            Number::Text(s) => s.parse().unwrap_or(0),
            Number::Int(n) => *n,
            Number::Missing => 0,
        }
    }
}

impl RawGif {
    fn into_gif(self) -> Option<Gif> {
        let original = self.images.original.filter(|r| !r.url.is_empty())?;
        // Never preview with the original: a full-size animation per grid cell exhausts phone memory.
        let preview = [
            self.images.fixed_width_downsampled,
            self.images.fixed_width_small,
            self.images.fixed_width,
        ]
        .into_iter()
        .flatten()
        .find(|r| !r.url.is_empty())?;
        Some(Gif {
            id: self.id,
            title: self.title,
            url: original.url,
            width: original.width.value(),
            height: original.height.value(),
            preview_url: preview.url,
            preview_width: preview.width.value(),
            preview_height: preview.height.value(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_giphy_page() {
        let json = r#"{"data":[{"id":"abc","title":"Happy Dance GIF","images":{
            "original":{"url":"https://media0.giphy.com/media/abc/giphy.gif?cid=1&rid=giphy.gif&ct=g","width":"480","height":"342"},
            "fixed_width_downsampled":{"url":"https://media0.giphy.com/media/abc/200w_d.gif","width":"200","height":"143"}}},
            {"id":"no-original","images":{}}],"pagination":{"offset":0}}"#;
        let page: Page = serde_json::from_str(json).unwrap();
        let page = page.into_gif_page(48);
        assert_eq!((page.next_offset, page.reached_end), (50, false));
        assert_eq!(page.gifs.len(), 1);
        let gif = &page.gifs[0];
        assert_eq!(gif.title, "Happy Dance GIF");
        assert_eq!(
            gif.url,
            "https://media0.giphy.com/media/abc/giphy.gif?cid=1&rid=giphy.gif&ct=g"
        );
        assert_eq!((gif.width, gif.height), (480, 342));
        assert_eq!((gif.preview_width, gif.preview_height), (200, 143));
    }

    #[test]
    fn refused_keys_refresh_once_per_cooldown() {
        let start = Instant::now();
        let mut cache = KeyCache::default();
        assert_eq!(cache.after_refusal("old", start), None);

        cache.key = Some("fallback".into());
        assert_eq!(cache.after_refusal("fallback", start), None);

        cache.key = Some("new".into());
        cache.refreshed_at = Some(start);
        assert_eq!(
            cache.after_refusal("fallback", start).as_deref(),
            Some("new")
        );
        let soon = start + Duration::from_secs(5);
        assert_eq!(cache.after_refusal("new", soon).as_deref(), Some("new"));
        let later = start + REFRESH_COOLDOWN + Duration::from_secs(1);
        assert_eq!(cache.after_refusal("new", later), None);
    }
}

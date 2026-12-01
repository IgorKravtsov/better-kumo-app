//! Remote images (furniture, walls, floor tiles, avatars, chat photos): fetched once, kept on
//! disk, decoded and **downscaled to the size they are drawn at** off the UI thread, so a Floor
//! with hundreds of sprites costs tens of megabytes, not hundreds.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use iced::widget::image::Handle;
use kumo_core::http::HttpClient;
use tokio::sync::Semaphore;

/// How an image is prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    /// Fit within `w × h` pixels, keeping the aspect ratio.
    Fit { w: u32, h: u32 },
    /// A circle `size` pixels across (avatars).
    Round { size: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub url: String,
    pub shape: Shape,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    pub handle: Handle,
    pub width: u32,
    pub height: u32,
}

impl Loaded {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

enum Entry {
    Loading,
    Ready(Loaded),
    Failed,
}

pub struct Images {
    entries: HashMap<Key, Entry>,
    loader: Loader,
}

#[derive(Clone)]
pub struct Loader {
    http: HttpClient,
    dir: PathBuf,
    /// Downloads in flight.
    permits: Arc<Semaphore>,
    /// Decodes in flight: a camera photo decodes to tens of MB before it is shrunk.
    decoders: Arc<Semaphore>,
}

impl Images {
    pub fn new(http: HttpClient, dir: PathBuf) -> Self {
        Self {
            entries: HashMap::new(),
            loader: Loader {
                http,
                dir,
                permits: Arc::new(Semaphore::new(8)),
                decoders: Arc::new(Semaphore::new(2)),
            },
        }
    }

    pub fn get(&self, url: &str, shape: Shape) -> Option<&Loaded> {
        match self.entries.get(&Key {
            url: url.to_string(),
            shape,
        }) {
            Some(Entry::Ready(l)) => Some(l),
            _ => None,
        }
    }

    /// Keys not requested yet, now marked as loading. The caller turns them into tasks.
    pub fn missing(&mut self, wanted: impl IntoIterator<Item = Key>) -> Vec<Key> {
        let mut out = Vec::new();
        for key in wanted {
            if key.url.is_empty() || self.entries.contains_key(&key) {
                continue;
            }
            self.entries.insert(key.clone(), Entry::Loading);
            out.push(key);
        }
        out
    }

    pub fn loader(&self) -> Loader {
        self.loader.clone()
    }

    pub fn finish(&mut self, key: Key, result: Result<Loaded, String>) {
        let entry = match result {
            Ok(l) => Entry::Ready(l),
            Err(_) => Entry::Failed,
        };
        self.entries.insert(key, entry);
    }

    pub fn pending(&self) -> usize {
        self.entries
            .values()
            .filter(|e| matches!(e, Entry::Loading))
            .count()
    }
}

impl Loader {
    pub async fn load(self, key: Key) -> Result<Loaded, String> {
        let bytes = {
            let _download = self.permits.acquire().await.map_err(|e| e.to_string())?;
            self.bytes(&key.url).await?
        };
        let _decode = self.decoders.acquire().await.map_err(|e| e.to_string())?;
        let shape = key.shape;
        tokio::task::spawn_blocking(move || prepare(&bytes, shape))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        let path = self.dir.join(format!("{:016x}", fnv1a(&cache_key(url))));
        if let Ok(bytes) = tokio::fs::read(&path).await {
            return Ok(bytes);
        }
        let response = self.http.get(url).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let bytes = response.bytes().await.map_err(|e| e.to_string())?.to_vec();
        if tokio::fs::create_dir_all(&self.dir).await.is_ok() {
            let tmp = path.with_extension("part");
            if tokio::fs::write(&tmp, &bytes).await.is_ok() {
                let _ = tokio::fs::rename(&tmp, &path).await;
            }
        }
        Ok(bytes)
    }
}

/// Sendbird file links carry a per-session `auth` key; the file is the same without it.
fn cache_key(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            let kept: Vec<(String, String)> = u
                .query_pairs()
                .filter(|(k, _)| k != "auth")
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            if kept.is_empty() {
                u.set_query(None);
            } else {
                u.query_pairs_mut().clear().extend_pairs(kept);
            }
            u.to_string()
        }
        Err(_) => url.to_string(),
    }
}

fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Decodes and shrinks. `imageops::thumbnail` averages areas with integers and allocates only
/// the result; `resize` would allocate a 16-byte-per-pixel float buffer per call (tens of MB
/// for one large sprite), which the allocator then keeps.
pub fn prepare(bytes: &[u8], shape: Shape) -> Result<Loaded, String> {
    use image::imageops;
    let img = image::load_from_memory(bytes)
        .map_err(|e| e.to_string())?
        .into_rgba8();
    let (iw, ih) = img.dimensions();
    let rgba = match shape {
        Shape::Fit { w, h } => {
            let (w, h) = (w.max(1), h.max(1));
            if iw > w || ih > h {
                let scale = (f64::from(w) / f64::from(iw)).min(f64::from(h) / f64::from(ih));
                let tw = ((f64::from(iw) * scale).round() as u32).max(1);
                let th = ((f64::from(ih) * scale).round() as u32).max(1);
                imageops::thumbnail(&img, tw, th)
            } else {
                img
            }
        }
        Shape::Round { size } => {
            let size = size.max(2);
            let side = iw.min(ih).max(1);
            let square = imageops::crop_imm(&img, (iw - side) / 2, (ih - side) / 2, side, side);
            let mut sq = if side > size {
                imageops::thumbnail(&*square, size, size)
            } else {
                imageops::resize(&*square, size, size, imageops::FilterType::Triangle)
            };
            round(&mut sq);
            sq
        }
    };
    let (width, height) = rgba.dimensions();
    Ok(Loaded {
        handle: Handle::from_rgba(width, height, rgba.into_raw()),
        width,
        height,
    })
}

/// Clears everything outside the inscribed circle, with a one-pixel soft edge.
fn round(img: &mut image::RgbaImage) {
    let r = img.width() as f32 / 2.0;
    for (x, y, px) in img.enumerate_pixels_mut() {
        let d = ((x as f32 + 0.5 - r).powi(2) + (y as f32 + 0.5 - r).powi(2)).sqrt();
        let coverage = (r - d + 0.5).clamp(0.0, 1.0);
        px[3] = (f32::from(px[3]) * coverage) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 10, 10, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn downscales_to_the_drawn_size() {
        let l = prepare(&png(520, 260), Shape::Fit { w: 130, h: 130 }).unwrap();
        assert_eq!(l.size(), (130, 65));
        let small = prepare(&png(40, 40), Shape::Fit { w: 130, h: 130 }).unwrap();
        assert_eq!(small.size(), (40, 40), "never upscales");
    }

    #[test]
    fn avatars_are_round() {
        let l = prepare(&png(100, 80), Shape::Round { size: 32 }).unwrap();
        assert_eq!(l.size(), (32, 32));
    }

    #[test]
    fn cache_key_drops_the_session_key() {
        assert_eq!(
            cache_key("https://file.sendbird.com/a.png?auth=secret"),
            "https://file.sendbird.com/a.png"
        );
        assert_eq!(
            cache_key("https://x/a.png?v=2&auth=s"),
            "https://x/a.png?v=2"
        );
        assert_ne!(fnv1a("a"), fnv1a("b"));
    }
}

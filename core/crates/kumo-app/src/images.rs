//! Remote images (furniture, walls, floor tiles, avatars, chat photos): fetched once, kept on
//! disk, decoded and **downscaled to the size they are drawn at** off the UI thread, so a Floor
//! with hundreds of sprites costs tens of megabytes, not hundreds.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::widget::image::Handle;
use image::ImageEncoder;
use kumo_core::http::HttpClient;
use tokio::sync::Semaphore;

/// How an image is prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    /// Fit within `w × h` pixels, keeping the aspect ratio.
    Fit { w: u32, h: u32 },
    /// A square `size` pixels across with corners rounded by a quarter of the side: the
    /// official app's avatar (160 world px, 40 px radius).
    Avatar { size: u32, corner: u8 },
    /// A video's first frame, fit within `w × h` (`video_preview`).
    Video { w: u32, h: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub url: String,
    pub shape: Shape,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    /// Backed by the PNG below, not by raw pixels: the GPU copy is the only full-size one.
    pub handle: Handle,
    png: bytes::Bytes,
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
    /// With when it was last drawn or asked for.
    Ready(Loaded, Cell<Instant>),
    /// With when it failed: asked for again after [`RETRY_FAILED`].
    Failed(Instant),
}

/// Decoded pixels kept before the least recently used images go ([`Images::evict`]).
const BUDGET_BYTES: usize = 128 << 20;
/// Images used this recently are kept whatever the budget (they are on screen).
const KEEP_USED: Duration = Duration::from_secs(60);
/// A failed image is fetched again when asked for this long after.
const RETRY_FAILED: Duration = Duration::from_secs(60);

pub struct Images {
    entries: HashMap<Key, Entry>,
    loader: Loader,
    /// `KUMO_MEM_LOG` is set.
    mem_log: bool,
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
            mem_log: std::env::var_os("KUMO_MEM_LOG").is_some(),
        }
    }

    pub fn get(&self, url: &str, shape: Shape) -> Option<&Loaded> {
        match self.entries.get(&Key {
            url: url.to_string(),
            shape,
        }) {
            Some(Entry::Ready(l, used)) => {
                used.set(Instant::now());
                Some(l)
            }
            _ => None,
        }
    }

    /// Keys not requested yet (or failed a while ago), now marked as loading. The caller turns
    /// them into tasks.
    pub fn missing(&mut self, wanted: impl IntoIterator<Item = Key>) -> Vec<Key> {
        self.missing_at(wanted, Instant::now())
    }

    fn missing_at(&mut self, wanted: impl IntoIterator<Item = Key>, now: Instant) -> Vec<Key> {
        let mut out = Vec::new();
        for key in wanted {
            if key.url.is_empty() {
                continue;
            }
            match self.entries.get(&key) {
                Some(Entry::Ready(_, used)) => {
                    used.set(now);
                    continue;
                }
                Some(Entry::Loading) => continue,
                Some(Entry::Failed(at)) if now.duration_since(*at) < RETRY_FAILED => continue,
                Some(Entry::Failed(_)) | None => {}
            }
            self.entries.insert(key.clone(), Entry::Loading);
            out.push(key);
        }
        self.evict(now);
        out
    }

    /// Drops the least recently used images while their pixels exceed [`BUDGET_BYTES`],
    /// never one used in the last [`KEEP_USED`]; they load again (from disk) when asked for.
    fn evict(&mut self, now: Instant) {
        let cost = |l: &Loaded| l.width as usize * l.height as usize * 4;
        let mut total: usize = self
            .entries
            .values()
            .map(|e| match e {
                Entry::Ready(l, _) => cost(l),
                _ => 0,
            })
            .sum();
        if total <= BUDGET_BYTES {
            return;
        }
        let mut old: Vec<(Instant, Key, usize)> = self
            .entries
            .iter()
            .filter_map(|(k, e)| match e {
                Entry::Ready(l, used) if now.duration_since(used.get()) >= KEEP_USED => {
                    Some((used.get(), k.clone(), cost(l)))
                }
                _ => None,
            })
            .collect();
        old.sort_by_key(|(used, ..)| *used);
        for (_, key, bytes) in old {
            if total <= BUDGET_BYTES {
                break;
            }
            self.entries.remove(&key);
            total -= bytes;
        }
    }

    /// Drops avatar textures masked with another corner radius than `corner`.
    pub fn keep_avatars(&mut self, corner: u8) {
        self.entries.retain(|k, _| match k.shape {
            Shape::Avatar { corner: c, .. } => c == corner,
            Shape::Fit { .. } | Shape::Video { .. } => true,
        });
    }

    pub fn loader(&self) -> Loader {
        self.loader.clone()
    }

    pub fn finish(&mut self, key: Key, result: Result<Loaded, String>) {
        let entry = match result {
            Ok(l) => Entry::Ready(l, Cell::new(Instant::now())),
            Err(_) => Entry::Failed(Instant::now()),
        };
        self.entries.insert(key, entry);
        if self.mem_log && self.pending() == 0 {
            eprintln!("{}", self.stats());
        }
    }

    pub fn pending(&self) -> usize {
        self.entries
            .values()
            .filter(|e| matches!(e, Entry::Loading))
            .count()
    }

    /// Counts and decoded bytes by kind, for `KUMO_MEM_LOG`.
    pub fn stats(&self) -> String {
        let (mut avatars, mut avatar_bytes, mut fits, mut fit_bytes, mut failed) = (0, 0, 0, 0, 0);
        for (k, e) in &self.entries {
            match e {
                Entry::Ready(l, _) => {
                    let b = l.png.len();
                    match k.shape {
                        Shape::Avatar { .. } => {
                            avatars += 1;
                            avatar_bytes += b;
                        }
                        Shape::Fit { .. } | Shape::Video { .. } => {
                            fits += 1;
                            fit_bytes += b;
                        }
                    }
                }
                Entry::Failed(_) => failed += 1,
                Entry::Loading => {}
            }
        }
        format!(
            "images (PNG in memory): {avatars} avatars {:.1} MB, {fits} sprites/photos {:.1} MB, {failed} failed",
            avatar_bytes as f64 / 1e6,
            fit_bytes as f64 / 1e6
        )
    }
}

impl Loader {
    pub async fn load(self, key: Key) -> Result<Loaded, String> {
        // The prepared (shrunk, masked) image is cached as a small PNG: later launches never
        // decode the original again.
        let prepared = self.dir.join(format!(
            "p{:016x}",
            fnv1a(&format!("{}|{:?}", cache_key(&key.url), key.shape))
        ));
        if let Shape::Video { .. } = key.shape {
            return self.video(key, prepared).await;
        }
        if let Some(png) = cache_read(&prepared).await
            && let Some(loaded) = from_png(png)
        {
            return Ok(loaded);
        }
        let bytes = {
            let _download = self.permits.acquire().await.map_err(|e| e.to_string())?;
            self.bytes(&key.url).await?
        };
        let _decode = self.decoders.acquire().await.map_err(|e| e.to_string())?;
        let shape = key.shape;
        let loaded = crate::os::blocking(move || prepare(&bytes, shape)).await??;
        cache_write(&self.dir, &prepared, &loaded.png).await;
        Ok(loaded)
    }

    /// A video's first frame. The video itself is not kept: only the frame, its duration
    /// beside it, or a marker that it has none (so it is not downloaded again).
    async fn video(self, key: Key, prepared: PathBuf) -> Result<Loaded, String> {
        let none = prepared.with_extension("none");
        let meta = prepared.with_extension("meta");
        let remember = |meta: &[u8]| {
            if let Some(ms) = std::str::from_utf8(meta).ok().and_then(|s| s.parse().ok()) {
                crate::video_preview::remember_duration(cache_key(&key.url), ms);
            }
        };
        if !crate::video_preview::SUPPORTED || cache_read(&none).await.is_some() {
            return Err("no preview".into());
        }
        if let Some(png) = cache_read(&prepared).await
            && let Some(loaded) = from_png(png)
        {
            remember(&cache_read(&meta).await.unwrap_or_default());
            return Ok(loaded);
        }
        let bytes = {
            let _download = self.permits.acquire().await.map_err(|e| e.to_string())?;
            let response = self
                .http
                .get(&key.url)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !response.status().is_success() {
                return Err(format!("HTTP {}", response.status()));
            }
            let max = crate::video_preview::MAX_BYTES;
            let body = match response.content_length() {
                Some(n) if n > max as u64 => None,
                _ => kumo_core::http::body_up_to(response, max)
                    .await
                    .map_err(|e| e.to_string())?,
            };
            match body {
                Some(b) => b,
                None => {
                    cache_write(&self.dir, &none, b"").await;
                    return Err("too big to preview".into());
                }
            }
        };
        let _decode = self.decoders.acquire().await.map_err(|e| e.to_string())?;
        let shape = key.shape;
        let result = crate::os::blocking(move || {
            let (frame, ms) = crate::video_preview::first_frame(&bytes)?;
            Ok::<_, String>((shrink(frame, shape)?, ms))
        })
        .await?;
        match result {
            Ok((loaded, ms)) => {
                let ms = ms.map(|m| m.to_string()).unwrap_or_default();
                remember(ms.as_bytes());
                cache_write(&self.dir, &meta, ms.as_bytes()).await;
                cache_write(&self.dir, &prepared, &loaded.png).await;
                Ok(loaded)
            }
            Err(e) => {
                cache_write(&self.dir, &none, b"").await;
                Err(e)
            }
        }
    }

    async fn bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        let path = self.dir.join(format!("{:016x}", fnv1a(&cache_key(url))));
        if let Some(bytes) = cache_read(&path).await {
            return Ok(bytes);
        }
        let response = self.http.get(url).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let bytes = response.bytes().await.map_err(|e| e.to_string())?.to_vec();
        cache_write(&self.dir, &path, &bytes).await;
        Ok(bytes)
    }
}

/// The disk cache. The browser has none here: it keeps the downloads in its own HTTP cache,
/// and the prepared images live in memory for the page's lifetime.
#[cfg(not(target_arch = "wasm32"))]
async fn cache_read(path: &std::path::Path) -> Option<Vec<u8>> {
    tokio::fs::read(path).await.ok()
}

#[cfg(not(target_arch = "wasm32"))]
async fn cache_write(dir: &std::path::Path, path: &std::path::Path, bytes: &[u8]) {
    if tokio::fs::create_dir_all(dir).await.is_ok() {
        let tmp = path.with_extension("part");
        if tokio::fs::write(&tmp, bytes).await.is_ok() {
            let _ = tokio::fs::rename(&tmp, path).await;
        }
    }
}

#[cfg(target_arch = "wasm32")]
async fn cache_read(_: &std::path::Path) -> Option<Vec<u8>> {
    None
}

#[cfg(target_arch = "wasm32")]
async fn cache_write(_: &std::path::Path, _: &std::path::Path, _: &[u8]) {}

/// Sendbird file links carry a per-session `auth` key; the file is the same without it.
pub(crate) fn cache_key(url: &str) -> String {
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
    let want = match shape {
        Shape::Fit { w, h } | Shape::Video { w, h } => (w, h),
        Shape::Avatar { size, .. } => (size, size),
    };
    shrink(decode_scaled(bytes, want)?, shape)
}

/// Shrinks (or masks) decoded pixels to `shape` and keeps them as a PNG.
fn shrink(img: image::RgbaImage, shape: Shape) -> Result<Loaded, String> {
    use image::imageops;
    let (iw, ih) = img.dimensions();
    let rgba = match shape {
        Shape::Fit { w, h } | Shape::Video { w, h } => {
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
        Shape::Avatar { size, corner } => {
            let size = size.max(2);
            let side = iw.min(ih).max(1);
            let square = imageops::crop_imm(&img, (iw - side) / 2, (ih - side) / 2, side, side);
            let mut sq = if side > size {
                imageops::thumbnail(&*square, size, size)
            } else {
                imageops::resize(&*square, size, size, imageops::FilterType::Triangle)
            };
            round_corners(&mut sq, f32::from(corner.min(50)) / 100.0);
            sq
        }
    };
    let (width, height) = rgba.dimensions();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut png,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
    .map_err(|e| e.to_string())?;
    let png = bytes::Bytes::from(png);
    Ok(Loaded {
        handle: Handle::from_bytes(png.clone()),
        png,
        width,
        height,
    })
}

/// A prepared PNG from the disk cache.
fn from_png(png: Vec<u8>) -> Option<Loaded> {
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(&png))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    let png = bytes::Bytes::from(png);
    Some(Loaded {
        handle: Handle::from_bytes(png.clone()),
        png,
        width,
        height,
    })
}

/// Decodes to RGBA. JPEGs are decoded already shrunk (the IDCT at 1/2, 1/4 or 1/8 size) to
/// at least `want`: a 6000 × 4000 upload or a camera-sized profile photo never exists in
/// memory at full size.
pub(crate) fn decode_scaled(bytes: &[u8], want: (u32, u32)) -> Result<image::RgbaImage, String> {
    if image::guess_format(bytes).ok() == Some(image::ImageFormat::Jpeg) {
        let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
        let clamp = |v: u32| v.clamp(1, u32::from(u16::MAX)) as u16;
        if d.scale(clamp(want.0), clamp(want.1)).is_ok()
            && let Ok(px) = d.decode()
            && let Some(info) = d.info()
        {
            let (w, h) = (u32::from(info.width), u32::from(info.height));
            let rgba = match info.pixel_format {
                jpeg_decoder::PixelFormat::RGB24 => image::RgbImage::from_raw(w, h, px)
                    .map(|i| image::DynamicImage::ImageRgb8(i).into_rgba8()),
                jpeg_decoder::PixelFormat::L8 => image::GrayImage::from_raw(w, h, px)
                    .map(|i| image::DynamicImage::ImageLuma8(i).into_rgba8()),
                _ => None,
            };
            if let Some(rgba) = rgba {
                return Ok(rgba);
            }
        }
    }
    Ok(image::load_from_memory(bytes)
        .map_err(|e| e.to_string())?
        .into_rgba8())
}

/// Clears the corners outside a rounded square, with a one-pixel soft edge.
fn round_corners(img: &mut image::RgbaImage, ratio: f32) {
    let side = img.width() as f32;
    let r = side * ratio;
    for (x, y, px) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        // Distance into the nearest corner's circle, if the pixel is in a corner square.
        let cx = if fx < r {
            r
        } else if fx > side - r {
            side - r
        } else {
            fx
        };
        let cy = if fy < r {
            r
        } else if fy > side - r {
            side - r
        } else {
            fy
        };
        let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
        let coverage = (r - d + 0.5).clamp(0.0, 1.0);
        if d > 0.0 {
            px[3] = (f32::from(px[3]) * coverage.min(1.0)) as u8;
        }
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
    fn large_jpegs_decode_already_shrunk() {
        let img = image::RgbImage::from_pixel(4000, 2000, image::Rgb([30, 120, 200]));
        let mut jpg = std::io::Cursor::new(Vec::new());
        img.write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        let out = decode_scaled(jpg.get_ref(), (300, 300)).unwrap();
        // 1/8 IDCT: 500 × 250 is the smallest size covering 300 wide.
        assert!(out.width() >= 300 && out.width() <= 1000, "{}", out.width());
        let l = prepare(jpg.get_ref(), Shape::Fit { w: 300, h: 300 }).unwrap();
        assert_eq!(l.size(), (300, 150));
        let back = from_png(l.png.to_vec()).unwrap();
        assert_eq!(back.size(), (300, 150), "the prepared PNG round-trips");
    }

    #[test]
    fn avatars_are_rounded_squares() {
        let l = prepare(
            &png(100, 80),
            Shape::Avatar {
                size: 32,
                corner: 25,
            },
        )
        .unwrap();
        assert_eq!(l.size(), (32, 32));
        let mut img = image::RgbaImage::from_pixel(160, 160, image::Rgba([9, 9, 9, 255]));
        round_corners(&mut img, 0.25);
        assert_eq!(img.get_pixel(0, 0)[3], 0, "the corner is cut");
        assert_eq!(img.get_pixel(80, 0)[3], 255, "the edge's middle stays");
        assert_eq!(img.get_pixel(8, 8)[3], 0, "outside the 40 px arc");
        assert_eq!(img.get_pixel(20, 20)[3], 255, "inside the arc");
    }

    fn images() -> Images {
        Images::new(HttpClient::new(), std::env::temp_dir())
    }

    fn key(n: u32) -> Key {
        Key {
            url: format!("https://x/{n}.png"),
            shape: Shape::Fit { w: 2048, h: 2048 },
        }
    }

    #[test]
    fn failed_images_are_asked_for_again_after_a_while() {
        let mut images = images();
        let t0 = Instant::now();
        assert_eq!(images.missing_at([key(1)], t0), [key(1)]);
        images.finish(key(1), Err("HTTP 503".into()));
        let failed_at = match images.entries[&key(1)] {
            Entry::Failed(at) => at,
            _ => unreachable!(),
        };
        assert!(images.missing_at([key(1)], failed_at).is_empty());
        assert_eq!(
            images.missing_at([key(1)], failed_at + RETRY_FAILED),
            [key(1)]
        );
    }

    #[test]
    fn least_recently_used_images_go_over_the_budget() {
        let mut images = images();
        // 2048 × 2048 × 4 = 16 MB each: ten of them are over the 128 MB budget.
        let big = |n| {
            let l = Loaded {
                handle: Handle::from_rgba(1, 1, vec![0; 4]),
                png: bytes::Bytes::new(),
                width: 2048,
                height: 2048,
            };
            (key(n), l)
        };
        let t0 = Instant::now();
        for n in 0..10 {
            let (k, l) = big(n);
            images.entries.insert(
                k,
                Entry::Ready(l, Cell::new(t0 + Duration::from_secs(n.into()))),
            );
        }
        // Everything was used within the last minute: nothing goes.
        images.evict(t0 + Duration::from_secs(30));
        assert_eq!(images.entries.len(), 10);
        // Later, the two oldest go; the newest stay.
        images.evict(t0 + Duration::from_secs(600));
        assert_eq!(images.entries.len(), 8);
        assert!(!images.entries.contains_key(&key(0)) && !images.entries.contains_key(&key(1)));
        assert!(images.entries.contains_key(&key(9)));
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

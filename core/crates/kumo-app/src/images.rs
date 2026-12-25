//! Remote images (furniture, walls, floor tiles, avatars, chat photos): fetched once, kept on
//! disk, decoded and **downscaled to the size they are drawn at** off the UI thread, so a Floor
//! with hundreds of sprites costs tens of megabytes, not hundreds.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use web_time::Instant;

use iced::widget::image::Handle;
use image::ImageEncoder;
use tokio::sync::Semaphore;

/// How an image is prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    /// Fit within `w × h` pixels, keeping the aspect ratio.
    Fit { w: u32, h: u32 },
    /// As `Fit`, and an animated GIF keeps all its frames (chat; the Floor's sprites stay still).
    Animated { w: u32, h: u32 },
    /// As `Animated`, for a picture hung on the Floor: small ones keep as many frames as large
    /// ones, since a Floor shows a few of them, not a picker page of dozens.
    Picture { w: u32, h: u32 },
    /// A square `size` pixels across with corners rounded by `corner` percent of the side
    /// (25: the official app's avatar, 160 world px with a 40 px radius).
    Avatar { size: u32, corner: u8 },
    /// A video's first frame, fit within `w × h` (`video_preview`).
    Video { w: u32, h: u32 },
    /// As `Fit`, tinted red (green and blue dropped, like Phaser's `setTint(0xff0000)`): build
    /// mode's preview of furniture where it cannot go.
    Red { w: u32, h: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub url: String,
    pub shape: Shape,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    /// Backed by the PNG below, not by raw pixels: the GPU copy is the only full-size one.
    /// An animation's first frame.
    pub handle: Handle,
    png: bytes::Bytes,
    pub width: u32,
    pub height: u32,
    /// An animated GIF's frames, already shrunk.
    anim: Option<Arc<Animation>>,
    /// When it was loaded or last drawn moving: animations not drawn moving lately lose their
    /// frames first ([`Images::limit_animations`]).
    drawn: Cell<Instant>,
    /// When an animation lost its frames: drawn moving after that, it is loaded again.
    stopped: Option<Instant>,
    /// Stopped for the budget, with the frames' bytes: loaded again only once they fit, or
    /// reloading it would stop another, and that one this, without end.
    over_budget: Option<usize>,
    /// Let back into the budget with these bytes, its frames still loading: counted as if
    /// moving, so the same room is not given twice.
    reserved: Option<usize>,
}

/// An animated GIF's frames at the drawn size, each with how long it shows. Raw pixels: a frame
/// changes many times a second, and a PNG would be decoded again each time.
#[derive(Debug)]
struct Animation {
    frames: Vec<(Handle, u32)>,
    total_ms: u64,
    bytes: usize,
}

/// Frames one animation may keep; beyond it every other frame goes (each shown twice as long).
const ANIMATION_BYTES: usize = 16 << 20;
const ANIMATION_FRAMES: usize = 24;
/// A Floor picture over [`ANIMATION_BYTES`] gets smaller by this much at a time, down to this
/// longer side, before it loses frames: a GIF a little blurred still moves as it should, one
/// with frames dropped plays like a slideshow.
const SHRINK_STEP: (u32, u32) = (3, 4);
const MIN_SHRUNK_SIDE: u32 = 64;
/// Picker previews (at most this many pixels across) keep fewer: a page holds dozens.
const PREVIEW_SIDE: u32 = 200;
const PREVIEW_FRAMES: usize = 10;
/// All animations' frames together; over it the least recently drawn moving stand still.
const ANIMATIONS_BUDGET: usize = 64 << 20;
/// An animation not drawn moving for this long (a chat row drawn still, a preview scrolled out
/// of the picker) keeps only its first frame.
const KEEP_STILL_FRAMES: Duration = Duration::from_secs(10);
/// A GIF's frames are composited at its full canvas before shrinking: larger canvases, or more
/// pixels composited than this, keep only what was decoded so far.
const MAX_GIF_CANVAS: u64 = 4096 * 4096;
const MAX_GIF_PIXELS: u64 = 160 << 20;
/// Browsers show GIF frames with no or a tiny delay for this long.
const DEFAULT_FRAME_MS: u32 = 100;

fn recent(at: &Cell<Option<Instant>>, now: Instant) -> bool {
    at.get()
        .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1))
}

/// Every animation runs on one clock, so a GIF shown twice plays in step.
fn animation_clock() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

impl Loaded {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn is_animated(&self) -> bool {
        self.anim.is_some()
    }

    /// An animation, moving or stopped for the budget (it then keeps its first frame): only
    /// animations are held without a PNG. Unlike [`Loaded::is_animated`] it stays the same
    /// while the frames are dropped and loaded again, so the Floor's cache need not follow.
    pub fn was_animated(&self) -> bool {
        self.png.is_empty()
    }

    /// What to draw now: the current frame of an animation, the picture otherwise.
    fn frame(&self) -> &Handle {
        self.frame_at(Instant::now())
    }

    /// When the frame on show next changes, for a redraw just then; `None` for a still.
    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        let a = self
            .anim
            .as_deref()
            .filter(|a| a.total_ms > 0 && a.frames.len() > 1)?;
        let t = now.saturating_duration_since(animation_clock()).as_millis() as u64 % a.total_ms;
        let mut end = 0;
        for (_, ms) in &a.frames {
            end += u64::from(*ms);
            if t < end {
                break;
            }
        }
        // `t` is rounded down, so this is at or just after the change.
        Some(now + Duration::from_millis(end.max(t + 1) - t))
    }

    fn frame_at(&self, now: Instant) -> &Handle {
        let Some(a) = self.anim.as_deref().filter(|a| a.total_ms > 0) else {
            return &self.handle;
        };
        let mut t =
            now.saturating_duration_since(animation_clock()).as_millis() as u64 % a.total_ms;
        for (handle, ms) in &a.frames {
            if t < u64::from(*ms) {
                return handle;
            }
            t -= u64::from(*ms);
        }
        &self.handle
    }

    /// Pixels it holds in memory.
    fn cost(&self) -> usize {
        self.width as usize * self.height as usize * 4 + self.anim_bytes()
    }

    fn anim_bytes(&self) -> usize {
        self.anim.as_ref().map_or(0, |a| a.bytes)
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
/// Earlier avatar corners whose textures are kept as stand-ins (see [`Images::avatar`]).
const RETIRED_CORNERS: usize = 2;

pub struct Images {
    entries: HashMap<Key, Entry>,
    /// The corner avatar textures are masked with (they are masked when prepared).
    avatar_corner: u8,
    /// Corners avatars were masked with before, the newest last: their textures are drawn
    /// until the current corner's load, so changing the corner never leaves a gap.
    retired_corners: Vec<u8>,
    loader: Loader,
    /// When an animation was last drawn or loaded: while recent, the app redraws for it.
    animated: Cell<Option<Instant>>,
    /// When a Floor animation was last drawn: the Floor redraws for it by itself, at its
    /// frames' own pace; the app only looks after its frames now and then.
    floor_animated: Cell<Option<Instant>>,
    /// A stopped animation was drawn moving: [`Images::missing`] loads its frames again.
    reload: Cell<bool>,
    /// `KUMO_MEM_LOG` is set.
    mem_log: bool,
}

#[derive(Clone)]
pub struct Loader {
    /// `None` when the restricted media client could not be built: pictures and videos are
    /// then not fetched at all, rather than with a client that reaches any address.
    http: Option<reqwest::Client>,
    /// The general client (proxies honoured) for the hosts Kumospace and its services serve
    /// pictures from: the Floor and avatars keep loading on a network that only lets a proxy out.
    trusted: reqwest::Client,
    dir: PathBuf,
    /// Downloads in flight.
    permits: Arc<Semaphore>,
    /// Decodes in flight: a camera photo decodes to tens of MB before it is shrunk.
    decoders: Arc<Semaphore>,
    /// Video previews in flight, from the first read to the decoded frame.
    videos: Arc<Semaphore>,
}

impl Images {
    pub fn new(http: reqwest::Client, dir: PathBuf) -> Self {
        Self {
            entries: HashMap::new(),
            avatar_corner: crate::look::AvatarLook::official().resolve().corner_pct(),
            retired_corners: Vec::new(),
            animated: Cell::new(None),
            floor_animated: Cell::new(None),
            reload: Cell::new(false),
            loader: Loader {
                #[cfg(not(target_arch = "wasm32"))]
                http: media_client().ok(),
                #[cfg(target_arch = "wasm32")]
                http: Some(http.clone()),
                trusted: http,
                dir,
                // A Floor is a couple of hundred sprites: on a first visit they are all fetched
                // and decoded before it shows (see `App::check_floor_ready`).
                permits: Arc::new(Semaphore::new(16)),
                decoders: Arc::new(Semaphore::new(
                    std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 6)),
                )),
                videos: Arc::new(Semaphore::new(2)),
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

    /// Given up on (it could not be fetched or decoded).
    pub fn failed(&self, url: &str, shape: Shape) -> bool {
        matches!(
            self.entries.get(&Key {
                url: url.to_string(),
                shape,
            }),
            Some(Entry::Failed(_))
        )
    }

    /// Loaded or given up on: nothing more will come for it.
    pub fn settled(&self, key: &Key) -> bool {
        matches!(
            self.entries.get(key),
            Some(Entry::Ready(..) | Entry::Failed(_))
        )
    }

    /// What to draw now for an image that moves where it is shown (others draw `handle`): an
    /// animation's current frame, which keeps the GIF tick going ([`Images::animating`]).
    /// A stopped animation keeps the tick going too, so the next tick asks for its frames.
    pub fn moving<'a>(&self, l: &'a Loaded) -> &'a Handle {
        self.drawn_moving(l, &self.animated)
    }

    /// As [`Images::moving`], for the Floor, which schedules its own redraws
    /// ([`Loaded::next_change`]): it keeps only the slow tick going
    /// ([`Images::floor_animating`]).
    pub fn moving_on_floor<'a>(&self, l: &'a Loaded) -> &'a Handle {
        self.drawn_moving(l, &self.floor_animated)
    }

    fn drawn_moving<'a>(&self, l: &'a Loaded, mark: &Cell<Option<Instant>>) -> &'a Handle {
        if l.is_animated() || l.stopped.is_some() {
            let now = Instant::now();
            l.drawn.set(now);
            mark.set(Some(now));
            if l.stopped.is_some() && l.over_budget.is_none() {
                self.reload.set(true);
            }
        }
        l.frame()
    }

    /// Whether a stopped animation was drawn moving since the last call: then the app asks
    /// for its images again ([`Images::missing`] reloads it).
    pub fn take_reload(&self) -> bool {
        self.reload.replace(false)
    }

    /// Forgets the previews of unsent files no longer attached: each attachment has a link of
    /// its own, so they would never be asked for again (a load still running finishes unkept).
    pub fn drop_pending_except(&mut self, keep: &std::collections::HashSet<&str>) {
        self.entries
            .retain(|k, _| !crate::composer::is_pending(&k.url) || keep.contains(k.url.as_str()));
    }

    /// Drops every image prepared as `shape` (the GIF picker's previews once it closes).
    pub fn drop_shape(&mut self, shape: Shape) {
        self.entries.retain(|k, _| k.shape != shape);
    }

    /// Whether an animation was on screen lately, so frames should keep coming.
    pub fn animating(&self, now: Instant) -> bool {
        recent(&self.animated, now)
    }

    /// Whether a Floor animation was on screen lately: its frames are looked after (loaded
    /// again, or at another size after a zoom), though the Floor redraws by itself.
    pub fn floor_animating(&self, now: Instant) -> bool {
        recent(&self.floor_animated, now)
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
            match self.entries.get_mut(&key) {
                Some(Entry::Ready(l, used)) => {
                    used.set(now);
                    // Kept as a still picture until the frames are in.
                    if l.over_budget.is_none() && l.stopped.is_some_and(|at| l.drawn.get() > at) {
                        l.stopped = None;
                        out.push(key);
                    }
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
        self.limit_animations(now);
        let cost = Loaded::cost;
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

    /// Stops the animations not drawn moving for [`KEEP_STILL_FRAMES`], then the least recently
    /// drawn moving while all frames exceed [`ANIMATIONS_BUDGET`]: they keep their first frame.
    fn limit_animations(&mut self, now: Instant) {
        let mut animated: Vec<&mut Loaded> = Vec::new();
        let mut waiting: Vec<&mut Loaded> = Vec::new();
        let mut reserved = 0;
        for e in self.entries.values_mut() {
            let Entry::Ready(l, _) = e else { continue };
            if l.anim.is_some() {
                if now.saturating_duration_since(l.drawn.get()) >= KEEP_STILL_FRAMES {
                    l.anim = None;
                    l.stopped = Some(now);
                    l.over_budget = None;
                } else {
                    animated.push(l);
                }
            } else if l.over_budget.is_some() {
                waiting.push(l);
            } else if let Some(bytes) = l.reserved {
                if now.saturating_duration_since(l.drawn.get()) >= KEEP_STILL_FRAMES {
                    l.reserved = None;
                } else {
                    reserved += bytes;
                }
            }
        }
        let mut total: usize = animated.iter().map(|l| l.anim_bytes()).sum::<usize>() + reserved;
        if total > ANIMATIONS_BUDGET {
            animated.sort_by_key(|l| l.drawn.get());
            for l in animated {
                if total <= ANIMATIONS_BUDGET {
                    break;
                }
                let bytes = l.anim_bytes();
                total -= bytes;
                l.anim = None;
                l.stopped = Some(now);
                l.over_budget = Some(bytes);
            }
            return;
        }
        // Room again: the most recently drawn of those stopped for the budget may load again.
        waiting.sort_by_key(|l| std::cmp::Reverse(l.drawn.get()));
        for l in waiting {
            let bytes = l.over_budget.unwrap_or(0);
            if total + bytes <= ANIMATIONS_BUDGET {
                total += bytes;
                l.over_budget = None;
                l.reserved = Some(bytes);
            }
        }
    }

    /// The key of an avatar's texture, masked with the current corner.
    pub fn avatar_key(&self, url: &str, size: u32) -> Key {
        Key {
            url: url.to_string(),
            shape: Shape::Avatar {
                size,
                corner: self.avatar_corner,
            },
        }
    }

    /// An avatar's texture and the corner it is masked with: the current corner's, or while
    /// that one loads, the newest earlier one's.
    pub fn avatar(&self, url: &str, size: u32) -> Option<(&Loaded, u8)> {
        std::iter::once(self.avatar_corner)
            .chain(self.retired_corners.iter().rev().copied())
            .find_map(|corner| {
                self.get(url, Shape::Avatar { size, corner })
                    .map(|l| (l, corner))
            })
    }

    /// Masks avatars with `corner` from now on; true when it changed. The textures masked
    /// with the corner before stay, drawn until the new ones load ([`Images::finish`] drops
    /// them then); only the last [`RETIRED_CORNERS`] corners' stay.
    pub fn set_avatar_corner(&mut self, corner: u8) -> bool {
        let old = self.avatar_corner;
        if corner == old {
            return false;
        }
        self.avatar_corner = corner;
        self.retired_corners.retain(|&c| c != corner && c != old);
        self.retired_corners.push(old);
        while self.retired_corners.len() > RETIRED_CORNERS {
            let gone = self.retired_corners.remove(0);
            self.entries
                .retain(|k, _| !matches!(k.shape, Shape::Avatar { corner: c, .. } if c == gone));
        }
        let left: std::collections::HashSet<u8> = self
            .entries
            .keys()
            .filter_map(|k| match k.shape {
                Shape::Avatar { corner: c, .. } => Some(c),
                _ => None,
            })
            .collect();
        self.retired_corners.retain(|c| left.contains(c));
        true
    }

    /// Whether an avatar texture that finished loading is kept: the current corner's always;
    /// an earlier corner's only as a stand-in, while the current one is not ready. A current
    /// one makes the stand-ins for its picture go.
    fn keep_avatar(&mut self, key: &Key, ok: bool) -> bool {
        let Shape::Avatar { size, corner } = key.shape else {
            return true;
        };
        let at = |corner| Key {
            url: key.url.clone(),
            shape: Shape::Avatar { size, corner },
        };
        if corner == self.avatar_corner {
            if ok {
                for c in self.retired_corners.clone() {
                    self.entries.remove(&at(c));
                }
            }
            return true;
        }
        let current_ready = matches!(
            self.entries.get(&at(self.avatar_corner)),
            Some(Entry::Ready(..))
        );
        if !ok || current_ready || !self.retired_corners.contains(&corner) {
            self.entries.remove(key);
            return false;
        }
        true
    }

    pub fn loader(&self) -> Loader {
        self.loader.clone()
    }

    pub fn finish(&mut self, key: Key, result: Result<Loaded, String>) {
        // Dropped while it loaded (`drop_shape`).
        if !self.entries.contains_key(&key) {
            return;
        }
        if !self.keep_avatar(&key, result.is_ok()) {
            return;
        }
        let now = Instant::now();
        let entry = match result {
            Ok(l) => {
                l.drawn.set(now);
                Entry::Ready(l, Cell::new(now))
            }
            // A stopped animation whose frames did not load again stays a still picture, its
            // room given back.
            Err(_) if matches!(self.entries.get(&key), Some(Entry::Ready(..))) => {
                if let Some(Entry::Ready(l, _)) = self.entries.get_mut(&key) {
                    l.reserved = None;
                }
                return;
            }
            Err(_) => Entry::Failed(now),
        };
        self.entries.insert(key, entry);
        self.limit_animations(now);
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
        // What they take on the GPU once drawn: RGBA, 4 bytes a pixel. iced keeps pictures of
        // 2 MB or more as textures of their own, outside its atlas pages.
        let (mut decoded, mut large): (usize, Vec<(usize, u32, u32, &str)>) = (0, Vec::new());
        for (k, e) in &self.entries {
            if let Entry::Ready(l, _) = e {
                let b = l.width as usize * l.height as usize * 4;
                decoded += b;
                if b >= 2_000_000 {
                    let tail = k.url.rsplit('/').next().unwrap_or(&k.url);
                    large.push((b, l.width, l.height, tail));
                }
            }
        }
        large.sort_by_key(|l| std::cmp::Reverse(l.0));
        let large_total: usize = large.iter().map(|l| l.0).sum();
        let biggest: Vec<String> = large
            .iter()
            .take(4)
            .map(|(b, w, h, tail)| {
                format!("{w}×{h} {:.1} MB {}", *b as f64 / 1e6, ellipsize(tail, 40))
            })
            .collect();
        for (k, e) in &self.entries {
            match e {
                Entry::Ready(l, _) => {
                    let b = l.png.len() + l.anim.as_ref().map_or(0, |a| a.bytes);
                    match k.shape {
                        Shape::Avatar { .. } => {
                            avatars += 1;
                            avatar_bytes += b;
                        }
                        Shape::Fit { .. }
                        | Shape::Animated { .. }
                        | Shape::Picture { .. }
                        | Shape::Video { .. }
                        | Shape::Red { .. } => {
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
            "images (PNG in memory): {avatars} avatars {:.1} MB, {fits} sprites/photos {:.1} MB, {failed} failed; decoded {:.1} MB, {} of 2 MB or more {:.1} MB{}",
            avatar_bytes as f64 / 1e6,
            fit_bytes as f64 / 1e6,
            decoded as f64 / 1e6,
            large.len(),
            large_total as f64 / 1e6,
            if biggest.is_empty() {
                String::new()
            } else {
                format!(" ({})", biggest.join(", "))
            }
        )
    }
}

fn ellipsize(s: &str, max: usize) -> std::borrow::Cow<'_, str> {
    crate::ui::map::ellipsize(s, max)
}

impl Loader {
    pub async fn load(self, key: Key) -> Result<Loaded, String> {
        if !fetchable(&key.url) {
            return Err("not an https link to a public host".into());
        }
        prune_once(&self.dir);
        // The prepared (shrunk, masked) image is cached as a small PNG: later launches never
        // decode the original again.
        let prepared = self.dir.join(prepared_name(&key.url, key.shape));
        if let Shape::Video { .. } = key.shape {
            return self.video(key, prepared).await;
        }
        if let Some(png) = cache_read(&prepared).await
            && let Some(loaded) = from_png(png)
        {
            return Ok(loaded);
        }
        // Held until the decode ends, so at most as many downloaded originals as permits wait
        // for a decoder, whatever the number of loads asked for.
        let _download = self.permits.acquire().await.map_err(|e| e.to_string())?;
        let bytes = self.bytes(&key.url).await?;
        let _decode = self.decoders.acquire().await.map_err(|e| e.to_string())?;
        let shape = key.shape;
        let loaded = crate::os::blocking(move || prepare(&bytes, shape)).await??;
        // A prepared PNG holds one frame: animations are prepared from the download each time.
        if !loaded.is_animated() {
            cache_write(&self.dir, &prepared, &loaded.png).await;
        }
        Ok(loaded)
    }

    /// The preview of a file attached and not sent yet ([`crate::composer::Attached`]).
    pub async fn load_pending(
        self,
        key: Key,
        file: Arc<kumo_core::chat::Attachment>,
    ) -> Result<Loaded, String> {
        let _decode = self.decoders.acquire().await.map_err(|e| e.to_string())?;
        let shape = key.shape;
        crate::os::blocking(move || {
            if crate::composer::is_video(&file) {
                shrink(crate::video_preview::first_frame(&file.data)?.0, shape)
            } else {
                prepare(&file.data, shape)
            }
        })
        .await?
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
        // Held until the decode ends, so at most two key frames are in memory at once.
        let _video = self.videos.acquire().await.map_err(|e| e.to_string())?;
        let found = {
            let _download = self.permits.acquire().await.map_err(|e| e.to_string())?;
            match self.client_for(&key.url) {
                Some(http) => crate::video_preview::fetch_key_frame(http, &key.url).await,
                None => Err(crate::video_preview::Miss::Now(NO_MEDIA_CLIENT.into())),
            }
        };
        let frame = match found {
            Ok(f) => f,
            Err(crate::video_preview::Miss::Now(e)) => return Err(e),
            Err(crate::video_preview::Miss::Never(e)) => {
                cache_write(&self.dir, &none, b"").await;
                return Err(e);
            }
        };
        let _decode = self.decoders.acquire().await.map_err(|e| e.to_string())?;
        let shape = key.shape;
        let result = crate::os::blocking(move || {
            let (frame, ms) = frame.decode()?;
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

    fn client_for(&self, url: &str) -> Option<&reqwest::Client> {
        if url::Url::parse(url).is_ok_and(|u| u.host_str().is_some_and(trusted_host)) {
            Some(&self.trusted)
        } else {
            self.http.as_ref()
        }
    }

    /// A furniture sound (a sound effect, music): links come from the server and the Floor's
    /// editors, so they are fetched as pictures are (https to a public host, see [`fetchable`])
    /// and kept beside them by link. Returns the kept file.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn audio(self, url: String) -> Result<PathBuf, String> {
        if !fetchable(&url) {
            return Err("not an https link to a public host".into());
        }
        prune_once(&self.dir);
        let path = self.raw_path(&url);
        if tokio::fs::metadata(&path).await.is_ok_and(|m| m.len() > 0) {
            return Ok(path);
        }
        let _download = self.permits.acquire().await.map_err(|e| e.to_string())?;
        self.bytes(&url).await?;
        if tokio::fs::metadata(&path).await.is_ok() {
            Ok(path)
        } else {
            Err("could not keep the file".into())
        }
    }

    /// A chat video kept as a file named `.ext` for the system's player (`ext` is one of
    /// [`crate::video_preview::player_extension`]'s, never the sender's).
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub async fn video_file(self, url: String, ext: &'static str) -> Result<PathBuf, String> {
        if !fetchable(&url) {
            return Err("not an https link to a public host".into());
        }
        prune_once(&self.dir);
        let path = self.raw_path(&url).with_extension(ext);
        if tokio::fs::metadata(&path).await.is_ok_and(|m| m.len() > 0) {
            return Ok(path);
        }
        let _download = self.permits.acquire().await.map_err(|e| e.to_string())?;
        let http = self.client_for(&url).ok_or(NO_MEDIA_CLIENT)?;
        let response = http.get(&url).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let limit = kumo_core::chat::VIDEO_MAX_BYTES as usize * 2;
        let bytes = kumo_core::http::body_up_to(response, limit)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("too big")?;
        cache_write(&self.dir, &path, &bytes).await;
        if tokio::fs::metadata(&path).await.is_ok() {
            Ok(path)
        } else {
            Err("could not keep the file".into())
        }
    }

    /// A chat attachment's bytes, whole, for its menu's Copy and Download (a picture already
    /// downloaded comes from the cache).
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn attachment(self, url: String) -> Result<Vec<u8>, String> {
        if let Some(bytes) = crate::demo::picture(&url) {
            return Ok(bytes);
        }
        if !fetchable(&url) {
            return Err("not an https link to a public host".into());
        }
        if let Some(bytes) = cache_read(&self.raw_path(&url)).await
            && !bytes.is_empty()
        {
            return Ok(bytes);
        }
        // Without the link: it carries the session's file key, and errors are shown.
        let quiet = |e: reqwest::Error| e.without_url().to_string();
        let http = self.client_for(&url).ok_or(NO_MEDIA_CLIENT)?;
        let response = http.get(&url).send().await.map_err(quiet)?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_ATTACHMENT_BYTES as u64)
        {
            return Err("the file is too big".into());
        }
        kumo_core::http::body_up_to(response, MAX_ATTACHMENT_BYTES)
            .await
            .map_err(quiet)?
            .ok_or_else(|| "the file is too big".into())
    }

    fn raw_path(&self, url: &str) -> PathBuf {
        self.dir.join(format!("{:016x}", fnv1a(&cache_key(url))))
    }

    async fn bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        if let Some(bytes) = crate::demo::picture(url) {
            return Ok(bytes);
        }
        let path = self.raw_path(url);
        if let Some(bytes) = cache_read(&path).await {
            return Ok(bytes);
        }
        let http = self.client_for(url).ok_or(NO_MEDIA_CLIENT)?;
        let response = http.get(url).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_IMAGE_BYTES as u64)
        {
            return Err("too big".into());
        }
        let bytes = kumo_core::http::body_up_to(response, MAX_IMAGE_BYTES)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("too big")?;
        cache_write(&self.dir, &path, &bytes).await;
        Ok(bytes)
    }
}

/// Each shape has its own prepared file: a GIF's still kept under `Fit`'s name would never move.
fn prepared_name(url: &str, shape: Shape) -> String {
    format!(
        "p{:016x}",
        fnv1a(&format!("{}|{:?}", cache_key(url), shape))
    )
}

/// An image file read at most.
const MAX_IMAGE_BYTES: usize = 32 << 20;
/// The largest attachment Copy and Download keep in memory.
#[cfg(not(target_arch = "wasm32"))]
const MAX_ATTACHMENT_BYTES: usize = 512 << 20;

/// Whether `url` may be fetched: any member can put an image link in a message, and it is
/// fetched as soon as the message shows, so only https to a named or public host (a name that
/// resolves to a private address is not caught here).
pub(crate) fn fetchable(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| fetchable_url(&u))
}

fn fetchable_url(u: &url::Url) -> bool {
    if u.scheme() != "https" {
        return false;
    }
    match u.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d != "localhost" && !d.ends_with(".localhost") && !d.ends_with(".local")
        }
        Some(url::Host::Ipv4(ip)) => public_ip(ip.into()),
        Some(url::Host::Ipv6(ip)) => public_ip(ip.into()),
        None => false,
    }
}

/// Redirects a picture or video link may take: as many as a browser would, each one to where
/// the link itself could have pointed (a public https host).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const MAX_REDIRECTS: usize = 5;

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const NO_MEDIA_CLIENT: &str = "pictures are off: the media client could not be set up";

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn may_follow(to: &url::Url, redirects_so_far: usize) -> bool {
    redirects_so_far < MAX_REDIRECTS && fetchable_url(to)
}

/// The client pictures and videos are fetched with: a link in a message must not reach this
/// computer or its network, by an address, a redirect, or a name that resolves there.
#[cfg(not(target_arch = "wasm32"))]
pub fn media_client() -> Result<reqwest::Client, String> {
    struct PublicOnly;
    impl reqwest::dns::Resolve for PublicOnly {
        fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
            let host = name.as_str().to_string();
            Box::pin(async move {
                let addrs = tokio::task::spawn_blocking(move || {
                    use std::net::ToSocketAddrs;
                    (host.as_str(), 0).to_socket_addrs()
                })
                .await??;
                let public: Vec<_> = addrs.filter(|a| public_ip(a.ip())).collect();
                if public.is_empty() {
                    return Err("the host is on this computer or its network".into());
                }
                Ok(Box::new(public.into_iter()) as reqwest::dns::Addrs)
            })
        }
    }
    kumo_core::http::build_http_client_with(|b| {
        // Direct only: through a proxy the picture's host would be resolved by the proxy, out of
        // this resolver's reach. On a network that only lets a proxy out, remote pictures fail.
        b.no_proxy()
            .dns_resolver(std::sync::Arc::new(PublicOnly))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if may_follow(attempt.url(), attempt.previous().len()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
    })
    .map_err(|e| e.to_string())
}

/// Hosts Kumospace and the services it uses serve pictures from (Floor art, avatars, chat
/// files, GIFs): they cannot be pointed at this computer's network by a message.
fn trusted_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    [
        "kumospace.com",
        "sendbird.com",
        "giphy.com",
        "googleusercontent.com",
        "gravatar.com",
    ]
    .iter()
    .any(|d| under(d))
        || matches!(
            host.as_str(),
            "firebasestorage.googleapis.com" | "storage.googleapis.com"
        )
}

fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    match ip {
        IpAddr::V4(v4) => {
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                // 100.64/10 (carrier NAT) and 240/4 (reserved).
                || v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64
                || v4.octets()[0] >= 240)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            // NAT64 (64:ff9b::/96) and 6to4 (2002::/16) carry an IPv4 address inside.
            let embedded = if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
                Some(Ipv4Addr::new(
                    (s[6] >> 8) as u8,
                    s[6] as u8,
                    (s[7] >> 8) as u8,
                    s[7] as u8,
                ))
            } else if s[0] == 0x2002 {
                Some(Ipv4Addr::new(
                    (s[1] >> 8) as u8,
                    s[1] as u8,
                    (s[2] >> 8) as u8,
                    s[2] as u8,
                ))
            } else {
                v6.to_ipv4_mapped()
            };
            match embedded {
                Some(v4) => public_ip(v4.into()),
                None => {
                    !(v6.is_loopback()
                        || v6.is_unspecified()
                        || v6.is_multicast()
                        || s[0] & 0xfe00 == 0xfc00
                        || s[0] & 0xffc0 == 0xfe80
                        // Site-local, long deprecated but still routed on some networks.
                        || s[0] & 0xffc0 == 0xfec0)
                }
            }
        }
    }
}

/// The disk cache is kept under [`DISK_BUDGET`]: once a launch, `.part` leftovers go, and when
/// it is over the budget the files used longest ago go until it is down to three quarters of it
/// (a read marks a file used).
#[cfg(not(target_arch = "wasm32"))]
const DISK_BUDGET: u64 = 512 << 20;

#[cfg(not(target_arch = "wasm32"))]
fn prune_once(dir: &std::path::Path) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !DONE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let dir = dir.to_path_buf();
        std::thread::spawn(move || prune(&dir, DISK_BUDGET, std::time::SystemTime::now()));
    }
}

#[cfg(target_arch = "wasm32")]
fn prune_once(_: &std::path::Path) {}

/// A `.part` this young may be a download being written now.
#[cfg(not(target_arch = "wasm32"))]
const PART_IN_USE: Duration = Duration::from_secs(60);

#[cfg(not(target_arch = "wasm32"))]
fn prune(dir: &std::path::Path, budget: u64, now: std::time::SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(bool, std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            let path = e.path();
            let kept = path.extension().is_none_or(|x| x != "part");
            Some((kept, meta.modified().ok()?, meta.len(), path))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.2).sum();
    let over = total > budget;
    files.sort();
    for (kept, modified, len, path) in files {
        if kept && (!over || total <= budget / 4 * 3) {
            break;
        }
        let in_use = now
            .duration_since(modified)
            .map_or(true, |age| age < PART_IN_USE);
        if !kept && in_use {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// Marks a cached file used, so [`prune`] keeps it over ones not read for longer.
#[cfg(not(target_arch = "wasm32"))]
fn touch(path: &std::path::Path) {
    if let Ok(f) = std::fs::File::options().write(true).open(path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// The disk cache. The browser has none here: it keeps the downloads in its own HTTP cache,
/// and the prepared images live in memory for the page's lifetime.
#[cfg(not(target_arch = "wasm32"))]
async fn cache_read(path: &std::path::Path) -> Option<Vec<u8>> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || touch(&path));
    Some(bytes)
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
        Shape::Fit { w, h }
        | Shape::Animated { w, h }
        | Shape::Picture { w, h }
        | Shape::Video { w, h }
        | Shape::Red { w, h } => (w, h),
        Shape::Avatar { size, .. } => (size, size),
    };
    let keep = match shape {
        Shape::Animated { w, h } if w.max(h) <= PREVIEW_SIDE => Some(Keep::Frames(PREVIEW_FRAMES)),
        Shape::Animated { .. } => Some(Keep::Frames(ANIMATION_FRAMES)),
        Shape::Picture { .. } => Some(Keep::Every),
        Shape::Fit { .. } | Shape::Avatar { .. } | Shape::Video { .. } | Shape::Red { .. } => None,
    };
    if let Some(keep) = keep
        && image::guess_format(bytes).ok() == Some(image::ImageFormat::Gif)
        && let Some(loaded) = animation(bytes, want.0, want.1, keep)
    {
        return Ok(loaded);
    }
    shrink(decode_scaled(bytes, want)?, shape)
}

/// Shrinks (or masks) decoded pixels to `shape` and keeps them as a PNG.
fn shrink(img: image::RgbaImage, shape: Shape) -> Result<Loaded, String> {
    use image::imageops;
    let rgba = match shape {
        Shape::Fit { w, h }
        | Shape::Animated { w, h }
        | Shape::Picture { w, h }
        | Shape::Video { w, h } => fit(img, w, h),
        Shape::Red { w, h } => {
            let mut red = fit(img, w, h);
            for p in red.pixels_mut() {
                p.0[1] = 0;
                p.0[2] = 0;
            }
            red
        }
        Shape::Avatar { size, corner } => {
            let (iw, ih) = img.dimensions();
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
        anim: None,
        drawn: Cell::new(Instant::now()),
        stopped: None,
        over_budget: None,
        reserved: None,
    })
}

/// Shrinks to fit within `w × h`, keeping the aspect ratio; never enlarges.
fn fit(img: image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
    let (iw, ih) = img.dimensions();
    let (w, h) = (w.max(1), h.max(1));
    if iw > w || ih > h {
        let scale = (f64::from(w) / f64::from(iw)).min(f64::from(h) / f64::from(ih));
        let tw = ((f64::from(iw) * scale).round() as u32).max(1);
        let th = ((f64::from(ih) * scale).round() as u32).max(1);
        image::imageops::thumbnail(&img, tw, th)
    } else {
        img
    }
}

/// How much of an animation is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keep {
    /// At most this many frames' worth at the drawn size: beyond it every other frame goes.
    Frames(usize),
    /// Every frame within [`ANIMATION_BYTES`]: the frames get smaller first (to
    /// [`MIN_SHRUNK_SIDE`]), and only then does every other frame go.
    Every,
}

/// The next smaller size for [`Keep::Every`], if it may still shrink.
fn smaller((w, h): (u32, u32)) -> Option<(u32, u32)> {
    let (n, d) = SHRINK_STEP;
    let (sw, sh) = ((w * n / d).max(1), (h * n / d).max(1));
    (sw.max(sh) >= MIN_SHRUNK_SIDE && (sw, sh) != (w, h)).then_some((sw, sh))
}

/// An animated GIF's frames, each shrunk as soon as it is decoded so the full-size frames never
/// pile up, as much as `keep` allows. `None` for a single frame (drawn as a plain picture) or a
/// broken file.
fn animation(bytes: &[u8], w: u32, h: u32, keep: Keep) -> Option<Loaded> {
    use image::AnimationDecoder;
    use image::ImageDecoder;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (cw, ch) = decoder.dimensions();
    let canvas = u64::from(cw) * u64::from(ch);
    if canvas > MAX_GIF_CANVAS {
        return None;
    }
    let cap = match keep {
        Keep::Frames(n) => (w as usize * h as usize * 4 * n).min(ANIMATION_BYTES),
        Keep::Every => ANIMATION_BYTES,
    };
    let mut frames: Vec<(image::RgbaImage, u32)> = Vec::new();
    let (mut bytes_kept, mut step, mut seen) = (0usize, 1usize, 0usize);
    let mut carried = 0u32;
    for frame in decoder.into_frames() {
        if (seen as u64 + 1).saturating_mul(canvas) > MAX_GIF_PIXELS {
            break;
        }
        let frame = frame.ok()?;
        let (n, d) = frame.delay().numer_denom_ms();
        let ms = n.checked_div(d).unwrap_or(0);
        let ms = if ms < 20 { DEFAULT_FRAME_MS } else { ms };
        seen += 1;
        if (seen - 1) % step != 0 {
            if let Some(last) = frames.last_mut() {
                last.1 = last.1.saturating_add(ms);
            } else {
                carried = carried.saturating_add(ms);
            }
            continue;
        }
        let img = match frames.first().map(|(f, _)| f.dimensions()) {
            // Once shrunk, later frames take the first one's size.
            Some((fw, fh)) => {
                let img = frame.into_buffer();
                if img.dimensions() == (fw, fh) {
                    img
                } else {
                    image::imageops::thumbnail(&img, fw, fh)
                }
            }
            None => fit(frame.into_buffer(), w, h),
        };
        bytes_kept += img.len();
        frames.push((img, ms.saturating_add(std::mem::take(&mut carried))));
        while bytes_kept > cap && frames.len() > 1 {
            match smaller(frames[0].0.dimensions()).filter(|_| keep == Keep::Every) {
                Some((sw, sh)) => {
                    for (img, _) in &mut frames {
                        *img = image::imageops::thumbnail(img, sw, sh);
                    }
                }
                None => {
                    let mut halved = Vec::with_capacity(frames.len() / 2 + 1);
                    let mut it = frames.into_iter();
                    while let Some((img, ms)) = it.next() {
                        let extra = it.next().map_or(0, |(_, m)| m);
                        halved.push((img, ms.saturating_add(extra)));
                    }
                    frames = halved;
                    step *= 2;
                }
            }
            bytes_kept = frames.iter().map(|(i, _)| i.len()).sum();
        }
    }
    if frames.len() < 2 {
        return None;
    }
    let (width, height) = frames[0].0.dimensions();
    let total_ms = frames.iter().map(|(_, ms)| u64::from(*ms)).sum();
    let frames: Vec<(Handle, u32)> = frames
        .into_iter()
        .map(|(img, ms)| {
            let (fw, fh) = img.dimensions();
            (Handle::from_rgba(fw, fh, img.into_raw()), ms)
        })
        .collect();
    Some(Loaded {
        handle: frames[0].0.clone(),
        png: bytes::Bytes::new(),
        width,
        height,
        anim: Some(Arc::new(Animation {
            frames,
            total_ms,
            bytes: bytes_kept,
        })),
        drawn: Cell::new(Instant::now()),
        stopped: None,
        over_budget: None,
        reserved: None,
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
        anim: None,
        drawn: Cell::new(Instant::now()),
        stopped: None,
        over_budget: None,
        reserved: None,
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
    match image::load_from_memory(bytes) {
        Ok(img) => Ok(img.into_rgba8()),
        // HEIC (iPhone photos) and the rest the image crate cannot read: macOS can.
        #[cfg(target_os = "macos")]
        Err(e) => crate::imageio::decode(bytes, want.0.max(want.1)).ok_or_else(|| e.to_string()),
        #[cfg(not(target_os = "macos"))]
        Err(e) => Err(e.to_string()),
    }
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

    /// A `w × h` GIF of `frames` frames, each shown `delay_cs` hundredths of a second.
    fn gif(w: u16, h: u16, frames: u8, delay_cs: u16) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
            for i in 0..frames {
                let px = image::RgbaImage::from_pixel(
                    u32::from(w),
                    u32::from(h),
                    image::Rgba([i.wrapping_mul(40), 0, 0, 255]),
                );
                let delay = image::Delay::from_numer_denom_ms(u32::from(delay_cs) * 10, 1);
                enc.encode_frame(image::Frame::from_parts(px, 0, 0, delay))
                    .unwrap();
            }
        }
        out
    }

    #[test]
    fn chat_gifs_move_and_floor_gifs_stay_still() {
        let bytes = gif(64, 32, 3, 5);
        let moving = prepare(&bytes, Shape::Animated { w: 32, h: 32 }).unwrap();
        assert!(moving.is_animated());
        assert_eq!(moving.size(), (32, 16), "frames are shrunk to fit");
        let a = moving.anim.as_ref().unwrap();
        assert_eq!(a.frames.len(), 3);
        assert_eq!(a.total_ms, 150);
        // The frame on show follows the clock.
        let start = animation_clock();
        let at = |ms| moving.frame_at(start + Duration::from_millis(ms)).id();
        assert_eq!(at(10), a.frames[0].0.id());
        assert_eq!(at(60), a.frames[1].0.id());
        assert_eq!(at(110), a.frames[2].0.id());
        assert_eq!(at(160), a.frames[0].0.id(), "it loops");

        let still = prepare(&bytes, Shape::Fit { w: 32, h: 32 }).unwrap();
        assert!(!still.is_animated());
        let single = prepare(&gif(8, 8, 1, 5), Shape::Animated { w: 32, h: 32 }).unwrap();
        assert!(!single.is_animated(), "one frame is a plain picture");
    }

    #[test]
    fn gifs_without_a_delay_play_at_the_browsers_pace() {
        let moving = prepare(&gif(8, 8, 2, 0), Shape::Animated { w: 8, h: 8 }).unwrap();
        assert_eq!(
            moving.anim.unwrap().total_ms,
            2 * u64::from(DEFAULT_FRAME_MS)
        );
    }

    #[test]
    fn long_gifs_keep_every_other_frame_within_the_cap() {
        // 480 × 360 × 4 = 691 KB a frame: 60 frames are 41 MB, over 24 frames' worth.
        let moving = prepare(&gif(480, 360, 60, 4), Shape::Animated { w: 480, h: 360 }).unwrap();
        let a = moving.anim.unwrap();
        let cap = 480 * 360 * 4 * ANIMATION_FRAMES;
        assert!(a.bytes <= cap, "{} bytes", a.bytes);
        assert!(
            (12..=ANIMATION_FRAMES).contains(&a.frames.len()),
            "{} frames",
            a.frames.len()
        );
        assert_eq!(a.total_ms, 60 * 40, "the GIF lasts as long as before");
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
        Images::new(reqwest::Client::new(), std::env::temp_dir())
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
                anim: None,
                drawn: Cell::new(Instant::now()),
                stopped: None,
                over_budget: None,
                reserved: None,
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

    fn tiny() -> Loaded {
        Loaded {
            handle: Handle::from_rgba(1, 1, vec![0; 4]),
            png: bytes::Bytes::new(),
            width: 1,
            height: 1,
            anim: None,
            drawn: Cell::new(Instant::now()),
            stopped: None,
            over_budget: None,
            reserved: None,
        }
    }

    const FACE: &str = "https://x/face.png";

    fn corner_of(images: &Images) -> Option<u8> {
        images.avatar(FACE, 256).map(|(_, c)| c)
    }

    #[test]
    fn a_new_avatar_corner_draws_the_old_texture_until_the_new_one_is_in() {
        let mut images = images();
        let first = images.avatar_key(FACE, 256);
        assert_eq!(
            images.missing([first.clone()]),
            std::slice::from_ref(&first)
        );
        images.finish(first, Ok(tiny()));
        assert_eq!(corner_of(&images), Some(25));

        assert!(images.set_avatar_corner(50));
        assert!(
            !images.set_avatar_corner(50),
            "the same corner changes nothing"
        );
        let second = images.avatar_key(FACE, 256);
        assert_eq!(
            images.missing([second.clone()]),
            std::slice::from_ref(&second)
        );
        assert_eq!(corner_of(&images), Some(25), "no gap while it loads");

        images.finish(second, Ok(tiny()));
        assert_eq!(corner_of(&images), Some(50));
        assert_eq!(images.entries.len(), 1, "the stand-in went");
    }

    #[test]
    fn a_texture_for_an_earlier_corner_that_loads_late_is_not_kept() {
        let mut images = images();
        let old = images.avatar_key(FACE, 256);
        images.missing([old.clone()]);
        images.set_avatar_corner(40);
        let new = images.avatar_key(FACE, 256);
        images.missing([new.clone()]);
        images.finish(new, Ok(tiny()));
        images.finish(old, Ok(tiny()));
        assert_eq!(corner_of(&images), Some(40));
        assert_eq!(images.entries.len(), 1);
        // Still loading the new one: the late old one stands in.
        images.set_avatar_corner(10);
        let newer = images.avatar_key(FACE, 256);
        images.missing([newer.clone()]);
        images.finish(
            Key {
                url: FACE.into(),
                shape: Shape::Avatar {
                    size: 256,
                    corner: 40,
                },
            },
            Ok(tiny()),
        );
        assert_eq!(corner_of(&images), Some(40));
        images.finish(newer.clone(), Err("HTTP 503".into()));
        assert_eq!(
            corner_of(&images),
            Some(40),
            "a failed load keeps the stand-in"
        );
    }

    #[test]
    fn only_the_last_corners_stand_in() {
        let mut images = images();
        for corner in [25, 30, 35, 40] {
            images.set_avatar_corner(corner);
            let k = images.avatar_key(FACE, 256);
            images
                .entries
                .insert(k, Entry::Ready(tiny(), Cell::new(Instant::now())));
        }
        images.set_avatar_corner(45);
        assert_eq!(images.retired_corners, [35, 40]);
        assert_eq!(images.entries.len(), 2, "25 and 30 went");
        assert_eq!(corner_of(&images), Some(40));
        // Back to a corner that is still there: it is current again, and ready.
        images.set_avatar_corner(35);
        assert_eq!(corner_of(&images), Some(35));
        assert_eq!(
            images.retired_corners,
            [40],
            "45 had no textures to stand in with"
        );
    }

    #[test]
    fn only_https_links_to_public_hosts_are_fetched() {
        for ok in [
            "https://media.giphy.com/a.gif",
            "https://8.8.8.8/a.png",
            "https://[::ffff:8.8.8.8]/a.png",
        ] {
            assert!(fetchable(ok), "{ok}");
        }
        for no in [
            "http://media.giphy.com/a.gif",
            "file:///etc/passwd",
            "https://localhost/a.png",
            "https://printer.local/a.png",
            "https://127.0.0.1/a.png",
            "https://10.0.0.5/a.png",
            "https://192.168.1.1/a.png",
            "https://169.254.169.254/latest",
            "https://100.64.0.1/a.png",
            "https://[::1]/a.png",
            "https://[fd00::1]/a.png",
            "https://[::ffff:10.0.0.1]/a.png",
            "https://[::ffff:100.64.0.1]/a.png",
            "https://[::ffff:0.0.0.0]/a.png",
            "https://[::ffff:255.255.255.255]/a.png",
            "not a url",
        ] {
            assert!(!fetchable(no), "{no}");
        }
    }

    #[test]
    fn multicast_reserved_and_embedded_private_addresses_are_not_public() {
        for ip in [
            "224.0.0.1",
            "240.0.0.1",
            "ff02::1",
            "fec0::1",
            "64:ff9b::a00:1",
            "2002:c0a8:101::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
            "2606:4700::1111",
        ] {
            assert!(public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn kumospace_and_its_services_are_trusted_hosts() {
        for h in [
            "assets.kumospace.com",
            "kumospace.com",
            "file-ab12.sendbird.com",
            "media0.giphy.com",
            "lh3.googleusercontent.com",
            "firebasestorage.googleapis.com",
        ] {
            assert!(trusted_host(h), "{h}");
        }
        for h in [
            "evilkumospace.com",
            "kumospace.com.evil.io",
            "googleapis.com",
            "proxy.corp",
        ] {
            assert!(!trusted_host(h), "{h}");
        }
    }

    #[test]
    fn redirects_only_go_where_a_link_could() {
        let url = |s: &str| url::Url::parse(s).unwrap();
        assert!(may_follow(&url("https://cdn.example.com/a.gif"), 0));
        for to in [
            "http://cdn.example.com/a.gif",
            "https://127.0.0.1/a.gif",
            "https://192.168.1.10/a.gif",
            "https://[::1]/a.gif",
            "https://[::ffff:10.0.0.1]/a.gif",
            "https://router.local/a.gif",
            "https://localhost/a.gif",
        ] {
            assert!(!may_follow(&url(to), 0), "{to}");
        }
        assert!(!may_follow(
            &url("https://cdn.example.com/a.gif"),
            MAX_REDIRECTS
        ));
    }

    #[test]
    fn moving_pictures_do_not_take_still_ones_prepared_before() {
        let url = "https://x/a.gif?auth=k";
        assert_ne!(
            prepared_name(url, Shape::Animated { w: 480, h: 360 }),
            prepared_name(url, Shape::Fit { w: 480, h: 360 })
        );
        assert_eq!(
            prepared_name(url, Shape::Animated { w: 480, h: 360 }),
            prepared_name(
                "https://x/a.gif?auth=other",
                Shape::Animated { w: 480, h: 360 }
            ),
            "the session key is not part of the name"
        );
        assert_ne!(
            prepared_name(url, Shape::Video { w: 480, h: 360 }),
            prepared_name(url, Shape::Fit { w: 480, h: 360 })
        );
    }

    /// An 8 MB animation, used and drawn moving at `used`.
    fn animated(frames: usize, used: Instant) -> Entry {
        let bytes = 8 << 20;
        let a = Animation {
            frames: vec![(Handle::from_rgba(1, 1, vec![0; 4]), 40); frames],
            total_ms: 40 * frames as u64,
            bytes,
        };
        Entry::Ready(
            Loaded {
                handle: Handle::from_rgba(1, 1, vec![0; 4]),
                png: bytes::Bytes::new(),
                width: 1,
                height: 1,
                anim: Some(Arc::new(a)),
                drawn: Cell::new(used),
                stopped: None,
                over_budget: None,
                reserved: None,
            },
            Cell::new(used),
        )
    }

    fn is_moving(images: &Images, n: u32) -> bool {
        match &images.entries[&key(n)] {
            Entry::Ready(l, _) => l.is_animated(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn animations_over_their_budget_stand_still_least_recently_drawn_moving_first() {
        let mut images = images();
        let t0 = Instant::now() - Duration::from_secs(1);
        // 8 MB each: ten are over the 64 MB, even though all were drawn just now.
        for n in 0..10u32 {
            let used = t0 + Duration::from_millis(n.into());
            images.entries.insert(key(n), animated(2, used));
        }
        // Building the view marks every row used; only 5 and 6 are drawn moving afterwards.
        for n in 0..10u32 {
            let l = images.get(&key(n).url, key(n).shape).unwrap();
            if n == 5 || n == 6 {
                let _ = images.moving(l);
            }
        }
        images.limit_animations(Instant::now());
        assert!(!is_moving(&images, 0) && !is_moving(&images, 1));
        assert!((2..10).all(|n| is_moving(&images, n)));
        assert_eq!(images.entries.len(), 10, "their first frames stay");
        let later = Instant::now() + Duration::from_millis(1);
        for n in [2, 3, 4, 7, 8, 9] {
            let Entry::Ready(l, _) = &images.entries[&key(n)] else {
                unreachable!()
            };
            l.drawn.set(later - KEEP_STILL_FRAMES);
        }
        images.limit_animations(later);
        assert!(is_moving(&images, 5) && is_moving(&images, 6));
        assert!([2, 3, 4, 7, 8, 9].iter().all(|&n| !is_moving(&images, n)));
    }

    #[test]
    fn gifs_stopped_for_the_budget_wait_for_room_instead_of_taking_turns() {
        let mut images = images();
        let t0 = Instant::now();
        // 8 MB each: ten drawn moving are over the 64 MB.
        for n in 0..10u32 {
            images.entries.insert(key(n), animated(2, t0));
        }
        images.limit_animations(Instant::now());
        let stopped: Vec<u32> = (0..10).filter(|&n| !is_moving(&images, n)).collect();
        assert_eq!(stopped.len(), 2);
        // All are drawn moving again: the stopped ones are not reloaded while there is no room.
        for n in 0..10u32 {
            let l = images.get(&key(n).url, key(n).shape).unwrap();
            let _ = images.moving(l);
        }
        assert!(!images.take_reload());
        assert!(
            images
                .missing_at((0..10).map(key), Instant::now())
                .is_empty()
        );
        // Room again (two others left): one stopped GIF may load once more.
        for n in (0..10).filter(|n| !stopped.contains(n)).take(2) {
            images.entries.remove(&key(n));
        }
        images.limit_animations(Instant::now());
        let l = images
            .get(&key(stopped[0]).url, key(stopped[0]).shape)
            .unwrap();
        let _ = images.moving(l);
        assert!(images.take_reload());
    }

    #[test]
    fn room_given_back_to_one_waiting_gif_is_not_given_twice() {
        let mut images = images();
        let t0 = Instant::now();
        // Ten 8 MB animations: two stop for the 64 MB budget.
        for n in 0..10u32 {
            images.entries.insert(key(n), animated(2, t0));
        }
        images.limit_animations(Instant::now());
        let stopped: Vec<u32> = (0..10).filter(|&n| !is_moving(&images, n)).collect();
        assert_eq!(stopped.len(), 2);
        // One moving GIF leaves: room for exactly one of the two.
        let gone = (0..10).find(|n| !stopped.contains(n)).unwrap();
        images.entries.remove(&key(gone));
        for n in &stopped {
            let l = images.get(&key(*n).url, key(*n).shape).unwrap();
            let _ = images.moving(l);
        }
        images.limit_animations(Instant::now());
        images.limit_animations(Instant::now());
        let asked = images.missing_at(stopped.iter().map(|n| key(*n)), Instant::now());
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert!(
            images
                .missing_at(stopped.iter().map(|n| key(*n)), Instant::now())
                .is_empty()
        );
    }

    #[test]
    fn rows_drawn_still_keep_no_frames_and_load_them_again_when_drawn_moving() {
        let mut images = images();
        let t0 = Instant::now() - KEEP_STILL_FRAMES;
        images.entries.insert(key(1), animated(2, t0));
        images.limit_animations(Instant::now());
        assert!(!is_moving(&images, 1), "not drawn moving for a while");
        assert!(images.missing_at([key(1)], Instant::now()).is_empty());
        assert!(!images.take_reload());

        let l = images.get(&key(1).url, key(1).shape).unwrap();
        let _ = images.moving(l);
        assert!(images.take_reload(), "drawn moving again");
        assert!(images.animating(Instant::now()), "so the tick asks for it");
        assert_eq!(images.missing_at([key(1)], Instant::now()), [key(1)]);
        assert!(
            images.get(&key(1).url, key(1).shape).is_some(),
            "the still picture stays while the frames load"
        );
        assert!(
            images.missing_at([key(1)], Instant::now()).is_empty(),
            "asked once"
        );
        images.finish(key(1), Err("offline".into()));
        assert!(
            images.get(&key(1).url, key(1).shape).is_some(),
            "a failed reload keeps it"
        );
        let Some(Entry::Ready(_, used)) = images.entries.get(&key(1)) else {
            unreachable!()
        };
        let Entry::Ready(l, _) = animated(2, used.get()) else {
            unreachable!()
        };
        images.finish(key(1), Ok(l));
        assert!(is_moving(&images, 1));
    }

    #[test]
    fn a_load_dropped_while_in_flight_is_not_kept() {
        let mut images = images();
        assert_eq!(images.missing_at([key(1)], Instant::now()), [key(1)]);
        images.drop_shape(key(1).shape);
        images.finish(key(1), Ok(tiny()));
        assert!(images.entries.is_empty());
    }

    #[test]
    fn only_drawn_moving_gifs_keep_the_tick_going() {
        let mut images = images();
        let now = Instant::now();
        images.entries.insert(key(1), animated(2, now));
        let l = images.get(&key(1).url, key(1).shape).unwrap();
        assert!(!images.animating(Instant::now()), "a still first frame");
        let _ = images.moving(l);
        assert!(images.animating(Instant::now()));
    }

    #[test]
    fn the_picker_previews_go_when_it_closes() {
        let mut images = images();
        let preview = Key {
            url: "https://x/p.gif".into(),
            shape: Shape::Animated { w: 200, h: 200 },
        };
        images.entries.insert(preview.clone(), Entry::Loading);
        images.entries.insert(key(1), Entry::Loading);
        images.drop_shape(preview.shape);
        assert!(!images.entries.contains_key(&preview));
        assert!(images.entries.contains_key(&key(1)));
    }

    #[test]
    fn picker_previews_keep_fewer_frames() {
        let preview = prepare(&gif(200, 200, 40, 4), Shape::Animated { w: 200, h: 200 }).unwrap();
        let a = preview.anim.unwrap();
        assert!(
            a.frames.len() <= PREVIEW_FRAMES,
            "{} frames",
            a.frames.len()
        );
        assert_eq!(a.total_ms, 40 * 40);
    }

    #[test]
    fn floor_pictures_keep_every_frame_at_a_small_size() {
        let picture = prepare(&gif(200, 200, 20, 4), Shape::Picture { w: 100, h: 100 }).unwrap();
        assert!(picture.was_animated());
        assert_eq!(picture.anim.unwrap().frames.len(), 20);
        let still = prepare(&png(40, 40), Shape::Picture { w: 100, h: 100 }).unwrap();
        assert!(!still.was_animated(), "a still picture is a plain picture");
    }

    #[test]
    fn long_floor_gifs_keep_every_frame_smaller_rather_than_drop_frames() {
        // 400 × 400 × 4 = 640 KB a frame: 60 frames are 38 MB, over the 16 MB cap.
        let picture = prepare(&gif(400, 400, 60, 3), Shape::Picture { w: 400, h: 400 }).unwrap();
        let (w, h) = picture.size();
        let a = picture.anim.unwrap();
        assert_eq!(a.frames.len(), 60, "every frame");
        assert!(a.bytes <= ANIMATION_BYTES, "{} bytes", a.bytes);
        assert!(w < 400 && w == h && w >= MIN_SHRUNK_SIDE, "{w} × {h}");
        assert_eq!(a.total_ms, 60 * 30, "each at its own delay");
    }

    #[test]
    fn the_floor_redraws_when_the_frame_changes() {
        let moving = prepare(&gif(8, 8, 3, 5), Shape::Picture { w: 8, h: 8 }).unwrap();
        let start = animation_clock();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(moving.next_change(at(10)), Some(at(50)));
        assert_eq!(moving.next_change(at(50)), Some(at(100)));
        assert_eq!(moving.next_change(at(149)), Some(at(150)), "then it loops");
        let still = prepare(&png(8, 8), Shape::Picture { w: 8, h: 8 }).unwrap();
        assert_eq!(still.next_change(at(10)), None);
    }

    #[test]
    fn huge_gif_canvases_are_not_composited() {
        // A header for a 5000 × 5000 canvas, no colour table, then the trailer.
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&5000u16.to_le_bytes());
        bytes.extend_from_slice(&5000u16.to_le_bytes());
        bytes.extend_from_slice(&[0, 0, 0, 0x3b]);
        assert!(animation(&bytes, 480, 360, Keep::Frames(ANIMATION_FRAMES)).is_none());
    }

    fn file_at(dir: &std::path::Path, name: &str, len: usize, secs: u64) {
        let path = dir.join(name);
        std::fs::write(&path, vec![0u8; len]).unwrap();
        let at = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    fn left(dir: &std::path::Path) -> Vec<String> {
        let mut left: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        left
    }

    #[test]
    fn the_disk_cache_is_pruned_least_recently_used_first() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..8 {
            file_at(dir.path(), &format!("f{n}"), 100, 1_000_000 + n);
        }
        file_at(dir.path(), "old.part", 1, 1_000_000);
        file_at(dir.path(), "young.part", 1, 1_000_000);
        touch(&dir.path().join("young.part"));
        // f0 was read: it is used now.
        touch(&dir.path().join("f0"));
        prune(dir.path(), 400, std::time::SystemTime::now());
        assert_eq!(
            left(dir.path()),
            ["f0", "f7", "young.part"],
            "down to three quarters, the most recently used kept"
        );
    }

    #[test]
    fn a_cache_under_its_budget_loses_only_old_part_files() {
        let dir = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000);
        for n in 0..4 {
            file_at(dir.path(), &format!("f{n}"), 100, 1_000_000 + n);
        }
        file_at(dir.path(), "old.part", 1, 1_000_000);
        file_at(dir.path(), "young.part", 1, 2_000_000 - 5);
        // 402 bytes: over three quarters of 500, under 500.
        prune(dir.path(), 500, now);
        assert_eq!(left(dir.path()), ["f0", "f1", "f2", "f3", "young.part"]);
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

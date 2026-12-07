//! Video files in chat: the first frame with a ▶ over it, or a plain tile when there is no
//! frame (HEVC, a damaged file, too big, the browser). The frame is an image in [`Images`]
//! under [`FRAME`], so it is downloaded, shrunk, cached on disk and evicted like a photo.
//!
//! One code path everywhere natively: MP4/MOV boxes are read here, the first H.264 key frame
//! goes to OpenH264 (built from source by the `openh264` crate). The browser gets the tile.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use iced::widget::{button, column, container, row, stack, text};
use iced::{Alignment, Color, Element, Length};
use kumo_core::chat::MessageRow;

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::images::{Images, Shape};
use crate::theme;

pub const FRAME: Shape = Shape::Video { w: 480, h: 360 };
pub const SUPPORTED: bool = cfg!(not(target_arch = "wasm32"));

/// The extension a downloaded video is opened with: only a video's, whatever the file is
/// called, since the system opens the file with whatever handles its extension.
pub fn player_extension(file_name: &str, file_type: &str) -> &'static str {
    let ext = file_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase());
    match (ext.as_deref(), file_type) {
        (Some("mov"), _) | (_, "video/quicktime") => "mov",
        (Some("m4v"), _) => "m4v",
        (Some("webm"), _) | (_, "video/webm") => "webm",
        _ => "mp4",
    }
}

pub fn video_url(m: &MessageRow) -> Option<String> {
    (!m.file_url.is_empty() && m.file_type.starts_with("video/")).then(|| m.file_url.clone())
}

/// Durations by file (the URL without its session key), learnt with the frames; read again
/// from the disk cache's `.meta` files once forgotten.
static DURATIONS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
const MAX_DURATIONS: usize = 4096;

pub fn remember_duration(key: String, ms: u64) {
    if let Ok(mut d) = DURATIONS.lock() {
        if d.len() >= MAX_DURATIONS {
            d.clear();
        }
        d.insert(key, ms);
    }
}

fn duration(key: &str) -> Option<u64> {
    DURATIONS.lock().ok()?.get(key).copied()
}

/// `1:05`, `12:00`, `1:02:03`.
fn clock(ms: u64) -> String {
    let s = ms.div_ceil(1000);
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The preview: the frame once it is loaded, the tile before that and when there is none.
/// `url` is the authorized file URL; pressing it plays the video (`app::desktop`).
pub fn view<'a>(images: &'a Images, url: &str, m: &'a MessageRow) -> Element<'a, Message> {
    let name = "";
    let play = container(icon(Icon::Play, 18.0, Color::WHITE))
        .padding(12)
        .style(theme::pill(
            Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            Color::WHITE,
        ));
    let content: Element<'a, Message> = match images.get(url, FRAME) {
        Some(img) => {
            let (w, h) = img.size();
            let w = (w as f32)
                .min(360.0)
                .min(w as f32 * 280.0 / h.max(1) as f32);
            let h = (w * h as f32 / img.width.max(1) as f32).max(1.0);
            let mut layers = stack![
                iced::widget::image(img.handle.clone()).width(w),
                container(play).center(Length::Fill),
            ];
            if let Some(ms) = duration(&crate::images::cache_key(url)) {
                layers = layers.push(
                    container(
                        container(text(clock(ms)).size(theme::TEXT_XS).color(Color::WHITE))
                            .padding([2, 6])
                            .style(theme::pill(
                                Color::from_rgba(0.0, 0.0, 0.0, 0.6),
                                Color::WHITE,
                            )),
                    )
                    .align_right(Length::Fill)
                    .align_bottom(Length::Fill)
                    .padding(6),
                );
            }
            container(layers).width(w).height(h).into()
        }
        None => container(
            column![
                play,
                text(name)
                    .size(theme::TEXT_SM)
                    .color(Color::from_rgb(0.85, 0.85, 0.85))
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .center_x(320)
        .center_y(180)
        .padding(12)
        .style(|_| container::Style {
            background: Some(Color::from_rgb(0.12, 0.12, 0.13).into()),
            border: iced::Border {
                radius: theme::RADIUS.into(),
                ..iced::Border::default()
            },
            ..container::Style::default()
        })
        .into(),
    };
    container(
        button(row![content])
            .padding(0)
            .style(theme::plain)
            .on_press(Message::PlayVideo {
                url: url.to_string(),
                name: m.file_name.clone(),
                ext: player_extension(&m.file_name, &m.file_type),
            }),
    )
    .padding([4, 0])
    .into()
}

/// The first frame and the duration in ms (when the file says), from a whole file.
#[cfg(test)]
pub fn first_frame(file: &[u8]) -> Result<(image::RgbaImage, Option<u64>), String> {
    let movie = mp4::parse(file).ok_or(NOT_H264)?;
    let sample = movie.sample_in(file).ok_or(DAMAGED)?;
    decode(&movie, sample)
}

#[cfg(target_arch = "wasm32")]
fn decode(_: &mp4::Movie, _: &[u8]) -> Result<(image::RgbaImage, Option<u64>), String> {
    Err("no video decoder in the browser".into())
}

const NOT_H264: &str = "not an MP4/MOV with H.264 video";
const DAMAGED: &str = "damaged video";

#[cfg(not(target_arch = "wasm32"))]
fn decode(movie: &mp4::Movie, sample: &[u8]) -> Result<(image::RgbaImage, Option<u64>), String> {
    let annexb = movie.annex_b(sample).ok_or(DAMAGED)?;
    let mut decoder = openh264::decoder::Decoder::new().map_err(|e| e.to_string())?;
    let rgba = {
        use openh264::formats::YUVSource;
        let mut frame = decoder.decode(&annexb).map_err(|e| e.to_string())?;
        let mut rgba = None;
        if let Some(yuv) = frame.take() {
            let (w, h) = yuv.dimensions();
            let mut px = vec![0; w * h * 4];
            yuv.write_rgba8(&mut px);
            rgba = image::RgbaImage::from_raw(w as u32, h as u32, px);
        }
        if rgba.is_none()
            && let Some(yuv) = decoder
                .flush_remaining()
                .map_err(|e| e.to_string())?
                .into_iter()
                .next()
        {
            let (w, h) = yuv.dimensions();
            let mut px = vec![0; w * h * 4];
            yuv.write_rgba8(&mut px);
            rgba = image::RgbaImage::from_raw(w as u32, h as u32, px);
        }
        rgba.ok_or("no picture")?
    };
    let rgba = match movie.rotation {
        90 => image::imageops::rotate90(&rgba),
        180 => image::imageops::rotate180(&rgba),
        270 => image::imageops::rotate270(&rgba),
        _ => rgba,
    };
    Ok((rgba, movie.duration_ms))
}

/// Read first: `ftyp`, and `moov` too in a file written for streaming.
const HEAD_BYTES: u64 = 1 << 20;
/// Read per step while walking the top-level boxes to a `moov` at the end.
const STEP_BYTES: u64 = 64 << 10;
/// `moov` grows with the video's length (its sample tables): an hour is a few MB.
const MAX_MOOV_BYTES: u64 = 16 << 20;
const MAX_SAMPLE_BYTES: u64 = 8 << 20;
const MAX_TOP_BOXES: usize = 32;
/// Without Range support the whole file is read: only small ones then.
pub const MAX_WHOLE_BYTES: usize = 16 << 20;

/// A key frame, read and ready to decode.
pub struct KeyFrame {
    movie: mp4::Movie,
    sample: Vec<u8>,
}

impl KeyFrame {
    pub fn decode(&self) -> Result<(image::RgbaImage, Option<u64>), String> {
        decode(&self.movie, &self.sample)
    }
}

/// Why there is no key frame: `Never` (what the file itself says) is kept on disk so the file
/// is not read again; `Now` (the network, or an odd server answer) is tried again later.
#[derive(Debug)]
pub enum Miss {
    Never(String),
    Now(String),
}

/// Where the file's bytes come from: memory, or Range requests to `url`.
enum Source<'a> {
    Bytes(&'a [u8]),
    Http {
        http: &'a reqwest::Client,
        url: &'a str,
    },
}

impl Source<'_> {
    async fn read(&self, at: u64, len: u64) -> Result<Vec<u8>, Miss> {
        match self {
            Source::Bytes(b) => usize::try_from(at)
                .ok()
                .zip(usize::try_from(len).ok())
                .and_then(|(at, len)| b.get(at..at.checked_add(len)?))
                .map(<[u8]>::to_vec)
                .ok_or_else(|| Miss::Never(DAMAGED.into())),
            Source::Http { .. } if len == 0 => Ok(Vec::new()),
            Source::Http { http, url } => {
                let res = http
                    .get(*url)
                    .header(reqwest::header::RANGE, range(at, len))
                    .send()
                    .await
                    .map_err(|e| Miss::Now(e.to_string()))?;
                if res.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                    return Err(Miss::Now(format!("HTTP {}", res.status())));
                }
                if content_range(&res).map(|r| r.0) != Some(at) {
                    return Err(odd_answer());
                }
                let cap = usize::try_from(len).unwrap_or(usize::MAX);
                kumo_core::http::body_up_to(res, cap)
                    .await
                    .map_err(|e| Miss::Now(e.to_string()))?
                    .filter(|b| b.len() == cap)
                    .ok_or_else(odd_answer)
            }
        }
    }
}

fn range(at: u64, len: u64) -> String {
    format!("bytes={at}-{}", at + len.max(1) - 1)
}

/// A Range answer that does not match the question: maybe a proxy or a server hiccup, so not
/// remembered as the file having no frame.
fn odd_answer() -> Miss {
    Miss::Now("the server did not send the bytes asked for".into())
}

/// `bytes 0-1048575/52428800` → (0, 52428800); `None` for a `*` total.
fn content_range(res: &reqwest::Response) -> Option<(u64, Option<u64>)> {
    let v = res.headers().get(reqwest::header::CONTENT_RANGE)?;
    parse_content_range(v.to_str().ok()?)
}

fn parse_content_range(v: &str) -> Option<(u64, Option<u64>)> {
    let (range, total) = v.trim().strip_prefix("bytes ")?.split_once('/')?;
    let start = range.split_once('-')?.0.trim().parse().ok()?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((start, total))
}

/// The first key frame of the video at `url`, read in pieces when the server takes Range
/// requests (the head, `moov`, the frame: a few MB of any size of file), otherwise whole when
/// it is at most [`MAX_WHOLE_BYTES`].
pub async fn fetch_key_frame(http: &reqwest::Client, url: &str) -> Result<KeyFrame, Miss> {
    let now = |e: reqwest::Error| Miss::Now(e.to_string());
    let res = http
        .get(url)
        .header(reqwest::header::RANGE, range(0, HEAD_BYTES))
        .send()
        .await
        .map_err(now)?;
    match res.status() {
        reqwest::StatusCode::PARTIAL_CONTENT => {
            let Some((0, Some(total))) = content_range(&res) else {
                return Err(odd_answer());
            };
            let head = kumo_core::http::body_up_to(res, HEAD_BYTES as usize)
                .await
                .map_err(now)?
                .filter(|h| h.len() as u64 == total.min(HEAD_BYTES))
                .ok_or_else(odd_answer)?;
            key_frame(&Source::Http { http, url }, &head, total).await
        }
        s if s.is_success() => {
            if res
                .content_length()
                .is_some_and(|n| n > MAX_WHOLE_BYTES as u64)
            {
                return Err(Miss::Never("too big to preview".into()));
            }
            let file = kumo_core::http::body_up_to(res, MAX_WHOLE_BYTES)
                .await
                .map_err(now)?
                .ok_or_else(|| Miss::Never("too big to preview".into()))?;
            key_frame(&Source::Bytes(&file), &file, file.len() as u64).await
        }
        s => Err(Miss::Now(format!("HTTP {s}"))),
    }
}

/// `head` is the start of a file of `total` bytes; the rest comes from `src` when needed.
async fn key_frame(src: &Source<'_>, head: &[u8], total: u64) -> Result<KeyFrame, Miss> {
    let never = |e: &str| Miss::Never(e.into());
    let moov = moov(src, head, total).await?;
    let movie = mp4::parse_moov(&moov).ok_or_else(|| never(NOT_H264))?;
    let (at, len) = movie.sample;
    if len > MAX_SAMPLE_BYTES {
        return Err(never("key frame too big"));
    }
    if at.checked_add(len).is_none_or(|end| end > total) {
        return Err(never(DAMAGED));
    }
    let sample = match piece(head, 0, at, len) {
        Some(s) => s.to_vec(),
        None => src.read(at, len).await?,
    };
    Ok(KeyFrame { movie, sample })
}

/// `buf` holds the file's bytes from `buf_at`: the `len` bytes at `at`, when it has them all.
fn piece(buf: &[u8], buf_at: u64, at: u64, len: u64) -> Option<&[u8]> {
    let start = usize::try_from(at.checked_sub(buf_at)?).ok()?;
    buf.get(start..start.checked_add(usize::try_from(len).ok()?)?)
}

/// The `moov` box's payload, stepping over the top-level boxes before it.
async fn moov(src: &Source<'_>, head: &[u8], total: u64) -> Result<Vec<u8>, Miss> {
    let never = |e: &str| Miss::Never(e.into());
    let mut buf = std::borrow::Cow::Borrowed(head);
    let mut buf_at = 0u64;
    let mut at = 0u64;
    for _ in 0..MAX_TOP_BOXES {
        let left = total.saturating_sub(at);
        if left < 8 {
            break;
        }
        let want = left.min(16);
        if piece(&buf, buf_at, at, want).is_none() {
            buf = std::borrow::Cow::Owned(src.read(at, left.min(STEP_BYTES)).await?);
            buf_at = at;
        }
        let h = piece(&buf, buf_at, at, want).ok_or_else(|| never(DAMAGED))?;
        let (kind, header, size) = mp4::header(h, left).ok_or_else(|| never(DAMAGED))?;
        if &kind == b"moov" {
            if size > MAX_MOOV_BYTES {
                return Err(never("moov too big"));
            }
            let (start, len) = (at + header, size - header);
            return match piece(&buf, buf_at, start, len) {
                Some(p) => Ok(p.to_vec()),
                None => src.read(start, len).await,
            };
        }
        at += size;
    }
    Err(never(NOT_H264))
}

/// Just enough of ISO BMFF (MP4) and QuickTime (MOV) to find the first H.264 key frame; every
/// count and offset comes from the file, so all arithmetic on them is checked.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod mp4 {
    pub struct Movie {
        pub duration_ms: Option<u64>,
        /// Clockwise degrees from the track matrix (phones record portrait as rotated).
        pub rotation: u16,
        sps: Vec<Vec<u8>>,
        pps: Vec<Vec<u8>>,
        /// Bytes in each NAL unit's length prefix.
        nal_len: usize,
        /// The first key frame's offset and length in the file.
        pub sample: (u64, u64),
    }

    impl Movie {
        #[cfg(test)]
        pub fn sample_in<'a>(&self, file: &'a [u8]) -> Option<&'a [u8]> {
            let start = usize::try_from(self.sample.0).ok()?;
            let len = usize::try_from(self.sample.1).ok()?;
            file.get(start..start.checked_add(len)?)
        }

        /// The parameter sets and the key frame as an Annex B stream.
        pub fn annex_b(&self, mut s: &[u8]) -> Option<Vec<u8>> {
            let mut out = Vec::with_capacity(s.len() + 64);
            for nal in self.sps.iter().chain(&self.pps) {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(nal);
            }
            while !s.is_empty() {
                let n = s
                    .get(..self.nal_len)?
                    .iter()
                    .fold(0usize, |n, b| n << 8 | usize::from(*b));
                let end = self.nal_len.checked_add(n)?;
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(s.get(self.nal_len..end)?);
                s = &s[end..];
            }
            Some(out)
        }
    }

    /// A box header at the start of `d` with `left` bytes of file from there: its type, header
    /// length and whole length.
    pub fn header(d: &[u8], left: u64) -> Option<([u8; 4], u64, u64)> {
        let kind: [u8; 4] = d.get(4..8)?.try_into().ok()?;
        let (header, size) = match u32_at(d, 0)? {
            0 => (8, left),
            1 => (16, u64_at(d, 8)?),
            n => (8, u64::from(n)),
        };
        (size >= header && size <= left).then_some((kind, header, size))
    }

    fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
        std::iter::from_fn(move || {
            let (kind, header, size) = header(data, data.len() as u64)?;
            let (header, size) = (header as usize, size as usize);
            let payload = &data[header..size];
            data = &data[size..];
            Some((kind, payload))
        })
    }

    fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
        boxes(data).find(|(k, _)| k == kind).map(|(_, p)| p)
    }

    fn u16_at(d: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_be_bytes(
            d.get(at..at.checked_add(2)?)?.try_into().ok()?,
        ))
    }
    fn u32_at(d: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(
            d.get(at..at.checked_add(4)?)?.try_into().ok()?,
        ))
    }
    fn u64_at(d: &[u8], at: usize) -> Option<u64> {
        Some(u64::from_be_bytes(
            d.get(at..at.checked_add(8)?)?.try_into().ok()?,
        ))
    }

    fn table(d: &[u8], width: usize) -> Option<(usize, &[u8])> {
        let n = usize::try_from(u32_at(d, 4)?).ok()?;
        let entries = d.get(8..n.checked_mul(width)?.checked_add(8)?)?;
        Some((n, entries))
    }

    #[cfg(test)]
    pub fn parse(file: &[u8]) -> Option<Movie> {
        parse_moov(child(file, b"moov")?)
    }

    pub fn parse_moov(moov: &[u8]) -> Option<Movie> {
        let duration_ms = child(moov, b"mvhd").and_then(|m| {
            let (scale, dur) = if m.first()? == &1 {
                (u32_at(m, 20)?, u64_at(m, 24)?)
            } else {
                (u32_at(m, 12)?, u64::from(u32_at(m, 16)?))
            };
            (scale > 0 && dur != u64::MAX && dur != u64::from(u32::MAX))
                .then(|| dur.saturating_mul(1000) / u64::from(scale))
        });
        boxes(moov)
            .filter(|(k, _)| k == b"trak")
            .find_map(|(_, trak)| track(trak, duration_ms))
    }

    fn track(trak: &[u8], duration_ms: Option<u64>) -> Option<Movie> {
        let mdia = child(trak, b"mdia")?;
        if child(mdia, b"hdlr")?.get(8..12)? != b"vide" {
            return None;
        }
        let stbl = child(child(mdia, b"minf")?, b"stbl")?;
        let stsd = child(stbl, b"stsd")?;
        let (kind, entry) = boxes(stsd.get(8..)?).next()?;
        if &kind != b"avc1" && &kind != b"avc3" {
            return None;
        }
        // A visual sample entry's fixed fields are 78 bytes; its boxes follow.
        let avcc = child(entry.get(78..)?, b"avcC")?;
        let nal_len = usize::from(avcc.get(4)? & 3) + 1;
        let sets = |at: &mut usize, mask: u8| -> Option<Vec<Vec<u8>>> {
            let count = usize::from(avcc.get(*at)? & mask);
            *at += 1;
            let mut out = Vec::new();
            for _ in 0..count {
                let len = usize::from(u16_at(avcc, *at)?);
                out.push(avcc.get(*at + 2..*at + 2 + len)?.to_vec());
                *at += 2 + len;
            }
            Some(out)
        };
        let mut at = 5;
        let sps = sets(&mut at, 0x1f)?;
        let pps = sets(&mut at, 0xff)?;
        if sps.is_empty() || pps.is_empty() {
            return None;
        }

        let stsz = child(stbl, b"stsz")?;
        let fixed = u64::from(u32_at(stsz, 4)?);
        let count = u64::from(u32_at(stsz, 8)?);
        let sizes = if fixed == 0 {
            let n = usize::try_from(count).ok()?;
            stsz.get(12..n.checked_mul(4)?.checked_add(12)?)?
        } else {
            &[]
        };
        // Samples count from 1.
        let size_of = |n: u64| -> Option<u64> {
            if n == 0 || n > count {
                None
            } else if fixed != 0 {
                Some(fixed)
            } else {
                u32_at(sizes, usize::try_from(n - 1).ok()?.checked_mul(4)?).map(u64::from)
            }
        };
        // No stss: every sample is a key frame.
        let first = match child(stbl, b"stss") {
            Some(stss) => u64::from(u32_at(table(stss, 4)?.1, 0)?),
            None => 1,
        };
        if first == 0 || first > count {
            return None;
        }

        let (chunks, offsets, width) = match child(stbl, b"stco") {
            Some(stco) => {
                let (n, e) = table(stco, 4)?;
                (n, e, 4)
            }
            None => {
                let (n, e) = table(child(stbl, b"co64")?, 8)?;
                (n, e, 8)
            }
        };
        let chunk_offset = |c: u64| -> Option<u64> {
            let i = usize::try_from(c.checked_sub(1)?).ok()?;
            if i >= chunks {
                return None;
            }
            if width == 4 {
                u32_at(offsets, i * 4).map(u64::from)
            } else {
                u64_at(offsets, i * 8)
            }
        };

        let (runs, stsc) = table(child(stbl, b"stsc")?, 12)?;
        let mut sample = 1u64;
        let mut found = None;
        for r in 0..runs {
            let first_chunk = u64::from(u32_at(stsc, r * 12)?);
            let per_chunk = u64::from(u32_at(stsc, r * 12 + 4)?);
            let end_chunk = if r + 1 < runs {
                u64::from(u32_at(stsc, (r + 1) * 12)?)
            } else {
                chunks as u64 + 1
            };
            if per_chunk == 0 || first_chunk == 0 || end_chunk < first_chunk {
                return None;
            }
            let next = sample.checked_add((end_chunk - first_chunk).checked_mul(per_chunk)?)?;
            if first < next {
                let k = (first - sample) / per_chunk;
                found = Some((first_chunk + k, sample + k * per_chunk));
                break;
            }
            sample = next;
        }
        let (chunk, n) = found?;
        let before = if fixed != 0 {
            (first - n).checked_mul(fixed)?
        } else {
            (n..first).try_fold(0u64, |sum, i| sum.checked_add(size_of(i)?))?
        };
        let offset = chunk_offset(chunk)?.checked_add(before)?;

        let tkhd = child(trak, b"tkhd")?;
        let matrix = if tkhd.first()? == &1 { 52 } else { 40 };
        let m = |i: usize| u32_at(tkhd, matrix + 4 * i).map(|v| v as i32);
        let rotation = match (m(0)?, m(1)?, m(3)?, m(4)?) {
            (0, b, c, 0) if b > 0 && c < 0 => 90,
            (a, 0, 0, d) if a < 0 && d < 0 => 180,
            (0, b, c, 0) if b < 0 && c > 0 => 270,
            _ => 0,
        };

        Some(Movie {
            duration_ms,
            rotation,
            sps,
            pps,
            nal_len,
            sample: (offset, size_of(first)?),
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_video_opens_with_a_video_extension_only() {
        assert_eq!(player_extension("clip.MOV", "video/quicktime"), "mov");
        assert_eq!(player_extension("clip", "video/quicktime"), "mov");
        assert_eq!(player_extension("a.webm", "video/webm"), "webm");
        assert_eq!(player_extension("a.m4v", "video/mp4"), "m4v");
        for bad in ["run.exe", "x.app", "s.command", "p.sh", "noext"] {
            assert_eq!(player_extension(bad, "video/mp4"), "mp4", "{bad}");
        }
    }

    #[test]
    fn the_first_frame_of_an_h264_mp4() {
        // ffmpeg -f lavfi -i color=c=red:s=64x48:d=1:r=2 -c:v libx264 -pix_fmt yuv420p
        let file = include_bytes!("../tests/fixtures/h264.mp4");
        let (frame, duration) = first_frame(file).unwrap();
        assert_eq!(frame.dimensions(), (64, 48));
        let px = frame.get_pixel(32, 24);
        assert!(px[0] > 200 && px[1] < 60 && px[2] < 60, "red: {px:?}");
        assert_eq!(duration, Some(1000));
        assert_eq!(clock(duration.unwrap()), "0:01");
        assert_eq!(clock(3_723_000), "1:02:03");
    }

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = u32::try_from(body.len() + 8)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn full(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        bx(kind, &[&[0u8; 4][..], body].concat())
    }

    fn be(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|n| n.to_be_bytes()).collect()
    }

    fn counted(v: &[u32]) -> Vec<u8> {
        be(&[&[v.len() as u32][..], v].concat())
    }

    struct Tables {
        stss: Option<Vec<u32>>,
        /// Fixed size, count, sizes.
        stsz: (u32, u32, Vec<u32>),
        /// (first chunk, samples per chunk, description) runs.
        stsc: Vec<[u32; 3]>,
        stco: Vec<u32>,
    }

    /// A `moov` box with one H.264 track and these sample tables.
    fn moov(t: &Tables) -> Vec<u8> {
        let avcc = [
            1, 0x64, 0, 0x1e, 0xff, 0xe1, 0, 2, 0x67, 0x64, 1, 0, 2, 0x68, 0xee,
        ];
        let entry = [vec![0u8; 78], bx(b"avcC", &avcc)].concat();
        let mut stbl = full(b"stsd", &[be(&[1]), bx(b"avc1", &entry)].concat());
        let (fixed, count, sizes) = &t.stsz;
        stbl.extend(full(b"stsz", &[be(&[*fixed, *count]), be(sizes)].concat()));
        let runs: Vec<u32> = t.stsc.iter().flatten().copied().collect();
        stbl.extend(full(
            b"stsc",
            &[be(&[t.stsc.len() as u32]), be(&runs)].concat(),
        ));
        stbl.extend(full(b"stco", &counted(&t.stco)));
        if let Some(stss) = &t.stss {
            stbl.extend(full(b"stss", &counted(stss)));
        }
        let hdlr = full(b"hdlr", &[&[0u8; 4][..], b"vide", &[0u8; 12]].concat());
        let mdia = bx(b"mdia", &[hdlr, bx(b"minf", &bx(b"stbl", &stbl))].concat());
        let tkhd = full(b"tkhd", &[0u8; 80]);
        bx(b"moov", &bx(b"trak", &[tkhd, mdia].concat()))
    }

    fn sample(t: &Tables) -> Option<(u64, u64)> {
        mp4::parse(&moov(t)).map(|m| m.sample)
    }

    #[test]
    fn the_key_frame_is_found_through_the_sample_tables() {
        // Ten samples a chunk of 100 bytes: sample 25 is the 5th in the 3rd chunk.
        let fixed = Tables {
            stss: Some(vec![25, 30]),
            stsz: (100, 50, vec![]),
            stsc: vec![[1, 10, 1]],
            stco: vec![1000, 5000, 9000, 13000, 17000],
        };
        assert_eq!(sample(&fixed), Some((9400, 100)));
        // Two a chunk with their own sizes: sample 4 follows sample 3 in chunk 2.
        let sized = Tables {
            stss: Some(vec![4]),
            stsz: (0, 4, vec![10, 20, 30, 40]),
            stsc: vec![[1, 2, 1]],
            stco: vec![100, 500],
        };
        assert_eq!(sample(&sized), Some((530, 40)));
        let every = Tables {
            stss: None,
            ..sized
        };
        assert_eq!(sample(&every), Some((100, 10)), "no stss: sample 1");
    }

    #[test]
    fn hostile_sample_tables_are_refused_at_once() {
        let started = std::time::Instant::now();
        let base = || Tables {
            stss: Some(vec![u32::MAX - 1]),
            stsz: (1, u32::MAX, vec![]),
            stsc: vec![[1, u32::MAX, 1]],
            stco: vec![0],
        };
        // Billions of samples in one chunk: the offset is computed, not counted up to.
        assert_eq!(sample(&base()), Some((u64::from(u32::MAX) - 2, 1)));
        let file = moov(&base());
        let movie = mp4::parse(&file).unwrap();
        assert!(movie.sample_in(&file).is_none());
        // A key frame past the samples there are.
        let few = Tables {
            stsz: (1, 5, vec![]),
            ..base()
        };
        assert_eq!(sample(&few), None);
        // Sample numbers count from 1.
        let zero = Tables {
            stss: Some(vec![0]),
            ..base()
        };
        assert_eq!(sample(&zero), None);
        // Sizes promised but not there.
        let missing = Tables {
            stsz: (0, u32::MAX, vec![1, 2]),
            ..base()
        };
        assert_eq!(sample(&missing), None);
        for stsc in [[0, 1, 1], [1, 0, 1]] {
            let t = Tables {
                stsc: vec![stsc],
                ..base()
            };
            assert_eq!(sample(&t), None, "{stsc:?}");
        }
        let backwards = Tables {
            stsc: vec![[3, 1, 1], [2, 1, 1]],
            stco: vec![0; 4],
            ..base()
        };
        assert_eq!(sample(&backwards), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn any_sample_table_values_end_without_a_panic() {
        let edges = [0, 1, 2, 3, 7, 1 << 31, u32::MAX - 1, u32::MAX];
        let mut seed = 0x2545_f491_u32;
        let mut pick = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            if seed.is_multiple_of(3) {
                seed % 64
            } else {
                edges[seed as usize % edges.len()]
            }
        };
        let started = std::time::Instant::now();
        for _ in 0..3000 {
            let t = Tables {
                stss: Some(vec![pick(), pick()]),
                stsz: (pick() % 3, pick(), vec![pick(), pick(), pick()]),
                stsc: vec![[pick(), pick(), 1], [pick(), pick(), 1]],
                stco: vec![pick(), pick(), pick()],
            };
            let file = moov(&t);
            if let Some(m) = mp4::parse(&file) {
                let _ = m.sample_in(&file).and_then(|s| m.annex_b(s));
            }
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn hevc_and_garbage_have_no_frame() {
        let hevc = include_bytes!("../tests/fixtures/hevc.mov");
        assert!(first_frame(hevc).is_err());
        assert!(first_frame(b"not a video at all").is_err());
        let mp4 = include_bytes!("../tests/fixtures/h264.mp4");
        // Cut short anywhere, or bytes flipped anywhere: an error, never a panic.
        for end in 0..mp4.len() {
            let _ = first_frame(&mp4[..end]);
        }
        for i in 0..mp4.len() {
            for bits in [0x01, 0x80, 0xff] {
                let mut flipped = mp4.to_vec();
                flipped[i] ^= bits;
                let _ = first_frame(&flipped);
            }
        }
    }

    fn run<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f)
    }

    /// The fixture with a 3 MB box in front, so `moov` is past the first read.
    fn far_moov() -> Vec<u8> {
        let mp4 = include_bytes!("../tests/fixtures/h264.mp4");
        let pad = 3 << 20;
        let mut file = bx(b"free", &vec![0; pad]);
        file.extend_from_slice(mp4);
        // The chunk offsets move with it.
        let moov = mp4::parse(&file).unwrap();
        let (at, len) = moov.sample;
        assert!(len > 0 && at < mp4.len() as u64);
        let stco = file.windows(4).rposition(|w| w == b"stco").unwrap() + 8;
        let n = u32::from_be_bytes(file[stco..stco + 4].try_into().unwrap()) as usize;
        for i in 0..n {
            let p = stco + 4 + i * 4;
            let v = u32::from_be_bytes(file[p..p + 4].try_into().unwrap()) + pad as u32 + 8;
            file[p..p + 4].copy_from_slice(&v.to_be_bytes());
        }
        file
    }

    #[test]
    fn the_key_frame_is_read_in_pieces() {
        let file = far_moov();
        let head = &file[..HEAD_BYTES as usize];
        let frame = run(key_frame(&Source::Bytes(&file), head, file.len() as u64)).unwrap();
        let (img, ms) = frame.decode().unwrap();
        assert_eq!((img.dimensions(), ms), ((64, 48), Some(1000)));
    }

    /// How the test server answers a Range request.
    #[derive(Clone, Copy, PartialEq)]
    enum Ranges {
        No,
        Yes,
        /// From one byte later than asked.
        Shifted,
        /// With `*` as the total.
        NoTotal,
        /// One byte short, after the first answer.
        Short,
    }

    /// One HTTP/1.1 server on loopback: honours Range when `ranges`.
    fn serve(file: Vec<u8>, ranges: bool) -> (String, std::sync::mpsc::Receiver<u64>) {
        serve_as(file, if ranges { Ranges::Yes } else { Ranges::No })
    }

    fn serve_as(file: Vec<u8>, mode: Ranges) -> (String, std::sync::mpsc::Receiver<u64>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v.mp4", listener.local_addr().unwrap());
        let (sent, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut range = None;
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        let (a, b) = v.trim().split_once('-').unwrap();
                        range = Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
                    }
                }
                let (status, body, extra) = match range.filter(|_| mode != Ranges::No) {
                    Some((a, b)) => {
                        let a = a + usize::from(mode == Ranges::Shifted && a > 0);
                        let mut b = b.min(file.len() - 1);
                        if mode == Ranges::Short && a > 0 {
                            b -= 1;
                        }
                        let total = if mode == Ranges::NoTotal {
                            "*".to_string()
                        } else {
                            file.len().to_string()
                        };
                        let cr = format!("Content-Range: bytes {a}-{b}/{total}\r\n");
                        ("206 Partial Content", &file[a..=b], cr)
                    }
                    None => ("200 OK", &file[..], String::new()),
                };
                let _ = sent.send(body.len() as u64);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
        (url, rx)
    }

    #[test]
    fn a_server_with_ranges_sends_a_few_pieces() {
        let file = far_moov();
        let (url, sent) = serve(file.clone(), true);
        let http = reqwest::Client::new();
        let frame = run(fetch_key_frame(&http, &url)).unwrap();
        assert_eq!(frame.decode().unwrap().0.dimensions(), (64, 48));
        let total: u64 = sent.try_iter().sum();
        assert!(total < HEAD_BYTES + STEP_BYTES + 4096, "{total} bytes read");
    }

    #[test]
    fn without_ranges_only_small_files_are_read() {
        let (url, _) = serve(far_moov(), false);
        let http = reqwest::Client::new();
        let frame = run(fetch_key_frame(&http, &url)).unwrap();
        assert_eq!(frame.decode().unwrap().0.dimensions(), (64, 48));
        let big = bx(b"free", &vec![0; MAX_WHOLE_BYTES + 1]);
        let (url, _) = serve(big, false);
        assert!(matches!(
            run(fetch_key_frame(&http, &url)),
            Err(Miss::Never(_))
        ));
    }

    #[test]
    fn odd_range_answers_are_tried_again_later() {
        let http = reqwest::Client::new();
        for mode in [Ranges::Shifted, Ranges::NoTotal, Ranges::Short] {
            let (url, _) = serve_as(far_moov(), mode);
            assert!(
                matches!(run(fetch_key_frame(&http, &url)), Err(Miss::Now(_))),
                "not remembered as having no frame"
            );
        }
    }

    #[test]
    fn content_ranges_are_read() {
        assert_eq!(
            parse_content_range("bytes 0-1048575/52428800"),
            Some((0, Some(52_428_800)))
        );
        assert_eq!(parse_content_range("bytes 5-9/*"), Some((5, None)));
        assert_eq!(parse_content_range("bytes */100"), None);
    }
}

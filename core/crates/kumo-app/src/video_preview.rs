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

/// The first frame, drawn at most this size (as chat photos).
pub const FRAME: Shape = Shape::Video { w: 480, h: 360 };
/// Larger files get the tile: the whole file is downloaded to find its first frame.
pub const MAX_BYTES: usize = 64 << 20;
/// Whether frames can be decoded here (not in the browser).
pub const SUPPORTED: bool = cfg!(not(target_arch = "wasm32"));

/// The file a message shows as a video, if it is one.
pub fn video_url(m: &MessageRow) -> Option<String> {
    (!m.file_url.is_empty() && m.file_type.starts_with("video/")).then(|| m.file_url.clone())
}

/// Durations by file (the URL without its session key), learnt with the frames.
static DURATIONS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

pub fn remember_duration(key: String, ms: u64) {
    if let Ok(mut d) = DURATIONS.lock() {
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
/// `url` is the authorized file URL; pressing it opens the video.
pub fn view<'a>(images: &'a Images, url: &str, name: &'a str) -> Element<'a, Message> {
    let play = container(icon(Icon::Play, 18.0, Color::WHITE))
        .padding(12)
        .style(theme::pill(
            Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            Color::WHITE,
        ));
    let content: Element<'a, Message> = match images.get(url, FRAME) {
        Some(img) => {
            let (w, h) = img.size();
            // As photos: tall frames are limited by height, wide ones by width.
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
            .on_press(Message::OpenUrl(url.to_string())),
    )
    .padding([4, 0])
    .into()
}

/// The first frame and the duration in ms (when the file says).
#[cfg(not(target_arch = "wasm32"))]
pub fn first_frame(bytes: &[u8]) -> Result<(image::RgbaImage, Option<u64>), String> {
    let movie = mp4::parse(bytes).ok_or("not an MP4/MOV with H.264 video")?;
    let annexb = movie.annex_b(bytes).ok_or("damaged video")?;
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

#[cfg(target_arch = "wasm32")]
pub fn first_frame(_: &[u8]) -> Result<(image::RgbaImage, Option<u64>), String> {
    Err("no video decoder in the browser".into())
}

/// Just enough of ISO BMFF (MP4) and QuickTime (MOV) to find the first H.264 key frame.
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
        /// The first key frame's place in the file.
        sample: (u64, u64),
    }

    impl Movie {
        /// The parameter sets and the key frame as an Annex B stream.
        pub fn annex_b(&self, file: &[u8]) -> Option<Vec<u8>> {
            let start = usize::try_from(self.sample.0).ok()?;
            let len = usize::try_from(self.sample.1).ok()?;
            let mut s = file.get(start..start.checked_add(len)?)?;
            let mut out = Vec::with_capacity(len + 64);
            for nal in self.sps.iter().chain(&self.pps) {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(nal);
            }
            while !s.is_empty() {
                let n = s
                    .get(..self.nal_len)?
                    .iter()
                    .fold(0usize, |n, b| n << 8 | usize::from(*b));
                let nal = s.get(self.nal_len..self.nal_len.checked_add(n)?)?;
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(nal);
                s = &s[self.nal_len + n..];
            }
            Some(out)
        }
    }

    /// The boxes directly inside `data`, as (type, payload).
    fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
        std::iter::from_fn(move || {
            let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as u64;
            let kind: [u8; 4] = data.get(4..8)?.try_into().ok()?;
            let (header, size) = match size {
                0 => (8, data.len() as u64),
                1 => (16, u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)),
                n => (8, n),
            };
            let size = usize::try_from(size).ok()?;
            if size < header || size > data.len() {
                return None;
            }
            let payload = &data[header..size];
            data = &data[size..];
            Some((kind, payload))
        })
    }

    fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
        boxes(data).find(|(k, _)| k == kind).map(|(_, p)| p)
    }

    fn u16_at(d: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
    }
    fn u32_at(d: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
    }
    fn u64_at(d: &[u8], at: usize) -> Option<u64> {
        Some(u64::from_be_bytes(d.get(at..at + 8)?.try_into().ok()?))
    }

    /// A full box's table: its entry count and entries of `width` bytes each.
    fn table(d: &[u8], width: usize) -> Option<(usize, &[u8])> {
        let n = u32_at(d, 4)? as usize;
        let entries = d.get(8..8 + n.checked_mul(width)?)?;
        Some((n, entries))
    }

    pub fn parse(file: &[u8]) -> Option<Movie> {
        let moov = child(file, b"moov")?;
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
        // stsd: the first sample entry must be H.264 with its avcC.
        let stsd = child(stbl, b"stsd")?;
        let (kind, entry) = boxes(stsd.get(8..)?).next()?;
        if &kind != b"avc1" && &kind != b"avc3" {
            return None;
        }
        // A visual sample entry's fixed fields are 78 bytes; its boxes follow.
        let avcc = child(entry.get(78..)?, b"avcC")?;
        let nal_len = usize::from(avcc.get(4)? & 3) + 1;
        // Counts of sequence then picture parameter sets, each set length-prefixed.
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

        // The first key frame (sample numbers count from 1; no stss: every sample is one).
        let first = match child(stbl, b"stss") {
            Some(stss) => u32_at(table(stss, 4)?.1, 0)?,
            None => 1,
        };
        let stsz = child(stbl, b"stsz")?;
        let fixed = u32_at(stsz, 4)?;
        let size_of = |n: u32| -> Option<u64> {
            if fixed != 0 {
                return Some(u64::from(fixed));
            }
            let count = u32_at(stsz, 8)?;
            if n == 0 || n > count {
                return None;
            }
            Some(u64::from(u32_at(stsz, 12 + 4 * (n as usize - 1))?))
        };
        let offsets: Vec<u64> = if let Some(stco) = child(stbl, b"stco") {
            let (n, e) = table(stco, 4)?;
            (0..n)
                .filter_map(|i| u32_at(e, i * 4).map(u64::from))
                .collect()
        } else {
            let (n, e) = table(child(stbl, b"co64")?, 8)?;
            (0..n).filter_map(|i| u64_at(e, i * 8)).collect()
        };
        let (runs, stsc) = table(child(stbl, b"stsc")?, 12)?;
        // Find the chunk holding sample `first` and the first sample in that chunk.
        let mut sample = 1u32;
        let mut found = None;
        'runs: for r in 0..runs {
            let first_chunk = u32_at(stsc, r * 12)?;
            let per_chunk = u32_at(stsc, r * 12 + 4)?;
            let end_chunk = if r + 1 < runs {
                u32_at(stsc, (r + 1) * 12)?
            } else {
                offsets.len() as u32 + 1
            };
            if per_chunk == 0 || first_chunk == 0 || end_chunk < first_chunk {
                return None;
            }
            let chunks = end_chunk - first_chunk;
            let in_run = u64::from(chunks) * u64::from(per_chunk);
            if u64::from(first) < u64::from(sample) + in_run {
                let k = (first - sample) / per_chunk;
                found = Some((first_chunk + k, sample + k * per_chunk));
                break 'runs;
            }
            sample = sample.checked_add(u32::try_from(in_run).ok()?)?;
        }
        let (chunk, mut n) = found?;
        let mut offset = *offsets.get(chunk as usize - 1)?;
        while n < first {
            offset = offset.checked_add(size_of(n)?)?;
            n += 1;
        }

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

    #[test]
    fn hevc_and_garbage_have_no_frame() {
        let hevc = include_bytes!("../tests/fixtures/hevc.mov");
        assert!(first_frame(hevc).is_err());
        assert!(first_frame(b"not a video at all").is_err());
        let mp4 = include_bytes!("../tests/fixtures/h264.mp4");
        // Cut short anywhere: an error, never a panic.
        for end in (0..mp4.len()).step_by(7) {
            let _ = first_frame(&mp4[..end]);
        }
        let mut flipped = mp4.to_vec();
        for i in (0..flipped.len()).step_by(13) {
            flipped[i] ^= 0x5a;
        }
        let _ = first_frame(&flipped);
    }
}

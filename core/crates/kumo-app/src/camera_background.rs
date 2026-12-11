//! Settings → Calls → Camera background: the picture you choose, copied into Kumo's data folder.

use std::path::PathBuf;
use std::sync::Arc;

use image::RgbaImage;

use crate::settings::CameraBackground;

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub const FILE: &str = "camera_background.jpg";
/// A camera sends 1280×720 at most.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const MAX_SIDE: u32 = 1280;

#[derive(Debug, Clone)]
pub enum Msg {
    Set(CameraBackground),
    /// Picks a picture, then shows it behind you.
    Choose,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Picked(Result<Option<PathBuf>, String>),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Loaded(Result<Arc<RgbaImage>, String>, Origin),
}

/// Where a loaded picture comes from, and the number of the choice it answers; a result for an
/// older choice is dropped. Picking a file wins over a choice made while the picker was open.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub enum Origin {
    Startup,
    /// The copy from before, chosen in the list.
    Stored(u64),
    Picked(u64),
}

/// Copies `from` into `dir` as [`FILE`], upright, without transparency and at most
/// [`MAX_SIDE`], and returns what was kept.
#[cfg(not(target_arch = "wasm32"))]
pub fn import(from: &std::path::Path, dir: &std::path::Path) -> Result<Arc<RgbaImage>, String> {
    use image::{DynamicImage, ImageDecoder};
    let unreadable = |e: &dyn std::fmt::Display| format!("Not a picture Kumo can read ({e})");
    let mut decoder = image::ImageReader::open(from)
        .map_err(|e| unreadable(&e))?
        .with_guessed_format()
        .map_err(|e| unreadable(&e))?
        .into_decoder()
        .map_err(|e| unreadable(&e))?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| unreadable(&e))?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    if img.width().max(img.height()) > MAX_SIDE {
        img = img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle);
    }
    // JPEG has no transparency: flattened onto black.
    let mut rgb = image::RgbImage::new(img.width(), img.height());
    for (out, px) in rgb.pixels_mut().zip(img.to_rgba8().pixels()) {
        let a = px[3] as u16;
        *out = image::Rgb([0, 1, 2].map(|c| (px[c] as u16 * a / 255) as u8));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // A failed or cut-short write must not leave a broken copy in place of a good one.
    let part = dir.join(format!("{FILE}.{}.part", uuid::Uuid::new_v4()));
    let written = std::fs::File::create(&part)
        .map_err(|e| e.to_string())
        .and_then(|out| {
            image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(out), 90)
                .encode_image(&rgb)
                .map_err(|e| e.to_string())
        })
        .and_then(|()| std::fs::rename(&part, dir.join(FILE)).map_err(|e| e.to_string()));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written?;
    Ok(Arc::new(DynamicImage::ImageRgb8(rgb).to_rgba8()))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load(dir: &std::path::Path) -> Result<Arc<RgbaImage>, String> {
    let img = image::open(dir.join(FILE)).map_err(|e| e.to_string())?;
    Ok(Arc::new(img.to_rgba8()))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn have_picture(dir: &std::path::Path) -> bool {
    dir.join(FILE).is_file()
}

#[cfg(target_arch = "wasm32")]
pub fn have_picture(_: &std::path::Path) -> bool {
    false
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_large_picture_is_kept_small_and_loads_again() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("big.png");
        RgbaImage::from_pixel(2560, 1440, image::Rgba([9, 99, 199, 255]))
            .save(&from)
            .unwrap();
        let data = dir.path().join("data");
        let kept = import(&from, &data).unwrap();
        assert_eq!(kept.dimensions(), (1280, 720));
        assert!(have_picture(&data));
        let left: Vec<_> = std::fs::read_dir(&data).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "only the copy, no part file");
        assert_eq!(load(&data).unwrap().dimensions(), (1280, 720));
    }

    #[test]
    fn transparency_shows_black_and_a_bad_file_keeps_the_old_copy() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("clear.png");
        RgbaImage::from_pixel(4, 4, image::Rgba([250, 250, 250, 0]))
            .save(&from)
            .unwrap();
        let data = dir.path().join("data");
        let kept = import(&from, &data).unwrap();
        assert_eq!(kept.get_pixel(0, 0).0, [0, 0, 0, 255]);
        let bad = dir.path().join("bad.png");
        std::fs::write(&bad, b"not a picture").unwrap();
        assert!(import(&bad, &data).is_err());
        assert!(load(&data).is_ok());
    }
}

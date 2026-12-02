//! The picture behind the Floor (Settings → Office → Backdrop): a copy of a picture you choose,
//! kept in Kumo's data folder, drawn to cover the map behind the Floor, still or drifting a
//! little as the view moves. Without one the map shows the theme's gradient
//! ([`crate::theme::map_backdrop`]).

use std::path::PathBuf;

use iced::mouse::Cursor;
use iced::widget::canvas::{self, Frame, Geometry};
use iced::widget::image::{FilterMethod, Handle};
use iced::{Point, Rectangle, Renderer, Size, Theme, Vector};

use crate::ui::map::Camera;

/// The copy's file name in the data folder.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub const FILE: &str = "backdrop.jpg";
/// The copy's longest side: the renderer's atlas page. A larger picture is split across pages
/// and its filtered edges show as thin lines; a backdrop needs no more detail.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const MAX_SIDE: u32 = 2048;
/// How much larger than the map the picture is drawn with parallax: the room it drifts in.
const PARALLAX: f32 = 0.06;

#[derive(Debug, Clone)]
pub enum Msg {
    Choose,
    /// The browser build has no file dialog and no data folder.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Picked(Result<Option<PathBuf>, String>),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Loaded(Result<Picture, String>),
    Clear,
    Parallax(bool),
}

#[derive(Debug, Clone)]
pub struct Picture {
    pub handle: Handle,
    pub size: Size,
}

/// Copies `from` into `dir` as [`FILE`], scaled down to [`MAX_SIDE`], and loads the copy.
#[cfg(not(target_arch = "wasm32"))]
pub fn import(from: &std::path::Path, dir: &std::path::Path) -> Result<Picture, String> {
    let img = image::open(from).map_err(|e| format!("Not a picture Kumo can read ({e})"))?;
    let img = fit(img);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let rgb = img.to_rgb8();
    let out = std::fs::File::create(dir.join(FILE)).map_err(|e| e.to_string())?;
    image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(out), 90)
        .encode_image(&rgb)
        .map_err(|e| e.to_string())?;
    Ok(picture(img.to_rgba8()))
}

/// Loads the copy `name` from `dir`.
#[cfg(not(target_arch = "wasm32"))]
pub fn load(dir: &std::path::Path, name: &str) -> Result<Picture, String> {
    let img = image::open(dir.join(name)).map_err(|e| e.to_string())?;
    Ok(picture(fit(img).to_rgba8()))
}

#[cfg(not(target_arch = "wasm32"))]
fn fit(img: image::DynamicImage) -> image::DynamicImage {
    if img.width().max(img.height()) > MAX_SIDE {
        img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        img
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn picture(rgba: image::RgbaImage) -> Picture {
    let (w, h) = rgba.dimensions();
    Picture {
        handle: Handle::from_rgba(w, h, rgba.into_raw()),
        size: Size::new(w as f32, h as f32),
    }
}

/// Where a picture of `image` size goes to cover `bounds`: centred, or, with `shift` (each
/// axis −0.5 … 0.5, how far the view is from the Floor's middle), larger by [`PARALLAX`] and
/// moved against the view by up to the room that gives.
pub fn cover(image: Size, bounds: Size, shift: Option<Vector>) -> Rectangle {
    if image.width <= 0.0 || image.height <= 0.0 {
        return Rectangle::new(Point::ORIGIN, bounds);
    }
    let grow = if shift.is_some() { 1.0 + PARALLAX } else { 1.0 };
    let scale = (bounds.width / image.width).max(bounds.height / image.height) * grow;
    let size = Size::new(image.width * scale, image.height * scale);
    let spare = Vector::new(size.width - bounds.width, size.height - bounds.height);
    let s = shift.unwrap_or(Vector::ZERO);
    let (sx, sy) = (s.x.clamp(-0.5, 0.5), s.y.clamp(-0.5, 0.5));
    Rectangle::new(
        Point::new(-spare.x * (0.5 + sx), -spare.y * (0.5 + sy)),
        size,
    )
}

/// The picture, under the Floor's canvases.
pub struct Layer<'a> {
    pub picture: &'a Picture,
    pub camera: Camera,
    pub floor: Size,
    pub parallax: bool,
}

impl<Message> canvas::Program<Message> for Layer<'_> {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let shift =
            (self.parallax && self.floor.width > 0.0 && self.floor.height > 0.0).then(|| {
                Vector::new(
                    self.camera.center.x / self.floor.width - 0.5,
                    self.camera.center.y / self.floor.height - 0.5,
                )
            });
        frame.draw_image(
            cover(self.picture.size, size, shift),
            canvas::Image::new(self.picture.handle.clone()).filter_method(FilterMethod::Linear),
        );
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_the_map_and_drifts_within_the_spare_room() {
        let bounds = Size::new(1000.0, 500.0);
        // A square picture: as wide as the map, cut top and bottom.
        let r = cover(Size::new(200.0, 200.0), bounds, None);
        assert_eq!(r.size(), Size::new(1000.0, 1000.0));
        assert_eq!(r.position(), Point::new(0.0, -250.0));
        // With parallax, in the middle it is centred and larger; at an edge it still covers.
        let mid = cover(Size::new(200.0, 200.0), bounds, Some(Vector::ZERO));
        assert!(mid.width > 1000.0 && (mid.center_x() - 500.0).abs() < 0.01);
        for s in [-0.5, 0.5, 3.0] {
            let r = cover(Size::new(200.0, 200.0), bounds, Some(Vector::new(s, s)));
            assert!(r.x <= 0.0 && r.x + r.width >= 1000.0 - 0.01);
            assert!(r.y <= 0.0 && r.y + r.height >= 500.0 - 0.01);
        }
        // Looking right moves the picture left.
        let right = cover(Size::new(200.0, 200.0), bounds, Some(Vector::new(0.3, 0.0)));
        assert!(right.x < mid.x);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn imports_a_copy_and_loads_it_again() {
        let dir = std::env::temp_dir().join(format!("kumo-backdrop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("in.png");
        image::RgbImage::from_pixel(MAX_SIDE * 2, 20, image::Rgb([10, 120, 200]))
            .save(&src)
            .unwrap();
        let p = import(&src, &dir.join("data")).unwrap();
        assert_eq!(p.size, Size::new(MAX_SIDE as f32, 10.0));
        let again = load(&dir.join("data"), FILE).unwrap();
        assert_eq!(again.size, p.size);
        assert!(import(&dir.join("missing.png"), &dir).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! Camera backgrounds: MediaPipe's selfie segmenter (assets/models/README.md) finds you, and the
//! camera's thread mixes each frame with its blurred copy or a picture.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use image::RgbaImage;
use tract_onnx::prelude::*;

use crate::settings::CameraBackground;

const MODEL: &[u8] = include_bytes!("../assets/models/selfie_segmenter_landscape.onnx");
/// The model's input and output (NHWC, RGB in 0…1 in, your likelihood out).
const MW: usize = 256;
const MH: usize = 144;
/// How much of the last mask stays in the new one: less flicker at the edges, little lag.
const KEEP: f32 = 0.35;
/// The blurred background is worked out on a grid this many pixels a cell.
const CELL: u32 = 8;
/// When a full frame (model and blur) takes longer than this on average, they run every other
/// frame and the frames between reuse them; back below `FAST`, every frame.
/// At 30 fps a camera hands over a frame every 33 ms, and late ones queue up as latency.
const SLOW: Duration = Duration::from_millis(25);
const FAST: Duration = Duration::from_millis(17);

/// What the camera's thread applies.
#[derive(Clone, Default)]
pub struct Wanted {
    pub kind: CameraBackground,
    /// What [`CameraBackground::Picture`] shows; without one, the background is blurred.
    pub picture: Option<Arc<RgbaImage>>,
}

/// Read for each frame, so a change shows without restarting the camera.
static WANTED: Mutex<Wanted> = Mutex::new(Wanted {
    kind: CameraBackground::Off,
    picture: None,
});

pub fn set(kind: CameraBackground, picture: Option<Arc<RgbaImage>>) {
    *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = Wanted { kind, picture };
}

pub fn wanted() -> Wanted {
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether the model (and the blur) run for this frame.
fn due(no_mask: bool, slow: bool, frame: u64) -> bool {
    no_mask || !slow || frame.is_multiple_of(2)
}

type Plan = Arc<TypedRunnableModel>;

fn load_model() -> TractResult<Plan> {
    tract_onnx::onnx()
        .model_for_read(&mut &MODEL[..])?
        .with_input_fact(0, f32::fact([1, MH, MW, 3]).into())?
        .into_optimized()?
        .into_runnable()
}

enum Model {
    NotYet,
    Ready(Plan),
    Broken,
}

/// Where output pixel `i` samples a line of cells: the two cells and the second's weight.
type Tap = (usize, usize, f32);

/// What depends only on the frame's size.
struct Layout {
    width: u32,
    height: u32,
    /// The part of the model's input the frame fills, letterboxed to keep its shape:
    /// x, y, width, height in model pixels.
    area: (usize, usize, usize, usize),
    /// Frame pixels → mask texels (inside `area`).
    mask_x: Vec<Tap>,
    mask_y: Vec<Tap>,
    /// The blur's grid, and frame pixels → its cells.
    cells: (usize, usize),
    cell_x: Vec<Tap>,
    cell_y: Vec<Tap>,
    /// Blur cells → mask texels.
    cell_mask_x: Vec<Tap>,
    cell_mask_y: Vec<Tap>,
}

impl Layout {
    fn new(width: u32, height: u32) -> Self {
        let (fw, fh) = (width as usize, height as usize);
        let area = if fw * MH >= fh * MW {
            let h = (fh * MW / fw).clamp(1, MH);
            (0, (MH - h) / 2, MW, h)
        } else {
            let w = (fw * MH / fh).clamp(1, MW);
            ((MW - w) / 2, 0, w, MH)
        };
        let shift = |taps: Vec<Tap>, by: usize| -> Vec<Tap> {
            taps.into_iter()
                .map(|(a, b, t)| (a + by, b + by, t))
                .collect()
        };
        let cells = (
            (width / CELL).max(1) as usize,
            (height / CELL).max(1) as usize,
        );
        Self {
            width,
            height,
            area,
            mask_x: shift(taps(fw, area.2), area.0),
            mask_y: shift(taps(fh, area.3), area.1),
            cells,
            cell_x: taps(fw, cells.0),
            cell_y: taps(fh, cells.1),
            cell_mask_x: shift(taps(cells.0, area.2), area.0),
            cell_mask_y: shift(taps(cells.1, area.3), area.1),
        }
    }
}

/// One camera's state; the model loads the first time a background is wanted.
pub struct Processor {
    model: Model,
    input: Vec<f32>,
    /// Your likelihood at 256×144, smoothed over frames; empty while there is none.
    mask: Vec<f32>,
    layout: Option<Layout>,
    /// How long a full frame takes, averaged.
    cost: Duration,
    slow: bool,
    frame: u64,
    warned: bool,
    cover: Option<(Arc<RgbaImage>, u32, u32, Vec<u8>)>,
    cells: Vec<f32>,
    grid: Vec<f32>,
    tmp: Vec<f32>,
    mask_line: Vec<f32>,
    back_line: Vec<f32>,
}

impl Default for Processor {
    fn default() -> Self {
        Self {
            model: Model::NotYet,
            input: Vec::new(),
            mask: Vec::new(),
            layout: None,
            cost: Duration::ZERO,
            slow: false,
            frame: 0,
            warned: false,
            cover: None,
            cells: Vec::new(),
            grid: Vec::new(),
            tmp: Vec::new(),
            mask_line: Vec::new(),
            back_line: Vec::new(),
        }
    }
}

impl Processor {
    /// In place. Without a mask (the model failed) everything counts as background: a blurred
    /// or hidden room is better than one shown against the setting.
    pub fn apply(&mut self, wanted: &Wanted, width: u32, height: u32, rgba: &mut [u8]) {
        let len = width as usize * height as usize * 4;
        if wanted.kind == CameraBackground::Off || len == 0 || rgba.len() < len {
            self.mask.clear();
            self.cover = None;
            return;
        }
        let rgba = &mut rgba[..len];
        if self
            .layout
            .as_ref()
            .is_none_or(|l| (l.width, l.height) != (width, height))
        {
            self.layout = Some(Layout::new(width, height));
            self.input = vec![0.5; MW * MH * 3];
            self.mask.clear();
            self.cells.clear();
        }
        let started = Instant::now();
        let loading = matches!(self.model, Model::NotYet);
        self.frame += 1;
        let due = due(self.mask.is_empty(), self.slow, self.frame);
        if due {
            self.segment(rgba);
        }
        match (wanted.kind, &wanted.picture) {
            (CameraBackground::Picture, Some(picture)) => {
                self.cells.clear();
                self.cover(picture, width, height);
                self.compose(rgba);
            }
            _ => {
                self.cover = None;
                if due || self.cells.is_empty() {
                    self.blur(rgba);
                }
                self.compose(rgba);
            }
        }
        // Only full frames count, else the average sinks below `FAST` on the cheap ones and the
        // throttle flaps; the model's loading counts not at all.
        if !due || loading {
            return;
        }
        self.cost = (self.cost * 7 + started.elapsed()) / 8;
        self.slow = if self.slow {
            self.cost > FAST
        } else {
            self.cost > SLOW
        };
    }

    fn plan(&mut self) -> Option<Plan> {
        if matches!(self.model, Model::NotYet) {
            self.model = match load_model() {
                Ok(plan) => Model::Ready(plan),
                Err(e) => {
                    log::warn!("camera background: the model did not load: {e:#}");
                    Model::Broken
                }
            };
        }
        match &self.model {
            Model::Ready(plan) => Some(plan.clone()),
            _ => None,
        }
    }

    /// On failure the mask is dropped: an old outline would show the room where you were.
    fn segment(&mut self, rgba: &[u8]) {
        let Some(plan) = self.plan() else { return };
        let Some(layout) = &self.layout else { return };
        let (ax, ay, aw, ah) = layout.area;
        shrink(
            layout.width,
            layout.height,
            rgba,
            (aw, ah),
            &mut self.input,
            MW,
            (ax, ay),
        );
        let ran = Tensor::from_shape(&[1, MH, MW, 3], &self.input)
            .and_then(|t| plan.run(tvec!(t.into())));
        let found = match &ran {
            Ok(out) => out
                .first()
                .and_then(|t| t.as_plain_ram())
                .and_then(|v| v.as_slice::<f32>().ok())
                .filter(|f| f.len() == MW * MH)
                .ok_or_else(|| "an output of another shape".to_string()),
            Err(e) => Err(format!("{e:#}")),
        };
        let found = match found {
            Ok(found) => found,
            Err(e) => {
                if !self.warned {
                    self.warned = true;
                    log::warn!("camera background: the model did not run: {e}");
                }
                self.mask.clear();
                return;
            }
        };
        if self.mask.len() == found.len() {
            for (m, f) in self.mask.iter_mut().zip(found) {
                *m = *m * KEEP + f * (1.0 - KEEP);
            }
        } else {
            self.mask = found.to_vec();
        }
    }

    fn cover(&mut self, picture: &Arc<RgbaImage>, width: u32, height: u32) {
        let fresh = matches!(&self.cover,
            Some((p, w, h, _)) if Arc::ptr_eq(p, picture) && (*w, *h) == (width, height));
        if !fresh {
            self.cover = Some((
                picture.clone(),
                width,
                height,
                cover(picture, width, height),
            ));
        }
    }

    /// The blurred background on the cell grid (RGB, 0…255) into `cells`. Cells are weighted by
    /// how much background they hold, so you do not bleed into it as a halo.
    fn blur(&mut self, rgba: &[u8]) {
        let Some(layout) = &self.layout else { return };
        let (w, h) = layout.cells;
        self.cells.resize(w * h * 3, 0.0);
        shrink(
            layout.width,
            layout.height,
            rgba,
            (w, h),
            &mut self.cells,
            w,
            (0, 0),
        );
        self.grid.resize(w * h * 4, 0.0);
        for (y, &ty) in layout.cell_mask_y.iter().enumerate() {
            for (x, &tx) in layout.cell_mask_x.iter().enumerate() {
                let you = if self.mask.is_empty() {
                    0.0
                } else {
                    edge(sample(&self.mask, MW, ty, tx))
                };
                let back = 1.0 - you + 1e-3;
                let i = y * w + x;
                for c in 0..3 {
                    self.grid[i * 4 + c] = self.cells[i * 3 + c] * back;
                }
                self.grid[i * 4 + 3] = back;
            }
        }
        let radius = (w / 40).max(1);
        for _ in 0..2 {
            box_blur(&mut self.grid, w, h, 4, radius, &mut self.tmp);
        }
        for i in 0..w * h {
            let back = self.grid[i * 4 + 3];
            for c in 0..3 {
                self.cells[i * 3 + c] = self.grid[i * 4 + c] / back * 255.0;
            }
        }
    }

    /// A row at a time, so no frame-sized buffer is needed.
    fn compose(&mut self, rgba: &mut [u8]) {
        let Some(layout) = &self.layout else { return };
        let width = layout.width as usize;
        let (cw, _) = layout.cells;
        let picture = self.cover.as_ref().map(|c| c.3.as_slice());
        for (y, row) in rgba.chunks_exact_mut(width * 4).enumerate() {
            let (my, cy) = (layout.mask_y[y], layout.cell_y[y]);
            lerp_rows(&self.mask, MW, 1, my, &mut self.mask_line);
            if picture.is_none() {
                lerp_rows(&self.cells, cw, 3, cy, &mut self.back_line);
            }
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let a = if self.mask_line.is_empty() {
                    0.0
                } else {
                    edge(lerp(&self.mask_line, 1, layout.mask_x[x], 0))
                };
                px[3] = 255;
                let a = (a * 256.0) as u32;
                if a >= 256 {
                    continue;
                }
                for c in 0..3 {
                    let back = match picture {
                        Some(p) => p[(y * width + x) * 4 + c] as u32,
                        None => lerp(&self.back_line, 3, layout.cell_x[x], c)
                            .round()
                            .clamp(0.0, 255.0) as u32,
                    };
                    px[c] = if a == 0 {
                        back as u8
                    } else {
                        ((px[c] as u32 * a + back * (256 - a) + 128) >> 8) as u8
                    };
                }
            }
        }
    }
}

/// `picture` scaled to fill `width`×`height`, centred, the overflow cut off (RGBA).
fn cover(picture: &RgbaImage, width: u32, height: u32) -> Vec<u8> {
    let (pw, ph) = picture.dimensions();
    if pw == 0 || ph == 0 {
        return vec![0; width as usize * height as usize * 4];
    }
    let scale = (width as f32 / pw as f32).max(height as f32 / ph as f32);
    let (sw, sh) = (
        ((pw as f32 * scale).round() as u32).max(width),
        ((ph as f32 * scale).round() as u32).max(height),
    );
    let scaled = image::imageops::resize(picture, sw, sh, image::imageops::FilterType::Triangle);
    image::imageops::crop_imm(&scaled, (sw - width) / 2, (sh - height) / 2, width, height)
        .to_image()
        .into_raw()
}

/// The frame's RGB averaged down to `cells` (in 0…1), written at `at` into `out`, a grid
/// `stride` cells wide.
fn shrink(
    width: u32,
    height: u32,
    rgba: &[u8],
    (w, h): (usize, usize),
    out: &mut [f32],
    stride: usize,
    (ox, oy): (usize, usize),
) {
    let (fw, fh) = (width as usize, height as usize);
    for y in 0..h {
        let (y0, y1) = span(y, h, fh);
        for x in 0..w {
            let (x0, x1) = span(x, w, fw);
            let mut sum = [0u32; 3];
            for row in y0..y1 {
                for px in rgba[(row * fw + x0) * 4..(row * fw + x1) * 4]
                    .as_chunks::<4>()
                    .0
                {
                    sum[0] += px[0] as u32;
                    sum[1] += px[1] as u32;
                    sum[2] += px[2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as f32 * 255.0;
            let o = ((oy + y) * stride + ox + x) * 3;
            for c in 0..3 {
                out[o + c] = sum[c] as f32 / n;
            }
        }
    }
}

/// The source pixels `[from, to)` that cell `i` of `cells` covers in `len` pixels.
fn span(i: usize, cells: usize, len: usize) -> (usize, usize) {
    let from = (i * len / cells).min(len - 1);
    let to = ((i + 1) * len / cells).clamp(from + 1, len);
    (from, to)
}

/// Pixel centres aligned.
fn taps(out: usize, len: usize) -> Vec<Tap> {
    (0..out)
        .map(|i| {
            let s = ((i as f32 + 0.5) * len as f32 / out as f32 - 0.5).clamp(0.0, (len - 1) as f32);
            let a = s.floor() as usize;
            (a, (a + 1).min(len - 1), s - a as f32)
        })
        .collect()
}

/// An empty grid gives an empty line.
fn lerp_rows(grid: &[f32], w: usize, ch: usize, (a, b, t): Tap, out: &mut Vec<f32>) {
    out.clear();
    if grid.is_empty() {
        return;
    }
    let (ra, rb) = (
        &grid[a * w * ch..(a + 1) * w * ch],
        &grid[b * w * ch..(b + 1) * w * ch],
    );
    out.extend(ra.iter().zip(rb).map(|(p, q)| p + (q - p) * t));
}

fn lerp(line: &[f32], ch: usize, (a, b, t): Tap, c: usize) -> f32 {
    let (p, q) = (line[a * ch + c], line[b * ch + c]);
    p + (q - p) * t
}

fn sample(grid: &[f32], w: usize, (ya, yb, ty): Tap, (xa, xb, tx): Tap) -> f32 {
    let top = grid[ya * w + xa] + (grid[ya * w + xb] - grid[ya * w + xa]) * tx;
    let bottom = grid[yb * w + xa] + (grid[yb * w + xb] - grid[yb * w + xa]) * tx;
    top + (bottom - top) * ty
}

/// A box blur of `radius` cells across and then down, the edges repeated.
fn box_blur(grid: &mut [f32], w: usize, h: usize, ch: usize, radius: usize, tmp: &mut Vec<f32>) {
    for y in 0..h {
        blur_line(grid, y * w * ch, ch, w, ch, radius, tmp);
    }
    for x in 0..w {
        blur_line(grid, x * ch, w * ch, h, ch, radius, tmp);
    }
}

fn blur_line(
    grid: &mut [f32],
    start: usize,
    step: usize,
    len: usize,
    ch: usize,
    radius: usize,
    tmp: &mut Vec<f32>,
) {
    tmp.clear();
    tmp.resize(len * ch, 0.0);
    let n = (2 * radius + 1) as f32;
    let at = |i: isize| start + i.clamp(0, len as isize - 1) as usize * step;
    let r = radius as isize;
    for c in 0..ch {
        let mut sum: f32 = (-r..=r).map(|i| grid[at(i) + c]).sum();
        for i in 0..len as isize {
            tmp[i as usize * ch + c] = sum / n;
            sum += grid[at(i + r + 1) + c] - grid[at(i - r) + c];
        }
    }
    for i in 0..len {
        let o = start + i * step;
        grid[o..o + ch].copy_from_slice(&tmp[i * ch..(i + 1) * ch]);
    }
}

/// The model's likelihood made firmer: unsure pixels lean to the side they are nearer.
fn edge(a: f32) -> f32 {
    let t = ((a - 0.25) / 0.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A processor for `w`×`h` frames whose mask is `mask` everywhere (none when negative).
    fn without_model(mask: f32, w: u32, h: u32) -> Processor {
        Processor {
            model: Model::Broken,
            layout: Some(Layout::new(w, h)),
            mask: if mask < 0.0 {
                Vec::new()
            } else {
                vec![mask; MW * MH]
            },
            ..Processor::default()
        }
    }

    fn picture(rgb: [u8; 3]) -> Wanted {
        Wanted {
            kind: CameraBackground::Picture,
            picture: Some(Arc::new(RgbaImage::from_pixel(
                9,
                5,
                image::Rgba([rgb[0], rgb[1], rgb[2], 255]),
            ))),
        }
    }

    const SIZES: [(u32, u32); 7] = [
        (1, 1),
        (7, 5),
        (5, 7),
        (641, 481),
        (640, 480),
        (1280, 720),
        (480, 640),
    ];

    #[test]
    fn the_model_loads_and_finds_nobody_in_a_grey_frame() {
        let plan = load_model().expect("model");
        let tensor = Tensor::from_shape(&[1, MH, MW, 3], &vec![0.5f32; MW * MH * 3]).unwrap();
        let out = plan.run(tvec!(tensor.into())).unwrap();
        let view = out[0].try_as_plain_ram().unwrap();
        let mask = view.as_slice::<f32>().unwrap();
        assert_eq!(mask.len(), MW * MH);
        assert!(mask.iter().all(|m| (0.0..=1.0).contains(m)));
        assert!(mask.iter().sum::<f32>() / ((MW * MH) as f32) < 0.2);
    }

    #[test]
    fn you_stay_as_you_are_at_any_size() {
        for (w, h) in SIZES {
            for wanted in [
                Wanted {
                    kind: CameraBackground::Blur,
                    picture: None,
                },
                picture([0, 160, 90]),
            ] {
                let mut p = without_model(1.0, w, h);
                let frame: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8 | 1).collect();
                let mut px = frame.clone();
                px.extend([9; 12]);
                p.apply(&wanted, w, h, &mut px);
                let want: Vec<u8> = frame
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2], 255])
                    .collect();
                assert_eq!(&px[..want.len()], &want[..], "{w}×{h}");
                assert_eq!(&px[want.len()..], &[9; 12], "the rest is left alone");
            }
        }
    }

    #[test]
    fn without_a_mask_the_whole_frame_is_background() {
        for (w, h) in SIZES {
            let mut p = without_model(-1.0, w, h);
            let mut px = vec![200u8; (w * h * 4) as usize];
            p.apply(&picture([0, 160, 90]), w, h, &mut px);
            assert!(
                px.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| *p == [0, 160, 90, 255]),
                "{w}×{h}"
            );
            let mut p = without_model(-1.0, w, h);
            let mut px = vec![200u8; (w * h * 4) as usize];
            let blur = Wanted {
                kind: CameraBackground::Blur,
                picture: None,
            };
            p.apply(&blur, w, h, &mut px);
            assert!(
                px.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| *p == [200, 200, 200, 255])
            );
        }
    }

    #[test]
    fn a_picture_without_its_file_blurs() {
        let mut p = without_model(0.0, 64, 36);
        let mut px = vec![100u8; 64 * 36 * 4];
        let missing = Wanted {
            kind: CameraBackground::Picture,
            picture: None,
        };
        p.apply(&missing, 64, 36, &mut px);
        assert!(
            px.as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [100, 100, 100, 255])
        );
    }

    #[test]
    fn off_and_short_frames_change_nothing_and_forget_the_mask() {
        let mut p = without_model(0.0, 2, 2);
        let mut px = vec![3u8; 16];
        p.apply(&Wanted::default(), 2, 2, &mut px);
        assert_eq!(px, vec![3u8; 16]);
        assert!(p.mask.is_empty());
        let mut p = without_model(0.0, 3, 3);
        p.apply(&picture([1, 2, 3]), 3, 3, &mut px);
        assert_eq!(px, vec![3u8; 16], "shorter than 3×3");
    }

    #[test]
    fn a_new_picture_replaces_the_old_one() {
        let mut p = without_model(0.0, 8, 8);
        let mut px = vec![0u8; 8 * 8 * 4];
        p.apply(&picture([1, 1, 1]), 8, 8, &mut px);
        p.apply(&picture([2, 2, 2]), 8, 8, &mut px);
        assert_eq!(&px[..4], &[2, 2, 2, 255]);
    }

    #[test]
    fn a_new_frame_size_forgets_the_mask() {
        let mut p = without_model(1.0, 8, 8);
        let mut px = vec![0u8; 16 * 9 * 4];
        let blur = Wanted {
            kind: CameraBackground::Blur,
            picture: None,
        };
        p.apply(&blur, 16, 9, &mut px);
        assert!(p.mask.is_empty(), "the old mask fits another letterbox");
    }

    #[test]
    fn a_slow_computer_runs_the_model_every_other_frame() {
        assert!(due(true, true, 1), "always when there is no mask yet");
        assert!(due(false, false, 1) && due(false, false, 2));
        assert!(!due(false, true, 1) && due(false, true, 2));
    }

    #[test]
    fn a_4_by_3_frame_is_letterboxed_into_the_model() {
        let l = Layout::new(640, 480);
        assert_eq!(l.area, (32, 0, 192, 144));
        let l = Layout::new(1280, 720);
        assert_eq!(l.area, (0, 0, 256, 144));
        let l = Layout::new(480, 640);
        assert_eq!(l.area.3, 144);
        assert!(
            l.mask_x
                .iter()
                .all(|t| t.0 >= l.area.0 && t.1 < l.area.0 + l.area.2)
        );
    }

    #[test]
    fn a_box_blur_keeps_a_flat_grid_flat_and_spreads_a_spike() {
        let mut tmp = Vec::new();
        let mut flat = vec![3.0; 10 * 5];
        box_blur(&mut flat, 10, 5, 1, 2, &mut tmp);
        assert!(flat.iter().all(|v| (v - 3.0).abs() < 1e-5));
        let mut spike = vec![0.0; 9];
        spike[4] = 9.0;
        box_blur(&mut spike, 9, 1, 1, 1, &mut tmp);
        assert_eq!(&spike[3..6], &[3.0, 3.0, 3.0]);
    }

    #[test]
    fn the_picture_covers_the_frame() {
        let picture = RgbaImage::from_pixel(100, 100, image::Rgba([1, 2, 3, 255]));
        let out = cover(&picture, 64, 36);
        assert_eq!(out.len(), 64 * 36 * 4);
        assert_eq!(&out[..4], &[1, 2, 3, 255]);
    }

    /// `KUMO_SEGMENT_TEST=<picture> cargo test -p kumo-app --release segment_a_picture --
    /// --ignored --nocapture`: writes the blurred and the replaced picture next to it.
    #[test]
    #[ignore]
    fn segment_a_picture() {
        let path = std::env::var("KUMO_SEGMENT_TEST").expect("KUMO_SEGMENT_TEST");
        let img = image::open(&path).unwrap().to_rgba8();
        let (w, h) = img.dimensions();
        let blur = Wanted {
            kind: CameraBackground::Blur,
            picture: None,
        };
        let mut p = Processor::default();
        let mut px = img.clone().into_raw();
        let started = Instant::now();
        p.apply(&blur, w, h, &mut px);
        eprintln!("first frame (with loading) {:?}", started.elapsed());
        for _ in 0..10 {
            let mut px = img.clone().into_raw();
            let started = Instant::now();
            p.apply(&blur, w, h, &mut px);
            eprintln!("a frame {:?} (average {:?})", started.elapsed(), p.cost);
        }
        let mut px = img.clone().into_raw();
        p.apply(&blur, w, h, &mut px);
        RgbaImage::from_raw(w, h, px)
            .unwrap()
            .save(format!("{path}.blur.png"))
            .unwrap();
        let mut px = img.into_raw();
        p.apply(&picture([0, 160, 90]), w, h, &mut px);
        RgbaImage::from_raw(w, h, px)
            .unwrap()
            .save(format!("{path}.picture.png"))
            .unwrap();
    }
}

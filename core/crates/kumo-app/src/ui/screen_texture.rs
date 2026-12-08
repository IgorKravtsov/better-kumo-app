//! A shared screen drawn from one GPU texture that each new frame is written into as it is
//! drawn (`queue.write_texture`), fitted and centred in the widget.
//!
//! iced's image widget made each frame a new picture: pictures of 2 MB or more go up to the GPU
//! through one background worker, and until a frame is in nothing is drawn for it. Two earlier
//! frames were kept under the newest to hide that, but with the chat open its pictures shared
//! the worker and the screen still flickered empty; and every frame was a new texture. Here a
//! frame is on screen the moment it is drawn, in the same texture as the one before.

use std::sync::Arc;

use iced::widget::shader::{self, Viewport};
use iced::{Rectangle, mouse, wgpu};

/// A frame of the shared screen: RGBA pixels, and an id that changes with each new frame.
#[derive(Clone)]
pub struct ScreenFrame {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<Vec<u8>>,
}

impl std::fmt::Debug for ScreenFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ScreenFrame #{} {}×{}", self.id, self.width, self.height)
    }
}

impl ScreenFrame {
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            width,
            height,
            pixels: Arc::new(pixels),
        }
    }
}

/// The widget's program: draws `frame`, sharpened when `sharpen` (see [`SHARPNESS`]).
pub struct Screen {
    pub frame: ScreenFrame,
    pub sharpen: bool,
}

/// How hard a sharpened screen is sharpened, 0 to 1 (AMD's contrast-adaptive sharpening). The
/// codec keeps colour at half resolution and smooths fine detail; at 0.6 text gets its edges
/// back without halos round it.
pub const SHARPNESS: f32 = 0.6;

impl<Message> shader::Program<Message> for Screen {
    type State = ();
    type Primitive = Primitive;

    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Primitive {
        Primitive {
            frame: self.frame.clone(),
            sharpen: self.sharpen,
        }
    }
}

#[derive(Debug)]
pub struct Primitive {
    frame: ScreenFrame,
    sharpen: bool,
}

/// Where a picture of `w`×`h` sits in `bounds` (fitted, centred), in logical pixels.
pub fn fit(w: f32, h: f32, bounds: Rectangle) -> Rectangle {
    let scale = (bounds.width / w).min(bounds.height / h);
    let (fw, fh) = (w * scale, h * scale);
    Rectangle {
        x: bounds.x + (bounds.width - fw) / 2.0,
        y: bounds.y + (bounds.height - fh) / 2.0,
        width: fw,
        height: fh,
    }
}

impl shader::Primitive for Primitive {
    type Pipeline = Pipeline;

    fn prepare(
        &self,
        pipeline: &mut Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        let f = &self.frame;
        if f.width == 0 || f.height == 0 || f.pixels.len() < (f.width * f.height * 4) as usize {
            pipeline.drawable = false;
            return;
        }
        pipeline.used = true;
        pipeline.upload(device, queue, f);
        // The fitted picture in clip space (y up). iced sets the render pass's viewport to the
        // widget's bounds, so clip space spans the widget, not the window.
        let local = Rectangle::with_size(bounds.size());
        let r = fit(f.width as f32, f.height as f32, local);
        let to_x = |x: f32| x / local.width * 2.0 - 1.0;
        let to_y = |y: f32| 1.0 - y / local.height * 2.0;
        let rect = [
            to_x(r.x),
            to_y(r.y),
            to_x(r.x + r.width),
            to_y(r.y + r.height),
        ];
        let params = [
            1.0 / f.width as f32,
            1.0 / f.height as f32,
            if self.sharpen { SHARPNESS } else { 0.0 },
            0.0,
        ];
        queue.write_buffer(&pipeline.uniform, 0, bytemuck_f32(&rect));
        queue.write_buffer(&pipeline.uniform, 16, bytemuck_f32(&params));
        pipeline.drawable = true;
    }

    fn draw(&self, pipeline: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if let (true, Some(bind)) = (pipeline.drawable, &pipeline.bind) {
            pass.set_pipeline(&pipeline.render);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..4, 0..1);
        }
        true
    }
}

fn bytemuck_f32(v: &[f32; 4]) -> &[u8] {
    // SAFETY: four f32s are 16 plain bytes; the slice borrows `v`.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), 16) }
}

/// The GPU side, shared by every [`Primitive`]: one texture, resized when the frames' size
/// changes and written over by each new frame.
pub struct Pipeline {
    render: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    texture: Option<(wgpu::Texture, u32, u32)>,
    texture_format: wgpu::TextureFormat,
    bind: Option<wgpu::BindGroup>,
    frame_id: u64,
    drawable: bool,
    /// Drawn this frame; a frame without it lets the texture go (`trim`).
    used: bool,
}

impl Pipeline {
    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, f: &ScreenFrame) {
        if self.frame_id == f.id && self.texture.is_some() {
            return;
        }
        let fits = matches!(&self.texture, Some((_, w, h)) if (*w, *h) == (f.width, f.height));
        if !fits {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("kumo shared screen"),
                size: wgpu::Extent3d {
                    width: f.width,
                    height: f.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.texture_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("kumo shared screen"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            }));
            self.texture = Some((texture, f.width, f.height));
        }
        if let Some((texture, _, _)) = &self.texture {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &f.pixels[..(f.width * f.height * 4) as usize],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(f.width * 4),
                    rows_per_image: Some(f.height),
                },
                wgpu::Extent3d {
                    width: f.width,
                    height: f.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.frame_id = f.id;
    }
}

/// sRGB only when the render target is, so the frame's bytes reach the screen unchanged.
fn texture_format(target: wgpu::TextureFormat) -> wgpu::TextureFormat {
    if target.is_srgb() {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}

const SHADER: &str = r#"
// rect: the picture in clip space; params: one texel (x, y), sharpness 0..1.
struct U { rect: vec4<f32>, params: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var t: texture_2d<f32>;
@group(0) @binding(2) var s: sampler;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
    let x = mix(u.rect.x, u.rect.z, uv.x);
    let y = mix(u.rect.y, u.rect.w, uv.y);
    var out: Out;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = uv;
    return out;
}

// Contrast-adaptive sharpening (after AMD FidelityFX CAS): a cross of texels one apart, weighed
// less where they already span a wide range, so strong edges do not ring and flat areas keep
// their noise down.
@fragment
fn fs(input: Out) -> @location(0) vec4<f32> {
    let e = textureSample(t, s, input.uv);
    let k = u.params.z;
    let dx = vec2<f32>(u.params.x, 0.0);
    let dy = vec2<f32>(0.0, u.params.y);
    let b = textureSample(t, s, input.uv - dy).rgb;
    let d = textureSample(t, s, input.uv - dx).rgb;
    let f = textureSample(t, s, input.uv + dx).rgb;
    let h = textureSample(t, s, input.uv + dy).rgb;
    if k <= 0.0 {
        return e;
    }
    let mn = min(e.rgb, min(min(b, d), min(f, h)));
    let mx = max(e.rgb, max(max(b, d), max(f, h)));
    let amp = sqrt(clamp(min(mn, 1.0 - mx) / max(mx, vec3<f32>(1e-5)), vec3<f32>(0.0), vec3<f32>(1.0)));
    let w = -amp / mix(8.0, 5.0, k);
    let rgb = (e.rgb + (b + d + f + h) * w) / (1.0 + 4.0 * w);
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), e.a);
}
"#;

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kumo shared screen"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kumo shared screen"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kumo shared screen"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let render = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("kumo shared screen"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kumo shared screen"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kumo shared screen"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            render,
            layout,
            sampler,
            uniform,
            texture: None,
            texture_format: texture_format(format),
            bind: None,
            frame_id: 0,
            drawable: false,
            used: false,
        }
    }

    /// After a frame with no shared screen on it, its texture goes (17 MB for a 2560 px
    /// screen): the view closed.
    fn trim(&mut self) {
        if !self.used && self.texture.is_some() {
            self.texture = None;
            self.bind = None;
            self.frame_id = 0;
        }
        self.used = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_fitted_and_centred() {
        let r = fit(
            1600.0,
            900.0,
            Rectangle::new(iced::Point::new(10.0, 0.0), iced::Size::new(800.0, 900.0)),
        );
        assert_eq!((r.width, r.height), (800.0, 450.0));
        assert_eq!((r.x, r.y), (10.0, 225.0));
    }

    #[test]
    fn the_texture_is_srgb_only_on_an_srgb_target() {
        use wgpu::TextureFormat::*;
        assert_eq!(texture_format(Bgra8Unorm), Rgba8Unorm);
        assert_eq!(texture_format(Bgra8UnormSrgb), Rgba8UnormSrgb);
        assert_eq!(texture_format(Rgba8Unorm), Rgba8Unorm);
        assert_eq!(texture_format(Rgba8UnormSrgb), Rgba8UnormSrgb);
    }

    #[test]
    fn each_frame_has_its_own_id() {
        let a = ScreenFrame::new(1, 1, vec![0; 4]);
        let b = ScreenFrame::new(1, 1, vec![0; 4]);
        assert_ne!(a.id, b.id);
    }
}

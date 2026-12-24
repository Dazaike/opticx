//! wgpu compositor. All processing textures are non-sRGB `Rgba8Unorm`; the
//! shaders work on gamma-encoded values, like the WebGL original.

use std::{collections::HashMap, sync::Mutex};

use eframe::egui_wgpu::wgpu::{self, util::DeviceExt};

use crate::{
    decode::Nv12Frame,
    scene::{Filters, Overlay, Scene},
    transform,
};

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Broadcast and screenshot size.
pub const OUTPUT: (u32, u32) = (3840, 2160);
/// Largest overlay image edge uploaded to the GPU.
pub const MAX_OVERLAY_EDGE: u32 = 4096;

const TARGET_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC);

/// Cells down the picture for an effect slider: `fine` near 0, `coarse` at 100.
fn effect_rows(amount: f32, fine: f32, coarse: f32) -> f32 {
    (fine * (coarse / fine).powf(amount.clamp(0.0, 100.0) / 100.0)).round()
}

/// Pipeline, bindings and vertex count of one draw.
type Draw<'a> = (
    &'a wgpu::RenderPipeline,
    &'a [(u32, wgpu::BindingResource<'a>)],
    u32,
);

/// Pipelines and the overlay texture cache, shared by the UI and engine.
pub struct Compositor {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    convert: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
    obs: wgpu::RenderPipeline,
    camera: wgpu::RenderPipeline,
    overlay: wgpu::RenderPipeline,
    gauss: wgpu::RenderPipeline,
    pack_y: wgpu::RenderPipeline,
    pack_uv: wgpu::RenderPipeline,
    low_quality: wgpu::RenderPipeline,
    pixelate: wgpu::RenderPipeline,
    /// Time base of the old-camera grain.
    epoch: std::time::Instant,
    linear: wgpu::Sampler,
    overlays: Mutex<HashMap<u64, OverlayGpu>>,
}

/// The processed camera texture that compositing samples.
#[derive(Clone)]
pub struct Source {
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

/// Ping-pong render targets of one size.
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    textures: [wgpu::Texture; 2],
    views: [wgpu::TextureView; 2],
}

impl Canvas {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let textures = [0, 1].map(|_| texture(device, width, height, 1, FORMAT, TARGET_USAGE));
        let views = [view(&textures[0]), view(&textures[1])];
        Self {
            width,
            height,
            textures,
            views,
        }
    }

    pub fn texture(&self, index: usize) -> &wgpu::Texture {
        &self.textures[index]
    }

    pub fn view(&self, index: usize) -> &wgpu::TextureView {
        &self.views[index]
    }
}

/// Y and packed-UV render targets for [`Compositor::pack_nv12`].
pub struct PackTargets {
    width: u32,
    height: u32,
    y: wgpu::Texture,
    uv: wgpu::Texture,
}

impl PackTargets {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            y: texture(device, width / 4, height, 1, FORMAT, TARGET_USAGE),
            uv: texture(device, width / 4, height / 2, 1, FORMAT, TARGET_USAGE),
        }
    }

    /// A buffer that holds one packed NV12 frame and can be mapped.
    pub fn readback_buffer(&self, device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nv12 readback"),
            size: u64::from(self.width) * u64::from(self.height) * 3 / 2,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        })
    }
}

fn texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    levels: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn level_view(texture: &wgpu::Texture, level: u32) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

fn mip_count(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

fn write(queue: &wgpu::Queue, texture: &wgpu::Texture, data: &[u8], row: u32) {
    let size = texture.size();
    queue.write_texture(
        texture.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(row),
            rows_per_image: Some(size.height),
        },
        size,
    );
}

impl Compositor {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let module = device.create_shader_module(wgpu::include_wgsl!("shaders.wgsl"));
        let pipeline = |vertex: &str, fragment: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let full = |fragment| pipeline("vs_full", fragment, None);
        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            convert: full("fs_convert"),
            blit: full("fs_blit"),
            obs: full("fs_obs"),
            camera: pipeline(
                "vs_camera",
                "fs_camera",
                Some(wgpu::BlendState::ALPHA_BLENDING),
            ),
            overlay: full("fs_overlay"),
            gauss: full("fs_blur"),
            pack_y: full("fs_pack_y"),
            pack_uv: full("fs_pack_uv"),
            low_quality: full("fs_low_quality"),
            pixelate: full("fs_pixelate"),
            epoch: std::time::Instant::now(),
            linear,
            overlays: Mutex::default(),
            device,
            queue,
        }
    }

    fn uniform<T: bytemuck::Pod>(&self, value: &T) -> wgpu::Buffer {
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::bytes_of(value),
                usage: wgpu::BufferUsages::UNIFORM,
            })
    }

    /// Records one draw into `target`; `clear` of `None` keeps its contents.
    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clear: Option<wgpu::Color>,
        draw: Option<Draw>,
    ) {
        let bind = draw.map(|(pipeline, entries, vertices)| {
            let entries: Vec<_> = entries
                .iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                })
                .collect();
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            });
            (pipeline, group, vertices)
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some((pipeline, group, vertices)) = &bind {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..*vertices, 0..1);
        }
    }

    fn full(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        entries: &[(u32, wgpu::BindingResource)],
    ) {
        self.draw(
            encoder,
            target,
            Some(wgpu::Color::TRANSPARENT),
            Some((pipeline, entries, 3)),
        );
    }

    fn build_mips(&self, encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) {
        for level in 1..texture.mip_level_count() {
            let from = level_view(texture, level - 1);
            self.full(
                encoder,
                &level_view(texture, level),
                &self.blit,
                &[
                    (1, wgpu::BindingResource::TextureView(&from)),
                    (2, wgpu::BindingResource::Sampler(&self.linear)),
                ],
            );
        }
    }

    fn camera_sampler(&self, filters: &Filters) -> wgpu::Sampler {
        let nearest = filters.texture_filter == 0;
        let mipmapped = filters.texture_filter >= 2;
        let filter = if nearest {
            wgpu::FilterMode::Nearest
        } else {
            wgpu::FilterMode::Linear
        };
        self.device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: filter,
            min_filter: filter,
            mipmap_filter: if mipmapped {
                wgpu::MipmapFilterMode::Linear
            } else {
                wgpu::MipmapFilterMode::Nearest
            },
            lod_max_clamp: if mipmapped { 32.0 } else { 0.0 },
            anisotropy_clamp: if filters.texture_filter == 3 {
                filters.anisotropy.clamp(1, 16) as u16
            } else {
                1
            },
            ..Default::default()
        })
    }

    /// Draws camera and visible overlays into `canvas`, returning the index of
    /// the texture holding the result. `background` is a grey level.
    pub fn compose(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        canvas: &Canvas,
        source: Option<&Source>,
        scene: &Scene,
        inset: f32,
        background: f64,
    ) -> usize {
        let clear = wgpu::Color {
            r: background,
            g: background,
            b: background,
            a: 1.0,
        };
        match source {
            None => self.draw(encoder, canvas.view(0), Some(clear), None),
            Some(src) => {
                let f = &scene.filters;
                let m = transform::matrix(
                    &scene.transform,
                    Some((src.width, src.height)),
                    (canvas.width, canvas.height),
                    inset,
                );
                // OBS sharpening already ran as stacked passes on the source.
                let sharpen = if f.sharpen_method == 11 {
                    0.0
                } else {
                    f.sharpen
                };
                let uniform = self.uniform::<[f32; 24]>(&[
                    m[0],
                    m[1],
                    m[2],
                    0.0,
                    m[3],
                    m[4],
                    m[5],
                    0.0,
                    m[6],
                    m[7],
                    m[8],
                    0.0,
                    src.width as f32,
                    src.height as f32,
                    sharpen,
                    f.sharpen_method as f32,
                    f.cas_quality as f32,
                    f.cas_halo_limit,
                    f.brightness,
                    f.contrast,
                    f.saturation,
                    f.hue,
                    f.gamma,
                    f.opacity,
                ]);
                let sampler = self.camera_sampler(f);
                self.draw(
                    encoder,
                    canvas.view(0),
                    Some(clear),
                    Some((
                        &self.camera,
                        &[
                            (0, uniform.as_entire_binding()),
                            (1, wgpu::BindingResource::TextureView(&src.view)),
                            (2, wgpu::BindingResource::Sampler(&sampler)),
                        ],
                        6,
                    )),
                );
            }
        }

        self.overlays
            .lock()
            .unwrap()
            .retain(|id, _| scene.overlays.iter().any(|o| o.id == *id));
        let mut current = 0;
        for overlay in scene.overlays.iter().filter(|o| o.visible) {
            if self.draw_overlay(encoder, canvas, current, overlay, scene.editor_width) {
                current = 1 - current;
            }
        }

        // Skipped on an empty picture so grain never crawls over a blank preview.
        if source.is_some() || scene.overlays.iter().any(|o| o.visible) {
            let f = &scene.filters;
            let seed = ((self.epoch.elapsed().as_millis() / 33) % 1024) as f32;
            for (pipeline, amount, fine, coarse) in [
                (&self.low_quality, f.low_quality, 720.0, 120.0),
                (&self.pixelate, f.pixelate, 360.0, 18.0),
            ] {
                if amount <= 0.0 {
                    continue;
                }
                let uniform = self.uniform::<[f32; 4]>(&[
                    effect_rows(amount, fine, coarse),
                    amount.min(100.0) / 100.0,
                    f.low_quality_style as f32,
                    seed,
                ]);
                self.full(
                    encoder,
                    canvas.view(1 - current),
                    pipeline,
                    &[
                        (0, uniform.as_entire_binding()),
                        (1, wgpu::BindingResource::TextureView(canvas.view(current))),
                        (2, wgpu::BindingResource::Sampler(&self.linear)),
                    ],
                );
                current = 1 - current;
            }
        }
        current
    }

    fn draw_overlay(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        canvas: &Canvas,
        backdrop: usize,
        overlay: &Overlay,
        editor_width: f32,
    ) -> bool {
        let (cw, ch) = (canvas.width as f32, canvas.height as f32);
        let (iw, ih) = (overlay.image.width as f32, overlay.image.height as f32);
        let (box_w, box_h) = (overlay.width * cw, overlay.height * ch);
        let scale = (box_w / iw).min(box_h / ih);
        if scale.is_nan() || scale <= 0.0 {
            return false;
        }

        // Blur radius is in editor points; convert to image pixels using the
        // drawn width as a fraction of the 16:9 stage.
        let sigma = (overlay.filters.blur > 0.0).then(|| {
            let fraction = overlay.width.min(overlay.height * (9.0 / 16.0) * iw / ih);
            let points = fraction
                * if editor_width > 0.0 {
                    editor_width
                } else {
                    1000.0
                };
            overlay.filters.blur / points * iw
        });
        let (image, pad) = self.overlay_texture(overlay, sigma.filter(|s| *s > 0.1));

        let angle = (overlay.rotation as f32).to_radians();
        let (sin, cos) = angle.sin_cos();
        let flip = |f: bool| if f { -1.0 } else { 1.0 };
        let f = &overlay.filters;
        let uniform = self.uniform::<[f32; 16]>(&[
            overlay.x * cw + box_w / 2.0,
            overlay.y * ch + box_h / 2.0,
            iw * scale * pad[0],
            ih * scale * pad[1],
            cos,
            sin,
            flip(overlay.flip_h),
            flip(overlay.flip_v),
            f.brightness,
            f.contrast,
            f.saturation,
            f.hue.to_radians(),
            overlay.opacity,
            f32::from_bits(overlay.blend as u32),
            0.0,
            0.0,
        ]);
        self.full(
            encoder,
            canvas.view(1 - backdrop),
            &self.overlay,
            &[
                (0, uniform.as_entire_binding()),
                (1, wgpu::BindingResource::TextureView(canvas.view(backdrop))),
                (2, wgpu::BindingResource::Sampler(&self.linear)),
                (3, wgpu::BindingResource::TextureView(&image)),
            ],
        );
        true
    }

    /// The overlay's premultiplied texture, blurred by `sigma` image pixels,
    /// plus how much larger than the image that texture is on each axis.
    ///
    /// Uploads and blurs are submitted here so the other thread can use a
    /// cached entry as soon as it sees it.
    fn overlay_texture(
        &self,
        overlay: &Overlay,
        sigma: Option<f32>,
    ) -> (wgpu::TextureView, [f32; 2]) {
        let mut cache = self.overlays.lock().unwrap();
        let entry = cache
            .entry(overlay.id)
            .or_insert_with(|| self.upload_overlay(overlay));
        let Some(sigma) = sigma else {
            return (entry.view.clone(), [1.0, 1.0]);
        };
        match &entry.blurred {
            Some((key, view, pad)) if *key == sigma.to_bits() => (view.clone(), *pad),
            _ => {
                let (view, pad) = self.blur(&entry.view, overlay, sigma);
                entry.blurred = Some((sigma.to_bits(), view.clone(), pad));
                (view, pad)
            }
        }
    }

    fn upload_overlay(&self, overlay: &Overlay) -> OverlayGpu {
        let image = &overlay.image;
        let mut pixels = image.rgba.clone();
        for p in pixels.as_chunks_mut::<4>().0 {
            let a = u16::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
        let tex = texture(
            &self.device,
            image.width,
            image.height,
            mip_count(image.width, image.height),
            FORMAT,
            TARGET_USAGE | wgpu::TextureUsages::COPY_DST,
        );
        self.queue.write_texture(
            tex.as_image_copy(),
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            tex.size(),
        );
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.build_mips(&mut encoder, &tex);
        self.queue.submit([encoder.finish()]);
        OverlayGpu {
            view: view(&tex),
            blurred: None,
        }
    }

    fn blur(
        &self,
        image: &wgpu::TextureView,
        overlay: &Overlay,
        sigma: f32,
    ) -> (wgpu::TextureView, [f32; 2]) {
        let (iw, ih) = (overlay.image.width as f32, overlay.image.height as f32);
        let factor = if sigma > 4.0 {
            (sigma / 4.0).ceil()
        } else {
            1.0
        };
        let (sw, sh) = ((iw / factor).ceil(), (ih / factor).ceil());
        let sigma = sigma * sw / iw;
        let pad = (3.0 * sigma).ceil();
        let (tw, th) = ((sw + 2.0 * pad) as u32, (sh + 2.0 * pad) as u32);
        let target = || view(&texture(&self.device, tw, th, 1, FORMAT, TARGET_USAGE));
        let (horizontal, out) = (target(), target());

        let mut encoder = self.device.create_command_encoder(&Default::default());
        let passes = [
            (
                &horizontal,
                image,
                [1.0, 0.0, pad, pad, sw, sh, sigma, (iw / sw).log2()],
            ),
            (
                &out,
                &horizontal,
                [0.0, 1.0, 0.0, 0.0, tw as f32, th as f32, sigma, 0.0],
            ),
        ];
        for (into, from, params) in passes {
            let uniform = self.uniform(&params);
            self.full(
                &mut encoder,
                into,
                &self.gauss,
                &[
                    (0, uniform.as_entire_binding()),
                    (1, wgpu::BindingResource::TextureView(from)),
                    (2, wgpu::BindingResource::Sampler(&self.linear)),
                ],
            );
        }
        self.queue.submit([encoder.finish()]);
        (out, [tw as f32 / sw, th as f32 / sh])
    }

    /// Converts a composed canvas to NV12 and copies it into `buffer`
    /// (Y at 0, interleaved UV after it).
    pub fn pack_nv12(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        targets: &PackTargets,
        buffer: &wgpu::Buffer,
    ) {
        let input = [(1, wgpu::BindingResource::TextureView(source))];
        self.full(encoder, &view(&targets.y), &self.pack_y, &input);
        self.full(encoder, &view(&targets.uv), &self.pack_uv, &input);
        let luma = u64::from(targets.width) * u64::from(targets.height);
        for (tex, offset) in [(&targets.y, 0), (&targets.uv, luma)] {
            encoder.copy_texture_to_buffer(
                tex.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(targets.width),
                        rows_per_image: Some(tex.height()),
                    },
                },
                tex.size(),
            );
        }
    }

    /// Submits `encoder` and returns the texture's RGBA bytes. Blocks on the GPU.
    pub fn read_rgba(
        &self,
        mut encoder: wgpu::CommandEncoder,
        texture: &wgpu::Texture,
    ) -> Result<Vec<u8>, String> {
        let (width, height) = (texture.width(), texture.height());
        let row = width * 4;
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rgba readback"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|e| e.to_string())?;
        let data = buffer.get_mapped_range(..).map_err(|e| e.to_string())?;
        Ok(data
            .chunks_exact(stride as usize)
            .flat_map(|line| &line[..row as usize])
            .copied()
            .collect())
    }
}

struct OverlayGpu {
    view: wgpu::TextureView,
    /// `(sigma bits, texture, padded size / image size)`.
    blurred: Option<(u32, wgpu::TextureView, [f32; 2])>,
}

/// Turns decoded NV12 frames into the camera [`Source`] texture.
#[derive(Default)]
pub struct SourcePrep {
    planes: Option<Planes>,
}

struct Planes {
    width: u32,
    height: u32,
    y: wgpu::Texture,
    uv: wgpu::Texture,
    bt709: bool,
    full_range: bool,
    /// Full mip chain; what compositing samples.
    out: wgpu::Texture,
    /// Unsharpened RGB and two scratch targets, for stacked OBS sharpening.
    stack: Option<[wgpu::Texture; 3]>,
}

impl SourcePrep {
    pub fn upload(&mut self, c: &Compositor, frame: &Nv12Frame) {
        let (width, height) = (frame.width, frame.height);
        if width < 2 || height < 2 {
            return;
        }
        let fits = self
            .planes
            .as_ref()
            .is_some_and(|p| (p.width, p.height) == (width, height));
        if !fits {
            let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
            self.planes = Some(Planes {
                width,
                height,
                y: texture(
                    &c.device,
                    width,
                    height,
                    1,
                    wgpu::TextureFormat::R8Unorm,
                    usage,
                ),
                uv: texture(
                    &c.device,
                    width / 2,
                    height / 2,
                    1,
                    wgpu::TextureFormat::Rg8Unorm,
                    usage,
                ),
                bt709: false,
                full_range: false,
                out: texture(
                    &c.device,
                    width,
                    height,
                    mip_count(width, height),
                    FORMAT,
                    TARGET_USAGE,
                ),
                stack: None,
            });
        }
        let planes = self.planes.as_mut().expect("just allocated");
        planes.bt709 = frame.bt709;
        planes.full_range = frame.full_range;
        let (luma, chroma) = frame.data.split_at((width * height) as usize);
        write(&c.queue, &planes.y, luma, width);
        write(&c.queue, &planes.uv, chroma, width);
    }

    /// Converts the last uploaded frame under `filters` and submits the work.
    pub fn render(&mut self, c: &Compositor, filters: &Filters) -> Option<Source> {
        let p = self.planes.as_mut()?;
        let stacked = filters.sharpen_method == 11;
        if stacked && p.stack.is_none() {
            p.stack = Some(
                [0, 1, 2].map(|_| texture(&c.device, p.width, p.height, 1, FORMAT, TARGET_USAGE)),
            );
        } else if !stacked {
            p.stack = None;
        }

        let mut encoder = c.device.create_command_encoder(&Default::default());
        let out = level_view(&p.out, 0);
        let (kr, kb) = if p.bt709 {
            (0.2126, 0.0722)
        } else {
            (0.299, 0.114)
        };
        let uniform = c.uniform::<[f32; 4]>(&[kr, kb, f32::from(u8::from(p.full_range)), 0.0]);
        let (y, uv) = (view(&p.y), view(&p.uv));
        let stack: Option<[wgpu::TextureView; 3]> = p
            .stack
            .as_ref()
            .map(|s| [view(&s[0]), view(&s[1]), view(&s[2])]);
        c.full(
            &mut encoder,
            stack.as_ref().map_or(&out, |s| &s[0]),
            &c.convert,
            &[
                (0, uniform.as_entire_binding()),
                (1, wgpu::BindingResource::TextureView(&y)),
                (2, wgpu::BindingResource::Sampler(&c.linear)),
                (3, wgpu::BindingResource::TextureView(&uv)),
            ],
        );
        if let Some(stack) = &stack {
            let passes = filters.obs_sharpen_passes.clamp(1, 4) as usize;
            let strength = c.uniform::<[f32; 4]>(&[filters.sharpen / 100.0, 0.0, 0.0, 0.0]);
            let mut input = &stack[0];
            for pass in 0..passes {
                let output = if pass + 1 == passes {
                    &out
                } else {
                    &stack[1 + pass % 2]
                };
                c.full(
                    &mut encoder,
                    output,
                    &c.obs,
                    &[
                        (0, strength.as_entire_binding()),
                        (1, wgpu::BindingResource::TextureView(input)),
                        (2, wgpu::BindingResource::Sampler(&c.linear)),
                    ],
                );
                input = output;
            }
        }
        if filters.texture_filter >= 2 {
            c.build_mips(&mut encoder, &p.out);
        }
        c.queue.submit([encoder.finish()]);
        Some(Source {
            view: view(&p.out),
            width: p.width,
            height: p.height,
        })
    }
}

/// A device without a window, for tests and the smoke example.
pub fn headless_device() -> Result<(wgpu::Device, wgpu::Queue), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .map_err(|e| e.to_string())?;
    pollster::block_on(adapter.request_device(&Default::default())).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::scene::{BlendMode, OverlayFilters, OverlayImage};

    const SIZE: (u32, u32) = (256, 144);

    fn solid(c: &Compositor, rgba: [u8; 4]) -> Source {
        let tex = texture(
            &c.device,
            SIZE.0,
            SIZE.1,
            1,
            FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        write(
            &c.queue,
            &tex,
            &rgba.repeat((SIZE.0 * SIZE.1) as usize),
            SIZE.0 * 4,
        );
        Source {
            view: view(&tex),
            width: SIZE.0,
            height: SIZE.1,
        }
    }

    fn compositor() -> Compositor {
        let (device, queue) = headless_device().expect("GPU adapter");
        Compositor::new(device, queue)
    }

    fn near(got: u8, want: u8) -> bool {
        got.abs_diff(want) <= 1
    }

    #[test]
    fn red_source_packs_to_bt601_nv12() {
        let c = compositor();
        let canvas = Canvas::new(&c.device, SIZE.0, SIZE.1);
        let targets = PackTargets::new(&c.device, SIZE.0, SIZE.1);
        let buffer = targets.readback_buffer(&c.device);
        let source = solid(&c, [255, 0, 0, 255]);
        let mut encoder = c.device.create_command_encoder(&Default::default());
        let out = c.compose(
            &mut encoder,
            &canvas,
            Some(&source),
            &Scene::default(),
            1.0,
            0.0,
        );
        c.pack_nv12(&mut encoder, canvas.view(out), &targets, &buffer);
        c.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        c.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .unwrap();
        let data = buffer.get_mapped_range(..).unwrap();
        let luma = (SIZE.0 * SIZE.1) as usize;
        assert!(data[..luma].iter().all(|&y| near(y, 81)), "Y {}", data[0]);
        assert!(
            data[luma..]
                .as_chunks::<2>()
                .0
                .iter()
                .all(|uv| near(uv[0], 90) && near(uv[1], 240)),
            "UV {:?}",
            &data[luma..luma + 2]
        );
    }

    #[test]
    fn multiply_overlay_over_white() {
        let c = compositor();
        let canvas = Canvas::new(&c.device, SIZE.0, SIZE.1);
        let source = solid(&c, [255; 4]);
        let mut scene = Scene::default();
        scene.overlays.push(Overlay {
            id: 1,
            name: "grey".into(),
            image: Arc::new(OverlayImage {
                width: 16,
                height: 9,
                rgba: [128, 128, 128, 255].repeat(16 * 9),
            }),
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 0.5,
            rotation: 0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            blend: BlendMode::Multiply,
            visible: true,
            filters: OverlayFilters::default(),
        });
        let mut encoder = c.device.create_command_encoder(&Default::default());
        let out = c.compose(&mut encoder, &canvas, Some(&source), &scene, 1.0, 0.0);
        let rgba = c.read_rgba(encoder, canvas.texture(out)).unwrap();
        let at = |x: u32, y: u32| rgba[((y * SIZE.0 + x) * 4) as usize];
        assert!(near(at(10, 10), 128), "inside {}", at(10, 10));
        assert!(near(at(SIZE.0 - 10, SIZE.1 - 10), 255), "outside");
    }

    #[test]
    fn effects_degrade_the_composed_picture() {
        let c = compositor();
        let canvas = Canvas::new(&c.device, SIZE.0, SIZE.1);
        // Red is a horizontal gradient, green is one-pixel stripes.
        let pixels: Vec<u8> = (0..SIZE.0 * SIZE.1)
            .flat_map(|i| {
                let x = i % SIZE.0;
                [x as u8, if x.is_multiple_of(2) { 0 } else { 255 }, 0, 255]
            })
            .collect();
        let source = solid(&c, [0; 4]);
        write(&c.queue, source.view.texture(), &pixels, SIZE.0 * 4);
        let render = |filters: Filters| {
            let scene = Scene {
                filters,
                ..Scene::default()
            };
            let mut encoder = c.device.create_command_encoder(&Default::default());
            let out = c.compose(&mut encoder, &canvas, Some(&source), &scene, 1.0, 0.0);
            c.read_rgba(encoder, canvas.texture(out)).unwrap()
        };
        let clean = render(Filters::default());

        // 18 rows over 144 pixels: flat 8x8 cells.
        let blocks = render(Filters {
            pixelate: 100.0,
            ..Filters::default()
        });
        let at = |x: u32, y: u32| {
            let i = ((y * SIZE.0 + x) * 4) as usize;
            &blocks[i..i + 4]
        };
        for y in 0..SIZE.1 {
            for x in 0..SIZE.0 {
                assert_eq!(at(x, y), at(x / 8 * 8, y / 8 * 8), "cell of {x},{y}");
            }
        }
        assert_ne!(at(0, 0)[0], at(80, 0)[0]);

        for style in 0..3 {
            let degraded = render(Filters {
                low_quality: 100.0,
                low_quality_style: style,
                ..Filters::default()
            });
            assert!(degraded != clean, "style {style} changed nothing");
        }
        let style_only = render(Filters {
            low_quality_style: 2,
            ..Filters::default()
        });
        assert!(style_only == clean, "a style alone changed the picture");
    }
}

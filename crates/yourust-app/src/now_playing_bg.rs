//! Custom wgpu WGSL 3-color ambient gradient backdrop for the Now Playing page.

use crate::artwork::{DynamicPalette, RgbColor};
use iced::widget::shader::{wgpu, Primitive, Program, Storage, Viewport};
use iced::{mouse, Rectangle};
use std::borrow::Cow;

const GRADIENT_WGSL: &str = r#"
struct Uniforms {
    color0: vec4<f32>,
    color1: vec4<f32>,
    color2: vec4<f32>,
    params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0)
    );
    let p = positions[idx];
    var out: VertexOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let w = max(u.params.x, 1.0);
    let h = max(u.params.y, 1.0);
    let aspect = w / h;
    let light_mix = u.params.z;
    let t = u.params.w;

    let uv = in.uv;
    let p_uv = vec2<f32>(uv.x * aspect, uv.y);

    // Smooth drift offsets vanish at t = 0 so static Light/Off renders match the static baseline.
    let d0_off = vec2<f32>(sin(t * 0.17) * 0.11 * aspect, (cos(t * 0.13) - 1.0) * 0.08);
    let d1_off = vec2<f32>((cos(t * 0.15) - 1.0) * 0.10 * aspect, sin(t * 0.19) * 0.09);
    let d2_off = vec2<f32>(sin(t * 0.11 + 1.2) - sin(1.2), cos(t * 0.14 + 0.7) - cos(0.7))
        * vec2<f32>(0.09 * aspect, 0.08);

    let c0_pos = vec2<f32>(0.26 * aspect, 0.30) + d0_off;
    let c1_pos = vec2<f32>(0.78 * aspect, 0.72) + d1_off;
    let c2_pos = vec2<f32>(0.82 * aspect, 0.22) + d2_off;

    let d0 = length(p_uv - c0_pos);
    let d1 = length(p_uv - c1_pos);
    let d2 = length(p_uv - c2_pos);

    let w0 = exp(-(d0 * d0) / 0.42);
    let w1 = exp(-(d1 * d1) / 0.52);
    let w2 = exp(-(d2 * d2) / 0.36);

    let dark_base = u.color2.rgb * 0.38;
    let lifted_base = mix(dark_base, u.color2.rgb * 0.58 + vec3<f32>(0.03), light_mix);

    var col = lifted_base;
    col = mix(col, u.color0.rgb, clamp(w0 * 0.90, 0.0, 1.0));
    col = mix(col, u.color1.rgb, clamp(w1 * 0.80, 0.0, 1.0));
    col = mix(col, u.color2.rgb * 1.18, clamp(w2 * 0.56, 0.0, 1.0));

    // Soft atmospheric specular bloom near upper-left cover region so Liquid Glass panels pop.
    let bloom_dist = length(p_uv - vec2<f32>(0.24 * aspect, 0.24));
    let bloom = exp(-(bloom_dist * bloom_dist) / 0.28) * 0.06;
    col = col + vec3<f32>(bloom);

    let edge_dist = length((uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(1.15, 1.05));
    let vignette = 1.0 - smoothstep(0.32, 1.08, edge_dist) * 0.40;
    col = col * vignette;

    let dither_seed = dot(in.pos.xy, vec2<f32>(12.9898, 78.233));
    let dither = (fract(sin(dither_seed) * 43758.5453) - 0.5) / 255.0;
    col = clamp(col + vec3<f32>(dither), vec3<f32>(0.0), vec3<f32>(1.0));

    let alpha = clamp(u.color1.w, 0.0, 1.0);
    return vec4<f32>(col, alpha);
}
"#;

const BLIT_WGSL: &str = r#"
@group(0) @binding(0)
var low_tex: texture_2d<f32>;

@group(0) @binding(1)
var low_sampler: sampler;

@group(0) @binding(2)
var<uniform> blit_u: vec4<f32>;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) idx: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0)
    );
    let p = positions[idx];
    var out: VertexOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

@fragment
fn fs_blit(in: VertexOut) -> @location(0) vec4<f32> {
    let rgb = textureSample(low_tex, low_sampler, in.uv).rgb;
    let alpha = clamp(blit_u.x, 0.0, 1.0);
    return vec4<f32>(rgb, alpha);
}
"#;

/// Computes the 1/4-resolution render target dimensions (clamped to at least 1x1).
pub fn quarter_resolution(width: u32, height: u32) -> (u32, u32) {
    ((width / 4).max(1), (height / 4).max(1))
}

/// Shader program displaying a static, transitioning, or slow-drifting 1/4-res gradient backdrop.
///
/// Does not implement `update` so iced never triggers idle redraws when no animation is running.
#[derive(Debug, Clone, Copy)]
pub struct GradientBgProgram {
    pub palette: DynamicPalette,
    pub reveal_alpha: f32,
    pub dark_mode: bool,
    pub time_secs: f32,
    pub low_res_animated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct GradientUniforms {
    color0: [f32; 4],
    color1: [f32; 4],
    color2: [f32; 4],
    params: [f32; 4],
}

impl GradientUniforms {
    fn to_bytes(self) -> [u8; 64] {
        let mut out = [0u8; 64];
        let mut write_vec4 = |offset: usize, v: [f32; 4]| {
            for (i, f) in v.into_iter().enumerate() {
                let bytes = f.to_le_bytes();
                let start = offset + i * 4;
                out[start..start + 4].copy_from_slice(&bytes);
            }
        };
        write_vec4(0, self.color0);
        write_vec4(16, self.color1);
        write_vec4(32, self.color2);
        write_vec4(48, self.params);
        out
    }

    fn with_linearized_srgb(self) -> Self {
        fn lin(c: [f32; 4]) -> [f32; 4] {
            [
                srgb_to_linear(c[0]),
                srgb_to_linear(c[1]),
                srgb_to_linear(c[2]),
                c[3],
            ]
        }
        Self {
            color0: lin(self.color0),
            color1: lin(self.color1),
            color2: lin(self.color2),
            params: self.params,
        }
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// GPU primitive carrying the target gradient palette, opacity, and 1/4-res toggle.
#[derive(Debug, Clone, Copy)]
pub struct GradientBgPrimitive {
    uniforms: GradientUniforms,
    reveal_alpha: f32,
    low_res_animated: bool,
}

impl<Message> Program<Message> for GradientBgProgram {
    type State = ();
    type Primitive = GradientBgPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> Self::Primitive {
        let light_mix = if self.dark_mode { 0.0 } else { 0.25 };
        let alpha = self.reveal_alpha.clamp(0.0, 1.0);
        let time_secs = if self.low_res_animated {
            self.time_secs
        } else {
            0.0
        };
        let adjust = |c: RgbColor| {
            if self.dark_mode {
                c
            } else {
                // Keep white Now Playing typography legible even when app chrome uses Light mode.
                RgbColor::new(c.r * 0.92, c.g * 0.92, c.b * 0.92)
            }
        };

        GradientBgPrimitive {
            uniforms: GradientUniforms {
                color0: adjust(self.palette.primary).as_vec4(1.0),
                color1: adjust(self.palette.secondary).as_vec4(alpha),
                color2: adjust(self.palette.tertiary).as_vec4(1.0),
                params: [
                    bounds.width.max(1.0),
                    bounds.height.max(1.0),
                    light_mix,
                    time_secs,
                ],
            },
            reveal_alpha: alpha,
            low_res_animated: self.low_res_animated,
        }
    }
}

struct LowResTarget {
    width: u32,
    height: u32,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    blit_bind_group: wgpu::BindGroup,
}

struct GradientPipeline {
    format: wgpu::TextureFormat,
    offscreen_format: wgpu::TextureFormat,
    direct_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    offscreen_pipeline: wgpu::RenderPipeline,
    offscreen_uniform_buffer: wgpu::Buffer,
    offscreen_bind_group: wgpu::BindGroup,
    blit_pipeline: wgpu::RenderPipeline,
    blit_bind_group_layout: wgpu::BindGroupLayout,
    blit_sampler: wgpu::Sampler,
    blit_uniform_buffer: wgpu::Buffer,
    low_res: Option<LowResTarget>,
}

impl GradientPipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("yourust.now_playing_bg.shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(GRADIENT_WGSL)),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("yourust.now_playing_bg.bind_group_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            }],
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("yourust.now_playing_bg.uniforms"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("yourust.now_playing_bg.bind_group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("yourust.now_playing_bg.pipeline_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let direct_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("yourust.now_playing_bg.direct_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
        });

        let offscreen_format = if format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };

        let offscreen_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("yourust.now_playing_bg.offscreen_uniforms"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let offscreen_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("yourust.now_playing_bg.offscreen_bind_group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: offscreen_uniform_buffer.as_entire_binding(),
            }],
        });

        let offscreen_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("yourust.now_playing_bg.offscreen_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format: offscreen_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
        });

        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("yourust.now_playing_bg.blit_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(BLIT_WGSL)),
        });

        let blit_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("yourust.now_playing_bg.blit_bind_group_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(16),
                        },
                        count: None,
                    },
                ],
            });

        let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("yourust.now_playing_bg.blit_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        let blit_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("yourust.now_playing_bg.blit_uniforms"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("yourust.now_playing_bg.blit_pipeline_layout"),
            bind_group_layouts: &[&blit_bind_group_layout],
            push_constant_ranges: &[],
        });

        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("yourust.now_playing_bg.blit_pipeline"),
            layout: Some(&blit_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: "vs_blit",
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: "fs_blit",
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
        });

        Self {
            format,
            offscreen_format,
            direct_pipeline,
            uniform_buffer,
            bind_group,
            offscreen_pipeline,
            offscreen_uniform_buffer,
            offscreen_bind_group,
            blit_pipeline,
            blit_bind_group_layout,
            blit_sampler,
            blit_uniform_buffer,
            low_res: None,
        }
    }

    fn ensure_low_res_target(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let same_size = self
            .low_res
            .as_ref()
            .is_some_and(|lr| lr.width == width && lr.height == height);
        if same_size {
            return;
        }

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("yourust.now_playing_bg.low_res_tex"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.offscreen_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let blit_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("yourust.now_playing_bg.blit_bind_group"),
            layout: &self.blit_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.blit_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.blit_uniform_buffer.as_entire_binding(),
                },
            ],
        });

        self.low_res = Some(LowResTarget {
            width,
            height,
            _texture: texture,
            view,
            blit_bind_group,
        });
    }
}

impl Primitive for GradientBgPrimitive {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        storage: &mut Storage,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let needs_rebuild = storage
            .get::<GradientPipeline>()
            .is_none_or(|p| p.format != format);
        if needs_rebuild {
            storage.store(GradientPipeline::new(device, format));
        }

        if let Some(pipeline) = storage.get_mut::<GradientPipeline>() {
            if self.low_res_animated {
                let scale = viewport.scale_factor().max(1.0);
                let phys_w = (f64::from(bounds.width.max(1.0)) * scale).round().max(1.0) as u32;
                let phys_h = (f64::from(bounds.height.max(1.0)) * scale).round().max(1.0) as u32;
                let (qw, qh) = quarter_resolution(phys_w, phys_h);
                pipeline.ensure_low_res_target(device, qw, qh);

                let mut offscreen_u = self.uniforms;
                offscreen_u.color1[3] = 1.0;
                offscreen_u.params[0] = qw as f32;
                offscreen_u.params[1] = qh as f32;
                if pipeline.offscreen_format.is_srgb() {
                    offscreen_u = offscreen_u.with_linearized_srgb();
                }
                queue.write_buffer(
                    &pipeline.offscreen_uniform_buffer,
                    0,
                    &offscreen_u.to_bytes(),
                );

                let mut blit_bytes = [0u8; 16];
                blit_bytes[0..4].copy_from_slice(&self.reveal_alpha.clamp(0.0, 1.0).to_le_bytes());
                queue.write_buffer(&pipeline.blit_uniform_buffer, 0, &blit_bytes);
            } else {
                // Free the offscreen texture when Light/Off mode is active.
                pipeline.low_res = None;
                let uniforms = if format.is_srgb() {
                    self.uniforms.with_linearized_srgb()
                } else {
                    self.uniforms
                };
                queue.write_buffer(&pipeline.uniform_buffer, 0, &uniforms.to_bytes());
            }
        }
    }

    fn render(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        storage: &Storage,
        target: &wgpu::TextureView,
        clip_bounds: &Rectangle<u32>,
    ) {
        if clip_bounds.width == 0 || clip_bounds.height == 0 {
            return;
        }
        let Some(pipeline) = storage.get::<GradientPipeline>() else {
            return;
        };

        if self.low_res_animated {
            if let Some(ref lr) = pipeline.low_res {
                {
                    let mut offscreen_pass =
                        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("yourust.now_playing_bg.offscreen_pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &lr.view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                        });
                    offscreen_pass.set_viewport(
                        0.0,
                        0.0,
                        lr.width as f32,
                        lr.height as f32,
                        0.0,
                        1.0,
                    );
                    offscreen_pass.set_pipeline(&pipeline.offscreen_pipeline);
                    offscreen_pass.set_bind_group(0, &pipeline.offscreen_bind_group, &[]);
                    offscreen_pass.draw(0..3, 0..1);
                }

                let mut blit_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("yourust.now_playing_bg.blit_pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                blit_pass.set_viewport(
                    clip_bounds.x as f32,
                    clip_bounds.y as f32,
                    clip_bounds.width as f32,
                    clip_bounds.height as f32,
                    0.0,
                    1.0,
                );
                blit_pass.set_scissor_rect(
                    clip_bounds.x,
                    clip_bounds.y,
                    clip_bounds.width,
                    clip_bounds.height,
                );
                blit_pass.set_pipeline(&pipeline.blit_pipeline);
                blit_pass.set_bind_group(0, &lr.blit_bind_group, &[]);
                blit_pass.draw(0..3, 0..1);
                return;
            }
        }

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("yourust.now_playing_bg.render_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        render_pass.set_viewport(
            clip_bounds.x as f32,
            clip_bounds.y as f32,
            clip_bounds.width as f32,
            clip_bounds.height as f32,
            0.0,
            1.0,
        );
        render_pass.set_scissor_rect(
            clip_bounds.x,
            clip_bounds.y,
            clip_bounds.width,
            clip_bounds.height,
        );
        render_pass.set_pipeline(&pipeline.direct_pipeline);
        render_pass.set_bind_group(0, &pipeline.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniforms_pack_into_64_little_endian_bytes() {
        let u = GradientUniforms {
            color0: [0.25, 0.5, 0.75, 1.0],
            color1: [0.1, 0.2, 0.3, 0.9],
            color2: [0.05, 0.06, 0.07, 1.0],
            params: [1160.0, 760.0, 0.0, 4.25],
        };
        let bytes = u.to_bytes();
        assert_eq!(bytes.len(), 64);
        assert_eq!(&bytes[0..4], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[28..32], &0.9f32.to_le_bytes());
        assert_eq!(&bytes[48..52], &1160.0f32.to_le_bytes());
        assert_eq!(&bytes[52..56], &760.0f32.to_le_bytes());
        assert_eq!(&bytes[60..64], &4.25f32.to_le_bytes());
    }

    #[test]
    fn quarter_resolution_clamps_minimum_to_one() {
        assert_eq!(quarter_resolution(1160, 760), (290, 190));
        assert_eq!(quarter_resolution(1920, 1080), (480, 270));
        assert_eq!(quarter_resolution(0, 3), (1, 1));
    }
}

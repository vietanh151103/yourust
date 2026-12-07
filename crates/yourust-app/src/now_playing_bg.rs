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

    let uv = in.uv;
    let p_uv = vec2<f32>(uv.x * aspect, uv.y);

    let c0_pos = vec2<f32>(0.26 * aspect, 0.30);
    let c1_pos = vec2<f32>(0.78 * aspect, 0.72);
    let c2_pos = vec2<f32>(0.82 * aspect, 0.22);

    let d0 = length(p_uv - c0_pos);
    let d1 = length(p_uv - c1_pos);
    let d2 = length(p_uv - c2_pos);

    let w0 = exp(-(d0 * d0) / 0.42);
    let w1 = exp(-(d1 * d1) / 0.52);
    let w2 = exp(-(d2 * d2) / 0.36);

    let dark_base = u.color2.rgb * 0.42;
    let lifted_base = mix(dark_base, u.color2.rgb * 0.65 + vec3<f32>(0.04), light_mix);

    var col = lifted_base;
    col = mix(col, u.color0.rgb, clamp(w0 * 0.88, 0.0, 1.0));
    col = mix(col, u.color1.rgb, clamp(w1 * 0.78, 0.0, 1.0));
    col = mix(col, u.color2.rgb * 1.15, clamp(w2 * 0.55, 0.0, 1.0));

    let edge_dist = length((uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(1.15, 1.05));
    let vignette = 1.0 - smoothstep(0.35, 1.08, edge_dist) * 0.36;
    col = col * vignette;

    let dither_seed = dot(in.pos.xy, vec2<f32>(12.9898, 78.233));
    let dither = (fract(sin(dither_seed) * 43758.5453) - 0.5) / 255.0;
    col = clamp(col + vec3<f32>(dither), vec3<f32>(0.0), vec3<f32>(1.0));

    let alpha = clamp(u.color1.w, 0.0, 1.0);
    return vec4<f32>(col, alpha);
}
"#;

/// Shader program displaying a static or transitioning 3-color blurred mesh gradient.
///
/// Does not implement `update` so iced never triggers idle redraws when no animation is running.
#[derive(Debug, Clone, Copy)]
pub struct GradientBgProgram {
    pub palette: DynamicPalette,
    pub reveal_alpha: f32,
    pub dark_mode: bool,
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

/// GPU primitive carrying the target gradient palette and overlay opacity.
#[derive(Debug, Clone, Copy)]
pub struct GradientBgPrimitive {
    uniforms: GradientUniforms,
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
                    0.0,
                ],
            },
        }
    }
}

struct GradientPipeline {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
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

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("yourust.now_playing_bg.pipeline"),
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

        Self {
            format,
            pipeline,
            uniform_buffer,
            bind_group,
        }
    }
}

impl Primitive for GradientBgPrimitive {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        storage: &mut Storage,
        _bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        let needs_rebuild = storage
            .get::<GradientPipeline>()
            .is_none_or(|p| p.format != format);
        if needs_rebuild {
            storage.store(GradientPipeline::new(device, format));
        }

        if let Some(pipeline) = storage.get::<GradientPipeline>() {
            let uniforms = if format.is_srgb() {
                self.uniforms.with_linearized_srgb()
            } else {
                self.uniforms
            };
            queue.write_buffer(&pipeline.uniform_buffer, 0, &uniforms.to_bytes());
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
        render_pass.set_pipeline(&pipeline.pipeline);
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
            params: [1160.0, 760.0, 0.0, 0.0],
        };
        let bytes = u.to_bytes();
        assert_eq!(bytes.len(), 64);
        assert_eq!(&bytes[0..4], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[28..32], &0.9f32.to_le_bytes());
        assert_eq!(&bytes[48..52], &1160.0f32.to_le_bytes());
        assert_eq!(&bytes[52..56], &760.0f32.to_le_bytes());
    }
}

//! GPU instanced quad & glyph-atlas renderer using wgpu 24.

use bytemuck::{Pod, Zeroable};

use crate::contract::*;
use crate::theme::Theme;

const ATLAS_SIZE: u32 = 2048;

const BATCH_SHADER: &str = r#"
struct Uniforms {
    viewport: vec4<f32>,    // width, height, scroll, is_srgb (1.0 or 0.0)
    counts: vec4<u32>,        // doc_quad_count, max_layer, 0, 0
    track_rect: vec4<f32>,  // x, y, w, h (screen pixels)
    track_color: vec4<f32>, // straight sRGB
    thumb_rect: vec4<f32>,  // x, y, w, h (screen pixels)
    thumb_color: vec4<f32>, // straight sRGB
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) border: vec4<f32>,
    @location(5) params: vec4<f32>, // mode, radius, border_width, layer
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var atlas_tex: texture_2d_array<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;

fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn to_output_rgb(srgb: vec3<f32>, is_srgb_target: f32) -> vec3<f32> {
    if (is_srgb_target > 0.5) {
        return vec3<f32>(
            srgb_to_linear_channel(srgb.r),
            srgb_to_linear_channel(srgb.g),
            srgb_to_linear_channel(srgb.b),
        );
    }
    return srgb;
}

fn sd_round_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
    @location(0) inst_rect: vec4<f32>,
    @location(1) inst_uv: vec4<f32>,
    @location(2) inst_color: vec4<f32>,
    @location(3) inst_border: vec4<f32>,
    @location(4) inst_params: vec4<f32>,
) -> VertexOut {
    var out: VertexOut;

    let vw = max(u.viewport.x, 1.0);
    let vh = max(u.viewport.y, 1.0);
    let scroll = u.viewport.z;
    let doc_count = u.counts.x;

    var rect = inst_rect;
    var uv_bounds = inst_uv;
    var color = inst_color;
    var border = inst_border;
    var params = inst_params;

    if (iid == doc_count) {
        // Scrollbar track (screen space)
        rect = u.track_rect;
        uv_bounds = vec4<f32>(0.0);
        color = u.track_color;
        border = vec4<f32>(0.0);
        params = vec4<f32>(0.0, rect.z * 0.5, 0.0, 0.0);
    } else if (iid == doc_count + 1u) {
        // Scrollbar thumb (screen space)
        rect = u.thumb_rect;
        uv_bounds = vec4<f32>(0.0);
        color = u.thumb_color;
        border = vec4<f32>(0.0);
        params = vec4<f32>(0.0, rect.z * 0.5, 0.0, 0.0);
    } else {
        // Document-space quad shifted by scroll offset
        rect.y = rect.y - scroll;
    }

    let mode = params.x;
    let radius = params.y;
    let border_width = params.z;

    var pad = 0.0;
    if (mode < 0.5) {
        if (border_width > 0.0) {
            pad = border_width * 0.5 + 1.0;
        } else if (radius > 0.0) {
            pad = 1.0;
        }
    }

    // Degenerate zero-size or vertically offscreen quads
    if (rect.z <= 0.0 || rect.w <= 0.0 || rect.y + rect.w + pad < 0.0 || rect.y - pad > vh) {
        out.clip_pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        out.local_pos = vec2<f32>(0.0);
        out.half_size = vec2<f32>(0.0);
        out.uv = vec2<f32>(0.0);
        out.color = vec4<f32>(0.0);
        out.border = vec4<f32>(0.0);
        out.params = vec4<f32>(0.0);
        return out;
    }

    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vid];

    let min_p = rect.xy - vec2<f32>(pad);
    let max_p = rect.xy + rect.zw + vec2<f32>(pad);
    let pos = mix(min_p, max_p, corner);

    let ndc_x = (pos.x / vw) * 2.0 - 1.0;
    let ndc_y = 1.0 - (pos.y / vh) * 2.0;

    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.half_size = rect.zw * 0.5;
    out.local_pos = pos - (rect.xy + out.half_size);
    out.uv = mix(uv_bounds.xy, uv_bounds.zw, corner);
    out.color = color;
    out.border = border;
    out.params = params;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let mode = in.params.x;
    let is_srgb = u.viewport.w;

    // Texture mode (mode == 1): atlas stores premultiplied sRGB in Rgba8Unorm.
    if (mode > 0.5) {
        let max_layer = i32(u.counts.y);
        let layer = clamp(i32(round(in.params.w)), 0, max_layer);
        let tex = textureSampleLevel(atlas_tex, atlas_sampler, in.uv, layer, 0.0);
        let out_a = tex.a * in.color.a;
        if (out_a <= 0.0005) {
            return vec4<f32>(0.0);
        }
        // Unpremultiply sRGB, tint by straight sRGB color, convert to output space, then premultiply.
        let straight_srgb = clamp(tex.rgb / max(tex.a, 1e-5), vec3<f32>(0.0), vec3<f32>(1.0));
        let tinted_srgb = straight_srgb * in.color.rgb;
        let out_rgb = to_output_rgb(tinted_srgb, is_srgb) * out_a;
        return vec4<f32>(out_rgb, out_a);
    }

    // Rounded rect / border mode (mode == 0): straight sRGB color & border.
    let half_size = in.half_size;
    let radius = clamp(in.params.y, 0.0, min(half_size.x, half_size.y));
    let border_width = max(in.params.z, 0.0);

    let d = sd_round_box(in.local_pos, half_size, radius);
    let fill_cov = clamp(0.5 - d, 0.0, 1.0);
    let fill_a = in.color.a * fill_cov;

    var border_a = 0.0;
    if (border_width > 0.0 && in.border.a > 0.0) {
        let border_d = abs(d) - border_width * 0.5;
        let border_cov = clamp(0.5 - border_d, 0.0, 1.0);
        border_a = in.border.a * border_cov;
    }

    let inv_border = 1.0 - border_a;
    let out_a = border_a + fill_a * inv_border;
    if (out_a <= 0.0005) {
        return vec4<f32>(0.0);
    }

    let fill_rgb = to_output_rgb(in.color.rgb, is_srgb);
    let border_rgb = to_output_rgb(in.border.rgb, is_srgb);
    let out_rgb = border_rgb * border_a + fill_rgb * (fill_a * inv_border);
    return vec4<f32>(out_rgb, out_a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    viewport: [f32; 4],    // width, height, scroll, is_srgb
    counts: [u32; 4],      // doc_quad_count, max_layer, 0, 0
    track_rect: [f32; 4],  // x, y, w, h
    track_color: [f32; 4], // straight sRGB
    thumb_rect: [f32; 4],  // x, y, w, h
    thumb_color: [f32; 4], // straight sRGB
}

fn rgba_to_srgb_f32(c: crate::theme::Rgba) -> [f32; 4] {
    [
        c.r as f32 / 255.0,
        c.g as f32 / 255.0,
        c.b as f32 / 255.0,
        c.a as f32 / 255.0,
    ]
}

fn clear_color_for_format(format: wgpu::TextureFormat) -> wgpu::Color {
    if format.is_srgb() {
        Theme::DESK_BG.to_wgpu_clear()
    } else {
        wgpu::Color {
            r: Theme::DESK_BG.r as f64 / 255.0,
            g: Theme::DESK_BG.g as f64 / 255.0,
            b: Theme::DESK_BG.b as f64 / 255.0,
            a: Theme::DESK_BG.a as f64 / 255.0,
        }
    }
}

pub struct Batch {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    _atlas_texture: wgpu::Texture,
    cull: crate::culling::CullIndex,
    doc_quad_count: u32,
    max_layer: u32,
    is_srgb: bool,
    clear_color: wgpu::Color,
}

impl Batch {
    pub fn replace(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: &[u8],
        rows: (u32, u32),
        quads: &[Quad],
    ) -> bool {
        if self._atlas_texture.width() != ATLAS_SIZE || self.max_layer != 0 {
            return false;
        }
        let (y, end) = rows;
        if end > y {
            let stride = 4 * ATLAS_SIZE;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self._atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &page[(y * stride) as usize..(end * stride) as usize],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: end - y,
                    depth_or_array_layers: 1,
                },
            );
        }
        let bytes = (quads.len() + 2) * std::mem::size_of::<Quad>();
        if self.instance_buffer.size() < bytes as u64 {
            self.instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("window instances"),
                size: bytes.next_power_of_two() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(quads));
        self.doc_quad_count = quads.len() as u32;
        self.cull = crate::culling::CullIndex::new(quads);
        true
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        pages: &[Vec<u8>],
        quads: &[Quad],
    ) -> Self {
        let is_srgb = format.is_srgb();
        let clear_color = clear_color_for_format(format);

        // Create 2D texture array in Rgba8Unorm so premultiplied sRGB texels are read verbatim.
        let (tex_size, layer_count) = if pages.is_empty() {
            (1u32, 1u32)
        } else {
            (ATLAS_SIZE, pages.len() as u32)
        };
        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("moheng-atlas-array"),
            size: wgpu::Extent3d {
                width: tex_size,
                height: tex_size,
                depth_or_array_layers: layer_count,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let expected_page_bytes = (ATLAS_SIZE * ATLAS_SIZE * 4) as usize;
        if pages.is_empty() {
            let empty_px = [0u8; 4];
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &empty_px,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
        } else {
            for (layer, page) in pages.iter().enumerate() {
                debug_assert_eq!(page.len(), expected_page_bytes);
                if page.len() < expected_page_bytes {
                    continue;
                }
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &atlas_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer as u32,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &page[..expected_page_bytes],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * ATLAS_SIZE),
                        rows_per_image: Some(ATLAS_SIZE),
                    },
                    wgpu::Extent3d {
                        width: ATLAS_SIZE,
                        height: ATLAS_SIZE,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }

        // Explicitly request D2Array view even when layer_count == 1.
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("moheng-atlas-array-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            array_layer_count: Some(layer_count),
            ..Default::default()
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("moheng-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        // Append 2 placeholder instances for scrollbar track & thumb so everything renders in 1 draw call.
        let doc_quad_count = quads.len() as u32;
        let max_layer = layer_count.saturating_sub(1);
        let placeholder = Quad::zeroed();
        let mut instances = Vec::with_capacity(quads.len() + 2);
        instances.extend_from_slice(quads);
        instances.push(placeholder); // doc_quad_count: track
        instances.push(placeholder); // doc_quad_count + 1: thumb

        let instance_bytes: &[u8] = bytemuck::cast_slice(&instances);
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("moheng-instance-buffer"),
            size: instance_bytes.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        instance_buffer
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(instance_bytes);
        instance_buffer.unmap();

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("moheng-batch-uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("moheng-batch-bgl"),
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
                        view_dimension: wgpu::TextureViewDimension::D2Array,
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

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moheng-batch-bg"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("moheng-batch-shader"),
            source: wgpu::ShaderSource::Wgsl(BATCH_SHADER.into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("moheng-batch-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Quad>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("moheng-batch-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[instance_layout],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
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
            cache: None,
        });

        Self {
            pipeline,
            bind_group,
            uniform_buffer,
            instance_buffer,
            _atlas_texture: atlas_texture,
            cull: crate::culling::CullIndex::new(quads),
            doc_quad_count,
            max_layer,
            is_srgb,
            clear_color,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
        scroll: f32,
        total_height: f32,
        sf: f32,
    ) {
        let vw = width.max(1) as f32;
        let vh = height.max(1) as f32;

        let show_scrollbar = total_height > vh + 1.0;
        let (track_rect, thumb_rect) = if show_scrollbar {
            let bar_w = (6.0 * sf).max(4.0);
            let bar_x = vw - bar_w - (4.0 * sf).max(3.0);
            let track_margin = (6.0 * sf).max(4.0);
            let track_h = (vh - track_margin * 2.0).max(20.0);
            let max_scroll = (total_height - vh).max(1.0);
            let ratio = (vh / total_height).clamp(0.05, 1.0);
            let thumb_h = (track_h * ratio).max(28.0 * sf).min(track_h);
            let thumb_y =
                track_margin + (scroll / max_scroll).clamp(0.0, 1.0) * (track_h - thumb_h);
            (
                [bar_x, track_margin, bar_w, track_h],
                [bar_x, thumb_y, bar_w, thumb_h],
            )
        } else {
            ([0.0; 4], [0.0; 4])
        };

        let uniforms = Uniforms {
            viewport: [vw, vh, scroll, if self.is_srgb { 1.0 } else { 0.0 }],
            counts: [self.doc_quad_count, self.max_layer, 0, 0],
            track_rect,
            track_color: rgba_to_srgb_f32(Theme::SCROLLBAR_TRACK),
            thumb_rect,
            thumb_color: rgba_to_srgb_f32(Theme::SCROLLBAR_THUMB),
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        let instance_count = self.doc_quad_count + if show_scrollbar { 2 } else { 0 };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("moheng-batch-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(self.clear_color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        if instance_count > 0 {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
            for range in self.cull.visible(scroll - 1., scroll + vh + 1.) {
                pass.draw(0..6, range);
            }
            if show_scrollbar {
                pass.draw(0..6, self.doc_quad_count..instance_count);
            }
        }
    }
}

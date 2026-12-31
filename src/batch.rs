//! GPU instanced quad & glyph-atlas renderer using wgpu 24.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use bytemuck::{Pod, Zeroable};

use crate::contract::*;
use crate::images::DecodedImage;
use crate::scrollbar::Scrollbar;
use crate::theme::{Rgba, ThemePalette};

/// External image draw command rendered via the dedicated `Rgba16Float` mipmapped pipeline.
#[derive(Clone)]
pub struct ImageDraw {
    pub rect: [f32; 4],
    pub radius: f32,
    pub image: Arc<DecodedImage>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ImageInstance {
    rect: [f32; 4],
    params: [f32; 4], // radius, 0, 0, 0
}

struct CachedImageTexture {
    weak: Weak<DecodedImage>,
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

const ATLAS_SIZE: u32 = 2048;

// GLES uses a plain 2D texture for a single layer. Binding that texture as
// an array returns opaque black for both glyphs and the wall's media frames.
const SINGLE_ATLAS: &str = r#"
@group(0) @binding(1) var atlas_tex: texture_2d<f32>;
fn sample_atlas(uv: vec2<f32>, layer: i32) -> vec4<f32> {
    return textureSampleLevel(atlas_tex, atlas_sampler, uv, 0.0);
}
"#;
const ARRAY_ATLAS: &str = r#"
@group(0) @binding(1) var atlas_tex: texture_2d_array<f32>;
fn sample_atlas(uv: vec2<f32>, layer: i32) -> vec4<f32> {
    return textureSampleLevel(atlas_tex, atlas_sampler, uv, layer, 0.0);
}
"#;
const BATCH_SHADER: &str = r#"
struct Uniforms {
    viewport: vec4<f32>,     // width, height, scroll, is_srgb_target (1.0 or 0.0)
    counts: vec4<u32>,       // doc_quad_count, max_layer, 0, 0
    track_rect: vec4<f32>,   // x, y, w, h (screen pixels)
    track_color: vec4<f32>,  // straight sRGB
    thumb_rect: vec4<f32>,   // x, y, w, h (screen pixels)
    thumb_color: vec4<f32>,  // straight sRGB
    color_params: vec4<f32>, // headroom, is_hdr_surface, is_linear_target, 0.0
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
@group(0) @binding(2) var atlas_sampler: sampler;

fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn linear_to_srgb_channel(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if (x <= 0.0031308) {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn srgb_to_linear_rgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_channel(c.r),
        srgb_to_linear_channel(c.g),
        srgb_to_linear_channel(c.b),
    );
}

fn linear_to_srgb_rgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_channel(c.r),
        linear_to_srgb_channel(c.g),
        linear_to_srgb_channel(c.b),
    );
}

fn srgb_to_bt2020(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.6274039 * c.r + 0.3292830 * c.g + 0.0433131 * c.b,
        0.0690973 * c.r + 0.9195404 * c.g + 0.0113623 * c.b,
        0.0163914 * c.r + 0.0880133 * c.g + 0.8955953 * c.b,
    );
}

fn bt2020_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        1.6604910 * c.r - 0.5876411 * c.g - 0.0728499 * c.b,
        -0.1245505 * c.r + 1.1328999 * c.g - 0.0083494 * c.b,
        -0.0181508 * c.r - 0.1005789 * c.g + 1.1187297 * c.b,
    );
}

fn tonemap_bt2020(rgb: vec3<f32>, headroom: f32) -> vec3<f32> {
    let h = max(headroom, 1.0);
    let y = dot(rgb, vec3<f32>(0.2627, 0.6780, 0.0593));
    let knee = max(min(0.85 * h, 1.0), 0.8);
    if (y <= knee || y <= 1e-6) {
        return rgb;
    }
    let span = max(h - knee, 1e-4);
    let over = y - knee;
    let y_out = knee + span * (over / (span + over));
    return rgb * (y_out / y);
}

fn bt2020_to_output(rgb_bt2020: vec3<f32>, color_params: vec4<f32>) -> vec3<f32> {
    let headroom = color_params.x;
    let is_hdr = color_params.y;
    let is_linear_target = color_params.z;

    let tm = tonemap_bt2020(rgb_bt2020, headroom);
    let y = max(dot(tm, vec3<f32>(0.2627, 0.6780, 0.0593)), 0.0);
    var dst = bt2020_to_srgb(tm);
    // On SDR targets, perform constant-luminance hue-preserving gamut mapping into sRGB.
    if (is_hdr < 0.5) {
        let c_min = min(dst.r, min(dst.g, dst.b));
        if (c_min < 0.0 && y > 1e-6) {
            let t = y / (y - c_min);
            dst = vec3<f32>(y) + (dst - vec3<f32>(y)) * t;
        }
        dst = max(dst, vec3<f32>(0.0));
    }
    if (is_linear_target > 0.5) {
        return dst;
    }
    return linear_to_srgb_rgb(dst);
}

fn to_output_rgb(srgb: vec3<f32>, color_params: vec4<f32>) -> vec3<f32> {
    let bt2020 = srgb_to_bt2020(srgb_to_linear_rgb(srgb));
    return bt2020_to_output(bt2020, color_params);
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
    let scroll = round(u.viewport.z);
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
        // Document-space quad shifted by integer-snapped scroll offset.
        // Snap textured glyph quads (mode 1) to exact physical pixel centers so
        // pre-baked subpixel bitmaps are sampled 1:1 without bilinear blur.
        rect.y = rect.y - scroll;
        if (params.x > 0.5 && params.x < 1.5) {
            rect.x = round(rect.x);
            rect.y = round(rect.y);
        }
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

    // Canvas stroke: endpoints are +/- border.xy from the quad centre.
    if (mode > 1.5) {
        let axis = in.border.xy;
        let t = clamp(dot(in.local_pos, axis) / max(dot(axis, axis), 1e-8), -1.0, 1.0);
        let distance_to_segment = length(in.local_pos - axis * t);
        let a = in.color.a * clamp(in.params.y + 0.5 - distance_to_segment, 0.0, 1.0);
        return vec4<f32>(to_output_rgb(in.color.rgb, u.color_params) * a, a);
    }

    // Texture mode (mode == 1): glyph/math atlas stores premultiplied sRGB in Rgba8Unorm.
    if (mode > 0.5) {
        let max_layer = i32(u.counts.y);
        let layer = clamp(i32(round(in.params.w)), 0, max_layer);
        let tex = sample_atlas(in.uv, layer);
        var cov = tex.a;
        if (cov <= 0.0005) {
            return vec4<f32>(0.0);
        }
        let straight_srgb = clamp(tex.rgb / max(tex.a, 1e-5), vec3<f32>(0.0), vec3<f32>(1.0));
        let tinted_srgb = straight_srgb * in.color.rgb;
        // Perceptual stem darkening for dark ink in linear blending so strokes stay rich.
        if (u.color_params.z > 0.5) {
            let ink_luma = dot(tinted_srgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            let darken = mix(0.84, 1.0, smoothstep(0.0, 0.45, ink_luma));
            cov = pow(cov, darken);
        }
        // Glyphs and unmodified full-size images use radius zero.
        if (in.params.y > 0.0) {
            let r = min(in.params.y, min(in.half_size.x, in.half_size.y));
            cov *= clamp(0.5 - sd_round_box(in.local_pos, in.half_size, r), 0.0, 1.0);
        }
        let out_a = cov * in.color.a;
        let out_rgb = to_output_rgb(tinted_srgb, u.color_params) * out_a;
        return vec4<f32>(out_rgb, out_a);
    }

    // Rounded rect / border mode (mode == 0): straight sRGB color & border -> Linear BT.2020.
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

    let fill_rgb = to_output_rgb(in.color.rgb, u.color_params);
    let border_rgb = to_output_rgb(in.border.rgb, u.color_params);
    let out_rgb = border_rgb * border_a + fill_rgb * (fill_a * inv_border);
    return vec4<f32>(out_rgb, out_a);
}
"#;

const IMAGE_SHADER: &str = r#"
struct Uniforms {
    viewport: vec4<f32>,
    counts: vec4<u32>,
    track_rect: vec4<f32>,
    track_color: vec4<f32>,
    thumb_rect: vec4<f32>,
    thumb_color: vec4<f32>,
    color_params: vec4<f32>, // headroom, is_hdr_surface, is_linear_target, 0.0
};

struct ImgOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) radius: f32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var img_tex: texture_2d<f32>;
@group(1) @binding(1) var img_sampler: sampler;

fn linear_to_srgb_channel(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if (x <= 0.0031308) {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn bt2020_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        1.6604910 * c.r - 0.5876411 * c.g - 0.0728499 * c.b,
        -0.1245505 * c.r + 1.1328999 * c.g - 0.0083494 * c.b,
        -0.0181508 * c.r - 0.1005789 * c.g + 1.1187297 * c.b,
    );
}

fn tonemap_bt2020(rgb: vec3<f32>, headroom: f32) -> vec3<f32> {
    let h = max(headroom, 1.0);
    let y = dot(rgb, vec3<f32>(0.2627, 0.6780, 0.0593));
    let knee = max(min(0.85 * h, 1.0), 0.8);
    if (y <= knee || y <= 1e-6) {
        return rgb;
    }
    let span = max(h - knee, 1e-4);
    let over = y - knee;
    let y_out = knee + span * (over / (span + over));
    return rgb * (y_out / y);
}

fn sd_round_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@vertex
fn vs_img(
    @builtin(vertex_index) vid: u32,
    @location(0) inst_rect: vec4<f32>,
    @location(1) inst_params: vec4<f32>,
) -> ImgOut {
    var out: ImgOut;
    let vw = max(u.viewport.x, 1.0);
    let vh = max(u.viewport.y, 1.0);
    var rect = inst_rect;
    rect.y = rect.y - round(u.viewport.z);

    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vid];
    let pos = rect.xy + rect.zw * corner;
    out.clip_pos = vec4<f32>((pos.x / vw) * 2.0 - 1.0, 1.0 - (pos.y / vh) * 2.0, 0.0, 1.0);
    out.half_size = rect.zw * 0.5;
    out.local_pos = pos - (rect.xy + out.half_size);
    out.uv = corner;
    out.radius = inst_params.x;
    return out;
}

@fragment
fn fs_img(in: ImgOut) -> @location(0) vec4<f32> {
    let radius = clamp(in.radius, 0.0, min(in.half_size.x, in.half_size.y));
    let cov = clamp(0.5 - sd_round_box(in.local_pos, in.half_size, radius), 0.0, 1.0);
    if (cov <= 0.0005) {
        return vec4<f32>(0.0);
    }
    // Hardware trilinear-filtered Linear Rec.2020 premultiplied sample.
    let tex = textureSample(img_tex, img_sampler, in.uv);
    let out_a = clamp(tex.a, 0.0, 1.0) * cov;
    if (out_a <= 0.0005) {
        return vec4<f32>(0.0);
    }
    let straight_bt2020 = tex.rgb / max(tex.a, 1e-5);
    let tm = tonemap_bt2020(straight_bt2020, u.color_params.x);
    let y = max(dot(tm, vec3<f32>(0.2627, 0.6780, 0.0593)), 0.0);
    var dst = bt2020_to_srgb(tm);
    if (u.color_params.y < 0.5) {
        let c_min = min(dst.r, min(dst.g, dst.b));
        if (c_min < 0.0 && y > 1e-6) {
            let t = y / (y - c_min);
            dst = vec3<f32>(y) + (dst - vec3<f32>(y)) * t;
        }
        dst = max(dst, vec3<f32>(0.0));
    }
    if (u.color_params.z < 0.5) {
        dst = vec3<f32>(
            linear_to_srgb_channel(dst.r),
            linear_to_srgb_channel(dst.g),
            linear_to_srgb_channel(dst.b),
        );
    }
    return vec4<f32>(dst * out_a, out_a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    viewport: [f32; 4],     // width, height, scroll, is_srgb_target
    counts: [u32; 4],       // doc_quad_count, max_layer, 0, 0
    track_rect: [f32; 4],   // x, y, w, h
    track_color: [f32; 4],  // straight sRGB
    thumb_rect: [f32; 4],   // x, y, w, h
    thumb_color: [f32; 4],  // straight sRGB
    color_params: [f32; 4], // headroom, is_hdr_surface, is_linear_target, 0.0
}

fn rgba_to_srgb_f32(c: crate::theme::Rgba) -> [f32; 4] {
    [
        c.r as f32 / 255.0,
        c.g as f32 / 255.0,
        c.b as f32 / 255.0,
        c.a as f32 / 255.0,
    ]
}

fn clear_color_for_format(format: wgpu::TextureFormat, desk_bg: Rgba) -> wgpu::Color {
    if format.is_srgb() || matches!(format, wgpu::TextureFormat::Rgba16Float) {
        desk_bg.to_wgpu_clear()
    } else {
        wgpu::Color {
            r: desk_bg.r as f64 / 255.0,
            g: desk_bg.g as f64 / 255.0,
            b: desk_bg.b as f64 / 255.0,
            a: desk_bg.a as f64 / 255.0,
        }
    }
}

pub struct Batch {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    overlay_buffer: Option<wgpu::Buffer>,
    overlay_count: u32,
    _atlas_texture: wgpu::Texture,
    image_pipeline: wgpu::RenderPipeline,
    image_bind_group_layout: wgpu::BindGroupLayout,
    image_sampler: wgpu::Sampler,
    image_instance_buffer: Option<wgpu::Buffer>,
    image_draws: Vec<ImageDraw>,
    image_tex_cache: HashMap<usize, CachedImageTexture>,
    cull: crate::culling::CullIndex,
    visible_ranges: Vec<std::ops::Range<u32>>,
    doc_quad_count: u32,
    max_layer: u32,
    format: wgpu::TextureFormat,
    is_srgb: bool,
    is_hdr: bool,
    headroom: f32,
    palette: ThemePalette,
    clear_color: wgpu::Color,
}

impl Batch {
    /// Upload dirty rows `[y0, y1)` into single-page layer 0 without replacing instances.
    pub fn upload_rows(&mut self, queue: &wgpu::Queue, y0: u32, y1: u32, pixels: &[u8]) -> bool {
        if self._atlas_texture.width() != ATLAS_SIZE || self.max_layer != 0 {
            return false;
        }
        if y1 > y0 {
            let stride = 4 * ATLAS_SIZE;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self._atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: y0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: y1 - y0,
                    depth_or_array_layers: 1,
                },
            );
        }
        true
    }

    /// Replace instances and pre-built culling index on an existing single-page batch.
    pub fn replace_prepared(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        quads: &[Quad],
        cull: crate::culling::CullIndex,
    ) -> bool {
        if self._atlas_texture.width() != ATLAS_SIZE || self.max_layer != 0 {
            return false;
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
        if !quads.is_empty() {
            queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(quads));
        }
        self.doc_quad_count = quads.len() as u32;
        self.cull = cull;
        true
    }

    #[allow(dead_code)]
    pub fn replace(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: &[u8],
        rows: (u32, u32),
        quads: &[Quad],
    ) -> bool {
        let (y, end) = rows;
        let stride = (4 * ATLAS_SIZE) as usize;
        let slice = if end > y {
            &page[(y as usize) * stride..(end as usize) * stride]
        } else {
            &[]
        };
        if !self.upload_rows(queue, y, end, slice) {
            return false;
        }
        let cull = crate::culling::CullIndex::new(quads);
        self.replace_prepared(device, queue, quads, cull)
    }

    #[allow(dead_code)]
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        pages: &[Vec<u8>],
        quads: &[Quad],
    ) -> Self {
        let used_rows = vec![ATLAS_SIZE; pages.len()];
        let cull = crate::culling::CullIndex::new(quads);
        Self::new_prepared(device, queue, format, pages, &used_rows, quads, cull)
    }

    pub fn new_prepared(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        pages: &[Vec<u8>],
        used_rows: &[u32],
        quads: &[Quad],
        cull: crate::culling::CullIndex,
    ) -> Self {
        let is_srgb = format.is_srgb();
        let palette = ThemePalette::paper();
        let clear_color = clear_color_for_format(format, palette.desk_bg);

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
            let stride = (4 * ATLAS_SIZE) as usize;
            for (layer, page) in pages.iter().enumerate() {
                let rows = used_rows
                    .get(layer)
                    .copied()
                    .unwrap_or(ATLAS_SIZE)
                    .clamp(1, ATLAS_SIZE);
                let byte_len = (rows as usize) * stride;
                if page.len() < byte_len {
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
                    &page[..byte_len],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * ATLAS_SIZE),
                        rows_per_image: Some(rows),
                    },
                    wgpu::Extent3d {
                        width: ATLAS_SIZE,
                        height: rows,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }

        let (dimension, atlas_shader) = if layer_count == 1 {
            (wgpu::TextureViewDimension::D2, SINGLE_ATLAS)
        } else {
            (wgpu::TextureViewDimension::D2Array, ARRAY_ATLAS)
        };
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("moheng-atlas-array-view"),
            dimension: Some(dimension),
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
                        view_dimension: dimension,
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
            source: wgpu::ShaderSource::Wgsl([atlas_shader, BATCH_SHADER].concat().into()),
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

        let image_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("moheng-image-bgl"),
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
                ],
            });

        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("moheng-image-trilinear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let image_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("moheng-image-shader"),
            source: wgpu::ShaderSource::Wgsl(IMAGE_SHADER.into()),
        });

        let image_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("moheng-image-pipeline-layout"),
                bind_group_layouts: &[&bind_group_layout, &image_bind_group_layout],
                push_constant_ranges: &[],
            });

        let image_instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ImageInstance>() as wgpu::BufferAddress,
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
            ],
        };

        let image_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("moheng-image-pipeline"),
            layout: Some(&image_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &image_shader,
                entry_point: Some("vs_img"),
                buffers: &[image_instance_layout],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &image_shader,
                entry_point: Some("fs_img"),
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

        let is_hdr = matches!(format, wgpu::TextureFormat::Rgba16Float);
        let headroom = if is_hdr { 2.8 } else { 1.0 };

        Self {
            pipeline,
            bind_group,
            uniform_buffer,
            instance_buffer,
            overlay_buffer: None,
            overlay_count: 0,
            _atlas_texture: atlas_texture,
            image_pipeline,
            image_bind_group_layout,
            image_sampler,
            image_instance_buffer: None,
            image_draws: Vec::new(),
            image_tex_cache: HashMap::new(),
            cull,
            visible_ranges: Vec::new(),
            doc_quad_count,
            max_layer,
            format,
            is_srgb,
            is_hdr,
            headroom,
            palette,
            clear_color,
        }
    }

    /// Update theme palette for desk background and scrollbar colors.
    pub fn set_palette(&mut self, palette: ThemePalette) {
        self.palette = palette;
        self.clear_color = clear_color_for_format(self.format, palette.desk_bg);
    }

    /// Upload lightweight document-space overlay quads (search highlights, selection / drag box).
    pub fn set_overlays(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, overlays: &[Quad]) {
        self.overlay_count = overlays.len() as u32;
        if overlays.is_empty() {
            return;
        }
        let bytes = (overlays.len() * std::mem::size_of::<Quad>()) as u64;
        let need_alloc = self
            .overlay_buffer
            .as_ref()
            .is_none_or(|b| b.size() < bytes);
        if need_alloc {
            self.overlay_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("moheng-overlays"),
                size: bytes.next_power_of_two().max(256),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(ref buf) = self.overlay_buffer {
            queue.write_buffer(buf, 0, bytemuck::cast_slice(overlays));
        }
    }

    /// Update visible external images and upload any new `Rgba16Float` Linear Rec.2020 mipmap chains.
    pub fn set_images(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        images: Vec<ImageDraw>,
    ) {
        self.image_tex_cache
            .retain(|_, entry| entry.weak.strong_count() > 0);
        for draw in &images {
            let key = Arc::as_ptr(&draw.image) as usize;
            if self.image_tex_cache.contains_key(&key) {
                continue;
            }
            let mips = draw.image.build_f16_mip_chain();
            let mip_level_count = mips.len().max(1) as u32;
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("moheng-image-f16"),
                size: wgpu::Extent3d {
                    width: draw.image.width.max(1),
                    height: draw.image.height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            for (level, (mw, mh, f16_data)) in mips.iter().enumerate() {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: level as u32,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytemuck::cast_slice(f16_data),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(mw * 8),
                        rows_per_image: Some(*mh),
                    },
                    wgpu::Extent3d {
                        width: *mw,
                        height: *mh,
                        depth_or_array_layers: 1,
                    },
                );
            }
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("moheng-image-bg"),
                layout: &self.image_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.image_sampler),
                    },
                ],
            });
            self.image_tex_cache.insert(
                key,
                CachedImageTexture {
                    weak: Arc::downgrade(&draw.image),
                    _texture: texture,
                    bind_group,
                },
            );
        }

        if images.is_empty() {
            self.image_draws.clear();
            return;
        }

        let instances: Vec<ImageInstance> = images
            .iter()
            .map(|d| ImageInstance {
                rect: d.rect,
                params: [d.radius, 0.0, 0.0, 0.0],
            })
            .collect();
        let bytes = (instances.len() * std::mem::size_of::<ImageInstance>()) as u64;
        let need_alloc = self
            .image_instance_buffer
            .as_ref()
            .is_none_or(|b| b.size() < bytes);
        if need_alloc {
            self.image_instance_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("moheng-image-instances"),
                size: bytes.next_power_of_two().max(64),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(ref buf) = self.image_instance_buffer {
            queue.write_buffer(buf, 0, bytemuck::cast_slice(&instances));
        }
        self.image_draws = images;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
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
        let bar = Scrollbar::new(width, height, total_height, sf, scroll);
        self.draw_viewport(queue, encoder, view, width, height, scroll, bar);
    }

    /// While the layout worker measures a distant section, the thumb can
    /// follow the pointer independently of the available text.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_viewport(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
        scroll: f32,
        bar: Option<Scrollbar>,
    ) {
        self.draw_pass(queue, encoder, view, width, height, scroll, bar, true);
    }

    /// Composite a fixed canvas over an already drawn document, retaining the
    /// document atlas and its scrolling, culling and selection coordinates.
    pub fn draw_overlay(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        self.draw_pass(queue, encoder, view, width, height, 0., None, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pass(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
        scroll: f32,
        bar: Option<Scrollbar>,
        clear: bool,
    ) {
        let vw = width.max(1) as f32;
        let vh = height.max(1) as f32;

        let show_scrollbar = bar.is_some();
        let (track_rect, thumb_rect) =
            bar.map_or(([0.0; 4], [0.0; 4]), |bar| (bar.track, bar.thumb));

        let is_linear_target = self.is_srgb || self.is_hdr;
        let uniforms = Uniforms {
            viewport: [vw, vh, scroll, if self.is_srgb { 1.0 } else { 0.0 }],
            counts: [self.doc_quad_count, self.max_layer, 0, 0],
            track_rect,
            track_color: rgba_to_srgb_f32(self.palette.scrollbar_track),
            thumb_rect,
            thumb_color: rgba_to_srgb_f32(self.palette.scrollbar_thumb),
            color_params: [
                self.headroom,
                if self.is_hdr { 1.0 } else { 0.0 },
                if is_linear_target { 1.0 } else { 0.0 },
                0.0,
            ],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        let instance_count = self.doc_quad_count + if show_scrollbar { 2 } else { 0 };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("moheng-batch-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(self.clear_color)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        // The reader can reserve the bottom of the target for a second
        // pass. Clip content and its scrollbar to the same logical viewport.
        pass.set_viewport(0., 0., vw, vh, 0., 1.);
        pass.set_scissor_rect(0, 0, width.max(1), height.max(1));
        if self.doc_quad_count > 0 {
            self.cull
                .visible_into(scroll - 1., scroll + vh + 1., &mut self.visible_ranges);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
            for range in &self.visible_ranges {
                pass.draw(0..6, range.clone());
            }
        }

        if !self.image_draws.is_empty() {
            if let Some(ref img_buf) = self.image_instance_buffer {
                pass.set_pipeline(&self.image_pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, img_buf.slice(..));
                for (i, draw) in self.image_draws.iter().enumerate() {
                    let y0 = draw.rect[1];
                    let y1 = y0 + draw.rect[3];
                    if y1 < scroll - 2.0 || y0 > scroll + vh + 2.0 {
                        continue;
                    }
                    let key = Arc::as_ptr(&draw.image) as usize;
                    if let Some(entry) = self.image_tex_cache.get(&key) {
                        pass.set_bind_group(1, &entry.bind_group, &[]);
                        pass.draw(0..6, i as u32..(i as u32 + 1));
                    }
                }
            }
        }

        if self.overlay_count > 0 {
            if let Some(ref ov_buf) = self.overlay_buffer {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, ov_buf.slice(..));
                pass.draw(0..6, 0..self.overlay_count);
            }
        }

        if show_scrollbar && instance_count > self.doc_quad_count {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
            pass.draw(0..6, self.doc_quad_count..instance_count);
        }
    }
}

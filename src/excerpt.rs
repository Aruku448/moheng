//! Module 3: Traceable Screenshot & Excerpt Capture + Headless Offscreen PNG Renderer.
//!
//! Enforces strict separation between:
//! 1. Plain pixel export (`export_plain_png`): pure document pixels, zero hidden metadata.
//! 2. Traceable excerpt persistence (`save_excerpt`): atomic write of optional frozen PNG
//!    snapshot + living `SourceAnchor` JSON sidecar into a user-chosen output directory.
//! 3. Agent read interface (`agent_read_excerpt`): re-verifies the living anchor against
//!    current document text and strictly gates surrounding context expansion on
//!    `TraceableExcerpt::allow_context_expand`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ab_glyph::{Font, OutlinedGlyph, PxScale, point};
use tiny_skia::{
    FillRule, Paint, Path as SkiaPath, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform,
};

use crate::fonts::FontSet;
use crate::index::{DocVersion, RelocateStatus, SourceAnchor, content_hash, relocate_anchor};
use crate::layout::LayoutElement;
use crate::math::{CachedFormula, MathQuadItem};
use crate::span::{DocRect, Span};
use crate::theme::{Rgba, ThemePalette};
#[cfg(test)]
use crate::theme::Theme;

/// Options controlling headless offscreen document-crop rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropRenderOptions {
    /// Extra warm rice-paper padding around `crop_rect`, in document pixels.
    pub padding_px: f32,
    /// Render scale multiplier (e.g. `1.0` for 1:1, `2.0` for HiDPI).
    pub scale: f32,
    /// Draw a subtle rice-paper frame border around the exported crop.
    pub include_frame: bool,
    /// Hard upper bound for output PNG width or height in pixels.
    pub max_dim_px: u32,
}

impl Default for CropRenderOptions {
    fn default() -> Self {
        Self {
            padding_px: 16.0,
            scale: 1.0,
            include_frame: true,
            max_dim_px: 4096,
        }
    }
}

/// Render document-space layout elements inside `crop_rect` to an offscreen PNG.
///
/// Renders ONLY document content (`Rect`, `HLine`, `Text`, `Math`) onto `Theme::PAPER_BG`.
/// Window chrome, scrollbars, overlays, and metadata are never included.
///
/// Privacy guarantee: the returned PNG bytes come directly from `tiny_skia::Pixmap::encode_png()`
/// and contain zero custom text/metadata chunks, zero file paths, and zero private relations.
pub fn render_crop_to_png(
    elements: &[(LayoutElement, f32)],
    crop_rect: DocRect,
    fonts: &FontSet,
    opts: &CropRenderOptions,
) -> Result<Vec<u8>, String> {
    render_crop_with_palette(elements, crop_rect, fonts, opts, &ThemePalette::paper())
}

/// Export the current reading surface without UI overlays or metadata.
pub fn render_crop_with_palette(
    elements: &[(LayoutElement, f32)],
    crop_rect: DocRect,
    fonts: &FontSet,
    opts: &CropRenderOptions,
    palette: &ThemePalette,
) -> Result<Vec<u8>, String> {
    let scale = if opts.scale.is_finite() && opts.scale > 0.0 {
        opts.scale
    } else {
        1.0
    };
    let pad = if opts.padding_px.is_finite() {
        opts.padding_px.max(0.0)
    } else {
        0.0
    };

    let expanded = crop_rect.expand(pad);
    let origin_x = expanded.x;
    let origin_y = expanded.y;
    let max_dim = opts.max_dim_px.max(1);

    let width = (expanded.w * scale).ceil().max(1.0).min(max_dim as f32) as u32;
    let height = (expanded.h * scale).ceil().max(1.0).min(max_dim as f32) as u32;

    let mut pixmap = Pixmap::new(width, height)
        .ok_or_else(|| format!("failed to allocate offscreen pixmap ({width}x{height})"))?;
    pixmap.fill(palette.paper_bg.to_skia());

    for (elem, y_offset) in elements {
        match elem {
            LayoutElement::Rect {
                x,
                y,
                w,
                h,
                color,
                radius,
                border_color,
                border_width,
                ..
            } => {
                let dx = (*x - origin_x) * scale;
                let dy = (*y + *y_offset - origin_y) * scale;
                let dw = *w * scale;
                let dh = *h * scale;
                draw_rect(
                    &mut pixmap,
                    dx,
                    dy,
                    dw,
                    dh,
                    *radius * scale,
                    *color,
                    border_color.unwrap_or(Rgba::rgba(0, 0, 0, 0)),
                    *border_width * scale,
                );
            }
            LayoutElement::HLine {
                x,
                y,
                w,
                thickness,
                color,
            } => {
                if color.a == 0 || *w <= 0.0 {
                    continue;
                }
                let dx = (*x - origin_x) * scale;
                let dy = (*y + *y_offset - origin_y) * scale;
                let dw = *w * scale;
                let dh = (*thickness * scale).max(0.5);
                fill_solid_rect(&mut pixmap, dx, dy, dw, dh, *color);
            }
            LayoutElement::Text {
                x,
                baseline_y,
                text,
                face,
                em_px,
                color,
                ..
            } => {
                if color.a == 0 || text.is_empty() || *em_px <= 0.0 {
                    continue;
                }
                let (_, em) = crate::fonts::quantize_em(*em_px);
                let base_y = (*baseline_y + *y_offset - origin_y) * scale;
                let em_scaled = em * scale;

                for (_, ch, left, _) in fonts.positions(text, *face, em) {
                    if ch == '\r' || ch == '\n' {
                        continue;
                    }
                    let (font, ratio, gid) = fonts.resolve_text_glyph_with_ratio(ch, *face);
                    let pen_x = *x + left;

                    if !ch.is_whitespace() {
                        let px_scale = PxScale::from(em_scaled * ratio);
                        let glyph = gid.with_scale_and_position(px_scale, point(0.0, 0.0));
                        if let Some(outlined) = font.outline_glyph(glyph) {
                            let bounds = outlined.px_bounds();
                            let dst_x = ((pen_x - origin_x) * scale + bounds.min.x).floor() as i32;
                            let dst_y = (base_y + bounds.min.y).floor() as i32;
                            blend_outlined_glyph(&mut pixmap, dst_x, dst_y, *color, &outlined);
                        }
                    }
                }
            }
            LayoutElement::Math {
                x,
                baseline_y,
                formula,
                ..
            } => {
                draw_math_formula(&mut pixmap, fonts, formula, origin_x, origin_y, *x, *baseline_y + *y_offset, scale);
            }
            LayoutElement::Image {
                x,
                y,
                w,
                h,
                image,
                ..
            } => {
                let srgb_bytes = image.to_srgb_premul_u8();
                if let Some(src_pix) =
                    tiny_skia::PixmapRef::from_bytes(&srgb_bytes, image.width, image.height)
                {
                    let sx = (*w * scale) / (image.width.max(1) as f32);
                    let sy = (*h * scale) / (image.height.max(1) as f32);
                    let dst_x = (*x - origin_x) * scale;
                    let dst_y = (*y + *y_offset - origin_y) * scale;
                    let paint = PixmapPaint::default();
                    let transform = Transform::from_scale(sx, sy).post_translate(dst_x, dst_y);
                    pixmap.draw_pixmap(0, 0, src_pix, &paint, transform, None);
                }
            }
        }
    }

    if opts.include_frame && width >= 2 && height >= 2 {
        let bw = scale.max(1.0).min((width.min(height) as f32) * 0.25);
        draw_rect(
            &mut pixmap,
            bw * 0.5,
            bw * 0.5,
            width as f32 - bw,
            height as f32 - bw,
            0.0,
            Rgba::rgba(0, 0, 0, 0),
            palette.paper_border,
            bw,
        );
    }

    pixmap
        .encode_png()
        .map_err(|e| format!("failed to encode offscreen PNG: {e}"))
}

/// Action 1: Export plain document-only PNG bytes with zero embedded metadata.
pub fn export_plain_png(
    elements: &[(LayoutElement, f32)],
    crop_rect: DocRect,
    fonts: &FontSet,
    opts: &CropRenderOptions,
) -> Result<Vec<u8>, String> {
    render_crop_to_png(elements, crop_rect, fonts, opts)
}

#[allow(clippy::too_many_arguments)]
fn draw_math_formula(
    pixmap: &mut Pixmap,
    fonts: &FontSet,
    formula: &CachedFormula,
    crop_origin_x: f32,
    crop_origin_y: f32,
    x: f32,
    baseline_y: f32,
    scale: f32,
) {
    let f_origin_x = x;
    let f_origin_y = baseline_y - formula.height_px;

    if let Some(ref src_pix) = formula.pixmap {
        let dst_x = (f_origin_x - formula.pad_px - crop_origin_x) * scale;
        let dst_y = (f_origin_y - formula.pad_px - crop_origin_y) * scale;
        let paint = PixmapPaint::default();
        let transform = Transform::from_scale(scale, scale).post_translate(dst_x, dst_y);
        pixmap.draw_pixmap(0, 0, src_pix.as_ref(), &paint, transform, None);
    }

    for item in &formula.items {
        match item {
            MathQuadItem::Rect {
                x: rx,
                y: ry,
                w: rw,
                h: rh,
                color,
            } => {
                let dx = (f_origin_x + *rx - crop_origin_x) * scale;
                let dy = (f_origin_y + *ry - crop_origin_y) * scale;
                fill_solid_rect(pixmap, dx, dy, *rw * scale, *rh * scale, *color);
            }
            MathQuadItem::Glyph {
                x: gx,
                y: gy,
                em_tenths_px,
                font_id,
                char_code,
                color,
            } => {
                if color.a == 0 {
                    continue;
                }
                let em_px = (*em_tenths_px as f32 / 10.0) * scale;
                let (font, ratio, gid) = fonts.resolve_math_glyph_by_id(*font_id, *char_code);
                let glyph = gid.with_scale_and_position(PxScale::from(em_px * ratio), point(0.0, 0.0));
                if let Some(outlined) = font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    let dst_x =
                        ((f_origin_x + *gx - crop_origin_x) * scale + bounds.min.x).floor() as i32;
                    let dst_y =
                        ((f_origin_y + *gy - crop_origin_y) * scale + bounds.min.y).floor() as i32;
                    blend_outlined_glyph(pixmap, dst_x, dst_y, *color, &outlined);
                }
            }
        }
    }
}

fn fill_solid_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
    if color.a == 0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    if let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    fill_color: Rgba,
    border_color: Rgba,
    border_width: f32,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let Some(path) = build_rounded_rect_path(x, y, w, h, radius) else {
        return;
    };
    if fill_color.a > 0 {
        let mut paint = Paint::default();
        paint.set_color(fill_color.to_skia());
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
    if border_width > 0.0 && border_color.a > 0 {
        let mut paint = Paint::default();
        paint.set_color(border_color.to_skia());
        paint.anti_alias = true;
        let stroke = Stroke {
            width: border_width,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn build_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<SkiaPath> {
    let r = radius.max(0.0).min(w * 0.5).min(h * 0.5);
    let mut pb = PathBuilder::new();
    if r <= 0.01 {
        let rect = tiny_skia::Rect::from_xywh(x, y, w, h)?;
        pb.push_rect(rect);
        return pb.finish();
    }
    // Cubic Bézier approximation of a quarter-circle arc: k = 4/3 * (sqrt(2) - 1)
    let k = 0.552_284_8_f32 * r;
    let x1 = x + w;
    let y1 = y + h;

    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Alpha-blend an `ab_glyph::OutlinedGlyph` onto a premultiplied RGBA8 `tiny_skia::Pixmap`.
fn blend_outlined_glyph(
    pixmap: &mut Pixmap,
    dst_x: i32,
    dst_y: i32,
    color: Rgba,
    outlined: &OutlinedGlyph,
) {
    let bounds = outlined.px_bounds();
    let gw = (bounds.width().ceil() as i32).max(0);
    let gh = (bounds.height().ceil() as i32).max(0);
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;

    if gw == 0 || gh == 0 || dst_x >= pw || dst_y >= ph || dst_x + gw <= 0 || dst_y + gh <= 0 {
        return;
    }

    let sr = color.r as f32 / 255.0;
    let sg = color.g as f32 / 255.0;
    let sb = color.b as f32 / 255.0;
    let sa_base = color.a as f32 / 255.0;
    let stride = pixmap.width() as usize * 4;
    let data = pixmap.data_mut();

    outlined.draw(|gx, gy, cov| {
        let sa = sa_base * cov.clamp(0.0, 1.0);
        if sa <= 0.0 {
            return;
        }
        let px = dst_x + gx as i32;
        let py = dst_y + gy as i32;
        if px < 0 || py < 0 || px >= pw || py >= ph {
            return;
        }
        let off = py as usize * stride + px as usize * 4;
        let inv = 1.0 - sa;
        let dr = data[off] as f32 / 255.0;
        let dg = data[off + 1] as f32 / 255.0;
        let db = data[off + 2] as f32 / 255.0;
        let da = data[off + 3] as f32 / 255.0;

        // Porter-Duff source-over on premultiplied RGBA8.
        let out_r = (sr * sa + dr * inv).clamp(0.0, 1.0);
        let out_g = (sg * sa + dg * inv).clamp(0.0, 1.0);
        let out_b = (sb * sa + db * inv).clamp(0.0, 1.0);
        let out_a = (sa + da * inv).clamp(0.0, 1.0);

        data[off] = (out_r * 255.0).round() as u8;
        data[off + 1] = (out_g * 255.0).round() as u8;
        data[off + 2] = (out_b * 255.0).round() as u8;
        data[off + 3] = (out_a * 255.0).round() as u8;
    });
}

// ---------------------------------------------------------------------------
// Traceable Excerpt Data Model & Pure-Rust JSON Serialization
// ---------------------------------------------------------------------------

/// A traceable excerpt binding a frozen optional visual snapshot to a living source anchor.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceableExcerpt {
    /// Stable hash-based identifier derived from source path, version hash, spans, and timestamp.
    pub id: String,
    /// Creation timestamp (seconds since UNIX epoch).
    pub created_at_unix: u64,
    /// Living source anchor used for drift-tolerant re-location.
    pub anchor: SourceAnchor,
    /// Document-space crop rectangle captured at excerpt time.
    pub crop_rect: DocRect,
    /// Optional path to the frozen PNG snapshot (kept separate from `anchor`).
    pub snapshot_png_path: Option<String>,
    /// Optional user annotation.
    pub note: Option<String>,
    /// Privacy gate: when `false`, `agent_read_excerpt` MUST never return surrounding context.
    pub allow_context_expand: bool,
}

impl TraceableExcerpt {
    pub fn new(
        anchor: SourceAnchor,
        crop_rect: DocRect,
        note: Option<String>,
        allow_context_expand: bool,
    ) -> Self {
        let created_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let id = derive_excerpt_id(&anchor, SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos());
        Self {
            id,
            created_at_unix,
            anchor,
            crop_rect,
            snapshot_png_path: None,
            note,
            allow_context_expand,
        }
    }

    /// Serialize this excerpt to a UTF-8 JSON string (no external `serde` dependency).
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("{\n");
        write_kv_str(&mut out, "id", &self.id, true);
        write_kv_u64(&mut out, "created_at_unix", self.created_at_unix, true);

        out.push_str("  \"anchor\": {\n");
        out.push_str("    \"doc_version\": {\n");
        write_kv_str_indent(&mut out, "      ", "path", &self.anchor.doc_version.path, true);
        write_kv_str_indent(&mut out, "      ", "hash", &self.anchor.doc_version.hash, true);
        write_kv_u64_indent(
            &mut out,
            "      ",
            "byte_len",
            self.anchor.doc_version.byte_len as u64,
            false,
        );
        out.push_str("    },\n");

        out.push_str("    \"spans\": [");
        for (i, sp) in self.anchor.spans.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&format!("{{\"start\": {}, \"end\": {}}}", sp.start, sp.end));
        }
        out.push_str("],\n");

        write_kv_str_indent(&mut out, "    ", "quote", &self.anchor.quote, true);
        write_kv_str_indent(
            &mut out,
            "    ",
            "prefix_context",
            &self.anchor.prefix_context,
            true,
        );
        write_kv_str_indent(
            &mut out,
            "    ",
            "suffix_context",
            &self.anchor.suffix_context,
            true,
        );
        out.push_str("    \"heading_path\": [");
        for (i, h) in self.anchor.heading_path.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            write_json_string(&mut out, h);
        }
        out.push_str("]\n");
        out.push_str("  },\n");

        out.push_str(&format!(
            "  \"crop_rect\": {{\"x\": {}, \"y\": {}, \"w\": {}, \"h\": {}}},\n",
            fmt_f32(self.crop_rect.x),
            fmt_f32(self.crop_rect.y),
            fmt_f32(self.crop_rect.w),
            fmt_f32(self.crop_rect.h),
        ));

        write_kv_opt_str(
            &mut out,
            "snapshot_png_path",
            self.snapshot_png_path.as_deref(),
            true,
        );
        write_kv_opt_str(&mut out, "note", self.note.as_deref(), true);
        out.push_str(&format!(
            "  \"allow_context_expand\": {}\n",
            if self.allow_context_expand {
                "true"
            } else {
                "false"
            }
        ));
        out.push('}');
        out
    }

    /// Deserialize a `TraceableExcerpt` from JSON.
    pub fn from_json(input: &str) -> Result<Self, String> {
        let mut parser = JsonParser::new(input);
        let root = parser.parse_value()?;
        parser.skip_ws();
        if !parser.is_eof() {
            return Err("unexpected trailing characters in JSON".to_string());
        }
        let obj = root
            .as_object()
            .ok_or_else(|| "expected top-level JSON object".to_string())?;

        let id = req_string(obj, "id")?;
        let created_at_unix = req_u64(obj, "created_at_unix")?;
        let allow_context_expand = req_bool(obj, "allow_context_expand")?;
        let snapshot_png_path = opt_string(obj, "snapshot_png_path")?;
        let note = opt_string(obj, "note")?;

        let anchor_obj = obj
            .get("anchor")
            .and_then(JsonValue::as_object)
            .ok_or_else(|| "missing or invalid 'anchor' object".to_string())?;
        let dv_obj = anchor_obj
            .get("doc_version")
            .and_then(JsonValue::as_object)
            .ok_or_else(|| "missing or invalid 'anchor.doc_version' object".to_string())?;
        let doc_version = DocVersion {
            path: req_string(dv_obj, "path")?,
            hash: req_string(dv_obj, "hash")?,
            byte_len: req_u64(dv_obj, "byte_len")? as usize,
        };

        let spans_arr = anchor_obj
            .get("spans")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| "missing or invalid 'anchor.spans' array".to_string())?;
        let mut spans = Vec::with_capacity(spans_arr.len());
        for item in spans_arr {
            let so = item
                .as_object()
                .ok_or_else(|| "each span must be an object".to_string())?;
            spans.push(Span::new(
                req_u64(so, "start")? as usize,
                req_u64(so, "end")? as usize,
            ));
        }

        let heading_arr = anchor_obj
            .get("heading_path")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| "missing or invalid 'anchor.heading_path' array".to_string())?;
        let mut heading_path = Vec::with_capacity(heading_arr.len());
        for item in heading_arr {
            let s = item
                .as_str()
                .ok_or_else(|| "each heading_path entry must be a string".to_string())?;
            heading_path.push(s.to_string());
        }

        let anchor = SourceAnchor {
            doc_version,
            spans,
            quote: req_string(anchor_obj, "quote")?,
            prefix_context: req_string(anchor_obj, "prefix_context")?,
            suffix_context: req_string(anchor_obj, "suffix_context")?,
            heading_path,
        };

        let rect_obj = obj
            .get("crop_rect")
            .and_then(JsonValue::as_object)
            .ok_or_else(|| "missing or invalid 'crop_rect' object".to_string())?;
        let crop_rect = DocRect::new(
            req_f32(rect_obj, "x")?,
            req_f32(rect_obj, "y")?,
            req_f32(rect_obj, "w")?,
            req_f32(rect_obj, "h")?,
        );

        Ok(Self {
            id,
            created_at_unix,
            anchor,
            crop_rect,
            snapshot_png_path,
            note,
            allow_context_expand,
        })
    }
}

fn derive_excerpt_id(anchor: &SourceAnchor, created_at_unix: u128) -> String {
    let mut seed = String::new();
    seed.push_str(&anchor.doc_version.path);
    seed.push('\0');
    seed.push_str(&anchor.doc_version.hash);
    seed.push('\0');
    for sp in &anchor.spans {
        seed.push_str(&format!("{}:{};", sp.start, sp.end));
    }
    seed.push('\0');
    seed.push_str(&created_at_unix.to_string());
    let digest = content_hash(seed.as_bytes());
    let short: String = digest.chars().take(16).collect();
    format!("ex-{short}")
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains('/')
        && !id.contains('\\')
        && !id.contains("..")
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

// ---------------------------------------------------------------------------
// Action 2: Save Excerpt Atomically
// ---------------------------------------------------------------------------

/// Action 2: Persist an optional frozen PNG snapshot and `<id>.moheng-excerpt.json`
/// into `output_dir` using atomic temp-file + rename. Never writes to the source
/// document's directory unless the caller explicitly chooses it.
pub fn save_excerpt(
    output_dir: &Path,
    excerpt: &mut TraceableExcerpt,
    png_bytes: Option<&[u8]>,
) -> Result<PathBuf, String> {
    if !is_safe_id(&excerpt.id) {
        return Err(format!("unsafe excerpt id for filename: {:?}", excerpt.id));
    }
    fs::create_dir_all(output_dir)
        .map_err(|e| format!("failed to create excerpt output dir '{}': {e}", output_dir.display()))?;

    if let Some(bytes) = png_bytes {
        let png_filename = format!("{}.png", excerpt.id);
        let png_path = output_dir.join(&png_filename);
        atomic_write(&png_path, bytes)?;
        excerpt.snapshot_png_path = Some(png_filename);
    }

    let json_path = output_dir.join(format!("{}.moheng-excerpt.json", excerpt.id));
    let json_bytes = excerpt.to_json();
    atomic_write(&json_path, json_bytes.as_bytes())?;
    Ok(json_path)
}

fn atomic_write(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("excerpt");
    let tmp_path = parent.join(format!(".{fname}.tmp.{}", std::process::id()));

    let write_res = (|| -> Result<(), String> {
        let mut f = File::create(&tmp_path)
            .map_err(|e| format!("failed to create temp file '{}': {e}", tmp_path.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("failed to write temp file '{}': {e}", tmp_path.display()))?;
        f.sync_all()
            .map_err(|e| format!("failed to sync temp file '{}': {e}", tmp_path.display()))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(e) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to rename '{}' -> '{}': {e}",
            tmp_path.display(),
            target.display()
        ));
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Action 3: Agent Read Interface
// ---------------------------------------------------------------------------

/// Result of reading a `TraceableExcerpt` through the privacy-gated agent interface.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentReadResult {
    pub excerpt_id: String,
    pub source_path: String,
    pub original_version_hash: String,
    pub current_version_hash: Option<String>,
    /// Re-location status against `current_text`, or `None` if source text is unavailable.
    pub status: Option<RelocateStatus>,
    /// Verified current text extracted from the relocated span(s), if available and relocated.
    pub verified_text: Option<String>,
    /// The quote captured when the excerpt was originally created.
    pub fallback_quote: String,
    /// Surrounding prefix context (ONLY populated when `allow_context_expand == true` and relocated).
    pub context_before: Option<String>,
    /// Surrounding suffix context (ONLY populated when `allow_context_expand == true` and relocated).
    pub context_after: Option<String>,
    /// Whether this excerpt references a frozen visual PNG snapshot.
    pub has_frozen_snapshot: bool,
}

/// Action 3: Read a traceable excerpt for an AI agent.
///
/// - When `current_text` is `None`, never claims the text is still verified.
/// - Strictly enforces `excerpt.allow_context_expand`: when `false`, `context_before`
///   and `context_after` are ALWAYS `None` even when `context_chars > 0`.
pub fn agent_read_excerpt(
    excerpt: &TraceableExcerpt,
    current_text: Option<&str>,
    context_chars: usize,
) -> AgentReadResult {
    let base = AgentReadResult {
        excerpt_id: excerpt.id.clone(),
        source_path: excerpt.anchor.doc_version.path.clone(),
        original_version_hash: excerpt.anchor.doc_version.hash.clone(),
        current_version_hash: None,
        status: None,
        verified_text: None,
        fallback_quote: excerpt.anchor.quote.clone(),
        context_before: None,
        context_after: None,
        has_frozen_snapshot: excerpt.snapshot_png_path.is_some(),
    };

    let Some(text) = current_text else {
        return base;
    };

    let current_hash = content_hash(text.as_bytes());
    let status = relocate_anchor(&excerpt.anchor, text);

    let active_spans: Option<&[Span]> = match &status {
        RelocateStatus::Unchanged { spans } => Some(spans.as_slice()),
        RelocateStatus::RelocatedExact { spans, .. } => Some(spans.as_slice()),
        RelocateStatus::RelocatedModified { spans, .. } => Some(spans.as_slice()),
        RelocateStatus::Ambiguous { .. } | RelocateStatus::Lost { .. } => None,
    };

    let verified_text = active_spans.and_then(|spans| extract_spans_text(text, spans));

    let (context_before, context_after) = if excerpt.allow_context_expand && context_chars > 0 {
        if let Some(spans) = active_spans {
            extract_context_window(text, spans, context_chars)
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    AgentReadResult {
        current_version_hash: Some(current_hash),
        status: Some(status),
        verified_text,
        context_before,
        context_after,
        ..base
    }
}

fn clamp_to_char_boundary_floor(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn clamp_to_char_boundary_ceil(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn extract_spans_text(text: &str, spans: &[Span]) -> Option<String> {
    if spans.is_empty() {
        return None;
    }
    let mut parts = Vec::with_capacity(spans.len());
    for sp in spans {
        let start = clamp_to_char_boundary_floor(text, sp.start);
        let end = clamp_to_char_boundary_ceil(text, sp.end);
        if start <= end && end <= text.len() {
            parts.push(&text[start..end]);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn extract_context_window(
    text: &str,
    spans: &[Span],
    context_chars: usize,
) -> (Option<String>, Option<String>) {
    if spans.is_empty() {
        return (None, None);
    }
    let first_start = spans
        .iter()
        .map(|s| s.start)
        .min()
        .unwrap_or(0);
    let last_end = spans
        .iter()
        .map(|s| s.end)
        .max()
        .unwrap_or(0);

    let start = clamp_to_char_boundary_floor(text, first_start);
    let end = clamp_to_char_boundary_ceil(text, last_end);

    let before_slice = &text[..start];
    let before: String = before_slice
        .chars()
        .rev()
        .take(context_chars)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    let after_slice = &text[end..];
    let after: String = after_slice.chars().take(context_chars).collect();

    (Some(before), Some(after))
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust JSON Writer & Recursive-Descent Parser
// ---------------------------------------------------------------------------

fn fmt_f32(v: f32) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "0".to_string()
    }
}

fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_kv_str(out: &mut String, key: &str, val: &str, comma: bool) {
    write_kv_str_indent(out, "  ", key, val, comma);
}

fn write_kv_str_indent(out: &mut String, indent: &str, key: &str, val: &str, comma: bool) {
    out.push_str(indent);
    write_json_string(out, key);
    out.push_str(": ");
    write_json_string(out, val);
    if comma {
        out.push(',');
    }
    out.push('\n');
}

fn write_kv_opt_str(out: &mut String, key: &str, val: Option<&str>, comma: bool) {
    out.push_str("  ");
    write_json_string(out, key);
    out.push_str(": ");
    match val {
        Some(s) => write_json_string(out, s),
        None => out.push_str("null"),
    }
    if comma {
        out.push(',');
    }
    out.push('\n');
}

fn write_kv_u64(out: &mut String, key: &str, val: u64, comma: bool) {
    write_kv_u64_indent(out, "  ", key, val, comma);
}

fn write_kv_u64_indent(out: &mut String, indent: &str, key: &str, val: u64, comma: bool) {
    out.push_str(&format!("{indent}\"{key}\": {val}"));
    if comma {
        out.push(',');
    }
    out.push('\n');
}

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(HashMap<String, JsonValue>),
}

impl JsonValue {
    fn as_object(&self) -> Option<&HashMap<String, JsonValue>> {
        match self {
            JsonValue::Object(m) => Some(m),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            JsonValue::Number(n) => Some(*n),
            _ => None,
        }
    }
}

fn req_string(obj: &HashMap<String, JsonValue>, key: &str) -> Result<String, String> {
    obj.get(key)
        .and_then(JsonValue::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("missing or invalid string field '{key}'"))
}

fn opt_string(obj: &HashMap<String, JsonValue>, key: &str) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("field '{key}' must be string or null")),
    }
}

fn req_bool(obj: &HashMap<String, JsonValue>, key: &str) -> Result<bool, String> {
    obj.get(key)
        .and_then(JsonValue::as_bool)
        .ok_or_else(|| format!("missing or invalid boolean field '{key}'"))
}

fn req_u64(obj: &HashMap<String, JsonValue>, key: &str) -> Result<u64, String> {
    let n = obj
        .get(key)
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| format!("missing or invalid integer field '{key}'"))?;
    if !n.is_finite() || n < 0.0 {
        return Err(format!("field '{key}' must be a non-negative integer"));
    }
    Ok(n as u64)
}

fn req_f32(obj: &HashMap<String, JsonValue>, key: &str) -> Result<f32, String> {
    let n = obj
        .get(key)
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| format!("missing or invalid number field '{key}'"))?;
    if !n.is_finite() {
        return Err(format!("field '{key}' must be finite"));
    }
    Ok(n as f32)
}

struct JsonParser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            src: input.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn next_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => {
                self.expect_bytes(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.expect_bytes(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'n') => {
                self.expect_bytes(b"null")?;
                Ok(JsonValue::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(JsonValue::Number),
            Some(b) => Err(format!("unexpected byte '{}' at offset {}", b as char, self.pos)),
            None => Err("unexpected end of JSON input".to_string()),
        }
    }

    fn expect_bytes(&mut self, expected: &[u8]) -> Result<(), String> {
        if self.src.get(self.pos..self.pos + expected.len()) == Some(expected) {
            self.pos += expected.len();
            Ok(())
        } else {
            Err(format!("expected token at offset {}", self.pos))
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.pos += 1; // '{'
        let mut map = HashMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected object key string at offset {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.next_byte() != Some(b':') {
                return Err(format!("expected ':' after key '{key}' at offset {}", self.pos));
            }
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.next_byte() {
                Some(b',') => continue,
                Some(b'}') => return Ok(JsonValue::Object(map)),
                _ => return Err(format!("expected ',' or '}}' in object at offset {}", self.pos)),
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.pos += 1; // '['
        let mut arr = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(arr));
        }
        loop {
            let val = self.parse_value()?;
            arr.push(val);
            self.skip_ws();
            match self.next_byte() {
                Some(b',') => continue,
                Some(b']') => return Ok(JsonValue::Array(arr)),
                _ => return Err(format!("expected ',' or ']' in array at offset {}", self.pos)),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1; // opening '"'
        let mut out = String::new();
        loop {
            let start = self.pos;
            while let Some(b) = self.peek() {
                if b == b'"' || b == b'\\' {
                    break;
                }
                self.pos += 1;
            }
            if self.pos > start {
                let s = std::str::from_utf8(&self.src[start..self.pos])
                    .map_err(|_| format!("invalid UTF-8 in JSON string at offset {start}"))?;
                out.push_str(s);
            }
            match self.next_byte() {
                Some(b'"') => return Ok(out),
                Some(b'\\') => match self.next_byte() {
                    Some(b'"') => out.push('"'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'/') => out.push('/'),
                    Some(b'b') => out.push('\u{0008}'),
                    Some(b'f') => out.push('\u{000C}'),
                    Some(b'n') => out.push('\n'),
                    Some(b'r') => out.push('\r'),
                    Some(b't') => out.push('\t'),
                    Some(b'u') => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            // High surrogate: expect \uXXXX low surrogate.
                            self.expect_bytes(b"\\u")?;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate in \\u escape".to_string());
                            }
                            let cp = 0x10000
                                + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            let ch = char::from_u32(cp)
                                .ok_or_else(|| "invalid Unicode scalar from surrogate pair".to_string())?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| format!("invalid Unicode escape \\u{code:04x}"))?;
                            out.push(ch);
                        }
                    }
                    Some(other) => {
                        return Err(format!("invalid escape '\\{}' at offset {}", other as char, self.pos));
                    }
                    None => return Err("unterminated escape sequence".to_string()),
                },
                _ => return Err("unterminated JSON string".to_string()),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let slice = self
            .src
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| "truncated \\uXXXX escape".to_string())?;
        let s = std::str::from_utf8(slice)
            .map_err(|_| "invalid bytes in \\uXXXX escape".to_string())?;
        let val = u16::from_str_radix(s, 16)
            .map_err(|_| format!("invalid hex escape '\\u{s}'"))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        let s = std::str::from_utf8(&self.src[start..self.pos])
            .map_err(|_| "invalid number encoding".to_string())?;
        s.parse::<f64>()
            .map_err(|e| format!("invalid JSON number '{s}': {e}"))
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn night_crop_uses_current_paper() {
        let p = ThemePalette::night();
        let png = render_crop_with_palette(
            &[], DocRect::new(0., 0., 40., 40.), &FontSet::load(),
            &CropRenderOptions::default(), &p,
        ).unwrap();
        let image = tiny_skia::Pixmap::decode_png(&png).unwrap();
        let px = image.pixel(20, 20).unwrap();
        assert_eq!([px.red(), px.green(), px.blue()], [p.paper_bg.r, p.paper_bg.g, p.paper_bg.b]);
    }

    use crate::fonts::TextFace;
    use crate::index::SemanticChange;

    fn sample_anchor(text: &str, quote: &str) -> SourceAnchor {
        let start = text.find(quote).expect("quote must exist in text");
        let end = start + quote.len();
        SourceAnchor {
            doc_version: DocVersion {
                path: "/notes/墨衡测试.md".to_string(),
                hash: content_hash(text.as_bytes()),
                byte_len: text.len(),
            },
            spans: vec![Span::new(start, end)],
            quote: quote.to_string(),
            prefix_context: "前文".to_string(),
            suffix_context: "后文".to_string(),
            heading_path: vec!["第一章 绪论".to_string(), "1.2 公式".to_string()],
        }
    }

    #[test]
    fn json_roundtrip_chinese_latex_escapes_multispan() {
        let anchor = SourceAnchor {
            doc_version: DocVersion {
                path: "/docs/物理/量子力学.md".to_string(),
                hash: "deadbeef12345678".to_string(),
                byte_len: 1024,
            },
            spans: vec![Span::new(10, 42), Span::new(88, 120)],
            quote: "质能方程：$$\\frac{a}{b} = \"c\"\n第二行\\sum_{i=1}^n x_i$$".to_string(),
            prefix_context: "见下文\t引用：".to_string(),
            suffix_context: "结束\r\n。".to_string(),
            heading_path: vec!["第一篇".to_string(), "核心定理".to_string()],
        };

        let mut ex = TraceableExcerpt::new(
            anchor,
            DocRect::new(12.5, 34.25, 420.0, 180.5),
            Some("包含“引号”与\\反斜杠\n换行注释".to_string()),
            true,
        );
        ex.snapshot_png_path = Some("ex-deadbeef12345678.png".to_string());

        let json = ex.to_json();
        let parsed = TraceableExcerpt::from_json(&json).expect("JSON round-trip must succeed");
        assert_eq!(parsed, ex);
    }

    #[test]
    fn render_crop_png_valid_header_and_non_uniform_pixels() {
        let fonts = FontSet::load();
        let elements = vec![
            (
                LayoutElement::Rect {
                    x: 16.0,
                    y: 16.0,
                    w: 220.0,
                    h: 64.0,
                    color: Theme::MATH_BG,
                    radius: 6.0,
                    border_color: Some(Theme::MATH_BORDER),
                    border_width: 1.5,
                    span: Span::empty(),
                },
                0.0,
            ),
            (
                LayoutElement::HLine {
                    x: 24.0,
                    y: 66.0,
                    w: 204.0,
                    thickness: 1.5,
                    color: Theme::RULE,
                },
                0.0,
            ),
            (
                LayoutElement::Text {
                    x: 28.0,
                    baseline_y: 48.0,
                    text: "墨衡 Moheng 123".to_string(),
                    face: TextFace::Regular,
                    em_px: 18.0,
                    color: Theme::INK,
                    span: Span::empty(),
                },
                0.0,
            ),
        ];

        let crop = DocRect::new(0.0, 0.0, 260.0, 96.0);
        let opts = CropRenderOptions::default();
        let png = export_plain_png(&elements, crop, &fonts, &opts).expect("PNG render must succeed");

        assert!(png.len() > 8);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");

        // Ensure no custom metadata chunks (tEXt/iTXt/zTXt) leak into plain export.
        let mut pos = 8usize;
        let mut has_non_standard = false;
        while pos + 8 <= png.len() {
            let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
            let chunk_type = &png[pos + 4..pos + 8];
            if matches!(chunk_type, b"tEXt" | b"iTXt" | b"zTXt") {
                has_non_standard = true;
            }
            pos += 12 + len;
            if chunk_type == b"IEND" {
                break;
            }
        }
        assert!(!has_non_standard, "plain PNG must not contain metadata chunks");

        // Decode with tiny-skia and confirm pixels are non-uniform.
        let decoded = Pixmap::decode_png(&png).expect("PNG must decode cleanly");
        let pixels = decoded.data();
        let first = &pixels[0..4];
        assert!(
            pixels.chunks_exact(4).any(|px| px != first),
            "rendered PNG should contain non-uniform pixels"
        );
    }

    #[test]
    fn agent_read_respects_privacy_gate_and_missing_source() {
        let doc = "前文段落内容。关键结论：墨衡支持可追溯摘录。后文隐私内容不应泄露。";
        let quote = "关键结论：墨衡支持可追溯摘录。";
        let anchor = sample_anchor(doc, quote);
        let excerpt = TraceableExcerpt::new(anchor, DocRect::new(0.0, 0.0, 100.0, 40.0), None, false);

        // When source is unavailable, never claim verified.
        let missing = agent_read_excerpt(&excerpt, None, 20);
        assert!(missing.status.is_none());
        assert!(missing.verified_text.is_none());
        assert!(missing.current_version_hash.is_none());
        assert_eq!(missing.fallback_quote, quote);
        assert!(missing.context_before.is_none());
        assert!(missing.context_after.is_none());

        // When allow_context_expand is false, context MUST stay None even with context_chars > 0.
        let read_closed = agent_read_excerpt(&excerpt, Some(doc), 20);
        assert_eq!(read_closed.verified_text.as_deref(), Some(quote));
        assert!(read_closed.context_before.is_none());
        assert!(read_closed.context_after.is_none());
    }

    #[test]
    fn agent_read_handles_modified_and_expanded_context() {
        let doc = "前文内容。实验结果误差为 0.5%。后文总结。";
        let quote = "实验结果误差为 0.5%。";
        let anchor = sample_anchor(doc, quote);
        let excerpt = TraceableExcerpt::new(anchor, DocRect::new(0.0, 0.0, 100.0, 40.0), None, true);

        let expanded = agent_read_excerpt(&excerpt, Some(doc), 5);
        assert!(matches!(expanded.status, Some(RelocateStatus::Unchanged { .. })));
        assert_eq!(expanded.verified_text.as_deref(), Some(quote));
        assert!(expanded.context_before.as_deref().unwrap_or("").contains("前文内容"));
        assert!(expanded.context_after.as_deref().unwrap_or("").contains("后文总结"));

        let modified_doc = "前文内容。实验结果误差为 5.0%。后文总结。";
        let mod_read = agent_read_excerpt(&excerpt, Some(modified_doc), 5);
        assert!(mod_read.current_version_hash.as_deref() != Some(excerpt.anchor.doc_version.hash.as_str()));
        assert!(matches!(
            mod_read.status,
            Some(RelocateStatus::RelocatedModified {
                semantic: SemanticChange::CriticalWarning(_) | SemanticChange::ContentModified,
                ..
            }) | Some(RelocateStatus::Lost { .. }) | Some(RelocateStatus::Ambiguous { .. })
        ));
    }

    #[test]
    fn save_excerpt_atomic_write_in_separate_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let doc = "测试文档内容。";
        let anchor = sample_anchor(doc, "测试文档");
        let mut excerpt = TraceableExcerpt::new(
            anchor,
            DocRect::new(10.0, 20.0, 300.0, 80.0),
            Some("note".to_string()),
            false,
        );
        let fake_png = b"\x89PNG\r\n\x1a\nfake";
        let json_path = save_excerpt(dir.path(), &mut excerpt, Some(fake_png)).expect("save_excerpt");
        assert!(json_path.exists());
        assert_eq!(excerpt.snapshot_png_path.as_deref(), Some(format!("{}.png", excerpt.id).as_str()));
        assert!(dir.path().join(format!("{}.png", excerpt.id)).exists());

        let raw = fs::read_to_string(&json_path).expect("read json");
        let loaded = TraceableExcerpt::from_json(&raw).expect("parse saved json");
        assert_eq!(loaded, excerpt);
    }
}

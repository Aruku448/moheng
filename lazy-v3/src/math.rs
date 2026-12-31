//! RaTeX 0.1.15 math typesetting engine, cache, and tiny-skia rasterizer.

use std::collections::HashMap;
use std::sync::Arc;

use ab_glyph::{Font, point};
use ratex_layout::{LayoutOptions, layout_with_fallback_metrics, to_display_list, validate_layout};
use ratex_types::color::Color as RatexColor;
use ratex_types::display_item::{DisplayItem, DisplayList};
use ratex_types::math_style::MathStyle;
use ratex_types::path_command::PathCommand;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::fonts::{FontSet, em_to_px_scale};
use crate::theme::Rgba;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FormulaKey {
    latex: String,
    display: bool,
    size_tenths_px: u32,
    color_rgba: u32,
}

#[derive(Debug)]
pub struct CachedFormula {
    pub width_px: f32,
    /// Height above baseline in pixels (matches `display.height * font_size_px`).
    pub height_px: f32,
    /// Depth below baseline in pixels (matches `display.depth * font_size_px`).
    pub depth_px: f32,
    /// Extra padding around the rendered pixmap so strokes never clip.
    pub pad_px: f32,
    pub pixmap: Option<Pixmap>,
    pub error: Option<String>,
}

pub struct MathEngine {
    cache: HashMap<FormulaKey, Arc<CachedFormula>>,
}

impl MathEngine {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.cache.clear();
    }

    pub fn get_or_layout(
        &mut self,
        latex: &str,
        display: bool,
        font_size_px: f32,
        color: Rgba,
        fonts: &FontSet,
    ) -> Arc<CachedFormula> {
        let size_tenths_px = (font_size_px * 10.0).round().max(10.0) as u32;
        let color_rgba = u32::from_be_bytes([color.r, color.g, color.b, color.a]);
        let key = FormulaKey {
            latex: latex.to_string(),
            display,
            size_tenths_px,
            color_rgba,
        };
        if let Some(cached) = self.cache.get(&key) {
            return Arc::clone(cached);
        }

        let actual_px = size_tenths_px as f32 / 10.0;
        let result = Arc::new(typeset_and_render(latex, display, actual_px, color, fonts));
        self.cache.insert(key, Arc::clone(&result));
        result
    }
}

fn typeset_and_render(
    latex: &str,
    display: bool,
    font_size_px: f32,
    color: Rgba,
    fonts: &FontSet,
) -> CachedFormula {
    let ast = match ratex_parser::parse(latex) {
        Ok(nodes) => nodes,
        Err(err) => {
            return CachedFormula {
                width_px: 0.0,
                height_px: font_size_px * 0.8,
                depth_px: font_size_px * 0.2,
                pad_px: 0.0,
                pixmap: None,
                error: Some(format!("TeX parse error: {}", err.message)),
            };
        }
    };

    let style = if display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let ratex_color = RatexColor::new(
        color.r as f32 / 255.0,
        color.g as f32 / 255.0,
        color.b as f32 / 255.0,
        color.a as f32 / 255.0,
    );
    let options = LayoutOptions::default()
        .with_style(style)
        .with_color(ratex_color);
    let fallback_metrics = fonts.fallback_metrics_for_text(latex);
    let layout_box = layout_with_fallback_metrics(&ast, &options, fallback_metrics);

    if let Err(err) = validate_layout(&layout_box) {
        return CachedFormula {
            width_px: 0.0,
            height_px: font_size_px * 0.8,
            depth_px: font_size_px * 0.2,
            pad_px: 0.0,
            pixmap: None,
            error: Some(format!("TeX layout error: {err}")),
        };
    }

    let dl = to_display_list(&layout_box);
    let width_px = (dl.width as f32 * font_size_px).max(0.0);
    let height_px = (dl.height as f32 * font_size_px).max(0.0);
    let depth_px = (dl.depth as f32 * font_size_px).max(0.0);
    let pad_px = (font_size_px * 0.18).ceil().max(3.0);

    let pixmap = render_display_list(&dl, font_size_px, pad_px, fonts);
    let error = pixmap
        .is_none()
        .then(|| "Formula exceeds texture limits".to_owned());

    CachedFormula {
        width_px,
        height_px,
        depth_px,
        pad_px,
        pixmap,
        error,
    }
}

fn render_display_list(
    dl: &DisplayList,
    font_size_px: f32,
    pad_px: f32,
    fonts: &FontSet,
) -> Option<Pixmap> {
    let w = (dl.width as f32 * font_size_px + pad_px * 2.0).ceil() as u32;
    let h = ((dl.height + dl.depth) as f32 * font_size_px + pad_px * 2.0).ceil() as u32;
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return None;
    }

    let mut pixmap = Pixmap::new(w, h)?;
    let ox = pad_px;
    let oy = pad_px;

    for item in &dl.items {
        match item {
            DisplayItem::Rect {
                x,
                y,
                width,
                height,
                color,
            } => {
                let rx = ox + *x as f32 * font_size_px;
                let ry = oy + *y as f32 * font_size_px;
                let rw = (*width as f32 * font_size_px).max(0.5);
                let rh = (*height as f32 * font_size_px).max(0.5);
                if let Some(rect) = tiny_skia::Rect::from_xywh(rx, ry, rw, rh) {
                    let mut paint = Paint::default();
                    paint.set_color(Rgba::from_ratex(*color).to_skia());
                    paint.anti_alias = true;
                    pixmap.fill_rect(rect, &paint, Transform::identity(), None);
                }
            }

            DisplayItem::Line {
                x,
                y,
                width,
                thickness,
                color,
                dashed,
            } => {
                let lx = ox + *x as f32 * font_size_px;
                let cy = oy + *y as f32 * font_size_px;
                let lw = (*width as f32 * font_size_px).max(0.0);
                let th = (*thickness as f32 * font_size_px).max(0.85);
                let top = cy - th * 0.5;
                let mut paint = Paint::default();
                paint.set_color(Rgba::from_ratex(*color).to_skia());
                paint.anti_alias = true;

                if *dashed {
                    let dash = (*thickness as f32 * font_size_px * 4.0).max(1.0);
                    let mut cur = 0.0;
                    while cur < lw {
                        let seg_w = dash.min(lw - cur);
                        if let Some(rect) = tiny_skia::Rect::from_xywh(lx + cur, top, seg_w, th) {
                            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
                        }
                        cur += dash * 2.0;
                    }
                } else if let Some(rect) = tiny_skia::Rect::from_xywh(lx, top, lw, th) {
                    pixmap.fill_rect(rect, &paint, Transform::identity(), None);
                }
            }

            DisplayItem::Path {
                x,
                y,
                commands,
                fill,
                color,
            } => {
                let px = ox + *x as f32 * font_size_px;
                let py = oy + *y as f32 * font_size_px;
                let mut pb = PathBuilder::new();
                for cmd in commands {
                    match *cmd {
                        PathCommand::MoveTo { x: cx, y: cy } => {
                            pb.move_to(
                                px + cx as f32 * font_size_px,
                                py + cy as f32 * font_size_px,
                            );
                        }
                        PathCommand::LineTo { x: cx, y: cy } => {
                            pb.line_to(
                                px + cx as f32 * font_size_px,
                                py + cy as f32 * font_size_px,
                            );
                        }
                        PathCommand::QuadTo {
                            x1,
                            y1,
                            x: cx,
                            y: cy,
                        } => {
                            pb.quad_to(
                                px + x1 as f32 * font_size_px,
                                py + y1 as f32 * font_size_px,
                                px + cx as f32 * font_size_px,
                                py + cy as f32 * font_size_px,
                            );
                        }
                        PathCommand::CubicTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x: cx,
                            y: cy,
                        } => {
                            pb.cubic_to(
                                px + x1 as f32 * font_size_px,
                                py + y1 as f32 * font_size_px,
                                px + x2 as f32 * font_size_px,
                                py + y2 as f32 * font_size_px,
                                px + cx as f32 * font_size_px,
                                py + cy as f32 * font_size_px,
                            );
                        }
                        PathCommand::Close => {
                            pb.close();
                        }
                    }
                }
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color(Rgba::from_ratex(*color).to_skia());
                    paint.anti_alias = true;
                    if *fill {
                        pixmap.fill_path(
                            &path,
                            &paint,
                            FillRule::Winding,
                            Transform::identity(),
                            None,
                        );
                    } else {
                        let stroke = Stroke {
                            width: (font_size_px * 0.04).max(0.85),
                            line_cap: LineCap::Round,
                            line_join: LineJoin::Round,
                            ..Stroke::default()
                        };
                        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }
            }

            DisplayItem::GlyphPath {
                x,
                y,
                scale,
                font: font_name,
                char_code,
                color,
            } => {
                let gx = ox + *x as f32 * font_size_px;
                let gy = oy + *y as f32 * font_size_px;
                let em_px = (font_size_px * *scale as f32).max(1.0);
                let (font, gid) = fonts.resolve_math_glyph(font_name, *char_code);
                let px_scale = em_to_px_scale(font, em_px);
                let glyph = gid.with_scale_and_position(px_scale, point(gx, gy));
                if let Some(outlined) = font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    let rgba = Rgba::from_ratex(*color);
                    let pw = pixmap.width() as i32;
                    let ph = pixmap.height() as i32;
                    let data = pixmap.data_mut();
                    outlined.draw(|dx, dy, cov| {
                        let ix = bounds.min.x.floor() as i32 + dx as i32;
                        let iy = bounds.min.y.floor() as i32 + dy as i32;
                        if ix < 0 || iy < 0 || ix >= pw || iy >= ph {
                            return;
                        }
                        let alpha = cov * (rgba.a as f32 / 255.0);
                        if alpha <= 0.002 {
                            return;
                        }
                        let idx = ((iy * pw + ix) as usize) * 4;
                        blend_premultiplied(data, idx, rgba.r, rgba.g, rgba.b, alpha);
                    });
                }
            }
        }
    }

    Some(pixmap)
}

/// Alpha-blend straight-alpha source RGB with coverage `alpha` onto premultiplied RGBA8 buffer.
#[inline]
pub fn blend_premultiplied(data: &mut [u8], idx: usize, sr: u8, sg: u8, sb: u8, alpha: f32) {
    let inv = 1.0 - alpha;
    let dst_r = data[idx] as f32;
    let dst_g = data[idx + 1] as f32;
    let dst_b = data[idx + 2] as f32;
    let dst_a = data[idx + 3] as f32;

    data[idx] = (sr as f32 * alpha + dst_r * inv).round().clamp(0.0, 255.0) as u8;
    data[idx + 1] = (sg as f32 * alpha + dst_g * inv).round().clamp(0.0, 255.0) as u8;
    data[idx + 2] = (sb as f32 * alpha + dst_b * inv).round().clamp(0.0, 255.0) as u8;
    data[idx + 3] = (255.0 * alpha + dst_a * inv).round().clamp(0.0, 255.0) as u8;
}

#[test]
fn fraction_metrics_cache_and_ink() {
    let mut engine = MathEngine::new();
    let fonts = FontSet::load();
    let mut render = |display| {
        engine.get_or_layout(
            r"\frac{1}{x^2}",
            display,
            22.,
            Rgba::rgb(20, 20, 20),
            &fonts,
        )
    };
    let inline = render(false);
    assert!(Arc::ptr_eq(&inline, &render(false)));
    let block = render(true);
    assert!(!Arc::ptr_eq(&inline, &block));
    assert!(block.height_px > 0. && block.depth_px > 0.);
    assert!(
        block
            .pixmap
            .as_ref()
            .unwrap()
            .pixels()
            .iter()
            .any(|p| p.alpha() > 0)
    );
}

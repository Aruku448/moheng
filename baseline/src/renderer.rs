//! Viewport renderer using tiny-skia and a cached glyph coverage map.

use std::collections::HashMap;

use ab_glyph::{Font, FontArc, GlyphId, ScaleFont, point};
use tiny_skia::{Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};

use crate::fonts::{FontSet, TextFace, em_to_px_scale};
use crate::layout::{CachedLayout, LayoutElement};
use crate::math::blend_premultiplied;
use crate::theme::{Rgba, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphCacheKey {
    face: TextFace,
    ch: char,
    em_tenths_px: u32,
}

struct CachedGlyph {
    offset_x: i32,
    offset_y: i32,
    width: u32,
    height: u32,
    coverage: Vec<u8>,
}

pub struct Renderer {
    pixmap: Option<Pixmap>,
    glyph_cache: HashMap<GlyphCacheKey, Option<CachedGlyph>>,
}

impl Renderer {
    pub fn new() -> Self {
        Self {
            pixmap: None,
            glyph_cache: HashMap::new(),
        }
    }

    pub fn clear_cache(&mut self) {
        self.glyph_cache.clear();
    }

    pub fn render_viewport(
        &mut self,
        width: u32,
        height: u32,
        scroll_y: f32,
        layout: &CachedLayout,
        fonts: &FontSet,
    ) -> &[u8] {
        let needs_alloc = self
            .pixmap
            .as_ref()
            .is_none_or(|p| p.width() != width || p.height() != height);
        if needs_alloc {
            self.pixmap = Pixmap::new(width.max(1), height.max(1));
        }

        let pixmap = self.pixmap.as_mut().expect("pixmap allocated");
        pixmap.fill(Theme::DESK_BG.to_skia());

        let vw = width as f32;
        let vh = height as f32;
        let sf = layout.scale_factor;

        // Draw warm-white rice-paper sheet with subtle border.
        let paper_top = (layout.paper_y - scroll_y).max(0.0);
        let paper_bottom = (layout.total_height - Theme::DESK_MARGIN_Y * sf - scroll_y).min(vh);
        if paper_bottom > paper_top {
            let sheet_h = paper_bottom - paper_top;
            let radius = 4.0 * sf;
            // Subtle shadow under sheet edge.
            fill_rounded_rect(
                pixmap,
                layout.paper_x + 1.5 * sf,
                paper_top + 2.0 * sf,
                layout.paper_w,
                sheet_h,
                radius,
                Rgba::rgba(120, 108, 92, 22),
            );
            fill_rounded_rect(
                pixmap,
                layout.paper_x,
                paper_top,
                layout.paper_w,
                sheet_h,
                radius,
                Theme::PAPER_BG,
            );
            stroke_rounded_rect(
                pixmap,
                layout.paper_x,
                paper_top,
                layout.paper_w,
                sheet_h,
                radius,
                Theme::PAPER_BORDER,
                (1.0 * sf).max(1.0),
            );
        }

        let cull_top = scroll_y - 24.0 * sf;
        let cull_bottom = scroll_y + vh + 24.0 * sf;

        // Pass 1: backgrounds & horizontal lines.
        for elem in &layout.elements {
            let (yt, yb) = elem.y_bounds();
            if yb < cull_top || yt > cull_bottom {
                continue;
            }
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
                } => {
                    let sy = *y - scroll_y;
                    fill_rounded_rect(pixmap, *x, sy, *w, *h, *radius, *color);
                    if let Some(bc) = border_color {
                        if *border_width > 0.0 {
                            stroke_rounded_rect(
                                pixmap,
                                *x,
                                sy,
                                *w,
                                *h,
                                *radius,
                                *bc,
                                *border_width,
                            );
                        }
                    }
                }
                LayoutElement::HLine {
                    x,
                    y,
                    w,
                    thickness,
                    color,
                } => {
                    let sy = *y - scroll_y - *thickness * 0.5;
                    if let Some(rect) =
                        tiny_skia::Rect::from_xywh(*x, sy, *w, (*thickness).max(1.0))
                    {
                        let mut paint = Paint::default();
                        paint.set_color(color.to_skia());
                        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
                    }
                }
                _ => {}
            }
        }

        // Pass 2: text runs & math formulas.
        for elem in &layout.elements {
            let (yt, yb) = elem.y_bounds();
            if yb < cull_top || yt > cull_bottom {
                continue;
            }
            match elem {
                LayoutElement::Text {
                    x,
                    baseline_y,
                    text,
                    face,
                    em_px,
                    color,
                } => {
                    let sy = *baseline_y - scroll_y;
                    Self::draw_text(
                        &mut self.glyph_cache,
                        pixmap,
                        *x,
                        sy,
                        text,
                        *face,
                        *em_px,
                        *color,
                        fonts,
                    );
                }
                LayoutElement::Math {
                    x,
                    baseline_y,
                    formula,
                } => {
                    if let Some(ref mpix) = formula.pixmap {
                        let dx = *x - formula.pad_px;
                        let dy = *baseline_y - scroll_y - formula.height_px - formula.pad_px;
                        let paint = PixmapPaint::default();
                        pixmap.draw_pixmap(
                            dx.round() as i32,
                            dy.round() as i32,
                            mpix.as_ref(),
                            &paint,
                            Transform::identity(),
                            None,
                        );
                    }
                }
                _ => {}
            }
        }

        // Thin vertical scrollbar when document is taller than viewport.
        if layout.total_height > vh + 1.0 {
            let bar_w = (6.0 * sf).max(4.0);
            let bar_x = vw - bar_w - (4.0 * sf).max(3.0);
            let track_margin = (6.0 * sf).max(4.0);
            let track_h = (vh - track_margin * 2.0).max(20.0);
            fill_rounded_rect(
                pixmap,
                bar_x,
                track_margin,
                bar_w,
                track_h,
                bar_w * 0.5,
                Theme::SCROLLBAR_TRACK,
            );

            let max_scroll = (layout.total_height - vh).max(1.0);
            let ratio = (vh / layout.total_height).clamp(0.05, 1.0);
            let thumb_h = (track_h * ratio).max(28.0 * sf).min(track_h);
            let thumb_y =
                track_margin + (scroll_y / max_scroll).clamp(0.0, 1.0) * (track_h - thumb_h);
            fill_rounded_rect(
                pixmap,
                bar_x,
                thumb_y,
                bar_w,
                thumb_h,
                bar_w * 0.5,
                Theme::SCROLLBAR_THUMB,
            );
        }

        pixmap.data()
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        glyph_cache: &mut HashMap<GlyphCacheKey, Option<CachedGlyph>>,
        pixmap: &mut Pixmap,
        start_x: f32,
        baseline_y: f32,
        text: &str,
        face: TextFace,
        em_px: f32,
        color: Rgba,
        fonts: &FontSet,
    ) {
        let em_tenths_px = (em_px * 10.0).round().max(10.0) as u32;
        let actual_em = em_tenths_px as f32 / 10.0;
        let pw = pixmap.width() as i32;
        let ph = pixmap.height() as i32;
        let data = pixmap.data_mut();

        let mut cursor_x = start_x;
        let base_y_i = baseline_y.round() as i32;
        let alpha_scale = color.a as f32 / 255.0;

        for ch in text.chars() {
            let (font, gid) = fonts.resolve_text_glyph(ch, face);
            let advance = font
                .as_scaled(em_to_px_scale(font, actual_em))
                .h_advance(gid);
            if ch == ' ' || ch == '\t' {
                cursor_x += advance;
                continue;
            }

            let key = GlyphCacheKey {
                face,
                ch,
                em_tenths_px,
            };
            let entry = glyph_cache
                .entry(key)
                .or_insert_with(|| rasterize_glyph(font, gid, actual_em));

            if let Some(g) = entry {
                let dst_x0 = cursor_x.round() as i32 + g.offset_x;
                let dst_y0 = base_y_i + g.offset_y;
                let gw = g.width as i32;
                let gh = g.height as i32;

                for gy in 0..gh {
                    let py = dst_y0 + gy;
                    if py < 0 || py >= ph {
                        continue;
                    }
                    let row_off = (gy * gw) as usize;
                    for gx in 0..gw {
                        let px = dst_x0 + gx;
                        if px < 0 || px >= pw {
                            continue;
                        }
                        let cov = g.coverage[row_off + gx as usize];
                        if cov == 0 {
                            continue;
                        }
                        let alpha = (cov as f32 / 255.0) * alpha_scale;
                        let idx = ((py * pw + px) as usize) * 4;
                        blend_premultiplied(data, idx, color.r, color.g, color.b, alpha);
                    }
                }
            }

            cursor_x += advance;
        }
    }
}

fn rasterize_glyph(font: &FontArc, gid: GlyphId, em_px: f32) -> Option<CachedGlyph> {
    let scale = em_to_px_scale(font, em_px);
    let glyph = gid.with_scale_and_position(scale, point(0.0, 0.0));
    let outlined = font.outline_glyph(glyph)?;
    let bounds = outlined.px_bounds();
    let w = (bounds.max.x - bounds.min.x).ceil().max(0.0) as u32;
    let h = (bounds.max.y - bounds.min.y).ceil().max(0.0) as u32;
    if w == 0 || h == 0 {
        return None;
    }

    let mut coverage = vec![0u8; (w * h) as usize];
    outlined.draw(|dx, dy, c| {
        if dx < w && dy < h {
            coverage[(dy * w + dx) as usize] = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    });

    Some(CachedGlyph {
        offset_x: bounds.min.x.floor() as i32,
        offset_y: bounds.min.y.floor() as i32,
        width: w,
        height: h,
        coverage,
    })
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    if r < 0.5 {
        let mut pb = PathBuilder::new();
        pb.move_to(x, y);
        pb.line_to(x + w, y);
        pb.line_to(x + w, y + h);
        pb.line_to(x, y + h);
        pb.close();
        return pb.finish();
    }

    let k = r * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_rounded_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgba) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    if r < 0.5 {
        if let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w, h) {
            let mut paint = Paint::default();
            paint.set_color(color.to_skia());
            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
        return;
    }
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Rgba,
    width: f32,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

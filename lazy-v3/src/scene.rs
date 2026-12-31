//! Converts a `CachedLayout` into static GPU draw quads in document space.

use crate::atlas::Atlas;
use crate::contract::*;
use crate::fonts::FontSet;
use crate::layout::{CachedLayout, LayoutElement};
use crate::theme::{Rgba, Theme};

/// Build all static quads (paper shadow, paper sheet, backgrounds, rules, text glyphs,
/// and math formulas) in document coordinates. Scrollbar is rendered separately by `Batch`.
pub fn build(layout: &CachedLayout, fonts: &FontSet, sf: f32, atlas: &mut Atlas) -> Vec<Quad> {
    let mut quads = Vec::with_capacity(layout.elements.len().saturating_mul(4) + 2);

    // Paper sheet shadow, background, and subtle border in document space.
    let paper_top = layout.paper_y;
    let paper_bottom = layout.total_height - Theme::DESK_MARGIN_Y * sf;
    if paper_bottom > paper_top {
        let sheet_h = paper_bottom - paper_top;
        let radius = 4.0 * sf;
        // Subtle shadow under sheet edge.
        push_rect(
            &mut quads,
            layout.paper_x + 1.5 * sf,
            paper_top + 2.0 * sf,
            layout.paper_w,
            sheet_h,
            srgb(Rgba::rgba(120, 108, 92, 22)),
            radius,
            [0.0; 4],
            0.0,
        );
        // Warm-white rice-paper sheet with border.
        push_rect(
            &mut quads,
            layout.paper_x,
            paper_top,
            layout.paper_w,
            sheet_h,
            srgb(Theme::PAPER_BG),
            radius,
            srgb(Theme::PAPER_BORDER),
            (1.0 * sf).max(1.0),
        );
    }

    // Pass 1: backgrounds & horizontal lines.
    for elem in &layout.elements {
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
                let (border, bw) = match border_color {
                    Some(bc) if *border_width > 0.0 => (srgb(*bc), *border_width),
                    _ => ([0.0; 4], 0.0),
                };
                push_rect(
                    &mut quads,
                    *x,
                    *y,
                    *w,
                    *h,
                    srgb(*color),
                    *radius,
                    border,
                    bw,
                );
            }
            LayoutElement::HLine {
                x,
                y,
                w,
                thickness,
                color,
            } => {
                let h = (*thickness).max(1.0);
                let hy = *y - *thickness * 0.5;
                push_rect(&mut quads, *x, hy, *w, h, srgb(*color), 0.0, [0.0; 4], 0.0);
            }
            _ => {}
        }
    }

    // Pass 2: text runs & math formulas.
    for elem in &layout.elements {
        match elem {
            LayoutElement::Text {
                x,
                baseline_y,
                text,
                face,
                em_px,
                color,
            } => {
                let em_tenths_px = (*em_px * 10.0).round().max(10.0) as u32;
                let actual_em = em_tenths_px as f32 / 10.0;
                let tint = srgb(*color);
                let mut cursor_x = *x;
                let base_y_i = baseline_y.round() as i32;

                for ch in text.chars() {
                    if ch == ' ' || ch == '\t' {
                        cursor_x += fonts.char_advance(ch, *face, actual_em);
                        continue;
                    }

                    let sprite = atlas.glyph(fonts, ch, *face, actual_em);
                    if sprite.w > 0 && sprite.h > 0 {
                        let dst_x = (cursor_x.round() as i32 + sprite.left) as f32;
                        let dst_y = (base_y_i + sprite.top) as f32;
                        quads.push(Quad {
                            rect: [dst_x, dst_y, sprite.w as f32, sprite.h as f32],
                            uv: sprite.uv,
                            color: tint,
                            border: [0.0; 4],
                            params: [1.0, 0.0, 0.0, sprite.layer as f32],
                        });
                    }

                    cursor_x += sprite.advance;
                }
            }
            LayoutElement::Math {
                x,
                baseline_y,
                formula,
            } => {
                if formula.pixmap.is_some() {
                    let sprite = atlas.formula(formula);
                    if sprite.w > 0 && sprite.h > 0 {
                        let dx = (*x - formula.pad_px).round();
                        let dy = (*baseline_y - formula.height_px - formula.pad_px).round();
                        quads.push(Quad {
                            rect: [dx, dy, sprite.w as f32, sprite.h as f32],
                            uv: sprite.uv,
                            color: [1.0, 1.0, 1.0, 1.0],
                            border: [0.0; 4],
                            params: [1.0, 0.0, 0.0, sprite.layer as f32],
                        });
                    }
                }
            }
            _ => {}
        }
    }

    quads
}

#[inline]
fn srgb(c: Rgba) -> [f32; 4] {
    [
        c.r as f32 / 255.0,
        c.g as f32 / 255.0,
        c.b as f32 / 255.0,
        c.a as f32 / 255.0,
    ]
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn push_rect(
    quads: &mut Vec<Quad>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 4],
    radius: f32,
    border: [f32; 4],
    border_width: f32,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    quads.push(Quad {
        rect: [x, y, w, h],
        uv: [0.0; 4],
        color,
        border,
        params: [0.0, r, border_width.max(0.0), 0.0],
    });
}

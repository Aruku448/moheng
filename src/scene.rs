//! Converts a `CachedLayout` into static GPU draw quads in document space.

use crate::atlas::Atlas;
use crate::contract::*;
use crate::fonts::{FontSet, is_cjk_char, quantize_em};
use crate::layout::{CachedLayout, LayoutElement};
use crate::math::MathQuadItem;
use crate::theme::{Rgba, Theme, ThemePalette};

/// Push the document paper shadow and sheet background quads (default Paper palette).
pub fn paper_quads(
    paper_x: f32,
    paper_y: f32,
    paper_w: f32,
    total_height: f32,
    sf: f32,
    quads: &mut Vec<Quad>,
) {
    paper_quads_with_palette(
        paper_x,
        paper_y,
        paper_w,
        total_height,
        sf,
        &ThemePalette::paper(),
        quads,
    );
}

/// Push the document paper shadow and sheet background quads using `palette`.
pub fn paper_quads_with_palette(
    paper_x: f32,
    paper_y: f32,
    paper_w: f32,
    total_height: f32,
    sf: f32,
    palette: &ThemePalette,
    quads: &mut Vec<Quad>,
) {
    let paper_top = paper_y;
    let paper_bottom = total_height - Theme::DESK_MARGIN_Y * sf;
    if paper_bottom > paper_top {
        let sheet_h = paper_bottom - paper_top;
        let radius = 8.0 * sf;
        let is_dark = (palette.paper_bg.r as u32 * 299
            + palette.paper_bg.g as u32 * 587
            + palette.paper_bg.b as u32 * 114)
            < 128_000;
        let (outer_shadow_a, inner_shadow_a) = if is_dark { (40, 56) } else { (12, 18) };
        // Soft ambient elevation shadow + subtle contact edge.
        push_rect(
            quads,
            paper_x - 1.0 * sf,
            paper_top + 4.0 * sf,
            paper_w + 2.0 * sf,
            sheet_h + 2.0 * sf,
            srgb(Rgba::rgba(0, 0, 0, outer_shadow_a)),
            radius + 2.0 * sf,
            [0.0; 4],
            0.0,
        );
        push_rect(
            quads,
            paper_x + 0.5 * sf,
            paper_top + 1.5 * sf,
            paper_w,
            sheet_h,
            srgb(Rgba::rgba(0, 0, 0, inner_shadow_a)),
            radius,
            [0.0; 4],
            0.0,
        );
        push_rect(
            quads,
            paper_x,
            paper_top,
            paper_w,
            sheet_h,
            srgb(palette.paper_bg),
            radius,
            srgb(palette.paper_border),
            (1.0 * sf).max(1.0),
        );
    }
}

/// Build `(background_quads, foreground_quads)` for a single chunk's elements in one pass.
pub fn build_chunk(
    elements: &[LayoutElement],
    fonts: &FontSet,
    atlas: &mut Atlas,
) -> (Vec<Quad>, Vec<Quad>) {
    let mut bg = Vec::new();
    let mut fg = Vec::with_capacity(elements.len().saturating_mul(4));

    for elem in elements {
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
                span: _,
            } => {
                let (border, bw) = match border_color {
                    Some(bc) if *border_width > 0.0 => (srgb(*bc), *border_width),
                    _ => ([0.0; 4], 0.0),
                };
                push_rect(
                    &mut bg,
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
                push_rect(&mut bg, *x, hy, *w, h, srgb(*color), 0.0, [0.0; 4], 0.0);
            }
            LayoutElement::Text {
                x,
                baseline_y,
                text,
                face,
                em_px,
                color,
                span: _,
            } => {
                let (em_tenths_px, actual_em) = quantize_em(*em_px);
                let tint = srgb(*color);
                let mut cursor_x = *x;
                let base_y_i = baseline_y.round() as i32;
                let mut prev_ch: Option<char> = None;

                for ch in text.chars() {
                    if let Some(prev) = prev_ch {
                        cursor_x += fonts.kern(prev, ch, *face, actual_em);
                    }
                    prev_ch = Some(ch);
                    let use_subpx = em_tenths_px <= 280 && !is_cjk_char(ch);
                    let (base_x, subpx) = if use_subpx {
                        let bx = cursor_x.floor() as i32;
                        let phase = ((cursor_x - bx as f32) * 4.0).floor().clamp(0.0, 3.0) as u8;
                        (bx, phase)
                    } else {
                        (cursor_x.round() as i32, 0)
                    };
                    let sprite = atlas.glyph_quantized_subpx(fonts, ch, *face, em_tenths_px, subpx);
                    if sprite.w > 0 && sprite.h > 0 {
                        let dst_x = (base_x + sprite.left) as f32;
                        let dst_y = (base_y_i + sprite.top) as f32;
                        fg.push(Quad {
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
                span: _,
            } => {
                let origin_x = *x;
                let origin_y = *baseline_y - formula.height_px;
                if formula.pixmap.is_some() {
                    let sprite = atlas.formula(formula);
                    if sprite.w > 0 && sprite.h > 0 {
                        let dx = (origin_x - formula.pad_px).round();
                        let dy = (origin_y - formula.pad_px).round();
                        fg.push(Quad {
                            rect: [dx, dy, sprite.w as f32, sprite.h as f32],
                            uv: sprite.uv,
                            color: [1.0, 1.0, 1.0, 1.0],
                            border: [0.0; 4],
                            params: [1.0, 0.0, 0.0, sprite.layer as f32],
                        });
                    }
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
                            push_rect(
                                &mut fg,
                                origin_x + *rx,
                                origin_y + *ry,
                                *rw,
                                *rh,
                                srgb(*color),
                                0.0,
                                [0.0; 4],
                                0.0,
                            );
                        }
                        MathQuadItem::Glyph {
                            x: gx,
                            y: gy,
                            em_tenths_px,
                            font_id,
                            char_code,
                            color,
                        } => {
                            let sprite =
                                atlas.math_glyph(fonts, *font_id, *char_code, *em_tenths_px);
                            if sprite.w > 0 && sprite.h > 0 {
                                let dst_x = ((origin_x + *gx).round() as i32 + sprite.left) as f32;
                                let dst_y = ((origin_y + *gy).round() as i32 + sprite.top) as f32;
                                fg.push(Quad {
                                    rect: [dst_x, dst_y, sprite.w as f32, sprite.h as f32],
                                    uv: sprite.uv,
                                    color: srgb(*color),
                                    border: [0.0; 4],
                                    params: [1.0, 0.0, 0.0, sprite.layer as f32],
                                });
                            }
                        }
                    }
                }
            }
            LayoutElement::Image { .. } => {
                // External images render on the dedicated Rgba16Float mipmapped pipeline in Batch,
                // keeping the 2048x2048 glyph atlas completely free of large bitmaps.
            }
        }
    }

    (bg, fg)
}

/// Build all static quads (paper shadow, paper sheet, backgrounds, rules, text glyphs,
/// and math formulas) in document coordinates. Scrollbar is rendered separately by `Batch`.
#[allow(dead_code)]
pub fn build(layout: &CachedLayout, fonts: &FontSet, sf: f32, atlas: &mut Atlas) -> Vec<Quad> {
    let (bg, fg) = build_chunk(&layout.elements, fonts, atlas);
    let mut quads = Vec::with_capacity(2 + bg.len() + fg.len());
    paper_quads(
        layout.paper_x,
        layout.paper_y,
        layout.paper_w,
        layout.total_height,
        sf,
        &mut quads,
    );
    quads.extend(bg);
    quads.extend(fg);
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

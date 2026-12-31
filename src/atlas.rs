//! CPU-packed RGBA8 premultiplied sRGB glyph & formula texture atlas.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Weak};

use ab_glyph::{Font, GlyphId, PxScale, ScaleFont, point};
use ratex_font::FontId;

use crate::contract::*;
use crate::fonts::{FontSet, TextFace, em_to_px_scale, quantize_em};
use crate::images::DecodedImage;
use crate::math::CachedFormula;

#[derive(Default)]
struct FxHasher(u64);

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ (b as u64)).wrapping_mul(0x517C_C1B7_2722_0A95);
        }
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517C_C1B7_2722_0A95);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517C_C1B7_2722_0A95);
    }
}

type FxHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;

pub const PAGE_SIZE: u32 = 2048;
const PADDING: u32 = 1;
const MAX_SPRITE_SIZE: u32 = PAGE_SIZE - PADDING * 2;
const PAGE_BYTES: usize = (PAGE_SIZE as usize) * (PAGE_SIZE as usize) * 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: TextFace,
    ch: char,
    em_tenths_px: u32,
    subpx: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MathGlyphKey {
    font_id: Option<FontId>,
    char_code: u32,
    em_tenths_px: u32,
}

#[derive(Debug, Clone, Copy)]
struct CachedSprite {
    uv: [f32; 4],
    layer: u32,
    left: i32,
    top: i32,
    w: u32,
    h: u32,
    advance: f32,
}

impl CachedSprite {
    #[inline]
    fn to_sprite(self) -> Sprite {
        Sprite {
            uv: self.uv,
            layer: self.layer,
            left: self.left,
            top: self.top,
            w: self.w,
            h: self.h,
            advance: self.advance,
        }
    }

    #[inline]
    fn empty(advance: f32) -> Self {
        Self {
            uv: [0.0; 4],
            layer: 0,
            left: 0,
            top: 0,
            w: 0,
            h: 0,
            advance,
        }
    }
}

struct FormulaCacheEntry {
    weak: Weak<CachedFormula>,
    sprite: CachedSprite,
}

struct ImageCacheEntry {
    weak: Weak<DecodedImage>,
    sprite: CachedSprite,
}

struct Preview {
    pixels: Weak<image::RgbaImage>,
    sprite: CachedSprite,
}

struct ShelfPage {
    cursor_x: u32,
    cursor_y: u32,
    row_h: u32,
}

pub struct Atlas {
    /// RGBA8 premultiplied sRGB pages, each `PAGE_SIZE x PAGE_SIZE` (`2048x2048`).
    pub pages: Vec<Vec<u8>>,
    shelves: Vec<ShelfPage>,
    glyph_cache: FxHashMap<GlyphKey, CachedSprite>,
    math_glyph_cache: FxHashMap<MathGlyphKey, CachedSprite>,
    formula_cache: FxHashMap<usize, FormulaCacheEntry>,
    image_cache: FxHashMap<usize, ImageCacheEntry>,
    previews: FxHashMap<usize, Preview>,
    generation: u64,
    dirty_y: Option<(u32, u32)>,
    single_page_budget: bool,
    overflowed: bool,
}

impl Default for Atlas {
    fn default() -> Self {
        Self::new()
    }
}

impl Atlas {
    // The common single-page case grows monotonically by shelves.
    #[allow(dead_code)]
    pub fn rows(&self) -> (u32, u32) {
        self.shelves
            .first()
            .map(|s| (s.cursor_y, s.cursor_y + s.row_h))
            .unwrap_or_default()
    }

    pub fn new() -> Self {
        Self {
            pages: Vec::new(),
            shelves: Vec::new(),
            glyph_cache: FxHashMap::default(),
            math_glyph_cache: FxHashMap::default(),
            formula_cache: FxHashMap::default(),
            image_cache: FxHashMap::default(),
            previews: FxHashMap::default(),
            generation: 0,
            dirty_y: None,
            single_page_budget: false,
            overflowed: false,
        }
    }

    #[inline]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[inline]
    pub fn set_single_page_budget(&mut self, enabled: bool) {
        self.single_page_budget = enabled;
        if !enabled {
            self.overflowed = false;
        }
    }

    #[inline]
    pub fn is_overflowed(&self) -> bool {
        self.overflowed
    }

    #[inline]
    pub fn take_overflowed(&mut self) -> bool {
        std::mem::replace(&mut self.overflowed, false)
    }

    #[inline]
    pub fn take_dirty_rows(&mut self) -> Option<(u32, u32)> {
        self.dirty_y.take()
    }

    pub fn used_rows(&self) -> Vec<u32> {
        self.shelves
            .iter()
            .map(|s| (s.cursor_y + s.row_h).min(PAGE_SIZE))
            .collect()
    }

    /// Clear atlas contents in-place while reusing the first 16 MiB page allocation.
    pub fn clear_in_place(&mut self) {
        let prev_used = self
            .shelves
            .first()
            .map(|s| (s.cursor_y + s.row_h).min(PAGE_SIZE))
            .unwrap_or(0);
        self.pages.truncate(1);
        self.shelves.truncate(1);
        if let Some(page) = self.pages.first_mut() {
            let clear_bytes = ((prev_used as usize) * (PAGE_SIZE as usize) * 4).min(page.len());
            page[..clear_bytes].fill(0);
        }
        if let Some(shelf) = self.shelves.first_mut() {
            shelf.cursor_x = 0;
            shelf.cursor_y = 0;
            shelf.row_h = 0;
        }
        self.glyph_cache.clear();
        self.math_glyph_cache.clear();
        self.formula_cache.clear();
        self.image_cache.clear();
        self.previews.clear();
        self.generation = self.generation.wrapping_add(1);
        self.dirty_y = if prev_used > 0 {
            Some((0, prev_used))
        } else {
            None
        };
        self.overflowed = false;
    }

    #[inline]
    fn mark_dirty_rows(&mut self, layer: u32, y0: u32, y1: u32) {
        if layer == 0 && y1 > y0 {
            let y1 = y1.min(PAGE_SIZE);
            self.dirty_y = Some(match self.dirty_y {
                Some((a, b)) => (a.min(y0), b.max(y1)),
                None => (y0, y1),
            });
        }
    }

    #[allow(dead_code)]
    pub fn glyph(&mut self, fonts: &FontSet, ch: char, face: TextFace, em: f32) -> Sprite {
        let (em_tenths_px, _) = quantize_em(em);
        self.glyph_quantized(fonts, ch, face, em_tenths_px)
    }

    pub fn glyph_quantized(
        &mut self,
        fonts: &FontSet,
        ch: char,
        face: TextFace,
        em_tenths_px: u32,
    ) -> Sprite {
        self.glyph_quantized_subpx(fonts, ch, face, em_tenths_px, 0)
    }

    /// Rasterize/lookup a glyph with 4-phase horizontal subpixel positioning (`subpx` in `0..4`,
    /// corresponding to `0.00, 0.25, 0.50, 0.75` px horizontal offset).
    pub fn glyph_quantized_subpx(
        &mut self,
        fonts: &FontSet,
        ch: char,
        face: TextFace,
        em_tenths_px: u32,
        subpx: u8,
    ) -> Sprite {
        let subpx = subpx.min(3);
        let key = GlyphKey {
            face,
            ch,
            em_tenths_px,
            subpx,
        };

        if let Some(&cached) = self.glyph_cache.get(&key) {
            return cached.to_sprite();
        }

        let actual_em = em_tenths_px as f32 / 10.0;
        let (font, ratio, gid) = fonts.resolve_text_glyph_with_ratio(ch, face);
        let advance = font.as_scaled(PxScale::from(actual_em * ratio)).h_advance(gid);

        if ch == ' ' || ch == '\t' {
            let sprite = CachedSprite::empty(advance);
            self.glyph_cache.insert(key, sprite);
            return sprite.to_sprite();
        }

        let sprite = match rasterize_glyph_subpx(font, gid, actual_em, subpx as f32 * 0.25) {
            Some((offset_x, offset_y, src_w, src_h, coverage))
                if coverage.iter().any(|&c| c > 0) =>
            {
                let (packed_w, packed_h, packed_cov) =
                    if src_w <= MAX_SPRITE_SIZE && src_h <= MAX_SPRITE_SIZE {
                        (src_w, src_h, coverage)
                    } else {
                        let (dw, dh) = fit_within(src_w, src_h, MAX_SPRITE_SIZE);
                        let down = downsample_coverage(&coverage, src_w, src_h, dw, dh);
                        (dw, dh, down)
                    };

                if let Some((layer, dst_x, dst_y)) = self.try_alloc_rect(packed_w, packed_h) {
                    self.blit_white_alpha(layer, dst_x, dst_y, packed_w, packed_h, &packed_cov);

                    CachedSprite {
                        uv: rect_uv(dst_x, dst_y, packed_w, packed_h),
                        layer,
                        left: offset_x,
                        top: offset_y,
                        w: src_w,
                        h: src_h,
                        advance,
                    }
                } else {
                    return CachedSprite::empty(advance).to_sprite();
                }
            }
            _ => CachedSprite::empty(advance),
        };

        self.glyph_cache.insert(key, sprite);
        sprite.to_sprite()
    }

    pub fn math_glyph(
        &mut self,
        fonts: &FontSet,
        font_id: Option<FontId>,
        char_code: u32,
        em_tenths_px: u32,
    ) -> Sprite {
        let key = MathGlyphKey {
            font_id,
            char_code,
            em_tenths_px,
        };
        if let Some(&cached) = self.math_glyph_cache.get(&key) {
            return cached.to_sprite();
        }

        let actual_em = em_tenths_px as f32 / 10.0;
        let (font, ratio, gid) = fonts.resolve_math_glyph_by_id(font_id, char_code);
        let sprite = match rasterize_glyph_with_scale(font, gid, PxScale::from(actual_em * ratio)) {
            Some((offset_x, offset_y, src_w, src_h, coverage))
                if coverage.iter().any(|&c| c > 0) =>
            {
                let (packed_w, packed_h, packed_cov) =
                    if src_w <= MAX_SPRITE_SIZE && src_h <= MAX_SPRITE_SIZE {
                        (src_w, src_h, coverage)
                    } else {
                        let (dw, dh) = fit_within(src_w, src_h, MAX_SPRITE_SIZE);
                        let down = downsample_coverage(&coverage, src_w, src_h, dw, dh);
                        (dw, dh, down)
                    };

                if let Some((layer, dst_x, dst_y)) = self.try_alloc_rect(packed_w, packed_h) {
                    self.blit_white_alpha(layer, dst_x, dst_y, packed_w, packed_h, &packed_cov);
                    CachedSprite {
                        uv: rect_uv(dst_x, dst_y, packed_w, packed_h),
                        layer,
                        left: offset_x,
                        top: offset_y,
                        w: src_w,
                        h: src_h,
                        advance: 0.0,
                    }
                } else {
                    return CachedSprite::empty(0.0).to_sprite();
                }
            }
            _ => CachedSprite::empty(0.0),
        };

        self.math_glyph_cache.insert(key, sprite);
        sprite.to_sprite()
    }

    pub fn formula(&mut self, f: &Arc<CachedFormula>) -> Sprite {
        let key = Arc::as_ptr(f) as usize;
        if let Some(entry) = self.formula_cache.get(&key) {
            // Confirm the original Arc is still alive so a reused heap address cannot collide.
            if entry.weak.strong_count() > 0 {
                return entry.sprite.to_sprite();
            }
        }

        let sprite = match f.pixmap {
            Some(ref pix) if pix.width() > 0 && pix.height() > 0 => {
                let data = pix.data();
                let has_ink = data.chunks_exact(4).any(|px| px[3] > 0);
                if !has_ink {
                    CachedSprite::empty(f.width_px)
                } else {
                    let src_w = pix.width();
                    let src_h = pix.height();

                    if src_w <= MAX_SPRITE_SIZE && src_h <= MAX_SPRITE_SIZE {
                        let Some((layer, dst_x, dst_y)) = self.try_alloc_rect(src_w, src_h) else {
                            return CachedSprite::empty(f.width_px).to_sprite();
                        };
                        self.blit_rgba(layer, dst_x, dst_y, src_w, src_h, data);
                        CachedSprite {
                            uv: rect_uv(dst_x, dst_y, src_w, src_h),
                            layer,
                            left: 0,
                            top: 0,
                            w: src_w,
                            h: src_h,
                            advance: f.width_px,
                        }
                    } else {
                        // Ultra-wide or ultra-tall formula: area-average downsample to fit one page
                        // while returning original logical dimensions for quad placement.
                        let (packed_w, packed_h) = fit_within(src_w, src_h, MAX_SPRITE_SIZE);
                        let down = downsample_rgba_premul(data, src_w, src_h, packed_w, packed_h);
                        let Some((layer, dst_x, dst_y)) = self.try_alloc_rect(packed_w, packed_h)
                        else {
                            return CachedSprite::empty(f.width_px).to_sprite();
                        };
                        self.blit_rgba(layer, dst_x, dst_y, packed_w, packed_h, &down);
                        CachedSprite {
                            uv: rect_uv(dst_x, dst_y, packed_w, packed_h),
                            layer,
                            left: 0,
                            top: 0,
                            w: src_w,
                            h: src_h,
                            advance: f.width_px,
                        }
                    }
                }
            }
            _ => CachedSprite::empty(f.width_px),
        };

        self.formula_cache.insert(
            key,
            FormulaCacheEntry {
                weak: Arc::downgrade(f),
                sprite,
            },
        );
        sprite.to_sprite()
    }

    pub fn image(&mut self, img: &Arc<DecodedImage>) -> Sprite {
        let key = Arc::as_ptr(img) as usize;
        if let Some(entry) = self.image_cache.get(&key) {
            if entry.weak.strong_count() > 0 {
                return entry.sprite.to_sprite();
            }
        }
        let (src_w, src_h) = (img.width, img.height);
        let srgb_rgba = img.to_srgb_premul_u8();
        let sprite = if src_w == 0 || src_h == 0 {
            CachedSprite::empty(0.0)
        } else if src_w <= MAX_SPRITE_SIZE && src_h <= MAX_SPRITE_SIZE {
            let Some((layer, dst_x, dst_y)) = self.try_alloc_rect(src_w, src_h) else {
                return CachedSprite::empty(0.0).to_sprite();
            };
            self.blit_rgba(layer, dst_x, dst_y, src_w, src_h, &srgb_rgba);
            CachedSprite {
                uv: rect_uv(dst_x, dst_y, src_w, src_h),
                layer,
                left: 0,
                top: 0,
                w: src_w,
                h: src_h,
                advance: src_w as f32,
            }
        } else {
            let (pw, ph) = fit_within(src_w, src_h, MAX_SPRITE_SIZE);
            let down = downsample_rgba_premul(&srgb_rgba, src_w, src_h, pw, ph);
            let Some((layer, dst_x, dst_y)) = self.try_alloc_rect(pw, ph) else {
                return CachedSprite::empty(0.0).to_sprite();
            };
            self.blit_rgba(layer, dst_x, dst_y, pw, ph, &down);
            CachedSprite {
                uv: rect_uv(dst_x, dst_y, pw, ph),
                layer,
                left: 0,
                top: 0,
                w: src_w,
                h: src_h,
                advance: src_w as f32,
            }
        };
        self.image_cache.insert(
            key,
            ImageCacheEntry {
                weak: Arc::downgrade(img),
                sprite,
            },
        );
        sprite.to_sprite()
    }

    /// The wall supplies bounded, premultiplied sRGB frames. One slot per
    /// visible source, including one reusable slot for the whole video stream.
    pub fn preview(&mut self, slot: usize, frame: &Arc<image::RgbaImage>) -> Option<Sprite> {
        let (w, h) = frame.dimensions();
        if w == 0 || h == 0 || w > MAX_SPRITE_SIZE || h > MAX_SPRITE_SIZE {
            return None;
        }
        let (layer, x, y) = if let Some(old) = self.previews.get(&slot)
            && (old.sprite.w, old.sprite.h) == (w, h)
        {
            if old.pixels.as_ptr() == Arc::as_ptr(frame) {
                return Some(old.sprite.to_sprite());
            }
            (
                old.sprite.layer,
                old.sprite.left as u32,
                old.sprite.top as u32,
            )
        } else {
            self.try_alloc_rect(w, h)?
        };
        self.blit_rgba(layer, x, y, w, h, frame.as_raw());
        let sprite = CachedSprite {
            uv: rect_uv(x, y, w, h),
            layer,
            left: x as i32,
            top: y as i32,
            w,
            h,
            advance: 0.,
        };
        self.previews.insert(
            slot,
            Preview {
                pixels: Arc::downgrade(frame),
                sprite,
            },
        );
        Some(sprite.to_sprite())
    }

    fn try_alloc_rect(&mut self, w: u32, h: u32) -> Option<(u32, u32, u32)> {
        debug_assert!(w > 0 && w <= MAX_SPRITE_SIZE);
        debug_assert!(h > 0 && h <= MAX_SPRITE_SIZE);

        let alloc_w = w + PADDING * 2;
        let alloc_h = h + PADDING * 2;

        for (layer_idx, shelf) in self.shelves.iter_mut().enumerate() {
            if shelf.cursor_x + alloc_w <= PAGE_SIZE && shelf.cursor_y + alloc_h <= PAGE_SIZE {
                let x = shelf.cursor_x + PADDING;
                let y = shelf.cursor_y + PADDING;
                shelf.cursor_x += alloc_w;
                shelf.row_h = shelf.row_h.max(alloc_h);
                return Some((layer_idx as u32, x, y));
            }
            if shelf.cursor_y + shelf.row_h + alloc_h <= PAGE_SIZE {
                shelf.cursor_y += shelf.row_h;
                shelf.cursor_x = alloc_w;
                shelf.row_h = alloc_h;
                return Some((layer_idx as u32, PADDING, shelf.cursor_y + PADDING));
            }
        }

        if self.single_page_budget && !self.pages.is_empty() {
            self.overflowed = true;
            return None;
        }

        let layer = self.pages.len() as u32;
        self.pages.push(vec![0u8; PAGE_BYTES]);
        self.shelves.push(ShelfPage {
            cursor_x: alloc_w,
            cursor_y: 0,
            row_h: alloc_h,
        });
        Some((layer, PADDING, PADDING))
    }

    fn blit_white_alpha(
        &mut self,
        layer: u32,
        dst_x: u32,
        dst_y: u32,
        w: u32,
        h: u32,
        coverage: &[u8],
    ) {
        self.mark_dirty_rows(layer, dst_y.saturating_sub(PADDING), dst_y + h + PADDING);
        let page = &mut self.pages[layer as usize];
        let stride = (PAGE_SIZE as usize) * 4;
        for row in 0..h {
            let src_off = (row * w) as usize;
            let dst_off = ((dst_y + row) as usize) * stride + (dst_x as usize) * 4;
            for col in 0..w {
                let c = coverage[src_off + col as usize];
                let px = dst_off + (col as usize) * 4;
                page[px] = c;
                page[px + 1] = c;
                page[px + 2] = c;
                page[px + 3] = c;
            }
        }
    }

    fn blit_rgba(&mut self, layer: u32, dst_x: u32, dst_y: u32, w: u32, h: u32, src: &[u8]) {
        self.mark_dirty_rows(layer, dst_y.saturating_sub(PADDING), dst_y + h + PADDING);
        let page = &mut self.pages[layer as usize];
        let dst_stride = (PAGE_SIZE as usize) * 4;
        let row_bytes = (w as usize) * 4;
        for row in 0..h {
            let src_off = (row as usize) * row_bytes;
            let dst_off = ((dst_y + row) as usize) * dst_stride + (dst_x as usize) * 4;
            page[dst_off..dst_off + row_bytes].copy_from_slice(&src[src_off..src_off + row_bytes]);
        }
    }
}

#[inline]
fn rect_uv(x: u32, y: u32, w: u32, h: u32) -> [f32; 4] {
    let inv = 1.0 / PAGE_SIZE as f32;
    [
        x as f32 * inv,
        y as f32 * inv,
        (x + w) as f32 * inv,
        (y + h) as f32 * inv,
    ]
}

#[inline]
fn fit_within(src_w: u32, src_h: u32, max_side: u32) -> (u32, u32) {
    let scale = (max_side as f32 / src_w as f32).min(max_side as f32 / src_h as f32);
    let dst_w = ((src_w as f32 * scale).floor() as u32).clamp(1, max_side);
    let dst_h = ((src_h as f32 * scale).floor() as u32).clamp(1, max_side);
    (dst_w, dst_h)
}

fn rasterize_glyph_subpx(
    font: &ab_glyph::FontArc,
    gid: GlyphId,
    em_px: f32,
    subpx_x: f32,
) -> Option<(i32, i32, u32, u32, Vec<u8>)> {
    rasterize_glyph_with_scale_pos(font, gid, em_to_px_scale(font, em_px), subpx_x)
}

fn rasterize_glyph_with_scale(
    font: &ab_glyph::FontArc,
    gid: GlyphId,
    scale: PxScale,
) -> Option<(i32, i32, u32, u32, Vec<u8>)> {
    rasterize_glyph_with_scale_pos(font, gid, scale, 0.0)
}

fn rasterize_glyph_with_scale_pos(
    font: &ab_glyph::FontArc,
    gid: GlyphId,
    scale: PxScale,
    subpx_x: f32,
) -> Option<(i32, i32, u32, u32, Vec<u8>)> {
    let glyph = gid.with_scale_and_position(scale, point(subpx_x, 0.0));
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

    Some((
        bounds.min.x.floor() as i32,
        bounds.min.y.floor() as i32,
        w,
        h,
        coverage,
    ))
}

/// Area-average downsample a single-channel coverage buffer.
fn downsample_coverage(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_w * dst_h) as usize];
    let sx_ratio = src_w as f32 / dst_w as f32;
    let sy_ratio = src_h as f32 / dst_h as f32;

    for dy in 0..dst_h {
        let sy0 = dy as f32 * sy_ratio;
        let sy1 = (dy + 1) as f32 * sy_ratio;
        let iy0 = sy0.floor() as u32;
        let iy1 = (sy1.ceil() as u32).min(src_h);

        for dx in 0..dst_w {
            let sx0 = dx as f32 * sx_ratio;
            let sx1 = (dx + 1) as f32 * sx_ratio;
            let ix0 = sx0.floor() as u32;
            let ix1 = (sx1.ceil() as u32).min(src_w);

            let mut acc = 0.0f32;
            let mut wsum = 0.0f32;

            for sy in iy0..iy1 {
                let wy = (sy1.min((sy + 1) as f32) - sy0.max(sy as f32)).max(0.0);
                let row = (sy * src_w) as usize;
                for sx in ix0..ix1 {
                    let wx = (sx1.min((sx + 1) as f32) - sx0.max(sx as f32)).max(0.0);
                    let w = wx * wy;
                    acc += src[row + sx as usize] as f32 * w;
                    wsum += w;
                }
            }

            if wsum > 0.0 {
                dst[(dy * dst_w + dx) as usize] = (acc / wsum).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    dst
}

/// Area-average downsample a premultiplied RGBA8 buffer (linear, preserves premultiplication).
fn downsample_rgba_premul(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let sx_ratio = src_w as f32 / dst_w as f32;
    let sy_ratio = src_h as f32 / dst_h as f32;

    for dy in 0..dst_h {
        let sy0 = dy as f32 * sy_ratio;
        let sy1 = (dy + 1) as f32 * sy_ratio;
        let iy0 = sy0.floor() as u32;
        let iy1 = (sy1.ceil() as u32).min(src_h);

        for dx in 0..dst_w {
            let sx0 = dx as f32 * sx_ratio;
            let sx1 = (dx + 1) as f32 * sx_ratio;
            let ix0 = sx0.floor() as u32;
            let ix1 = (sx1.ceil() as u32).min(src_w);

            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;
            let mut wsum = 0.0f32;

            for sy in iy0..iy1 {
                let wy = (sy1.min((sy + 1) as f32) - sy0.max(sy as f32)).max(0.0);
                let row = (sy as usize) * (src_w as usize) * 4;
                for sx in ix0..ix1 {
                    let wx = (sx1.min((sx + 1) as f32) - sx0.max(sx as f32)).max(0.0);
                    let w = wx * wy;
                    let idx = row + (sx as usize) * 4;
                    acc_r += src[idx] as f32 * w;
                    acc_g += src[idx + 1] as f32 * w;
                    acc_b += src[idx + 2] as f32 * w;
                    acc_a += src[idx + 3] as f32 * w;
                    wsum += w;
                }
            }

            if wsum > 0.0 {
                let out = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
                let a = (acc_a / wsum).round().clamp(0.0, 255.0) as u8;
                dst[out] = ((acc_r / wsum).round().clamp(0.0, 255.0) as u8).min(a);
                dst[out + 1] = ((acc_g / wsum).round().clamp(0.0, 255.0) as u8).min(a);
                dst[out + 2] = ((acc_b / wsum).round().clamp(0.0, 255.0) as u8).min(a);
                dst[out + 3] = a;
            }
        }
    }

    dst
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{Color, Pixmap};

    fn make_formula(w: u32, h: u32, color: Option<Color>, logical_w: f32) -> Arc<CachedFormula> {
        let pixmap = if w > 0 && h > 0 {
            let mut p = Pixmap::new(w, h).expect("pixmap");
            if let Some(c) = color {
                p.fill(c);
            }
            Some(p)
        } else {
            None
        };
        Arc::new(CachedFormula {
            width_px: logical_w,
            height_px: h as f32 * 0.7,
            depth_px: h as f32 * 0.3,
            pad_px: 3.0,
            items: Vec::new(),
            pixmap,
            error: None,
        })
    }

    fn uv_to_px_rect(uv: [f32; 4]) -> (u32, u32, u32, u32) {
        let s = PAGE_SIZE as f32;
        let x0 = (uv[0] * s).round() as u32;
        let y0 = (uv[1] * s).round() as u32;
        let x1 = (uv[2] * s).round() as u32;
        let y1 = (uv[3] * s).round() as u32;
        (x0, y0, x1 - x0, y1 - y0)
    }

    fn assert_transparent_border(page: &[u8], x: u32, y: u32, w: u32, h: u32) {
        let stride = (PAGE_SIZE as usize) * 4;
        let check = |px: u32, py: u32| {
            let i = (py as usize) * stride + (px as usize) * 4;
            assert_eq!(
                &page[i..i + 4],
                &[0, 0, 0, 0],
                "expected transparent padding at ({px}, {py})"
            );
        };
        for px in (x - 1)..=(x + w) {
            check(px, y - 1);
            check(px, y + h);
        }
        for py in y..(y + h) {
            check(x - 1, py);
            check(x + w, py);
        }
    }

    #[test]
    fn new_starts_empty_and_allocates_on_demand() {
        let mut atlas = Atlas::new();
        assert!(atlas.pages.is_empty());

        let fonts = FontSet::load();
        let space = atlas.glyph(&fonts, ' ', TextFace::Regular, 18.0);
        assert_eq!(space.w, 0);
        assert_eq!(space.h, 0);
        assert!(space.advance > 0.0);
        assert!(atlas.pages.is_empty());

        let g = atlas.glyph(&fonts, 'A', TextFace::Regular, 18.0);
        assert!(g.w > 0 && g.h > 0);
        assert_eq!(atlas.pages.len(), 1);
        assert_eq!(atlas.pages[0].len(), PAGE_BYTES);
    }

    #[test]
    fn glyph_cache_hit_white_alpha_and_padding() {
        let mut atlas = Atlas::new();
        let fonts = FontSet::load();
        let g1 = atlas.glyph(&fonts, '墨', TextFace::Regular, 24.0);
        let g2 = atlas.glyph(&fonts, '墨', TextFace::Regular, 24.0);

        assert_eq!(g1.uv, g2.uv);
        assert_eq!(g1.layer, g2.layer);
        assert_eq!(g1.left, g2.left);
        assert_eq!(g1.top, g2.top);
        assert_eq!(g1.w, g2.w);
        assert_eq!(g1.h, g2.h);
        assert_eq!(g1.advance, g2.advance);
        assert!(g1.w > 0 && g1.h > 0);

        let (x, y, w, h) = uv_to_px_rect(g1.uv);
        let page = &atlas.pages[g1.layer as usize];
        assert_transparent_border(page, x, y, w, h);

        let stride = (PAGE_SIZE as usize) * 4;
        let mut saw_ink = false;
        for py in y..y + h {
            for px in x..x + w {
                let i = (py as usize) * stride + (px as usize) * 4;
                let [r, g, b, a] = [page[i], page[i + 1], page[i + 2], page[i + 3]];
                assert_eq!(r, a);
                assert_eq!(g, a);
                assert_eq!(b, a);
                if a > 0 {
                    saw_ink = true;
                }
            }
        }
        assert!(saw_ink);
    }

    #[test]
    fn formula_normal_cache_and_empty() {
        let mut atlas = Atlas::new();
        let empty = make_formula(0, 0, None, 10.0);
        let es = atlas.formula(&empty);
        assert_eq!(es.w, 0);
        assert_eq!(es.h, 0);
        assert_eq!(es.advance, 10.0);
        assert!(atlas.pages.is_empty());

        let transparent = make_formula(32, 16, None, 26.0);
        let ts = atlas.formula(&transparent);
        assert_eq!(ts.w, 0);
        assert_eq!(ts.h, 0);
        assert!(atlas.pages.is_empty());

        let f = make_formula(40, 20, Some(Color::from_rgba8(200, 60, 40, 255)), 34.0);
        let s1 = atlas.formula(&f);
        let s2 = atlas.formula(&f);
        assert_eq!(s1.uv, s2.uv);
        assert_eq!(s1.layer, s2.layer);
        assert_eq!(s1.left, 0);
        assert_eq!(s1.top, 0);
        assert_eq!(s1.w, 40);
        assert_eq!(s1.h, 20);
        assert_eq!(s1.advance, 34.0);

        let (x, y, w, h) = uv_to_px_rect(s1.uv);
        let page = &atlas.pages[s1.layer as usize];
        assert_transparent_border(page, x, y, w, h);

        let i = (y as usize) * (PAGE_SIZE as usize) * 4 + (x as usize) * 4;
        assert_eq!(&page[i..i + 4], &[200, 60, 40, 255]);
    }

    #[test]
    fn ultrawide_formula_downsamples_into_single_page() {
        let mut atlas = Atlas::new();
        let f = make_formula(3000, 120, Some(Color::from_rgba8(40, 90, 150, 200)), 2994.0);
        let s = atlas.formula(&f);

        assert_eq!(atlas.pages.len(), 1);
        assert_eq!(s.layer, 0);
        assert_eq!(s.left, 0);
        assert_eq!(s.top, 0);
        assert_eq!(s.w, 3000);
        assert_eq!(s.h, 120);
        assert_eq!(s.advance, 2994.0);
        assert!(s.uv[0] > 0.0 && s.uv[1] > 0.0 && s.uv[2] < 1.0 && s.uv[3] < 1.0);

        let (x, y, w, h) = uv_to_px_rect(s.uv);
        assert!(w <= MAX_SPRITE_SIZE && h <= MAX_SPRITE_SIZE);
        let page = &atlas.pages[0];
        assert_transparent_border(page, x, y, w, h);

        let i = (y as usize) * (PAGE_SIZE as usize) * 4 + (x as usize) * 4;
        let [r, g, b, a] = [page[i], page[i + 1], page[i + 2], page[i + 3]];
        assert!(a > 0 && r <= a && g <= a && b <= a);
    }

    #[test]
    fn page_overflow_opens_new_page() {
        let mut atlas = Atlas::new();
        let f1 = make_formula(1800, 1500, Some(Color::from_rgba8(10, 20, 30, 255)), 1794.0);
        let f2 = make_formula(1800, 1500, Some(Color::from_rgba8(40, 50, 60, 255)), 1794.0);

        let s1 = atlas.formula(&f1);
        let s2 = atlas.formula(&f2);

        assert_eq!(s1.layer, 0);
        assert_eq!(s2.layer, 1);
        assert_eq!(atlas.pages.len(), 2);
    }
}

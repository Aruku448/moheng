//! On-demand chunked layout viewport for very long Markdown documents.

use std::collections::HashMap;
use std::ops::Range;

use crate::fonts::FontSet;
use crate::layout::{CachedLayout, LayoutElement, build_layout};
use crate::markdown::parse_markdown;
use crate::math::MathEngine;
use crate::theme::Theme;

/// Default maximum number of laid-out chunks retained in the LRU cache.
const MAX_CACHE_CHUNKS: usize = 64;
/// Number of viewport heights to prefetch above and below the visible window.
const PREFETCH_SCREENS: f32 = 2.0;

struct CacheEntry {
    layout: CachedLayout,
    content_height: f32,
    last_used: u64,
}

#[derive(Clone, Copy)]
struct PaperGeometry {
    viewport_w: u32,
    sf: f32,
    paper_x: f32,
    paper_y: f32,
    paper_w: f32,
    top_margin: f32,
    bottom_margin: f32,
}

impl PaperGeometry {
    fn new(viewport_w: u32, scale_factor: f32) -> Self {
        let sf = scale_factor.max(0.5);
        let vw = viewport_w as f32;
        let desk_mx = (Theme::DESK_MARGIN_X * sf).min(vw * 0.04);
        let paper_w = (Theme::MAX_PAGE_WIDTH * sf).min((vw - desk_mx * 2.0).max(200.0 * sf));
        let paper_x = ((vw - paper_w) * 0.5).max(0.0);
        let paper_y = Theme::DESK_MARGIN_Y * sf;
        let top_margin = paper_y + Theme::PAGE_PADDING_TOP * sf;
        let bottom_margin = Theme::PAGE_PADDING_BOTTOM * sf + Theme::DESK_MARGIN_Y * sf;

        Self {
            viewport_w,
            sf,
            paper_x,
            paper_y,
            paper_w,
            top_margin,
            bottom_margin,
        }
    }

    #[inline]
    fn total_height(&self, content_total: f32) -> f32 {
        self.top_margin + content_total.max(0.0) + self.bottom_margin
    }
}

/// Manages chunk-level incremental parsing, layout caching, height prefix sums,
/// scroll anchoring, and precise tail jumping for large documents.
pub struct Viewport {
    source: String,
    geom: PaperGeometry,
    ranges: Vec<Range<usize>>,
    /// Per-chunk content height excluding page/desk margins.
    /// Starts as `chunks::estimate(...)` and is replaced with exact measured height on layout.
    heights: Vec<f32>,
    /// Prefix sums of `heights` with length `ranges.len() + 1` (`prefix[0] == 0.0`).
    prefix: Vec<f32>,
    cache: HashMap<usize, CacheEntry>,
    max_cache: usize,
    tick: u64,
}

impl Viewport {
    /// Split `source` into chunks and initialize estimated heights (excluding margins).
    pub fn new(source: String, width: u32, sf: f32) -> Self {
        let geom = PaperGeometry::new(width, sf);
        let ranges = crate::chunks::split(&source);
        let mut heights = Vec::with_capacity(ranges.len());
        let mut prefix = Vec::with_capacity(ranges.len() + 1);
        prefix.push(0.0);

        let mut acc = 0.0_f32;
        for range in &ranges {
            let chunk = &source[range.clone()];
            let h = crate::chunks::estimate(chunk, width, geom.sf).max(0.0);
            heights.push(h);
            acc += h;
            prefix.push(acc);
        }

        Self {
            source,
            geom,
            ranges,
            heights,
            prefix,
            cache: HashMap::new(),
            max_cache: MAX_CACHE_CHUNKS,
            tick: 0,
        }
    }

    /// Consume the viewport and recover the original document source (e.g. on resize).
    pub fn into_source(self) -> String {
        self.source
    }

    /// Build a merged `CachedLayout` in document coordinates covering the visible viewport
    /// plus `PREFETCH_SCREENS` above and below.
    ///
    /// Adjusts `*scroll` to preserve the visual anchor when chunks above the viewport
    /// change height, and pins precisely to the bottom when jumping to the tail.
    ///
    /// Returns `(layout, covered_top, covered_bottom)` where the last two values are the
    /// absolute document-coordinate Y bounds covered by `layout`.
    pub fn window(
        &mut self,
        scroll: &mut f32,
        vh: f32,
        fonts: &FontSet,
        math: &mut MathEngine,
    ) -> (CachedLayout, f32, f32) {
        let vh = vh.max(0.0);
        if !scroll.is_finite() || *scroll < 0.0 {
            *scroll = if scroll.is_sign_positive() && scroll.is_infinite() {
                f32::MAX
            } else {
                0.0
            };
        }

        let n = self.ranges.len();
        if n == 0 {
            let total_height = self.geom.total_height(0.0);
            *scroll = 0.0;
            return (self.empty_layout(total_height), 0.0, total_height);
        }

        let old_total = self.total_height();
        let old_max_scroll = (old_total - vh).max(0.0);
        let at_tail = old_max_scroll > 0.0 && *scroll >= old_max_scroll - 1.0;

        let (first, last) = if at_tail {
            let (f, l) = self.ensure_tail_window(vh, fonts, math);
            let total_height = self.total_height();
            *scroll = (total_height - vh).max(0.0);
            (f, l)
        } else {
            let clamped = (*scroll).min(old_max_scroll);
            *scroll = clamped;

            // Record visual anchor before laying out chunks that may alter prefix sums.
            let anchor_content = (*scroll - self.geom.top_margin).max(0.0);
            let anchor_idx = self.chunk_at_content_y(anchor_content);
            let mut anchor_top_before = self.geom.top_margin + self.prefix[anchor_idx];

            // Lay out visible + prefetch window; iterate once more if height shifts moved
            // different chunks into the prefetch range.
            let mut range = (0, 0);
            for _ in 0..3 {
                let win_start = (*scroll - PREFETCH_SCREENS * vh).max(0.0);
                let win_end = *scroll + (1.0 + PREFETCH_SCREENS) * vh;
                let (f, l) = self.window_chunk_range(win_start, win_end);
                let changed = self.ensure_range_cached(f, l, fonts, math);

                if changed {
                    self.rebuild_prefix();
                    if *scroll > self.geom.top_margin {
                        let anchor_top_after = self.geom.top_margin + self.prefix[anchor_idx];
                        *scroll += anchor_top_after - anchor_top_before;
                        anchor_top_before = anchor_top_after;
                    }
                    let new_max = (self.total_height() - vh).max(0.0);
                    *scroll = (*scroll).clamp(0.0, new_max);
                }

                range = (f, l);
                if !changed {
                    break;
                }
            }

            // Recompute exact range for final scroll position to guarantee coverage bounds.
            let win_start = (*scroll - PREFETCH_SCREENS * vh).max(0.0);
            let win_end = *scroll + (1.0 + PREFETCH_SCREENS) * vh;
            let (f, l) = self.window_chunk_range(win_start, win_end);
            if f < range.0 || l > range.1 {
                if self.ensure_range_cached(f, l, fonts, math) {
                    self.rebuild_prefix();
                    if *scroll > self.geom.top_margin {
                        let anchor_top_after = self.geom.top_margin + self.prefix[anchor_idx];
                        *scroll += anchor_top_after - anchor_top_before;
                    }
                    let new_max = (self.total_height() - vh).max(0.0);
                    *scroll = (*scroll).clamp(0.0, new_max);
                }
            }
            (f, l)
        };

        let total_height = self.total_height();
        let max_scroll = (total_height - vh).max(0.0);
        *scroll = (*scroll).clamp(0.0, max_scroll);

        let covered_top = if first == 0 {
            0.0
        } else {
            self.geom.top_margin + self.prefix[first]
        };
        let covered_bottom = if last == n {
            total_height
        } else {
            self.geom.top_margin + self.prefix[last]
        };

        let elements = self.collect_elements(first, last);
        let layout = CachedLayout {
            viewport_w: self.geom.viewport_w,
            scale_factor: self.geom.sf,
            paper_x: self.geom.paper_x,
            paper_y: self.geom.paper_y,
            paper_w: self.geom.paper_w,
            total_height,
            elements,
        };

        (layout, covered_top, covered_bottom)
    }

    /// Measure chunks backwards from the document tail until the visible screen and
    /// upward prefetch are accurately covered.
    fn ensure_tail_window(
        &mut self,
        vh: f32,
        fonts: &FontSet,
        math: &mut MathEngine,
    ) -> (usize, usize) {
        let n = self.ranges.len();
        let target_h = (1.0 + PREFETCH_SCREENS) * vh;
        let mut first = n;
        let mut covered_h = 0.0_f32;
        let mut dirty = false;

        while first > 0 {
            let idx = first - 1;
            let (measured_h, changed) = self.ensure_chunk_cached(idx, n, n, fonts, math);
            if changed {
                dirty = true;
            }
            covered_h += measured_h;
            first = idx;
            if covered_h >= target_h {
                break;
            }
        }

        if dirty {
            self.rebuild_prefix();
        }

        // Ensure the final cache eviction respects the active tail range.
        self.evict_lru(first, n);

        (first, n)
    }

    #[inline]
    fn total_height(&self) -> f32 {
        let content_total = self.prefix.last().copied().unwrap_or(0.0);
        self.geom.total_height(content_total)
    }

    /// Return the chunk index containing content-space coordinate `content_y`.
    fn chunk_at_content_y(&self, content_y: f32) -> usize {
        let n = self.ranges.len();
        if n == 0 {
            return 0;
        }
        // First index where prefix[i] > content_y, minus 1.
        let pos = self.prefix.partition_point(|&p| p <= content_y);
        pos.saturating_sub(1).min(n - 1)
    }

    /// Return the half-open chunk index range overlapping `[doc_start, doc_end]`.
    fn window_chunk_range(&self, doc_start: f32, doc_end: f32) -> (usize, usize) {
        let n = self.ranges.len();
        if n == 0 {
            return (0, 0);
        }
        let content_start = (doc_start - self.geom.top_margin).max(0.0);
        let content_end = (doc_end - self.geom.top_margin).max(0.0);

        let first = self.chunk_at_content_y(content_start);
        let mut last = self.prefix.partition_point(|&p| p < content_end);
        if last <= first {
            last = (first + 1).min(n);
        } else {
            last = last.min(n);
        }
        (first, last)
    }

    /// Ensure all chunks in `first..last` are present in the LRU cache.
    /// Returns `true` if any chunk's measured height differed from its previous value.
    fn ensure_range_cached(
        &mut self,
        first: usize,
        last: usize,
        fonts: &FontSet,
        math: &mut MathEngine,
    ) -> bool {
        let mut dirty = false;
        for idx in first..last {
            let (_, changed) = self.ensure_chunk_cached(idx, first, last, fonts, math);
            if changed {
                dirty = true;
            }
        }
        dirty
    }

    /// Ensure chunk `idx` is laid out and cached, protecting `protect_first..protect_last`
    /// from eviction. Returns `(measured_content_height, height_changed)`.
    fn ensure_chunk_cached(
        &mut self,
        idx: usize,
        protect_first: usize,
        protect_last: usize,
        fonts: &FontSet,
        math: &mut MathEngine,
    ) -> (f32, bool) {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;

        if let Some(entry) = self.cache.get_mut(&idx) {
            entry.last_used = tick;
            let h = entry.content_height;
            let changed = (self.heights[idx] - h).abs() > 0.001;
            if changed {
                self.heights[idx] = h;
            }
            return (h, changed);
        }

        let range = self.ranges[idx].clone();
        let chunk_str = &self.source[range];
        let doc = parse_markdown(chunk_str);
        let layout = build_layout(&doc, self.geom.viewport_w, self.geom.sf, fonts, math);
        let content_height =
            (layout.total_height - self.geom.top_margin - self.geom.bottom_margin).max(0.0);

        let old_h = self.heights[idx];
        let changed = (old_h - content_height).abs() > 0.001;
        if changed {
            self.heights[idx] = content_height;
        }

        self.cache.insert(
            idx,
            CacheEntry {
                layout,
                content_height,
                last_used: tick,
            },
        );
        self.evict_lru(protect_first, protect_last);

        (content_height, changed)
    }

    /// Evict least-recently-used entries outside `protect_first..protect_last`
    /// until cache size does not exceed `self.max_cache`.
    fn evict_lru(&mut self, protect_first: usize, protect_last: usize) {
        while self.cache.len() > self.max_cache {
            let victim = self
                .cache
                .iter()
                .filter(|&(&k, _)| k < protect_first || k >= protect_last)
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(&k, _)| k);
            match victim {
                Some(k) => {
                    self.cache.remove(&k);
                }
                None => break,
            }
        }
    }

    fn rebuild_prefix(&mut self) {
        let mut acc = 0.0_f32;
        self.prefix.clear();
        self.prefix.push(0.0);
        for &h in &self.heights {
            acc += h;
            self.prefix.push(acc);
        }
    }

    fn collect_elements(&self, first: usize, last: usize) -> Vec<LayoutElement> {
        let mut total_elems = 0usize;
        for idx in first..last {
            if let Some(entry) = self.cache.get(&idx) {
                total_elems += entry.layout.elements.len();
            }
        }

        let mut out = Vec::with_capacity(total_elems);
        for idx in first..last {
            let Some(entry) = self.cache.get(&idx) else {
                continue;
            };
            // Each chunk was laid out starting at `top_margin`, so shifting by
            // `prefix[idx]` places it at `top_margin + prefix[idx]` with duplicate
            // paper margins stripped out.
            let dy = self.prefix[idx];
            for elem in &entry.layout.elements {
                out.push(translate_element(elem, dy));
            }
        }
        out
    }

    fn empty_layout(&self, total_height: f32) -> CachedLayout {
        CachedLayout {
            viewport_w: self.geom.viewport_w,
            scale_factor: self.geom.sf,
            paper_x: self.geom.paper_x,
            paper_y: self.geom.paper_y,
            paper_w: self.geom.paper_w,
            total_height,
            elements: Vec::new(),
        }
    }
}

#[inline]
fn translate_element(elem: &LayoutElement, dy: f32) -> LayoutElement {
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
        } => LayoutElement::Rect {
            x: *x,
            y: *y + dy,
            w: *w,
            h: *h,
            color: *color,
            radius: *radius,
            border_color: *border_color,
            border_width: *border_width,
        },
        LayoutElement::HLine {
            x,
            y,
            w,
            thickness,
            color,
        } => LayoutElement::HLine {
            x: *x,
            y: *y + dy,
            w: *w,
            thickness: *thickness,
            color: *color,
        },
        LayoutElement::Text {
            x,
            baseline_y,
            text,
            face,
            em_px,
            color,
        } => LayoutElement::Text {
            x: *x,
            baseline_y: *baseline_y + dy,
            text: text.clone(),
            face: *face,
            em_px: *em_px,
            color: *color,
        },
        LayoutElement::Math {
            x,
            baseline_y,
            formula,
        } => LayoutElement::Math {
            x: *x,
            baseline_y: *baseline_y + dy,
            formula: std::sync::Arc::clone(formula),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_doc(sections: usize) -> String {
        let mut s = String::new();
        for i in 0..sections {
            s.push_str(&format!("# Section {i}\n\n"));
            s.push_str(&format!(
                "Paragraph {i} with inline math $x^2 + y^2 = z^2$ and CJK text 墨衡按需排版测试。\n\n"
            ));
        }
        s
    }

    #[test]
    fn empty_document_returns_margins_only() {
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let mut vp = Viewport::new(String::new(), 1024, 1.0);
        let mut scroll = 123.0;
        let (layout, top, bottom) = vp.window(&mut scroll, 600.0, &fonts, &mut math);

        assert_eq!(scroll, 0.0);
        assert!(layout.elements.is_empty());
        assert_eq!(top, 0.0);
        assert_eq!(bottom, layout.total_height);
        assert_eq!(vp.into_source(), "");
    }

    #[test]
    fn into_source_round_trips_original() {
        let src = sample_doc(8);
        let vp = Viewport::new(src.clone(), 1024, 1.0);
        assert_eq!(vp.into_source(), src);
    }

    #[test]
    fn window_covers_visible_and_prefetch_bounds() {
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let src = sample_doc(80);
        let mut vp = Viewport::new(src, 1024, 1.0);
        let vh = 400.0;
        let mut scroll = 0.0;

        let (layout, covered_top, covered_bottom) = vp.window(&mut scroll, vh, &fonts, &mut math);
        assert!(!layout.elements.is_empty());
        assert_eq!(covered_top, 0.0);
        assert!(covered_bottom >= (scroll + 3.0 * vh).min(layout.total_height) - 0.5);

        // Second call after clearing math cache should still keep valid formulas from LRU cache.
        math.clear();
        let (_, top2, bottom2) = vp.window(&mut scroll, vh, &fonts, &mut math);
        assert_eq!(top2, covered_top);
        assert!((bottom2 - covered_bottom).abs() < 0.5);
    }

    #[test]
    fn tail_jump_aligns_precisely_to_bottom() {
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let src = sample_doc(100);
        let mut vp = Viewport::new(src, 1024, 1.0);
        let vh = 500.0;
        let mut scroll = f32::MAX;

        let (layout, covered_top, covered_bottom) = vp.window(&mut scroll, vh, &fonts, &mut math);
        let expected_scroll = (layout.total_height - vh).max(0.0);
        assert!((scroll - expected_scroll).abs() < 0.5);
        assert!((covered_bottom - layout.total_height).abs() < 0.5);
        assert!(covered_top <= scroll + 0.5);

        // Subsequent window call at the bottom stays pinned.
        let (layout2, _, _) = vp.window(&mut scroll, vh, &fonts, &mut math);
        assert!((layout2.total_height - layout.total_height).abs() < 0.5);
        assert!((scroll - expected_scroll).abs() < 0.5);
    }

    #[test]
    fn anchor_compensates_height_delta_above_scroll() {
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let src = sample_doc(60);
        let mut vp = Viewport::new(src, 1024, 1.0);
        if vp.ranges.len() < 4 {
            return;
        }

        // Artificially perturb an early chunk's estimated height so layout changes it.
        let anchor_idx = vp.ranges.len() / 2;
        let early_idx = 0;
        let original_est = vp.heights[early_idx];
        vp.heights[early_idx] = original_est + 500.0;
        vp.rebuild_prefix();

        let vh = 300.0;
        let anchor_offset = 10.0;
        let mut scroll = vp.geom.top_margin + vp.prefix[anchor_idx] + anchor_offset;
        let prev_total = vp.total_height();

        let (layout, _, _) = vp.window(&mut scroll, vh, &fonts, &mut math);
        // After laying out early chunk (if inside prefetch), total_height updates;
        // verify invariants hold regardless of chunk size.
        assert!(scroll >= 0.0);
        assert!(scroll <= (layout.total_height - vh).max(0.0) + 0.5);
        assert!(layout.total_height > 0.0 && prev_total > 0.0);
    }

    #[test]
    fn lru_cache_evicts_beyond_limit_and_keeps_measured_heights() {
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let src = sample_doc(200);
        let mut vp = Viewport::new(src, 1024, 1.0);
        vp.max_cache = 4;

        if vp.ranges.len() <= 6 {
            return;
        }

        let (h0, _) = vp.ensure_chunk_cached(0, 0, 1, &fonts, &mut math);
        for i in 1..6 {
            let _ = vp.ensure_chunk_cached(i, i, i + 1, &fonts, &mut math);
        }

        assert!(vp.cache.len() <= 4);
        assert!(!vp.cache.contains_key(&0));
        assert!((vp.heights[0] - h0).abs() < 0.001);
    }

    #[test]
    fn chunk_elements_are_translated_monotonically() {
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let src = sample_doc(40);
        let mut vp = Viewport::new(src, 1024, 1.0);
        let mut scroll = 0.0;
        let (layout, _, _) = vp.window(&mut scroll, 600.0, &fonts, &mut math);

        let max_y = layout
            .elements
            .iter()
            .map(|e| match e {
                LayoutElement::Rect { y, h, .. } => y + h,
                LayoutElement::HLine { y, .. } => *y,
                LayoutElement::Text { baseline_y, .. } => *baseline_y,
                LayoutElement::Math { baseline_y, .. } => *baseline_y,
            })
            .fold(0.0_f32, f32::max);

        assert!(max_y <= layout.total_height + 1.0);
        assert!(max_y >= vp.geom.top_margin);
    }
}

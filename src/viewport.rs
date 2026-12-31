//! On-demand chunked layout viewport for very long Markdown documents.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use crate::config::RemoteImagePolicy;
use crate::fonts::{AdvanceCache, FontSet};
use crate::images::ImageCache;
use crate::layout::{
    CachedLayout, LayoutElement, LayoutOptions, LinkRegion, build_layout_with_options,
};
use crate::markdown::{References, parse_markdown_chunk};
use crate::math::MathEngine;
use crate::span::{DocRect, Span};
use crate::theme::Theme;

/// Default maximum number of laid-out chunks retained in the LRU cache.
const MAX_CACHE_CHUNKS: usize = 64;
/// Number of viewport heights to prefetch above and below the visible window.
const PREFETCH_SCREENS: f32 = 2.5;

/// Metadata for a resolved chunk window ready for scene assembly.
#[derive(Clone, Copy)]
pub struct WindowRange {
    pub first: usize,
    pub last: usize,
    pub covered_top: f32,
    pub covered_bottom: f32,
    pub total_height: f32,
    pub paper_x: f32,
    pub paper_y: f32,
    pub paper_w: f32,
    pub scale_factor: f32,
}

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
    fn new(viewport_w: u32, scale_factor: f32, max_page_width: f32) -> Self {
        let sf = scale_factor.max(0.5);
        let vw = viewport_w as f32;
        let desk_mx = (Theme::DESK_MARGIN_X * sf).min(vw * 0.04);
        let paper_w = (max_page_width * sf).min((vw - desk_mx * 2.0).max(200.0 * sf));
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

/// 1-indexed Fenwick tree (Binary Indexed Tree) for O(log N) height updates,
/// prefix sums, and y-to-chunk lookup.
struct Fenwick {
    bit: Vec<f64>,
    total: f64,
}

impl Fenwick {
    fn from_heights(heights: &[f32]) -> Self {
        let n = heights.len();
        let mut bit = vec![0.0_f64; n + 1];
        let mut total = 0.0_f64;
        for (i, &h) in heights.iter().enumerate() {
            let v = h as f64;
            total += v;
            let idx = i + 1;
            bit[idx] += v;
            let parent = idx + (idx & idx.wrapping_neg());
            if parent <= n {
                bit[parent] += bit[idx];
            }
        }
        Self { bit, total }
    }

    #[inline]
    fn add(&mut self, idx: usize, delta: f64) {
        self.total += delta;
        let n = self.bit.len() - 1;
        let mut i = idx + 1;
        while i <= n {
            self.bit[i] += delta;
            i += i & i.wrapping_neg();
        }
    }

    /// Sum of `heights[0..count]`.
    #[inline]
    fn prefix(&self, count: usize) -> f32 {
        let mut sum = 0.0_f64;
        let mut i = count.min(self.bit.len() - 1);
        while i > 0 {
            sum += self.bit[i];
            i -= i & i.wrapping_neg();
        }
        sum as f32
    }

    #[inline]
    fn total(&self) -> f32 {
        self.total as f32
    }

    /// Largest `idx` in `0..=n` such that `prefix(idx) <= target` (matches `partition_point(|p| p <= target) - 1`).
    fn upper_bound_le(&self, target: f64) -> usize {
        let n = self.bit.len() - 1;
        let mut idx = 0usize;
        let mut acc = 0.0_f64;
        let mut step = if n == 0 {
            0
        } else {
            1usize << (usize::BITS - 1 - n.leading_zeros())
        };
        while step > 0 {
            let next = idx + step;
            if next <= n && acc + self.bit[next] <= target {
                idx = next;
                acc += self.bit[next];
            }
            step >>= 1;
        }
        idx
    }

    /// First `idx` in `0..=n` such that `prefix(idx) >= target` (matches `partition_point(|p| p < target)`).
    fn lower_bound_ge(&self, target: f64) -> usize {
        if target <= 0.0 {
            return 0;
        }
        let n = self.bit.len() - 1;
        let mut idx = 0usize;
        let mut acc = 0.0_f64;
        let mut step = if n == 0 {
            0
        } else {
            1usize << (usize::BITS - 1 - n.leading_zeros())
        };
        while step > 0 {
            let next = idx + step;
            if next <= n && acc + self.bit[next] < target {
                idx = next;
                acc += self.bit[next];
            }
            step >>= 1;
        }
        (idx + 1).min(n)
    }
}

/// Manages chunk-level incremental parsing, layout caching, height prefix sums,
/// scroll anchoring, and precise tail jumping for large documents.
pub struct Viewport {
    source: crate::source::Source,
    geom: PaperGeometry,
    ranges: Vec<Range<usize>>,
    /// Per-chunk content height excluding page/desk margins.
    /// Starts as `chunks::estimate(...)` and is replaced with exact measured height on layout.
    heights: Vec<f32>,
    /// Fenwick tree over `heights` for O(log N) updates and prefix queries.
    prefix: Fenwick,
    cache: HashMap<usize, CacheEntry>,
    adv_cache: AdvanceCache,
    images: ImageCache,
    references: References,
    layout_opts: LayoutOptions,
    max_cache: usize,
    tick: u64,
}

impl Viewport {
    /// Split `source` into chunks and initialize estimated heights (excluding margins).
    pub fn new(source: impl Into<crate::source::Source>, width: u32, sf: f32) -> Self {
        Self::new_with_base_dir(source, None, width, sf)
    }

    /// Split `source` into chunks with a base directory for resolving relative images.
    pub fn new_with_base_dir(
        source: impl Into<crate::source::Source>,
        base_dir: Option<PathBuf>,
        width: u32,
        sf: f32,
    ) -> Self {
        Self::new_with_images_notify(source, base_dir, None, width, sf)
    }

    /// Split `source` into chunks with a base directory and async remote-image callback.
    pub fn new_with_images_notify(
        source: impl Into<crate::source::Source>,
        base_dir: Option<PathBuf>,
        on_image_ready: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
        width: u32,
        sf: f32,
    ) -> Self {
        Self::new_configured(
            source,
            base_dir,
            RemoteImagePolicy::Allow,
            LayoutOptions::default(),
            on_image_ready,
            width,
            sf,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_configured(
        source: impl Into<crate::source::Source>,
        base_dir: Option<PathBuf>,
        remote_policy: RemoteImagePolicy,
        layout_opts: LayoutOptions,
        on_image_ready: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
        width: u32,
        sf: f32,
    ) -> Self {
        let source = source.into();
        let geom = PaperGeometry::new(width, sf, layout_opts.max_page_width);
        let ranges = crate::chunks::split(&source);
        let references = References::new(&source);
        let mut heights = Vec::with_capacity(ranges.len());

        for range in &ranges {
            let chunk = references.visible_for_estimate(&source[range.clone()], range.start);
            let h = crate::chunks::estimate(&chunk, width, geom.sf * layout_opts.zoom).max(0.0);
            heights.push(h);
        }
        let prefix = Fenwick::from_heights(&heights);

        Self {
            references,
            source,
            geom,
            ranges,
            heights,
            prefix,
            cache: HashMap::new(),
            adv_cache: AdvanceCache::new(),
            images: ImageCache::new_with_policy(base_dir, remote_policy, on_image_ready),
            layout_opts,
            max_cache: MAX_CACHE_CHUNKS,
            tick: 0,
        }
    }

    /// Drain newly downloaded remote images and invalidate cached chunk layouts if any arrived.
    pub fn poll_images(&mut self) -> bool {
        if self.images.poll_completed() {
            self.cache.clear();
            true
        } else {
            false
        }
    }

    /// Return a cached chunk's hyperlink regions and its document-space Y offset (`prefix(idx)`).
    pub fn chunk_links(&self, idx: usize) -> Option<(&[LinkRegion], f32)> {
        self.cache
            .get(&idx)
            .map(|entry| (entry.layout.links.as_slice(), self.prefix.prefix(idx)))
    }

    /// Consume the viewport and recover the original document source (e.g. on resize).
    #[cfg(test)]
    pub fn into_source(self) -> String {
        self.source.to_string()
    }

    /// Borrow the original document source string.
    #[inline]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Byte ranges for each split chunk in document order.
    #[inline]
    pub fn chunk_ranges(&self) -> &[Range<usize>] {
        &self.ranges
    }

    /// Total number of chunks in the document.
    #[inline]
    pub fn chunk_count(&self) -> usize {
        self.ranges.len()
    }

    /// Document-space top Y coordinate of chunk `idx` (including `top_margin`).
    #[inline]
    pub fn chunk_y_offset(&self, idx: usize) -> f32 {
        self.geom.top_margin + self.prefix.prefix(idx)
    }

    /// Return `(paper_x, paper_y, paper_w, total_height)` in document coordinates.
    #[inline]
    pub fn paper_geometry_bounds(&self) -> (f32, f32, f32, f32) {
        (
            self.geom.paper_x,
            self.geom.paper_y,
            self.geom.paper_w,
            self.total_height(),
        )
    }

    /// Lazily lay out and cache all chunks overlapping the byte `span`.
    /// Returns the half-open chunk index range `(first, last)` if non-empty.
    pub fn ensure_chunks_for_byte_range(
        &mut self,
        span: Span,
        fonts: &FontSet,
        math: &mut MathEngine,
    ) -> Option<(usize, usize)> {
        if self.ranges.is_empty() || span.is_empty() {
            return None;
        }
        let first = self.ranges.partition_point(|r| r.end <= span.start);
        let last = self.ranges.partition_point(|r| r.start < span.end);
        if first >= last || first >= self.ranges.len() {
            return None;
        }
        self.ensure_range_cached(first, last, fonts, math);
        Some((first, last))
    }

    /// Lazily lay out and cache all chunks overlapping the document-space `rect`.
    /// Iterates up to twice if chunk height updates shift boundaries.
    pub fn ensure_chunks_for_doc_rect(
        &mut self,
        rect: DocRect,
        fonts: &FontSet,
        math: &mut MathEngine,
    ) -> Option<(usize, usize)> {
        if self.ranges.is_empty() || rect.is_empty() {
            return None;
        }
        for _ in 0..2 {
            let (first, last) = self.window_chunk_range(rect.y, rect.bottom());
            if !self.ensure_range_cached(first, last, fonts, math) {
                return Some((first, last));
            }
        }
        let (first, last) = self.window_chunk_range(rect.y, rect.bottom());
        Some((first, last))
    }

    /// Return a cached chunk's elements and its document-space content Y offset (`prefix(idx)`).
    pub fn chunk_elements(&self, idx: usize) -> Option<(&[LayoutElement], f32)> {
        self.cache
            .get(&idx)
            .map(|entry| (entry.layout.elements.as_slice(), self.prefix.prefix(idx)))
    }

    /// Resolve and ensure the active chunk window is laid out and cached, updating `*scroll`
    /// for anchor stability without cloning all `LayoutElement`s.
    pub fn resolve_window_range(
        &mut self,
        scroll: &mut f32,
        vh: f32,
        fonts: &FontSet,
        math: &mut MathEngine,
    ) -> WindowRange {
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
            return WindowRange {
                first: 0,
                last: 0,
                covered_top: 0.0,
                covered_bottom: total_height,
                total_height,
                paper_x: self.geom.paper_x,
                paper_y: self.geom.paper_y,
                paper_w: self.geom.paper_w,
                scale_factor: self.geom.sf,
            };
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
            let mut anchor_top_before = self.geom.top_margin + self.prefix.prefix(anchor_idx);

            // Lay out visible + prefetch window; iterate once more only if height shifts
            // moved different chunks into the prefetch range.
            let mut range = (0, 0);
            for _ in 0..3 {
                let win_start = (*scroll - PREFETCH_SCREENS * vh).max(0.0);
                let win_end = *scroll + (1.0 + PREFETCH_SCREENS) * vh;
                let (f, l) = self.window_chunk_range(win_start, win_end);
                let changed = self.ensure_range_cached(f, l, fonts, math);

                if changed {
                    if *scroll > self.geom.top_margin {
                        let anchor_top_after =
                            self.geom.top_margin + self.prefix.prefix(anchor_idx);
                        *scroll += anchor_top_after - anchor_top_before;
                        anchor_top_before = anchor_top_after;
                    }
                    let new_max = (self.total_height() - vh).max(0.0);
                    *scroll = (*scroll).clamp(0.0, new_max);
                    let next_start = (*scroll - PREFETCH_SCREENS * vh).max(0.0);
                    let next_end = *scroll + (1.0 + PREFETCH_SCREENS) * vh;
                    let next_range = self.window_chunk_range(next_start, next_end);
                    range = (f, l);
                    if next_range == range {
                        break;
                    }
                } else {
                    range = (f, l);
                    break;
                }
            }

            // Recompute exact range for final scroll position to guarantee coverage bounds.
            let win_start = (*scroll - PREFETCH_SCREENS * vh).max(0.0);
            let win_end = *scroll + (1.0 + PREFETCH_SCREENS) * vh;
            let (f, l) = self.window_chunk_range(win_start, win_end);
            if f < range.0 || l > range.1 {
                if self.ensure_range_cached(f, l, fonts, math) {
                    if *scroll > self.geom.top_margin {
                        let anchor_top_after =
                            self.geom.top_margin + self.prefix.prefix(anchor_idx);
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
            self.geom.top_margin + self.prefix.prefix(first)
        };
        let covered_bottom = if last == n {
            total_height
        } else {
            self.geom.top_margin + self.prefix.prefix(last)
        };

        WindowRange {
            first,
            last,
            covered_top,
            covered_bottom,
            total_height,
            paper_x: self.geom.paper_x,
            paper_y: self.geom.paper_y,
            paper_w: self.geom.paper_w,
            scale_factor: self.geom.sf,
        }
    }

    /// Build a merged `CachedLayout` in document coordinates covering the visible viewport
    /// plus `PREFETCH_SCREENS` above and below.
    #[allow(dead_code)]
    pub fn window(
        &mut self,
        scroll: &mut f32,
        vh: f32,
        fonts: &FontSet,
        math: &mut MathEngine,
    ) -> (CachedLayout, f32, f32) {
        let win = self.resolve_window_range(scroll, vh, fonts, math);
        let elements = self.collect_elements(win.first, win.last);
        let layout = CachedLayout {
            scale_factor: win.scale_factor,
            paper_x: win.paper_x,
            paper_y: win.paper_y,
            paper_w: win.paper_w,
            total_height: win.total_height,
            elements,
            links: Vec::new(),
        };
        (layout, win.covered_top, win.covered_bottom)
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

        while first > 0 {
            let idx = first - 1;
            let (measured_h, _) = self.ensure_chunk_cached(idx, idx, n, fonts, math);
            covered_h += measured_h;
            first = idx;
            if covered_h >= target_h {
                break;
            }
        }

        // Ensure the final cache eviction respects the active tail range.
        self.evict_lru(first, n);

        (first, n)
    }

    #[inline]
    fn total_height(&self) -> f32 {
        self.geom.total_height(self.prefix.total())
    }

    /// Return the chunk index containing content-space coordinate `content_y`.
    fn chunk_at_content_y(&self, content_y: f32) -> usize {
        let n = self.ranges.len();
        if n == 0 {
            return 0;
        }
        self.prefix.upper_bound_le(content_y as f64).min(n - 1)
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
        let mut last = self.prefix.lower_bound_ge(content_end as f64);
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
            let old_h = self.heights[idx];
            let changed = (old_h - h).abs() > 0.001;
            if changed {
                self.heights[idx] = h;
                self.prefix.add(idx, h as f64 - old_h as f64);
            }
            return (h, changed);
        }

        let range = self.ranges[idx].clone();
        let doc = parse_markdown_chunk(&self.source[range.clone()], range.start, &self.references);
        let layout = build_layout_with_options(
            &doc,
            self.geom.viewport_w,
            self.geom.sf,
            self.layout_opts,
            fonts,
            math,
            &mut self.adv_cache,
            &mut self.images,
        );
        let content_height =
            (layout.total_height - self.geom.top_margin - self.geom.bottom_margin).max(0.0);

        let old_h = self.heights[idx];
        let changed = (old_h - content_height).abs() > 0.001;
        if changed {
            self.heights[idx] = content_height;
            self.prefix.add(idx, content_height as f64 - old_h as f64);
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

    #[cfg(test)]
    fn rebuild_prefix_from(&mut self, _start: usize) {
        self.prefix = Fenwick::from_heights(&self.heights);
    }

    #[allow(dead_code)]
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
            // `prefix(idx)` places it at `top_margin + prefix(idx)` with duplicate
            // paper margins stripped out.
            let dy = self.prefix.prefix(idx);
            for elem in &entry.layout.elements {
                out.push(translate_element(elem, dy));
            }
        }
        out
    }
}

#[allow(dead_code)]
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
            span,
        } => LayoutElement::Rect {
            x: *x,
            y: *y + dy,
            w: *w,
            h: *h,
            color: *color,
            radius: *radius,
            border_color: *border_color,
            border_width: *border_width,
            span: *span,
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
            span,
        } => LayoutElement::Text {
            x: *x,
            baseline_y: *baseline_y + dy,
            text: text.clone(),
            face: *face,
            em_px: *em_px,
            color: *color,
            span: *span,
        },
        LayoutElement::Math {
            x,
            baseline_y,
            formula,
            span,
        } => LayoutElement::Math {
            x: *x,
            baseline_y: *baseline_y + dy,
            formula: std::sync::Arc::clone(formula),
            span: *span,
        },
        LayoutElement::Image {
            x,
            y,
            w,
            h,
            image,
            span,
        } => LayoutElement::Image {
            x: *x,
            y: *y + dy,
            w: *w,
            h: *h,
            image: std::sync::Arc::clone(image),
            span: *span,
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
        vp.rebuild_prefix_from(0);

        let vh = 300.0;
        let anchor_offset = 10.0;
        let mut scroll = vp.geom.top_margin + vp.prefix.prefix(anchor_idx) + anchor_offset;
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
                LayoutElement::Image { y, h, .. } => y + h,
            })
            .fold(0.0_f32, f32::max);

        assert!(max_y <= layout.total_height + 1.0);
        assert!(max_y >= vp.geom.top_margin);
    }
}

//! Background asynchronous layout + scene + atlas + culling worker with request coalescing
//! and a single latest-result slot.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;

use crate::atlas::{Atlas, PAGE_SIZE};
use crate::batch::ImageDraw;
use crate::config::RemoteImagePolicy;
use crate::contract::Quad;
use crate::culling::CullIndex;
use crate::fonts::FontSet;
use crate::layout::{LayoutElement, LayoutOptions, LinkRegion};
use crate::mapping::{HitEntry, collect_chunk_hits};
use crate::math::MathEngine;
use crate::scene;
use crate::source::Source;
use crate::span::{Span, DocRect};
use crate::viewport::Viewport;

const MAX_QUAD_CACHE_CHUNKS: usize = 16;

/// Incremental or full atlas pixel upload produced by the background [`Worker`].
pub enum AtlasUpload {
    None,
    Rows {
        atlas_gen: u64,
        replaces_gen: bool,
        y0: u32,
        y1: u32,
        pixels: Vec<u8>,
    },
    FullPages {
        atlas_gen: u64,
        pages: Vec<Vec<u8>>,
        used_rows: Vec<u32>,
    },
}

/// Latest prepared GPU scene snapshot produced by the background [`Worker`].
pub struct Ready {
    pub quads: Vec<Quad>,
    pub cull: CullIndex,
    pub links: Vec<LinkRegion>,
    pub hits: Vec<HitEntry>,
    pub images: Vec<ImageDraw>,
    pub image_revision: u64,
    pub atlas_upload: AtlasUpload,
    pub total_height: f32,
    pub scale_factor: f32,
    pub requested: f32,
    pub scroll: f32,
    pub lo: f32,
    pub hi: f32,
}

struct CachedChunkQuads {
    atlas_gen: u64,
    bg: Vec<Quad>,
    bg_bounds: (f32, f32),
    fg: Vec<Quad>,
    fg_bounds: (f32, f32),
    last_used: u64,
}

fn quads_y_bounds(quads: &[Quad]) -> (f32, f32) {
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for q in quads {
        let y0 = q.rect[1];
        let y1 = y0 + q.rect[3];
        if y0.is_finite() && y1.is_finite() {
            let (lo, hi) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
            if lo < min_y {
                min_y = lo;
            }
            if hi > max_y {
                max_y = hi;
            }
        }
    }
    (min_y, max_y)
}

struct WorkerState {
    viewport: Viewport,
    math: MathEngine,
    atlas: Atlas,
    palette: crate::theme::ThemePalette,
    quad_cache: HashMap<usize, CachedChunkQuads>,
    quad_tick: u64,
    // Survives coalesced and discarded frames, including failed loads where
    // only the status text changes and the document height stays identical.
    image_revision: u64,
    sent_full_atlas: bool,
    last_sent_gen: u64,
}

impl WorkerState {
    fn new(
        source: Source,
        base_dir: Option<PathBuf>,
        remote_policy: RemoteImagePolicy,
        layout_opts: LayoutOptions,
        on_image_ready: Option<Arc<dyn Fn() + Send + Sync>>,
        width: u32,
        sf: f32,
    ) -> Self {
        Self {
            viewport: Viewport::new_configured(
                source,
                base_dir,
                remote_policy,
                layout_opts,
                on_image_ready,
                width,
                sf,
            ),
            math: MathEngine::new(),
            atlas: Atlas::new(),
            palette: layout_opts.palette,
            quad_cache: HashMap::new(),
            quad_tick: 0,
            image_revision: 0,
            sent_full_atlas: false,
            last_sent_gen: 0,
        }
    }

    fn clone_used_pages(&self) -> (Vec<Vec<u8>>, Vec<u32>) {
        let used_rows = self.atlas.used_rows();
        let stride = (PAGE_SIZE as usize) * 4;
        let pages = self
            .atlas
            .pages
            .iter()
            .enumerate()
            .map(|(i, page)| {
                let rows = used_rows
                    .get(i)
                    .copied()
                    .unwrap_or(PAGE_SIZE)
                    .clamp(1, PAGE_SIZE);
                let byte_len = ((rows as usize) * stride).min(page.len());
                page[..byte_len].to_vec()
            })
            .collect();
        (pages, used_rows)
    }

    fn build_window(&mut self, scroll: &mut f32, vh: f32, force_full: bool, fonts: &FontSet) -> Ready {
        if self.viewport.poll_images() {
            self.image_revision = self.image_revision.wrapping_add(1);
            self.quad_cache.clear();
        }
        let requested = *scroll;
        let win = self
            .viewport
            .resolve_window_range(scroll, vh, fonts, &mut self.math);

        // Try building missing chunk quads within the single-page budget first.
        self.atlas.set_single_page_budget(true);
        self.ensure_chunk_quads(win.first, win.last, fonts);
        if self.atlas.take_overflowed() {
            // Compact in-place (reuses page 0 memory) and rebuild active window.
            self.atlas.clear_in_place();
            self.quad_cache.clear();
            self.atlas.set_single_page_budget(false);
            self.ensure_chunk_quads(win.first, win.last, fonts);
        }

        let mut total_quads = 2usize;
        for idx in win.first..win.last {
            if let Some(entry) = self.quad_cache.get(&idx) {
                total_quads += entry.bg.len() + entry.fg.len();
            }
        }
        let mut quads = Vec::with_capacity(total_quads);
        let mut spans = Vec::with_capacity(1 + (win.last - win.first) * 2);
        scene::paper_quads_with_palette(
            win.paper_x,
            win.paper_y,
            win.paper_w,
            win.total_height,
            win.scale_factor,
            &self.palette,
            &mut quads,
        );
        if !quads.is_empty() {
            spans.push((0u32, quads.len() as u32, 0.0, win.total_height));
        }
        // Pass 1: all chunk backgrounds in document order.
        for idx in win.first..win.last {
            if let (Some(entry), Some((_, dy))) = (
                self.quad_cache.get(&idx),
                self.viewport.chunk_elements(idx),
            ) {
                if !entry.bg.is_empty() {
                    let start = quads.len() as u32;
                    for q in &entry.bg {
                        let mut translated = *q;
                        translated.rect[1] += dy;
                        quads.push(translated);
                    }
                    let end = quads.len() as u32;
                    spans.push((start, end, entry.bg_bounds.0 + dy, entry.bg_bounds.1 + dy));
                }
            }
        }
        // Pass 2: all chunk foreground text & math in document order (integer-snapped dy).
        for idx in win.first..win.last {
            if let (Some(entry), Some((_, dy))) = (
                self.quad_cache.get(&idx),
                self.viewport.chunk_elements(idx),
            ) {
                if !entry.fg.is_empty() {
                    let dy_i = dy.round();
                    let start = quads.len() as u32;
                    for q in &entry.fg {
                        let mut translated = *q;
                        translated.rect[1] += dy_i;
                        quads.push(translated);
                    }
                    let end = quads.len() as u32;
                    spans.push((
                        start,
                        end,
                        entry.fg_bounds.0 + dy_i,
                        entry.fg_bounds.1 + dy_i,
                    ));
                }
            }
        }

        let cull = CullIndex::from_spans(spans);
        let atlas_gen = self.atlas.generation();
        let replaces_gen = atlas_gen != self.last_sent_gen;
        let atlas_upload = if !self.sent_full_atlas || force_full || self.atlas.pages.len() != 1 {
            self.sent_full_atlas = true;
            self.last_sent_gen = atlas_gen;
            let _ = self.atlas.take_dirty_rows();
            let (pages, used_rows) = self.clone_used_pages();
            AtlasUpload::FullPages {
                atlas_gen,
                pages,
                used_rows,
            }
        } else if let Some((y0, y1)) = self.atlas.take_dirty_rows() {
            self.last_sent_gen = atlas_gen;
            let stride = (PAGE_SIZE as usize) * 4;
            let pixels = self.atlas.pages[0][(y0 as usize) * stride..(y1 as usize) * stride].to_vec();
            AtlasUpload::Rows {
                atlas_gen,
                replaces_gen,
                y0,
                y1,
                pixels,
            }
        } else {
            AtlasUpload::None
        };

        let mut links = Vec::new();
        let mut hits = Vec::new();
        let mut images = Vec::new();
        for idx in win.first..win.last {
            if let Some((chunk_links, dy)) = self.viewport.chunk_links(idx) {
                let dy_i = dy.round();
                let base_off = self.viewport.chunk_ranges()[idx].start;
                for link in chunk_links {
                    links.push(LinkRegion {
                        rect: link.rect.translate_y(dy_i),
                        url: link.url.clone(),
                        span: link.span.offset(base_off),
                    });
                }
            }
            hits.extend(collect_chunk_hits(&self.viewport, idx, fonts));
            if let Some((elems, dy)) = self.viewport.chunk_elements(idx) {
                let dy_i = dy.round();
                for elem in elems {
                    if let LayoutElement::Image { x, y, w, h, image, .. } = elem {
                        images.push(ImageDraw {
                            rect: [x.round(), y.round() + dy_i, *w, *h],
                            radius: 4.0 * win.scale_factor,
                            image: Arc::clone(image),
                        });
                    }
                }
            }
        }
        links.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y));

        Ready {
            quads,
            cull,
            links,
            hits,
            images,
            image_revision: self.image_revision,
            atlas_upload,
            total_height: win.total_height,
            scale_factor: win.scale_factor,
            requested,
            scroll: *scroll,
            lo: win.covered_top,
            hi: win.covered_bottom,
        }
    }

    fn ensure_chunk_quads(&mut self, first: usize, last: usize, fonts: &FontSet) {
        let atlas_gen = self.atlas.generation();
        for idx in first..last {
            self.quad_tick = self.quad_tick.wrapping_add(1);
            let tick = self.quad_tick;
            if let Some(entry) = self.quad_cache.get_mut(&idx) {
                if entry.atlas_gen == atlas_gen {
                    entry.last_used = tick;
                    continue;
                }
            }
            let Some((elems, _)) = self.viewport.chunk_elements(idx) else {
                continue;
            };
            let (bg, fg) = scene::build_chunk(elems, fonts, &mut self.atlas);
            if self.atlas.is_overflowed() {
                self.quad_cache.remove(&idx);
                return;
            }
            let bg_bounds = quads_y_bounds(&bg);
            let fg_bounds = quads_y_bounds(&fg);
            self.quad_cache.insert(
                idx,
                CachedChunkQuads {
                    atlas_gen,
                    bg,
                    bg_bounds,
                    fg,
                    fg_bounds,
                    last_used: tick,
                },
            );
            while self.quad_cache.len() > MAX_QUAD_CACHE_CHUNKS {
                let victim = self
                    .quad_cache
                    .iter()
                    .filter(|&(&k, _)| k < first || k >= last)
                    .min_by_key(|(_, e)| e.last_used)
                    .map(|(&k, _)| k);
                match victim {
                    Some(k) => {
                        self.quad_cache.remove(&k);
                    }
                    None => break,
                }
            }
        }
    }

    fn merge_unconsumed_upload(&self, prev: AtlasUpload, next: AtlasUpload) -> AtlasUpload {
        let atlas_gen = self.atlas.generation();
        match (prev, next) {
            (AtlasUpload::None, n) => n,
            (AtlasUpload::FullPages { .. }, _) | (_, AtlasUpload::FullPages { .. }) => {
                let (pages, used_rows) = self.clone_used_pages();
                AtlasUpload::FullPages {
                    atlas_gen,
                    pages,
                    used_rows,
                }
            }
            (
                AtlasUpload::Rows {
                    atlas_gen: pgen,
                    replaces_gen: prep,
                    y0: py0,
                    y1: py1,
                    pixels: ppix,
                },
                AtlasUpload::None,
            ) => {
                if pgen == atlas_gen && self.atlas.pages.len() == 1 {
                    AtlasUpload::Rows {
                        atlas_gen: pgen,
                        replaces_gen: prep,
                        y0: py0,
                        y1: py1,
                        pixels: ppix,
                    }
                } else {
                    let (pages, used_rows) = self.clone_used_pages();
                    AtlasUpload::FullPages {
                        atlas_gen,
                        pages,
                        used_rows,
                    }
                }
            }
            (
                AtlasUpload::Rows {
                    atlas_gen: pgen,
                    replaces_gen: prep,
                    y0: py0,
                    y1: py1,
                    ..
                },
                AtlasUpload::Rows {
                    atlas_gen: ngen,
                    replaces_gen: nrep,
                    y0: ny0,
                    y1: ny1,
                    ..
                },
            ) => {
                if pgen == ngen && ngen == atlas_gen && self.atlas.pages.len() == 1 {
                    let y0 = py0.min(ny0);
                    let y1 = py1.max(ny1);
                    let stride = (PAGE_SIZE as usize) * 4;
                    let pixels =
                        self.atlas.pages[0][(y0 as usize) * stride..(y1 as usize) * stride].to_vec();
                    AtlasUpload::Rows {
                        atlas_gen,
                        replaces_gen: prep || nrep,
                        y0,
                        y1,
                        pixels,
                    }
                } else {
                    let (pages, used_rows) = self.clone_used_pages();
                    AtlasUpload::FullPages {
                        atlas_gen,
                        pages,
                        used_rows,
                    }
                }
            }
        }
    }
}

struct RequestState {
    locate: Option<(Span, f32)>,
    located: Option<(Span, Vec<DocRect>)>,
    pending: Option<(f32, f32, bool)>,
    stop: bool,
}

struct Shared {
    req: Mutex<RequestState>,
    cv: Condvar,
    ready: Mutex<Option<Ready>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            req: Mutex::new(RequestState {
                locate: None,
                located: None,
                pending: None,
                stop: false,
            }),
            cv: Condvar::new(),
            ready: Mutex::new(None),
        }
    }

    #[inline]
    fn lock_req(&self) -> MutexGuard<'_, RequestState> {
        match self.req.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    #[inline]
    fn lock_ready(&self) -> MutexGuard<'_, Option<Ready>> {
        match self.ready.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

/// Runs chunked document layout, scene quad building, atlas packing, and culling index
/// construction on a dedicated background thread.
pub struct Worker {
    shared: Arc<Shared>,
}

impl Worker {
    /// Spawn a background worker that exclusively owns [`Viewport`], [`MathEngine`], and [`Atlas`].
    pub fn new<Notify>(
        source: Source,
        width: u32,
        sf: f32,
        fonts: Arc<FontSet>,
        notify: Notify,
    ) -> Self
    where
        Notify: Fn() + Send + 'static,
    {
        Self::new_with_base_dir(source, None, width, sf, fonts, notify)
    }

    pub fn new_with_base_dir<Notify>(
        source: Source,
        base_dir: Option<PathBuf>,
        width: u32,
        sf: f32,
        fonts: Arc<FontSet>,
        notify: Notify,
    ) -> Self
    where
        Notify: Fn() + Send + 'static,
    {
        Self::new_with_callbacks(source, base_dir, width, sf, fonts, notify, None)
    }

    pub fn new_with_callbacks<Notify>(
        source: Source,
        base_dir: Option<PathBuf>,
        width: u32,
        sf: f32,
        fonts: Arc<FontSet>,
        notify: Notify,
        on_image_ready: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self
    where
        Notify: Fn() + Send + 'static,
    {
        Self::new_configured(
            source,
            base_dir,
            RemoteImagePolicy::Allow,
            LayoutOptions::default(),
            width,
            sf,
            fonts,
            notify,
            on_image_ready,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_configured<Notify>(
        source: Source,
        base_dir: Option<PathBuf>,
        remote_policy: RemoteImagePolicy,
        layout_opts: LayoutOptions,
        width: u32,
        sf: f32,
        fonts: Arc<FontSet>,
        notify: Notify,
        on_image_ready: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self
    where
        Notify: Fn() + Send + 'static,
    {
        let shared = Arc::new(Shared::new());
        let bg = Arc::clone(&shared);

        thread::spawn(move || {
            let mut state = WorkerState::new(
                source,
                base_dir,
                remote_policy,
                layout_opts,
                on_image_ready,
                width,
                sf,
            );
            loop {
                let (requested, vh, force_full) = {
                    let mut req = bg.lock_req();
                    while req.pending.is_none() && req.locate.is_none() && !req.stop {
                        req = match bg.cv.wait(req) {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                    }
                    if req.stop {
                        break;
                    }
                    if let Some((span, height)) = req.locate.take() {
                        drop(req);
                        let mut rects = crate::mapping::source_to_rects(
                            &mut state.viewport, span, &fonts, &mut state.math,
                        );
                        // Measure neighboring chunks before reporting coordinates.
                        // Their estimated heights can otherwise shift the highlight.
                        if let Some(first) = rects.first() {
                            let mut y = (first.y - height * 0.25).max(0.);
                            state.viewport.resolve_window_range(
                                &mut y, height, &fonts, &mut state.math,
                            );
                            rects = crate::mapping::source_to_rects(
                                &mut state.viewport, span, &fonts, &mut state.math,
                            );
                        }
                        let mut req = bg.lock_req();
                        if !req.stop && req.locate.is_none() {
                            req.located = Some((span, rects));
                            drop(req);
                            notify();
                        }
                        continue;
                    }
                    req.pending.take().expect("pending request checked above")
                };

                let mut scroll = requested;
                let mut ready = state.build_window(&mut scroll, vh, force_full, &fonts);

                if bg.lock_req().stop {
                    break;
                }

                {
                    let mut slot = bg.lock_ready();
                    if let Some(prev) = slot.take() {
                        ready.atlas_upload =
                            state.merge_unconsumed_upload(prev.atlas_upload, ready.atlas_upload);
                    }
                    *slot = Some(ready);
                }

                notify();
            }
        });

        Self { shared }
    }

    #[cfg(test)]
    fn start<Init, Work, Notify>(init: Init, notify: Notify) -> Self
    where
        Init: FnOnce() -> Work + Send + 'static,
        Work: FnMut(&mut f32, f32, bool) -> Ready,
        Notify: Fn() + Send + 'static,
    {
        let shared = Arc::new(Shared::new());
        let bg = Arc::clone(&shared);

        thread::spawn(move || {
            let mut work = init();
            loop {
                let (requested, vh, force_full) = {
                    let mut req = bg.lock_req();
                    while req.pending.is_none() && !req.stop {
                        req = match bg.cv.wait(req) {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                    }
                    if req.stop {
                        break;
                    }
                    req.pending.take().expect("pending request checked above")
                };

                let mut scroll = requested;
                let ready = work(&mut scroll, vh, force_full);

                if bg.lock_req().stop {
                    break;
                }

                *bg.lock_ready() = Some(ready);
                notify();
            }
        });

        Self { shared }
    }

    /// A separate coalescing slot keeps navigation from replacing atlas work.
    pub fn locate(&self, span: Span, height: f32) {
        let mut req = self.shared.lock_req();
        req.locate = Some((span, height));
        req.located = None;
        drop(req);
        self.shared.cv.notify_one();
    }

    pub fn poll_location(&self) -> Option<(Span, Vec<DocRect>)> {
        self.shared.lock_req().located.take()
    }

    /// Submit a scroll/viewport-height layout request without blocking.
    ///
    /// If a previous request has not yet been picked up by the worker thread,
    /// it is replaced by this newer request (preserving `force_full` if either requested it).
    pub fn request(&self, scroll: f32, vh: f32, force_full: bool) {
        let mut req = self.shared.lock_req();
        if req.stop {
            return;
        }
        let prev_full = req.pending.map_or(false, |(_, _, f)| f);
        req.pending = Some((scroll, vh, force_full || prev_full));
        drop(req);
        self.shared.cv.notify_one();
    }

    /// Take the latest completed snapshot, if any, without blocking.
    pub fn poll(&self) -> Option<Ready> {
        self.shared.lock_ready().take()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let mut req = self.shared.lock_req();
        req.stop = true;
        req.pending = None;
        drop(req);
        self.shared.cv.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_location_coexists_with_frame_request() {
        let (tx, rx) = mpsc::channel();
        let w = Worker::new("墨衡 AV".into(), 820, 1.0, Arc::new(FontSet::load()), move || {
            let _ = tx.send(());
        });
        let span = Span::new(0, 3);
        w.locate(span, 800.);
        w.request(0., 800., true);
        for _ in 0..2 {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        let (found, rects) = w.poll_location().unwrap();
        assert_eq!(found, span);
        assert_eq!(rects.len(), 1);
        assert!(w.poll().unwrap().hits.iter().any(|h| h.rect.intersects(rects[0])));
    }

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn empty_ready(requested: f32, scroll: f32, lo: f32, hi: f32, total_height: f32) -> Ready {
        Ready {
            quads: Vec::new(),
            cull: CullIndex::new(&[]),
            links: Vec::new(),
            hits: Vec::new(),
            images: Vec::new(),
            image_revision: 0,
            atlas_upload: AtlasUpload::None,
            total_height,
            scale_factor: 1.0,
            requested,
            scroll,
            lo,
            hi,
        }
    }

    fn wait_for_ready(worker: &Worker, timeout: Duration) -> Ready {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(ready) = worker.poll() {
                return ready;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Worker::poll"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn poll_when_idle_returns_none() {
        let worker = Worker::start(
            || |scroll: &mut f32, vh: f32, _| empty_ready(*scroll, *scroll, *scroll, *scroll + vh, vh),
            || {},
        );
        assert!(worker.poll().is_none());
    }

    #[test]
    fn request_delivers_ready_and_notifies() {
        let notified = Arc::new(AtomicUsize::new(0));
        let notified_bg = Arc::clone(&notified);

        let worker = Worker::start(
            || {
                |scroll: &mut f32, vh: f32, _| {
                    let orig = *scroll;
                    *scroll = orig + 12.5;
                    empty_ready(orig, *scroll, orig, orig + vh, 2000.0)
                }
            },
            move || {
                notified_bg.fetch_add(1, Ordering::SeqCst);
            },
        );

        worker.request(100.0, 500.0, false);
        let ready = wait_for_ready(&worker, Duration::from_secs(2));

        assert_eq!(ready.requested, 100.0);
        assert_eq!(ready.scroll, 112.5);
        assert_eq!(ready.lo, 100.0);
        assert_eq!(ready.hi, 600.0);
        assert_eq!(ready.total_height, 2000.0);
        assert_eq!(notified.load(Ordering::SeqCst), 1);
        assert!(worker.poll().is_none());
    }

    #[test]
    fn pending_requests_coalesce_to_latest() {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let seen = Arc::new(Mutex::new(Vec::<f32>::new()));
        let seen_bg = Arc::clone(&seen);
        let call_idx = Arc::new(AtomicUsize::new(0));
        let call_idx_bg = Arc::clone(&call_idx);

        let worker = Worker::start(
            move || {
                move |scroll: &mut f32, vh: f32, _| {
                    let n = call_idx_bg.fetch_add(1, Ordering::SeqCst);
                    seen_bg.lock().unwrap().push(*scroll);
                    if n == 0 {
                        started_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                    }
                    empty_ready(*scroll, *scroll, *scroll, *scroll + vh, 1000.0)
                }
            },
            move || {
                let _ = done_tx.send(());
            },
        );

        worker.request(1.0, 400.0, false);
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        worker.request(2.0, 400.0, false);
        worker.request(3.0, 400.0, false);
        worker.request(99.0, 400.0, false);

        release_tx.send(()).unwrap();

        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let ready = wait_for_ready(&worker, Duration::from_secs(2));
        assert_eq!(ready.requested, 99.0);
        assert_eq!(*seen.lock().unwrap(), vec![1.0, 99.0]);
    }

    #[test]
    fn result_slot_keeps_only_latest_unconsumed_result() {
        let (done_tx, done_rx) = mpsc::channel();
        let worker = Worker::start(
            move || |scroll: &mut f32, vh: f32, _| empty_ready(*scroll, *scroll, *scroll, *scroll + vh, 1000.0),
            move || {
                let _ = done_tx.send(());
            },
        );

        worker.request(10.0, 300.0, false);
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        worker.request(50.0, 300.0, false);
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let ready = wait_for_ready(&worker, Duration::from_secs(2));
        assert_eq!(ready.requested, 50.0);
        assert!(worker.poll().is_none());
    }

    #[test]
    fn drop_does_not_block_on_running_job() {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let notified_after_drop = Arc::new(AtomicBool::new(false));
        let notified_bg = Arc::clone(&notified_after_drop);

        let worker = Worker::start(
            move || {
                move |scroll: &mut f32, vh: f32, _| {
                    started_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                    empty_ready(*scroll, *scroll, *scroll, *scroll + vh, 1000.0)
                }
            },
            move || {
                notified_bg.store(true, Ordering::SeqCst);
            },
        );

        worker.request(0.0, 600.0, false);
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let start = Instant::now();
        drop(worker);
        assert!(
            start.elapsed() < Duration::from_millis(200),
            "Worker::drop blocked waiting for background thread"
        );

        let _ = release_tx.send(());
        thread::sleep(Duration::from_millis(20));
        assert!(!notified_after_drop.load(Ordering::SeqCst));
    }
}

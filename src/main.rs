//! Moheng (墨衡) — Native winit + wgpu Markdown reader powered by RaTeX 0.1.15.

mod canvas;
mod cue_hit;
mod evidence;
mod lineage;
mod project;
mod reader_scroll;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, Modifiers, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

use moheng::batch;
use moheng::config::{UserConfig, WidthMode};
use moheng::contract::Quad;
use moheng::excerpt::{CropRenderOptions, TraceableExcerpt, render_crop_with_palette, save_excerpt};
use moheng::fonts::FontSet;
use moheng::images::resolve_local_path;
use moheng::index::{create_anchor, find_heading_span};
use moheng::layout::{LayoutOptions, LinkRegion};
use moheng::mapping::{
    HitEntry, collect_elements_in_rect, source_to_rects,
};
use moheng::markdown::DEMO_MARKDOWN;
use moheng::math::MathEngine;
use moheng::scrollbar::{Grab, Scrollbar};
use moheng::search::{SearchOptions, SearchWorker, next_match_index};
use moheng::source::Source;
use moheng::span::{DocRect, Span};
use moheng::theme::{Rgba, ThemePalette};
use moheng::viewport::Viewport;
use moheng::worker::{self, AtlasUpload};

enum Loaded {
    Page(Arc<lineage::Page>),
    Markdown(PathBuf, Source),
}

enum UserEvent {
    MediaReady,
    PlaybackFrame {
        clock_changed: bool,
    },
    LineageReady(u64, Result<Loaded, String>),
    ReviewReady(Arc<lineage::Request>, Result<Arc<lineage::Page>, String>),
    LayoutReady,
    ImageReady,
    SearchReady,
}
struct GpuState {
    surface: wgpu::Surface<'static>,
    queue: wgpu::Queue,
    device: wgpu::Device,
    window: Arc<Window>,
    config: wgpu::SurfaceConfiguration,
}

impl GpuState {
    fn new(window: Arc<Window>) -> Self {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance
            .create_surface(Arc::clone(&window))
            .expect("failed to create wgpu surface");

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("failed to find suitable GPU adapter");

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("moheng-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: Default::default(),
            },
            None,
        ))
        .expect("failed to create wgpu device");

        let mut config = surface
            .get_default_config(&adapter, width, height)
            .expect("surface is not supported by adapter");
        let caps = surface.get_capabilities(&adapter);
        // X11 may advertise a floating-point swapchain on an SDR desktop.
        // Presenting linear scRGB there turns #101012 into #010102. Keep the
        // existing HDR preference on other window systems.
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let x11 = window.window_handle().is_ok_and(|handle| {
            matches!(
                handle.as_raw(),
                RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)
            )
        });
        if !x11 && caps.formats.contains(&wgpu::TextureFormat::Rgba16Float) {
            config.format = wgpu::TextureFormat::Rgba16Float;
        } else if let Some(&srgb_fmt) = caps.formats.iter().find(|f| f.is_srgb()) {
            config.format = srgb_fmt;
        }
        if std::env::var_os("MOHENG_DEBUG_COLOR").is_some() {
            eprintln!(
                "[moheng-color] surface format={:?} available={:?}",
                config.format, caps.formats
            );
        }
        surface.configure(&device, &config);

        Self {
            window,
            surface,
            device,
            queue,
            config,
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    fn present(
        &mut self,
        batch: &mut batch::Batch,
        scroll: f32,
        bar: Option<Scrollbar>,
        dock: Option<(u32, &mut batch::Batch)>,
    ) -> Result<(), wgpu::SurfaceError> {
        let frame = self.surface.get_current_texture()?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("moheng-encoder"),
            });

        batch.draw_viewport(
            &self.queue,
            &mut encoder,
            &view,
            self.config.width,
            dock.as_ref().map_or(self.config.height, |(height, _)| *height),
            scroll,
            bar,
        );
        if let Some((_, controls)) = dock {
            controls.draw_overlay(&self.queue, &mut encoder, &view, self.config.width, self.config.height);
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
        Ok(())
    }
}

#[derive(Default)]
struct Visit {
    camera: Option<canvas::Saved>,
    path: Option<PathBuf>,
    // Only originals opened from an indexed carrier retain their checked
    // text. Ordinary Markdown visits keep the reader's path-based history.
    snapshot: Option<Source>,
    page: Option<Arc<lineage::Page>>,
    scroll: f32,
}

struct App {
    canvas: Option<canvas::Canvas>,
    playback: canvas::Playback,
    reader_dock: Option<Box<canvas::ReaderDock>>,
    save_tree_at: Option<Instant>,
    seen_projects: std::collections::BTreeMap<String, Arc<lineage::Changes>>,
    lineage_page: Option<Arc<lineage::Page>>,
    navigation: u64,
    loading_lineage: Option<canvas::Destination>,
    proxy: EventLoopProxy<UserEvent>,
    file_path: Option<PathBuf>,
    verified_source: bool,
    source: Source,
    pager: Option<worker::Worker>,
    pending: bool,
    geometry: (u32, f32),
    covered: (f32, f32),
    fonts: Arc<FontSet>,

    batch: Option<batch::Batch>,
    doc_metrics: Option<(f32, f32)>,
    gpu_atlas_gen: u64,
    applied_image_revision: u64,
    skipped_frame: bool,
    last_presented_scroll: f32,
    last_presented_total: f32,
    gpu: Option<GpuState>,
    scroll_y: f32,
    target_scroll_y: f32,
    last_scroll_tick: Option<Instant>,
    links: Vec<LinkRegion>,
    hits: Vec<HitEntry>,
    cues: cue_hit::Cues,
    cursor_pos: (f32, f32),
    mouse_down_pos: Option<(f32, f32)>,
    reader_cursor: CursorIcon,
    scroll_drag: Option<Grab>,
    modifiers: Modifiers,
    history_back: Vec<Visit>,
    history_forward: Vec<Visit>,
    pending_anchor: Option<String>,
    locating: Option<(Span, bool)>,
    config: UserConfig,
    palette: ThemePalette,
    search_active: bool,
    search_query: String,
    search_matches: Vec<Span>,
    search_index: Option<usize>,
    search_worker: Option<SearchWorker>,
    search_doc_id: u64,
    search_generation: u64,
    drag_start_doc: Option<(f32, f32)>,
    drag_current_doc: Option<(f32, f32)>,
    drag_is_screenshot: bool,
    selected_spans: Vec<Span>,
    evidence_id: Option<String>,
    selected_text: String,
    selected_rects: Vec<DocRect>,
    search_rects: Vec<(DocRect, bool)>,
    status_flash: Option<String>,
}

impl App {
    fn new(file_path: Option<PathBuf>, proxy: EventLoopProxy<UserEvent>) -> Self {
        let config = UserConfig::load();
        let palette = ThemePalette::for_preset(config.theme);
        let source = load_markdown_source(file_path.as_ref());
        let fonts = FontSet::load_with_options(
            config.font_style,
            config.body_weight,
            config.cjk_font.as_deref(),
            config.latin_font.as_deref(),
            config.mono_font.as_deref(),
        );
        let search_proxy = proxy.clone();
        let search_worker = SearchWorker::new(source.clone(), move || {
            let _ = search_proxy.send_event(UserEvent::SearchReady);
        });
        let search_doc_id = search_worker.current_doc_id();
        let search_generation = search_worker.current_generation();
        Self {
            proxy,
            canvas: None,
            playback: Default::default(),
            reader_dock: None,
            save_tree_at: None,
            seen_projects: Default::default(),
            lineage_page: None,
            navigation: 0,
            loading_lineage: None,
            file_path,
            verified_source: false,
            source,
            pager: None,
            covered: (0., 0.),
            fonts: Arc::new(fonts),
            pending: false,
            geometry: (0, 0.),
            batch: None,
            doc_metrics: None,
            gpu_atlas_gen: 0,
            applied_image_revision: 0,
            skipped_frame: true,
            last_presented_scroll: f32::NAN,
            last_presented_total: f32::NAN,
            gpu: None,
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            last_scroll_tick: None,
            links: Vec::new(),
            hits: Vec::new(),
            cues: Default::default(),
            cursor_pos: (0.0, 0.0),
            mouse_down_pos: None,
            reader_cursor: CursorIcon::Default,
            scroll_drag: None,
            modifiers: Modifiers::default(),
            history_back: Vec::new(),
            history_forward: Vec::new(),
            pending_anchor: None,
            locating: None,
            config,
            palette,
            search_active: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_index: None,
            search_worker: Some(search_worker),
            search_doc_id,
            search_generation,
            drag_start_doc: None,
            drag_current_doc: None,
            drag_is_screenshot: false,
            selected_spans: Vec::new(),
            evidence_id: None,
            selected_text: String::new(),
            selected_rects: Vec::new(),
            search_rects: Vec::new(),
            status_flash: None,
        }
    }

    fn layout_options(&self) -> LayoutOptions {
        LayoutOptions {
            palette: self.palette,
            zoom: self.config.zoom,
            max_page_width: self.config.width_mode.max_page_width(),
        }
    }

    fn window_title(&self) -> String {
        let base = match &self.file_path {
            Some(path) => format!(
                "墨衡 · {}",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Markdown")
            ),
            None => self.lineage_page.as_ref().map_or_else(|| "墨衡 · Moheng".to_owned(), |p| format!("墨衡 · {}", p.title)),
        };
        let base = self
            .canvas
            .as_ref()
            .and_then(|c| c.workspace_title())
            .unwrap_or(base);
        if self.search_active {
            let count = if self.search_matches.is_empty() {
                "0".to_string()
            } else {
                format!(
                    "{}/{}",
                    self.search_index.map_or(0, |i| i + 1),
                    self.search_matches.len()
                )
            };
            format!("{base}  [搜索: {} ({count})]", self.search_query)
        } else if let Some(ref msg) = self.status_flash {
            format!("{base}  [{msg}]")
        } else {
            base
        }
    }

    fn refresh_title(&self) {
        if let Some(ref gpu) = self.gpu {
            gpu.window.set_title(&self.window_title());
        }
    }

    fn invalidate_layout(&mut self) {
        self.pager = None;
        self.pending = false;
        self.batch = None;
        self.doc_metrics = None;
        self.links.clear();
        self.hits.clear();
        self.skipped_frame = true;
        if let Some(ref gpu) = self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn set_zoom(&mut self, zoom: f32) {
        let z = zoom.clamp(0.6, 2.4);
        if (z - self.config.zoom).abs() < 0.005 {
            return;
        }
        self.config.zoom = (z * 20.0).round() / 20.0;
        let _ = self.config.save();
        self.status_flash = Some(format!("缩放 {}%", (self.config.zoom * 100.0).round() as u32));
        self.refresh_title();
        self.invalidate_layout();
    }

    fn cycle_theme(&mut self) {
        self.config.theme = self.config.theme.next();
        self.palette = ThemePalette::for_preset(self.config.theme);
        let _ = self.config.save();
        self.status_flash = Some(format!("主题: {}", self.config.theme.as_str()));
        self.refresh_title();
        self.invalidate_layout();
    }

    fn cycle_font_style(&mut self) {
        self.config.font_style = self.config.font_style.toggle();
        let _ = self.config.save();
        self.fonts = Arc::new(FontSet::load_with_options(
            self.config.font_style,
            self.config.body_weight,
            self.config.cjk_font.as_deref(),
            self.config.latin_font.as_deref(),
            self.config.mono_font.as_deref(),
        ));
        self.status_flash = Some(format!(
            "字体: {}",
            match self.config.font_style {
                moheng::config::FontStyle::Sans => "现代无衬线 (Inter + 苹方)",
                moheng::config::FontStyle::Serif => "典雅衬线 (Noto Serif)",
            }
        ));
        self.refresh_title();
        self.invalidate_layout();
    }

    fn cycle_body_weight(&mut self) {
        self.config.body_weight = self.config.body_weight.toggle();
        let _ = self.config.save();
        self.fonts = Arc::new(FontSet::load_with_options(
            self.config.font_style,
            self.config.body_weight,
            self.config.cjk_font.as_deref(),
            self.config.latin_font.as_deref(),
            self.config.mono_font.as_deref(),
        ));
        self.status_flash = Some(format!(
            "正文字重: {}",
            match self.config.body_weight {
                moheng::config::BodyWeight::Regular => "标准 (400)",
                moheng::config::BodyWeight::Medium => "厚实 (500)",
            }
        ));
        self.refresh_title();
        self.invalidate_layout();
    }

    fn cycle_width(&mut self) {
        self.config.width_mode = match self.config.width_mode {
            WidthMode::Narrow => WidthMode::Medium,
            WidthMode::Medium => WidthMode::Wide,
            WidthMode::Wide => WidthMode::Narrow,
        };
        let _ = self.config.save();
        self.status_flash = Some(format!("栏宽: {}", self.config.width_mode.as_str()));
        self.refresh_title();
        self.invalidate_layout();
    }

    fn sync_overlays(&mut self) {
        let Some(ref gpu) = self.gpu else { return };
        let Some(ref mut batch) = self.batch else {
            return;
        };
        let mut quads = Vec::new();
        let push_box = |out: &mut Vec<Quad>, r: DocRect, fill: Rgba, border: Option<Rgba>, bw: f32| {
            let srgb = |c: Rgba| [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, c.a as f32 / 255.0];
            let (b_col, b_w) = match border {
                Some(b) => (srgb(b), bw),
                None => ([0.0; 4], 0.0),
            };
            out.push(Quad {
                rect: [r.x, r.y, r.w, r.h],
                uv: [0.0; 4],
                color: srgb(fill),
                border: b_col,
                params: [0.0, 2.0, b_w, 0.0],
            });
        };
        for r in self.cues.rects() {
            let thickness = 1.5 * gpu.window.scale_factor() as f32;
            push_box(&mut quads, DocRect::new(r.x, r.bottom() - thickness, r.w, thickness),
                self.palette.link_ink, None, 0.);
        }
        for &(r, active) in &self.search_rects {
            let c = if active {
                self.palette.search_active_bg
            } else {
                self.palette.search_match_bg
            };
            push_box(&mut quads, r, c, None, 0.0);
        }
        for &r in &self.selected_rects {
            push_box(&mut quads, r, self.palette.selection_bg, None, 0.0);
        }
        if let (Some((x0, y0)), Some((x1, y1))) = (self.drag_start_doc, self.drag_current_doc) {
            let rx = x0.min(x1);
            let ry = y0.min(y1);
            let rw = (x1 - x0).abs();
            let rh = (y1 - y0).abs();
            if rw > 3.0 || rh > 3.0 {
                let border_col = if self.drag_is_screenshot {
                    self.palette.accent
                } else {
                    self.palette.link_ink
                };
                push_box(
                    &mut quads,
                    DocRect::new(rx, ry, rw.max(1.0), rh.max(1.0)),
                    self.palette.selection_bg,
                    Some(border_col),
                    1.5,
                );
            }
        }
        batch.set_overlays(&gpu.device, &gpu.queue, &quads);
    }

    fn run_search(&mut self) {
        self.evidence_id = None;
        self.search_matches.clear();
        self.search_index = None;
        self.locating = None;
        self.search_rects.clear();
        if self.search_query.is_empty() {
            if let Some(ref worker) = self.search_worker {
                self.search_generation = worker.cancel();
                self.search_doc_id = worker.current_doc_id();
            }
        } else if let Some(ref worker) = self.search_worker {
            self.search_doc_id = worker.current_doc_id();
            self.search_generation =
                worker.request(self.search_query.clone(), SearchOptions::default());
        }
        self.sync_overlays();
        self.refresh_title();
        if let Some(ref gpu) = self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn apply_search_result(&mut self) {
        let Some(result) = self.search_worker.as_ref().and_then(SearchWorker::poll) else {
            return;
        };
        if result.doc_id != self.search_doc_id
            || result.generation != self.search_generation
            || result.query != self.search_query
        {
            return;
        }
        self.search_matches = result.matches;
        self.search_index = if self.search_matches.is_empty() {
            None
        } else {
            Some(0)
        };
        self.jump_to_current_search_match();
        self.refresh_title();
    }

    fn reset_search_for_source(&mut self) {
        self.scroll_drag = None;
        self.cues = Default::default();
        self.selected_spans.clear();
        self.selected_text.clear();
        self.selected_rects.clear();
        self.status_flash = None;
        self.evidence_id = None;
        self.search_matches.clear();
        self.search_index = None;
        self.locating = None;
        self.search_rects.clear();
        if let Some(ref worker) = self.search_worker {
            self.search_doc_id = worker.set_source(self.source.clone());
            if self.search_active && !self.search_query.is_empty() {
                self.search_generation =
                    worker.request(self.search_query.clone(), SearchOptions::default());
            } else {
                self.search_generation = worker.current_generation();
            }
        }
    }

    fn step_search(&mut self, forward: bool) {
        if self.search_matches.is_empty() {
            return;
        }
        let cur_byte = self
            .search_index
            .and_then(|i| self.search_matches.get(i))
            .map_or(0, |s| s.start);
        self.search_index = next_match_index(&self.search_matches, cur_byte, forward);
        self.jump_to_current_search_match();
        self.refresh_title();
    }

    fn jump_to_current_search_match(&mut self) {
        self.locating = None;
        self.search_rects.clear();
        let Some(active_idx) = self.search_index else {
            self.sync_overlays();
            if let Some(ref gpu) = self.gpu {
                gpu.window.request_redraw();
            }
            return;
        };
        let Some(active_span) = self.search_matches.get(active_idx).copied() else {
            return;
        };
        self.request_location(active_span, true);
    }

    fn request_location(&mut self, span: Span, highlight: bool) {
        self.locating = Some((span, highlight));
        if let Some(pager) = &self.pager {
            pager.locate(span, self.reader_height() as f32);
        }
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn apply_location(&mut self) {
        let Some((span, rects)) = self.pager.as_ref().and_then(worker::Worker::poll_location) else {
            return;
        };
        let Some((wanted, highlight)) = self.locating else { return };
        if wanted != span {
            return;
        }
        self.locating = None;
        if let Some(first_y) = rects.iter().map(|r| r.y).reduce(f32::min) {
            let padding = if highlight { 120.0 } else { 24.0 };
            self.scroll_y = (first_y - padding * self.geometry.1).max(0.0);
            self.target_scroll_y = self.scroll_y;
            self.last_scroll_tick = None;
        }
        if highlight {
            self.search_rects = rects.into_iter().map(|r| (r, true)).collect();
            self.sync_overlays();
        }
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn finish_drag(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, is_screenshot: bool) {
        let crop = DocRect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
        // Use `self.hits` delivered directly from the live Worker's measured Viewport so
        // selection highlight rectangles match rendered pixels with 0.0px Y-drift!
        let mut raw_spans = Vec::new();
        let mut rects = Vec::new();
        for hit in &self.hits {
            if hit.rect.intersects(crop) && !hit.span.is_empty() {
                raw_spans.push(hit.span);
                rects.push(hit.rect);
            }
        }
        let src: &str = &self.source;
        let mut spans: Vec<Span> = Vec::new();
        for sp in raw_spans {
            if let Some(last) = spans.last_mut() {
                if sp.start <= last.end {
                    last.end = last.end.max(sp.end);
                    continue;
                }
                if sp.start - last.end <= 4
                    && src
                        .get(last.end..sp.start)
                        .is_some_and(|gap| gap.chars().all(|c| c.is_whitespace() || "*_`~".contains(c)))
                {
                    last.end = sp.end;
                    continue;
                }
            }
            spans.push(sp);
        }
        let mut text = String::new();
        for (i, sp) in spans.iter().enumerate() {
            if let Some(slice) = src.get(sp.as_range()) {
                if i > 0 {
                    text.push('\n');
                }
                text.push_str(slice);
            }
        }

        self.selected_rects = rects;
        self.selected_text = text;
        self.selected_spans.clone_from(&spans);
        self.evidence_id = None;

        if is_screenshot && !spans.is_empty() {
            let (width, sf) = match &self.gpu {
                Some(g) => (g.config.width.max(1), g.window.scale_factor() as f32),
                None => return,
            };
            let mut vp = Viewport::new_configured(
                self.source.clone(),
                self.base_dir(),
                self.config.remote_images,
                self.layout_options(),
                None,
                width,
                sf,
            );
            let mut math = MathEngine::new();
            let full_span = spans
                .iter()
                .copied()
                .reduce(|a, b| a.union(b))
                .unwrap_or(Span::empty());
            let shot_rects = source_to_rects(&mut vp, full_span, &self.fonts, &mut math);
            let tight = shot_rects
                .iter()
                .copied()
                .fold(DocRect::default(), |a, b| a.union(b));
            if !tight.is_empty() {
                let elems = collect_elements_in_rect(&mut vp, tight, &self.fonts, &mut math);
                if let Ok(png) =
                    render_crop_with_palette(
                        &elems, tight, &self.fonts, &CropRenderOptions::default(), &self.palette,
                    )
                {
                    copy_bytes_to_clipboard(&png, "image/png");
                    self.status_flash = Some("截图未保存到本地".into());
                    if let (Some(dir), Ok(path)) = (excerpts_dir(), self.evidence_path()) {
                        let anchor = create_anchor(&path, &self.source, &spans);
                        let mut ex = TraceableExcerpt::new(anchor, tight, None, true);
                        if save_excerpt(&dir, &mut ex, Some(&png)).is_ok() {
                            self.evidence_id = None;
                            if let Err(err) = project::Project::find(std::path::Path::new(&path)) {
                                eprintln!("截图已保存，索引刷新失败：{err}");
                            }
                            self.status_flash = Some(format!("已保存截图 {} · E 回看", ex.id));
                        }
                    }
                }
            }
        } else if !self.selected_text.is_empty() {
            self.status_flash = Some(format!(
                "已选中 {} 字 (Ctrl+C 复制 · Ctrl+E 留证)",
                self.selected_text.chars().count()
            ));
        }
        self.refresh_title();
        self.sync_overlays();
        if let Some(ref gpu) = self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn base_dir(&self) -> Option<PathBuf> {
        self.file_path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    }

    fn reload_file(&mut self) {
        if let Some(page) = &self.lineage_page {
            self.request_lineage(page.request.clone());
        } else if self.file_path.is_some() {
            self.navigation += 1;
            self.loading_lineage = None;
            let source = load_markdown_source(self.file_path.as_ref());
            self.verified_source = false;
            self.source = source;
            self.reset_search_for_source();
            self.pager = None;
            self.pending = false;
            self.batch = None;
            self.doc_metrics = None;
            self.links.clear();
            self.skipped_frame = true;
            if let Some(ref gpu) = self.gpu {
                gpu.window.request_redraw();
            }
        }
    }

    fn open_document(&mut self, path: Option<PathBuf>, scroll_y: f32, anchor: Option<String>) {
        self.show_visit(Visit { path, scroll: scroll_y, ..Visit::default() }, anchor);
    }

    fn current_visit(&self) -> Visit {
        Visit {
            camera: self.canvas.as_ref().map(|c| c.saved()),
            path: self.file_path.clone(),
            snapshot: self.verified_source.then(|| self.source.clone()),
            page: self.lineage_page.clone(),
            scroll: self.scroll_y,
        }
    }

    fn request_lineage(&mut self, request: lineage::Request) {
        self.request_page(request, canvas::Destination::Open);
    }

    fn request_page(&mut self, request: lineage::Request, destination: canvas::Destination) {
        self.request_load(destination, "正在核对创作关系…", move || {
            lineage::Page::load(request)
                .map(|page| Loaded::Page(Arc::new(page)))
                .map_err(|e| e.to_string())
        });
    }

    fn request_load(
        &mut self,
        destination: canvas::Destination,
        message: &str,
        load: impl FnOnce() -> Result<Loaded, String> + Send + 'static,
    ) {
        if self.loading_lineage.is_some() {
            return;
        }
        self.loading_lineage = Some(destination);
        let proxy = self.proxy.clone();
        let generation = self.navigation;
        self.status_flash = Some(message.into());
        self.refresh_title();
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
        std::thread::spawn(move || {
            let result = load();
            let _ = proxy.send_event(UserEvent::LineageReady(generation, result));
        });
    }

    fn show_visit(&mut self, visit: Visit, anchor: Option<String>) {
        self.save_tree();
        self.playback.checkpoint(true);
        self.navigation += 1;
        self.loading_lineage = None;
        self.lineage_page = visit.page;
        self.canvas = self.lineage_page.as_ref()
            .and_then(|page| canvas::Canvas::restore(page, visit.camera, &self.playback, &self.proxy));
        self.mouse_down_pos = None;
        self.drag_start_doc = None;
        self.drag_current_doc = None;
        if self.canvas.is_some() {
            self.search_active = false;
        }
        self.file_path = visit.path;
        self.sync_reader_dock();
        let scroll_y = visit.scroll;
        self.verified_source = visit.snapshot.is_some();
        self.source = match &self.lineage_page {
            Some(page) => page.source.clone(),
            None => visit.snapshot.unwrap_or_else(|| load_markdown_source(self.file_path.as_ref())),
        };
        self.reset_search_for_source();
        self.pager = None;
        self.pending = false;
        self.batch = None;
        self.doc_metrics = None;
        self.links.clear();
        self.hits.clear();
        self.skipped_frame = true;
        self.scroll_y = scroll_y.max(0.0);
        self.target_scroll_y = self.scroll_y;
        self.last_scroll_tick = None;
        self.pending_anchor = anchor;
        if let Some(ref gpu) = self.gpu {
            gpu.window.set_title(&self.window_title());
            gpu.window.set_cursor(CursorIcon::Default);
            gpu.window.set_ime_allowed(
                self.canvas.as_ref().is_some_and(canvas::Canvas::gallery_search),
            );
            self.reader_cursor = CursorIcon::Default;
            gpu.window.request_redraw();
        }
    }

    fn jump_to_anchor(&mut self, anchor: &str) -> bool {
        let Some(span) = find_heading_span(&self.source, anchor) else {
            return false;
        };
        self.request_location(span, false);
        true
    }

    /// O(log L) binary-search hit-test against document-space `self.links` sorted by `rect.y`.
    fn hit_link_at(&self, doc_x: f32, doc_y: f32) -> Option<&LinkRegion> {
        if self.links.is_empty() {
            return None;
        }
        let idx = self.links.partition_point(|l| l.rect.y <= doc_y);
        for link in self.links[..idx].iter().rev() {
            if doc_y - link.rect.y > 160.0 {
                break;
            }
            let r = link.rect;
            if doc_x >= r.x && doc_x <= r.right() && doc_y >= r.y && doc_y <= r.bottom() {
                return Some(link);
            }
        }
        None
    }

    fn open_link(&mut self, raw_url: &str) {
        if let Some(page) = &self.lineage_page {
            if let Some(action) = page.action(raw_url) {
                self.request_lineage(action);
            }
            return;
        }
        let trimmed = raw_url.trim();
        if trimmed.is_empty() {
            return;
        }
        let (path_part, frag_part) = match trimmed.split_once('#') {
            Some((p, f)) => (p, Some(f.to_string()).filter(|s| !s.is_empty())),
            None => (trimmed, None),
        };

        // Same-document anchor jump: `#heading`
        if path_part.is_empty() {
            if let Some(anchor) = frag_part {
                self.history_back
                    .push(self.current_visit());
                self.history_forward.clear();
                self.jump_to_anchor(&anchor);
            }
            return;
        }

        // Local Markdown file link -> navigate in-place with history
        if let Some(local) = resolve_local_path(self.base_dir().as_deref(), path_part) {
            let is_md = local
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
            if is_md && !local.exists() {
                if let Some(from) = self.file_path.as_ref().and_then(|p| p.canonicalize().ok())
                    && let Ok(Some(project)) = project::Project::find(&from)
                    && let Ok(Some(found)) = project.follow(&from, path_part)
                    && found.is_file()
                {
                    self.history_back.push(self.current_visit());
                    self.history_forward.clear();
                    self.open_document(Some(found), 0.0, frag_part);
                    self.status_flash = Some("已循项目索引打开迁移后的文档".into());
                } else {
                    self.status_flash = Some("本地链接失效，未找到唯一来源".into());
                }
                self.refresh_title();
                return;
            }
            if is_md && local.is_file() {
                let canonical = local.canonicalize().unwrap_or(local);
                self.history_back
                    .push(self.current_visit());
                self.history_forward.clear();
                self.open_document(Some(canonical), 0.0, frag_part);
                return;
            }
            if local.exists() {
                let _ = Command::new("xdg-open").arg(local).spawn();
                return;
            }
        }

        // Fallback: external URL or system handler via xdg-open
        let _ = Command::new("xdg-open").arg(trimmed).spawn();
    }

    fn go_back(&mut self) {
        if let Some(visit) = self.history_back.pop() {
            self.history_forward.push(self.current_visit());
            self.restore(visit);
        }
    }

    fn go_forward(&mut self) {
        if let Some(visit) = self.history_forward.pop() {
            self.history_back.push(self.current_visit());
            self.restore(visit);
        }
    }

    fn restore(&mut self, visit: Visit) {
        // Anchor hops may reuse the layout only for the same revision.
        let same_source = match visit.snapshot.as_deref() {
            Some(source) => std::ptr::eq(source, &*self.source),
            None => !self.verified_source,
        };
        if same_source && self.lineage_page.is_none() && visit.page.is_none() && visit.path == self.file_path {
            self.navigation += 1;
            self.loading_lineage = None;
            self.scroll_y = visit.scroll;
            self.target_scroll_y = self.scroll_y;
            self.clamp_scroll();
            if let Some(ref gpu) = self.gpu {
                gpu.window.request_redraw();
            }
        } else {
            self.show_visit(visit, None);
        }
    }

    fn scroll_by(&mut self, delta_px: f32) {
        self.scroll_by_smooth(delta_px, false);
    }

    fn scroll_by_smooth(&mut self, delta_px: f32, smooth: bool) {
        let vh = self.reader_height() as f32;
        let max_scroll = self
            .doc_metrics
            .map_or(f32::MAX, |(total_height, _)| (total_height - vh).max(0.0));
        if smooth {
            self.target_scroll_y = (self.target_scroll_y + delta_px).clamp(0.0, max_scroll);
            self.last_scroll_tick.get_or_insert_with(Instant::now);
            if let Some(ref gpu) = self.gpu {
                gpu.window.request_redraw();
            }
        } else {
            let old = self.scroll_y;
            self.scroll_y = (self.scroll_y + delta_px).clamp(0.0, max_scroll);
            self.target_scroll_y = self.scroll_y;
            self.last_scroll_tick = None;
            if (self.scroll_y - old).abs() > 0.001 || self.batch.is_none() {
                if let Some(ref gpu) = self.gpu {
                    gpu.window.request_redraw();
                }
            }
        }
    }

    /// Advance exponential scroll easing: `y(t + dt) = target + (y - target) * exp(-lambda * dt)`.
    /// Returns `true` if another animation frame is needed.
    fn step_smooth_scroll(&mut self) -> bool {
        let diff = self.target_scroll_y - self.scroll_y;
        if diff.abs() < 0.5 {
            if diff != 0.0 {
                self.scroll_y = self.target_scroll_y;
            }
            self.last_scroll_tick = None;
            return false;
        }
        let now = Instant::now();
        let dt = self
            .last_scroll_tick
            .replace(now)
            .map_or(1.0 / 60.0, |t| now.duration_since(t).as_secs_f32().min(0.05));
        const LAMBDA: f32 = 20.0;
        let decay = (-LAMBDA * dt).exp();
        self.scroll_y = self.target_scroll_y - diff * decay;
        true
    }

    fn clamp_scroll(&mut self) {
        let vh = self.reader_height() as f32;
        let max_scroll = self
            .doc_metrics
            .map_or(0.0, |(total_height, _)| (total_height - vh).max(0.0));
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
        self.target_scroll_y = self.target_scroll_y.clamp(0.0, max_scroll);
    }

    fn ensure_layout(&mut self) -> bool {
        if self.canvas.is_some() { return false; }
        if self.gpu.is_none() {
            return false;
        }
        if let Some(anchor) = self.pending_anchor.take() {
            self.jump_to_anchor(&anchor);
        }
        let Some(ref gpu) = self.gpu else {
            return false;
        };
        let width = gpu.config.width.max(1);
        let sf = gpu.window.scale_factor() as f32;
        let vh = self.reader_height() as f32;
        if self.pager.is_none() || self.geometry != (width, sf) {
            self.geometry = (width, sf);
            self.pending = false;
            let proxy = self.proxy.clone();
            let img_proxy = self.proxy.clone();
            self.pager = Some(worker::Worker::new_configured(
                self.source.clone(),
                self.base_dir(),
                self.config.remote_images,
                self.layout_options(),
                width,
                sf,
                self.fonts.clone(),
                move || {
                    let _ = proxy.send_event(UserEvent::LayoutReady);
                },
                Some(Arc::new(move || {
                    let _ = img_proxy.send_event(UserEvent::ImageReady);
                })),
            ));
            if let Some((span, _)) = self.locating {
                self.pager.as_ref().unwrap().locate(span, vh);
            }
            self.batch = None;
            self.doc_metrics = None;
            self.links.clear();
            self.skipped_frame = true;
        }
        let mut needs_redraw = false;
        let worker = self.pager.as_ref().unwrap();
        if let Some(result) = worker.poll() {
            self.pending = false;
            // During a drag the pointer, rather than the old text anchor, owns
            // the viewport even if measuring a new chunk changed its height.
            let next = self.scroll_drag.and_then(|grab| {
                Scrollbar::new(width, vh as u32, result.total_height, sf, 0.)
                    .map(|bar| bar.scroll_at(grab, self.cursor_pos.1))
            }).unwrap_or_else(|| result.scroll + (self.scroll_y - result.requested));
            let stale = next < result.lo - 0.5
                || (next + vh > result.hi + 0.5 && result.hi < result.total_height - 0.5);
            if stale {
                // Keep GPU atlas rows in sync even when discarding a stale scene.
                let mut need_full = self.batch.is_none();
                match &result.atlas_upload {
                    AtlasUpload::None => {}
                    AtlasUpload::Rows {
                        atlas_gen,
                        replaces_gen,
                        y0,
                        y1,
                        pixels,
                    } => {
                        if *atlas_gen == self.gpu_atlas_gen || *replaces_gen {
                            if let Some(ref mut b) = self.batch {
                                if b.upload_rows(&gpu.queue, *y0, *y1, pixels) {
                                    self.gpu_atlas_gen = *atlas_gen;
                                } else {
                                    need_full = true;
                                }
                            } else {
                                need_full = true;
                            }
                        } else {
                            need_full = true;
                        }
                    }
                    AtlasUpload::FullPages { .. } => {
                        need_full = true;
                    }
                }
                worker.request(if self.scroll_drag.is_some() { next } else { self.scroll_y }, vh, need_full);
                self.pending = true;
                return false;
            }

            let had_batch = self.batch.is_some();
            // Keep the animation target in the same coordinate system when
            // lazy measurement moves the anchor or clamps a jump at EOF.
            let remaining = self.target_scroll_y - self.scroll_y;
            let max_scroll = (result.total_height - vh).max(0.0);
            self.scroll_y = next.clamp(0.0, max_scroll);
            self.target_scroll_y = (self.scroll_y + remaining).clamp(0.0, max_scroll);
            self.covered = (result.lo, result.hi);
            self.doc_metrics = Some((result.total_height, result.scale_factor));

            match result.atlas_upload {
                AtlasUpload::None => {
                    if let Some(ref mut b) = self.batch {
                        if !b.replace_prepared(&gpu.device, &gpu.queue, &result.quads, result.cull) {
                            worker.request(self.scroll_y, vh, true);
                            self.pending = true;
                            return false;
                        }
                    } else {
                        worker.request(self.scroll_y, vh, true);
                        self.pending = true;
                        return false;
                    }
                }
                AtlasUpload::Rows {
                    atlas_gen,
                    replaces_gen,
                    y0,
                    y1,
                    pixels,
                } => {
                    let ok = (atlas_gen == self.gpu_atlas_gen || replaces_gen)
                        && self.batch.as_mut().is_some_and(|b| {
                            b.upload_rows(&gpu.queue, y0, y1, &pixels)
                                && b.replace_prepared(
                                    &gpu.device,
                                    &gpu.queue,
                                    &result.quads,
                                    result.cull,
                                )
                        });
                    if ok {
                        self.gpu_atlas_gen = atlas_gen;
                    } else {
                        worker.request(self.scroll_y, vh, true);
                        self.pending = true;
                        return false;
                    }
                }
                AtlasUpload::FullPages {
                    atlas_gen,
                    pages,
                    used_rows,
                } => {
                    self.batch = Some(batch::Batch::new_prepared(
                        &gpu.device,
                        &gpu.queue,
                        gpu.config.format,
                        &pages,
                        &used_rows,
                        &result.quads,
                        result.cull,
                    ));
                    self.gpu_atlas_gen = atlas_gen;
                }
            }

            if let Some(ref mut b) = self.batch {
                b.set_palette(self.palette);
                b.set_images(&gpu.device, &gpu.queue, result.images);
            }
            self.links = result.links;
            self.hits = result.hits;
            if self.lineage_page.is_none() && self.file_path.as_ref()
                .and_then(|p| p.extension()?.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("md") || s.eq_ignore_ascii_case("markdown"))
            {
                self.cues.layout(&self.source, &self.hits, &self.fonts);
            }
            self.sync_overlays();
            // A late photo can fit the row set by its neighbor without moving
            // a single line. Repaint when its layout actually reaches the GPU.
            needs_redraw = !had_batch
                || self.applied_image_revision != result.image_revision
                || self.skipped_frame
                || !self.last_presented_scroll.is_finite()
                || (self.scroll_y - self.last_presented_scroll).abs() > 0.1
                || (result.total_height - self.last_presented_total).abs() > 1.0;
            self.applied_image_revision = result.image_revision;
        }

        let (lo, hi) = self.covered;
        if !self.pending
            && self.doc_metrics.is_none_or(|(total_h, _)| {
                (lo > 0. && self.scroll_y < lo + vh * 0.45)
                    || (hi < total_h - 0.5 && self.scroll_y + vh * 1.45 > hi)
            })
        {
            self.pager
                .as_ref()
                .unwrap()
                .request(self.scroll_y, vh, self.batch.is_none());
            self.pending = true;
        }
        needs_redraw
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        use winit::event_loop::ControlFlow;
        if let Some(deadline) = self.save_tree_at {
            if deadline > Instant::now() {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
                return;
            }
            self.save_tree();
        }
        event_loop.set_control_flow(ControlFlow::Wait);
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.save_tree();
        // Release GPU resources and Window while the Wayland/X11 event loop is still alive
        // so wgpu::Surface / Vulkan never tears down after wl_display disconnects.
        self.playback.checkpoint(true);
        self.playback.stop();
        self.finish_project_visits();
        self.reader_dock = None;
        self.canvas = None;
        self.search_worker = None;
        self.pager = None;
        self.batch = None;
        self.gpu = None;
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        if matches!(event, UserEvent::PlaybackFrame { .. }) {
            self.playback.checkpoint(false);
        }
        match event {
            UserEvent::PlaybackFrame { clock_changed: false } if self.background_playback() => {}
            UserEvent::MediaReady | UserEvent::PlaybackFrame { .. } => {
                if let Some(gpu) = &self.gpu && (self.canvas.is_some() || self.reader_dock.is_some()) {
                    gpu.window.request_redraw();
                }
            }
            UserEvent::ReviewReady(ticket, result) => self.review_ready(ticket, result),
            UserEvent::LineageReady(generation, result) => {
                if generation != self.navigation {
                    return;
                }
                let Some(destination) = self.loading_lineage.take() else {
                    return;
                };
                match result {
                    Ok(Loaded::Markdown(path, source)) => {
                        // Record the current branch only after verification succeeds.
                        // Render those exact bytes without reopening the path.
                        self.history_back.push(self.current_visit());
                        self.history_forward.clear();
                        let visit = Visit {
                            path: Some(path),
                            snapshot: Some(source),
                            ..Visit::default()
                        };
                        self.show_visit(visit, None);
                    }
                    Ok(Loaded::Page(page)) => {
                        if !matches!(destination, canvas::Destination::Open) {
                            self.arrive(destination, page);
                            return;
                        }
                        if self.show_proof_in_place(&page) {
                            return;
                        }
                        let refresh = self
                            .lineage_page
                            .as_ref()
                            .is_some_and(|old| old.request == page.request);
                        if !refresh {
                            self.history_back.push(self.current_visit());
                            self.history_forward.clear();
                        }
                        let scroll = if refresh { self.scroll_y } else { 0.0 };
                        let (camera, inspect) = if refresh {
                            self.canvas
                                .as_ref()
                                .map(|c| {
                                    let (state, request) = c.for_refresh();
                                    (Some(state), request)
                                })
                                .unwrap_or_default()
                        } else {
                            (self.recall_tree(&page), None)
                        };
                        let play = page.start_cue && !refresh;
                        self.show_visit(Visit { camera, page: Some(page), scroll, ..Visit::default() }, None);
                        if play {
                            self.play_reader_cue();
                        } else if let Some(request) = inspect {
                            self.inspect_work(request);
                        }
                    }
                    Err(err) => {
                        self.status_flash = Some(err);
                        self.refresh_title();
                        if let Some(gpu) = &self.gpu {
                            gpu.window.request_redraw();
                        }
                    }
                }
            }
            UserEvent::LayoutReady => {
                self.apply_location();
                if self.ensure_layout() {
                    if let Some(ref gpu) = self.gpu {
                        gpu.window.request_redraw();
                    }
                }
            }
            UserEvent::ImageReady => {
                if let Some(pager) = &self.pager {
                    pager.request(self.scroll_y, self.reader_height() as f32, false);
                    self.pending = true;
                }
            }
            UserEvent::SearchReady => {
                self.apply_search_result();
            }
        }
    }
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let title = self.window_title();
        let attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(960.0, 820.0));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create window"),
        );
        self.gpu = Some(GpuState::new(window));
        if let Some(ref gpu) = self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        self.tree_input(&event);
        if self.playback_key(&event) || self.scrollbar_event(&event) || self.reader_dock_event(&event) {
            return;
        }
        if self.canvas.is_some() && self.canvas_event(event_loop, &event) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::Resized(size) => {
                if let Some(ref mut gpu) = self.gpu {
                    gpu.resize(size.width, size.height);
                    gpu.window.request_redraw();
                    self.clamp_scroll();
                }
            }

            WindowEvent::ScaleFactorChanged { .. } => {
                self.doc_metrics = None;
                if let Some(ref gpu) = self.gpu {
                    gpu.window.request_redraw();
                }
            }

            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods;
            }

            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x as f32, position.y as f32);
                if self.drag_start_doc.is_some() {
                    self.drag_current_doc =
                        Some((self.cursor_pos.0, self.cursor_pos.1 + self.scroll_y));
                    self.sync_overlays();
                    if let Some(ref gpu) = self.gpu {
                        gpu.window.request_redraw();
                    }
                } else {
                    self.update_hover_cursor();
                }
            }

            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => {
                    self.mouse_down_pos = Some(self.cursor_pos);
                    let doc_pt = (self.cursor_pos.0, self.cursor_pos.1 + self.scroll_y);
                    self.drag_start_doc = Some(doc_pt);
                    self.drag_current_doc = Some(doc_pt);
                    self.drag_is_screenshot = self.modifiers.state().shift_key();
                }
                (MouseButton::Left, ElementState::Released) => {
                    let start_doc = self.drag_start_doc.take();
                    let end_doc = self.drag_current_doc.take();
                    let is_shot = self.drag_is_screenshot;
                    self.drag_is_screenshot = false;
                    if let Some((dx0, dy0)) = self.mouse_down_pos.take() {
                        let dist_sq = (self.cursor_pos.0 - dx0).powi(2)
                            + (self.cursor_pos.1 - dy0).powi(2);
                        if dist_sq <= 36.0 {
                            self.selected_rects.clear();
                            self.selected_text.clear();
                            self.selected_spans.clear();
                            self.evidence_id = None;
                            self.search_rects.clear();
                            self.status_flash = None;
                            self.refresh_title();
                            self.sync_overlays();
                            let doc_x = self.cursor_pos.0;
                            let doc_y = self.cursor_pos.1 + self.scroll_y;
                            if let Some(at) = self.hit_cue(doc_x, doc_y)
                                && let Some(path) = self.file_path.as_ref().and_then(|p| std::path::absolute(p).ok())
                            {
                                self.request_lineage(lineage::Request::Cue {
                                    path: path.display().to_string(),
                                    hash: blake3::hash(self.source.as_bytes()).to_hex().to_string(),
                                    at,
                                });
                            } else if let Some(url) =
                                self.hit_link_at(doc_x, doc_y).map(|l| l.url.clone())
                            {
                                self.open_link(&url);
                            } else if let Some(ref gpu) = self.gpu {
                                gpu.window.request_redraw();
                            }
                        } else if let (Some((x0, y0)), Some((x1, y1))) = (start_doc, end_doc) {
                            self.finish_drag(x0, y0, x1, y1, is_shot);
                        }
                    }
                }
                (MouseButton::Back, ElementState::Pressed) => self.go_back(),
                (MouseButton::Forward, ElementState::Pressed) => self.go_forward(),
                _ => {}
            },

            WindowEvent::MouseWheel { delta, .. } => {
                let sf = self
                    .gpu
                    .as_ref()
                    .map_or(1.0, |g| g.window.scale_factor() as f32);
                match delta {
                    MouseScrollDelta::LineDelta(_, y) => {
                        self.scroll_by_smooth(-y * 64.0 * sf, true);
                    }
                    MouseScrollDelta::PixelDelta(pos) => {
                        self.scroll_by(-pos.y as f32);
                    }
                }
            }

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                let vh = self.reader_height() as f32;
                let sf = self
                    .gpu
                    .as_ref()
                    .map_or(1.0, |g| g.window.scale_factor() as f32);
                let alt = self.modifiers.state().alt_key();
                let ctrl = self.modifiers.state().control_key();
                let shift = self.modifiers.state().shift_key();

                // Active Ctrl+F search input mode
                if self.search_active {
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) => {
                            self.search_active = false;
                            self.locating = None;
                            self.search_query.clear();
                            self.search_matches.clear();
                            self.search_index = None;
                            self.search_rects.clear();
                            if let Some(ref worker) = self.search_worker {
                                self.search_generation = worker.cancel();
                                self.search_doc_id = worker.current_doc_id();
                            }
                            self.refresh_title();
                            self.sync_overlays();
                            if let Some(ref gpu) = self.gpu {
                                gpu.window.request_redraw();
                            }
                            return;
                        }
                        Key::Named(NamedKey::Enter) => {
                            self.step_search(!shift);
                            return;
                        }
                        Key::Named(NamedKey::Backspace) => {
                            self.search_query.pop();
                            self.run_search();
                            return;
                        }
                        Key::Character(c) if !ctrl && !alt => {
                            self.search_query.push_str(c.as_str());
                            self.run_search();
                            return;
                        }
                        Key::Named(NamedKey::Space) => {
                            self.search_query.push(' ');
                            self.run_search();
                            return;
                        }
                        _ => {}
                    }
                }

                // Global Ctrl shortcuts
                if ctrl {
                    match &event.logical_key {
                        Key::Character(c) if c.eq_ignore_ascii_case("f") => {
                            self.search_active = true;
                            self.refresh_title();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("e") => {
                            if !event.repeat { self.evidence_action(true); }
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("c") => {
                            if !self.selected_text.is_empty() {
                                copy_bytes_to_clipboard(self.selected_text.as_bytes(), "text/plain;charset=utf-8");
                                self.status_flash = Some("已复制选中文本".to_string());
                                self.refresh_title();
                            }
                            return;
                        }
                        Key::Character(c) if c == "=" || c == "+" => {
                            self.set_zoom(self.config.zoom + 0.1);
                            return;
                        }
                        Key::Character(c) if c == "-" || c == "_" => {
                            self.set_zoom(self.config.zoom - 0.1);
                            return;
                        }
                        Key::Character(c) if c == "0" => {
                            self.set_zoom(1.0);
                            return;
                        }
                        _ => {}
                    }
                }

                match &event.logical_key {
                    Key::Named(NamedKey::Escape)
                        if !self.history_back.is_empty()
                            && (self.reader_dock.is_some()
                                || self.lineage_page.as_ref().is_some_and(|page| {
                                    matches!(
                                        page.request,
                                        lineage::Request::Proof(_)
                                            | lineage::Request::Proofs(_)
                                            | lineage::Request::Slice(_)
                                            | lineage::Request::Materials(_)
                                    )
                                })) =>
                    {
                        self.go_back()
                    }
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Named(NamedKey::ArrowLeft) if alt => self.go_back(),
                    Key::Named(NamedKey::ArrowRight) if alt => self.go_forward(),
                    Key::Named(NamedKey::Backspace) => self.go_back(),
                    Key::Named(NamedKey::ArrowDown) => self.scroll_by_smooth(64.0 * sf, true),
                    Key::Named(NamedKey::ArrowUp) => self.scroll_by_smooth(-64.0 * sf, true),
                    Key::Named(NamedKey::PageDown) | Key::Named(NamedKey::Space) => {
                        self.scroll_by_smooth(vh * 0.85, true)
                    }
                    Key::Named(NamedKey::PageUp) => self.scroll_by_smooth(-vh * 0.85, true),
                    Key::Named(NamedKey::Home) => {
                        self.scroll_y = 0.0;
                        self.target_scroll_y = 0.0;
                        self.last_scroll_tick = None;
                        if let Some(ref gpu) = self.gpu {
                            gpu.window.request_redraw();
                        }
                    }
                    Key::Named(NamedKey::End) => {
                        self.scroll_y = f32::MAX;
                        self.target_scroll_y = f32::MAX;
                        self.last_scroll_tick = None;
                        self.clamp_scroll();
                        if let Some(ref gpu) = self.gpu {
                            gpu.window.request_redraw();
                        }
                    }
                    Key::Character(c) if c == "/" => {
                        self.search_active = true;
                        self.refresh_title();
                    }
                    Key::Character(c) if !ctrl && !alt && !event.repeat && c.eq_ignore_ascii_case("g") => self.reader_tree(),
                    Key::Character(c) if !ctrl && !alt && !event.repeat && c.eq_ignore_ascii_case("p") => self.open_overview(),
                    Key::Character(c) if !ctrl && !alt && !event.repeat && c.eq_ignore_ascii_case("c") => self.open_canvas(),
                    Key::Character(c) if !ctrl && !alt && !event.repeat && c.eq_ignore_ascii_case("l") => {
                        if let Some(page) = &self.lineage_page {
                            self.request_lineage(page.request.clone());
                        } else if let Some(path) = &self.file_path
                            && let Ok(path) = std::path::absolute(path)
                        {
                            self.request_lineage(lineage::Request::Work(path.display().to_string()));
                        }
                    }
                    Key::Character(c) if !ctrl && !alt && c.eq_ignore_ascii_case("e") => self.evidence_action(false),
                    Key::Character(c) if c == "n" => self.step_search(true),
                    Key::Character(c) if c == "N" => self.step_search(false),
                    Key::Character(c) if c == "t" || c == "T" => self.cycle_theme(),
                    Key::Character(c) if c == "f" || c == "F" => self.cycle_font_style(),
                    Key::Character(c) if c == "b" || c == "B" => self.cycle_body_weight(),
                    Key::Character(c) if c == "w" || c == "W" => self.cycle_width(),
                    Key::Character(c) if c == "q" => event_loop.exit(),
                    Key::Character(c) if c == "j" => self.scroll_by_smooth(64.0 * sf, true),
                    Key::Character(c) if c == "k" => self.scroll_by_smooth(-64.0 * sf, true),
                    Key::Character(c) if c == "r" => self.reload_file(),
                    _ => {}
                }
            }

            WindowEvent::RedrawRequested => {
                let animating = self.step_smooth_scroll();
                self.ensure_layout();
                let (width, height) = match &self.gpu {
                    Some(g) => (g.config.width, self.reader_height()),
                    None => return,
                };
                if width == 0 || height == 0 {
                    return;
                }
                let bar = self.reader_bar();
                if let (Some(gpu), Some(batch), Some((total_height, _))) =
                    (&mut self.gpu, &mut self.batch, self.doc_metrics)
                {
                    let (lo, hi) = self.covered;
                    let waiting = self.scroll_y < lo - 0.5
                        || (self.scroll_y + height as f32 > hi + 0.5 && hi < total_height - 0.5);
                    let visible = if waiting {
                        self.skipped_frame = true;
                        if self.scroll_drag.is_none() || hi - lo < height as f32 {
                            return;
                        }
                        // Scroll as far as the prepared pages allow while the
                        // worker catches up. Never expose an unlaid-out gap.
                        self.scroll_y.clamp(lo, (hi - height as f32).max(lo))
                    } else {
                        self.scroll_y
                    };
                    let dock = self.reader_dock.as_mut().and_then(|d| {
                        d.render(gpu, height, &self.fonts, self.palette).map(|b| (height, b))
                    });
                    match gpu.present(batch, visible, bar, dock) {
                        Ok(()) => {
                            self.skipped_frame = waiting;
                            self.last_presented_scroll = visible;
                            self.last_presented_total = total_height;
                            if animating {
                                gpu.window.request_redraw();
                            }
                        }
                        Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                            let size = gpu.window.inner_size();
                            gpu.resize(size.width, size.height);
                            gpu.window.request_redraw();
                        }
                        Err(wgpu::SurfaceError::Timeout | wgpu::SurfaceError::Other) => {}
                        Err(wgpu::SurfaceError::OutOfMemory) => event_loop.exit(),
                    }
                }
            }

            _ => {}
        }
    }
}

fn excerpts_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("moheng").join("excerpts"));
        }
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".local").join("share").join("moheng").join("excerpts"))
}

fn copy_bytes_to_clipboard(data: &[u8], mime: &str) {
    let try_cmd = |prog: &str, args: &[&str]| -> bool {
        let Ok(mut child) = Command::new(prog)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(data);
        }
        true
    };
    if !try_cmd("wl-copy", &["--type", mime]) {
        let _ = try_cmd("xclip", &["-selection", "clipboard", "-t", mime]);
    }
}

fn load_markdown_source(path: Option<&PathBuf>) -> Source {
    match path {
        Some(p) => match Source::open(p) {
            Ok(content) => content,
            Err(err) => format!(
                "# 无法读取文件\n\n路径：`{}`\n\n错误：`{err}`\n",
                p.display()
            )
            .into(),
        },
        None => DEMO_MARKDOWN.to_string().into(),
    }
}

fn parse_arg_path(raw: String) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("file://") {
        let stripped = rest.strip_prefix("localhost").unwrap_or(rest);
        let bytes = stripped.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if let (Some(hi), Some(lo)) = (
                    (bytes[i + 1] as char).to_digit(16),
                    (bytes[i + 2] as char).to_digit(16),
                ) {
                    out.push(((hi << 4) | lo) as u8);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        if let Ok(decoded) = String::from_utf8(out) {
            return PathBuf::from(decoded);
        }
    }
    PathBuf::from(raw)
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|op| {
        (op.starts_with("--lineage") && op != "--lineage-view")
            || op == "--identity"
            || ((op == "--overview" || op == "--decisions") && args.iter().any(|s| s == "--json"))
    }) {
        if let Err(err) = lineage::run(&args) {
            eprintln!("{err}");
            std::process::exit(1);
        }
        return;
    }
    if matches!(args.first().map(String::as_str), Some("--index" | "--related" | "--search")) {
        if let Err(err) = project::run(&args) { eprintln!("{err}"); std::process::exit(1); }
        return;
    }
    if matches!(args.first().map(String::as_str), Some("--evidence" | "--trace" | "--capture")) {
        if let Err(err) = evidence::run(&args) {
            eprintln!("{err}");
            std::process::exit(1);
        }
        return;
    }
    let mut initial_page = None;
    let (file_path, evidence) = match args.as_slice() {
        [op, subject] if op == "--decisions" => {
            let selection = lineage::decisions::Selection {
                path: subject.clone(),
                file_id: None,
                revision: None,
            };
            match lineage::Page::load(lineage::Request::Decisions(selection)) {
                Ok(page) => initial_page = Some(Arc::new(page)),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
            (None, None)
        }
        [op, ..] if op == "--decisions" => {
            eprintln!("用法：moheng --decisions 作品画面或说明 [--json]");
            std::process::exit(1);
        }
        [op, subject, rest @ ..] if ((op == "--lineage-view" || op == "--overview") && rest.is_empty())
            || (op == "--canvas" && (rest.is_empty() || matches!(rest, [flag, _] if flag == "--fragment"))) => {
            let request = if op == "--overview" {
                lineage::Request::Overview(subject.clone())
            } else if op == "--canvas" {
                lineage::Request::Canvas(lineage::Focus {
                    fragment: rest.get(1).cloned(),
                    ..lineage::Focus::new(subject.clone())
                })
            } else {
                lineage::Request::Work(subject.clone())
            };
            match lineage::Page::load(request) {
                Ok(page) => initial_page = Some(Arc::new(page)),
                Err(e) => { eprintln!("{e}"); std::process::exit(1); }
            }
            (None, None)
        }
        [op, ..] if op == "--overview" => {
            eprintln!("用法：moheng --overview 项目 [--json]");
            std::process::exit(1);
        }
        [op, ..] if op == "--canvas" => {
            eprintln!("用法：moheng --canvas 项目或成果 [--fragment 片段编号]");
            std::process::exit(1);
        }
        [op, ..] if op == "--lineage-view" => {
            eprintln!("用法：moheng --lineage-view 成果");
            std::process::exit(1);
        }
        [op, id] if op == "--goto" => {
            match evidence::auto_path(id) {
                Ok(path) => (Some(path),Some(id)),
                Err(err) => { eprintln!("{err}"); std::process::exit(1); }
            }
        }
        [op, id, file] if op == "--goto" => {
            let path = parse_arg_path(file.clone());
            if !path.is_file() {
                eprintln!("请指定可读的本地文件");
                std::process::exit(1);
            }
            (Some(path), Some(id))
        }
        [op, ..] if op == "--goto" => {
            eprintln!("用法：moheng --goto 编号 [文件]");
            std::process::exit(1);
        }
        _ => (args.first().cloned().map(parse_arg_path), None),
    };
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .expect("failed to create event loop");
    let proxy = event_loop.create_proxy();
    let mut app = App::new(file_path, proxy);
    if let Some(page) = initial_page {
        app.show_visit(Visit { page: Some(page), ..Visit::default() }, None);
    } else {
        app.sync_reader_dock();
    }
    if let Some(id) = evidence {
        if let Err(err) = app.goto_evidence(id) {
            eprintln!("{err}");
            std::process::exit(1);
        }
    }
    event_loop.run_app(&mut app).expect("event loop error");
}

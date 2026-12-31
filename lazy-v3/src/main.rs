//! Moheng (墨衡) — Native winit + wgpu Markdown reader powered by RaTeX 0.1.15.

mod atlas;
mod batch;
mod chunks;
mod contract;
mod culling;
mod fonts;
mod layout;
mod markdown;
mod math;
mod scene;
mod theme;
mod viewport;

use std::path::PathBuf;
use std::sync::Arc;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

use crate::fonts::FontSet;
use crate::layout::CachedLayout;
use crate::markdown::DEMO_MARKDOWN;
use crate::math::MathEngine;
struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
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
        // Match tiny-skia coverage blending in display-encoded space when supported.
        let unorm = config.format.remove_srgb_suffix();
        if surface.get_capabilities(&adapter).formats.contains(&unorm) {
            config.format = unorm;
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
        batch: &batch::Batch,
        layout: &CachedLayout,
        scroll: f32,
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

        batch.draw(
            &self.device,
            &self.queue,
            &mut encoder,
            &view,
            self.config.width,
            self.config.height,
            scroll,
            layout.total_height,
            layout.scale_factor,
        );
        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
        Ok(())
    }
}

struct App {
    file_path: Option<PathBuf>,
    source: String,
    pager: Option<viewport::Viewport>,
    covered: (f32, f32),
    fonts: FontSet,
    math: MathEngine,
    atlas: atlas::Atlas,
    batch: Option<batch::Batch>,
    cached_layout: Option<CachedLayout>,
    gpu: Option<GpuState>,
    scroll_y: f32,
}

impl App {
    fn new(file_path: Option<PathBuf>) -> Self {
        let source = load_markdown_source(file_path.as_ref());

        let fonts = FontSet::load();
        Self {
            file_path,
            source,
            pager: None,
            covered: (0., 0.),
            fonts,
            math: MathEngine::new(),
            atlas: atlas::Atlas::new(),
            batch: None,
            cached_layout: None,
            gpu: None,
            scroll_y: 0.0,
        }
    }

    fn reload_file(&mut self) {
        if self.file_path.is_some() {
            let source = load_markdown_source(self.file_path.as_ref());
            self.source = source;
            self.pager = None;
            self.math.clear();
            self.batch = None;
            self.cached_layout = None;
            if let Some(ref gpu) = self.gpu {
                gpu.window.request_redraw();
            }
        }
    }

    fn scroll_by(&mut self, delta_px: f32) {
        self.scroll_y += delta_px;
        self.clamp_scroll();
        if let Some(ref gpu) = self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn clamp_scroll(&mut self) {
        let vh = self.gpu.as_ref().map_or(720.0, |g| g.config.height as f32);
        let max_scroll = self
            .cached_layout
            .as_ref()
            .map_or(0.0, |l| (l.total_height - vh).max(0.0));
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
    }

    fn ensure_layout(&mut self) {
        let Some(ref gpu) = self.gpu else {
            return;
        };
        let width = gpu.config.width.max(1);
        let sf = gpu.window.scale_factor() as f32;
        let stale = self
            .cached_layout
            .as_ref()
            .is_none_or(|l| l.viewport_w != width || (l.scale_factor - sf).abs() > 0.001);
        let vh = gpu.config.height as f32;
        if stale {
            let source = self
                .pager
                .take()
                .map(|v| v.into_source())
                .unwrap_or_else(|| std::mem::take(&mut self.source));
            self.pager = Some(viewport::Viewport::new(source, width, sf));
        }
        let (lo, hi) = self.covered;
        let margin = vh * 0.35;
        if stale
            || (lo > 0. && self.scroll_y < lo + margin)
            || (hi < self.cached_layout.as_ref().unwrap().total_height - 0.5
                && self.scroll_y + vh + margin > hi)
        {
            self.math.clear();
            let (layout, a, b) = self.pager.as_mut().unwrap().window(
                &mut self.scroll_y,
                vh,
                &self.fonts,
                &mut self.math,
            );
            self.covered = (a, b);

            if stale {
                self.atlas = atlas::Atlas::new();
            }
            let mut y = self.atlas.rows().0;
            let mut quads = scene::build(&layout, &self.fonts, sf, &mut self.atlas);
            if self.atlas.pages.len() > 1 {
                // Compact the live working set before adding extra GPU layers.
                self.atlas = atlas::Atlas::new();
                y = 0;
                quads = scene::build(&layout, &self.fonts, sf, &mut self.atlas);
            }
            let pages = &self.atlas.pages;
            if !(pages.len() == 1
                && self.batch.as_mut().is_some_and(|b| {
                    b.replace(
                        &gpu.device,
                        &gpu.queue,
                        &pages[0],
                        (y, self.atlas.rows().1),
                        &quads,
                    )
                }))
            {
                self.batch = Some(batch::Batch::new(
                    &gpu.device,
                    &gpu.queue,
                    gpu.config.format,
                    pages,
                    &quads,
                ));
            }
            self.cached_layout = Some(layout);
            self.clamp_scroll();
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let title = match &self.file_path {
            Some(path) => format!(
                "墨衡 · {}",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Markdown")
            ),
            None => "墨衡 · Moheng".to_string(),
        };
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
                self.cached_layout = None;
                if let Some(ref gpu) = self.gpu {
                    gpu.window.request_redraw();
                }
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let sf = self
                    .gpu
                    .as_ref()
                    .map_or(1.0, |g| g.window.scale_factor() as f32);
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y * 54.0 * sf,
                    MouseScrollDelta::PixelDelta(pos) => -pos.y as f32,
                };
                self.scroll_by(dy);
            }

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                let vh = self.gpu.as_ref().map_or(720.0, |g| g.config.height as f32);
                let sf = self
                    .gpu
                    .as_ref()
                    .map_or(1.0, |g| g.window.scale_factor() as f32);
                match &event.logical_key {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Named(NamedKey::ArrowDown) => self.scroll_by(64.0 * sf),
                    Key::Named(NamedKey::ArrowUp) => self.scroll_by(-64.0 * sf),
                    Key::Named(NamedKey::PageDown) | Key::Named(NamedKey::Space) => {
                        self.scroll_by(vh * 0.85)
                    }
                    Key::Named(NamedKey::PageUp) => self.scroll_by(-vh * 0.85),
                    Key::Named(NamedKey::Home) => {
                        self.scroll_y = 0.0;
                        if let Some(ref gpu) = self.gpu {
                            gpu.window.request_redraw();
                        }
                    }
                    Key::Named(NamedKey::End) => {
                        self.scroll_y = f32::MAX;
                        self.clamp_scroll();
                        if let Some(ref gpu) = self.gpu {
                            gpu.window.request_redraw();
                        }
                    }
                    Key::Character(c) if c == "q" => event_loop.exit(),
                    Key::Character(c) if c == "j" => self.scroll_by(64.0 * sf),
                    Key::Character(c) if c == "k" => self.scroll_by(-64.0 * sf),
                    Key::Character(c) if c == "r" => self.reload_file(),
                    _ => {}
                }
            }

            WindowEvent::RedrawRequested => {
                self.ensure_layout();
                let (width, height) = match &self.gpu {
                    Some(g) => (g.config.width, g.config.height),
                    None => return,
                };
                if width == 0 || height == 0 {
                    return;
                }
                if let (Some(gpu), Some(batch), Some(layout)) =
                    (&mut self.gpu, &self.batch, &self.cached_layout)
                {
                    match gpu.present(batch, layout, self.scroll_y) {
                        Ok(()) => {}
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

fn load_markdown_source(path: Option<&PathBuf>) -> String {
    match path {
        Some(p) => match std::fs::read_to_string(p) {
            Ok(content) => content,
            Err(err) => format!(
                "# 无法读取文件\n\n路径：`{}`\n\n错误：`{err}`\n",
                p.display()
            ),
        },
        None => DEMO_MARKDOWN.to_string(),
    }
}

fn main() {
    let file_path = std::env::args().nth(1).map(PathBuf::from);
    let event_loop = EventLoop::new().expect("failed to create event loop");
    let mut app = App::new(file_path);
    event_loop.run_app(&mut app).expect("event loop error");
}

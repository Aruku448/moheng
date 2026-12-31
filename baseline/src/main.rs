//! Moheng (墨衡) — Native winit + wgpu Markdown reader powered by RaTeX 0.1.15.

mod fonts;
mod layout;
mod markdown;
mod math;
mod renderer;
mod theme;

use std::path::PathBuf;
use std::sync::Arc;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

use crate::fonts::FontSet;
use crate::layout::{CachedLayout, build_layout};
use crate::markdown::{DEMO_MARKDOWN, Document, parse_markdown};
use crate::math::MathEngine;
use crate::renderer::Renderer;
use crate::theme::Theme;

const FULLSCREEN_SHADER: &str = r#"
struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    // Fullscreen triangle covering [-1, 1] x [-1, 1].
    var out: VertexOut;
    let x = f32((idx & 1u) << 2u) - 1.0;
    let y = f32((idx & 2u) << 1u) - 1.0;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

@group(0) @binding(0) var page_tex: texture_2d<f32>;
@group(0) @binding(1) var page_sampler: sampler;

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return textureSample(page_tex, page_sampler, in.uv);
}
"#;

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    tex_format: wgpu::TextureFormat,
    texture: Option<wgpu::Texture>,
    bind_group: Option<wgpu::BindGroup>,
    tex_size: (u32, u32),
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

        let config = surface
            .get_default_config(&adapter, width, height)
            .expect("surface is not supported by adapter");
        surface.configure(&device, &config);

        let tex_format = if config.format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("moheng-fullscreen-shader"),
            source: wgpu::ShaderSource::Wgsl(FULLSCREEN_SHADER.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("moheng-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("moheng-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("moheng-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("moheng-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        Self {
            window,
            surface,
            device,
            queue,
            config,
            pipeline,
            bind_group_layout,
            sampler,
            tex_format,
            texture: None,
            bind_group: None,
            tex_size: (0, 0),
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

    fn upload_rgba(&mut self, width: u32, height: u32, rgba: &[u8]) {
        if self.tex_size != (width, height) || self.texture.is_none() {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("moheng-page-tex"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.tex_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("moheng-bind-group"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.texture = Some(texture);
            self.bind_group = Some(bind_group);
            self.tex_size = (width, height);
        }

        if let Some(ref texture) = self.texture {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * width),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    fn present(&mut self) -> Result<(), wgpu::SurfaceError> {
        let frame = self.surface.get_current_texture()?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("moheng-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("moheng-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(Theme::DESK_BG.to_wgpu_clear()),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if let Some(ref bg) = self.bind_group {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
        Ok(())
    }
}

struct App {
    file_path: Option<PathBuf>,
    doc: Document,
    fonts: FontSet,
    math: MathEngine,
    renderer: Renderer,
    cached_layout: Option<CachedLayout>,
    gpu: Option<GpuState>,
    scroll_y: f32,
    dirty: bool,
}

impl App {
    fn new(file_path: Option<PathBuf>) -> Self {
        let source = load_markdown_source(file_path.as_ref());
        let doc = parse_markdown(&source);
        let fonts = FontSet::load();
        Self {
            file_path,
            doc,
            fonts,
            math: MathEngine::new(),
            renderer: Renderer::new(),
            cached_layout: None,
            gpu: None,
            scroll_y: 0.0,
            dirty: true,
        }
    }

    fn reload_file(&mut self) {
        if self.file_path.is_some() {
            let source = load_markdown_source(self.file_path.as_ref());
            self.doc = parse_markdown(&source);
            self.math.clear();
            self.renderer.clear_cache();
            self.cached_layout = None;
            self.dirty = true;
            if let Some(ref gpu) = self.gpu {
                gpu.window.request_redraw();
            }
        }
    }

    fn scroll_by(&mut self, delta_px: f32) {
        self.scroll_y += delta_px;
        self.clamp_scroll();
        self.dirty = true;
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
        if stale {
            let layout = build_layout(&self.doc, width, sf, &self.fonts, &mut self.math);
            self.cached_layout = Some(layout);
            self.clamp_scroll();
            self.dirty = true;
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
        self.dirty = true;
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
                    self.dirty = true;
                    gpu.window.request_redraw();
                }
            }

            WindowEvent::ScaleFactorChanged { .. } => {
                self.cached_layout = None;
                self.dirty = true;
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
                        self.dirty = true;
                        if let Some(ref gpu) = self.gpu {
                            gpu.window.request_redraw();
                        }
                    }
                    Key::Named(NamedKey::End) => {
                        self.scroll_y = f32::MAX;
                        self.clamp_scroll();
                        self.dirty = true;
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
                if self.dirty {
                    if let Some(ref layout) = self.cached_layout {
                        let rgba = self.renderer.render_viewport(
                            width,
                            height,
                            self.scroll_y,
                            layout,
                            &self.fonts,
                        );
                        if let Some(ref mut gpu) = self.gpu {
                            gpu.upload_rgba(width, height, rgba);
                        }
                    }
                    self.dirty = false;
                }
                if let Some(ref mut gpu) = self.gpu {
                    match gpu.present() {
                        Ok(()) => {}
                        Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                            let size = gpu.window.inner_size();
                            gpu.resize(size.width, size.height);
                            self.dirty = true;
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

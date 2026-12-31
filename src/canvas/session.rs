//! Global transport shortcuts follow the current recording, not the selection.
//! The playing page is immutable and kept only until stop / replacement.
use super::*;
use viewer::Control;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Transport {
    Toggle,
    Stop,
    Show,
}

impl Transport {
    fn key(key: &Key, shift: bool) -> Option<Self> {
        match key {
            Key::Named(NamedKey::Space) if shift => Some(Self::Stop),
            Key::Named(NamedKey::Space | NamedKey::MediaPlayPause) => Some(Self::Toggle),
            Key::Named(NamedKey::MediaStop) => Some(Self::Stop),
            Key::Character(c) if c.eq_ignore_ascii_case("y") => Some(Self::Show),
            _ => None,
        }
    }
}

impl App {
    pub(crate) fn playback_key(&mut self, event: &WindowEvent) -> bool {
        let WindowEvent::KeyboardInput { event, .. } = event else {
            return false;
        };
        let mods = self.modifiers.state();
        if event.state != ElementState::Pressed
            || !self.playback.active()
            || self.search_active
            || self.canvas.as_ref().is_some_and(Canvas::gallery_search)
            || mods.alt_key()
            || mods.control_key()
            || mods.super_key()
        {
            return false;
        }
        let Some(command) = Transport::key(&event.logical_key, mods.shift_key()) else {
            return false;
        };
        if !event.repeat {
            self.transport(command);
        }
        true
    }

    pub(crate) fn background_playback(&self) -> bool {
        self.canvas
            .as_ref()
            .is_none_or(|canvas| !canvas.shows_transport())
    }

    pub(crate) fn reader_height(&self) -> u32 {
        let Some(gpu) = &self.gpu else { return 720 };
        let height = gpu.config.height;
        if self.reader_dock.is_none() {
            return height;
        }
        let dock = strip_height(
            gpu.config.width as f32,
            height as f32,
            gpu.window.scale_factor() as f32,
        );
        height.saturating_sub(dock as u32).max(1)
    }

    pub(crate) fn reader_dock_event(&mut self, event: &WindowEvent) -> bool {
        let Some(dock) = self.reader_dock.as_mut() else {
            return false;
        };
        let c = &mut dock.canvas;
        let point = [self.cursor_pos.0, self.cursor_pos.1];
        match event {
            WindowEvent::CursorMoved { position, .. } if self.drag_start_doc.is_none() => {
                let hit = c.hit([position.x as f32, position.y as f32]);
                if c.hover != hit {
                    c.hover = hit;
                    if let Some(gpu) = &self.gpu {
                        gpu.window.request_redraw();
                    }
                }
                if let Some(i) = hit {
                    self.cursor_pos = (position.x as f32, position.y as f32);
                    let clickable = matches!(
                        c.hits[i].action,
                        Action::Transport(_) | Action::ReaderTree | Action::Back
                    );
                    self.set_reader_cursor(if clickable {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                    return true;
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let hit = c.hit(point);
                if *state == ElementState::Pressed {
                    c.press_button(hit);
                    if c.pressed.is_some()
                        && let Some(gpu) = &self.gpu
                    {
                        gpu.window.request_redraw();
                    }
                    return c.pressed.is_some();
                }
                if let Some((i, down)) = c.pressed.take() {
                    if let Some(gpu) = &self.gpu {
                        gpu.window.request_redraw();
                    }
                    if hit == Some(i) && c.hits[i].action == down {
                        match down {
                            Action::Transport(op) => self.transport(op),
                            Action::Back => self.go_back(),
                            Action::ReaderTree => {
                                self.reader_tree();
                            }
                            _ => {}
                        }
                    }
                    return true;
                }
            }
            WindowEvent::CursorLeft { .. } | WindowEvent::Focused(false) => {
                c.pressed = None;
                c.hover = None;
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            _ => {}
        }
        false
    }

    pub(super) fn transport(&mut self, command: Transport) {
        match command {
            Transport::Toggle => self.playback.control(Control::Toggle),
            Transport::Stop => {
                self.playback.forget_and_stop();
                if let Some(c) = self.canvas.as_mut() {
                    if c.screening && !c.showing_image() {
                        c.screening = false;
                        c.clip = None;
                    }
                    c.clear_hits();
                } else if let Some(dock) = self.reader_dock.as_mut()
                    && (dock.tree_label.is_some() || dock.back)
                {
                    // Keep the reader viewport and tree button in place.
                    // Discard stale player hits before the next frame.
                    dock.canvas.clear_hits();
                    self.set_reader_cursor(CursorIcon::Default);
                } else {
                    self.reader_dock = None;
                    self.clamp_scroll();
                    self.update_hover_cursor();
                }
            }
            Transport::Show => self.reveal_playback(),
        }
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn reveal_playback(&mut self) {
        let Some(page) = self.playback.origin() else {
            return;
        };
        // Reuse the last explored view of the origin. No catalog scan, media
        // open, seek, toggle or synthetic play action is needed to return.
        if self.canvas.as_ref().is_some_and(|c| c.can_reveal(&page)) {
            let view = if page.canvas.is_some() {
                View::Local
            } else {
                View::Wall
            };
            self.arrive(Destination::Switch(view), page.clone());
        } else if !self
            .lineage_page
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, &page))
        {
            let camera = self
                .history_back
                .iter()
                .rev()
                .chain(self.history_forward.iter().rev())
                .find(|v| v.page.as_ref().is_some_and(|p| Arc::ptr_eq(p, &page)))
                .and_then(|v| v.camera.clone());
            self.history_back.push(self.current_visit());
            self.history_forward.clear();
            self.show_visit(
                Visit {
                    camera,
                    page: Some(page.clone()),
                    ..Visit::default()
                },
                None,
            );
        }
        let Some(c) = self.canvas.as_mut() else {
            return;
        };
        c.clear_hits();
        c.details = false;
        if c.gallery.is_some()
            && let Some(media) = self.playback.media()
        {
            if !matches!(c.subject().local, Some(Request::Canvas(ref f)) if f.subject == media.path)
            {
                c.cancel_pending_review();
                c.workspace.anchor = None;
                c.workspace.inspected = None;
                c.review = None;
            }
            c.gallery
                .as_mut()
                .unwrap()
                .show_playback(&mut c.viewer, &media.file_id);
        } else if let Some(map) = &page.canvas {
            c.resume_screen(map);
        }
        if let Some(gpu) = &self.gpu {
            gpu.window.set_ime_allowed(c.gallery_search());
        }
        self.refresh_title();
    }
}

impl Canvas {
    pub(super) fn clear_hits(&mut self) {
        // Keep the fixed header available for a second click even when
        // both events arrive before the new surface has drawn its first frame.
        self.hits
            .retain(|h| h.action.fixed() && h.area[1] < self.body[1]);
        self.drag = None;
        self.pressed = self.pressed.take().filter(|(_, a)| a.fixed());
        // A retained header index is not an index into the next body.
        // Re-hit the stationary pointer once the new list is complete.
        self.hover = None;
    }

    pub(super) fn showing_image(&self) -> bool {
        self.screening
            && self.clip.is_none()
            && self
                .viewer
                .page
                .as_ref()
                .and_then(|p| p.canvas.as_ref())
                .and_then(|m| m.art.media.as_ref())
                .is_some_and(|m| m.kind == lineage::MediaKind::Image)
    }

    pub(super) fn resume_screen(&mut self, map: &Neighborhood) {
        let Some(media) = self.viewer.playback.media() else {
            return;
        };
        if let Some(cue) = map.cue()
            && cue.focus.fragment == self.viewer.playback.fragment()
            && let Some(i) = cue
                .targets
                .files
                .iter()
                .position(|m| m.same_recording(&media) && m.same_script(&media))
        {
            self.choice = Some(media.file_id);
            self.clip = Some(i);
        } else if map
            .art
            .media
            .as_ref()
            .is_some_and(|m| m.same_recording(&media))
        {
            self.clip = None;
        } else {
            return;
        }
        self.screening = true;
    }

    fn shows_transport(&self) -> bool {
        self.screening && !self.showing_image()
            || self
                .gallery
                .as_ref()
                .is_some_and(|g| g.shows_playback(&self.viewer))
    }

    pub(super) fn dock_height(&self, [w, h, sf]: [f32; 3]) -> f32 {
        if self.viewer.playback.active() && !self.shows_transport() {
            strip_height(w, h, sf)
        } else {
            0.
        }
    }
}

fn strip_height(w: f32, h: f32, sf: f32) -> f32 {
    (56. * sf.min(w / 484.).min(h / 440.)).floor()
}

// The reader owns a separate glyph atlas and viewport. The dock uses its
// own short batch so it never mutates document glyphs, links or selection.
pub(crate) struct ReaderDock {
    tree_label: Option<&'static str>,
    back: bool,
    canvas: Canvas,
    batch: Option<batch::Batch>,
}

impl ReaderDock {
    pub(crate) fn new(
        playback: &Playback,
        tree_label: Option<&'static str>,
        back: bool,
    ) -> Option<Box<Self>> {
        (back || playback.active() || tree_label.is_some()).then(|| {
            let mut canvas = Canvas::default();
            canvas.viewer.playback = playback.clone();
            Box::new(Self {
                tree_label,
                back,
                canvas,
                batch: None,
            })
        })
    }
    pub(crate) fn render(
        &mut self,
        gpu: &GpuState,
        body_height: u32,
        fonts: &FontSet,
        palette: ThemePalette,
    ) -> Option<&mut batch::Batch> {
        let height = gpu.config.height;
        if height <= body_height {
            self.canvas.clear_hits();
            return None;
        }
        self.canvas.hits.clear();
        self.canvas.feedback.begin(Instant::now());
        self.canvas.ink.begin();
        self.canvas.draw_reader_dock(
            fonts,
            [
                gpu.config.width as f32,
                height as f32,
                (height - body_height) as f32,
            ],
            palette.paper_bg.r < 100,
            self.tree_label,
            self.back,
        );
        self.canvas.draw_press();
        if self.canvas.feedback.finish() {
            gpu.window.request_redraw();
        }
        self.canvas.ink.upload(
            &mut self.batch,
            &gpu.device,
            &gpu.queue,
            gpu.config.format,
            palette,
        );
        self.batch.as_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_can_return_to_tree_without_a_recording() {
        let playback = Playback::default();
        assert!(ReaderDock::new(&playback, None, false).is_none());
        for label in ["返回创作树  G", "创作树  G"] {
            let dock = ReaderDock::new(&playback, Some(label), false).unwrap();
            assert_eq!(dock.tree_label, Some(label));
            assert!(!dock.canvas.viewer.playback.active());
        }
    }

    #[test]
    fn only_explicit_transport_actions_change_playback() {
        let space = Key::Named(NamedKey::Space);
        assert!(Transport::key(&space, false) == Some(Transport::Toggle));
        assert!(Transport::key(&space, true) == Some(Transport::Stop));
        assert!(Transport::key(&Key::Character("Y".into()), false) == Some(Transport::Show));
        for k in ["p", "g", "a", "c", "e", "r"] {
            assert!(Transport::key(&Key::Character(k.into()), false).is_none());
        }
    }
}

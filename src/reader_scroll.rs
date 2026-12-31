//! The scrollbar owns its pointer gesture until release, including when
//! the pointer crosses the page or the playback/navigation strip.
use super::*;

impl App {
    pub(super) fn reader_bar(&self) -> Option<Scrollbar> {
        let (total, sf) = self.doc_metrics?;
        Scrollbar::new(
            self.gpu.as_ref()?.config.width,
            self.reader_height(),
            total,
            sf,
            self.scroll_y,
        )
    }

    pub(crate) fn set_reader_cursor(&mut self, cursor: CursorIcon) {
        if self.reader_cursor != cursor {
            self.reader_cursor = cursor;
            if let Some(gpu) = &self.gpu {
                gpu.window.set_cursor(cursor);
            }
        }
    }

    pub(super) fn update_hover_cursor(&mut self) {
        let (x, y) = self.cursor_pos;
        let doc_y = y + self.scroll_y;
        let cursor = if self.scroll_drag.is_some() {
            CursorIcon::Grabbing
        } else if let Some(bar) = self.reader_bar().filter(|bar| bar.hit((x, y))) {
            if bar.on_thumb(y) {
                CursorIcon::Grab
            } else {
                CursorIcon::Pointer
            }
        } else if self.hit_cue(x, doc_y).is_some() || self.hit_link_at(x, doc_y).is_some() {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        };
        self.set_reader_cursor(cursor);
    }

    pub(super) fn scrollbar_event(&mut self, event: &WindowEvent) -> bool {
        if self.canvas.is_some() {
            return false;
        }
        match event {
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Pressed,
                ..
            } => {
                let Some(bar) = self.reader_bar().filter(|bar| bar.hit(self.cursor_pos)) else {
                    return false;
                };
                let y = self.cursor_pos.1;
                let grab = bar.grab(y);
                self.scroll_drag = Some(grab);
                self.locating = None;
                self.pending_anchor = None;
                // Stop any pending wheel easing without shifting the thumb
                // under the user's hand. Track clicks jump immediately.
                let delta = if bar.on_thumb(y) {
                    0.
                } else {
                    bar.scroll_at(grab, y) - self.scroll_y
                };
                self.scroll_by(delta);
                self.set_reader_cursor(CursorIcon::Grabbing);
                true
            }
            WindowEvent::CursorMoved { position, .. } if self.scroll_drag.is_some() => {
                self.cursor_pos = (position.x as f32, position.y as f32);
                if let (Some(bar), Some(grab)) = (self.reader_bar(), self.scroll_drag) {
                    self.scroll_by(bar.scroll_at(grab, self.cursor_pos.1) - self.scroll_y);
                }
                true
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Released,
                ..
            } if self.scroll_drag.take().is_some() => {
                self.update_hover_cursor();
                true
            }
            WindowEvent::MouseWheel { .. } if self.scroll_drag.is_some() => true,
            WindowEvent::Focused(false)
            | WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. } => {
                if self.scroll_drag.take().is_some() {
                    self.set_reader_cursor(CursorIcon::Default);
                }
                false
            }
            _ => false,
        }
    }
}

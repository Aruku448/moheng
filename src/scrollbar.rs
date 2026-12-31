//! Shared physical-pixel geometry for the reader's GPU pass and pointer input.

#[derive(Clone, Copy)]
pub struct Scrollbar {
    pub(crate) track: [f32; 4],
    pub(crate) thumb: [f32; 4],
    width: f32,
    height: f32,
    max_scroll: f32,
}

/// Fraction of the thumb under the pointer, stable as lazy layout refines its size.
#[derive(Clone, Copy)]
pub struct Grab(f32);

impl Scrollbar {
    pub fn new(width: u32, height: u32, total: f32, sf: f32, scroll: f32) -> Option<Self> {
        let width = width as f32;
        let height = height as f32;
        let margin = (6.0 * sf).max(4.0);
        let track_height = height - 2.0 * margin;
        let max_scroll = total - height;
        if max_scroll <= 1.0 || track_height <= 1.0 {
            return None;
        }
        let w = (6.0 * sf).max(4.0);
        let x = width - w - (4.0 * sf).max(3.0);
        let thumb_height =
            (track_height * (height / total).max(0.05)).max((28.0 * sf).min(track_height * 0.5));
        let top = margin + (scroll / max_scroll).clamp(0.0, 1.0) * (track_height - thumb_height);
        Some(Self {
            track: [x, margin, w, track_height],
            thumb: [x, top, w, thumb_height],
            width,
            height,
            max_scroll,
        })
    }

    /// Include the gutter to the window edge and one bar width on the inside.
    /// The player and navigation strip below the reader never enter this area.
    pub fn hit(&self, (x, y): (f32, f32)) -> bool {
        (self.track[0] - self.track[2]..self.width).contains(&x) && (0.0..self.height).contains(&y)
    }

    pub fn on_thumb(&self, y: f32) -> bool {
        (self.thumb[1]..=self.thumb[1] + self.thumb[3]).contains(&y)
    }

    pub fn grab(&self, y: f32) -> Grab {
        if self.on_thumb(y) {
            Grab((y - self.thumb[1]) / self.thumb[3])
        } else {
            // Click the track to jump, then continue dragging without another press.
            Grab(0.5)
        }
    }

    pub fn scroll_at(&self, grab: Grab, y: f32) -> f32 {
        let travel = self.track[3] - self.thumb[3];
        let offset = y - self.track[1] - grab.0 * self.thumb[3];
        (offset / travel).clamp(0.0, 1.0) * self.max_scroll
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_thumb_round_trips_at_any_grab_point_and_scale() {
        for scale in [0.75, 1., 1.5, 2.] {
            for y in [0., 375., 9100.] {
                let bar = Scrollbar::new(1120, 900, 10000., scale, y).unwrap();
                for fraction in [0.01, 0.5, 0.99] {
                    let at = bar.thumb[1] + fraction * bar.thumb[3];
                    assert!(bar.hit((bar.thumb[0], at)));
                    let grab = bar.grab(at);
                    assert!((bar.scroll_at(grab, at) - y).abs() < 0.01);
                    assert_eq!(bar.scroll_at(grab, -50.), 0.);
                    assert_eq!(bar.scroll_at(grab, 940.), 9100.);
                }
            }
        }
    }

    #[test]
    fn edge_reaches_track_but_never_captures_the_dock_or_short_pages() {
        assert!(Scrollbar::new(960, 800, 799., 1., 0.).is_none());
        assert!(Scrollbar::new(960, 10, 900., 2., 0.).is_none());
        let bar = Scrollbar::new(960, 800, 5000., 1., 0.).unwrap();
        assert!(bar.hit((959., 799.)));
        assert!(!bar.hit((959., 800.)));
        assert!(!bar.hit((925., 400.)));
        let grab = bar.grab(400.);
        assert_eq!(bar.scroll_at(grab, 400.), 2100.);
        let refined = Scrollbar::new(960, 800, 8000., 1., 0.).unwrap();
        assert_eq!(refined.scroll_at(grab, 400.), 3600.);
    }
}

//! Short, interruptible transitions. State changes immediately. Only the
//! presentation follows it, from the last frame actually drawn.
use super::{Action, GalleryAction, Hit};
use std::time::{Duration, Instant};

pub(super) const EXPAND: u16 = 200;
pub(super) const FOLD: u16 = 140;
pub(super) const PANE_IN: u16 = 160;
pub(super) const PANE_OUT: u16 = 120;
const NAVIGATE: u16 = 100;
const HOVER: u16 = 60;
const RELEASE: u16 = 80;

// cubic-bezier(.2,.8,.2,1). Its x component is strictly increasing.
fn ease(t: f32) -> f32 {
    let mut u = t;
    for _ in 0..5 {
        let x = u * (0.6 + u * (u - 0.6));
        let slope = 0.6 + u * (3. * u - 1.2);
        u = (u - (x - t) / slope).clamp(0., 1.);
    }
    u * (2.4 + u * (0.4 * u - 1.8))
}

#[derive(Clone, Copy, Default)]
pub(super) struct Transition {
    start: Option<Instant>,
    from: f32,
    pub value: f32,
    pub target: f32,
    duration: Duration,
}

impl Transition {
    pub fn at(value: f32) -> Self {
        Self {
            value,
            target: value,
            ..Self::default()
        }
    }

    pub fn aim(&mut self, target: f32, ms: u16, now: Instant) {
        if self.target == target {
            return;
        }
        self.from = self.value;
        self.target = target;
        let micros = f32::from(ms) * 1000. * (target - self.from).abs();
        self.duration = Duration::from_micros(micros.round() as u64);
        self.start = (!self.duration.is_zero()).then_some(now);
        if self.start.is_none() {
            self.value = target;
        }
    }

    pub fn advance(&mut self, now: Instant) -> f32 {
        if let Some(start) = self.start {
            let elapsed = now.saturating_duration_since(start);
            if elapsed >= self.duration {
                self.value = self.target;
                self.start = None;
            } else {
                let t = elapsed.div_duration_f32(self.duration);
                self.value = self.from + (self.target - self.from) * ease(t).clamp(0., 1.);
            }
        }
        self.value
    }

    pub fn moving(&self) -> bool {
        self.start.is_some()
    }
}

#[derive(PartialEq)]
enum Bar {
    Main,
    Notebook,
    Sections,
    Files,
    Media,
    Shelf,
    Directions,
}

struct Indicator {
    bar: Bar,
    label: String,
    from: [f32; 2],
    shown: [f32; 2],
    progress: Transition,
    seen: bool,
}

impl Action {
    pub(super) fn fixed(&self) -> bool {
        matches!(
            self,
            Action::HeaderTab(_) | Action::Inspector | Action::Search | Action::Up
        )
    }

    // Folding siblings can reorder hit areas. The header and each unique
    // tree occurrence have stable identities. Repeated cues do not.
    fn keyed(&self) -> bool {
        self.fixed() || matches!(self, Action::Gallery(GalleryAction::TreeToggle(..)))
    }

    pub(super) fn same_button(&self, old: usize, index: usize, hit: &Hit) -> bool {
        (old == index || self.keyed()) && *self == hit.action
    }
}

struct Press {
    index: usize,
    action: Action,
    level: Transition,
}

struct Highlight {
    index: usize,
    action: Action,
    level: Transition,
    seen: bool,
}

/// Lives for one window, outside the project bookmark and back stack.
#[derive(Default)]
pub(super) struct Feedback {
    now: Option<Instant>,
    indicators: Vec<Indicator>,
    press: Option<Press>,
    highlights: Vec<Highlight>,
}

impl Feedback {
    pub fn begin(&mut self, now: Instant) {
        self.now = Some(now);
        for h in &mut self.highlights {
            h.seen = false;
        }
        for line in &mut self.indicators {
            line.seen = false;
        }
    }

    pub fn finish(&mut self) -> bool {
        self.indicators.retain(|line| line.seen);
        self.highlights.retain(|h| h.seen && h.level.value > 0.);
        self.indicators.iter().any(|line| line.progress.moving())
            || self.press.as_ref().is_some_and(|p| p.level.moving())
            || self.highlights.iter().any(|h| h.level.moving())
    }

    // Allocate only for a hovered control and the few fading out behind it.
    pub fn highlight(&mut self, index: usize, hit: &Hit, hot: bool) -> f32 {
        let h = if let Some(h) = self
            .highlights
            .iter_mut()
            .find(|h| h.action.same_button(h.index, index, hit))
        {
            h
        } else if hot {
            self.highlights.push(Highlight {
                index,
                action: hit.action.clone(),
                // A hint on the first repaint, even before a second frame.
                level: Transition::at(0.12),
                seen: true,
            });
            self.highlights.last_mut().unwrap()
        } else {
            return 0.;
        };
        h.seen = true;
        let now = self.now.unwrap_or_else(Instant::now);
        h.level.aim(
            if hot { 1. } else { 0. },
            if hot { HOVER } else { RELEASE },
            now,
        );
        h.level.advance(now)
    }

    pub fn down(&mut self, index: usize, action: &Action) {
        self.press = Some(Press {
            index,
            action: action.clone(),
            level: Transition::at(1.),
        });
    }

    pub fn press(&mut self, hits: &[Hit], held: Option<usize>) -> Option<(usize, f32)> {
        if let Some(i) = held {
            if !self
                .press
                .as_ref()
                .is_some_and(|p| p.index == i && p.action == hits[i].action && p.level.target == 1.)
            {
                self.down(i, &hits[i].action);
            }
            return Some((i, 1.));
        }
        let p = self.press.as_mut()?;
        let now = self.now.unwrap_or_else(Instant::now);
        p.level.aim(0., RELEASE, now);
        let amount = p.level.advance(now);
        let index = if p.action.keyed() {
            hits.iter().rposition(|h| h.action == p.action)
        } else {
            hits.get(p.index)
                .filter(|h| h.action == p.action)
                .map(|_| p.index)
        };
        if index.is_none() || !p.level.moving() {
            self.press = None;
            return None;
        }
        Some((index?, amount))
    }

    // Interpolate the decoration in its own row's coordinates. Never
    // interpolate a label's position, hit area, or the selected view.
    pub fn underline(&mut self, action: Option<&Action>, label: &str, end: [f32; 2]) -> [f32; 2] {
        let bar = match action {
            Some(Action::Review(_)) => Bar::Notebook,
            Some(Action::Section(_)) => Bar::Sections,
            Some(Action::Gallery(GalleryAction::ShelfFilter(_))) => Bar::Shelf,
            Some(Action::Gallery(GalleryAction::Scope(_))) => Bar::Media,
            Some(Action::Gallery(GalleryAction::Tab(_))) => Bar::Files,
            Some(Action::Idle | Action::Gallery(GalleryAction::Trials)) => Bar::Directions,
            _ => Bar::Main,
        };
        let now = self.now.unwrap_or_else(Instant::now);
        let Some(line) = self.indicators.iter_mut().find(|line| line.bar == bar) else {
            self.indicators.push(Indicator {
                bar,
                label: label.to_owned(),
                from: end,
                shown: end,
                progress: Transition::at(1.),
                seen: true,
            });
            return end;
        };
        line.seen = true;
        if line.label != label {
            label.clone_into(&mut line.label);
            line.from = line.shown;
            line.progress = Transition::default();
            line.progress.aim(1., NAVIGATE, now);
        }
        let t = line.progress.advance(now);
        line.shown = [0, 1].map(|k| line.from[k] + (end[k] - line.from[k]) * t);
        line.shown
    }
}

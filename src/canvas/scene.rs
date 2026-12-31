//! Draw the graph in world coordinates, then the fixed navigation and identity
//! controls in window coordinates. Hits use the same transform as the quads.
use super::{Action, Canvas, Focus, FontSet, Hit, Neighborhood, Request, paint::Ink};
use crate::lineage::Branch;
mod local;
mod review;
pub(super) use review::{ReviewCommand, ReviewState};
mod overview;
pub(super) use local::{explore, local_primary, version_view};
mod artwork;
mod chrome;
pub(super) use chrome::Sidebar;
mod screening;
mod style;
pub(super) mod timeline;
use artwork::{Jacket, Library, cover_style, display_title};
pub(super) use overview::{Design, Gallery, Shelf};
pub(super) use screening::Screen;
use style::{Icon, opacity, palette};

type Color = [f32; 4];
type Rect = [f32; 4];

// Only the content of a diagram should scale with the user's zoom.
// The compact toolbar fits a 960 px window with the inspector alongside.
fn plot_unit([width, height, scale]: [f32; 3]) -> f32 {
    scale
        .min(width / 694.)
        .min(height / 616.)
        .max((width / 1550.).min(height / 1020.))
}
const CLEAR: Color = [0.; 4];

fn rgb(n: u32) -> Color {
    [
        (n >> 16) as f32 / 255.,
        ((n >> 8) & 255) as f32 / 255.,
        (n & 255) as f32 / 255.,
        1.,
    ]
}

#[derive(Clone, Copy)]
struct Colors {
    ground: Color,
    paper: Color,
    ink: Color,
    muted: Color,
    border: Color,
    accent: Color,
    wash: Color,
    output: Color,
    active: Color,
}
impl Colors {
    fn new(dark: bool) -> Self {
        let tone = |light, night| rgb(if dark { night } else { light });
        let ink = tone(0x201e22, 0xf7f5f4);
        let ground = tone(0xf7f6f5, 0x101012);
        Self {
            ground,
            ink,
            paper: tone(0xffffff, 0x1b1b1e),
            muted: tone(0x66616a, 0xb4b0b8),
            accent: tone(0x97391f, 0xffac80),
            border: opacity(ink, if dark { 0.026 } else { 0.18 }),
            wash: opacity(ink, if dark { 0.012 } else { 0.084 }),
            output: tone(0x785029, 0xe3b88d),
            active: ground,
        }
    }
}

struct Frame<'a> {
    ink: &'a mut Ink,
    feedback: &'a mut super::motion::Feedback,
    fonts: &'a FontSet,
    hits: &'a mut Vec<Hit>,
    hover: Option<usize>,
    scale: f32,
    offset: [f32; 2],
    colors: Colors,
}

fn label(id: &str) -> &str {
    if let Some((_, tail)) = id.split_once("/〈")
        && let Some((title, _)) = tail.rsplit_once("〉·")
    {
        return title;
    }
    id.rsplit('/').next().unwrap_or(id)
}

impl Frame<'_> {
    fn point(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        [
            self.offset[0] + x * self.scale,
            self.offset[1] + y * self.scale,
        ]
    }
    fn rect(&self, [x, y, w, h]: Rect) -> Rect {
        let [x, y] = self.point([x, y]);
        [x, y, w * self.scale, h * self.scale]
    }
    fn panel(&mut self, rect: Rect, r: f32, fill: Color, stroke: Color) {
        self.ink.rect(
            self.rect(rect),
            r * self.scale,
            fill,
            if stroke == CLEAR {
                0.
            } else {
                self.scale.max(1.)
            },
            stroke,
        );
    }
    fn line(&mut self, a: [f32; 2], b: [f32; 2], size: f32, ink: Color) {
        self.ink
            .line(self.point(a), self.point(b), size * self.scale, ink)
    }
    fn text(&mut self, at: [f32; 2], width: f32, size: f32, bold: bool, ink: Color, s: &str) {
        let [x, y] = self.point(at);
        self.ink.text(
            self.fonts,
            x,
            y,
            size * self.scale,
            bold,
            ink,
            width * self.scale,
            s,
        );
    }
    fn hit(&mut self, rect: Rect, action: Action) -> bool {
        let hover = Some(self.hits.len()) == self.hover;
        self.hits.push(Hit {
            area: self.rect(rect),
            action,
        });
        hover
    }
    fn control(&mut self, rect: Rect, action: Action) -> f32 {
        let i = self.hits.len();
        let hot = self.hit(rect, action);
        self.feedback.highlight(i, &self.hits[i], hot)
    }
    fn hover_ink(&mut self, rect: Rect, action: Action, idle: Color, hot: Color) -> Color {
        mix(idle, hot, self.control(rect, action))
    }
    fn button(&mut self, rect: Rect, title: &str, action: Action, active: bool) {
        self.chip(rect, title, active, action);
    }
    fn chevron(&mut self, x: f32, y: f32, forward: bool, action: Option<Action>) {
        self.round_icon(
            [x + 15., y + 15.],
            if forward { Icon::Next } else { Icon::Back },
            action,
        );
    }
}

fn mix(a: Color, b: Color, amount: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * amount)
}

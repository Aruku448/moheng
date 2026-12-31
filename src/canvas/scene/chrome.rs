//! Window-space controls. View changes never move a neighbouring target.
use super::*;
use crate::canvas::motion::{PANE_IN, PANE_OUT, Transition};
use std::{sync::Arc, time::Instant};

impl Frame<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn header(
        &mut self,
        [w, cy]: [f32; 2],
        title: &str,
        subtitle: &str,
        back: Option<&'static str>,
        tabs: [(&str, Option<Action>); 4],
        active: usize,
        inspect: Option<Action>,
        open: bool,
    ) -> Option<(f32, &'static str)> {
        let p = self.colors;
        self.round_icon([42., cy], Icon::Back, back.map(|_| Action::Up));
        let mut help = self
            .hover
            .and_then(|i| self.hits.get(i))
            .filter(|h| h.action == Action::Up)
            .and(back)
            .map(|label| (78., label));
        let widths = [61., 77., 93., 93.];
        let mut x = w * 0.5 - widths.iter().sum::<f32>() * 0.5;
        self.text([73., cy - 8.], x - 80., 13., false, p.muted, subtitle);
        self.fitted([72., cy + 20.], x - 80., 22., 16., p.ink, title);
        for (i, ((name, command), width)) in tabs.into_iter().zip(widths).enumerate() {
            let r = [x + 2., cy - 20., width - 4., 40.];
            if self.tab_label(r, name, i == active, command) {
                let label = ["查看作品", "创作树   G", "版本脉络   V", "局部画布   C"][i];
                help = Some((x + width * 0.5, label));
            }
            x += width;
        }
        let x = w - 158.;
        let area = [x, cy - 19., 134., 38.];
        let enabled = inspect.is_some();
        let hot = inspect.map_or(0., |a| self.control(area, a));
        let fg = if open {
            p.accent
        } else if enabled {
            p.ink
        } else {
            opacity(p.muted, 0.46)
        };
        let bg = if open {
            opacity(p.accent, 0.074 + 0.106 * hot)
        } else {
            mix(p.wash, p.border, hot)
        };
        self.panel(area, 10., bg, CLEAR);
        self.panel([x + 13., cy - 7., 17., 14.], 3., CLEAR, fg);
        self.line([x + 23., cy - 6.], [x + 23., cy + 6.], 1.4, fg);
        if open {
            self.panel([x + 24.5, cy - 5., 3.5, 10.], 1., fg, CLEAR);
        }
        self.text([x + 39., cy + 5.], 63., 14., true, fg, "创作取舍");
        self.panel([x + 104., cy - 9., 18., 18.], 4., CLEAR, opacity(fg, 0.52));
        self.centered([x + 113., cy], 15., 11., fg, "H");
        help
    }
}

use crate::canvas::{Destination, View};

fn unit([w, h, sf]: [f32; 3]) -> f32 {
    sf.min(w / 904.)
        .min(h / 592.)
        .max((w / 1740.).min(h / 1100.))
}

#[derive(Default)]
pub(in crate::canvas) struct Sidebar {
    slide: Option<Transition>,
    // Closing a proof can remove it from the workspace immediately. Keep
    // its last page for drawing only, never as a live selection or hit.
    last: Option<(ReviewState, Option<Arc<crate::lineage::Page>>)>,
    width: f32,
}

impl Sidebar {
    pub(in crate::canvas) fn moving(&self) -> bool {
        self.slide.is_some_and(|s| s.moving())
    }

    fn space(&mut self, open: bool, w: f32, scale: f32, now: Instant) -> f32 {
        self.width = w - (w - (w / scale * 0.36).clamp(332., 425.) * scale).round();
        let target = if open { 1. } else { 0. };
        let slide = self.slide.get_or_insert_with(|| Transition::at(target));
        slide.aim(target, if open { PANE_IN } else { PANE_OUT }, now);
        let amount = slide.advance(now);
        if !open && !slide.moving() {
            self.last = None;
        }
        self.width * amount
    }
}

impl Canvas {
    pub(in crate::canvas) fn draw_press(&mut self) {
        let held = self.hover.filter(|&i| {
            self.pressed
                .as_ref()
                .is_some_and(|(old, a)| self.hits.get(i).is_some_and(|h| a.same_button(*old, i, h)))
        });
        let Some((i, amount)) = self.feedback.press(&self.hits, held) else {
            return;
        };
        let hit = &self.hits[i];
        if hit.action == Action::Idle {
            return;
        }
        let [_, _, w, h] = hit.area;
        let r = if (w - h).abs() < 0.5 && h < 66. {
            h / 2.
        } else {
            (h * 0.28).min(12.)
        };
        // A cover can itself be a button. Leave its pixels available for
        // comparison and acknowledge the press along the edge instead.
        if h > 70.
            || matches!(
                hit.action,
                Action::Review(ReviewCommand::Image(_) | ReviewCommand::Full)
            )
        {
            self.ink.rect(
                hit.area,
                r,
                CLEAR,
                2.,
                opacity(rgb(0xd18e67), amount * 0.85),
            );
        } else {
            self.ink.rect(
                hit.area,
                r,
                opacity(rgb(0x6e6a69), 0.21 * amount),
                0.,
                CLEAR,
            );
        }
    }

    pub(in crate::canvas) fn layout_workspace(
        &mut self,
        viewport: [f32; 3],
        now: Instant,
    ) -> [f32; 3] {
        self.feedback.begin(now);
        let scale = unit(viewport);
        let [w, h, _] = viewport;
        let visible = self.review.as_ref().is_some_and(ReviewState::visible);
        let inspector = self.sidebar.space(visible, w, scale, now);
        let top = (84. * scale).round();
        self.body = [0., top, (w - inspector).round(), h - top];
        [self.body[2], self.body[3], scale]
    }
    pub(in crate::canvas) fn body_point(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        [x, y - self.body[1]]
    }
    pub(in crate::canvas) fn in_body(&self, [x, y]: [f32; 2]) -> bool {
        x < self.body[2] && y >= self.body[1] && y < self.dock_top
    }

    pub(in crate::canvas) fn draw_chrome(
        &mut self,
        fonts: &FontSet,
        viewport: [f32; 3],
        dark: bool,
        history: bool,
        loading: Option<Destination>,
    ) {
        let scale = unit(viewport);
        let [pw, ph, _] = viewport;
        let [w, h] = [pw / scale, ph / scale];
        let [_, top, width, _] = self.body;
        self.ink.below(top);
        for hit in &mut self.hits {
            hit.area[1] += top;
            hit.area[2] = hit.area[2].min((width - hit.area[0]).max(0.));
            if hit.area[1] < top {
                hit.area[3] = (hit.area[3] - (top - hit.area[1])).max(0.);
                hit.area[1] = top;
            }
        }
        // A cold tab can spend several frames resolving the project. Its
        // highlight follows intent. Body commands still use the live page.
        let current = self.view();
        let view = match loading {
            Some(Destination::Switch(v)) => v,
            _ => current,
        };
        let locked = self.details || self.gallery.as_ref().is_some_and(Gallery::busy);
        let finding = self.gallery_search() && !locked;
        let subject = self.subject();
        let visible = self.review.as_ref().is_some_and(ReviewState::visible);
        let back = if locked {
            Some("返回上层   Esc")
        } else if finding {
            Some("结束查找   Esc")
        } else if self.review.as_ref().is_some_and(ReviewState::full) {
            Some("退出大图   Esc")
        } else if self.review.as_ref().and_then(ReviewState::source).is_some() {
            Some("收起原文   Esc")
        } else if visible {
            Some("收起取舍   Esc")
        } else if self.screening {
            Some("退出预览   Esc")
        } else if let Some(parent) = self.parent_view() {
            Some(match parent {
                View::Art => "返回作品   Esc",
                View::Tree => "返回创作树  Esc",
                _ => "返回上层   Esc",
            })
        } else {
            (history || self.gallery.as_ref().is_some_and(Gallery::can_step_back))
                .then_some("返回上层   Esc")
        };
        let p = palette(dark);
        let mut frame = Frame {
            ink: &mut self.ink,
            feedback: &mut self.feedback,
            fonts,
            hits: &mut self.hits,
            hover: self.hover,
            scale,
            offset: [0.; 2],
            colors: p,
        };
        frame.panel([0., 0., w, top / scale], 0., p.ground, CLEAR);
        let project_width = frame
            .measure_title(&subject.project, 13.)
            .min(w / 2. - 255.);
        let active = view == View::Project;
        let hot = if locked {
            0.
        } else {
            frame.control(
                [68., 10., project_width + 12., 29.],
                Action::HeaderTab(View::Project),
            )
        };
        if active || hot > 0. {
            let ink = if active {
                p.accent
            } else {
                opacity(p.accent, hot)
            };
            frame.panel([73., 37., project_width, 1.6], 0.8, ink, CLEAR);
        }
        let tabs = [View::Art, View::Tree, View::Versions, View::Local];
        let available = [
            subject.inspect.is_some() || subject.tree.is_some(),
            subject.tree.is_some(),
            subject.versions.is_some(),
            subject.local.is_some(),
        ];
        let mut help = frame.header(
            [w, 42.],
            &subject.name,
            &subject.subtitle,
            back,
            std::array::from_fn(|i| {
                (
                    tabs[i].name(),
                    (available[i] && !locked).then_some(Action::HeaderTab(tabs[i])),
                )
            }),
            tabs.iter().position(|&v| v == view).unwrap_or(4),
            (!locked && (visible || subject.inspect.is_some())).then_some(Action::Inspector),
            visible,
        );
        for (x, icon, label, action, on) in [
            (
                w - 268.,
                Icon::Grid,
                "作品墙   A",
                Action::HeaderTab(View::Wall),
                view == View::Wall,
            ),
            (
                w - 228.,
                Icon::Files,
                "项目资料   B",
                Action::HeaderTab(View::Files),
                view == View::Files,
            ),
            (
                w - 188.,
                Icon::Find,
                if current == View::Local {
                    "查找片段   /"
                } else {
                    "查找作品   /"
                },
                Action::Search,
                finding,
            ),
        ] {
            let box_ = [x - 18., 24., 36., 36.];
            if !locked && frame.hover == Some(frame.hits.len()) {
                help = Some((x, label));
            }
            let hot = if locked {
                0.
            } else {
                frame.control(box_, action)
            };
            if hot > 0. || on {
                let base = if on { p.wash } else { opacity(p.border, 0.) };
                frame.panel(box_, 10., mix(base, p.border, hot), CLEAR);
            }
            frame.glyph(
                x,
                42.,
                icon,
                if locked {
                    opacity(p.muted, 0.4)
                } else if on {
                    p.accent
                } else {
                    mix(p.muted, p.ink, hot)
                },
            );
        }
        if width < pw {
            // Translate a full-width notebook, including its hit regions.
            // Rewrapping in the visible sliver would corrupt pagination.
            frame.offset[0] = width;
            let panel = self.sidebar.width / scale;
            let background = [0., top / scale, panel, h - top / scale];
            frame.panel(background, 0., p.ground, CLEAR);
            frame.panel([0., 92., 1., h - 114.], 0., p.border, CLEAR);
            let cutoff = frame.hits.len();
            let rect = [21., 98., panel - 44., h - 119.];
            if visible && let Some(state) = self.review.as_mut() {
                let page = &self.workspace.inspected;
                frame.inspector(
                    page.as_ref().and_then(|p| p.decisions.as_deref()),
                    state,
                    rect,
                );
                self.sidebar.last = Some((state.clone(), page.clone()));
            } else if let Some((state, page)) = self.sidebar.last.as_mut() {
                frame.hover = None;
                frame.inspector(
                    page.as_ref().and_then(|p| p.decisions.as_deref()),
                    state,
                    rect,
                );
            }
            if !visible || locked {
                frame.hits.truncate(cutoff);
            }
            if locked {
                frame.panel(background, 0., opacity(p.ground, 0.52), CLEAR);
            }
            frame.offset[0] = 0.;
        }
        if let Some((cx, label)) = help {
            frame.panel([cx - 58., 65., 116., 31.], 8., p.paper, p.border);
            frame.centered([cx, 80.], 105., 13., p.ink, label);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn hovering_can_change_direction_without_flashing_or_waiting_for_the_exit() {
        let mut canvas = Canvas::default();
        let fonts = FontSet::load();
        let start = Instant::now();
        let mut button = |ms, hot| {
            canvas.layout_workspace([1120., 957., 1.], start + Duration::from_millis(ms));
            canvas.ink.begin();
            canvas.hits.clear();
            let mut f = Frame {
                ink: &mut canvas.ink,
                feedback: &mut canvas.feedback,
                fonts: &fonts,
                hits: &mut canvas.hits,
                hover: if hot { Some(0) } else { None },
                scale: 1.,
                offset: [0.; 2],
                colors: palette(false),
            };
            f.chip([200., 20., 110., 40.], "证据", false, Action::Inspector);
            let opacity = f.ink.commands()[0].color[3];
            let moving = f.feedback.finish();
            (opacity, moving)
        };
        let (idle, false) = button(0, false) else {
            panic!()
        };
        assert!(button(1, true).1);
        let rising = button(18, true).0;
        assert_eq!(button(18, false).0, rising);
        let falling = button(36, false).0;
        assert!(falling > idle && falling < rising);
        assert_eq!(button(36, true).0, falling);
        let (on, running) = button(96, true);
        assert!(!running && on > rising);
        button(100, false);
        assert_eq!(button(180, false), (idle, false));
    }

    #[test]
    fn the_pressed_branch_follows_its_path_when_earlier_siblings_finish_folding() {
        let mut c = Canvas::default();
        let button = |path: &str| Hit {
            area: [60., 40., 190., 153.],
            action: Action::Gallery(crate::canvas::GalleryAction::TreeToggle(
                path.to_owned(),
                crate::canvas::TreeControl::Cover,
            )),
        };
        c.hits = vec![button("A"), button("B")];
        c.press_button(Some(1));
        c.hits.remove(0);
        c.hover = c.hit([113., 50.]);
        c.draw_press();
        assert_eq!(c.ink.commands().len(), 1);
        let (old, down) = c.pressed.take().unwrap();
        assert!(down.same_button(old, 0, &c.hits[0]));
        assert!(!down.same_button(old, 0, &button("C")));
    }

    #[test]
    fn stationary_button_shows_press_then_releases_without_waiting_to_activate() {
        let mut canvas = Canvas::default();
        let start = Instant::now();
        let mut frame = |ms, pressed: bool| {
            canvas.layout_workspace([1120., 957., 1.], start + Duration::from_millis(ms));
            canvas.ink.begin();
            canvas.hits.clear();
            canvas.hits.push(Hit {
                area: [962., 23., 134., 38.],
                action: Action::Inspector,
            });
            canvas.hover = Some(0);
            canvas.pressed = pressed.then_some((0, Action::Inspector));
            canvas.draw_press();
            canvas.ink.commands().last().map_or(0., |q| q.color[3])
        };
        let down = frame(0, true);
        assert!(down > 0.);
        assert_eq!(frame(7, false), down);
        let up = frame(27, false);
        assert!(up > 0. && up < down);
        assert_eq!(frame(28, true), down);
        frame(32, false);
        assert_eq!(frame(112, false), 0.);
    }

    #[test]
    fn switching_views_keeps_click_targets_fixed_and_retargets_one_underline() {
        let mut canvas = Canvas::default();
        let fonts = FontSet::load();
        let start = Instant::now();
        let mut draw = |ms, active| {
            canvas.layout_workspace([1120., 957., 1.], start + Duration::from_millis(ms));
            canvas.ink.begin();
            canvas.hits.clear();
            let mut f = Frame {
                ink: &mut canvas.ink,
                feedback: &mut canvas.feedback,
                fonts: &fonts,
                hits: &mut canvas.hits,
                hover: None,
                scale: 1.,
                offset: [0.; 2],
                colors: palette(false),
            };
            let tabs = [View::Art, View::Tree, View::Versions, View::Local];
            f.header(
                [1120., 42.],
                "提灯",
                "美术小样",
                None,
                tabs.map(|v| (v.name(), Some(Action::HeaderTab(v)))),
                active,
                None,
                false,
            );
            let lines: Vec<_> = f
                .ink
                .commands()
                .iter()
                .filter(|q| q.rect[1] == 58. && q.rect[3] == 2.5)
                .map(|q| q.rect[0] + q.rect[2] * 0.5)
                .collect();
            assert_eq!(lines.len(), 1);
            for (x, v) in [429., 497., 583., 676.].into_iter().zip(tabs) {
                assert!(canvas.hits[canvas.hit([x, 42.]).unwrap()].action == Action::HeaderTab(v));
            }
            lines[0]
        };
        let art = draw(0, 0);
        assert_eq!(draw(1, 3), art);
        let midway = draw(23, 3);
        assert!(midway > 500. && midway < 676.);
        assert_eq!(draw(23, 1), midway);
        let returning = draw(48, 1);
        assert!(returning > 497. && returning < midway);
        assert!((draw(123, 1) - 497.).abs() < 2.);
    }

    #[test]
    fn a_cold_tab_moves_on_request_and_cancellation_returns_to_the_displayed_view() {
        let mut canvas = Canvas::default();
        let fonts = FontSet::load();
        let start = Instant::now();
        let viewport = [1120., 957., 1.];
        let mut draw = |ms, pending| {
            canvas.layout_workspace(viewport, start + Duration::from_millis(ms));
            canvas.hits.clear();
            canvas.ink.begin();
            canvas.draw_chrome(&fonts, viewport, false, false, pending);
            assert!(canvas.view() == View::Local);
            let q = canvas
                .ink
                .commands()
                .iter()
                .find(|q| q.rect[1] == 58. && q.rect[3] == 2.5)
                .unwrap();
            q.rect[0] + q.rect[2] * 0.5
        };
        let tree = Some(Destination::Switch(View::Tree));
        let local = draw(0, None);
        assert_eq!(draw(1, tree), local);
        let moving = draw(17, tree);
        assert!(moving < local && moving > 497.);
        assert_eq!(draw(17, None), moving);
        assert!((draw(117, None) - local).abs() < 0.01);
    }

    #[test]
    fn evidence_pane_reverses_from_its_visible_edge_and_keeps_the_header_still() {
        let mut canvas = Canvas::default();
        let start = Instant::now();
        let frame = |c: &mut Canvas, ms| {
            c.layout_workspace([1120., 957., 1.], start + Duration::from_millis(ms))
        };
        let wide = frame(&mut canvas, 0);
        assert_eq!(wide[0], 1120.);
        canvas.review = Some(ReviewState::default());
        assert_eq!(frame(&mut canvas, 1), wide);
        let half = frame(&mut canvas, 33);
        assert!(half[0] < wide[0] && half[0] > 717.);
        canvas.review = None;
        assert_eq!(frame(&mut canvas, 33), half);
        let back = frame(&mut canvas, 48);
        assert!(back[0] > half[0] && back[0] < wide[0]);
        canvas.review = Some(ReviewState::default());
        assert_eq!(frame(&mut canvas, 48), back);
        assert_eq!(frame(&mut canvas, 208), [717., 873., 1.]);
        assert!(!canvas.sidebar.moving());
        canvas.review = None;
        assert_eq!(frame(&mut canvas, 220), [717., 873., 1.]);
        assert_eq!(frame(&mut canvas, 340), wide);
        assert!(!canvas.sidebar.moving());
    }
}

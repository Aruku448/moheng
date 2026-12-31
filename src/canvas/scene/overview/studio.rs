//! Work view, project panorama and expandable creation trees. History stores
//! exploration independently of the active player.
use super::{
    Action, CLEAR, Canvas, EventLoopProxy, FontSet, Frame, Gallery, Key, NamedKey, Op, Overview,
    Request, UserEvent, Viewer, op, rgb,
};
use crate::canvas::scene::{Icon, Jacket, Library, cover_style, display_title, opacity, palette};
use crate::lineage::MediaKind;

mod arrange;
mod art;
mod design;
mod editions;
mod feature;
mod tree;
pub(in crate::canvas) use design::Design;
pub(in crate::canvas) use feature::Shelf;
type Proxy = EventLoopProxy<UserEvent>;
type Color = [f32; 4];

const HEAD: f32 = 56.;
const FOOT: f32 = 56.;
const W: f32 = 300.;
const DX: f32 = 410.;
const DY: f32 = 226.;
const EW: f32 = 2. * DX + W;
const EH: f32 = 3. * DY;

#[derive(Default, Clone)]
pub(super) struct State {
    pub(super) away: bool,
    explore: bool,
    editions: editions::Session,
    pub(super) feature: feature::State,
    trials: bool,
    editor: arrange::Editor,
    spotlight: Option<panorama::Spotlight>,
    visible_work: Option<String>,
    recent: recent::Panel,
    in_tree: bool,
    tree: tree::Tree,
    other_trees: std::collections::BTreeMap<String, tree::Tree>,
    span: [f32; 2],
    anchor: Option<String>,
    overview: View,
    before_fit: Option<View>,
    center: [f32; 2],
    fit: f32,
    rows: usize,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct View {
    pan: [f32; 2],
    zoom: f32,
}
impl Default for View {
    fn default() -> Self {
        Self {
            pan: [0.; 2],
            zoom: 1.,
        }
    }
}

impl State {
    fn view(&mut self) -> &mut View {
        if self.editions.showing {
            &mut self.editions.camera
        } else if self.in_tree {
            &mut self.tree.camera
        } else {
            &mut self.overview
        }
    }
    fn constrain(&mut self) {
        if self.editions.showing {
            let v = &mut self.editions.camera;
            let bound = 100_000_000. * v.zoom;
            v.pan = v.pan.map(|p| p.clamp(-bound, bound));
            return;
        }
        if self.in_tree {
            self.tree.constrain();
            return;
        }
        // The viewport may travel past the last card to make room for a fork.
        let v = &mut self.overview;
        let bound = 100_000_000. * v.zoom;
        v.pan = v.pan.map(|p| p.clamp(-bound, bound));
    }
    fn zoom(&mut self, point: [f32; 2], step: f32) {
        if self.in_tree && !self.editions.showing {
            self.tree.interrupt();
        }
        let center = self.center;
        let fit = self.fit.max(0.01);
        let floor = if self.editions.showing {
            0.18
        } else if self.in_tree {
            self.tree.camera.zoom.min(0.32)
        } else {
            self.overview.zoom.min(0.18)
        };
        let v = self.view();
        let next = (v.zoom * 1.16f32.powf(step)).clamp(floor, 2.4);
        for i in 0..2 {
            v.pan[i] += ((point[i] - center[i]) / fit - v.pan[i]) * (1. - next / v.zoom);
        }
        v.zoom = next;
        self.constrain();
    }
    fn selected(&self, map: &Overview) -> Option<usize> {
        if self.in_tree {
            self.tree.selection(map).map(|p| p.0)
        } else {
            None
        }
    }
    fn step(&mut self, delta: i8) {
        if self.in_tree {
            self.tree.interrupt();
            self.tree.camera.pan[1] -= self.span[1] * 0.80 * delta as f32;
            self.constrain();
        } else {
            let (first, last) = self.vertical_range();
            let v = &mut self.overview;
            let step = if self.span[1] > 0. {
                (self.span[1] / (v.zoom * DY)).floor().clamp(1., 3.)
            } else {
                3.
            };
            let pos = (-v.pan[1] / (v.zoom * DY)).round() + step * delta as f32;
            v.pan[1] = -(pos * DY).clamp(first, last) * v.zoom;
        }
    }
}

impl Gallery {
    pub(in crate::canvas) const DRAG_THRESHOLD: f32 = 5.;

    pub(in crate::canvas) fn viewing_changes(&self) -> bool {
        let s = &self.studio;
        !s.away && (s.recent.open || (s.explore && !s.in_tree && s.spotlight.is_none()))
    }
    pub(in crate::canvas) fn panorama() -> Self {
        let mut g = Self::default();
        g.studio.explore = true;
        g
    }

    pub(in crate::canvas) fn return_to_tree(&mut self, m: &Overview) {
        let s = &mut self.studio;
        s.editions.showing = false;
        s.editor.close();
        s.away = false;
        s.explore = true;
        s.feature.menu = false;
        s.recent.open = false;
        self.filter = None;
        self.return_to_board = false;
        if s.tree.selection(m).is_some() {
            s.in_tree = true;
        } else if let Some(i) = m
            .entry
            .or_else(|| s.feature.selected(m))
            .or_else(|| feature::opening(m))
        {
            self.explore_work(m, &m.works[i].identity.work_id);
        }
    }
    pub(in crate::canvas) fn resume_tree(&mut self, m: &Overview, id: &str) {
        let mut studio = std::mem::take(&mut self.studio);
        studio.editor.close();
        studio.away = false;
        studio.feature.menu = false;
        studio.recent.open = false;
        *self = Self {
            studio,
            ..Self::default()
        };
        self.explore_work(m, id);
    }
    pub(in crate::canvas) fn explore_work(&mut self, m: &Overview, id: &str) {
        if let Some(i) = m.works.iter().position(|w| w.identity.work_id == id) {
            self.studio.editions.showing = false;
            self.studio.explore = true;
            self.studio.feature.focus(m, i);
            self.studio.visit(m, i);
            self.studio.reveal(m, i);
        }
    }
    pub(in crate::canvas) fn origin(&mut self, point: [f32; 2]) -> [f32; 2] {
        if self.studio.away {
            [0., self.offset]
        } else if self.studio.recent.open {
            [0., self.studio.recent.first as f32]
        } else if self.studio.editions.showing {
            self.studio.editions.camera.pan
        } else if !self.studio.explore {
            self.studio.feature.origin(point)
        } else if self.studio.in_tree {
            self.studio.tree.hold();
            self.studio.tree.camera.pan
        } else {
            self.studio.overview.pan
        }
    }
    pub(in crate::canvas) fn drag_to(&mut self, origin: [f32; 2], [dx, dy]: [f32; 2]) {
        if self.naming() {
            return;
        }
        if self.studio.away {
            self.scroll_to(origin[1] - dy / self.unit);
        } else if self.studio.recent.open {
            self.studio.recent.drag(origin[1], dy / self.unit);
        } else if !self.studio.explore && !self.studio.editions.showing {
            self.studio.feature.drag(origin, dx, dy)
        } else if dx.hypot(dy) > Self::DRAG_THRESHOLD {
            let s = &mut self.studio;
            if s.in_tree && !s.editions.showing {
                s.tree.interrupt();
            }
            s.view().pan = [origin[0] + dx / s.fit, origin[1] + dy / s.fit];
            s.constrain();
        }
    }
    pub(in crate::canvas) fn wheel(&mut self, point: [f32; 2], step: f32) {
        if self.naming() {
            return;
        }
        if self.organizing() && self.studio.editor.moving() {
            let s = &mut self.studio;
            s.overview.pan[1] += step.clamp(-3., 3.) * DY * s.overview.zoom;
            s.constrain();
            return;
        }
        if self.studio.away {
            self.scroll_to(self.offset - step * 85.);
        } else if self.studio.recent.open {
            self.studio.recent.wheel(step);
        } else if !self.studio.explore && !self.studio.editions.showing {
            self.studio.feature.wheel(point, step)
        } else {
            self.studio.zoom(point, step.clamp(-3., 3.));
        }
    }
    pub(super) fn board_action(&mut self, action: Op, map: &Overview, viewer: &mut Viewer) {
        let returning = self.studio.away;
        if returning {
            if !self.behind {
                self.behind = true;
                self.toggle_wall(viewer);
            }
            self.behind = false;
            self.filter = None;
            self.related = None;
            self.tab = 0;
            self.offset = 0.;
            self.scope = 0;
            self.studio.away = false;
            self.return_to_board = false;
        }
        let s = &mut self.studio;
        if matches!(
            action,
            Op::Node(_)
                | Op::Panorama
                | Op::ChangedWork(_)
                | Op::Feature(_)
                | Op::Explore
                | Op::Trials
                | Op::Trails
        ) {
            s.editions.showing = false;
        }
        match action {
            Op::Editions(cmd) => s.editions.act(map, cmd, s.span),
            Op::Zoom(0) if s.editions.showing => s.editions.reset(),
            Op::Arrange(edit) => s.edit(map, edit),
            Op::FitSpace if s.source_page().is_some() => s.overview = View::default(),
            Op::FitSpace => s.fit_space(map),
            Op::Locate(i) => {
                if s.source_page().is_some() {
                    s.unfocus();
                    if let Some(r) = s.editor.row(i) {
                        s.trials &= s.editor.trial(map, r);
                    }
                }
                s.locate_item(map, i);
            }
            Op::Panorama => {
                s.explore = true;
                s.in_tree = false;
            }
            Op::SpotlightLinks(i) => s.spotlight(map, i, false),
            Op::Sources(i) => s.spotlight(map, i, true),
            Op::Unfocus => s.unfocus(),
            Op::Changes => {
                if !s.recent.open && s.recent.work.take().is_some() {
                    s.recent.first = 0;
                }
                s.recent.open = !s.recent.open;
            }
            Op::AllChanges => {
                s.recent.open = true;
                s.recent.work = None;
                s.recent.first = 0;
            }
            Op::BrowseChanges(delta) => s.recent.step(delta),
            Op::ChangeAt(i) => {
                s.recent.open = true;
                s.recent.work = Some(map.works[i].identity.work_id.clone());
                s.recent.first = 0;
            }
            Op::ChangedWork(i) => {
                s.unfocus();
                s.explore = true;
                s.in_tree = false;
                s.recent.open = false;
                s.feature.focus(map, i);
                s.frame_change(map, i);
            }
            Op::Explore => {
                if s.explore
                    && let Some(i) = s.selected(map)
                {
                    s.feature.focus(map, i);
                }
                if s.explore {
                    s.explore = false;
                } else if let Some(i) = s.feature.selected(map) {
                    s.reveal(map, i);
                    s.visit(map, i);
                } else {
                    s.explore = true;
                }
            }
            Op::Feature(i) => {
                if s.explore && !s.in_tree {
                    s.anchor = Some(map.works[i].identity.work_id.clone());
                }
                s.explore = false;
                s.feature.focus(map, i);
            }
            Op::Previous
            | Op::ShelfMove(_)
            | Op::ShelfFilter(_)
            | Op::Connections(_)
            | Op::More => s.feature.action(action),
            Op::Node(i) => {
                if returning || !s.explore {
                    s.reveal(map, i);
                    s.visit(map, i);
                } else {
                    if !s.in_tree {
                        s.feature.focus(map, i);
                        s.anchor = Some(map.works[i].identity.work_id.clone());
                    }
                    s.enter(map, i);
                }
            }
            Op::TreeFit if s.in_tree => s.tree.fit(map, s.span),
            Op::TreePick(_) | Op::TreeToggle(..) | Op::TreeFold(_) | Op::TreeExpand(_) => {
                s.tree_action(map, action)
            }
            Op::Trails => {
                s.in_tree = !s.in_tree && s.tree.selection(map).is_some();
            }
            Op::Trials => {
                s.unfocus();
                s.in_tree = false;
                s.trials = !s.trials;
                s.before_fit = None;
                s.overview = View::default();
            }
            Op::Zoom(0) => {
                if s.in_tree {
                    s.tree.interrupt();
                } else {
                    s.turn_sources(Some(0));
                    s.before_fit = None;
                }
                *s.view() = View::default()
            }
            Op::Zoom(v) => s.zoom(s.center, v as f32),
            Op::Step(d) if !s.in_tree && s.source_page().is_some() => s.turn_sources(Some(d)),
            Op::Step(d) => s.step(d),
            _ => {}
        }
    }

    pub(super) fn board_key(&mut self, map: &Overview, key: &Key, ctrl: bool) -> Option<Action> {
        if self.organizing()
            && let Some(action) = self.edit_key(key, ctrl)
        {
            return Some(action);
        }
        let s = &mut self.studio;
        if s.recent.open {
            return s.recent.key(key);
        }
        if !ctrl && matches!(key, Key::Character(k) if k.eq_ignore_ascii_case("d")) {
            return Some(op(Op::Changes));
        }
        if s.editions.showing {
            return s.editions.key(map, key, ctrl, s.span);
        }
        if !ctrl
            && !s.editor.editing()
            && matches!(key, Key::Character(k) if k.eq_ignore_ascii_case("v"))
            && let Some(cmd) = s.version_entry(map)
        {
            return Some(cmd);
        }
        if !s.explore {
            return s.feature.key(map, key, ctrl);
        }
        let visible = || {
            s.visible_work
                .as_ref()
                .and_then(|id| map.works.iter().position(|w| &w.identity.work_id == id))
        };
        let cmd = match key {
            Key::Named(NamedKey::Escape | NamedKey::Backspace) if s.in_tree => s.tree.escape(map),
            Key::Named(NamedKey::Escape | NamedKey::Backspace) if s.spotlight.is_some() => {
                Op::Unfocus
            }
            Key::Named(NamedKey::Escape) if s.trials => Op::Trials,
            Key::Named(NamedKey::Backspace | NamedKey::Escape) => return None,
            Key::Named(NamedKey::PageDown) => Op::Step(1),
            Key::Named(NamedKey::PageUp) => Op::Step(-1),
            Key::Named(NamedKey::Home) => Op::Zoom(0),
            Key::Named(NamedKey::End) => {
                if s.in_tree {
                    s.tree_action(map, s.tree.locate());
                } else if s.source_page().is_some() {
                    s.turn_sources(None);
                } else {
                    s.end_space();
                }
                return Some(Action::Idle);
            }
            Key::Named(
                k @ (NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::ArrowDown
                | NamedKey::ArrowUp),
            ) => {
                if s.in_tree {
                    s.tree.interrupt();
                }
                let p = &mut s.view().pan;
                match k {
                    NamedKey::ArrowLeft => p[0] += 85.,
                    NamedKey::ArrowRight => p[0] -= 85.,
                    NamedKey::ArrowDown => p[1] -= 85.,
                    _ => p[1] += 85.,
                }
                s.constrain();
                return Some(Action::Idle);
            }
            Key::Named(NamedKey::Enter) if s.in_tree => return s.tree.confirm(map),
            Key::Named(NamedKey::Enter) => return visible().map(|i| op(Op::Feature(i))),
            Key::Character(k) => match k.to_ascii_lowercase().as_str() {
                "t" | "r" | "q" => return None,
                "o" if !s.in_tree => Op::Arrange(crate::canvas::Edit::Toggle),
                "g" if !s.in_tree => return visible().map(|i| op(Op::Node(i))),
                "i" if !s.in_tree && s.source_page().is_some() => Op::Unfocus,
                "i" if !s.in_tree => return visible().map(|i| op(Op::Sources(i))),
                "x" if !s.in_tree && s.spotlight.is_some() => Op::Unfocus,
                "x" if !s.in_tree => return visible().map(|i| op(Op::SpotlightLinks(i))),
                "g" => Op::Explore,
                "c" if !s.in_tree => {
                    return visible().map(|i| Action::Open(map.works[i].carriers[0].open()));
                }
                "c" if s.in_tree => {
                    return s
                        .tree
                        .selection(map)
                        .map(|(i, k)| Action::Open(map.works[i].carriers[k].open()));
                }
                "a" => Op::Enjoy,
                "b" => Op::Behind,
                "p" => Op::Trails,
                "l" => return Some(Action::Open(Request::Work(map.project.clone()))),
                "1" | "2" | "3" => Op::Tab((k.as_bytes()[0] - b'1') as usize),
                "f" if ctrl => Op::Find,
                "f" if s.in_tree => Op::TreeFit,
                "f" => Op::FitSpace,
                "/" => Op::Find,
                "+" | "=" => Op::Zoom(1),
                "-" => Op::Zoom(-1),
                "0" => Op::Zoom(0),
                _ => return Some(Action::Idle),
            },
            _ => return Some(Action::Idle),
        };
        Some(op(cmd))
    }
}

mod graph;
mod panorama;
mod recent;
mod space;
mod views;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pointer_zoom_keeps_the_world_anchor_and_focus_has_its_own_camera() {
        let mut s = State {
            fit: 1.25,
            center: [650., 400.],
            rows: 19,
            ..State::default()
        };
        s.step(1);
        let at = [320., 245.];
        let world = |s: &State| {
            [0, 1].map(|k| ((at[k] - s.center[k]) / s.fit - s.overview.pan[k]) / s.overview.zoom)
        };
        let before = world(&s);
        s.zoom(at, 2.);
        for (a, b) in before.into_iter().zip(world(&s)) {
            assert!((a - b).abs() < 0.001);
        }
        s.in_tree = true;
        s.zoom(at, -2.);
        assert!(s.tree.camera.zoom < 1. && s.overview.zoom > 1.);
        s.in_tree = false;
        s.zoom(at, -2.);
        assert!((s.overview.pan[1] + 3. * DY).abs() < 0.001);
    }

    #[test]
    fn last_partial_page_and_empty_project_stay_reachable() {
        let mut s = State {
            rows: 4,
            ..State::default()
        };
        s.step(1);
        assert_eq!(s.overview.pan[1], -DY);
        s.step(-1);
        assert_eq!(s.overview.pan[1], 0.);
        s.rows = 0;
        s.step(1);
        assert_eq!(s.overview.pan[1], 0.);
    }
}

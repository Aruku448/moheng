//! The project and its directions stay in view while works move through the
//! viewport. Branch colours denote browsing groups. Only labelled edges are
//! backed by relations, and only those labels have a proof hit target.
use super::*;
use crate::canvas::Edit;
use crate::canvas::scene::mix;
use graph::jacket;
mod joins;
mod sources;
mod wires;

pub(super) const WIDTH: f32 = 1296.;
pub(super) const CARD: f32 = 216.;
pub(super) const HEIGHT: f32 = 138.;

pub(super) const STRIDE: f32 = 314.;

// A temporary lens preserves the unfiltered camera, including on disk.
// Keep work IDs in history because a refresh can renumber every row.
#[derive(Clone)]
pub(super) struct Spotlight {
    pub(super) id: String,
    pub(super) original: View,
    pub(super) before_fit: Option<View>,
    source_page: Option<sources::SourcePage>,
}

impl State {
    pub(super) fn spotlight(&mut self, m: &Overview, i: usize, sources: bool) {
        if sources && m.panorama.sources(i).is_empty() {
            return;
        }
        if !m.studio.incident[i]
            .iter()
            .any(|&k| m.panorama.row(m.studio.links[k].other(i)).is_some())
        {
            return;
        }
        self.unfocus();
        self.spotlight = Some(Spotlight {
            id: m.works[i].identity.work_id.clone(),
            original: self.overview.clone(),
            before_fit: self.before_fit.take(),
            source_page: sources.then(sources::SourcePage::default),
        });
        self.overview = View::default();
    }
    pub(super) fn unfocus(&mut self) {
        if let Some(l) = self.spotlight.take() {
            self.overview = l.original;
            self.before_fit = l.before_fit;
        }
    }
    pub(super) fn directions(&mut self, m: &Overview) -> (Option<usize>, Vec<usize>) {
        self.editor.ensure(m);
        if let Some(focus) = &mut self.spotlight {
            if let Some(work) = m.works.iter().position(|w| w.identity.work_id == focus.id) {
                let rows = if let Some(page) = &mut focus.source_page {
                    page.rows(m, work, &self.editor)
                } else {
                    let mut rows = std::collections::BTreeSet::new();
                    for &k in &m.studio.incident[work] {
                        if let Some(row) = self.editor.row(m.studio.links[k].other(work)) {
                            rows.insert(row);
                        }
                    }
                    rows.into_iter().collect()
                };
                if !rows.is_empty() {
                    return (Some(work), rows);
                }
            }
            self.unfocus();
        }
        (
            None,
            (0..self.editor.rows().len())
                .filter(|&r| !self.trials || self.editor.trial(m, r))
                .collect(),
        )
    }

    // Keep keyboard navigation on a visible jacket, even after paging,
    // zooming into a single column or filtering away the selection.
    pub(super) fn on_screen(&self, m: &Overview, rows: &[usize]) -> Option<usize> {
        let v = &self.overview;
        let preferred = self
            .anchor
            .as_ref()
            .and_then(|id| m.works.iter().position(|w| &w.identity.work_id == id))
            .or_else(|| self.feature.selected(m))
            .or_else(|| feature::opening(m));
        let mut closest = None;
        let mut best = f32::INFINITY;
        for (k, &r) in rows.iter().enumerate() {
            let row = &self.editor.rows()[r];
            for (col, p) in row.items.iter().enumerate() {
                let i = p.work;
                let [x, y] = self.item_at(k, row, col);
                let x = x * v.zoom + v.pan[0];
                let y = y * v.zoom + v.pan[1];
                if x.abs() > self.span[0] * 0.5 + CARD * v.zoom * 0.4
                    || y.abs() > self.span[1] * 0.5 + HEIGHT * v.zoom * 0.4
                {
                    continue;
                }
                if preferred == Some(i) {
                    return Some(i);
                }
                let d = x * x + y * y;
                if d < best {
                    closest = Some(i);
                    best = d;
                }
            }
        }
        closest
    }
}

fn row_tone(parent: Option<usize>, row: usize) -> usize {
    row + usize::from(parent.is_some_and(|p| p % 5 == row % 5))
}

fn colour(p: crate::canvas::scene::Colors, index: usize) -> Color {
    let swatches = if p.ground[0] < 0.5 {
        [0xe4b77e, 0x8ad4c4, 0xc8b0ff, 0x99c8f5, 0xf19eac]
    } else {
        [0x965719, 0x127369, 0x7150af, 0x365c9b, 0x9c475f]
    };
    rgb(swatches[index % swatches.len()])
}

// Only group equivalent carrier pairs, never conflate a mention with reuse.
fn link(m: &Overview, a: usize, b: usize) -> Vec<usize> {
    let s = &m.studio;
    // A single source can have hundreds of children. Scan the shorter list
    // so looking up all their proof badges doesn't rescan that fan per child.
    let (a, b) = if s.incident[a].len() > s.incident[b].len() {
        (b, a)
    } else {
        (a, b)
    };
    let links = s.incident[a]
        .iter()
        .copied()
        .filter(|&k| s.links[k].other(a) == b);
    let Some(first) = links.clone().min_by_key(|&k| {
        let l = &s.links[k];
        (
            l.direct.is_none(),
            !matches!(l.label, "采用" | "依据" | "生成"),
            l.from_file + l.to_file,
        )
    }) else {
        return vec![];
    };
    let chosen = &s.links[first];
    links
        .filter(|&k| {
            let l = &s.links[k];
            l.from == chosen.from
                && l.label == chosen.label
                && l.direct.is_some() == chosen.direct.is_some()
        })
        .collect()
}

// A saved fork is a navigation hint. Recheck the current pair every frame:
// the first work may have moved, or a revision may have removed its evidence.
fn fork_link(m: &Overview, anchor: usize, first: usize) -> Vec<usize> {
    let mut group = link(m, anchor, first);
    group.retain(|&k| m.studio.links[k].guides_layout(m));
    group
}

impl Frame<'_> {
    pub(super) fn panorama_nav(
        &mut self,
        m: &Overview,
        s: &State,
        [w, h]: [f32; 2],
        _back: bool,
        status: Option<&str>,
    ) {
        let p = self.colors;
        if s.editor.editing() {
            self.edit_nav(m, s, [w, h]);
            self.panorama_pager(s, w, h - 32.);
            return;
        }
        let mut x = 28.;
        let project = m.title.split('　').next().unwrap_or(&m.project);
        let title = if w < 825. {
            "项目全景".into()
        } else {
            format!("{project}   /   项目全景")
        };
        self.text([x, 34.], w - 610., 16., true, p.ink, &title);
        x = w - 556.;
        if s.spotlight.is_some() {
            let label = if s.source_page().is_some() {
                "收起来源"
            } else {
                "取消聚焦"
            };
            self.chip([x, 9., 142., 36.], label, false, op(Op::Unfocus));
        } else {
            self.switch_label(
                [x, 27.],
                "全部方向",
                !s.trials,
                if s.trials {
                    op(Op::Trials)
                } else {
                    Action::Idle
                },
            );
            self.switch_label(
                [x + 96., 27.],
                "含尝试",
                s.trials,
                if s.trials {
                    Action::Idle
                } else {
                    op(Op::Trials)
                },
            );
        }
        self.nav_item(
            [w - 378., 27., 103.],
            Icon::Grid,
            "整理 O",
            op(Op::Arrange(Edit::Toggle)),
        );
        self.chip([w - 265., 9., 92., 36.], "切换项目", false, op(Op::Tab(3)));
        let n = m.changes.items.len();
        let left = w - 162.;
        let bounds = [left, 9., 136., 36.];
        let fill = self.hover_ink(bounds, op(Op::Changes), p.wash, p.border);
        let bright = if n > 0 { p.accent } else { p.ink };
        self.panel(bounds, 10., fill, CLEAR);
        self.text([left + 16., 32.], 76., 14., true, bright, "上次以来");
        if n > 0 {
            self.change_count([left + 109., 27.], n);
        } else {
            self.glyph(left + 112., 27., Icon::Next, bright);
        }
        let y = h - 32.;
        let help_x = 28.;
        let help = if w < 805. {
            "点封面进树  ·  点连线查证据"
        } else if let Some(page) = s.source_page() {
            if page.multiple() {
                "点关系查证据   ·   翻页看其他来源   ·   Esc 返回原位"
            } else {
                "点关系查证据   ·   点封面进树   ·   Esc 返回原位"
            }
        } else if s.overview.zoom < 0.36 {
            "点缩略位置回到作品   ·   F 还原视角   ·   Home 回到起点"
        } else if w < 1160. {
            "点封面进树  ·  点连线查证据  ·  虚线仅表示链接"
        } else if s.spotlight.is_some() {
            "亮起的作品有直接联系   ·   点标记查证据   ·   虚线仅表示链接"
        } else {
            "点封面进树   ·   点标题看作品   ·   点连线查证据   ·   I 看来源   ·   虚线仅表示链接"
        };
        self.text(
            [help_x, y + 5.],
            (w - 418. - help_x).max(1.),
            14.,
            false,
            p.muted,
            s.editor.problem().or(status).unwrap_or(help),
        );
        self.panorama_pager(s, w, y);
    }
    fn panorama_pager(&mut self, s: &State, w: f32, y: f32) {
        self.zoom_bar([w - 394., y], s.zoom_level(), |d| op(Op::Zoom(d)));
        let turn = |d| {
            s.source_page()
                .is_none_or(|page| page.can_turn(d))
                .then(|| op(Op::Step(d)))
        };
        self.round_icon([w - 189., y], Icon::Back, turn(-1));
        self.chip(
            [w - 166., y - 18., 95., 36.],
            if s.source_page().is_some() {
                "复位  F"
            } else if s.before_fit.is_some() {
                "还原  F"
            } else {
                "全览  F"
            },
            s.before_fit.is_some(),
            op(Op::FitSpace),
        );
        self.round_icon([w - 47., y], Icon::Next, turn(1));
    }
    pub(super) fn paths(
        &mut self,
        m: &Overview,
        lib: &mut Library<'_>,
        rows: &[usize],
        focus: Option<usize>,
        clip: [f32; 2],
        s: &State,
    ) {
        if let (Some(work), Some(page)) = (focus, s.source_page()) {
            self.sources(m, lib, s, work, page);
            return;
        }
        let mid = [
            -s.overview.pan[0] / s.overview.zoom,
            -s.overview.pan[1] / s.overview.zoom,
        ];
        let half = s.span.map(|v| 0.5 * v / s.overview.zoom);
        let top = (clip[0] - self.offset[1]) / self.scale;
        let bottom = (clip[1] - self.offset[1]) / self.scale;
        let in_view = |[x, y]: [f32; 2]| {
            (x - mid[0]).abs() < half[0] + 130. && y + 98. > top && y - 47. < bottom
        };
        let crossing = |a: [f32; 2], b: [f32; 2]| {
            (0..2).all(|i| {
                a[i].min(b[i]) < mid[i] + half[i] + 150. && a[i].max(b[i]) > mid[i] - half[i] - 150.
            })
        };
        let tiny = s.overview.zoom < 0.36;
        let editing = s.editor.editing();
        let center = if s.filtered() {
            mid[1].clamp(0., rows.len().saturating_sub(3) as f32 * DY)
        } else {
            0.
        };
        let mut cards = Vec::new();
        let mut labels = Vec::new();
        let mut routes = joins::Routes::default();
        let mut spine = [center - 23.; 2];
        // Routes and their proof targets are drawn behind covers. An offscreen
        // direction is not a reason to discard a visible member of that path.
        for (rank, &r) in rows.iter().enumerate() {
            let lane = &s.editor.rows()[r];
            let ink = colour(self.colors, row_tone(lane.parent, r));
            let label = s.label_at(rank, lane);
            let mut proof = Vec::new();
            let end = [label[0] - 54., label[1]];
            if let Some(parent) = lane.parent.filter(|_| !s.filtered()) {
                let from = parent;
                let parent = &s.editor.rows()[parent];
                let anchor = lane
                    .fork
                    .and_then(|i| s.editor.location(i))
                    .filter(|&(r, _)| r == from)
                    .map(|(_, c)| parent.items[c]);
                if let Some(anchor) = anchor {
                    let at = anchor.at.map(|v| v as f32);
                    if crossing(at, label) {
                        if !editing && let Some(first) = lane.items.first() {
                            if tiny {
                                // The compact fork already connects these
                                // work positions, regardless of its direction.
                                routes.fork(anchor.work, first.work);
                                routes.fork(first.work, anchor.work);
                            } else {
                                proof = fork_link(m, anchor.work, first.work);
                            }
                        }
                        let forward = proof
                            .first()
                            .map(|&k| m.studio.links[k].from == anchor.work);
                        if let Some(&k) = proof.first() {
                            let l = &m.studio.links[k];
                            routes.fork(l.from, l.to);
                        }
                        self.fork_curve(at, label, ink, forward);
                    }
                } else {
                    let start = [parent.at[0] as f32 + 50., parent.at[1] as f32];
                    if crossing(start, end) {
                        self.branch_curve(start, end, ink, 0.78);
                    }
                }
            } else {
                let root = center - 23.;
                let y = if (label[1] - root).abs() <= DY + 3. {
                    root
                } else {
                    label[1] - (label[1] - root).signum() * 106.
                };
                let start = if y == root { [-448., root] } else { [-388., y] };
                spine[0] = spine[0].min(y);
                spine[1] = spine[1].max(y);
                if in_view(label) && crossing(start, end) {
                    self.branch_curve(start, end, ink, 0.57);
                }
            }
            if in_view(label) {
                labels.push((r, label, ink, proof));
            }
            let mut prev = None;
            for (c, item) in lane.items.iter().enumerate() {
                let pos = s.item_at(rank, lane, c);
                if in_view(pos) {
                    cards.push((item.work, pos, ink));
                }
                if let Some((a, i)) = prev {
                    if crossing(a, pos) {
                        routes.neighbours((i, a), (item.work, pos), ink);
                    }
                } else if crossing(label, pos) {
                    let start = [label[0] + 52., label[1]];
                    let end = [pos[0] - 108., pos[1]];
                    if (end[0] - start[0]).abs() > 6. || (end[1] - start[1]).abs() > 6. {
                        self.branch_curve(start, end, ink, 0.38);
                    }
                }
                prev = Some((pos, item.work));
            }
        }
        if spine[1] > spine[0] && spine[1] > top && spine[0] < bottom {
            let ink = opacity(self.colors.muted, 0.24);
            self.line([-448., center - 23.], [-388., center - 23.], 1.2, ink);
            self.line(
                [-388., spine[0].max(top.min(spine[1]))],
                [-388., spine[1].min(bottom.max(spine[0]))],
                1.2,
                ink,
            );
        }
        if focus.is_none() && !editing {
            let viewport = [mid[0] - half[0], top, mid[0] + half[0], bottom];
            routes.join(self, m, &cards, labels.iter().map(|l| l.1), tiny, viewport);
        }
        routes.finish(self, m, tiny);
        let mut slot = 0;
        for (r, at, ink, proof) in labels {
            let row = &s.editor.rows()[r];
            if tiny {
                self.panel([at[0] - 48., at[1] - 28., 96., 56.], 24., ink, CLEAR);
                continue;
            }
            self.panel([at[0] - 57., at[1] - 3.5, 7., 7.], 3.5, ink, CLEAR);
            self.direction_name(s, r, at, &row.title, ink);
            if !proof.is_empty() {
                self.fork_badge(m, &proof, at, ink);
            }
        }
        for (i, at, ink) in cards {
            let [x, y] = [at[0] - CARD * 0.5, at[1] + 25.];
            if tiny {
                let rect = [x, y - 94., CARD, HEIGHT];
                let hot = self.hit(rect, op(Op::Locate(i)));
                self.panel(
                    rect,
                    17.,
                    opacity(ink, if hot { 1. } else { 0.64 }),
                    if s.editor.pinned(i) {
                        self.colors.ink
                    } else {
                        CLEAR
                    },
                );
                continue;
            }
            self.work_tile(m, lib, s, (i, 0), slot, [x, y]);
            if let Some(origin) = focus {
                self.emphasize(m, origin, i, [x, y - 94.]);
            }
            slot += 1;
        }
        if tiny {
            self.panel(
                [-642., center - 94., 180., 185.],
                34.,
                self.colors.accent,
                CLEAR,
            );
            return;
        }
        if editing {
            self.edit_preview(m, lib, s, center, slot);
            return;
        }
        if !in_view([-550., center]) {
            return;
        }
        if let Some(i) = focus {
            let j = jacket(m, i, 0);
            let rect = [-646., center - 109., 186., 171.];
            let over = self.hit(rect, op(Op::Node(i)));
            let pic = lib.tile(&j, rect);
            self.jacket_tile(&j, &pic, slot, rect);
            let p = self.colors;
            self.text(
                [-646., center - 125.],
                192.,
                14.,
                true,
                p.accent,
                "从这件作品看",
            );
            self.fitted(
                [-646., center + 92.],
                198.,
                21.,
                15.,
                if over { p.accent } else { p.ink },
                j.title,
            );
            self.chip(
                [-646., center + 107., 148., 36.],
                "返回全景  Esc",
                false,
                op(Op::Unfocus),
            );
        } else {
            self.project_jacket(m, lib, s, center, slot);
        }
    }

    fn emphasize(&mut self, m: &Overview, origin: usize, i: usize, [x, y]: [f32; 2]) {
        let p = self.colors;
        if i == origin {
            return;
        }
        let group = link(m, i, origin);
        let Some(&k) = group.first() else {
            self.panel(
                [x, y - 4., CARD, HEIGHT + 4.],
                11.,
                opacity(p.ground, 0.60),
                CLEAR,
            );
            return;
        };
        let l = &m.studio.links[k];
        let label = if l.direct.is_none() {
            "链接".to_owned()
        } else if l.from == origin {
            format!("去向 · {}", l.label)
        } else {
            format!("来源 · {}", l.label)
        };
        let width = self.measure_title(&label, 13.) + 24.;
        let rect = [x + 8., y + HEIGHT - 40., width, 30.];
        let hover = self.hit(rect, Action::Open(m.link_proof(&group)));
        self.panel(rect, 15., if hover { p.ink } else { p.accent }, CLEAR);
        self.centered(
            [rect[0] + 0.5 * width, rect[1] + 15.],
            width - 8.,
            13.,
            p.ground,
            &label,
        );
    }

    fn project_jacket(
        &mut self,
        m: &Overview,
        lib: &mut Library<'_>,
        s: &State,
        center: f32,
        slot: usize,
    ) {
        let p = self.colors;
        let title = m.title.split('　').next().unwrap_or(&m.project);
        let hot = self.control([-646., center - 150., 198., 286.], op(Op::Tab(3)));
        let items: Vec<_> = s
            .editor
            .rows()
            .iter()
            .filter_map(|r| r.items.get(1).or_else(|| r.items.first()).map(|p| p.work))
            .take(4)
            .collect();
        // A project is a collection. Never give a single trial the appearance
        // of being the origin of everything else in the project.
        let note = m
            .title
            .split_once('　')
            .map_or("项目全景", |(_, note)| note);
        self.text([-646., center - 137.], 212., 14., true, p.muted, note);
        let y = center - 121.;
        for (n, &i) in items.iter().enumerate() {
            let j = jacket(m, i, 0);
            let rect = match items.len() {
                1 => [-646., y, 192., 192.],
                2 => [-646., y + n as f32 * 99., 192., 93.],
                3 if n == 2 => [-646., y + 99., 192., 93.],
                _ => [
                    -646. + (n % 2) as f32 * 99.,
                    y + (n / 2) as f32 * 99.,
                    93.,
                    93.,
                ],
            };
            let pic = lib.tile(&j, rect);
            self.jacket_tile(&j, &pic, slot + n, rect);
        }
        self.fitted(
            [-646., center + 106.],
            223.,
            23.,
            16.,
            mix(p.ink, p.accent, hot),
            title,
        );
        let n = m.panorama.count;
        let attempts = m.panorama.attempts;
        let meta = if s.trials {
            format!("{attempts} 组尝试")
        } else {
            format!("{n} 组作品与材料 · {attempts} 组尝试")
        };
        self.text([-646., center + 132.], 222., 14., false, p.muted, &meta);
    }

    fn work_tile(
        &mut self,
        m: &Overview,
        lib: &mut Library<'_>,
        s: &State,
        (i, carrier): (usize, usize),
        slot: usize,
        [x, y]: [f32; 2],
    ) {
        let p = self.colors;
        let mut j = jacket(m, i, carrier);
        let book = m.evolutions.iter().find(|b| b.work == i);
        let cover = book
            .and_then(|b| b.stages.iter().find(|s| s.guide == carrier))
            .and_then(|s| s.cover);
        if book.is_some() {
            j.title = &m.works[i].identity.work_title;
            if let Some(k) = cover {
                j.media = Some(&m.media[k]);
            }
        }
        if s.editor.editing() {
            self.edit_tile(s, lib, &j, i, slot, [x, y]);
            return;
        }
        let owner = self.hits.len();
        let hot = self.control([x, y - 96., CARD, HEIGHT], op(Op::Node(i)));
        let yy = y - 94.;
        let rect = [x, yy, CARD, HEIGHT];
        let selected = s.anchor.as_ref() == Some(&m.works[i].identity.work_id);
        if selected || hot > 0. {
            let amount = if selected { 1. } else { hot };
            self.panel(
                [x - 5., yy - 5., CARD + 10., HEIGHT + 10.],
                15.,
                opacity(p.accent, 0.12 * amount),
                opacity(p.accent, amount),
            );
        }
        let pic = lib.tile(&j, rect);
        self.jacket_tile(&j, &pic, slot, rect);
        if j.status == "文件" {
            let entry = j
                .media
                .map(|pic| pic.decisions())
                .unwrap_or_else(|| m.works[i].carriers[carrier].decisions());
            self.decision_badge(owner, rect, entry);
        }
        let active = self.control([x, y + 45., CARD, 53.], op(Op::Feature(i)));
        let color = mix(p.ink, p.accent, hot.max(active));
        let pinned = s.editor.pinned(i);
        if pinned {
            self.pin_icon([x + CARD - 11., y + 63.], p.accent);
        }
        self.fitted(
            [x, y + 70.],
            CARD - if pinned { 28. } else { 4. },
            19.,
            15.,
            color,
            j.title,
        );
        let card = &m.studio.cards[i];
        let mut meta = j.subtitle();
        if card.attempt && !meta.contains("尝试") {
            meta.push_str("   ·   尝试");
        }
        let versions = &m.works[i].identity.versions;
        if book.is_some() {
            self.chip(
                [x, y + 74., 119., 27.],
                &format!("{} 版 · 看演变", versions.len()),
                true,
                editions::command(crate::canvas::EditionAction::Show(i, None)),
            );
            if s.spotlight.is_none() && sources::needs_button(m, i) {
                self.source_button(m, i, [x + CARD - 88., y + 74.]);
            }
        } else if s.spotlight.is_none() && sources::needs_button(m, i) {
            self.source_button(m, i, [x + CARD - 88., y + 74.]);
            let compact = meta.replace("   ·   ", "  ");
            self.text([x, y + 92.], CARD - 92., 13., false, p.muted, &compact);
        } else {
            self.text([x, y + 92.], CARD, 14., false, p.muted, &meta);
        }
        if s.source_page().is_none()
            && let Some((n, count)) = m.changes.badge(i)
        {
            let change = &m.changes.items[n];
            let extra = if count > 1 {
                format!("{} +{}", change.label, count - 1)
            } else {
                change.label.to_owned()
            };
            let label = &extra;
            let width = self.measure_title(label, 13.) + 22.;
            let tag = [x + 8., yy + 8., width, 26.];
            let fill = self.hover_ink(tag, op(Op::ChangeAt(i)), p.accent, p.ink);
            self.panel(tag, 13., fill, CLEAR);
            self.centered(
                [tag[0] + width * 0.5, tag[1] + 13.],
                width - 10.,
                13.,
                p.ground,
                label,
            );
        }
        if s.spotlight.is_none()
            && m.studio.incident[i]
                .iter()
                .any(|&k| m.panorama.row(m.studio.links[k].other(i)).is_some())
        {
            let area = [x + 8., y + 2., 91., 34.];
            let over = self.control(area, op(Op::SpotlightLinks(i)));
            if hot > 0. || over > 0. {
                let c = rgb(0xffffff);
                self.panel(
                    area,
                    10.,
                    mix(opacity(rgb(0x101019), 0.87), rgb(0x30292b), over),
                    CLEAR,
                );
                self.glyph(x + 27., y + 19., Icon::Graph, c);
                self.text([x + 43., y + 24.], 54., 14., true, c, "看联系");
            }
        }
        let media = j.media.is_some();
        let (label, cmd) = if let Some(k) = cover {
            ("查看大图", op(Op::Preview(k)))
        } else {
            feature::playing_carrier(m, i, carrier, lib.viewer)
        };
        let cx = x + CARD - 24.;
        let cy = yy + HEIGHT - 24.;
        let over = self.hover == Some(self.hits.len());
        let amount = self.control([cx - 20., cy - 20., 40., 40.], cmd);
        if hot > 0. || amount > 0. || media {
            self.media_mark([cx, cy], Icon::preview(j.media), amount);
            if over {
                self.chip_label([cx - 70., cy], label);
            }
        }
    }
    fn chip_label(&mut self, [x, y]: [f32; 2], label: &str) {
        self.panel([x - 45., y - 15., 90., 30.], 15., self.colors.paper, CLEAR);
        self.centered([x, y], 82., 13., self.colors.ink, label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lineage::test_overview;
    use std::fs;

    #[test]
    fn a_fork_uses_the_recorded_direction_and_loses_its_badge_when_only_a_link_remains() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Book");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("seed.md"), "# 起点").unwrap();
        let file = root.join("later.md");
        fs::write(
            &file,
            "# 试作\n\n见[起点](seed.md)。\n\n采用了[起点](seed.md)。",
        )
        .unwrap();
        let pair = |m: &Overview| {
            ["seed.md", "later.md"].map(|name| {
                m.works
                    .iter()
                    .position(|w| w.identity.path.ends_with(name))
                    .unwrap()
            })
        };
        let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
        let [a, b] = pair(&m);
        let group = fork_link(&m, a, b);
        assert_eq!(group, fork_link(&m, b, a));
        let l = &m.studio.links[group[0]];
        assert_eq!((l.from, l.to, l.label), (a, b, "采用"));
        let source = &m.relations[l.direct.unwrap()].evidence[0];
        assert_eq!((source.file.as_str(), source.line), ("Book/later.md", 5));
        assert!(matches!(m.link_proof(&group), Request::Proof(key) if key == source.key));

        fs::write(&file, "# 试作\n\n未采用[起点](seed.md)。").unwrap();
        let m = test_overview(tmp.path(), &[], "Book");
        let [a, b] = pair(&m);
        assert!(!link(&m, a, b).is_empty());
        assert!(fork_link(&m, a, b).is_empty());
    }

    #[test]
    fn a_seed_highlights_each_documented_branch_but_not_the_next_hop() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Album");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("seed.md"), "# 起点").unwrap();
        for name in ["画面", "音乐", "对白", "分镜", "诗译", "设计"] {
            fs::write(
                root.join(format!("{name}.md")),
                format!("# {name}\n\n采用了[起点](seed.md)。"),
            )
            .unwrap();
        }
        fs::write(root.join("end.md"), "# 回顾\n\n采用了[对白](对白.md)。").unwrap();
        let m = test_overview(tmp.path(), &[root.display().to_string()], "Album");
        let work = |name: &str| {
            m.works
                .iter()
                .position(|w| w.identity.path.ends_with(name))
                .unwrap()
        };
        let i = work("seed.md");
        let mut g = Gallery::panorama();
        g.studio.overview.pan = [-30., -65.];
        g.studio.overview.zoom = 1.4;
        let before = g.bookmark(&m).unwrap();
        let mut viewer = Viewer::default();
        g.board_action(Op::SpotlightLinks(i), &m, &mut viewer);
        let (root, rows) = g.studio.directions(&m);
        assert_eq!(root, Some(i));
        assert!(rows.len() >= 2);
        let links: Vec<_> = rows
            .iter()
            .flat_map(|&r| g.studio.editor.rows()[r].items.iter().map(|p| &p.work))
            .filter(|&&j| !link(&m, j, i).is_empty())
            .collect();
        assert_eq!(links.len(), 6);
        assert!(!links.contains(&&work("end.md")));
        assert_eq!(before, g.bookmark(&m).unwrap());
        g.board_action(Op::Unfocus, &m, &mut viewer);
        assert_eq!(g.studio.overview.pan, [-30., -65.]);
        assert_eq!(g.studio.overview.zoom, 1.4);
    }

    #[test]
    fn a_change_reveals_the_distant_work_and_does_not_consume_it_on_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Book");
        fs::create_dir(&root).unwrap();
        for n in 0..30 {
            fs::write(root.join(format!("{n}.md")), format!("# 片段 {n}")).unwrap();
        }
        let roots = [root.display().to_string()];
        let load = || test_overview(tmp.path(), &[], "Book");
        let initial = test_overview(tmp.path(), &roots, "Book");
        assert!(initial.changes.first);
        initial.changes.acknowledge().unwrap();
        let i = initial.panorama.lanes.last().unwrap().works[0];
        let path = tmp.path().join(&initial.works[i].identity.path);
        let body = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("{body}\n\n新的段落")).unwrap();
        let m = load();
        assert_eq!(m.changes.items.len(), 1);
        let work = m.changes.items[0].work.unwrap();
        let mut g = Gallery::panorama();
        let mut viewer = Viewer::default();
        let (_, rows) = g.studio.directions(&m);
        g.studio.span = [WIDTH, EH];
        g.studio.rows = rows.len();
        g.studio.anchor = Some(m.works[work].identity.work_id.clone());
        assert_ne!(g.studio.on_screen(&m, &rows), Some(work));
        g.board_action(Op::ChangeAt(work), &m, &mut viewer);
        assert!(g.viewing_changes() && g.studio.recent.open);
        assert_eq!(
            g.studio.recent.work.as_ref(),
            Some(&m.works[work].identity.work_id)
        );
        g.board_action(Op::AllChanges, &m, &mut viewer);
        assert!(g.studio.recent.work.is_none() && g.studio.recent.open);
        g.board_action(Op::ChangedWork(work), &m, &mut viewer);
        assert!(!g.studio.recent.open);
        assert_eq!(g.studio.on_screen(&m, &rows), Some(work));
        let pan = g.studio.overview.pan;
        g.board_action(Op::Node(work), &m, &mut viewer);
        assert!(!g.viewing_changes());
        g.board_action(Op::Changes, &m, &mut viewer);
        assert!(g.viewing_changes());
        g.board_action(Op::Changes, &m, &mut viewer);
        g.board_action(Op::Trails, &m, &mut viewer);
        assert_eq!(g.studio.overview.pan, pan);
        assert_eq!(load().changes.items.len(), 1);
        m.changes.acknowledge().unwrap();
        assert!(load().changes.items.is_empty());
    }
}

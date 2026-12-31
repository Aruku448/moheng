//! Native project canvas, media wall and searchable material browser.
//! All three share a project and participate in the same reader history.
use super::{Action, CLEAR, Canvas, Colors, FontSet, Frame, Request, rgb};
use crate::{UserEvent, canvas::viewer::Viewer};
use crate::{
    canvas::GalleryAction as Op,
    lineage::{Overview, Relation, Work},
};
use winit::event_loop::EventLoopProxy;
use winit::keyboard::{Key, NamedKey};
mod studio;
pub(in crate::canvas) use studio::{Design, Shelf};
mod wall;

const TOP: f32 = 62.;
const FOOT: f32 = 44.;
const GAP: f32 = 16.;
const CARD: f32 = 144.;
const PAIR: f32 = 126.;

#[derive(Clone, Default)]
pub(in crate::canvas) struct Gallery {
    studio: studio::State,
    behind: bool,
    wall: wall::Wall,
    tab: usize,
    scope: usize,
    spotlight: usize,
    filter: Option<String>,
    return_to_board: bool,
    related: Option<String>,
    pub(in crate::canvas) offset: f32,
    pub(in crate::canvas) unit: f32,
    max: f32,
    page: f32,
}
fn op(o: Op) -> Action {
    Action::Gallery(o)
}

impl Gallery {
    pub(in crate::canvas) fn scroll_to(&mut self, y: f32) {
        self.offset = y.clamp(0., self.max);
    }
    pub(in crate::canvas) fn searching(&self) -> bool {
        self.filter.is_some() || self.naming()
    }
    pub(in crate::canvas) fn commit(&mut self, text: &str) {
        if self.naming() {
            self.type_name(text);
            return;
        }
        if let Some(q) = &mut self.filter
            && q.len() < 256
        {
            q.extend(text.chars().filter(|c| !c.is_control()).take(128));
            self.offset = 0.;
        }
    }
    fn results(&self, map: &Overview) -> Vec<(usize, usize)> {
        let q = self.filter.as_deref().unwrap_or("").trim().to_lowercase();
        let mut matches = map
            .works
            .iter()
            .enumerate()
            .filter(|(_, work)| {
                self.filter.is_some()
                    || match self.scope {
                        1 => work.identity.status == "文件",
                        2 => work.identity.status == "仅有记录",
                        3 => !matches!(work.identity.status, "文件" | "仅有记录"),
                        _ => true,
                    }
            })
            .filter_map(|(w, work)| {
                let card = &map.studio.cards[w];
                work.matching(&q)
                    .or_else(|| {
                        (card.role.contains(&q)
                            || card.preview.to_lowercase().contains(&q)
                            || (q == "尝试" && card.attempt))
                            .then_some((4, 0))
                    })
                    .map(|(score, carrier)| (score, w, carrier))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|m| m.0);
        matches.into_iter().map(|(_, i, c)| (i, c)).collect()
    }
    pub(in crate::canvas) fn action(
        &mut self,
        action: Op,
        map: &Overview,
        viewer: &mut Viewer,
        proxy: &EventLoopProxy<UserEvent>,
        cursor: f32,
    ) {
        if action != Op::More {
            self.studio.feature.menu = false;
        }
        match action {
            Op::Editions(_)
            | Op::Arrange(_)
            | Op::FitSpace
            | Op::Locate(_)
            | Op::Board
            | Op::TreeFold(_)
            | Op::TreeToggle(..)
            | Op::TreeExpand(_)
            | Op::TreeFit
            | Op::TreePick(_)
            | Op::Explore
            | Op::Feature(_)
            | Op::Previous
            | Op::More
            | Op::ShelfMove(_)
            | Op::Connections(_)
            | Op::ShelfFilter(_)
            | Op::Node(_)
            | Op::Trails
            | Op::Panorama
            | Op::SpotlightLinks(_)
            | Op::Sources(_)
            | Op::Unfocus
            | Op::Changes
            | Op::AllChanges
            | Op::BrowseChanges(_)
            | Op::ChangedWork(_)
            | Op::ChangeAt(_)
            | Op::Trials
            | Op::Step(_)
            | Op::Zoom(_) => {
                self.board_action(action, map, viewer);
                return;
            }
            Op::Preview(i) => {
                self.studio.away = true;
                self.behind = false;
                self.toggle_wall(viewer);
                self.scope = 0;
                self.offset = 0.;
                self.wall_action(Op::Preview(i), map, viewer, proxy, cursor);
                return;
            }
            Op::Behind | Op::Enjoy => {
                self.studio.away = true;
                self.behind = matches!(action, Op::Behind);
                self.toggle_wall(viewer);
                return;
            }
            Op::Scope(scope) => self.scope = scope,
            Op::Tab(t) => {
                self.studio.away = true;
                if !self.behind {
                    self.behind = true;
                    self.toggle_wall(viewer);
                }
                self.scope = 0;
                self.tab = t;
                self.filter = None;
                self.related = None;
            }
            Op::Spotlight(i) => {
                self.spotlight = i;
                return;
            }
            Op::Find => {
                if self.filter.is_some() && self.return_to_board {
                    self.board_action(Op::Board, map, viewer);
                    return;
                }
                self.return_to_board = !self.studio.away;
                if !self.studio.away {
                    self.studio.away = true;
                    self.behind = true;
                    self.toggle_wall(viewer);
                    self.tab = 2;
                }
                self.close_expanded();
                if self.tab == 3 {
                    self.tab = 0;
                }
                self.filter = if self.filter.is_some() {
                    None
                } else {
                    Some(String::new())
                }
            }
            Op::Filter(id) => {
                if !self.studio.away {
                    self.studio.away = true;
                    self.behind = true;
                    self.toggle_wall(viewer);
                }
                self.scope = 0;
                self.tab = 1;
                self.filter = None;
                self.related = Some(id);
            }
            Op::NextProject => {
                self.studio.away = true;
                self.close_expanded();
                self.scope = 0;
                self.tab = if self.tab == 3 { 0 } else { 3 };
                self.filter = None;
                self.related = None;
            }
            Op::ScrollTop => {}
            other => return self.wall_action(other, map, viewer, proxy, cursor),
        }
        self.offset = 0.;
    }

    pub(in crate::canvas) fn key(
        &mut self,
        map: &Overview,
        key: &Key,
        ctrl: bool,
    ) -> Option<Action> {
        if !self.studio.away {
            return self.board_key(map, key, ctrl);
        }
        if let Some(q) = &mut self.filter {
            match key {
                Key::Named(NamedKey::Escape) => return Some(op(Op::Find)),
                Key::Named(NamedKey::Backspace) => {
                    q.pop();
                    self.offset = 0.;
                }
                Key::Named(NamedKey::Space) if q.len() < 256 => {
                    q.push(' ');
                    self.offset = 0.;
                }
                Key::Named(NamedKey::Enter) => {
                    if !self.behind {
                        return self.wall_enter(map);
                    }
                    if let Some(&(i, c)) = self.results(map).first() {
                        return Some(Action::Open(map.works[i].carriers[c].open()));
                    }
                }
                Key::Character(s) if !ctrl && q.len() < 256 => {
                    q.push_str(s);
                    self.offset = 0.;
                }
                _ => {}
            }
        } else if !self.behind {
            return self.wall_key(map, key, ctrl);
        } else {
            match key {
                Key::Named(NamedKey::Escape) if self.related.is_some() => {
                    return Some(op(Op::Tab(1)));
                }
                Key::Named(NamedKey::Escape) if self.tab == 3 => return Some(op(Op::Board)),
                Key::Named(NamedKey::Escape) if self.tab != 0 => return Some(op(Op::Tab(0))),
                Key::Named(NamedKey::Escape) => return Some(op(Op::Board)),
                Key::Named(NamedKey::Backspace) => return None,
                Key::Named(NamedKey::Tab) => return Some(op(Op::Tab((self.tab + 1) % 3))),
                Key::Character(k) => match k.to_ascii_lowercase().as_str() {
                    "t" | "r" | "q" => return None,
                    "/" => return Some(op(Op::Find)),
                    "f" if ctrl => return Some(op(Op::Find)),
                    "l" => return Some(Action::Open(Request::Work(map.project.clone()))),
                    "p" => return Some(op(Op::Board)),
                    "a" => return Some(op(Op::Enjoy)),
                    "1" | "2" | "3" => return Some(op(Op::Tab((k.as_bytes()[0] - b'1') as usize))),
                    "j" => self.scroll_to(self.offset + 85.),
                    "k" => self.scroll_to(self.offset - 85.),
                    _ => {}
                },
                _ => {}
            }
        }
        match key {
            Key::Named(NamedKey::Home) => self.scroll_to(0.),
            Key::Named(NamedKey::End) => self.scroll_to(self.max),
            Key::Named(NamedKey::PageDown) => self.scroll_to(self.offset + self.page),
            Key::Named(NamedKey::PageUp) => self.scroll_to(self.offset - self.page),
            Key::Named(NamedKey::ArrowDown) => self.scroll_to(self.offset + 80.),
            Key::Named(NamedKey::ArrowUp) => self.scroll_to(self.offset - 80.),
            _ => {}
        }
        // A handled non-navigation key must never reach the reader's shortcuts.
        Some(Action::Idle)
    }
}

impl Frame<'_> {
    fn project_bar(&mut self, map: &Overview, g: &Gallery, w: f32, _back: bool) {
        let p = self.colors;
        self.panel([0., 0., w, TOP], 0., p.ground, CLEAR);
        if let Some(q) = &g.filter {
            self.panel([26., 10., w - 160., 40.], 10., p.wash, p.accent);
            let hint = if q.is_empty() {
                "输入作品、文件名或版号    ·    Enter 打开首项".to_owned()
            } else {
                format!("{q}  ▏")
            };
            self.text([42., 36.], w - 195., 15., false, p.ink, &hint);
            self.chip([w - 122., 11., 96., 38.], "结束查找", false, op(Op::Find));
        } else {
            let mut x = 28.;
            for (i, name) in [
                "作品与版本".to_owned(),
                format!("创作脉络   {}", map.relations.len()),
                format!("全部材料   {}", map.works.len()),
            ]
            .iter()
            .enumerate()
            {
                x += self.switch_label([x, 30.], name, g.tab == i, op(Op::Tab(i)));
            }
            if w > 880. {
                self.text(
                    [x + 8., 35.],
                    w - x - 176.,
                    14.,
                    false,
                    p.muted,
                    &format!("{} 个本地文件", map.files),
                );
            }
            self.chip(
                [w - 146., 12., 120., 36.],
                "切换项目",
                g.tab == 3,
                op(Op::NextProject),
            );
        }
    }

    // Abstract category marks, drawn from paths (never remote thumbnails).
    fn cover(&mut self, x: f32, y: f32, work: &Work) {
        let category = work.category;
        let motif = match category {
            "试映记录" | "影像" | "分镜稿" => 1,
            "录音" | "试听记录" => 2,
            "工程" | "图像" => 3,
            "代码" | "资料" => 4,
            _ if work.caption.contains("诗译") => 2,
            _ => 0,
        };
        let (bg, fg) = match motif {
            1 => (0x844532, 0xffdbb4),
            2 => (0x354a70, 0xb2d6ff),
            3 => (0x625380, 0xe4d5ff),
            4 => (0x474c39, 0xd7e9a0),
            _ => (0x19504d, 0xbdeade),
        };
        let fg = rgb(fg);
        self.panel([x, y, 62., 78.], 7., rgb(bg), CLEAR);
        let seed = work.identity.work_id.bytes().last().unwrap_or(3) as f32;
        match motif {
            1 => {
                for i in 0..7 {
                    for a in [6., 51.] {
                        self.panel([x + a, y + 7. + i as f32 * 10., 5., 5.], 1., fg, CLEAR);
                    }
                }
                for b in [11., 34., 57.] {
                    self.line([x + 16., y + b], [x + 46., y + b], 1.4, fg);
                }
                self.line([x + 17., y + 31.], [x + 30., y + 20.], 1.6, fg);
                self.line([x + 30., y + 20.], [x + 45., y + 31.], 1.6, fg);
                self.panel([x + 36., y + 39., 9., 9.], 4.5, fg, CLEAR);
            }
            2 => {
                for i in 0..15 {
                    let u = i as f32;
                    let a = (u * 0.73 + seed).sin().abs() * 13. + (u * 0.22).sin() * 11. + 2.;
                    self.line(
                        [x + 10. + 3. * u, y + 39. - a],
                        [x + 10. + 3. * u, y + 39. + a],
                        1.5,
                        fg,
                    );
                }
            }
            3 => {
                for i in 0..5 {
                    let d = i as f32 * 4.;
                    self.panel([x + 10. + d, y + 17. + d, 26., 29.], 4., CLEAR, fg);
                }
            }
            4 => {
                for j in 0..4 {
                    for i in 0..3 {
                        self.panel(
                            [x + 12. + 14. * i as f32, y + 14. + 14. * j as f32, 9., 9.],
                            2.,
                            if (i + j) % 3 == 0 { fg } else { CLEAR },
                            fg,
                        );
                    }
                }
            }
            _ => {
                self.line([x + 10., y + 1.], [x + 10., y + 77.], 1., fg);
                for i in 0..5 {
                    let a = y + 20. + i as f32 * 8.;
                    self.line(
                        [x + 20., a],
                        [x + 43. + (seed + i as f32).sin() * 7., a],
                        1.5,
                        fg,
                    );
                }
                self.line([x + 20., y + 63.], [x + 30., y + 63.], 2., fg);
            }
        }
    }

    fn work_card(&mut self, work: &Work, index: usize, c: usize, [x, y, w]: [f32; 3], focus: bool) {
        let p = self.colors;
        let id = &work.identity;
        let item = &work.carriers[c];
        let area = [x, y, w, CARD];
        let hover = self.hit(
            area,
            if focus {
                op(Op::Feature(index))
            } else {
                Action::Open(item.open())
            },
        );
        self.panel(
            area,
            12.,
            if hover { p.wash } else { p.paper },
            if hover { p.accent } else { p.border },
        );
        self.cover(x + 15., y + 14., work);
        let tx = x + 91.;
        let width = w - 103.;
        let mut version = if item.version == "未标版本" {
            item.category.to_owned()
        } else {
            format!("{}   ·   {}", item.category, item.version)
        };
        if item.status != "文件" {
            version.push_str(&format!("   ·   {}", item.status));
        }
        self.text([tx, y + 31.], width, 13., true, p.accent, &version);
        let (title, hint) =
            if id.work_title.chars().count() > 24 && item.caption.chars().count() < 22 {
                (&item.caption, &id.work_title)
            } else {
                (&id.work_title, &item.caption)
            };
        self.text([tx, y + 59.], width, 18., true, p.ink, title);
        let sub = if focus {
            "在画布中聚焦  ›"
        } else if c != 0 && item.status == "文件" {
            item.path.split_once('/').map(|(_, s)| s).unwrap_or(hint)
        } else {
            hint
        };
        self.text([tx, y + 83.], width, 13., false, p.muted, sub);
        self.line([x + 15., y + 104.], [x + w - 15., y + 104.], 1., p.border);
        let unit = if id.status == "文件" {
            "份文件"
        } else {
            "条记录"
        };
        let info = if id.versions.len() > 1 {
            format!("{} 个版本   ·   {} {unit}", id.versions.len(), work.files)
        } else if work.files > 1 {
            format!("{} {unit}", work.files)
        } else if id.status == "文件" {
            id.path
                .split_once('/')
                .map_or(id.path.as_str(), |(_, s)| s)
                .to_owned()
        } else {
            "原件未核验".to_owned()
        };
        let hover = self.hit([x + 3., y + 105., w - 114., 38.], op(Op::Node(index)));
        self.text([x + 15., y + 129.], 76., 14., hover, p.accent, "展开脉络");
        self.text([x + 93., y + 129.], w - 204., 13., false, p.muted, &info);
        let n = work.relations;
        if n > 0 {
            let active = self.hit(
                [x + w - 108., y + 105., 108., 38.],
                op(Op::Filter(id.work_id.clone())),
            );
            self.text(
                [x + w - 93., y + 129.],
                86.,
                14.,
                active,
                p.accent,
                &format!("{} 条关系  ›", n),
            );
        } else if let Some(key) = &item.reference {
            let active = self.hit(
                [x + w - 104., y + 105., 104., 38.],
                Action::Open(Request::Proof(key.clone())),
            );
            self.text(
                [x + w - 88., y + 129.],
                82.,
                14.,
                active,
                p.accent,
                "引用出处  ›",
            );
        } else {
            self.text(
                [x + w - 88., y + 129.],
                82.,
                14.,
                false,
                p.accent,
                "局部画布  ›",
            );
        }
    }

    fn relationship(&mut self, edge: &Relation, y: f32, w: f32) {
        let p = self.colors;
        let mid = (w * 0.225).clamp(157., 258.);
        let card = (w - 52. - mid) / 2.;
        let cy = y + PAIR / 2.;
        for (j, (path, side, color)) in [
            (&edge.from, &edge.source, p.accent),
            (&edge.to, &edge.product, p.output),
        ]
        .into_iter()
        .enumerate()
        {
            let x = 26. + (card + mid) * j as f32;
            let area = [x, y, card, PAIR];
            let hover = self.hit(area, Action::Open(side.open(path)));
            self.panel(
                area,
                13.,
                if hover { p.wash } else { p.paper },
                if hover { color } else { p.border },
            );
            let role = if j == 0 {
                "依据与输入"
            } else {
                "采用与输出"
            };
            self.panel([x + 18., y + 20., 7., 7.], 3.5, color, CLEAR);
            self.text(
                [x + 32., y + 29.],
                card - 43.,
                14.,
                true,
                color,
                &format!("{}    /    {}", role, path.split('/').next().unwrap_or("")),
            );
            self.text(
                [x + 17., y + 66.],
                card - 34.,
                21.,
                true,
                p.ink,
                &side.title,
            );
            let mut detail = if side.status == "文件" || side.status == "原路径已移动" {
                path.split_once('/')
                    .map_or(path.as_str(), |(_, s)| s)
                    .to_owned()
            } else {
                side.status.to_owned()
            };
            if side.version != "未标版本" {
                detail = format!("{}    ·    {}", side.version, detail);
            }
            self.text([x + 18., y + 99.], card - 35., 14., false, p.muted, &detail);
        }
        let to = w - 29. - card;
        self.line([26. + card, cy], [to, cy], 1.8, p.accent);
        self.panel([23. + card, cy - 3., 6., 6.], 3., p.accent, CLEAR);
        for dy in [-4., 4.] {
            self.line([to - 7., cy + dy], [to, cy], 1.9, p.accent);
        }
        let area = [w * 0.5 - mid * 0.5 + 4., y, mid - 8., PAIR];
        let hover = self.hit(area, Action::Open(edge.proof()));
        let x = w * 0.5;
        let width = edge.relation.chars().count() as f32 * 15.;
        self.text(
            [x - width / 2., cy - 14.],
            mid - 18.,
            15.,
            true,
            p.accent,
            edge.relation,
        );
        let proof = if edge.evidence.len() == 1 {
            format!("原文 · 第 {} 行", edge.evidence[0].line)
        } else {
            format!("核对 {} 条证据", edge.evidence.len())
        };
        self.text([x - 48., cy + 30.], mid - 13., 14., hover, p.muted, &proof);
        if hover {
            self.line([x - 48., cy + 36.], [x + 48., cy + 36.], 1., p.accent);
        }
    }
    fn group_title(&mut self, y: f32, title: &str) {
        let p = self.colors;
        self.panel([27., y + 3., 4., 18.], 2., p.accent, CLEAR);
        self.text([42., y + 19.], 440., 17., true, p.ink, title);
    }
}

enum Row {
    Topic(String),
    Cards(Vec<(usize, usize)>),
    Pair(usize),
    Empty(&'static str),
    Project(usize),
}

impl Gallery {
    fn rows(&self, map: &Overview, cols: usize) -> Vec<(Row, f32)> {
        let mut rows = Vec::new();
        let cards = |rows: &mut Vec<_>, list: &[(usize, usize)]| {
            for indices in list.chunks(cols) {
                rows.push((Row::Cards(indices.to_vec()), CARD + GAP));
            }
        };
        if self.filter.is_some() || self.tab == 2 {
            let list = self.results(map);
            rows.push((Row::Topic(format!("{} 项材料", list.len())), 48.));
            if list.is_empty() {
                rows.push((Row::Empty("没有匹配的材料"), 100.));
            }
            cards(&mut rows, &list);
        } else if self.tab == 3 {
            rows.push((Row::Topic("切换已登记项目".into()), 44.));
            for i in 0..map.projects.len() {
                rows.push((Row::Project(i), 62.));
            }
        } else if self.tab == 1 {
            let matches = map
                .relations
                .iter()
                .enumerate()
                .filter(|(_, r)| match self.scope {
                    1 => !r.code(),
                    2 => r.code(),
                    3 => r.cross(),
                    _ => true,
                })
                .filter(|(_, r)| {
                    self.related
                        .as_ref()
                        .is_none_or(|id| id == &r.source.work_id || id == &r.product.work_id)
                })
                .collect::<Vec<_>>();
            let title = if let Some(id) = &self.related {
                map.works
                    .iter()
                    .find(|w| w.identity.work_id == *id)
                    .map(|w| format!("{}  ·  {} 条关系", w.identity.work_title, matches.len()))
                    .unwrap_or_else(|| "未找到原作品".into())
            } else {
                format!("{} 条直接关系", matches.len())
            };
            rows.push((Row::Topic(title), 48.));
            if matches.is_empty() {
                rows.push((Row::Empty("当前范围内没有能核对的直接关系"), 100.));
            }
            for (index, _) in matches {
                rows.push((Row::Pair(index), PAIR + 22.));
            }
        } else {
            if !map.relations.is_empty() {
                rows.push((Row::Topic("创作脉络".into()), 42.));
                rows.push((
                    Row::Pair(self.spotlight.min(map.relations.len() - 1)),
                    PAIR + 30.,
                ));
            }
            if map.works.is_empty() {
                rows.push((Row::Empty("项目内暂无可展示的文件"), 100.));
            }
            for (title, list) in &map.lanes {
                rows.push((Row::Topic(title.to_string()), 38.));
                cards(&mut rows, &list.iter().map(|&i| (i, 0)).collect::<Vec<_>>());
                if let Some((_, h)) = rows.last_mut() {
                    *h += 12.;
                }
            }
        }
        rows
    }
}

impl Canvas {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::canvas) fn draw_gallery(
        &mut self,
        map: &Overview,
        fonts: &FontSet,
        [pw, ph, sf]: [f32; 3],
        dark: bool,
        back: bool,
        message: Option<&str>,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        let g = self.gallery.as_mut().unwrap();
        if !g.studio.away {
            self.draw_studio(map, fonts, [pw, ph, sf], dark, back, message, proxy);
            return;
        }
        if !g.behind {
            self.draw_wall(map, fonts, [pw, ph, sf], dark, back, message, proxy);
            return;
        }
        self.hits.clear();
        self.ink.begin();
        let unit = sf.min(pw / 610.).min(ph / 470.);
        let (w, h) = (pw / unit, ph / unit);
        let colors = Colors::new(dark);
        let mut f = Frame {
            ink: &mut self.ink,
            feedback: &mut self.feedback,
            fonts,
            hits: &mut self.hits,
            hover: self.hover,
            scale: unit,
            offset: [0.; 2],
            colors,
        };
        f.panel([0., 0., w, h], 0., colors.ground, CLEAR);
        let cols = (((w - 52. + GAP) / 297.).floor() as usize).clamp(2, 5);
        let card_w = (w - 52. - (cols - 1) as f32 * GAP) / cols as f32;
        let rows = g.rows(map, cols);
        let content = rows.iter().map(|(_, height)| height).sum::<f32>() + 36.;
        g.unit = unit;
        g.page = (h - TOP - FOOT - 44.).max(1.);
        g.max = (content - (h - TOP - FOOT)).max(0.);
        g.offset = g.offset.clamp(0., g.max);
        let mut y = TOP + 21. - g.offset;
        self.plot = [TOP * unit, ph - FOOT * unit];
        for (r, (row, height)) in rows.into_iter().enumerate() {
            if y > h - FOOT {
                break;
            }
            if y + height >= TOP {
                match row {
                    Row::Cards(list) => {
                        for (col, (index, carrier)) in list.into_iter().enumerate() {
                            f.work_card(
                                &map.works[index],
                                index,
                                carrier,
                                [26. + col as f32 * (card_w + GAP), y, card_w],
                                g.filter.is_some()
                                    && g.return_to_board
                                    && carrier == 0
                                    && map.works[index].identity.status == "文件",
                            );
                        }
                    }
                    Row::Topic(title) => {
                        f.group_title(y, &title);
                        if r == 0 && g.filter.is_none() {
                            if g.tab == 0 && !map.relations.is_empty() {
                                let n = map.relations.len();
                                let idx = g.spotlight.min(n - 1);
                                f.text(
                                    [w - 198., y + 18.],
                                    91.,
                                    14.,
                                    false,
                                    colors.muted,
                                    &format!("{:02}   /   {:02}", idx + 1, n),
                                );
                                f.chevron(
                                    w - 94.,
                                    y - 5.,
                                    false,
                                    (n > 1).then(|| op(Op::Spotlight((idx + n - 1) % n))),
                                );
                                f.chevron(
                                    w - 56.,
                                    y - 5.,
                                    true,
                                    (n > 1).then(|| op(Op::Spotlight((idx + 1) % n))),
                                );
                            } else if g.related.is_none() && matches!(g.tab, 1 | 2) {
                                let choices = if g.tab == 1 {
                                    ["全部", "文档", "代码", "跨项目"]
                                } else {
                                    ["全部", "本地文件", "仅有记录", "未收录"]
                                };
                                let bw = ((w - 210.) * 0.25).min(105.);
                                for (i, name) in choices.iter().enumerate() {
                                    f.button(
                                        [w - 18. - (4 - i) as f32 * bw, y - 5., bw - 8., 34.],
                                        name,
                                        op(Op::Scope(i)),
                                        g.scope == i,
                                    );
                                }
                            } else if g.related.is_some() {
                                f.button(
                                    [w - 154., y - 4., 126., 33.],
                                    "查看全部关系",
                                    op(Op::Tab(1)),
                                    false,
                                );
                            }
                        }
                    }
                    Row::Pair(i) => f.relationship(&map.relations[i], y, w),
                    Row::Project(i) => {
                        let project = &map.projects[i];
                        f.button(
                            [26., y, w - 52., 48.],
                            project,
                            if project == &map.project {
                                op(Op::Board)
                            } else {
                                Action::Open(Request::Overview(project.clone()))
                            },
                            project == &map.project,
                        );
                    }
                    Row::Empty(s) => f.text([45., y + 54.], w - 76., 16., false, colors.muted, s),
                }
            }
            y += height;
        }
        for hit in &mut *f.hits {
            let y = hit.area[1].max(self.plot[0]);
            hit.area[3] = ((hit.area[1] + hit.area[3]).min(self.plot[1]) - y).max(0.);
            hit.area[1] = y;
        }
        if g.max > 0. {
            let track = h - TOP - FOOT;
            let size = (track * track / content).max(24.);
            f.panel(
                [w - 9., TOP + (track - size) * g.offset / g.max, 5., size],
                2.5,
                colors.border,
                CLEAR,
            );
        }
        f.project_bar(map, g, w, back);
        f.panel([0., h - FOOT, w, FOOT], 0., colors.paper, CLEAR);
        f.line([0., h - FOOT], [w, h - FOOT], 1., colors.border);
        let note = if map.skipped_texts > 0 {
            "部分文本未解析，关系可能不全"
        } else if g.filter.is_some() {
            "按文件名或版本查找   ·   Enter 打开首项   ·   Esc 退出"
        } else if g.tab == 1 {
            "点击两端打开对应文件   ·   点击箭头核对证据   ·   代码声明未验证运行"
        } else {
            "点击作品打开局部画布   ·   点击箭头核对证据   ·   R 刷新"
        };
        f.text(
            [27., h - 17.],
            w - 136.,
            14.,
            false,
            colors.muted,
            message.unwrap_or(note),
        );
        if g.offset > 0. {
            f.button(
                [w - 109., h - 37., 83., 30.],
                "回顶部",
                op(Op::ScrollTop),
                false,
            );
        }
    }
}

//! Work-first view of the same immutable overview. A jacket is decoration.
//! Navigation and citations only come from the selected file and graph.
use super::*;
mod chrome;
mod draw;

#[derive(Clone, Default)]
pub(in crate::canvas::scene::overview) struct State {
    current: Option<String>,
    previous: Vec<(String, usize, usize, usize)>,
    filter: usize,
    start: usize,
    first: usize,
    pub(in crate::canvas::scene::overview) menu: bool,
    // Hit regions and scroll extents from the last frame, in device pixels.
    split: [f32; 2],
    stride: [f32; 2],
    columns: usize,
    limits: [usize; 2],
    wheel_delta: [f32; 2],
}

fn style(m: &Overview, i: usize) -> &'static str {
    let card = &m.studio.cards[i];
    cover_style(card.role, &card.title, &card.preview, card.attempt)
}

pub(super) fn primary(map: &Overview, i: usize) -> (&'static str, Action) {
    let card = &map.studio.cards[i];
    let file = &map.works[i].carriers[0];
    if let Some(k) = map.studio.media[i] {
        let label = match map.media[k].kind {
            MediaKind::Image => "查看大图",
            MediaKind::Video => "播放视频",
            MediaKind::Audio => "试听音频",
        };
        (label, op(Op::Preview(k)))
    } else if let Some(key) = card.proof.as_ref().filter(|_| card.role.ends_with("记录")) {
        ("查看记录", Action::Open(Request::Proof(key.clone())))
    } else if let Some(md) = &file.markdown {
        ("阅读原文", Action::ReadMarkdown(md.clone()))
    } else if let Some(key) = &card.proof {
        ("查看摘录", Action::Open(Request::Proof(key.clone())))
    } else if let Some(key) = card
        .citation
        .as_ref()
        .map(|c| &c.key)
        .or(file.reference.as_ref())
    {
        ("查看出处", Action::Open(Request::Proof(key.clone())))
    } else {
        ("局部画布", Action::Open(file.open()))
    }
}

pub(super) fn playing_primary(map: &Overview, i: usize, viewer: &Viewer) -> (&'static str, Action) {
    playing_carrier(map, i, 0, viewer)
}

// A work's representative can change. A recorded adoption still points
// to its original carrier, even when a newer version now has a preview.
pub(super) fn playing_carrier(
    map: &Overview,
    i: usize,
    carrier: usize,
    viewer: &Viewer,
) -> (&'static str, Action) {
    let file = &map.works[i].carriers[carrier];
    let (label, action) = if carrier == 0 {
        primary(map, i)
    } else if let Some(k) = map.media.iter().position(|a| a.file_id == file.file_id) {
        ("预览", op(Op::Preview(k)))
    } else if let Some(md) = &file.markdown {
        ("阅读原文", Action::ReadMarkdown(md.clone()))
    } else {
        ("局部画布", Action::Open(file.open()))
    };
    if let Action::Gallery(Op::Preview(k)) = action
        && map.media[k].kind != MediaKind::Image
        && viewer
            .display_for(&map.media[k])
            .is_some_and(|d| d.error.is_none())
    {
        ("回到播放", action)
    } else {
        (label, action)
    }
}

// Choose a documented outcome on a prominent path. Isolated media and works
// with no outward links remain reachable, including on single-work projects.
pub(super) fn opening(map: &Overview) -> Option<usize> {
    if let Some(book) = map.evolutions.first() {
        return Some(book.work);
    }
    let s = &map.studio;
    s.rows
        .iter()
        .flatten()
        .copied()
        .filter(|&i| map.works[i].identity.status == "文件")
        .min_by_key(|&i| {
            let outcome = s.incident[i].iter().any(|&k| {
                let l = &s.links[k];
                l.to == i
                    && l.to_file == 0
                    && l.direct.is_some()
                    && matches!(l.label, "采用" | "依据" | "生成")
            });
            (
                !outcome,
                s.media[i].is_none(),
                !s.cards[i].role.ends_with("记录"),
            )
        })
        .or_else(|| s.rows.iter().flatten().next().copied())
}

fn manuscript(role: &str) -> bool {
    matches!(
        role,
        "演出本" | "文稿" | "分镜" | "诗译" | "回顾" | "设计" | "来源"
    )
}

// Compute the order once per loaded projection. The rail is a starting point,
// never an assertion of a link between consecutive works.
#[derive(Default)]
pub(in crate::canvas) struct Shelf {
    order: Vec<usize>,
}
impl Shelf {
    fn prepare(&mut self, m: &Overview) {
        if !self.order.is_empty() {
            return;
        }
        self.order.extend(m.studio.rows.iter().flatten().copied());
        self.order.sort_by_cached_key(|&i| {
            let role = style(m, i);
            let id = &m.works[i].identity;
            let rank = match role {
                _ if m.studio.media[i].is_some() => 0,
                "演出本" | "诗译" if id.versions.len() > 1 => 1,
                "星夜" => 2,
                "光海" => 3,
                "试听记录" | "试映记录" => 4,
                "构想" => 5,
                "文稿" | "分镜" | "诗译" | "演出本" | "回顾" | "实验" | "设计" | "工程" => {
                    6
                }
                "代码" | "数据" | "索引" => 9,
                _ => 8,
            };
            (
                id.status != "文件",
                rank,
                std::cmp::Reverse(id.versions.len()),
            )
        });
        // Interleave distinct media and manuscripts before repeated types.
        let mut seen = std::collections::HashSet::new();
        let mut head = Vec::new();
        let mut rest = Vec::new();
        for &i in &self.order {
            if seen.insert(style(m, i)) {
                head.push(i)
            } else {
                rest.push(i)
            }
        }
        // Let an experiment share the first row with the multi-edition
        // works, even if the most prominent path starts with manuscripts.
        if head.len() > 2
            && !m.studio.cards[head[0]].attempt
            && let Some(at) = head.iter().position(|&i| m.studio.cards[i].attempt)
        {
            head[1..=at].rotate_right(1);
        }
        head.extend(rest);
        self.order = head;
    }
    fn items(&self, m: &Overview, focus: usize, filter: usize) -> Vec<usize> {
        self.order
            .iter()
            .copied()
            .filter(|&i| {
                i != focus
                    && match filter {
                        1 => manuscript(m.studio.cards[i].role),
                        2 => m.studio.cards[i].attempt,
                        _ => true,
                    }
            })
            .collect()
    }
}

impl State {
    pub(super) fn selected(&self, m: &Overview) -> Option<usize> {
        let id = self.current.as_ref()?;
        m.works.iter().position(|w| &w.identity.work_id == id)
    }
    pub(super) fn focus(&mut self, m: &Overview, i: usize) {
        let id = &m.works[i].identity.work_id;
        if self.current.as_ref() == Some(id) {
            return;
        }
        if let Some(prev) = self.current.replace(id.clone()) {
            if self.previous.len() >= 80 {
                self.previous.remove(0);
            }
            self.previous
                .push((prev, self.filter, self.start, self.first));
        }
        self.first = 0;
        self.wheel_delta = [0.; 2];
    }
    fn region(&self, [x, y]: [f32; 2]) -> usize {
        if self.menu {
            2
        } else if y >= self.split[1] {
            0
        } else if x >= self.split[0] {
            1
        } else {
            2
        }
    }
    pub(super) fn origin(&self, point: [f32; 2]) -> [f32; 2] {
        let region = self.region(point);
        [
            region as f32,
            if region == 0 { self.start } else { self.first } as f32,
        ]
    }
    fn offset(&mut self, region: usize, value: f32) {
        let pos = (value.round() as usize).min(self.limits[region]);
        if region == 0 {
            self.start = pos;
        } else {
            self.first = pos;
        }
    }
    pub(super) fn drag(&mut self, [zone, start]: [f32; 2], dx: f32, dy: f32) {
        let r = zone as usize;
        if r < 2 {
            self.offset(r, start - [dx, dy][r] / self.stride[r].max(1.));
        }
    }
    pub(super) fn wheel(&mut self, point: [f32; 2], step: f32) {
        let r = self.region(point);
        if r < 2 {
            self.wheel_delta[r] -= step;
            let delta = self.wheel_delta[r].trunc();
            self.wheel_delta[r] -= delta;
            self.offset(r, [self.start, self.first][r] as f32 + delta);
        }
    }
    pub(super) fn action(&mut self, action: Op) {
        match action {
            Op::Previous => {
                if let Some((id, filter, start, first)) = self.previous.pop() {
                    self.current = Some(id);
                    self.filter = filter;
                    self.start = start;
                    self.first = first;
                }
            }
            Op::ShelfMove(d) => self.offset(0, self.start as f32 + d as f32 * self.columns as f32),
            Op::Connections(d) => self.offset(1, self.first as f32 + d as f32 * 3.),
            Op::More => self.menu = !self.menu,
            Op::ShelfFilter(k) => {
                self.filter = k;
                self.start = 0;
            }
            _ => {}
        }
    }
    pub(super) fn key(&self, m: &Overview, key: &Key, ctrl: bool) -> Option<Action> {
        if self.menu && matches!(key, Key::Named(NamedKey::Escape | NamedKey::Backspace)) {
            return Some(op(Op::More));
        }
        let cmd = match key {
            Key::Named(NamedKey::Backspace | NamedKey::Escape) if !self.previous.is_empty() => {
                Op::Previous
            }
            Key::Named(NamedKey::Escape) => Op::Panorama,
            Key::Named(NamedKey::Backspace) => return None,
            Key::Named(NamedKey::ArrowLeft | NamedKey::PageUp) => Op::ShelfMove(-1),
            Key::Named(NamedKey::ArrowRight | NamedKey::PageDown) => Op::ShelfMove(1),
            Key::Named(NamedKey::ArrowUp) => Op::Connections(-1),
            Key::Named(NamedKey::ArrowDown) => Op::Connections(1),
            Key::Named(NamedKey::Enter) => return self.selected(m).map(|i| primary(m, i).1),
            Key::Character(k) => match k.to_ascii_lowercase().as_str() {
                "t" | "r" | "q" => return None,
                "p" => Op::Panorama,
                "g" => Op::Explore,
                "a" => Op::Enjoy,
                "b" => Op::Behind,
                "l" => return Some(Action::Open(Request::Work(m.project.clone()))),
                "c" => {
                    return self
                        .selected(m)
                        .map(|i| Action::Open(m.works[i].carriers[0].open()));
                }
                "1" | "2" | "3" => Op::Tab((k.as_bytes()[0] - b'1') as usize),
                "/" => Op::Find,
                "f" if ctrl => Op::Find,
                _ => return Some(Action::Idle),
            },
            _ => return Some(Action::Idle),
        };
        Some(op(cmd))
    }
}

enum Edge {
    Local(Vec<usize>),
    Cross(usize),
}
fn edges(m: &Overview, i: usize) -> Vec<Edge> {
    let s = &m.studio;
    let mut items: Vec<_> = s
        .branches(i)
        .into_iter()
        .map(Edge::Local)
        .chain(s.cross[i].iter().copied().map(Edge::Cross))
        .collect();
    items.sort_by_key(|e| match e {
        Edge::Cross(_) => 1,
        Edge::Local(group) => {
            let l = &s.links[group[0]];
            let j = l.other(i);
            if l.direct.is_some() && matches!(l.label, "采用" | "依据" | "生成") {
                0
            } else if m.works[j].identity.status != "文件" {
                5
            } else if l.direct.is_some() {
                0
            } else if s.cards[j].role == "索引" {
                4
            } else if l.to == i {
                2
            } else {
                3
            }
        }
    });
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lineage::test_overview;
    #[test]
    fn independent_scrolling_and_focus_history() {
        let mut s = State {
            current: Some("new".into()),
            previous: vec![("old".into(), 2, 12, 3)],
            split: [500., 420.],
            stride: [180., 96.],
            limits: [25, 7],
            ..State::default()
        };
        s.wheel([140., 300.], -4.);
        s.wheel([720., 300.], -0.5);
        assert_eq!((s.start, s.first), (0, 0));
        s.wheel([720., 300.], -0.5);
        s.drag(s.origin([800., 500.]), -360., -95.);
        assert_eq!((s.start, s.first), (2, 1));
        s.action(Op::More);
        s.wheel([720., 300.], -2.);
        assert_eq!(s.first, 1);
        s.action(Op::More);
        s.action(Op::Previous);
        assert_eq!(s.current.as_deref(), Some("old"));
        assert_eq!((s.filter, s.start, s.first), (2, 12, 3));
    }
    #[test]
    fn verified_media_stays_separate_from_missing_media() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Work");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("art.jpg"), b"dummy").unwrap();
        std::fs::write(
            root.join("notes.md"),
            "# 设计草案\n\n![原稿](art.jpg)\n\n![未附](lost.jpg)\n",
        )
        .unwrap();
        let map = test_overview(tmp.path(), &[root.display().to_string()], "Work");
        assert_eq!(map.media.len(), 1);
        let i = opening(&map).unwrap();
        assert!(primary(&map, i).1 == op(Op::Preview(0)));
        let mut shelf = Shelf::default();
        shelf.prepare(&map);
        let rest = shelf.items(&map, i, 0);
        assert!(!rest.contains(&i));
        assert!(
            rest.iter()
                .all(|&j| !matches!(primary(&map, j).1, Action::Gallery(Op::Preview(_))))
        );
        assert!(!shelf.items(&map, i, 2).is_empty());
    }
    #[test]
    #[ignore = "requires MOHENG_V14_SNAPSHOT"]
    fn frozen_canvas_starts_at_a_record_with_direct_and_ordinary_evidence() {
        let root = std::path::PathBuf::from(std::env::var_os("MOHENG_V14_SNAPSHOT").unwrap());
        let tmp = tempfile::tempdir().unwrap();
        let m = test_overview(
            tmp.path(),
            &["Kairo", "Arualis", "NextKDE"].map(|p| root.join(p).display().to_string()),
            "Kairo",
        );
        let i = opening(&m).unwrap();
        assert_eq!(m.works[i].identity.path, "Kairo/finale-v01.md");
        assert_eq!(primary(&m, i).0, "查看记录");
        let branches = edges(&m, i);
        assert_eq!(branches.len(), 6);
        let [Edge::Local(used), Edge::Local(link), Edge::Local(cited), ..] = &branches[..] else {
            panic!()
        };
        let l = &m.studio.links[used[0]];
        assert_eq!(l.label, "采用");
        assert_eq!(m.works[l.from].identity.version_label, "V04");
        assert_eq!(primary(&m, l.from).0, "查看出处");
        assert!(primary(&m, l.from).1 == Action::Open(m.link_proof(used)));
        assert_eq!(m.relations[l.direct.unwrap()].evidence[0].line, 20);
        assert_eq!(m.studio.links[link[0]].occurrences[0].1, 3);
        assert!(matches!(m.link_proof(cited),Request::Proofs(ref rows) if rows.len()==2));
        let mut shelf = Shelf::default();
        shelf.prepare(&m);
        assert_eq!(shelf.items(&m, i, 0).len(), 88);
        assert_eq!(shelf.items(&m, i, 2).len(), 22);
        let j = shelf
            .items(&m, i, 2)
            .into_iter()
            .find(|&j| m.works[j].identity.path == "Kairo/sleeping.md")
            .unwrap();
        assert_eq!(style(&m, j), "星夜");
        let mut g = Gallery::default();
        let mut v = Viewer::default();
        g.board_action(Op::Feature(i), &m, &mut v);
        g.board_action(Op::Node(l.from), &m, &mut v);
        assert!(g.studio.explore);
        g.board_action(Op::Explore, &m, &mut v);
        assert_eq!(g.studio.feature.selected(&m), Some(l.from));
        g.board_action(Op::Previous, &m, &mut v);
        assert_eq!(g.studio.feature.selected(&m), Some(i));
    }
}

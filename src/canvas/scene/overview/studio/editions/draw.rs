use super::*;
use crate::canvas::scene::mix;
use crate::lineage::evolution::{Passage, Study};
use std::path::Path;

const CARD: f32 = 244.;
const COVER: f32 = 158.;
const SHELF: f32 = 344.;

impl Canvas {
    pub(in crate::canvas::scene::overview::studio) fn draw_editions(
        &mut self,
        m: &Overview,
        fonts: &FontSet,
        [pw, ph, sf]: [f32; 3],
        dark: bool,
        message: Option<&str>,
        proxy: &Proxy,
    ) {
        let g = self.gallery.as_mut().unwrap();
        let unit = crate::canvas::scene::plot_unit([pw, ph, sf]);
        let [w, h] = [pw / unit, ph / unit];
        g.unit = unit;
        let s = &mut g.studio;
        let state = &mut s.editions;
        let book = state.book(m).unwrap();
        let nodes = layout(book);
        self.plot = [HEAD * unit, ph - FOOT * unit];
        s.center = [pw * 0.5, (self.plot[0] + self.plot[1]) * 0.5];
        let width = (nodes.last().unwrap().x * 2. + CARD + 68.).clamp(940., 1850.);
        s.fit = unit
            * ((w - 38.) / width)
                .min((h - HEAD - FOOT) / HEIGHT)
                .min(1.65);
        s.span = [pw / s.fit, (self.plot[1] - self.plot[0]) / s.fit];
        let selected = state.selected(m, book);
        if std::mem::take(&mut state.frame_inputs) {
            // A merge can have several witnesses from one parent. Frame
            // the distinct direct inputs, never incidental comparisons.
            let parents: BTreeSet<_> = book
                .links
                .iter()
                .filter(|edge| edge.to == selected && edge.relation.is_some())
                .map(|edge| edge.from)
                .collect();
            if parents.len() > 1 {
                let [left, right, top, bottom] = parents
                    .iter()
                    .map(|&k| nodes[k])
                    .chain([nodes[selected]])
                    .fold(
                        [
                            f32::INFINITY,
                            f32::NEG_INFINITY,
                            f32::INFINITY,
                            f32::NEG_INFINITY,
                        ],
                        |[l, r, t, b], node| {
                            [l.min(node.x), r.max(node.x), t.min(node.y), b.max(node.y)]
                        },
                    );
                let z = (s.span[0] / (right - left + CARD + 107.))
                    .min(s.span[1] / (bottom - top + COVER + 126.))
                    .clamp(1., 2.3);
                if z > 1.12 {
                    state.camera = View {
                        zoom: z,
                        pan: [-(left + right) * z * 0.5, -((top + bottom) * 0.5 + 25.) * z],
                    };
                }
            }
        }
        let camera = &state.camera;
        let zoom = s.fit * camera.zoom;
        let offset = [
            s.center[0] + s.fit * camera.pan[0],
            s.center[1] + s.fit * camera.pan[1],
        ];
        self.hits.clear();
        self.ink.begin();
        let colors = palette(dark);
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
        let mut lib = Library {
            viewer: &mut self.viewer,
            design: &mut self.design,
            proxy,
        };
        let main = edition_cover(m, book, selected);
        let pic = lib.hero(&main);
        let tint = lib.tint(&pic, dark);
        f.landscape(
            [w, h],
            tint,
            HEAD,
            camera.zoom,
            camera.pan.map(|x| x * s.fit / unit),
        );
        f.scale = zoom;
        f.offset = offset;
        let clip = [
            -offset[0] / zoom,
            (self.plot[0] - offset[1]) / zoom,
            (pw - offset[0]) / zoom,
            (self.plot[1] - offset[1]) / zoom,
        ];
        let mut draw = Board {
            m,
            book,
            state,
            selected,
            clip,
            slot: 0,
            width: w,
            studies: 0,
            reading: None,
            proof: self.review.as_ref().and_then(|s| s.source()).and_then(|p| {
                if let Request::Proof(key) = &p.request {
                    Some(key.as_str())
                } else {
                    None
                }
            }),
            extra: vec![Vec::new(); book.stages.len()],
        };
        draw.paths(&mut f, &nodes);
        draw.side_comparison(&mut f, &mut lib, *nodes.last().unwrap());
        for (i, node) in nodes.into_iter().enumerate() {
            if node.x + SHELF * 0.5 < clip[0] || node.x - SHELF * 0.5 > clip[2] {
                continue;
            }
            draw.edition(&mut f, &mut lib, i, node);
        }
        f.scale = unit;
        f.offset = [0.; 2];
        f.trim_plot([w, h], tint, HEAD, FOOT);
        draw.header(&mut f, [w, h], message);
    }
}

fn edition_cover<'a>(m: &'a Overview, b: &'a Evolution, i: usize) -> Jacket<'a> {
    let s = &b.stages[i];
    let mut j = graph::jacket(m, b.work, s.guide);
    j.title = &s.name;
    j.media = s.cover.map(|k| &m.media[k]);
    j
}

struct Board<'a> {
    m: &'a Overview,
    book: &'a Evolution,
    state: &'a Session,
    selected: usize,
    clip: [f32; 4],
    slot: usize,
    width: f32,
    studies: usize,
    reading: Option<String>,
    proof: Option<&'a str>,
    extra: Vec<Vec<usize>>,
}

impl Board<'_> {
    fn header(&self, f: &mut Frame<'_>, [w, h]: [f32; 2], message: Option<&str>) {
        let b = self.book;
        let p = f.colors;
        let work = &self.m.works[b.work];
        let stage = &b.stages[self.selected];
        let count = b.stages.len();
        let mut end = w - 27.;
        let all = self.state.expanded.len() == count;
        f.chip(
            [end - 116., 9., 116., 36.],
            if all { "收起全部" } else { "全部展开" },
            false,
            command(Cmd::All),
        );
        end -= 126.;
        let id = &work.identity.versions[self.selected];
        if let Some(c) = stage.comparisons.first() {
            let active = (beside(b, self.selected, 0) || self.state.expanded.contains(&id.id))
                && self.state.row(self.m, &id.id, c).is_some();
            let label = if active {
                "收起对照 X".to_owned()
            } else {
                format!("对照 {} 组 X", c.rows.len())
            };
            f.chip(
                [end - 138., 9., 138., 36.],
                &label,
                active,
                command(Cmd::Compare(self.selected, 0, 0)),
            );
            end -= 148.;
        }
        if let Some(set) = &stage.materials {
            f.chip(
                [end - 116., 9., 116., 36.],
                "核对贴图 M",
                false,
                Action::Open(Request::Materials(set.clone())),
            );
            end -= 126.;
        }
        f.text(
            [28., 34.],
            end - 42.,
            16.,
            true,
            p.ink,
            &format!("{} · {}    /    共 {count} 版", id.label, stage.name),
        );
        let y = h - 32.;
        let note = if w < 790. {
            "点连线查原文"
        } else if w < 950. {
            "点封面展开   ·   点连线查原文"
        } else if stage.comparisons.iter().enumerate().any(|(k, c)| {
            (beside(b, self.selected, k) || self.state.expanded.contains(&id.id))
                && self.state.row(self.m, &id.id, c).is_some()
        }) {
            "[  ]  切换同名对照   ·   点图预览   ·   点版名查来源"
        } else if self.state.expanded.is_empty() {
            "点封面展开尝试与材料   ·   点连线查原文   ·   虚线表示对照"
        } else {
            "点图预览   ·   点标题追溯   ·   拖动画布或滚轮缩放"
        };
        f.text(
            [28., y + 5.],
            w - 581.,
            14.,
            false,
            p.muted,
            message
                .or(self
                    .reading
                    .as_deref()
                    .filter(|s| f.measure_title(s, 14.) < w - 581.))
                .unwrap_or(note),
        );
        f.round_icon(
            [w - 512., y],
            Icon::Back,
            self.selected.checked_sub(1).map(|i| command(Cmd::Focus(i))),
        );
        f.chip(
            [w - 486., y - 18., 139., 36.],
            &format!("{} · {}", id.label, stage.name),
            false,
            command(Cmd::Focus(self.selected)),
        );
        f.round_icon(
            [w - 321., y],
            Icon::Next,
            (self.selected + 1 < count).then(|| command(Cmd::Focus(self.selected + 1))),
        );
        f.chip(
            [w - 290., y - 18., 100., 36.],
            "看全貌 F",
            false,
            command(Cmd::Reset),
        );
        f.zoom_bar([w - 179., y], self.state.camera.zoom, |n| op(Op::Zoom(n)));
    }

    fn paths(&mut self, f: &mut Frame<'_>, nodes: &[Node]) {
        let mut pairs = BTreeMap::<_, Vec<_>>::new();
        for (k, l) in self.book.links.iter().enumerate() {
            pairs.entry((l.from, l.to)).or_default().push(k);
        }
        for ((from, to), links) in pairs {
            let (a, b) = (nodes[from], nodes[to]);
            // Keep long jumps and repeat witnesses accessible inside the
            // result, without drawing through the intervening artwork.
            if (a.x - b.x).abs() > GAP + 1. {
                self.extra[to].extend(links);
                continue;
            }
            let vertical = (a.x - b.x).abs() < 1.;
            let mut shown = Vec::new();
            for index in links {
                let l = &self.book.links[index];
                if shown.len() < 2 && !shown.iter().any(|e: &&Passage| e.label == l.label) {
                    shown.push(l);
                } else {
                    self.extra[to].push(index);
                }
            }
            for (i, l) in shown.iter().enumerate() {
                let extra = if shown.len() > 1 { i as f32 - 0.5 } else { 0. };
                let (start, end) = if vertical {
                    let x = a.x + extra * 154.;
                    let down = b.y > a.y;
                    let top = a.y.min(b.y) + 140.;
                    let bottom = a.y.max(b.y) - COVER * 0.5 - 6.;
                    if down {
                        ([x, top], [x, bottom])
                    } else {
                        ([x, bottom], [x, top])
                    }
                } else {
                    let dir = (b.x - a.x).signum();
                    let dy = (b.y - a.y).clamp(-ROW, ROW) * 0.12;
                    (
                        [a.x + dir * (CARD * 0.5 + 5.), a.y + extra * 75. + dy],
                        [b.x - dir * (CARD * 0.5 + 5.), b.y + extra * 75. - dy],
                    )
                };
                connector(f, l, start, end, vertical, self.proof == Some(&l.proof));
            }
        }
    }

    fn visible(&self, y: f32, h: f32) -> bool {
        y + h >= self.clip[1] && y <= self.clip[3]
    }
    fn picture(&mut self, f: &mut Frame<'_>, lib: &mut Library<'_>, j: &Jacket<'_>, r: [f32; 4]) {
        // A far zoom can expose more than the thumbnail cache at once.
        // Reserve space for the edition covers and same-shot comparison.
        let small = r[2] < CARD;
        if small {
            self.studies += 1;
            if self.studies > 48 {
                f.panel(r, 7., f.colors.wash, CLEAR);
                return;
            }
        }
        if let Some(image) = j.media
            && image.kind == MediaKind::Image
        {
            // Don't briefly substitute an unrelated illustration for a
            // pending photograph. All visible frames use the verified media.
            if let Some(pic) = lib.viewer.poster(image, lib.proxy, false) {
                if small && (r[2] < 50. || self.studies > 22) {
                    f.ink
                        .picture(usize::MAX - 71 - self.slot, f.rect(r), &pic.pixels);
                } else {
                    let t = lib.design.tile(&pic.pixels, r[2] / r[3]);
                    f.ink.poster(usize::MAX - 71 - self.slot, f.rect(r), &t);
                }
                self.slot += 1;
            } else {
                f.panel(r, 10., f.colors.wash, CLEAR);
            }
            return;
        }
        let pic = lib.tile(j, r);
        f.jacket_tile(j, &pic, self.slot, r);
        self.slot += 1;
    }
    fn edition(&mut self, f: &mut Frame<'_>, lib: &mut Library<'_>, i: usize, n: Node) {
        let v = &self.m.works[self.book.work].identity.versions[i];
        let stage = &self.book.stages[i];
        let open = self.state.expanded.contains(&v.id);
        let p = f.colors;
        let x = n.x - CARD * 0.5;
        let y = n.y - COVER * 0.5;
        let bottom = y + COVER;
        let active = self.selected == i;
        if self.visible(y, COVER + 62.) {
            let j = edition_cover(self.m, self.book, i);
            let owner = f.hits.len();
            let r = [x, y, CARD, COVER];
            let hover = f.control(r, command(Cmd::Toggle(i)));
            if active || hover > 0. || open {
                f.panel(
                    [x - 5., y - 5., CARD + 10., COVER + 10.],
                    15.,
                    opacity(p.accent, if active || open { 0.12 } else { 0.12 * hover }),
                    if active {
                        p.accent
                    } else if open {
                        mix(p.border, p.accent, hover)
                    } else {
                        opacity(p.accent, hover)
                    },
                );
            }
            self.picture(f, lib, &j, r);
            let entry = stage
                .cover
                .map(|k| self.m.media[k].decisions())
                .unwrap_or_else(|| self.m.works[self.book.work].carriers[stage.guide].decisions());
            f.decision_badge(owner, r, entry);
            if let Some(k) = stage.cover {
                let cx = x + CARD - 24.;
                let cy = bottom - 24.;
                let hot = f.control([cx - 20., cy - 20., 40., 40.], op(Op::Preview(k)));
                f.media_mark([cx, cy], Icon::preview(self.m.media.get(k)), hot);
            }
            let action = Action::Open(self.m.works[self.book.work].carriers[stage.guide].open());
            let hot = f.control([x, bottom + 4., CARD - 84., 55.], action);
            let ink = if active {
                p.accent
            } else {
                mix(p.ink, p.accent, hot.max(hover))
            };
            f.fitted([x, bottom + 29.], CARD - 83., 20., 14., ink, &stage.name);
            f.text(
                [x, bottom + 51.],
                CARD - 82.,
                14.,
                false,
                p.muted,
                &format!("{}   ›", v.label),
            );
            let count: usize = stage.groups.iter().map(|g| g.items.len()).sum();
            if count > 0 {
                let label = if open {
                    "收起".to_owned()
                } else {
                    format!("展开 {count}")
                };
                f.chip(
                    [x + CARD - 88., bottom + 13., 88., 34.],
                    &label,
                    open,
                    command(Cmd::Toggle(i)),
                );
            }
        }
        if !open {
            return;
        }
        let d = if n.up { -1. } else { 1. };
        let mut edge = if n.up { y - 8. } else { bottom + 64. };
        f.line([n.x, edge], [n.x, edge + 20. * d], 1.5, p.border);
        edge += d * 20.;
        for (k, c) in stage.comparisons.iter().enumerate() {
            let row = self.state.row(self.m, &v.id, c);
            let cy = edge + 23. * d;
            if self.visible(cy - 24., 48.) {
                let r = [n.x - SHELF * 0.5, cy - 21., SHELF, 42.];
                let fill = f.hover_ink(
                    r,
                    command(Cmd::Compare(i, k, 0)),
                    opacity(p.accent, 0.11),
                    p.border,
                );
                f.panel(r, 13., fill, CLEAR);
                let label = format!("同名对照   ·   {}", c.source);
                f.text([r[0] + 13., cy + 5.], 230., 15., true, p.accent, &label);
                f.centered(
                    [n.x + 125., cy],
                    90.,
                    14.,
                    p.ink,
                    &format!(
                        "{} 组  {}",
                        c.rows.len(),
                        if row.is_some() { "−" } else { "+" }
                    ),
                );
            }
            edge += 54. * d;
            if let Some(row) = row
                && !beside(self.book, i, k)
            {
                let y = if n.up { edge - COMPARE_HEIGHT } else { edge };
                if self.visible(y, COMPARE_HEIGHT) {
                    self.comparison(f, lib, (i, k), [n.x, y], row);
                }
                edge += d * COMPARE_HEIGHT;
            }
        }
        for &index in &self.extra[i] {
            let l = &self.book.links[index];
            let cy = edge + 23. * d;
            if self.visible(cy - 21., 42.) {
                let from = &self.m.works[self.book.work].identity.versions[l.from];
                f.chip(
                    [n.x - SHELF * 0.5, cy - 17., 96., 34.],
                    &format!("{}  ›", from.label),
                    false,
                    command(Cmd::Focus(l.from)),
                );
                f.chip(
                    [n.x - 66., cy - 17., 238., 34.],
                    &format!("{}  ·  第 {} 行", l.label, l.line),
                    false,
                    Action::Open(Request::Proof(l.proof.clone())),
                );
            }
            edge += 54. * d;
        }
        for (k, g) in stage.groups.iter().enumerate() {
            let open = self.state.open(&v.id, g, k);
            let header = edge + 23. * d;
            if self.visible(header - 24., 48.) {
                self.group(f, lib, g, (i, k), [n.x, header], open);
            }
            edge += d * 54.;
            if open {
                for (row, chunk) in g.items.chunks(2).enumerate() {
                    let y = edge + row as f32 * d * 143. - if n.up { 137. } else { 0. };
                    if !self.visible(y, 137.) {
                        continue;
                    }
                    for (col, study) in chunk.iter().enumerate() {
                        self.study(f, lib, study, [n.x - SHELF / 2. + col as f32 * 180., y]);
                    }
                }
                edge += d * g.items.len().div_ceil(2) as f32 * 143.;
            }
            if (d > 0. && edge > self.clip[3]) || (d < 0. && edge < self.clip[1]) {
                break;
            }
        }
    }

    fn side_comparison(&mut self, f: &mut Frame<'_>, lib: &mut Library<'_>, n: Node) {
        let b = self.book;
        let i = b.stages.len() - 1;
        let Some(c) = b.stages[i].comparisons.first() else {
            return;
        };
        let Some(row) = self.state.row(self.m, version(self.m, b, i), c) else {
            return;
        };
        let x = n.x + SIDE_X;
        let y = n.y + 25.;
        if x - SHELF * SIDE_SCALE * 0.5 > self.clip[2]
            || x + SHELF * SIDE_SCALE * 0.5 < self.clip[0]
            || !self.visible(y - 241., 482.)
        {
            return;
        }
        let p = f.colors;
        let (scale, offset) = (f.scale, f.offset);
        f.offset = f.point([x, y]);
        f.scale *= SIDE_SCALE;
        let has_record = c.rows[row].record.is_some();
        let top = if has_record { -160. } else { -118. };
        f.text(
            [-172., top],
            236.,
            if has_record { 13. } else { 15. },
            true,
            if has_record { p.muted } else { p.ink },
            &format!("同名对照   ·   {}", c.source),
        );
        if let Some(set) = &b.stages[i].materials
            && (i != self.selected || self.width < 1137.)
        {
            f.chip(
                [66., top - 22., 106., 31.],
                "核对贴图 M",
                false,
                Action::Open(Request::Materials(set.clone())),
            );
        } else if i != self.selected {
            f.chip(
                [83., top - 22., 89., 31.],
                "收起对照",
                false,
                command(Cmd::Compare(i, 0, 0)),
            );
        }
        self.comparison(f, lib, (i, 0), [0., -94.], row);
        f.scale = scale;
        f.offset = offset;
    }

    fn comparison(
        &mut self,
        f: &mut Frame<'_>,
        lib: &mut Library<'_>,
        (i, k): (usize, usize),
        [x, y]: [f32; 2],
        row: usize,
    ) {
        let c = &self.book.stages[i].comparisons[k];
        let entry = &c.rows[row];
        let p = f.colors;
        if let Some(record) = &entry.record {
            let cy = if beside(self.book, i, k) {
                y - 30.
            } else {
                y + 249.
            };
            let hot = f.hit(
                [x - 172., cy - 18., 344., 36.],
                Action::Open(Request::Proof(record.proof.clone())),
            );
            f.fitted(
                [x - 172., cy + 5.],
                262.,
                16.,
                12.,
                if hot { p.accent } else { p.ink },
                &record.caption,
            );
            f.panel(
                [x + 95., cy - 14., 77., 28.],
                14.,
                if hot { p.border } else { p.wash },
                CLEAR,
            );
            f.centered([x + 133.5, cy], 75., 12., p.accent, "出图记录 ›");
        }
        for (col, (&v, &mi)) in c.editions.iter().zip(&entry.media).enumerate() {
            let media = &self.m.media[mi];
            let left = x - SHELF / 2. + col as f32 * 117.;
            let r = [left, y, 110., 155.];
            let owner = f.hits.len();
            let hot = f.hit(r, op(Op::Preview(mi)));
            f.panel(
                [left - 2., y - 2., 114., 159.],
                8.,
                p.wash,
                if hot { p.accent } else { CLEAR },
            );
            if let Some(pic) = lib.viewer.poster(media, lib.proxy, false) {
                f.ink
                    .picture(usize::MAX - 71 - self.slot, f.rect(r), &pic.pixels);
                self.slot += 1;
            }
            f.decision_badge(owner, r, media.decisions());
            // The re-renders live together under the result. Their titles
            // lead to the actual editions, while the pictures stay playable.
            let guide = &self.m.works[self.book.work].carriers[self.book.stages[v].guide];
            let active = f.hit([left, y + 155., 110., 30.], Action::Open(guide.open()));
            let title = format!(
                "{} · {}",
                self.m.works[self.book.work].identity.versions[v].label, self.book.stages[v].name
            );
            f.centered(
                [left + 55., y + 171.],
                109.,
                13.,
                if active || hot || i == v {
                    p.accent
                } else {
                    p.ink
                },
                &title,
            );
        }
        let cy = y + 207.;
        f.round_icon(
            [x - 150., cy],
            Icon::Back,
            Some(command(Cmd::Compare(i, k, -1))),
        );
        f.round_icon(
            [x + 150., cy],
            Icon::Next,
            Some(command(Cmd::Compare(i, k, 1))),
        );
        f.centered(
            [x, cy],
            245.,
            15.,
            p.ink,
            &format!("{}    ·    {} / {}", entry.name, row + 1, c.rows.len()),
        );
    }

    fn group(
        &mut self,
        f: &mut Frame<'_>,
        lib: &mut Library<'_>,
        g: &Group,
        (i, k): (usize, usize),
        [x, y]: [f32; 2],
        open: bool,
    ) {
        let left = x - SHELF / 2.;
        let p = f.colors;
        let r = [left, y - 21., SHELF, 42.];
        let fill = f.hover_ink(r, command(Cmd::Group(i, k)), p.wash, p.border);
        f.panel(r, 13., fill, CLEAR);
        let mut right = left + SHELF - 57.;
        if !open {
            for t in g.items.iter().filter(|t| t.media.is_some()).take(3) {
                right -= 38.;
                let j = graph::jacket(self.m, t.work, t.carrier);
                self.picture(f, lib, &j, [right, y - 13., 34., 26.]);
            }
        }
        f.text(
            [left + 13., y + 5.],
            right - left - 18.,
            15.,
            true,
            if open { p.accent } else { p.ink },
            &g.name,
        );
        f.centered(
            [x + SHELF * 0.5 - 29., y],
            51.,
            14.,
            p.muted,
            &format!("{} {}", g.items.len(), if open { "−" } else { "+" }),
        );
    }

    fn study(&mut self, f: &mut Frame<'_>, lib: &mut Library<'_>, s: &Study, [x, y]: [f32; 2]) {
        let file = &self.m.works[s.work].carriers[s.carrier];
        let name = Path::new(&file.path)
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or(&file.caption);
        let p = f.colors;
        let r = [x, y, 164., 103.];
        let cmd = s
            .media
            .map(|k| op(Op::Preview(k)))
            .unwrap_or_else(|| Action::Open(file.open()));
        let owner = f.hits.len();
        let hover = f.hit(r, cmd);
        if hover {
            f.panel([x - 3., y - 3., 170., 109.], 12., p.accent, CLEAR);
        }
        let j = graph::jacket(self.m, s.work, s.carrier);
        self.picture(f, lib, &j, r);
        if let Some(i) = s.media {
            f.decision_badge(owner, r, self.m.media[i].decisions());
        }
        let has = s.proof.is_some();
        let width = if has { 119. } else { 164. };
        let hot = f.hit([x, y + 104., width, 33.], Action::Open(file.open()));
        if (hot || hover)
            && let Some(caption) = &s.caption
        {
            self.reading = Some(format!("{name}　·　{caption}"));
        }
        let title = s.media.map_or(name, |k| self.m.media[k].title.as_str());
        f.text(
            [x, y + 125.],
            width,
            14.,
            true,
            if hot || hover { p.accent } else { p.ink },
            title,
        );
        if let Some(proof) = &s.proof {
            let r = [x + 120., y + 108., 44., 25.];
            let over = f.hit(r, Action::Open(Request::Proof(proof.clone())));
            f.panel(r, 12., if over { p.border } else { p.wash }, CLEAR);
            f.centered([x + 142., y + 120.5], 41., 12., p.accent, "原文");
        }
    }
}

fn connector(
    f: &mut Frame<'_>,
    l: &Passage,
    a: [f32; 2],
    b: [f32; 2],
    vertical: bool,
    selected: bool,
) {
    let p = f.colors;
    let mid = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
    let direct = l.relation.is_some();
    let ink = if !direct {
        p.muted
    } else if l.label == "底本" {
        p.output
    } else {
        p.accent
    };
    let (label, sub) = if let Some((map, channel)) = l.label.split_once('的') {
        (channel.trim(), map.trim().to_owned())
    } else {
        (l.label.as_str(), format!("第 {} 行", l.line))
    };
    let width = (f.measure_title(label, 15.) + 22.).clamp(70., 151.);
    let rect = [mid[0] - width * 0.5, mid[1] - 23., width, 46.];
    let open = || Action::Open(Request::Proof(l.proof.clone()));
    let mut hot = f.hit(rect, open());
    let point = |t: f32| {
        let v = if vertical { t } else { t * t * (3. - 2. * t) };
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * v]
    };
    for i in 1..=20 {
        let [x, y] = point(i as f32 / 20.);
        hot |= f.hit([x - 9., y - 9., 18., 18.], open());
    }
    let c = if selected {
        p.accent
    } else if hot {
        p.ink
    } else {
        ink
    };
    let mut last = a;
    for i in 1..=48 {
        let next = point(i as f32 / 48.);
        if ((next[0] - mid[0]).abs() > width * 0.5 + 3. || (next[1] - mid[1]).abs() > 25.)
            && (direct || (i / 2) % 2 == 0)
        {
            f.line(
                last,
                next,
                if selected {
                    3.1
                } else if hot {
                    2.4
                } else {
                    1.7
                },
                c,
            );
        }
        last = next;
    }
    if direct {
        for side in [-5., 5.] {
            let tail = if vertical {
                [b[0] + side, b[1] - 9. * (b[1] - a[1]).signum()]
            } else {
                [b[0] - 9. * (b[0] - a[0]).signum(), b[1] + side]
            };
            f.line(b, tail, 1.8, c);
        }
    }
    f.panel(
        rect,
        10.,
        opacity(c, if hot || selected { 0.19 } else { 0.08 }),
        if selected { c } else { CLEAR },
    );
    f.centered([mid[0], mid[1] - 8.], width - 6., 15., c, label);
    f.centered([mid[0], mid[1] + 10.], width - 6., 12., p.muted, &sub);
}

//! The jacket folds a branch, its title selects it, and only the separate
//! preview affordance starts playback. Proofs belong to edge labels.
use super::*;
use crate::canvas::scene::mix;
use graph::jacket;

impl Layout {
    pub(in super::super) fn standalone(&self) -> bool {
        self.nodes.first().is_some_and(|n| n.count == 0)
    }
    pub(in super::super) fn active(&self) -> Option<usize> {
        self.nodes.get(self.active).map(|n| n.i)
    }

    pub(in super::super) fn nav(
        &self,
        f: &mut Frame<'_>,
        m: &Overview,
        s: &State,
        [w, h]: [f32; 2],
        status: Option<&str>,
    ) {
        let p = f.colors;
        let n = &self.nodes[self.active];
        let mut ancestors = Vec::new();
        let mut k = self.active;
        while k != 0 {
            k = self.nodes[k].parent;
            ancestors.push(&self.nodes[k]);
        }
        let current = &m.studio.cards[n.i].title;
        let reserve = if n.remaining > 0 && n.expanded {
            342.
        } else {
            194.
        };
        f.text([28., 34.], w - reserve, 16., true, p.ink, current);
        let fold = if n.expanded {
            "收起分支"
        } else {
            "展开分支"
        };
        if n.count > 0 {
            f.chip(
                [w - 143., 9., 114., 36.],
                fold,
                false,
                n.toggle(TreeControl::Toolbar),
            );
        }
        let y = h - 32.;
        f.zoom_bar([w - 186., y], s.tree.camera.zoom, |d| op(Op::Zoom(d)));
        f.nav_item(
            [w - 312., y, 114.],
            Icon::Graph,
            "定位当前",
            op(s.tree.locate()),
        );
        f.chip(
            [w - 433., y - 18., 107., 36.],
            if s.tree.previous_view.is_some() {
                "回原位  F"
            } else {
                "看全树  F"
            },
            false,
            op(Op::TreeFit),
        );
        let right = w - 444.;
        if n.remaining > 0 && n.expanded {
            f.chip(
                [w - 296., 9., 140., 36.],
                &format!("再展开 · 余 {}", n.remaining),
                true,
                op(Op::TreeExpand(n.path.clone())),
            );
        }
        if let Some(status) = status {
            f.text([31., y + 5.], right - 50., 14., false, p.muted, status);
        } else if ancestors.is_empty() {
            f.text(
                [31., y + 5.],
                right - 50.,
                14.,
                false,
                p.muted,
                if self.standalone() {
                    "点封面打开局部画布"
                } else if w < 930. {
                    "点封面展开   ·   点连线查证据"
                } else {
                    "点封面展开或收起   ·   点连线文字查证据   ·   虚线仅表示链接"
                },
            );
        } else {
            let mut x = 33.;
            let limit = 3.min(ancestors.len() + 1);
            let slot = ((right - 70.) / limit as f32).min(206.);
            if ancestors.len() >= limit {
                f.text([x, y + 5.], 25., 14., false, p.muted, "…");
                x += 26.;
            }
            for a in ancestors.iter().take(limit - 1).rev().copied().chain([n]) {
                let active = a.path == n.path;
                let hot = f.control(
                    [x - 7., y - 18., slot - 16., 36.],
                    op(Op::TreePick(a.path.clone())),
                );
                let label = &m.studio.cards[a.i].title;
                f.text(
                    [x, y + 5.],
                    slot - 29.,
                    14.,
                    active,
                    mix(if active { p.ink } else { p.muted }, p.accent, hot),
                    label,
                );
                if !active {
                    f.glyph(x + slot - 17., y, Icon::Next, p.muted);
                }
                x += slot;
            }
        }
    }

    pub(in super::super) fn draw(
        &self,
        f: &mut Frame<'_>,
        m: &Overview,
        lib: &mut Library<'_>,
        [width, top, bottom]: [f32; 3],
    ) {
        let visible = |f: &Frame<'_>, [x, y]: [f32; 2], w: f32, h: f32| {
            let [a, b] = f.point([x, y]);
            a + w * f.scale >= 0.
                && a - w * f.scale <= width
                && b + h * f.scale >= top
                && b - h * f.scale <= bottom
        };
        for n in self.nodes.iter().skip(1) {
            let prev = &self.nodes[n.parent];
            let [x, y] = n.pos;
            let [px, py] = prev.pos;
            if !visible(
                f,
                [(x + px) * 0.5, (y + py) * 0.5],
                (x - px).abs() * 0.5,
                (y - py).abs() * 0.5 + 65.,
            ) {
                continue;
            }
            let sign = x.signum();
            let near = if n.parent == 0 {
                [sign * 198., -36. + y.clamp(-STEP, STEP) * 0.26]
            } else {
                [
                    px + sign * 94.,
                    py - 20. + (y - py).clamp(-STEP, STEP) * 0.14,
                ]
            };
            let far = [x - sign * 94., y - 20.];
            let start = (f.ink.mark(), f.hits.len());
            match &n.edge {
                Branch::Local(group) => {
                    f.connection(m, group, prev.i, [prev.carrier, n.carrier], near, far)
                }
                Branch::Cross(k) => {
                    let r = &m.relations[*k];
                    let source = r.source.work_id == m.works[n.i].identity.work_id;
                    let local = if source { &r.source } else { &r.product };
                    let mut note = "";
                    if local.file_id != m.works[prev.i].carriers[prev.carrier].file_id {
                        note = if local.version == "未标版本" {
                            "其他文件"
                        } else {
                            &local.version
                        };
                    }
                    f.thread(
                        near,
                        far,
                        r.short_label(),
                        if source { 1 } else { -1 },
                        r.proof(),
                        note,
                    );
                }
                _ => {}
            }
            n.finish(f, start);
        }
        for (k, n) in self.nodes.iter().enumerate() {
            if !visible(
                f,
                n.pos,
                if k == 0 { 224. } else { 107. },
                if k == 0 { 185. } else { 125. },
            ) {
                continue;
            }
            let start = (f.ink.mark(), f.hits.len());
            match n.edge {
                Branch::Root => n.hero(f, m, lib),
                Branch::Editions(start) => self.nodes[n.parent].editions(f, m, n.pos, start),
                Branch::Cross(index) => {
                    let r = &m.relations[index];
                    let (other, path) = if r.source.work_id == m.works[n.i].identity.work_id {
                        (&r.product, &r.to)
                    } else {
                        (&r.source, &r.from)
                    };
                    let role = if r.code() { "代码" } else { "文稿" };
                    let j = Jacket {
                        id: &other.work_id,
                        title: &other.title,
                        role,
                        style: role,
                        version: &other.version,
                        status: other.status,
                        media: None,
                        excerpt: "",
                        lines: None,
                        illustrations: &[],
                    };
                    f.satellite(
                        &j,
                        lib,
                        k,
                        [n.pos[0], n.pos[1] - 22.],
                        Action::Open(other.open(path)),
                        &format!("跨项目   ·   {}", path.split('/').next().unwrap_or(path)),
                    );
                }
                Branch::Local(_) => self.tile(f, m, lib, k),
            }
            n.finish(f, start);
        }
    }

    fn tile(&self, f: &mut Frame<'_>, m: &Overview, lib: &mut Library<'_>, k: usize) {
        let n = &self.nodes[k];
        let [x, y] = n.pos;
        let p = f.colors;
        let selected = k == self.active;
        let j = jacket(m, n.i, n.carrier);
        let action = n
            .back
            .map(|a| op(Op::TreePick(self.nodes[a].path.clone())))
            .unwrap_or_else(|| n.toggle(TreeControl::Cover));
        let hover = f.control([x - 95., y - 101., 190., 153.], action);
        let pick = f.control(
            [x - 95., y + 52., 190., 54.],
            op(Op::TreePick(self.nodes[n.back.unwrap_or(k)].path.clone())),
        );
        let r = [x - 88., y - 95., 176., 145.];
        if selected || hover > 0. {
            f.panel(
                [x - 91., y - 98., 182., 151.],
                12.,
                if selected {
                    p.accent
                } else {
                    opacity(p.ink, hover)
                },
                CLEAR,
            );
        }
        let pic = lib.tile(&j, r);
        f.jacket_tile(&j, &pic, k, r);
        let tint = if selected {
            p.accent
        } else {
            mix(p.ink, p.accent, hover.max(pick))
        };
        f.fitted([r[0], y + 74.], 184., 17., 14., tint, j.title);
        let sub = if n.back.is_some() {
            "已在此路径中".to_owned()
        } else {
            j.subtitle()
        };
        f.text([r[0], y + 95.], 192., 13., false, p.muted, &sub);
        let count = m.works[n.i].identity.versions.len();
        let tag = if n.back.is_some() {
            "回到前面".to_owned()
        } else if n.expanded {
            "−  收起".to_owned()
        } else if n.count > 0 && count > 1 && n.count == 1 {
            format!("+  {count} 版")
        } else if n.count > 0 {
            format!("+  {}", n.count)
        } else {
            String::new()
        };
        if !tag.is_empty() {
            let width = f.measure_title(&tag, 14.) + 24.;
            f.panel(
                [x - 80., y + 10., width, 32.],
                16.,
                if n.expanded {
                    p.accent
                } else {
                    opacity(rgb(0x11111a), 0.84)
                },
                CLEAR,
            );
            f.centered(
                [x - 80. + width * 0.5, y + 26.],
                width - 8.,
                14.,
                if n.expanded { p.ground } else { rgb(0xffffff) },
                &tag,
            );
        }
        let (label, preview) = feature::playing_carrier(m, n.i, n.carrier, lib.viewer);
        let hit = f.hover == Some(f.hits.len());
        let level = f.control([x + 42., y + 3., 43., 43.], preview);
        if j.media.is_some() || level > 0. || selected || hover > 0. || n.count == 0 {
            f.media_mark([x + 64., y + 25.], Icon::preview(j.media), level);
        }
        if hit {
            f.panel([x - 10., y - 33., 96., 31.], 15., p.paper, p.border);
            f.centered([x + 38., y - 17.], 88., 13., p.ink, label);
        }
    }
}
impl Node {
    fn finish(&self, f: &mut Frame<'_>, (mark, first_hit): (usize, usize)) {
        f.ink.fade_since(mark, self.reveal);
        if self.closing || self.reveal == 0. {
            f.hits.truncate(first_hit);
        }
    }

    pub(super) fn toggle(&self, control: TreeControl) -> Action {
        op(if self.count == 0 {
            Op::TreePick(self.path.clone())
        } else {
            Op::TreeToggle(self.path.clone(), control)
        })
    }
    fn hero(&self, f: &mut Frame<'_>, m: &Overview, lib: &mut Library<'_>) {
        let j = jacket(m, self.i, 0);
        let pic = lib.hero(&j);
        let local = Action::Open(m.works[self.i].carriers[0].open());
        let cover = if self.count == 0 {
            local.clone()
        } else {
            self.toggle(TreeControl::Cover)
        };
        f.focal(&j, &pic, [-196., -135., 392., 196.], cover);
        let (label, primary) = feature::playing_primary(m, self.i, lib.viewer);
        f.chip([-133., 85., 125., 40.], label, true, primary);
        if self.count > 0 {
            f.chip(
                [6., 85., 130., 40.],
                if self.expanded {
                    "−   收起分支"
                } else {
                    "+   展开分支"
                },
                false,
                self.toggle(TreeControl::Caption),
            );
        } else {
            f.chip([6., 85., 130., 40.], "局部画布", false, local);
        }
        let w = &m.works[self.i];
        let p = f.colors;
        if w.relations > 0 {
            let hot = f.control(
                [-102., 136., 204., 37.],
                op(Op::Filter(w.identity.work_id.clone())),
            );
            f.centered(
                [0., 154.],
                196.,
                14.,
                mix(p.muted, p.accent, hot),
                &format!("查看直接关系   {}   ›", w.relations),
            );
        } else if self.count == 0 {
            f.centered([0., 154.], 320., 14., p.muted, "还没有可展开的关系或版本");
        }
    }
    // Versions share a work, not a derivation arrow. Highlight only the
    // carrier shown on this occurrence, independently of pointer hover.
    fn editions(&self, f: &mut Frame<'_>, m: &Overview, [x, y]: [f32; 2], start: usize) {
        let p = f.colors;
        let w = &m.works[self.i];
        f.fitted(
            [x - 89., y - 80.],
            190.,
            16.,
            13.,
            p.ink,
            &format!("{}  ·  版本", m.studio.cards[self.i].title),
        );
        for (k, v) in w.identity.versions.iter().skip(start).take(4).enumerate() {
            let active = v.files.contains(&w.carriers[self.carrier].path);
            let Some(item) = (if let Some(guide) = &v.guide {
                w.carriers.iter().find(|c| &c.path == guide)
            } else if active {
                Some(&w.carriers[self.carrier])
            } else {
                w.carriers.iter().find(|c| v.files.contains(&c.path))
            }) else {
                continue;
            };
            let cy = y - 48. + k as f32 * 42.;
            let rect = [x - 92., cy - 18., 184., 36.];
            let hot = f.control(rect, Action::Open(item.open()));
            f.panel(
                rect,
                11.,
                if active {
                    p.accent
                } else {
                    mix(p.wash, p.border, hot)
                },
                CLEAR,
            );
            let ink = if active { p.ground } else { p.ink };
            f.text([x - 77., cy + 5.], 87., 15., true, ink, &v.label);
            f.text(
                [x + 11., cy + 5.],
                61.,
                13.,
                false,
                if active { ink } else { p.muted },
                &if v.files.len() > 1 {
                    format!(
                        "{} {}",
                        v.files.len(),
                        if item.status == "仅有记录" {
                            "条记录"
                        } else {
                            "份文件"
                        }
                    )
                } else {
                    item.status.to_string()
                },
            );
            f.glyph(x + 76., cy, Icon::Next, ink);
        }
    }
}

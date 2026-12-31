//! Project panorama and creation tree share one backing graph. A position
//! is never evidence. Only edges from that graph get a line or a proof hit.
use super::*;

pub(super) fn jacket(m: &Overview, i: usize, carrier: usize) -> Jacket<'_> {
    let w = &m.works[i];
    let c = &m.studio.cards[i];
    let item = &w.carriers[carrier];
    let media = if carrier == 0 {
        m.studio.media[i].map(|k| &m.media[k])
    } else {
        m.media.iter().find(|a| a.file_id == item.file_id)
    };
    let version = if item.version == "未标版本" {
        ""
    } else {
        &item.version
    };
    let (role, style, title) = if carrier == 0 {
        (
            c.role,
            cover_style(c.role, &c.title, &c.preview, c.attempt),
            media.map_or_else(
                || display_title(c.role, &c.title, &w.caption, version),
                |v| v.title.as_str(),
            ),
        )
    } else {
        // An edge may name an older carrier. Don't put the current file's
        // thumbnail, excerpt or action on that endpoint.
        (item.category, item.category, item.caption.as_str())
    };
    Jacket {
        id: &w.identity.work_id,
        title,
        version,
        role,
        style,
        status: item.status,
        media,
        excerpt: if carrier == 0 { &c.preview } else { "" },
        lines: c.line.filter(|_| carrier == 0).map(|line| (line, line)),
        illustrations: if carrier == 0 { &c.illustrations } else { &[] },
    }
}

pub(super) fn edition(m: &Overview, i: usize, k: usize, shown: usize) -> &str {
    if k == shown {
        return "";
    }
    let version = &m.works[i].carriers[k].version;
    if version == "未标版本" {
        "其他文件"
    } else {
        version
    }
}

impl Frame<'_> {
    pub(super) fn connection(
        &mut self,
        m: &Overview,
        group: &[usize],
        first: usize,
        shown: [usize; 2],
        a: [f32; 2],
        b: [f32; 2],
    ) {
        let l = &m.studio.links[group[0]];
        let second = l.other(first);
        let mut note = String::new();
        if group.len() > 1 {
            note = format!("{} 组文件", group.len());
        } else {
            let labels = if a[0] < b[0] {
                ["左", "右"]
            } else {
                ["右", "左"]
            };
            for (side, i, current) in [(labels[0], first, shown[0]), (labels[1], second, shown[1])]
            {
                let v = edition(m, i, l.carrier(i), current);
                if !v.is_empty() {
                    note.push_str(&format!("{side}·{v} "));
                }
            }
        }
        let arrow = if l.direct.is_none() {
            0
        } else if l.from == first {
            1
        } else {
            -1
        };
        let label = l
            .caption
            .as_deref()
            .filter(|t| arrow == 0 && !t.is_empty() && t.chars().count() <= 5)
            .unwrap_or(l.label);
        self.thread(a, b, label, arrow, m.link_proof(group), note.trim());
    }

    fn graph_nav(
        &mut self,
        m: &Overview,
        s: &State,
        tree: Option<&tree::Layout>,
        [w, h]: [f32; 2],
        back: bool,
        status: Option<&str>,
    ) {
        let Some(tree) = tree else {
            self.panorama_nav(m, s, [w, h], back, status);
            return;
        };
        tree.nav(self, m, s, [w, h], status);
    }
}
impl State {
    // Only recenter for a different work. Returning to the same work
    // preserves the user's manual pan, zoom and exploration position.
    pub(super) fn reveal(&mut self, m: &Overview, i: usize) {
        let id = &m.works[i].identity.work_id;
        if self.anchor.as_ref() == Some(id) {
            return;
        }
        self.unfocus();
        self.anchor = Some(id.clone());
        self.center_on_work(m, i);
    }
    pub(super) fn zoom_level(&self) -> f32 {
        if self.in_tree {
            self.tree.camera.zoom
        } else {
            self.overview.zoom
        }
    }
}
impl Canvas {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::canvas::scene::overview) fn draw_studio(
        &mut self,
        map: &Overview,
        fonts: &FontSet,
        [pw, ph, sf]: [f32; 3],
        dark: bool,
        back: bool,
        message: Option<&str>,
        proxy: &Proxy,
    ) {
        let g = self.gallery.as_mut().unwrap();
        if g.studio.editions.showing {
            if g.studio.editions.reconcile(map) {
                self.draw_editions(map, fonts, [pw, ph, sf], dark, message, proxy);
                self.draw_recent(map, fonts, [pw, ph], dark);
                return;
            }
            g.studio.editions.showing = false;
        }
        if map.panorama.lanes.is_empty() {
            g.studio.explore = true;
        }
        if !g.studio.explore {
            self.draw_feature(map, fonts, [pw, ph, sf], dark, back, message, proxy);
            self.draw_recent(map, fonts, [pw, ph], dark);
            return;
        }
        let unit = crate::canvas::scene::plot_unit([pw, ph, sf]);
        let [w, h] = [pw / unit, ph / unit];
        g.unit = unit;
        let s = &mut g.studio;
        let tree = s
            .in_tree
            .then(|| s.tree.frame(map, std::time::Instant::now()))
            .filter(|l| l.active().is_some());
        s.in_tree = tree.is_some();
        let selected = tree.as_ref().and_then(|l| l.active());
        let (focus, rows) = s.directions(map);
        s.rows = rows.len();
        self.plot = [HEAD * unit, ph - FOOT * unit];
        s.center = [pw * 0.5, (self.plot[0] + self.plot[1]) * 0.5];
        // A sheet with no children needs neither side lane. A folded
        // branch keeps both lanes so opening it cannot move the root.
        let (width, height) = if tree.as_ref().is_some_and(tree::Layout::standalone) {
            (568., 442.)
        } else if s.in_tree {
            (EW, EH)
        } else {
            (panorama::WIDTH, EH)
        };
        s.fit = unit
            * ((w - 60.) / width)
                .min((h - HEAD - FOOT) / height)
                .min(1.65);
        s.span = [pw / s.fit, (self.plot[1] - self.plot[0]) / s.fit];
        s.constrain();
        let v = s.view().clone();
        let zoom = s.fit * v.zoom;
        let offset = [
            s.center[0] + s.fit * v.pan[0],
            s.center[1] + s.fit * v.pan[1],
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
        let active = selected.or(focus).or_else(|| s.on_screen(map, &rows));
        s.visible_work = active.map(|i| map.works[i].identity.work_id.clone());
        let tint = if let Some(i) = active {
            let pic = lib.hero(&jacket(map, i, 0));
            lib.tint(&pic, dark)
        } else {
            colors.ground
        };
        f.landscape(
            [w, h],
            tint,
            HEAD,
            v.zoom,
            [v.pan[0] * s.fit / unit, v.pan[1] * s.fit / unit],
        );
        f.scale = zoom;
        f.offset = offset;
        if let Some(tree) = &tree {
            tree.draw(&mut f, map, &mut lib, [pw, self.plot[0], self.plot[1]]);
        } else if !rows.is_empty() {
            f.paths(map, &mut lib, &rows, focus, self.plot, s);
        } else {
            f.scale = unit;
            f.offset = [0.; 2];
            f.centered(
                [w * 0.5, h * 0.5],
                410.,
                17.,
                colors.muted,
                if s.trials {
                    "暂未发现标明尝试的作品"
                } else {
                    "这个项目暂无可展示的作品"
                },
            );
        }
        f.scale = unit;
        f.offset = [0.; 2];
        f.trim_plot([w, h], tint, HEAD, FOOT);
        f.graph_nav(
            map,
            s,
            tree.as_ref(),
            [w, h],
            back,
            message.or((map.skipped_texts > 0).then_some("部分文本未解析，创作脉络可能不全")),
        );
        if s.editor.editing() {
            f.name_dialog(s, [w, h]);
        }
        self.draw_recent(map, fonts, [pw, ph], dark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reentry_finds_distant_work_without_losing_the_users_own_camera() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Notes");
        std::fs::create_dir(&root).unwrap();
        for i in 0..30 {
            std::fs::write(root.join(format!("test-{i}.md")), format!("# 笔记 {i}\n")).unwrap();
        }
        let m = crate::lineage::test_overview(tmp.path(), &[root.display().to_string()], "Notes");
        let rows = &m.panorama.lanes;
        assert!(rows.len() > 4);
        let mut gallery = Gallery::default();
        let last = *rows.last().unwrap().works.first().unwrap();
        gallery.explore_work(&m, &m.works[last].identity.work_id);
        let s = &mut gallery.studio;
        assert_eq!(s.selected(&m), Some(last));
        assert_eq!(s.overview.pan[1], -((rows.len() - 3) as f32) * DY);
        s.overview.pan = [45., -118.];
        s.overview.zoom = 1.5;
        s.reveal(&m, last);
        assert_eq!(s.overview.pan, [45., -118.]);
        assert_eq!(s.overview.zoom, 1.5);
        s.reveal(&m, rows[0].works[0]);
        assert_eq!(s.overview.pan, [0., 0.]);
    }
}

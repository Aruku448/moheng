use super::*;
use crate::canvas::scene::{artwork::Picture, mix};
type Rect = [f32; 4];

fn version(m: &Overview, i: usize) -> &str {
    let v = &m.works[i].identity.version_label;
    if v == "未标版本" { "" } else { v }
}
fn title(m: &Overview, i: usize) -> &str {
    let card = &m.studio.cards[i];
    if let Some(k) = m.studio.media[i] {
        return &m.media[k].title;
    }
    let name = &card.title;
    let caption = &m.works[i].caption;
    display_title(card.role, name, caption, version(m, i))
}
fn info(m: &Overview, i: usize) -> String {
    let c = &m.studio.cards[i];
    let v = version(m, i);
    let status = m.works[i].identity.status;
    if status != "文件" {
        format!("{}   ·   {status}", if v.is_empty() { c.role } else { v })
    } else if !v.is_empty() {
        format!("{}   ·   {v}", c.role)
    } else if c.attempt && !c.role.ends_with("记录") {
        format!("{}   ·   尝试", c.role)
    } else {
        c.role.to_owned()
    }
}

fn sample(m: &Overview, i: usize) -> String {
    let c = &m.studio.cards[i];
    if m.works[i].identity.status != "文件" {
        return "仅有记录，原件未核验".into();
    }
    if let Some(k) = m.studio.media[i] {
        let media = &m.media[k];
        let ext = media
            .path
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        return format!("{}    ·    {ext}", m.project);
    }
    if let Some(duration) = c.preview.strip_prefix("时长 ")
        && let Some((time, tail)) = duration.split_once('，')
        && let Some(fps) = tail.split('，').next().filter(|v| v.ends_with("fps"))
    {
        return format!("{time}    ·    {fps}    ·    {}", c.role);
    }
    if !c.preview.is_empty() {
        return c.preview.replace('　', "  ·  ");
    }
    let w = &m.works[i];
    if w.identity.versions.len() > 1 {
        format!(
            "{} 个版本    ·    {} 份文件",
            w.identity.versions.len(),
            w.files
        )
    } else {
        w.identity
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&w.caption)
            .to_string()
    }
}

struct Covers<'a> {
    map: &'a Overview,
    lib: Library<'a>,
}
impl Frame<'_> {
    fn tile(&mut self, art: &mut Covers<'_>, i: usize, carrier: usize, slot: usize, rect: Rect) {
        let j = graph::jacket(art.map, i, carrier);
        let pic = art.lib.tile(&j, rect);
        self.jacket_tile(&j, &pic, slot, rect);
    }

    fn hero(
        &mut self,
        art: &Covers<'_>,
        i: usize,
        [x, y, w, h]: Rect,
        pic: &Picture,
        tint: Color,
    ) -> [f32; 2] {
        let m = art.map;
        let c = &m.studio.cards[i];
        let white = rgb(0xfdfcfe);
        let dark = rgb(0x15151a);
        let ((label, cmd), size) = (
            playing_primary(m, i, art.lib.viewer),
            (h * 0.123).clamp(35., 46.),
        );
        let pad = w * 0.055;
        let tx = x + pad;
        let span = if pic.split() { w * 0.39 } else { w * 0.48 };
        let rect = [x, y, w, h];
        self.hit(rect, cmd.clone());
        for k in 1..=5 {
            let grow = k as f32 * 2.;
            self.panel(
                [x - grow, y + grow * 0.25, w + grow * 2., h + grow],
                h * 0.06 + grow,
                opacity(rgb(0), 0.026),
                CLEAR,
            );
        }
        let base = if tint[0] > 0.5 { rgb(0x25252c) } else { tint };
        self.focal_art(&graph::jacket(m, i, 0), pic, rect, base);
        let kicker = if c.role == "试映记录"
            && let Some((_, s)) = c.title.split_once(" · ")
        {
            format!("{s}    {}", version(m, i))
        } else {
            info(m, i)
        };
        self.glyph(
            tx + 9.,
            y + h * 0.343,
            if c.attempt { Icon::Movie } else { Icon::Page },
            white,
        );
        self.text(
            [tx + 28., y + h * 0.343 + 5.],
            span - 27.,
            14.,
            true,
            white,
            &kicker,
        );
        self.fitted(
            [tx, y + h * 0.546],
            span,
            h * 0.135,
            22.,
            white,
            title(m, i),
        );
        let description = if pic.manuscript() {
            m.works[i]
                .identity
                .path
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string()
        } else {
            sample(m, i)
        };
        self.text(
            [tx, y + h * 0.665],
            span,
            if h < 280. { 13. } else { 15. },
            false,
            white,
            &description,
        );
        let by = y + h * 0.83;
        let button = [tx, by - size * 0.5, 132., size];
        let hover = self.control(button, cmd);
        self.panel(button, 10., mix(white, rgb(0xffd4b9), hover), CLEAR);
        self.glyph(
            tx + 26.,
            by,
            Icon::preview(m.studio.media[i].and_then(|k| m.media.get(k))),
            dark,
        );
        self.text([tx + 47., by + 5.], 79., 15., true, dark, label);
        let more = tx + 144. + size * 0.5;
        let rect = [more - size * 0.5, by - size * 0.5, size, size];
        let hover = self.control(rect, op(Op::More));
        self.panel(
            rect,
            size * 0.5,
            opacity(white, 0.057 + hover * 0.103),
            CLEAR,
        );
        self.glyph(more, by, Icon::Dots, white);
        [more, by]
    }
    fn details(&mut self, m: &Overview, i: usize, [x, y]: [f32; 2], [w, h]: [f32; 2]) {
        let p = self.colors;
        let work = &m.works[i];
        let card = &m.studio.cards[i];
        let file = &work.carriers[0];
        let mut rows = vec![
            ("展开创作脉络", op(Op::Node(i))),
            ("局部画布", Action::Open(file.open())),
        ];
        if work.relations > 0 {
            rows.push((
                "查看直接关系",
                op(Op::Filter(work.identity.work_id.clone())),
            ));
        }
        if let Some(key) = &file.reference {
            rows.push((
                "查看提及这份作品的原文",
                Action::Open(Request::Proof(key.clone())),
            ));
        }
        let height = rows.len() as f32 * 42. + 80.;
        let x = x - 24.;
        let y = y - height - 25.;
        let shade = [0., 0., w, h];
        self.hit(shade, op(Op::More));
        self.panel(shade, 0., opacity(rgb(0), 0.29), CLEAR);
        self.panel([x, y, 292., height], 18., p.paper, p.border);
        self.text([x + 19., y + 27.], 254., 16., true, p.ink, &card.title);
        self.text([x + 19., y + 52.], 254., 13., false, p.muted, &card.reason);
        for (j, (name, cmd)) in rows.into_iter().enumerate() {
            let cy = y + 87. + j as f32 * 42.;
            let r = [x + 6., cy - 20., 280., 40.];
            let hot = self.control(r, cmd);
            if hot > 0. {
                self.panel(r, 10., opacity(p.wash, p.wash[3] * hot), CLEAR);
            }
            self.text([x + 19., cy + 5.], 246., 15., true, p.ink, name);
            self.glyph(x + 264., cy, Icon::Next, p.muted);
        }
    }
}
impl Frame<'_> {
    fn neighbors(&mut self, art: &mut Covers<'_>, s: &mut State, i: usize, [x, y, w, h]: Rect) {
        let m = art.map;
        let p = self.colors;
        let list = edges(m, i);
        let n = list.len();
        s.limits[1] = n.saturating_sub(3);
        s.first = s.first.min(s.limits[1]);
        let pitch = h * 0.311;
        s.stride[1] = pitch * self.scale;
        let tx = x + w * 0.305;
        let side = pitch * 0.736;
        let tw = x + w - tx;
        let row_count = n.min(3);
        if n == 0 {
            let pos = x + w * 0.16;
            let cy = y + h * 0.5;
            let c = &m.studio.cards[i];
            self.text(
                [pos, cy - 40.],
                w * 0.82,
                20.,
                true,
                p.ink,
                "还没有可核对的联系",
            );
            self.text([pos, cy - 5.], w * 0.82, 15., false, p.muted, &c.reason);
            let active = self.hit(
                [pos, cy + 13., 195., 42.],
                Action::Open(m.works[i].carriers[0].open()),
            );
            self.text(
                [pos, cy + 40.],
                w * 0.82,
                16.,
                active,
                p.accent,
                "局部画布  ›",
            );
            return;
        }
        for (row, e) in list.iter().skip(s.first).take(3).enumerate() {
            let d = row as f32 - (row_count - 1) as f32 * 0.5;
            let cy = y + h * 0.5 + pitch * d;
            let mut edition = "";
            let (other, name, meta, cmd, arrow, label, req) = match e {
                Edge::Local(group) => {
                    let l = &m.studio.links[group[0]];
                    let j = l.other(i);
                    let b = l.carrier(j);
                    let file = &m.works[j].carriers[b];
                    let out = l.from == i;
                    let incoming = l.carrier(i);
                    if group.len() > 1 {
                        edition = "多个文件";
                    } else if incoming != 0 {
                        let v = &m.works[i].carriers[incoming].version;
                        edition = if v == "未标版本" {
                            "其他文件"
                        } else {
                            v
                        };
                    }
                    let (arrow, label) = if l.direct.is_none() {
                        (0, if out { "被引" } else { "链接" })
                    } else if out {
                        (
                            1,
                            if l.label == "采用" {
                                "被采用"
                            } else {
                                l.label
                            },
                        )
                    } else {
                        (-1, l.label)
                    };
                    let (name, meta, cmd) = if b == 0 {
                        (title(m, j), info(m, j), op(Op::Feature(j)))
                    } else {
                        (
                            file.caption.as_str(),
                            format!("对应文件  ·  {}", file.version),
                            Action::Open(file.open()),
                        )
                    };
                    (
                        Some((j, b)),
                        name,
                        meta,
                        cmd,
                        arrow,
                        label,
                        m.link_proof(group),
                    )
                }
                Edge::Cross(k) => {
                    let r = &m.relations[*k];
                    let local = &m.works[i].identity;
                    let out = r.source.work_id == local.work_id;
                    let (near, far, path) = if out {
                        (&r.source, &r.product, &r.to)
                    } else {
                        (&r.product, &r.source, &r.from)
                    };
                    if near.file_id != local.file_id {
                        edition = if near.version == "未标版本" {
                            "其他文件"
                        } else {
                            &near.version
                        };
                    }
                    let meta = format!("跨项目   ·   {}", path.split('/').next().unwrap_or(path));
                    (
                        None,
                        far.title.as_str(),
                        meta,
                        Action::Open(far.open(path)),
                        if out { 1 } else { -1 },
                        r.short_label(),
                        r.proof(),
                    )
                }
            };
            let r = [tx - 6., cy - side * 0.5 - 6., tw + 6., side + 12.];
            let over = self.hit(r, cmd);
            if over {
                self.panel(r, 14., p.wash, CLEAR);
            }
            let rect = [tx, cy - side * 0.5, side, side];
            if let Some((j, b)) = other {
                self.tile(art, j, b, row + 1, rect);
            } else {
                self.panel(rect, 10., p.wash, CLEAR);
                self.glyph(tx + side * 0.5, cy, Icon::Project, p.accent);
            }
            let left = tx + side + 15.;
            let span = x + w - left - 30.;
            self.text(
                [left, cy - 5.],
                span,
                (side * 0.215).clamp(15., 19.),
                true,
                p.ink,
                name,
            );
            self.text(
                [left, cy + 20.],
                span,
                if side < 68. { 12. } else { 14. },
                false,
                p.muted,
                &meta,
            );
            self.glyph(
                x + w - 14.,
                cy,
                Icon::Next,
                if over { p.ink } else { opacity(p.muted, 0.58) },
            );
            self.thread(
                [x, y + h * 0.5 + pitch * 0.248 * d],
                [tx - 4., cy],
                label,
                arrow,
                req,
                edition,
            );
        }
        let base = y - 19.;
        let area = [tx - 4., base - 19., tw - 100., 36.];
        let over = self.hit(area, op(Op::Node(i)));
        let text = if n > 3 {
            format!("全部脉络   {}–{} / {n}  ›", s.first + 1, s.first + 3)
        } else {
            format!("展开脉络   {n}  ›")
        };
        self.text(
            [tx, base + 5.],
            tw - 84.,
            13.,
            over,
            if over { p.ink } else { p.muted },
            &text,
        );
        if n > 3 {
            self.round_nav(
                x + w - 62.,
                base,
                false,
                (s.first > 0).then_some(Op::Connections(-1)),
            );
            self.round_nav(
                x + w - 19.,
                base,
                true,
                (s.first < s.limits[1]).then_some(Op::Connections(1)),
            );
        }
    }
    fn shelf_row(
        &mut self,
        art: &mut Covers<'_>,
        s: &mut State,
        items: &[usize],
        [x, y, w, h]: Rect,
    ) {
        let m = art.map;
        let p = self.colors;
        let gap = (w * 0.018).clamp(16., 26.);
        let columns = ((w + gap) / ((h * 1.12).clamp(137., 222.) + gap))
            .round()
            .clamp(3., 8.) as usize;
        let stride = (w + gap) / columns as f32;
        let width = stride - gap;
        let height = h.min(width * 0.91);
        s.columns = columns;
        s.stride[0] = stride * self.scale;
        s.limits[0] = items.len().saturating_sub(columns);
        s.start = s.start.min(s.limits[0]);
        self.text([x, y + 8.], 143., 22., true, p.ink, "作品与尝试");
        for (k, name) in ["全部", "文稿", "尝试"].into_iter().enumerate() {
            let left = x + 144. + k as f32 * 55.;
            let action = op(Op::ShelfFilter(k));
            let hover = self.control([left - 9., y - 19., 48., 39.], action.clone());
            let on = k == s.filter;
            self.text(
                [left, y + 6.],
                40.,
                14.,
                on,
                if on {
                    p.ink
                } else {
                    mix(p.muted, p.ink, hover)
                },
                name,
            );
            if on {
                let [left, width] = self.feedback.underline(Some(&action), name, [left, 27.]);
                self.line([left, y + 15.], [left + width, y + 15.], 1.9, p.ink);
            }
        }
        if s.limits[0] > 0 {
            self.round_nav(
                x + w - 62.,
                y,
                false,
                (s.start > 0).then_some(Op::ShelfMove(-1)),
            );
            self.round_nav(
                x + w - 19.,
                y,
                true,
                (s.start < s.limits[0]).then_some(Op::ShelfMove(1)),
            );
        }
        if items.is_empty() {
            self.text(
                [x, y + 92.],
                w,
                16.,
                false,
                p.muted,
                "这个分类下没有其他作品",
            );
        }
        for (slot, &i) in items.iter().skip(s.start).take(columns).enumerate() {
            let tx = x + stride * slot as f32;
            let ty = y + 36.;
            let hover = self.hit([tx, ty - 6., width, height + 64.], op(Op::Feature(i)));
            let r = [tx, ty - if hover { 5. } else { 0. }, width, height];
            self.tile(art, i, 0, slot + 4, r);
            self.text(
                [tx, ty + height + 28.],
                width,
                16.,
                true,
                if hover { p.accent } else { p.ink },
                title(m, i),
            );
            self.text(
                [tx, ty + height + 52.],
                width,
                13.,
                false,
                p.muted,
                &info(m, i),
            );
        }
    }
}

impl Canvas {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::canvas::scene::overview::studio) fn draw_feature(
        &mut self,
        m: &Overview,
        fonts: &FontSet,
        [pw, ph, sf]: [f32; 3],
        dark: bool,
        _back: bool,
        message: Option<&str>,
        proxy: &Proxy,
    ) {
        let unit = sf
            .min(pw / 944.)
            .min(ph / 670.)
            .max((pw / 1480.).min(ph / 960.));
        let [w, h] = [pw / unit, ph / unit];
        let g = self.gallery.as_mut().unwrap();
        g.unit = unit;
        let s = &mut g.studio.feature;
        let Some(i) = s.selected(m).or_else(|| opening(m)) else {
            return;
        };
        s.current = Some(m.works[i].identity.work_id.clone());
        self.shelf.prepare(m);
        let items = self.shelf.items(m, i, s.filter);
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
        let mut art = Covers {
            map: m,
            lib: Library {
                viewer: &mut self.viewer,
                proxy,
                design: &mut self.design,
            },
        };
        let width = (w - 56.).min(h * 1.62);
        let x = (w - width) * 0.5;
        let y = 31.;
        let cover_w = width * 0.58;
        let height = (h * 0.403).clamp(cover_w * 0.47, cover_w * 0.567);
        let shelf = y + height + (h * 0.073).min(82.).min((h - y - height - 265.).max(35.));
        s.split = [(x + cover_w) * unit, (shelf - 30.) * unit];
        self.plot = [(y - 6.) * unit, ph];
        let pic = art.lib.fit(&graph::jacket(m, i, 0), Some(cover_w / height));
        let tint = art.lib.tint(&pic, dark);
        f.backdrop([w, h], tint, y + height + 92.);
        let more = f.hero(&art, i, [x, y, cover_w, height], &pic, tint);
        f.neighbors(&mut art, s, i, [x + cover_w, y, width - cover_w, height]);
        f.shelf_row(&mut art, s, &items, [x, shelf, width, h - shelf - 127.]);
        if let Some(note) =
            message.or((m.skipped_texts > 0).then_some("部分文本未解析，创作脉络可能不全"))
        {
            f.text([x, h - 9.], width, 13., false, colors.muted, note);
        }
        if s.menu {
            f.details(m, i, more, [w, h]);
        }
    }
}

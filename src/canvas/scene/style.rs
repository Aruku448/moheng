use super::*;
use moheng::fonts::TextFace;
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn opacity(mut c: Color, a: f32) -> Color {
    c[3] = a;
    c
}
pub(super) fn palette(dark: bool) -> Colors {
    Colors::new(dark)
}
#[derive(Clone, Copy)]
pub(super) enum Icon {
    Grid,
    Graph,
    Find,
    Files,
    Movie,
    Page,
    Play,
    Expand,
    Back,
    Next,
    Dots,
    Project,
}
impl Icon {
    pub(super) fn preview(media: Option<&crate::lineage::Media>) -> Self {
        match media.map(|m| m.kind) {
            Some(crate::lineage::MediaKind::Image) => Self::Expand,
            Some(_) => Self::Play,
            None => Self::Page,
        }
    }
}

impl Frame<'_> {
    pub(super) fn media_mark(&mut self, [cx, cy]: [f32; 2], icon: Icon, hot: f32) {
        self.panel(
            [cx - 17., cy - 17., 34., 34.],
            17.,
            opacity(rgb(0x181416), 0.67 + 0.25 * hot),
            CLEAR,
        );
        self.glyph(cx, cy, icon, rgb(0xffffff));
    }

    pub(super) fn glyph(&mut self, x: f32, y: f32, icon: Icon, c: Color) {
        let stroke = |f: &mut Self, pts: &[[f32; 2]]| {
            for p in pts.windows(2) {
                f.line(
                    [x + p[0][0], y + p[0][1]],
                    [x + p[1][0], y + p[1][1]],
                    1.65,
                    c,
                );
            }
        };
        let dot = |f: &mut Self, u: f32, v: f32, r: f32| {
            f.panel([x + u - r, y + v - r, r * 2., r * 2.], r, c, CLEAR)
        };
        match icon {
            Icon::Back | Icon::Next => {
                let sign = if matches!(icon, Icon::Back) { -1. } else { 1. };
                stroke(
                    self,
                    &[[-2. * sign, -4.5], [2.5 * sign, 0.], [-2. * sign, 4.5]],
                );
            }
            Icon::Find => {
                self.panel([x - 8., y - 8., 13., 13.], 6.5, CLEAR, c);
                stroke(self, &[[3., 3.], [8., 8.]]);
            }
            Icon::Grid => {
                for (u, v) in [(-8., -8.), (2., -8.), (-8., 2.), (2., 2.)] {
                    self.panel([x + u, y + v, 6., 6.], 1.3, CLEAR, c);
                }
            }
            Icon::Files => {
                for u in [-7., -2., 3.] {
                    stroke(self, &[[u, -7.], [if u > 0. { u + 4. } else { u }, 7.]]);
                }
            }
            Icon::Graph => {
                stroke(self, &[[6., -6.], [-6., 0.], [6., 6.]]);
                for (u, v) in [(-6., 0.), (6., -6.), (6., 6.)] {
                    dot(self, u, v, 2.6);
                }
            }
            Icon::Dots => {
                for u in [-6., 0., 6.] {
                    dot(self, u, 0., 1.5);
                }
            }
            Icon::Movie => {
                self.panel([x - 8., y - 6., 16., 13.], 2., CLEAR, c);
                stroke(self, &[[-8., -1.], [8., -1.]]);
                for u in [-5., 0., 5.] {
                    stroke(self, &[[u, -2.], [u + 2., -6.]]);
                }
            }
            Icon::Expand => {
                for (u, v) in [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.)] {
                    stroke(
                        self,
                        &[[2.6 * u, 7. * v], [7. * u, 7. * v], [7. * u, 2.6 * v]],
                    );
                }
            }
            Icon::Play => stroke(self, &[[-5., -7.], [7., 0.], [-5., 7.], [-5., -7.]]),
            Icon::Page => {
                stroke(
                    self,
                    &[
                        [-5., 7.],
                        [-5., -7.],
                        [2., -7.],
                        [6., -3.],
                        [6., 7.],
                        [-5., 7.],
                    ],
                );
                stroke(self, &[[2., -6.], [2., -3.], [5., -3.]]);
                for v in [0., 3.] {
                    stroke(self, &[[-2., v], [2., v]]);
                }
            }
            Icon::Project => {
                stroke(
                    self,
                    &[
                        [-8., -5.],
                        [-3., -5.],
                        [0., -2.],
                        [8., -2.],
                        [8., 6.],
                        [-8., 6.],
                        [-8., -5.],
                    ],
                );
            }
        }
    }
    pub(super) fn backdrop(&mut self, [w, h]: [f32; 2], tint: Color, bottom: f32) {
        let bg = self.colors.ground;
        self.panel([0., 0., w, h], 0., bg, CLEAR);
        self.fade(w, tint, bottom, h);
    }
    pub(super) fn fade(&mut self, w: f32, tint: Color, bottom: f32, limit: f32) {
        let bg = self.colors.ground;
        for j in 0..128 {
            let t = j as f32 / 128.;
            if t * bottom >= limit {
                break;
            }
            // Keep the body's wash continuous with the fixed header.
            let edge = (t * 8.).min(1.);
            let weight = edge * (2. - edge) * if bg[0] < 0.5 { 0.52 } else { 0.18 };
            let color =
                std::array::from_fn(|k| bg[k] + (tint[k] - bg[k]) * weight * (1. - t).powi(2));
            self.panel(
                [
                    0.,
                    t * bottom,
                    w,
                    (bottom / 128. + 1.).min(limit - t * bottom),
                ],
                0.,
                color,
                CLEAR,
            );
        }
    }

    pub(super) fn measure_title(&self, name: &str, em: f32) -> f32 {
        name.chars()
            .map(|c| self.fonts.char_advance(c, TextFace::Bold, em))
            .sum()
    }
    pub(super) fn fitted(
        &mut self,
        at: [f32; 2],
        w: f32,
        size: f32,
        min: f32,
        ink: Color,
        name: &str,
    ) {
        let target = (size * w / (self.measure_title(name, size) + 3.)).clamp(min, size);
        self.text(at, w, target, true, ink, name);
    }
    pub(super) fn centered(&mut self, [x, y]: [f32; 2], w: f32, em: f32, c: Color, name: &str) {
        let size = em.min((w - 3.) / self.measure_title(name, 1.).max(1.));
        let half = self.measure_title(name, size) * 0.5;
        self.text([x - half, y + size * 0.35], w + 2., size, true, c, name);
    }
    pub(super) fn imprint(
        &mut self,
        role: &str,
        name: &str,
        version: &str,
        [x, y, w, h]: Rect,
        wide: bool,
    ) {
        let cx = x + if wide { w * 0.764 } else { w * 0.5 };
        let cy = y + h * 0.5;
        let width = if wide { w * 0.27 } else { w * 0.72 };
        let ink = rgb(0x252938);
        let white = rgb(0xfff9ed);
        match role {
            "工程" | "镜头" => {
                let digits = name
                    .split(|c: char| !c.is_ascii_digit())
                    .find(|p| !p.is_empty());
                self.centered([cx, cy], width, h * 0.38, white, digits.unwrap_or("◈"));
            }
            "诗译" => {
                self.centered([cx, cy], width, h * 0.23, rgb(0x432534), "诗 译");
                if !version.is_empty() {
                    self.centered([cx, cy - h * 0.23], width, h * 0.068, ink, version);
                }
            }
            "演出本" | "文稿" => {
                let n = name.graphemes(true).count();
                if n <= 7 && n > 3 && !name.chars().any(|c| c.is_ascii_alphanumeric()) {
                    let at = name.grapheme_indices(true).nth(n.div_ceil(2)).unwrap().0;
                    self.centered(
                        [cx - width * 0.09, cy - h * 0.106],
                        width * 0.86,
                        h * 0.20,
                        ink,
                        &name[..at],
                    );
                    self.centered(
                        [cx + width * 0.10, cy + h * 0.118],
                        width * 0.86,
                        h * 0.20,
                        ink,
                        &name[at..],
                    );
                } else {
                    self.centered(
                        [cx, cy],
                        width,
                        h * 0.21,
                        ink,
                        if n > 10 { role } else { name },
                    );
                }
            }
            "试听记录" | "录音" => {
                let mark = ["第一稿", "第二稿", "第三稿", "第四稿", "第五稿"]
                    .iter()
                    .position(|v| name.contains(v))
                    .map_or("♪", |j| ["I", "II", "III", "IV", "V"][j]);
                self.centered(
                    [x + w * if wide { 0.65 } else { 0.21 }, cy],
                    width * 0.4,
                    h * 0.18,
                    white,
                    mark,
                );
            }
            _ => {}
        }
    }
    pub(super) fn thread(
        &mut self,
        [x, y]: [f32; 2],
        [u, v]: [f32; 2],
        label: &str,
        arrow: i8,
        req: Request,
        edition: &str,
    ) {
        let p = self.colors;
        // In the tree the second point is the newly revealed branch.
        // On long runs keep the label and its proof target by that child.
        let distance = (v - y).abs();
        let span = (x - u).abs();
        let bend = if distance > 235. {
            (0.5 + (distance - 235.) / 400.).min(1.)
        } else {
            0.5
        };
        let mid = [(x + u) * 0.5, y + (v - y) * bend * bend * (3. - 2. * bend)];
        let area = [mid[0] - 40., mid[1] - 19., 80., 38.];
        let hot = self.hit(area, Action::Open(req));
        let c = if arrow != 0 || hot { p.accent } else { p.muted };
        let mut prev = [x, y];
        let radius = self.measure_title(label, 13.) * 0.5 + 8.;
        for j in 1..=60 {
            let t = j as f32 / 60.;
            let t_y = if t <= 0.5 {
                t * 2. * bend
            } else {
                bend + (t - 0.5) * 2. * (1. - bend)
            };
            let pt = [x + t * (u - x), y + (v - y) * t_y * t_y * (3. - 2. * t_y)];
            if ((pt[0] - mid[0]).abs() > radius || (pt[1] - mid[1]).abs() > 22.)
                && (arrow != 0 || j % 4 < 2)
            {
                self.line(
                    prev,
                    pt,
                    if hot {
                        2.2
                    } else if arrow != 0 {
                        1.5
                    } else {
                        1.1
                    },
                    opacity(c, if arrow == 0 && !hot { 0.58 } else { 1. }),
                );
            }
            prev = pt;
        }
        if arrow != 0 {
            let end = if arrow < 0 { [x, y] } else { [u, v] };
            for side in [-5., 5.] {
                self.line(
                    end,
                    [end[0] - 8. * arrow as f32 * (u - x).signum(), end[1] + side],
                    1.6,
                    c,
                );
            }
        }
        if hot {
            self.panel(area, 19., p.wash, CLEAR);
        }
        self.centered(mid, 78., 13., c, label);
        if !edition.is_empty() {
            self.centered(
                [mid[0], mid[1] + 18.],
                (span - 10.).max(1.),
                11.,
                p.muted,
                edition,
            );
        }
    }
}

impl Frame<'_> {
    pub(super) fn chip(&mut self, [x, y, w, h]: Rect, name: &str, active: bool, command: Action) {
        let hot = self.control([x, y, w, h], command);
        let p = self.colors;
        let (bg, fg) = if active {
            (mix(p.ink, p.accent, hot), p.ground)
        } else {
            (mix(p.wash, p.border, hot), p.ink)
        };
        self.panel([x, y, w, h], 10_f32.min(h / 2.), bg, CLEAR);
        self.command_text([x, y, w, h], name, fg);
    }

    fn command_text(&mut self, [x, y, w, h]: Rect, name: &str, ink: Color) {
        let cy = y + h / 2.;
        if let Some((text, key)) = name.rsplit_once(' ')
            && matches!(
                key,
                "Esc"
                    | "Enter"
                    | "H"
                    | "O"
                    | "X"
                    | "M"
                    | "F"
                    | "N"
                    | "P"
                    | "G"
                    | "C"
                    | "B"
                    | "Y"
                    | "L"
                    | "V"
                    | "/"
                    | "A"
            )
        {
            let text = text.trim_end();
            let key_w = (self.measure_title(key, 11.) + 9.).max(18.);
            let text_w = self.measure_title(text, 14.);
            let left = x + (w - key_w - text_w - 8.) * 0.5;
            if left >= x + 3. {
                self.text([left, cy + 5.], text_w + 3., 14., true, ink, text);
                let key_x = left + text_w + 8.;
                self.panel([key_x, cy - 9., key_w, 18.], 4., CLEAR, opacity(ink, 0.45));
                self.centered([key_x + key_w / 2., cy], key_w - 3., 11., ink, key);
                return;
            }
            self.centered([x + w / 2., cy], w - 8., 14., ink, text);
            return;
        }
        self.centered([x + w / 2., cy], w - 14., 14., ink, name);
    }
    pub(super) fn round_icon(&mut self, [x, y]: [f32; 2], icon: Icon, command: Option<Action>) {
        let p = self.colors;
        let r = [x - 17., y - 17., 34., 34.];
        let (bg, fg) = if let Some(a) = command {
            (self.hover_ink(r, a, p.wash, p.border), p.ink)
        } else {
            (CLEAR, opacity(p.muted, 0.35))
        };
        self.panel(r, 17., bg, CLEAR);
        self.glyph(x, y, icon, fg);
    }

    pub(super) fn nav_item(
        &mut self,
        [x, y, w]: [f32; 3],
        icon: Icon,
        label: &str,
        action: Action,
    ) {
        let r = [x, y - 18., w, 36.];
        let hot = self.control(r, action);
        let p = self.colors;
        self.panel(r, 10., mix(p.wash, p.border, hot), CLEAR);
        self.glyph(x + 20., y, icon, mix(p.muted, p.ink, hot));
        self.command_text([x + 32., y - 18., w - 39., 36.], label, p.ink);
    }
    pub(super) fn tab_label(
        &mut self,
        area: Rect,
        name: &str,
        active: bool,
        command: Option<Action>,
    ) -> bool {
        let p = self.colors;
        let [x, y, w, h] = area;
        let enabled = command.is_some();
        let width = self.measure_title(name, 15.).min(w);
        let left = x + (w - width) * 0.5;
        let [line_x, line_width] = if active {
            self.feedback
                .underline(command.as_ref(), name, [left, width])
        } else {
            [left, width]
        };
        let hot = enabled && self.hover == Some(self.hits.len());
        let amount = command.map_or(0., |a| self.control(area, a));
        let cy = y + h / 2.;
        let color = if active {
            p.ink
        } else if enabled {
            mix(p.muted, p.ink, amount)
        } else {
            opacity(p.muted, 0.46)
        };
        self.text([left, cy + 5.], width + 4., 15., active, color, name);
        if active || amount > 0. {
            self.panel(
                [line_x, cy + 16., line_width, if active { 2.5 } else { 2. }],
                1.,
                if active {
                    p.ink
                } else {
                    opacity(p.border, p.border[3] * amount)
                },
                CLEAR,
            );
        }
        hot
    }

    pub(super) fn switch_label(
        &mut self,
        [x, y]: [f32; 2],
        name: &str,
        active: bool,
        action: Action,
    ) -> f32 {
        let w = self.measure_title(name, 15.);
        self.tab_label([x - 8., y - 20., w + 16., 40.], name, active, Some(action));
        w + 26.
    }
    pub(super) fn zoom_bar(&mut self, [x, y]: [f32; 2], zoom: f32, op: impl Fn(i8) -> Action) {
        let p = self.colors;
        self.panel([x, y - 18., 154., 36.], 10., p.wash, CLEAR);
        for (offset, label, value, width) in [
            (0., "−".to_string(), -1, 40.),
            (40., format!("{:.0}%", zoom * 100.), 0, 74.),
            (114., "+".to_string(), 1, 40.),
        ] {
            let a = [x + offset, y - 18., width, 36.];
            let hot = self.control(a, op(value));
            if hot > 0. {
                self.panel(a, 10., opacity(p.border, p.border[3] * hot), CLEAR);
            }
            self.centered(
                [x + offset + width * 0.5, y],
                width - 4.,
                if value == 0 { 14. } else { 19. },
                p.ink,
                &label,
            );
        }
    }
    pub(super) fn landscape(
        &mut self,
        [w, h]: [f32; 2],
        tint: Color,
        head: f32,
        zoom: f32,
        pan: [f32; 2],
    ) {
        self.backdrop([w, h], tint, h * 0.79);
        let d = (30. * zoom.sqrt()).max(19.);
        let p = self.colors;
        let dot = opacity(p.ink, if p.ground[0] < 0.5 { 0.015 } else { 0.095 });
        let mut x = (w * 0.5 + pan[0]).rem_euclid(d);
        while x < w {
            let mut y = head + ((h - head) * 0.5 + pan[1]).rem_euclid(d);
            while y < h {
                self.panel([x, y, 1.65, 1.65], 0.82, dot, CLEAR);
                y += d;
            }
            x += d;
        }
    }
    /// Cover panned art and its targets with the fixed navigation surface.
    pub(super) fn trim_plot(&mut self, [w, h]: [f32; 2], tint: Color, head: f32, foot: f32) {
        let top = head * self.scale;
        let bottom = (h - foot) * self.scale;
        for hit in &mut *self.hits {
            let y = hit.area[1].max(top);
            hit.area[3] = ((hit.area[1] + hit.area[3]).min(bottom) - y).max(0.);
            hit.area[1] = y;
        }
        self.fade(w, tint, h * 0.79, head);
        self.panel([0., h - foot, w, foot], 0., self.colors.ground, CLEAR);
    }
}

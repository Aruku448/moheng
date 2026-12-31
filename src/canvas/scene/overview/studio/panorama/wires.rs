//! Colour indicates the user's grouping only. A labelled route always
//! originates with the catalogue and opens the corresponding proof.
use super::*;

enum Bend {
    Across,
    Vertical,
    Over,
}

impl Frame<'_> {
    pub(super) fn branch_curve(&mut self, a: [f32; 2], b: [f32; 2], ink: Color, alpha: f32) {
        self.curve(a, b, opacity(ink, alpha), Bend::Across, false);
    }

    pub(super) fn fork_curve(
        &mut self,
        [x, y]: [f32; 2],
        [u, v]: [f32; 2],
        ink: Color,
        forward: Option<bool>,
    ) {
        // A dragged or upstream branch may sit on either side of the work.
        // The space on the right of the heading belongs to the first cover.
        // Approach from above or below if the heading moved to the left.
        let dy = (v - y).signum();
        let (a, b, bend) = if u - x >= 186. {
            ([x + 110., y + 27. * dy], [u - 59., v], Bend::Across)
        } else if (v - y).abs() >= 171. {
            (
                [x, y + if dy > 0. { 128. } else { -74. }],
                [u, v + if dy > 0. { -36. } else { 72. }],
                Bend::Vertical,
            )
        } else {
            ([x, y - 74.], [u, v - 36.], Bend::Over)
        };
        let (start, end) = if forward == Some(false) {
            (b, a)
        } else {
            (a, b)
        };
        self.curve(start, end, opacity(ink, 0.85), bend, forward.is_some());
    }

    fn curve(&mut self, a: [f32; 2], b: [f32; 2], ink: Color, bend: Bend, arrow: bool) {
        let mut prev = a;
        let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
        let steps = if self.scale < 0.32 { 8 } else { 36 };
        for j in 1..=steps {
            let t = j as f32 / steps as f32;
            let v = t * t * (3. - 2. * t);
            let next = match bend {
                Bend::Across => [a[0] + dx * t, a[1] + dy * v],
                Bend::Vertical => [a[0] + dx * v, a[1] + dy * t],
                Bend::Over => [
                    a[0] + dx * v,
                    a[1] + dy * t - (260. + 2. * dy.abs()) * t * (1. - t),
                ],
            };
            self.line(prev, next, 1.65, ink);
            if arrow && j == steps {
                self.path_arrow(prev, next, ink);
            }
            prev = next;
        }
    }

    pub(super) fn path_arrow(&mut self, from: [f32; 2], tip: [f32; 2], ink: Color) {
        let n = (tip[0] - from[0]).hypot(tip[1] - from[1]).max(0.01);
        let [dx, dy] = [0, 1].map(|k| (tip[k] - from[k]) / n);
        for sign in [-5., 5.] {
            self.line(
                tip,
                [tip[0] - 8. * dx + sign * dy, tip[1] - 8. * dy - sign * dx],
                1.6,
                ink,
            );
        }
    }

    // A long curve can run behind other works. Keep the proof button in
    // the header's reserved space, shared with “＋ 分叉” in edit mode.
    pub(super) fn fork_badge(
        &mut self,
        m: &Overview,
        group: &[usize],
        [x, y]: [f32; 2],
        ink: Color,
    ) {
        let l = &m.studio.links[group[0]];
        let text = if group.len() > 1 {
            format!("{} · 多份", l.label)
        } else if l.from_file != 0 || l.to_file != 0 {
            format!("{} · 其他文件", l.label)
        } else {
            l.label.to_owned()
        };
        let width = (self.measure_title(&text, 13.) + 22.).clamp(58., 102.);
        let area = [x - width * 0.5, y + 35., width, 30.];
        let hot = self.hit(area, Action::Open(m.link_proof(group)));
        self.panel(area, 15., if hot { ink } else { opacity(ink, 0.13) }, CLEAR);
        self.centered(
            [x, y + 50.],
            width - 8.,
            13.,
            if hot { self.colors.ground } else { ink },
            &text,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn path_segment(
        &mut self,
        m: &Overview,
        from: usize,
        to: usize,
        a: [f32; 2],
        b: [f32; 2],
        ink: Color,
        tiny: bool,
    ) {
        let delta = [b[0] - a[0], b[1] - a[1]];
        if tiny {
            self.line(a, b, 4., opacity(ink, 0.58));
            return;
        }
        let group = link(m, from, to);
        if group.is_empty() {
            self.branch_curve(a, b, ink, 0.32);
            return;
        }
        if delta[0].abs() >= 290. && delta[1].abs() < 150. {
            let side = delta[0].signum();
            self.connection(
                m,
                &group,
                from,
                [0, 0],
                [a[0] + side * 113., a[1] + 2.],
                [b[0] - side * 113., b[1] + 2.],
            );
            return;
        }

        // Free placement may be vertical or reverse the left/right order.
        // Intersect the ray with each cover instead of inferring an arrow
        // from the new positions. The tree and spotlight keep every link.
        let l = &m.studio.links[group[0]];
        let length = delta[0].hypot(delta[1]).max(1.);
        let dir = delta.map(|n| n / length);
        let radius = 1. / (dir[0].abs() / 113.).max(dir[1].abs() / 74.);
        let start = [0, 1].map(|i| a[i] + dir[i] * radius);
        let end = [0, 1].map(|i| b[i] - dir[i] * radius);
        let direct = l.direct.is_some();
        let mut mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        let short = length - 2. * radius < 95.;
        if short {
            if delta[1].abs() > delta[0].abs() {
                mid[0] += 139.;
            } else {
                mid[1] -= 98.;
            }
        }
        let area = [mid[0] - 37., mid[1] - 15., 74., 30.];
        let hot = self.hit(area, Action::Open(m.link_proof(&group)));
        let tone = if direct || hot {
            self.colors.accent
        } else {
            self.colors.muted
        };
        for (p, q) in [(start, mid), (mid, end)] {
            if direct {
                self.line(p, q, if hot { 2.1 } else { 1.4 }, tone);
            } else {
                for j in (0..24).step_by(2) {
                    let step = |n: f32| [0, 1].map(|k| p[k] + (q[k] - p[k]) * n / 24.);
                    self.line(step(j as f32), step(j as f32 + 1.), 1.1, tone);
                }
            }
        }
        if direct {
            let tip = if l.from == from { end } else { start };
            self.path_arrow(mid, tip, tone);
        }
        self.panel(
            area,
            15.,
            if hot {
                self.colors.paper
            } else {
                self.colors.ground
            },
            CLEAR,
        );
        self.centered(mid, 69., 13., tone, l.label);
    }
}

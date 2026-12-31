//! Temporary comparison against the preceding project visit. Opening and
//! closing this sheet must never move the work or change playback.
use super::*;
const ROW: f32 = 83.;

impl Frame<'_> {
    pub(super) fn change_count(&mut self, [x, y]: [f32; 2], n: usize) {
        let p = self.colors;
        let over = self.hit([x - 18., y - 18., 39., 36.], op(Op::Changes));
        self.panel(
            [x - 18., y - 12., 36., 24.],
            12.,
            if over { p.ink } else { p.accent },
            CLEAR,
        );
        let count = if n > 999 {
            "999+".to_string()
        } else {
            n.to_string()
        };
        self.centered([x, y], 32., 13., p.ground, &count);
    }
}

#[derive(Clone, Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    pub(super) first: usize,
    pub(super) work: Option<String>,
    page: usize,
    last: usize,
    wheel: f32,
}

impl Panel {
    pub(super) fn drag(&mut self, origin: f32, dy: f32) {
        self.first = ((origin - dy / ROW).round() as usize).min(self.last);
    }
    pub(super) fn wheel(&mut self, step: f32) {
        self.wheel -= step;
        self.first = self
            .first
            .saturating_add_signed(self.wheel.trunc() as isize)
            .min(self.last);
        self.wheel = self.wheel.fract();
    }
    pub(super) fn step(&mut self, delta: i8) {
        let n = delta as isize * self.page as isize;
        self.first = self.first.saturating_add_signed(n).min(self.last);
    }
    pub(super) fn key(&mut self, key: &Key) -> Option<Action> {
        match key {
            Key::Named(NamedKey::Escape | NamedKey::Backspace) => return Some(op(Op::Changes)),
            Key::Named(NamedKey::PageDown) => self.step(1),
            Key::Named(NamedKey::PageUp) => self.step(-1),
            Key::Named(NamedKey::ArrowUp) => self.wheel(1.),
            Key::Named(NamedKey::ArrowDown) => self.wheel(-1.),
            Key::Named(NamedKey::Home) => self.first = 0,
            Key::Named(NamedKey::End) => self.first = self.last,
            Key::Character(k) => match k.to_ascii_lowercase().as_str() {
                "d" => return Some(op(Op::Changes)),
                "t" | "r" | "q" => return None,
                _ => {}
            },
            _ => {}
        }
        Some(Action::Idle)
    }
}

impl Canvas {
    pub(super) fn draw_recent(
        &mut self,
        map: &Overview,
        fonts: &FontSet,
        [pw, ph]: [f32; 2],
        dark: bool,
    ) {
        let gallery = self.gallery.as_mut().unwrap();
        let panel = &mut gallery.studio.recent;
        if !panel.open {
            return;
        }
        let unit = gallery.unit;
        let [w, h] = [pw / unit, ph / unit];
        self.plot = [0., ph];
        let p = palette(dark);
        let mut f = Frame {
            ink: &mut self.ink,
            feedback: &mut self.feedback,
            hits: &mut self.hits,
            fonts,
            hover: self.hover,
            scale: unit,
            offset: [0.; 2],
            colors: p,
        };
        let dim = [0., 0., w, h];
        f.hit(dim, op(Op::Changes));
        f.panel(
            dim,
            0.,
            opacity(rgb(0x07070e), if dark { 0.57 } else { 0.31 }),
            CLEAR,
        );
        let width = (w * 0.39).clamp(456., 570.);
        let x = w - width - 16.;
        let sheet = [x, 16., width, h - 32.];
        f.hit(sheet, Action::Idle);
        f.panel(sheet, 23., p.ground, p.border);
        let left = x + 29.;
        let end = w - 45.;
        f.text([left, 56.], width - 110., 14., true, p.muted, &map.project);
        f.text([left, 100.], width - 128., 31., true, p.ink, "上次以来");
        f.chip([end - 72., 42., 72., 36.], "收起", false, op(Op::Changes));
        let changes = &map.changes;
        let focus = panel
            .work
            .as_ref()
            .and_then(|id| map.works.iter().position(|w| &w.identity.work_id == id))
            .filter(|&i| changes.badge(i).is_some());
        let n = focus
            .and_then(|i| changes.badge(i))
            .map_or(changes.items.len(), |(_, n)| n);
        panel.page = ((h - 224.) / ROW).floor().max(1.) as usize;
        panel.last = n.saturating_sub(panel.page);
        panel.first = panel.first.min(panel.last);
        let note = if !changes.can_acknowledge() {
            "暂时无法保存对比记录".into()
        } else if changes.first {
            "第一次打开，以当前项目为起点".into()
        } else if n == 0 {
            "与上次查看相比，未发现新的变化".into()
        } else if let Some(i) = focus {
            f.chip(
                [end - 183., 42., 101., 36.],
                "全部变化",
                false,
                op(Op::AllChanges),
            );
            format!("{n} 项变化    ·    {}", map.studio.cards[i].title)
        } else {
            format!("{n} 项变化    ·    点条目在全景中定位")
        };
        f.text([left, 134.], width - 66., 15., false, p.muted, &note);
        if n == 0 {
            let cy = h * 0.51;
            f.panel(
                [x + width / 2. - 33., cy - 68., 66., 66.],
                33.,
                p.wash,
                CLEAR,
            );
            f.glyph(x + width / 2., cy - 35., Icon::Graph, p.accent);
            f.centered(
                [x + width / 2., cy + 38.],
                width - 76.,
                18.,
                p.ink,
                if changes.can_acknowledge() {
                    "新增的尝试、改稿和关系会出现在这里"
                } else {
                    "当前项目缺少可用的本机对比记录"
                },
            );
            f.centered(
                [x + width / 2., cy + 74.],
                width - 76.,
                14.,
                p.muted,
                "按 R 重新检查项目",
            );
            return;
        }
        for (k, item) in changes
            .items
            .iter()
            .filter(|item| focus.is_none() || item.work == focus)
            .skip(panel.first)
            .take(panel.page)
            .enumerate()
        {
            let y = 154. + k as f32 * ROW;
            let action = item.action.as_ref();
            let reserved = if action.is_some() { 96. } else { 0. };
            let position = item.work.filter(|&i| map.panorama.row(i).is_some());
            let row = [left - 10., y + 2., width - 38., ROW - 4.];
            let hot = position.is_some_and(|i| f.hit(row, op(Op::ChangedWork(i))));
            if hot {
                f.panel(row, 12., p.wash, CLEAR);
            } else {
                f.line([left, y], [end, y], 1., p.border);
            }
            let tone = if item.action.is_none() {
                p.output
            } else {
                p.accent
            };
            f.panel([left, y + 19., 6., 6.], 3., tone, CLEAR);
            f.text(
                [left + 14., y + 27.],
                width - 86. - reserved,
                14.,
                true,
                tone,
                item.label,
            );
            let span = width - 60. - reserved;
            let (first, second) = wrap(&f, &item.detail, span);
            f.text([left, y + 50.], span, 15., true, p.ink, first);
            f.text([left, y + 70.], span, 14., false, p.muted, second);
            if let Some(req) = action {
                let label = if matches!(req, Request::Canvas(_)) {
                    "局部画布"
                } else {
                    "查证据"
                };
                f.chip(
                    [end - 86., y + 23., 86., 36.],
                    label,
                    false,
                    Action::Open(req.clone()),
                );
            }
        }
        let mid = (left + end) * 0.5;
        let bottom = h - 58.;
        f.round_icon(
            [mid - 96., bottom],
            Icon::Back,
            (panel.first > 0).then_some(op(Op::BrowseChanges(-1))),
        );
        f.centered(
            [mid, bottom],
            133.,
            14.,
            p.muted,
            &format!(
                "{}–{} / {n}",
                panel.first + 1,
                (panel.first + panel.page).min(n)
            ),
        );
        f.round_icon(
            [mid + 96., bottom],
            Icon::Next,
            (panel.first < panel.last).then_some(op(Op::BrowseChanges(1))),
        );
    }
}

fn wrap<'a>(f: &Frame<'_>, s: &'a str, width: f32) -> (&'a str, &'a str) {
    use unicode_segmentation::UnicodeSegmentation;
    let mut used = 0.;
    for (i, g) in s.grapheme_indices(true) {
        used += f.measure_title(g, 15.);
        if used > width - 6. {
            return s.split_at(i);
        }
    }
    (s, "")
}

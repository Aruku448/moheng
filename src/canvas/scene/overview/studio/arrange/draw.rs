use super::*;
use panorama::{CARD, HEIGHT};

impl Editor {
    pub(in super::super) fn pinned(&self, i: usize) -> bool {
        self.locations
            .get(i)
            .copied()
            .flatten()
            .is_some_and(|(r, c)| self.rows()[r].items[c].pinned)
    }
    pub(in super::super) fn problem(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

impl Frame<'_> {
    pub(in super::super) fn pin_icon(&mut self, [x, y]: [f32; 2], ink: Color) {
        let path = [
            [-4., -6.],
            [4., -6.],
            [3., -5.],
            [3., -1.],
            [6., 2.],
            [-6., 2.],
            [-3., -1.],
            [-3., -5.],
            [-4., -6.],
        ];
        for p in path.windows(2) {
            self.line(
                [x + p[0][0], y + p[0][1]],
                [x + p[1][0], y + p[1][1]],
                1.45,
                ink,
            );
        }
        self.line([x, y + 2.], [x, y + 8.], 1.6, ink);
    }

    pub(in super::super) fn edit_nav(&mut self, m: &Overview, s: &State, [w, h]: [f32; 2]) {
        let e = &s.editor;
        let p = self.colors;
        let left = if e.selected.is_some() {
            w - 697.
        } else {
            w - 548.
        };
        if left > 72. {
            let title = if left < 190. {
                "整理画布".into()
            } else {
                format!("{}    /    整理画布", m.project)
            };
            self.text([28., 34.], left, 16., true, p.ink, &title);
        }
        if let Some((r, _)) = e.selected {
            self.chip(
                [w - 654., 9., 141., 36.],
                "从这里分叉  B",
                false,
                action(Edit::Fork(r)),
            );
        }
        let new = if e.selected.is_some() {
            "＋ 带到新方向"
        } else {
            "＋ 新方向   N"
        };
        self.chip([w - 501., 9., 146., 36.], new, false, action(Edit::New));
        for (x, label, cmd, history) in [
            (w - 341., "撤销", Edit::Undo, &e.undo),
            (w - 247., "重做", Edit::Redo, &e.redo),
        ] {
            let rect = [x, 9., 83., 36.];
            if history.is_empty() {
                self.centered([x + 41., 27.], 70., 14., opacity(p.ink, 0.36), label);
            } else {
                self.chip(rect, label, false, action(cmd));
            }
        }
        self.chip(
            [w - 148., 9., 117., 36.],
            "完成   O",
            true,
            action(Edit::Toggle),
        );
        let info = match e.drag {
            _ if w < 870. && e.selected.is_some() => "点空白放下   ·   Esc 取消",
            _ if w < 870. => "拖动作品或方向名调整位置",
            _ if s.overview.zoom < 0.36 => "点缩略位置放大，再整理作品   ·   F 还原视角",
            Some(d) if matches!(d.source, Edit::Label(_)) => "拖动整个方向   ·   Esc 取消",
            Some(_) => "松开自由放置   ·   拖到方向名继续延伸   ·   拖到另一件作品上交换",
            None if e.selected.is_some() => {
                "点空白放下   ·   点方向名接到末尾   ·   B 从所选作品分叉   ·   Esc 取消"
            }
            _ => "拖动作品自由摆放   ·   拖到方向名接到末尾   ·   点方向名改名，拖动整体移动",
        };
        self.text(
            [31., h - 27.],
            w - 450.,
            14.,
            false,
            if e.error.is_some() { p.output } else { p.muted },
            e.problem().or(e.message).unwrap_or(info),
        );
    }

    pub(in super::super) fn direction_name(
        &mut self,
        s: &State,
        r: usize,
        [x, y]: [f32; 2],
        title: &str,
        ink: Color,
    ) {
        let p = self.colors;
        let editing = s.editor.editing();
        let mut color = ink;
        let row = &s.editor.rows()[r];
        if editing {
            let target = s.drop_target() == Some(Edit::Label(r));
            let rect = [x - 52., y - 36., 104., 72.];
            let hot = self.hit(rect, action(Edit::Label(r)));
            if target || hot {
                color = p.ink;
            }
            self.panel(
                rect,
                14.,
                opacity(ink, if hot || target { 0.24 } else { 0.085 }),
                if target { ink } else { CLEAR },
            );
            if let Some(at) = empty_spot(s.editor.rows(), r) {
                let [a, b] = at.map(|i| i as f32);
                let rect = [a - 108., b - 69., 216., 138.];
                let over = self.hit(rect, action(Edit::Empty(r))) || target;
                self.panel(
                    rect,
                    13.,
                    opacity(ink, if over { 0.18 } else { 0.055 }),
                    opacity(ink, if over { 1. } else { 0.35 }),
                );
                self.centered([a, b - 14.], 180., 25., ink, "＋");
                self.centered(
                    [a, b + 14.],
                    196.,
                    14.,
                    if over { ink } else { p.muted },
                    if s.editor.selected.is_some() {
                        "接到这个方向"
                    } else {
                        "拖作品到这里"
                    },
                );
            }
            if row.items.is_empty() {
                self.chip(
                    [x - 42., y + 44., 84., 29.],
                    "移除",
                    false,
                    action(Edit::Remove(r)),
                );
            } else {
                self.chip(
                    [x - 45., y + 44., 90., 29.],
                    "＋ 分叉",
                    false,
                    action(Edit::Fork(r)),
                );
            }
        }
        let n = title.graphemes(true).count();
        let lines = if n <= 6 {
            1
        } else if n <= 12 {
            2
        } else if n <= 18 {
            3
        } else {
            4
        };
        let mut it = title.graphemes(true);
        let size = if lines == 1 { 16. } else { 13. };
        for k in 0..lines {
            let part = it.by_ref().take(n.div_ceil(lines)).collect::<String>();
            let baseline = y + (k as f32 - (lines - 1) as f32 * 0.5) * 16.;
            self.centered([x, baseline], 96., size, color, &part);
        }
    }

    pub(in super::super) fn edit_tile(
        &mut self,
        s: &State,
        lib: &mut Library<'_>,
        j: &Jacket<'_>,
        i: usize,
        slot: usize,
        [x, y]: [f32; 2],
    ) {
        let e = &s.editor;
        let (r, c) = e.locations[i].unwrap();
        let p = self.colors;
        let cmd = Edit::Cell(r, c);
        let source = e.movable().is_some_and(|d| d.source == cmd);
        let dest = s.drop_target() == Some(cmd);
        let selected = e.selected == Some((r, c));
        let pinned = e.pinned(i);
        let hover = self.hit([x, y - 94., CARD, 194.], action(cmd));
        let active = source || dest || selected;
        let tone = if dest && pinned { p.output } else { p.accent };
        if active || hover {
            self.panel(
                [x - 5., y - 99., CARD + 10., HEIGHT + 10.],
                16.,
                opacity(tone, 0.13),
                if active { tone } else { p.muted },
            );
        }
        let rect = [x, y - 94., CARD, HEIGHT];
        let pic = lib.tile(j, rect);
        self.jacket_tile(j, &pic, slot, rect);
        if source {
            self.panel(rect, 11., opacity(p.ground, 0.62), CLEAR);
        }
        self.fitted(
            [x, y + 70.],
            CARD - 2.,
            19.,
            15.,
            if active { tone } else { p.ink },
            j.title,
        );
        let note = if dest && pinned {
            "位置已锁定"
        } else if dest && !source {
            "交换位置"
        } else if selected {
            "已选中"
        } else {
            j.role
        };
        self.text(
            [x, y + 93.],
            CARD - 107.,
            14.,
            false,
            if active { tone } else { p.muted },
            note,
        );
        let width = if pinned { 97. } else { 70. };
        let b = [x + CARD - width, y + 74., width, 28.];
        let hot = self.hit(b, action(Edit::Pin(r, c)));
        let (bg, fg) = if pinned {
            (p.accent, p.ground)
        } else if hot {
            (p.ink, p.ground)
        } else {
            (p.wash, p.muted)
        };
        self.panel(b, 14., bg, CLEAR);
        self.pin_icon([b[0] + 16., b[1] + 13.], fg);
        self.text(
            [b[0] + 29., b[1] + 19.],
            width - 31.,
            13.,
            true,
            fg,
            if pinned { "取消钉住" } else { "钉住" },
        );
    }

    pub(in super::super) fn edit_preview(
        &mut self,
        m: &Overview,
        lib: &mut Library<'_>,
        s: &State,
        center: f32,
        slot: usize,
    ) {
        let p = self.colors;
        let e = &s.editor;
        let picked = match e.movable().map(|d| d.source) {
            Some(Edit::Cell(r, c)) => Some((r, c)),
            _ => e.selected,
        };
        if let Some((r, c)) = picked {
            let i = e.rows()[r].items[c].work;
            let j = graph::jacket(m, i, 0);
            let rect = [-646., center - 112., 185., 143.];
            let pic = lib.tile(&j, rect);
            self.jacket_tile(&j, &pic, slot, rect);
            self.text(
                [-646., center - 127.],
                191.,
                14.,
                true,
                p.accent,
                if e.moving() {
                    "正在移动"
                } else {
                    "已选中"
                },
            );
            self.fitted([-646., center + 62.], 192., 21., 14., p.ink, j.title);
            self.chip(
                [-646., center + 85., 145., 37.],
                "取消选择  Esc",
                false,
                action(Edit::Cancel),
            );
        } else {
            let pinned = e
                .rows()
                .iter()
                .flat_map(|r| &r.items)
                .filter(|p| p.pinned)
                .count();
            self.text([-646., center - 99.], 180., 14., true, p.accent, "我的布局");
            self.fitted(
                [-646., center - 59.],
                185.,
                24.,
                15.,
                p.ink,
                &format!("{} 条分支", e.rows().len()),
            );
            self.text(
                [-646., center - 28.],
                196.,
                15.,
                false,
                p.muted,
                &format!("{} 组作品  ·  已钉住 {pinned} 组", m.panorama.count),
            );
            self.text(
                [-646., center + 24.],
                187.,
                15.,
                false,
                p.ink,
                "拖动作品，自由放置",
            );
            self.text(
                [-646., center + 52.],
                187.,
                15.,
                false,
                p.ink,
                "拖到方向名继续延伸",
            );
            self.text(
                [-646., center + 80.],
                187.,
                15.,
                false,
                p.muted,
                "选中作品后按 B 分叉",
            );
        }
        if let Some(d) = e.movable() {
            let [x, y] = s.pointer_world(d.point);
            match d.source {
                Edit::Cell(r, c) => {
                    if let Some(Edit::Place(at)) = s.drop_target() {
                        let dest = free_spot(e.rows(), at, d.source);
                        let edge = if dest.is_some() { p.accent } else { p.output };
                        let [a, b] = dest.unwrap_or(at).map(|n| n as f32);
                        self.panel(
                            [a - 112., b - 73., 224., 146.],
                            14.,
                            opacity(edge, 0.12),
                            edge,
                        );
                    }
                    let j = graph::jacket(m, e.rows()[r].items[c].work, 0);
                    let rect = [x - 71., y - 51., 142., 90.];
                    let pic = lib.tile(&j, rect);
                    self.panel([x - 75., y - 55., 150., 98.], 14., p.ground, p.accent);
                    self.jacket_tile(&j, &pic, slot + 1, rect);
                }
                Edit::Label(r) => {
                    let row = &e.rows()[r];
                    let (at, ok, hint) = match s.drop_target() {
                        Some(Edit::Place(at)) if fits_at(e.rows(), r, at) => (at, true, "整体移动"),
                        Some(Edit::Place(at)) => (at, false, "位置有重叠"),
                        Some(Edit::Label(t)) => {
                            let can_swap = e.locked(Edit::Label(t)).is_none()
                                && swap_groups(&mut e.rows().to_vec(), r, t);
                            (
                                e.rows()[t].at,
                                can_swap,
                                if can_swap {
                                    "交换方向"
                                } else {
                                    "不能交换"
                                },
                            )
                        }
                        _ => return,
                    };
                    let tone = if ok { p.accent } else { p.output };
                    let offset = [at[0] - row.at[0], at[1] - row.at[1]];
                    for item in &row.items {
                        let [a, b] = plus(item.at, offset).map(|n| n as f32);
                        self.panel(
                            [a - 108., b - 69., 216., 138.],
                            14.,
                            opacity(tone, 0.15),
                            tone,
                        );
                    }
                    self.panel([x - 85., y - 31., 170., 62.], 19., p.paper, tone);
                    self.centered([x, y - 10.], 150., 15., p.ink, &row.title);
                    self.centered([x, y + 13.], 150., 13., tone, hint);
                }
                _ => {}
            }
        }
    }
    pub(in super::super) fn name_dialog(&mut self, s: &State, [w, h]: [f32; 2]) {
        let Some(input) = s.editor.input.as_ref() else {
            return;
        };
        let p = self.colors;
        let x = w * 0.5 - 257.;
        let y = h * 0.5 - 115.;
        let rect = [0., 0., w, h];
        self.hit(rect, action(Edit::Cancel));
        self.panel(rect, 0., opacity(rgb(0x090810), 0.55), CLEAR);
        let area = [x, y, 514., 230.];
        self.hit(area, Action::Idle);
        self.panel(area, 23., p.paper, p.border);
        let heading = if input.row.is_some() {
            "方向名称"
        } else if input.fork.is_some() {
            "从选中的作品分叉"
        } else if input.parent.is_some() {
            if s.editor.selected.is_some() {
                "把所选作品带到分支"
            } else {
                "新建分支"
            }
        } else if s.editor.selected.is_some() {
            "把所选作品移到新方向"
        } else {
            "新方向"
        };
        self.text([x + 29., y + 49.], 402., 22., true, p.ink, heading);
        let field = [x + 28., y + 74., 458., 56.];
        self.panel(field, 12., p.ground, p.accent);
        let composing = !input.preedit.is_empty();
        let label = if input.replace && composing {
            input.preedit.clone()
        } else {
            format!("{}{}", input.value, input.preedit)
        };
        let width = self.measure_title(&label, 16.);
        if label.is_empty() {
            self.text(
                [x + 44., y + 109.],
                406.,
                16.,
                false,
                p.muted,
                "输入名称，最多 24 个字",
            );
        } else {
            if input.replace && !composing {
                self.panel(
                    [x + 42., y + 87., width.min(418.) + 6., 30.],
                    5.,
                    opacity(p.accent, 0.25),
                    CLEAR,
                );
            }
            self.text([x + 45., y + 108.], 423., 16., true, p.ink, &label);
            if !input.replace || composing {
                let cx = x + 47. + width.min(420.);
                self.line([cx, y + 92.], [cx, y + 112.], 1.4, p.accent);
            }
        }
        let count = input.value.graphemes(true).count();
        self.text(
            [x + 31., y + 188.],
            229.,
            14.,
            false,
            p.muted,
            s.editor
                .problem()
                .or(s.editor.message)
                .unwrap_or(&format!("{count} / 24")),
        );
        self.chip(
            [x + 276., y + 162., 92., 40.],
            "取消",
            false,
            action(Edit::Cancel),
        );
        self.chip(
            [x + 380., y + 162., 105., 40.],
            "确定",
            true,
            action(Edit::Commit),
        );
    }
}

//! The front of the wall has a deliberately small vocabulary: local media,
//! and the number, title and duration of a track. No report or link labels.
use super::{
    Action, CLEAR, Canvas, Colors, EventLoopProxy, FontSet, Frame, Gallery, Key, NamedKey, Op,
    Overview, Request, UserEvent, Viewer, op, rgb,
};
use crate::canvas::scene::{Icon, mix, timeline::Trace};
use crate::{
    canvas::viewer::{Control, Display},
    lineage::{Media, MediaKind, Track},
};
type Proxy = EventLoopProxy<UserEvent>;

const HEADER: f32 = 44.;
const MARGIN: f32 = 26.;
const BOTTOM: f32 = 43.;

#[derive(Clone, Default)]
pub(super) struct Wall {
    current: Option<String>,
    reveal: bool,
    expanded: bool,
    muted: bool,
    timeline: [f32; 2],
    offset: f32,
    scope: usize,
}

#[derive(Clone, Copy)]
enum Item<'a> {
    File(&'a Media),
    Track(&'a Track),
}
impl<'a> Item<'a> {
    fn id(self) -> &'a str {
        match self {
            Self::File(m) => &m.file_id,
            Self::Track(t) => &t.fragment,
        }
    }
    fn title(self) -> &'a str {
        match self {
            Self::File(m) => &m.title,
            Self::Track(t) => &t.title,
        }
    }
    fn canvas(self) -> Request {
        match self {
            Self::File(m) => m.canvas(),
            Self::Track(t) => t.canvas(),
        }
    }
    fn kind(self) -> Option<MediaKind> {
        match self {
            Self::File(m) => Some(m.kind),
            Self::Track(_) => None,
        }
    }
    fn matches(self, scope: usize, q: &str) -> bool {
        let group = match self.kind() {
            Some(MediaKind::Image) => 1,
            Some(MediaKind::Audio) => 2,
            Some(MediaKind::Video) => 3,
            None => 4,
        };
        if scope != 0 && group != scope {
            return false;
        }
        q.is_empty()
            || self.title().to_lowercase().contains(q)
            || match self {
                Self::Track(t) => format!("d{}·{:02}", t.disc, t.number).contains(q),
                Self::File(m) => m
                    .path
                    .rsplit('/')
                    .next()
                    .is_some_and(|s| s.to_lowercase().contains(q)),
            }
    }
}

fn item(map: &Overview, i: usize) -> Option<Item<'_>> {
    if let Some(m) = map.media.get(i) {
        Some(Item::File(m))
    } else {
        map.tracks.get(i - map.media.len()).map(Item::Track)
    }
}
fn indices(map: &Overview) -> std::ops::Range<usize> {
    0..map.media.len() + map.tracks.len()
}

impl Gallery {
    pub(super) fn wall_target(&self, m: &Overview) -> Option<Request> {
        Some(item(m, self.selected(m)?)?.canvas())
    }
    pub(super) fn select_file(&mut self, m: &Overview, file_id: &str) {
        if self.wall.current.as_deref() != Some(file_id)
            && let Some(media) = m.media.iter().find(|a| a.file_id == file_id)
        {
            self.wall.current = Some(file_id.to_owned());
            self.wall.reveal = true;
            if !Item::File(media).matches(self.scope, "") {
                self.scope = 0;
            }
        }
    }
    fn selected(&self, map: &Overview) -> Option<usize> {
        if let Some(key) = &self.wall.current {
            return indices(map).find(|&i| item(map, i).is_some_and(|it| it.id() == key));
        }
        indices(map).next()
    }
    fn front_list(&self, map: &Overview) -> Vec<usize> {
        let query = self.filter.as_deref().unwrap_or("").trim().to_lowercase();
        let scope = if self.filter.is_some() { 0 } else { self.scope };
        indices(map)
            .filter(|&i| item(map, i).unwrap().matches(scope, &query))
            .collect()
    }
    pub(super) fn close_expanded(&mut self) {
        self.wall.expanded = false;
    }
    pub(super) fn toggle_wall(&mut self, viewer: &mut Viewer) {
        viewer.close_image();
        self.tab = 0;
        self.filter = None;
        self.related = None;
        self.close_expanded();
        if self.behind {
            self.wall.offset = self.offset;
            self.wall.scope = self.scope;
            self.offset = 0.;
            self.scope = 0;
        } else {
            self.offset = self.wall.offset;
            self.scope = self.wall.scope;
            // Only seed an unvisited wall. Keep a manual image or track
            // selection intact, even while a different work is playing.
            if self.wall.current.is_none()
                && let Some(playing) = viewer.playback.media()
                && let Some(map) = viewer.page.as_ref().and_then(|p| p.overview.as_ref())
                && map.media.iter().any(|m| m.same_recording(&playing))
            {
                self.wall.current = Some(playing.file_id);
                self.wall.reveal = true;
            }
        }
    }
    pub(in crate::canvas) fn shows_playback(&self, viewer: &Viewer) -> bool {
        self.studio.away
            && !self.behind
            && viewer
                .page
                .as_ref()
                .and_then(|p| p.overview.as_deref())
                .and_then(|map| map.media.get(self.selected(map)?))
                .is_some_and(|media| {
                    media.kind != MediaKind::Image && viewer.display_for(media).is_some()
                })
    }
    pub(in crate::canvas) fn show_playback(&mut self, viewer: &mut Viewer, id: &str) {
        if !self.studio.away || self.behind {
            self.studio.away = true;
            self.behind = false;
            self.toggle_wall(viewer);
        }
        self.filter = None;
        self.tab = 0;
        self.scope = 0;
        self.wall.reveal = true;
        self.wall.current = Some(id.to_owned());
    }
    pub(super) fn wall_action(
        &mut self,
        cmd: Op,
        map: &Overview,
        viewer: &mut Viewer,
        proxy: &Proxy,
        cursor: f32,
    ) {
        let chosen = self.selected(map);
        let selected_av = chosen
            .and_then(|i| map.media.get(i))
            .filter(|m| m.kind != MediaKind::Image)
            .and_then(|m| viewer.display_for(m));
        match cmd {
            Op::Choose(_) | Op::Preview(_) | Op::Play(_) | Op::Toggle if !self.behind => {
                let idx = if let Op::Choose(i) | Op::Preview(i) | Op::Play(i) = cmd {
                    Some(i)
                } else {
                    chosen
                };
                let Some(i) = idx else { return };
                let Some(it) = item(map, i) else { return };
                let same = chosen == Some(i);
                if !same {
                    viewer.close_image();
                }
                self.wall.current = Some(it.id().to_owned());
                self.wall.reveal = matches!(cmd, Op::Preview(_));
                let Item::File(m) = it else { return };
                if matches!(cmd, Op::Choose(_)) && m.kind != MediaKind::Image {
                    return;
                }
                let loaded = viewer.display_for(m).is_some_and(|d| d.error.is_none());
                if !loaded {
                    viewer.start(m, proxy, self.wall.muted);
                } else if m.kind == MediaKind::Image {
                    self.wall.expanded = !self.wall.expanded;
                    self.filter = None;
                } else if matches!(cmd, Op::Toggle | Op::Play(_)) {
                    // Opening a preview or selecting a row never toggles
                    // playback. Only a transport command does that.
                    viewer.control(Control::Toggle);
                }
            }
            Op::Expand => self.wall.expanded = !self.wall.expanded,
            Op::Mute => {
                self.wall.muted = !self.wall.muted;
                if selected_av.is_some() {
                    viewer.control(Control::Mute);
                }
            }
            Op::Seek if selected_av.is_some() => {
                let [x, w] = self.wall.timeline;
                if w > 0. {
                    viewer.control(Control::Seek(((cursor / self.unit - x) / w) as f64));
                }
            }
            Op::Skip(s) => {
                if let Some(d) = selected_av
                    && d.state.duration > 0.
                {
                    viewer.control(Control::Seek(
                        (d.state.position + s as f64) / d.state.duration,
                    ));
                }
            }
            _ => {}
        }
    }
    pub(super) fn wall_enter(&self, map: &Overview) -> Option<Action> {
        Some(
            self.front_list(map)
                .first()
                .map_or(Action::Idle, |&i| op(Op::Play(i))),
        )
    }
    pub(super) fn wall_key(&mut self, map: &Overview, key: &Key, ctrl: bool) -> Option<Action> {
        match key {
            Key::Named(NamedKey::Escape) if self.wall.expanded => return Some(op(Op::Expand)),
            Key::Named(NamedKey::Escape) if self.tab == 3 => return Some(op(Op::NextProject)),
            Key::Named(NamedKey::Escape) => return Some(op(Op::Board)),
            Key::Named(NamedKey::Backspace) => return None,
            Key::Named(NamedKey::Space | NamedKey::Enter) => return Some(op(Op::Toggle)),
            Key::Named(NamedKey::ArrowRight) => return Some(op(Op::Skip(5))),
            Key::Named(NamedKey::ArrowLeft) => return Some(op(Op::Skip(-5))),
            Key::Named(NamedKey::Home) => self.scroll_to(0.),
            Key::Named(NamedKey::End) => self.scroll_to(self.max),
            Key::Named(NamedKey::PageDown) => self.scroll_to(self.offset + self.page),
            Key::Named(NamedKey::PageUp) => self.scroll_to(self.offset - self.page),
            Key::Named(NamedKey::ArrowDown) => self.scroll_to(self.offset + 75.),
            Key::Named(NamedKey::ArrowUp) => self.scroll_to(self.offset - 75.),
            Key::Character(k) => match k.to_ascii_lowercase().as_str() {
                "r" | "q" | "t" => return None,
                "/" => return Some(op(Op::Find)),
                "f" if ctrl => return Some(op(Op::Find)),
                "f" if self.selected(map).is_some() => return Some(op(Op::Expand)),
                "m" => return Some(op(Op::Mute)),
                "p" => return Some(op(Op::Board)),
                "g" => {
                    let current = self.selected(map).and_then(|i| map.media.get(i));
                    if let Some(media) = current
                        && let Some(i) = map.works.iter().position(|w| {
                            w.carriers
                                .iter()
                                .any(|c| c.file_id == media.file_id && c.path == media.path)
                        })
                    {
                        return Some(op(Op::Node(i)));
                    }
                }
                "b" => return Some(op(Op::Behind)),
                "c" => {
                    return Some(
                        self.selected(map)
                            .and_then(|i| item(map, i))
                            .map_or(Action::Idle, |it| Action::Open(it.canvas())),
                    );
                }
                "l" => return Some(Action::Open(Request::Work(map.project.clone()))),
                "1" | "2" | "3" => return Some(op(Op::Tab((k.as_bytes()[0] - b'1') as usize))),
                _ => {}
            },
            _ => {}
        }
        Some(Action::Idle)
    }
}

fn clock(value: f64) -> String {
    let s = value.max(0.) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

impl Frame<'_> {
    fn wall_header(&mut self, map: &Overview, g: &Gallery, w: f32, _back: bool) {
        let p = self.colors;
        self.panel([0., 0., w, HEADER], 0., p.ground, CLEAR);
        self.text(
            [MARGIN, 31.],
            w - 315.,
            16.,
            true,
            p.ink,
            &format!("作品墙    /    {} 份媒体", map.media.len()),
        );
        if g.filter.is_some() {
            self.chip([w - 152., 5., 126., 36.], "结束查找", false, op(Op::Find));
        } else {
            self.chip(
                [w - 152., 5., 126., 36.],
                "切换项目",
                g.tab == 3,
                op(Op::NextProject),
            );
        }
    }

    // A record dial, not a fetched album cover or a waveform measurement.
    fn record(&mut self, bounds: [f32; 4], index: &str) {
        let [x, y, w, h] = bounds;
        let r = w.min(h) * 0.405;
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let disc = |radius: f32| [cx - radius, cy - radius, radius * 2., radius * 2.];
        let dark = rgb(0x19171b);
        self.panel(disc(r), r, dark, rgb(0x685f61));
        for i in 0..34 {
            let t = i as f32 / 33.;
            let a = r * (0.40 + 0.58 * t);
            self.panel(
                disc(a),
                a,
                CLEAR,
                if i % 7 == 0 {
                    rgb(0x574f4e)
                } else {
                    rgb(0x302b30)
                },
            );
        }
        // Broken, concentric bands catch the light on the grooves.
        for i in 0..28 {
            let a = r * (0.414 + i as f32 * 0.0205);
            let start = i as f32 * 0.096;
            let end = 0.68 + start * 0.18;
            let pt = |v: f32| [cx + a * v.cos(), cy + a * v.sin()];
            for turn in [0., std::f32::consts::PI] {
                let angle = start * 0.36 + turn - 1.6;
                let tint = if turn == 0. {
                    rgb(0x94766d)
                } else {
                    rgb(0x74574e)
                };
                for step in 0..16 {
                    let b = angle + end * (step as f32 / 16.);
                    self.line(pt(b), pt(b + end / 16.), 1., tint);
                }
            }
        }
        self.panel(disc(r * 0.36), r * 0.36, rgb(0xf1aa81), CLEAR);
        let a = r * 0.135;
        self.panel(
            [cx - a, cy - a * 1.91, a * 2., a * 2.],
            a,
            rgb(0xffceab),
            CLEAR,
        );
        for i in 0..7 {
            let dy = r * (i as f32 * 0.024 - 0.025);
            let len = r * (0.31 - i as f32 * 0.009);
            self.line([cx - len, cy + dy], [cx + len, cy + dy], 1.3, rgb(0x653420));
        }
        self.panel(disc(0.036 * r), r * 0.036, dark, rgb(0xfff0de));
        let size = (r * 0.074).clamp(9., 18.);
        if r > 75. {
            self.text(
                [cx - size * index.len() as f32 * 0.27, cy + r * 0.25],
                r * 0.56,
                size,
                true,
                dark,
                index,
            );
        }
    }
}

impl Frame<'_> {
    fn wall_contents(
        &mut self,
        bounds: [f32; 4],
        it: Option<Item<'_>>,
        display: Option<&Display>,
        poster: Option<&crate::canvas::viewer::Poster>,
        g: &mut Gallery,
        trace: Option<&Trace<'_>>,
    ) {
        let [x, y, w, h] = bounds;
        let p = self.colors;
        // Leave the artwork on the canvas. Only the scrollable list is a panel.
        let Some(it) = it else {
            self.record([x + 20., y + 6., w - 40., h - 146.], "");
            self.text(
                [x + 24., y + h - 106.],
                w - 48.,
                19.,
                true,
                p.ink,
                "暂无可预览的本地媒体",
            );
            self.text(
                [x + 24., y + h - 76.],
                w - 48.,
                14.,
                false,
                p.muted,
                "文稿与引用记录可在创作画布查看。",
            );
            self.button(
                [x + 22., y + h - 56., 138., 36.],
                "项目全景",
                Action::Switch(crate::canvas::View::Project),
                true,
            );
            return;
        };
        let video = it.kind() == Some(MediaKind::Video);
        let image = it.kind() == Some(MediaKind::Image);
        let track = it.kind().is_none();
        let av = !track && !image;
        let footer = if trace.is_some() {
            218.
        } else if av {
            164.
        } else {
            130.
        };
        if let Some(active) = trace {
            self.cue_row(active, [x + 21., y + h - 116., w - 42., 42.]);
        }
        let mut stage = [x, y + 12., w, h - footer - 12.];
        let base = y + h - footer;
        let status = display.and_then(|d| d.error.as_deref());
        let state = display.map(|d| d.state).unwrap_or_default();
        let playing = state.playing;

        if let Some(frame) = display
            .and_then(|d| d.frame.as_ref())
            .or_else(|| poster.map(|p| &p.pixels))
        {
            if image {
                let ratio = frame.width().max(1) as f32 / frame.height().max(1) as f32;
                let ih = stage[3].min(w / ratio);
                let iw = ih * ratio;
                let spare = (stage[3] - ih).max(0.);
                stage = [x + (w - iw) * 0.5, stage[1] + spare * 0.5, iw, ih];
                let hot = self.control(stage, op(Op::Toggle));
                if g.wall.expanded {
                    self.ink.picture(0, self.rect(stage), frame);
                } else {
                    self.ink
                        .round_picture(0, self.rect(stage), frame, 14. * self.scale);
                    if iw > 78. && ih > 78. {
                        self.media_mark(
                            [stage[0] + iw - 28., stage[1] + ih - 28.],
                            Icon::Expand,
                            hot,
                        );
                    }
                }
            } else {
                self.ink.picture(0, self.rect(stage), frame);
            }
        } else if !image {
            if video {
                let cx = x + w / 2.;
                let cy = stage[1] + stage[3] / 2.;
                let color = p.accent;
                self.panel([cx - 39., cy - 39., 78., 78.], 39., p.wash, color);
                for (a, b) in [
                    ([-9., -14.], [14., 0.]),
                    ([14., 0.], [-9., 14.]),
                    ([-9., 14.], [-9., -14.]),
                ] {
                    self.line([cx + a[0], cy + a[1]], [cx + b[0], cy + b[1]], 2.5, color);
                }
            } else {
                self.record(
                    stage,
                    &match it {
                        Item::Track(t) => format!("{:02}", t.number),
                        _ => String::new(),
                    },
                );
            }
        }
        if (image && display.is_none_or(|d| d.frame.is_none())) || (av && display.is_some()) {
            self.hit(stage, op(Op::Toggle));
        } else if av {
            let [cx, cy] = [x + w * 0.5, stage[1] + stage[3] * 0.5];
            let bounds = [cx - 24., cy - 24., 48., 48.];
            let hot = self.control(bounds, op(Op::Toggle));
            self.panel(bounds, 24., mix(p.paper, p.accent, hot), CLEAR);
            self.glyph(cx + 1., cy, Icon::Play, mix(p.ink, p.active, hot));
        }
        let space = w - 42.;
        let subtitle = match it {
            Item::File(m) => {
                let fmt = m.path.rsplit('.').next().unwrap_or("").to_ascii_uppercase();
                let kind = match m.kind {
                    MediaKind::Image => "图片",
                    MediaKind::Audio => "音频",
                    MediaKind::Video => "视频",
                };
                if display.is_some() && !state.ready && !image {
                    format!("{kind}    /    正在加载…")
                } else if video
                    && state.ready
                    && state.position > 0.8
                    && display.is_some_and(|d| d.frame.is_none())
                {
                    format!("{fmt}    /    仅有声音")
                } else if image && display.is_some_and(|d| d.frame.is_none()) {
                    "正在读取图片…".to_owned()
                } else {
                    if let Some(poster) = poster {
                        let source = if poster.waveform {
                            "前段波形"
                        } else if video {
                            "视频关键帧"
                        } else {
                            "内嵌封面"
                        };
                        format!("{fmt}    /    {source}")
                    } else {
                        format!("{kind}    /    {fmt}")
                    }
                }
            }
            Item::Track(t) => format!(
                "第 {} 碟    /    {:02}    ·    {}    ·    仅有曲序",
                t.disc, t.number, t.duration
            ),
        };
        self.text(
            [x + 22., base + 27.],
            space,
            14.,
            true,
            if status.is_some() { p.output } else { p.accent },
            status.unwrap_or(&subtitle),
        );
        self.text(
            [x + 22., base + 58.],
            space,
            if w < 420. { 19. } else { 23. },
            true,
            p.ink,
            it.title(),
        );
        let row = y + h - 56.;
        if av {
            let progress = if state.duration > 0. {
                (state.position / state.duration).clamp(0., 1.)
            } else {
                0.
            };
            let len = w - 44.;
            let line = base + 84.;
            g.wall.timeline = [x + 22., len];
            let mark = x + 22. + len * progress as f32;
            self.line([x + 22., line], [x + w - 22., line], 3., p.border);
            self.line([x + 22., line], [mark, line], 3., p.accent);
            if state.ready && state.duration > 0. {
                if let Some(active) = trace {
                    self.cue_marks(active, x + 22., x + w - 22., line, state.duration);
                }
                let hover = self.hit([x + 17., line - 13., len + 10., 26.], op(Op::Seek));
                let r = if hover { 7. } else { 5. };
                self.panel([mark - r, line - r, 2. * r, 2. * r], r, p.accent, CLEAR);
            }
            let label = if status.is_some() {
                "重试"
            } else if state.ended {
                "重播"
            } else if playing {
                "暂停"
            } else if state.ready {
                "继续"
            } else if video {
                "播放"
            } else {
                "试听"
            };
            self.button([x + 20., row, 68., 36.], label, op(Op::Toggle), true);
            if w >= 455. {
                self.button(
                    [x + 97., row, 84., 36.],
                    if g.wall.muted {
                        "取消静音"
                    } else {
                        "静音"
                    },
                    op(Op::Mute),
                    g.wall.muted,
                );
            }
            let info = if state.duration > 0. {
                format!("{}   /   {}", clock(state.position), clock(state.duration))
            } else {
                "".into()
            };
            let start = if w >= 455. { 193. } else { 97. };
            let end = if video && w >= 510. { 192. } else { 116. };
            self.text(
                [x + start, row + 23.],
                w - start - end,
                14.,
                false,
                p.muted,
                &info,
            );
            if video && w >= 510. {
                self.button(
                    [x + w - 184., row, 71., 36.],
                    if g.wall.expanded { "还原" } else { "放大" },
                    op(Op::Expand),
                    false,
                );
            }
        } else if image {
            self.button(
                [x + 20., row, 102., 36.],
                if status.is_some() {
                    "重试"
                } else if g.wall.expanded {
                    "还原   F"
                } else {
                    "放大   F"
                },
                op(Op::Toggle),
                false,
            );
        } else {
            self.text(
                [x + 22., row + 23.],
                w - 139.,
                14.,
                false,
                p.muted,
                "曲目记录未关联音源",
            );
        }
        self.button(
            [x + w - 104., row, 84., 36.],
            "局部画布",
            if track {
                Action::Open(it.canvas())
            } else {
                Action::Switch(crate::canvas::View::Local)
            },
            false,
        );
    }

    fn media_row(
        &mut self,
        viewer: &mut Viewer,
        proxy: &Proxy,
        bounds: [f32; 4],
        i: usize,
        it: Item<'_>,
        active: bool,
    ) {
        let p = self.colors;
        let [x, y, w, h] = bounds;
        let hover = self.hit(bounds, op(Op::Choose(i)));
        if hover || active {
            self.panel(bounds, 9., p.wash, if active { p.accent } else { CLEAR });
        }
        let color = if active { p.accent } else { p.ink };
        match it {
            Item::Track(t) => {
                self.text(
                    [x + 14., y + h / 2. + 5.],
                    38.,
                    14.,
                    true,
                    p.accent,
                    &format!("{:02}", t.number),
                );
                self.text(
                    [x + 53., y + h / 2. + 5.],
                    w - 119.,
                    15.,
                    active,
                    color,
                    &t.title,
                );
                self.text(
                    [x + w - 54., y + h / 2. + 5.],
                    50.,
                    14.,
                    false,
                    p.muted,
                    &t.duration,
                );
            }
            Item::File(m) => {
                let cy = y + h / 2.;
                let square = [x + 10., cy - 22., 52., 44.];
                self.panel(square, 6., p.ground, CLEAR);
                let thumb = viewer.poster(m, proxy, false);
                if let Some(thumb) = &thumb {
                    self.ink.round_picture(
                        i + 1,
                        self.rect(square),
                        &thumb.pixels,
                        6. * self.scale,
                    );
                }
                let label = match m.kind {
                    MediaKind::Image => "图片",
                    MediaKind::Video if thumb.is_some() => "视频",
                    MediaKind::Audio if thumb.is_some() => "音频",
                    MediaKind::Audio => {
                        for (i, h) in [9., 19., 13., 25., 11., 17., 8.].into_iter().enumerate() {
                            self.panel(
                                [x + 23. + i as f32 * 4., cy - h * 0.5, 2., h],
                                1.,
                                p.accent,
                                CLEAR,
                            );
                        }
                        "音频"
                    }
                    MediaKind::Video => {
                        for (a, b) in [
                            ([30., -9.], [45., 0.]),
                            ([45., 0.], [30., 9.]),
                            ([30., 9.], [30., -9.]),
                        ] {
                            self.line([x + a[0], cy + a[1]], [x + b[0], cy + b[1]], 2., p.output);
                        }
                        "视频"
                    }
                };
                let playable = m.kind != MediaKind::Image;
                let space = w - if playable { 130. } else { 88. };
                self.text([x + 76., cy - 3.], space, 15., true, color, &m.title);
                let fmt = m.path.rsplit('.').next().unwrap_or("").to_ascii_uppercase();
                self.text(
                    [x + 76., cy + 18.],
                    space,
                    13.,
                    false,
                    p.muted,
                    &format!("{label}   ·   {fmt}"),
                );
                if playable {
                    let cx = x + w - 27.;
                    let button = [cx - 18., cy - 18., 36., 36.];
                    let hot = self.control(button, op(Op::Play(i)));
                    let playing = viewer.display_for(m).is_some_and(|d| d.state.playing);
                    let fg = mix(if playing { p.accent } else { p.ink }, p.active, hot);
                    self.panel(button, 18., mix(p.ground, p.accent, hot), CLEAR);
                    if playing {
                        for u in [cx - 3., cx + 3.] {
                            self.line([u, cy - 6.], [u, cy + 6.], 2.5, fg);
                        }
                    } else {
                        self.glyph(cx + 1., cy, Icon::Play, fg);
                    }
                }
            }
        }
    }
}

enum Entry {
    Heading(String),
    Piece(usize),
    Project(usize),
}

impl Canvas {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_wall(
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
        let viewer = &mut self.viewer;
        let unit = sf.min(pw / 740.).min(ph / 540.);
        let (w, h) = (pw / unit, ph / unit);
        g.unit = unit;
        self.hits.clear();
        self.ink.begin();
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
        let p = colors;
        let top = HEADER + 20.;
        let height = h - top - BOTTOM - 12.;
        let list_w = (w * 0.35).clamp(286., 482.);
        let left = if g.wall.expanded {
            w - 2. * MARGIN
        } else {
            w - list_w - 2. * MARGIN - 20.
        };
        let chosen = g.selected(map);
        let current = chosen.and_then(|i| item(map, i));
        if let Some(it) = current {
            g.wall.current = Some(it.id().to_owned());
            if let Item::File(m) = it
                && m.kind == MediaKind::Image
                && viewer.display_for(m).is_none()
            {
                viewer.start(m, proxy, false);
            }
        }
        let display = match current {
            Some(Item::File(m)) => viewer.display_for(m),
            _ => None,
        };
        if let Some(d) = &display
            && d.state.ready
        {
            g.wall.muted = d.state.muted;
        }
        let tint = display
            .as_ref()
            .and_then(|d| d.frame.as_ref())
            .filter(|_| current.is_some_and(|it| it.kind() == Some(MediaKind::Image)))
            .map_or(colors.ground, |img| self.design.tint(img, dark));
        f.backdrop([w, h], tint, h);
        let poster = match current {
            Some(Item::File(m))
                if m.kind == MediaKind::Audio
                    || (m.kind == MediaKind::Video
                        && display
                            .as_ref()
                            .is_none_or(|d| !d.state.ready && d.frame.is_none())) =>
            {
                viewer.poster(m, proxy, true)
            }
            _ => None,
        };
        let trace = match current {
            Some(Item::File(m)) if m.kind != MediaKind::Image => Some(Trace::new(
                &map.timeline,
                m,
                display.as_ref().map(|d| d.state).unwrap_or_default(),
                viewer.playback.cue_in(&map.timeline),
                viewer.playback.evidence().as_deref(),
            )),
            _ => None,
        }
        .filter(Trace::visible);
        f.wall_contents(
            [MARGIN, top, left, height],
            current,
            display.as_ref(),
            poster.as_ref(),
            g,
            trace.as_ref(),
        );
        if !g.wall.expanded {
            let x = w - list_w - MARGIN;
            let projects = g.tab == 3;
            let tracks = map.media.is_empty() && !map.tracks.is_empty();
            let filter = !projects && g.filter.is_none() && !map.media.is_empty();
            let start = top + if filter { 105. } else { 66. };
            let bottom = top + height - 14.;
            let mut rows = vec![];
            let visible = g.front_list(map);
            let mut disc = None;
            if projects {
                for i in 0..map.projects.len() {
                    rows.push((Entry::Project(i), 56.));
                }
            } else {
                for &i in &visible {
                    match item(map, i).unwrap() {
                        Item::Track(t) => {
                            if disc != Some(t.disc) {
                                rows.push((Entry::Heading(format!("第 {} 碟", t.disc)), 42.));
                                disc = Some(t.disc);
                            }
                            rows.push((Entry::Piece(i), 49.));
                        }
                        Item::File(_) => rows.push((Entry::Piece(i), 76.)),
                    }
                }
            }
            let content = rows.iter().map(|(_, a)| a).sum::<f32>();
            g.page = bottom - start;
            g.max = (content - g.page).max(0.);
            // Reveal a newly selected work once. Revisiting the same work
            // must not pull the user away from the rows they are browsing.
            if !projects && g.filter.is_none() && std::mem::take(&mut g.wall.reveal) {
                let mut above = 0.;
                for (entry, rh) in &rows {
                    if matches!(entry, Entry::Piece(i) if Some(*i)==chosen) {
                        if above < g.offset || above + rh > g.offset + g.page {
                            g.offset = above - (g.page - rh) * 0.5;
                        }
                        break;
                    }
                    above += rh;
                }
            }
            g.scroll_to(g.offset);
            self.plot = [start * unit, bottom * unit];
            let hit_start = f.hits.len();
            let mut y = start - g.offset;
            f.panel([x, top, list_w, height], 14., p.paper, p.border);
            if rows.is_empty() {
                let note = if indices(map).is_empty() {
                    "当前项目没有图片、音频或视频"
                } else {
                    "没有匹配的作品"
                };
                f.text([x + 23., y + 43.], list_w - 38., 15., false, p.muted, note);
            }
            for (entry, rh) in rows {
                if y > bottom {
                    break;
                }
                if y + rh >= start {
                    let rect = [x + 12., y + 2., list_w - 27., rh - 4.];
                    match entry {
                        Entry::Project(i) => {
                            let name = &map.projects[i];
                            let action = if name == &map.project {
                                op(Op::NextProject)
                            } else {
                                Action::Open(Request::Overview(name.clone()))
                            };
                            f.button(rect, name, action, name == &map.project);
                        }
                        Entry::Heading(label) => {
                            f.text(
                                [x + 25., y + 28.],
                                list_w - 42.,
                                14.,
                                true,
                                p.accent,
                                &label,
                            );
                            f.line(
                                [x + 94., y + 23.],
                                [x + list_w - 26., y + 23.],
                                1.,
                                p.border,
                            );
                        }
                        Entry::Piece(i) => f.media_row(
                            viewer,
                            proxy,
                            rect,
                            i,
                            item(map, i).unwrap(),
                            Some(i) == chosen,
                        ),
                    }
                }
                y += rh;
            }
            for hit in &mut f.hits[hit_start..] {
                let a = hit.area[1].max(start * unit);
                hit.area[3] = ((hit.area[1] + hit.area[3]).min(bottom * unit) - a).max(0.);
                hit.area[1] = a;
            }
            // Clip both the raster previews and the row hit targets to the list.
            f.panel([x + 4., top - 61., list_w - 8., 60.], 0., p.ground, CLEAR);
            f.panel(
                [x + 4., top + height + 1., list_w - 8., 81.],
                0.,
                p.ground,
                CLEAR,
            );
            f.panel(
                [x + 7., top + 1., list_w - 14., start - top - 1.],
                6.,
                p.paper,
                CLEAR,
            );
            f.panel(
                [x + 7., bottom, list_w - 14., top + height - bottom - 1.],
                6.,
                p.paper,
                CLEAR,
            );
            f.panel([x + 7., start - 10., list_w - 14., 10.], 0., p.paper, CLEAR);
            if g.max > 0. {
                let size = (g.page * g.page / content).max(22.);
                f.panel(
                    [
                        x + list_w - 9.,
                        start + (g.page - size) * g.offset / g.max,
                        4.,
                        size,
                    ],
                    2.,
                    p.border,
                    CLEAR,
                );
            }
            if let Some(q) = &g.filter {
                f.panel(
                    [x + 14., top + 14., list_w - 28., 40.],
                    7.,
                    p.ground,
                    p.accent,
                );
                let text = if q.is_empty() {
                    "查找媒体或曲名…".into()
                } else {
                    format!("{q}  ▏")
                };
                f.text([x + 26., top + 40.], list_w - 50., 15., false, p.ink, &text);
            } else {
                let heading = if projects {
                    "切换项目"
                } else if tracks {
                    "曲序"
                } else {
                    "作品列表"
                };
                f.text(
                    [x + 23., top + 39.],
                    list_w - 100.,
                    19.,
                    true,
                    p.ink,
                    heading,
                );
                let count = if projects {
                    "返回".into()
                } else if tracks {
                    format!("{} 首", visible.len())
                } else {
                    format!("{} 项", visible.len())
                };
                if projects {
                    f.button(
                        [x + list_w - 88., top + 14., 68., 35.],
                        &count,
                        op(Op::NextProject),
                        false,
                    );
                } else {
                    f.text(
                        [x + list_w - 78., top + 38.],
                        70.,
                        14.,
                        false,
                        p.muted,
                        &count,
                    );
                }
                if filter {
                    let mut filters = vec![(0, "全部")];
                    for (i, tag, k) in [
                        (1, "图片", MediaKind::Image),
                        (2, "音频", MediaKind::Audio),
                        (3, "视频", MediaKind::Video),
                    ] {
                        if map.media.iter().any(|m| m.kind == k) {
                            filters.push((i, tag));
                        }
                    }
                    if !map.tracks.is_empty() {
                        filters.push((4, "曲序"));
                    }
                    let cell = ((list_w - 24.) / filters.len() as f32).min(68.);
                    for (n, (i, label)) in filters.iter().enumerate() {
                        f.tab_label(
                            [x + 6. + n as f32 * cell, top + 52., cell, 40.],
                            label,
                            *i == g.scope,
                            Some(op(Op::Scope(*i))),
                        );
                    }
                }
            }
        } else {
            self.plot = [0.; 2];
        }
        // Paint the fixed top bar last, after the list's scroll masks.
        f.wall_header(map, g, w, back);
        let note = if g.filter.is_some() {
            "回车打开首项    ·    Esc 结束查找"
        } else if map.media.is_empty() {
            "未收录媒体原件    ·    仅显示登记范围内的内容"
        } else if current.is_some_and(|i| i.kind().is_none()) {
            "曲序来自逐曲记录    ·    可在作品列表中独立选择本地媒体"
        } else if current.is_some_and(|i| i.kind() == Some(MediaKind::Image)) {
            "点图片放大或还原    ·    按 C 打开局部画布"
        } else {
            "单击选中   ·   回车播放选中作品   ·   空格暂停或继续   ·   G 创作树"
        };
        let playing = display.is_some()
            && current
                .is_some_and(|i| matches!(i.kind(), Some(MediaKind::Audio | MediaKind::Video)));
        if playing {
            f.chip(
                [w - 165., h - 46., 139., 34.],
                "停止  Shift+空格",
                false,
                Action::Transport(crate::canvas::Transport::Stop),
            );
        }
        f.text(
            [MARGIN, h - 22.],
            w - if playing { 205. } else { 52. },
            14.,
            false,
            p.muted,
            message.unwrap_or(note),
        );
    }
}

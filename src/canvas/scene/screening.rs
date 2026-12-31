//! One-file preview inside a local canvas. The camera and active fragment stay
//! in place. Redrawing posters never starts playback.
use super::timeline::Trace;
use super::{Action, CLEAR, Canvas, FontSet, Frame, Icon, Neighborhood, mix, opacity, palette};
use crate::{
    UserEvent,
    canvas::{
        Transport,
        playback::State,
        viewer::{Control, Display},
    },
    lineage::MediaKind,
};
use winit::{
    event_loop::EventLoopProxy,
    keyboard::{Key, NamedKey},
};

#[derive(Clone, PartialEq, Eq)]
pub(in crate::canvas) enum Screen {
    Open,
    Close,
    Toggle,
    Mute,
    Skip(i8),
    Seek,
}

impl Screen {
    pub(in crate::canvas) fn key(key: &Key) -> Option<Self> {
        match key {
            Key::Named(NamedKey::Escape | NamedKey::Backspace) => Some(Self::Close),
            Key::Named(NamedKey::Space | NamedKey::Enter) => Some(Self::Toggle),
            Key::Named(NamedKey::ArrowLeft) => Some(Self::Skip(-5)),
            Key::Named(NamedKey::ArrowRight) => Some(Self::Skip(5)),
            Key::Character(c) if c.eq_ignore_ascii_case("m") => Some(Self::Mute),
            _ => None,
        }
    }
}

pub(super) fn time(seconds: f64) -> String {
    let s = seconds as u64;
    if s < 3600 {
        format!("{:02}:{:02}", s / 60, s % 60)
    } else {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

impl Canvas {
    pub(in crate::canvas) fn screen_tree(&self, map: &Neighborhood) -> Action {
        if let Some(index) = self.clip
            && let Some(media) = map.cue().and_then(|q| q.targets.files.get(index))
            && let Some((project, _)) = media.path.split_once('/')
        {
            return Action::Open(super::Request::Explore(
                project.to_owned(),
                media.file_id.clone(),
            ));
        }
        super::explore(map)
    }

    pub(in crate::canvas) fn screen_action(
        &mut self,
        cmd: Screen,
        map: &Neighborhood,
        proxy: &EventLoopProxy<UserEvent>,
        cursor: f32,
    ) {
        self.hover = None;
        if matches!(cmd, Screen::Close | Screen::Open) {
            self.hits.clear();
            self.pressed = None;
            self.drag = None;
        }
        if cmd == Screen::Close {
            self.viewer.close_image();
            self.screening = false;
            self.clip = None;
            return;
        }
        if cmd == Screen::Open {
            let choice = self.choice_index(map);
            if let Some(cue) = map.cue()
                && let Some(media) = cue.targets.files.get(choice)
            {
                self.clip = Some(choice);
                self.viewer.start_clip(media, proxy, cue);
            } else if let Some(media) = &map.art.media {
                self.clip = None;
                self.viewer.start(media, proxy, false);
            } else {
                return;
            }
            self.screening = true;
            return;
        }
        if !self.screening || self.showing_image() {
            return;
        }
        let Some(view) = self.viewer.playback.snapshot() else {
            return;
        };
        if view.error.is_some() {
            return;
        }
        match cmd {
            Screen::Toggle => self.viewer.control(Control::Toggle),
            Screen::Mute => self.viewer.control(Control::Mute),
            Screen::Skip(by) if view.state.duration > 0. => self.viewer.control(Control::Seek(
                (view.state.position + f64::from(by)) / view.state.duration,
            )),
            Screen::Seek => {
                // Hit areas and the cursor share physical pixels, even at fractional DPI.
                if let Some(hit) = self
                    .hits
                    .iter()
                    .find(|h| h.action == Action::Screen(Screen::Seek))
                {
                    let [start, _, length, _] = hit.area;
                    self.viewer
                        .control(Control::Seek(f64::from((cursor - start) / length)));
                }
            }
            _ => {}
        }
    }

    pub(in crate::canvas) fn draw_screen(
        &mut self,
        map: &Neighborhood,
        fonts: &FontSet,
        [width, height, sf]: [f32; 3],
        dark: bool,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        let origin = map.cue().filter(|_| self.clip.is_some());
        let Some(media) = origin
            .and_then(|q| q.targets.files.get(self.clip?))
            .or(map.art.media.as_ref())
        else {
            return;
        };
        let view = self.viewer.display_for(media).unwrap_or_default();
        let image = media.kind == MediaKind::Image;
        let audio = media.kind == MediaKind::Audio;
        let mut pixels = view.frame;
        let mut source = "示意封面";
        if !image
            && pixels.is_none()
            && (audio || !view.state.ready)
            && let Some(poster) = self.viewer.poster(media, proxy, true)
        {
            source = if poster.waveform {
                "前段波形"
            } else {
                "内嵌封面"
            };
            pixels = Some(poster.pixels);
        }
        let fallback = audio && pixels.is_none();
        if fallback {
            pixels = Some(self.design.cover("录音", &map.identity.work_id, false));
        }
        let p = palette(dark);
        // A film's luminance changes every frame. Keep the surround stable.
        let tint = if media.kind == MediaKind::Video {
            p.ground
        } else {
            pixels
                .as_ref()
                .map_or(p.ground, |img| self.design.tint(img, dark))
        };
        self.plot = [0.; 2];
        self.hits.clear();
        self.ink.begin();
        let scale = sf.min(width / 560.).min(height / 410.);
        let [w, h] = [width / scale, height / scale];
        let mut f = Frame {
            ink: &mut self.ink,
            feedback: &mut self.feedback,
            hits: &mut self.hits,
            fonts,
            hover: self.hover,
            scale,
            offset: [0.; 2],
            colors: p,
        };
        f.backdrop([w, h], tint, h);
        let right = w - if image { 134. } else { 284. };
        f.text([28., 43.], right - 42., 17., true, p.ink, &media.title);
        if !image {
            f.chip(
                [w - 164., 20., 138., 36.],
                "停止  Shift+空格",
                false,
                Action::Transport(Transport::Stop),
            );
        }
        let ext = media
            .path
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        let label = match media.kind {
            MediaKind::Audio => "试听",
            MediaKind::Video => "视频",
            MediaKind::Image => "图片",
        };
        f.text(
            [right, 43.],
            108.,
            14.,
            false,
            p.muted,
            &format!("{label}  ·  {ext}"),
        );

        let origin = origin.or_else(|| self.viewer.playback.cue_in(&map.timeline));
        let trace = Trace::new(
            &map.timeline,
            media,
            view.state,
            origin,
            self.viewer.playback.evidence().as_deref(),
        );
        let stage = [
            30.,
            76.,
            w - 60.,
            h - if image {
                102.
            } else if trace.visible() {
                244.
            } else {
                182.
            },
        ];
        if let Some(error) = view.error {
            f.centered([w * 0.5, h * 0.5 - 21.], w - 90., 17., p.ink, &error);
            let retry = [w * 0.5 - 46., h * 0.5 + 10., 92., 38.];
            let hot = f.control(retry, Action::Screen(Screen::Open));
            f.panel(retry, 19., mix(p.ink, p.accent, hot), CLEAR);
            f.text(
                [retry[0] + 31., retry[1] + 24.],
                43.,
                15.,
                true,
                p.ground,
                "重试",
            );
            return;
        }
        if let Some(img) = pixels {
            let rect = if audio {
                let side = stage[2].min(stage[3]).min(560.) * 0.86;
                f.text(
                    [w * 0.5 - 25., stage[1] + stage[3] * 0.5 + side * 0.5 + 20.],
                    76.,
                    12.,
                    false,
                    p.muted,
                    source,
                );
                [
                    w * 0.5 - side * 0.5,
                    stage[1] + (stage[3] - side) * 0.5,
                    side,
                    side,
                ]
            } else {
                stage
            };
            f.ink.picture(0, f.rect(rect), &img);
            if fallback {
                f.imprint("录音", &media.title, "", rect, false);
            }
            f.hit(
                stage,
                Action::Screen(if image { Screen::Close } else { Screen::Toggle }),
            );
        } else {
            let msg = if view.state.ready && view.state.position > 0.8 {
                "仅有声音"
            } else {
                "正在读取…"
            };
            f.text([w * 0.5 - 40., h * 0.5], 115., 15., false, p.muted, msg);
        }
        if !image {
            let left = ((w - 1010.) * 0.5).max(35.);
            if trace.visible() {
                f.cue_row(&trace, [left, h - 139., w - 2. * left, 42.]);
            }
            f.transport(w, h, view.state, &trace);
        }
    }
}

impl Frame<'_> {
    fn transport(&mut self, w: f32, h: f32, state: State, trace: &Trace<'_>) {
        let p = self.colors;
        let y = h - 57.;
        let x = ((w - 1010.) * 0.5).max(35.);
        let right = w - x;
        let play = [x, y - 22., 44., 44.];
        let hot = self.control(play, Action::Screen(Screen::Toggle));
        self.panel(play, 22., mix(p.ink, p.accent, hot), CLEAR);
        if state.playing && !state.ended {
            for u in [x + 19., x + 25.] {
                self.line([u, y - 6.], [u, y + 6.], 2.5, p.ground);
            }
        } else {
            self.glyph(x + 22., y, Icon::Play, p.ground);
        }
        let mute = [right - 89., y - 19., 89., 38.];
        let hot = self.control(mute, Action::Screen(Screen::Mute));
        if hot > 0. || state.muted {
            self.panel(
                mute,
                19.,
                if state.muted {
                    p.wash
                } else {
                    opacity(p.wash, p.wash[3] * hot)
                },
                CLEAR,
            );
        }
        let (pad, label) = if state.muted {
            (15., "取消静音")
        } else {
            (28., "静音")
        };
        self.text(
            [mute[0] + pad, y + 5.],
            72.,
            15.,
            true,
            if state.muted { p.accent } else { p.ink },
            label,
        );
        self.text(
            [x + 62., y + 5.],
            75.,
            14.,
            false,
            p.muted,
            &time(state.position),
        );
        let (a, b) = (x + 144., right - 183.);
        self.line([a, y], [b, y], 4., opacity(p.muted, 0.2));
        if state.duration > 0. && state.ready {
            self.text(
                [b + 18., y + 5.],
                75.,
                14.,
                false,
                p.muted,
                &time(state.duration),
            );
            let mark = a + (b - a) * (state.position / state.duration).clamp(0., 1.) as f32;
            self.line([a, y], [mark, y], 4., p.ink);
            self.cue_marks(trace, a, b, y, state.duration);
            let hot = self.control([a, y - 17., b - a, 34.], Action::Screen(Screen::Seek));
            let r = 5. + 2. * hot;
            self.panel([mark - r, y - r, 2. * r, 2. * r], r, p.ink, CLEAR);
        }
    }
}

impl Canvas {
    // Reserve a strip below the scene so the player's hit targets never hide
    // an evidence link, zoom control or the last row of the creation tree.
    pub(in crate::canvas) fn draw_dock(&mut self, fonts: &FontSet, viewport: [f32; 3], dark: bool) {
        self.draw_reader_dock(fonts, viewport, dark, None, false);
    }

    pub(in crate::canvas) fn draw_reader_dock(
        &mut self,
        fonts: &FontSet,
        [width, height, dock]: [f32; 3],
        dark: bool,
        tree_label: Option<&str>,
        back: bool,
    ) {
        let player = &self.viewer.playback;
        let playing = player.media().zip(player.snapshot());
        let note = playing
            .as_ref()
            .filter(|(_, view)| view.state.ready && !view.state.playing && view.error.is_none())
            .and_then(|(_, view)| player.evidence_caption(view.state));
        let unit = dock / 56.;
        let w = width / unit;
        let p = palette(dark);
        let mut f = Frame {
            ink: &mut self.ink,
            feedback: &mut self.feedback,
            hits: &mut self.hits,
            fonts,
            hover: self.hover,
            scale: unit,
            offset: [0., height - dock],
            colors: p,
        };
        f.dock_contents(
            w,
            tree_label,
            back,
            playing
                .as_ref()
                .map(|(media, d)| (media.title.as_str(), d, note.as_deref())),
        );
    }
}

impl Frame<'_> {
    fn dock_contents(
        &mut self,
        w: f32,
        tree_label: Option<&str>,
        back: bool,
        player: Option<(&str, &Display, Option<&str>)>,
    ) {
        let p = self.colors;
        let bounds = [0., 0., w, 56.];
        self.panel(bounds, 0., p.ground, CLEAR);
        self.hit(bounds, Action::Idle);
        self.line([0., 0.], [w, 0.], 1., p.border);
        let mut x = ((w - 960.) / 2.).max(14.);
        let end = w - x;
        if back {
            self.round_icon([x + 17., 28.], Icon::Back, Some(Action::Back));
            x += 46.;
        }
        let compact = (tree_label.is_some() || back) && w < 680.;
        if let Some(label) = tree_label {
            let width = if compact { 95. } else { 152. };
            let area = [x, 10., width, 36.];
            if compact {
                self.chip(area, "创作树 G", false, Action::ReaderTree);
            } else {
                self.nav_item([x, 28., width], Icon::Graph, label, Action::ReaderTree);
            }
            x += width + if compact { 9. } else { 24. };
        }
        let Some((title, view, note)) = player else {
            return;
        };
        let state = view.state;
        let toggle = [x, 10., 36., 36.];
        let hot = self.control(
            toggle,
            Action::Transport(if view.error.is_some() {
                Transport::Show
            } else {
                Transport::Toggle
            }),
        );
        self.panel(toggle, 18., mix(p.ink, p.accent, hot), CLEAR);
        if state.playing {
            for u in [x + 15., x + 21.] {
                self.line([u, 22.], [u, 34.], 2.5, p.ground);
            }
        } else {
            self.glyph(x + 18., 28., Icon::Play, p.ground);
        }
        let show = Action::Transport(Transport::Show);
        let start = x + 52.;
        let show_width = if compact { 96. } else { 116. };
        let stop_width = if compact { 52. } else { 64. };
        let right = end - stop_width - show_width - 18.;
        let wide = w > 760. && right - start > 410.;
        let title_width = if wide {
            (right - start) * 0.49
        } else {
            right - start
        };
        let hot = self.control([start - 5., 4., title_width, 48.], show.clone());
        self.text(
            [start, 24.],
            title_width - 10.,
            15.,
            true,
            mix(p.ink, p.accent, hot),
            title,
        );
        let status = if view.error.is_some() {
            "播放失败"
        } else if !state.ready {
            "载入中"
        } else if state.ended {
            "已播完"
        } else if !state.playing {
            "已暂停"
        } else if state.muted {
            "已静音"
        } else {
            "正在播放"
        };
        let mut clock = format!("{}  /  {}", time(state.position), time(state.duration));
        let caption = if wide && let Some(note) = note {
            if right - start > 500. {
                clock.push_str(if state.ended {
                    "    ·    空格重播"
                } else {
                    "    ·    空格继续"
                });
            }
            format!("{status}   ·   {note}")
        } else if wide || !state.ready {
            format!("{status}    ·    空格 暂停或继续")
        } else if compact && title_width < 180. {
            format!("{status}  ·  {}", time(state.position))
        } else {
            format!("{status}    ·    {clock}")
        };
        self.text(
            [start, 44.],
            title_width - 10.,
            12.,
            false,
            p.muted,
            &caption,
        );
        if wide {
            let a = start + title_width;
            let b = right - 16.;
            if state.ready && state.duration > 0. {
                self.centered([(a + b) / 2., 20.], b - a, 13., p.muted, &clock);
                let mark = a + (b - a) * (state.position / state.duration).clamp(0., 1.) as f32;
                self.line([a, 36.], [b, 36.], 3., p.border);
                self.line([a, 36.], [mark, 36.], 3., p.accent);
            }
        }
        self.chip(
            [right + 8., 11., show_width, 34.],
            "回到播放   Y",
            false,
            show,
        );
        self.chip(
            [end - stop_width, 11., stop_width, 34.],
            "停止",
            false,
            Action::Transport(Transport::Stop),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_commands_are_local_to_the_overlay() {
        assert!(Screen::key(&Key::Named(NamedKey::Escape)) == Some(Screen::Close));
        assert!(Screen::key(&Key::Named(NamedKey::Space)) == Some(Screen::Toggle));
        assert!(Screen::key(&Key::Character("M".into())) == Some(Screen::Mute));
        assert!(Screen::key(&Key::Character("p".into())).is_none());
        assert_eq!(time(3851.2), "1:04:11");
    }

    #[test]
    fn reader_tree_survives_stop_without_covering_text_or_transport_hits() {
        let fonts = FontSet::load();
        let view = Display::default();
        let mut canvas = Canvas::default();
        for (w, scale, dark, back) in [
            (484., 0.71, true, false),
            (640., 1., false, false),
            (1440., 1.25, true, false),
            (484., 0.71, true, true),
            (640., 1., false, true),
            (1440., 1.25, true, true),
        ] {
            let mut previous = None;
            for playing in [true, false] {
                canvas.ink.begin();
                canvas.hits.clear();
                let mut f = Frame {
                    ink: &mut canvas.ink,
                    feedback: &mut canvas.feedback,
                    hits: &mut canvas.hits,
                    fonts: &fonts,
                    hover: None,
                    scale,
                    offset: [0., 480.],
                    colors: palette(dark),
                };
                f.dock_contents(
                    w,
                    Some("返回创作树  G"),
                    back,
                    playing.then_some(("录音", &view, Some("第 20 行    采用 · 第 20 镜 V04"))),
                );
                assert!(canvas.hit([w * 0.5 * scale, 479.]).is_none());
                let controls = &canvas.hits[1..];
                assert_eq!(
                    controls.len(),
                    usize::from(back) + if playing { 5 } else { 1 }
                );
                if back {
                    assert!(controls[0].action == Action::Back);
                }
                let tree = &controls[usize::from(back)];
                assert!(tree.action == Action::ReaderTree);
                if let Some(previous) = previous {
                    assert_eq!(tree.area, previous);
                }
                previous = Some(tree.area);
                let mut right = 0.;
                for control in controls {
                    let [x, y, width, height] = control.area;
                    assert!(x >= right && width > 0. && x + width <= w * scale);
                    assert!(y >= 480. && y + height <= 480. + 56. * scale);
                    let center = [x + width / 2., y + height / 2.];
                    assert!(canvas.hits[canvas.hit(center).unwrap()].action == control.action);
                    right = x + width;
                }
            }
        }
    }
}

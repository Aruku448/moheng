//! Picture-first inspection. The back stack owns the complete previous
//! camera and the one shared audio transport keeps playing under this view.
use super::*;
use crate::{
    EventLoopProxy, Key, NamedKey, UserEvent,
    canvas::viewer::Viewer,
    lineage::decisions::{Kind, Origin, Review, Source, Statement, Status},
};
use unicode_segmentation::UnicodeSegmentation;

mod quotation;

type Proxy = EventLoopProxy<UserEvent>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::canvas) enum ReviewCommand {
    Toggle,
    CloseSource,
    ReadSource,
    Tab(usize),
    Image(usize),
    Step(i8),
    Full,
    Page(i8),
    Infer,
}
use ReviewCommand as Cmd;

#[derive(Default, Clone)]
pub(in crate::canvas) struct ReviewState {
    selected: Option<String>,
    tab: usize,
    page: usize,
    last: usize,
    full: bool,
    hidden: bool,
    wheel: f32,
    source: Option<std::sync::Arc<crate::lineage::Page>>,
    source_offset: Option<usize>,
    retract: bool,
    source_last: usize,
}

fn op(cmd: Cmd) -> Action {
    Action::Review(cmd)
}
fn proof(source: &Source) -> Action {
    Action::Open(Request::Proof(source.proof.clone()))
}
fn citation(source: &Source) -> String {
    let name = source.file.rsplit('/').next().unwrap_or("");
    let name = name.trim_end_matches(".md");
    let chapter = source
        .section
        .as_deref()
        .and_then(|s| s.split_whitespace().next())
        .filter(|s| {
            s.len() <= 8
                && s.starts_with(|c: char| c.is_ascii_uppercase())
                && s.ends_with(|c: char| c.is_ascii_digit())
        });
    if let Some(code) = chapter {
        format!("{code} · 第 {} 行", source.line)
    } else {
        format!("第 {} 行 · {name}", source.line)
    }
}
fn edition(r: &Review) -> Option<Action> {
    Some(Action::Open(Request::Editions(
        r.subject.split_once('/')?.0.to_owned(),
        r.edition.clone()?,
    )))
}

impl ReviewState {
    pub(in crate::canvas) fn forget_source(&mut self) {
        self.source = None;
        self.retract = false;
        self.source_offset = None;
        self.source_last = 0;
    }
    pub(in crate::canvas) fn show_source(&mut self, page: std::sync::Arc<crate::lineage::Page>) {
        if self.source.is_none() {
            self.retract = self.hidden;
        }
        self.source = Some(page);
        self.source_offset = None;
        self.source_last = 0;
        self.full = false;
        self.hidden = false;
    }
    pub(in crate::canvas) fn source(&self) -> Option<&std::sync::Arc<crate::lineage::Page>> {
        self.visible().then_some(self.source.as_ref()?)
    }
    pub(in crate::canvas) fn full(&self) -> bool {
        self.full
    }
    pub(in crate::canvas) fn unzoom(&mut self) {
        self.full = false;
    }
    pub(in crate::canvas) fn visible(&self) -> bool {
        !self.hidden && !self.full
    }
    pub(in crate::canvas) fn index(&self, r: &Review) -> usize {
        r.images
            .iter()
            .position(|x| Some(&x.media.file_id) == self.selected.as_ref())
            .unwrap_or(0)
    }
    pub(in crate::canvas) fn reconcile(&mut self, r: &Review) {
        self.selected = r.images.get(self.index(r)).map(|p| p.media.file_id.clone());
        if self.selected.is_none() {
            self.full = false;
        }
    }
    pub(in crate::canvas) fn key(&self, r: &Review, k: &Key) -> Option<Action> {
        let cmd = match k {
            Key::Named(NamedKey::ArrowLeft) => Cmd::Step(-1),
            Key::Named(NamedKey::ArrowRight) => Cmd::Step(1),
            Key::Named(NamedKey::ArrowUp | NamedKey::PageUp) => Cmd::Page(-1),
            Key::Named(NamedKey::ArrowDown | NamedKey::PageDown) => Cmd::Page(1),
            Key::Character(s) => match s.to_ascii_lowercase().as_str() {
                "1" | "2" | "3" => Cmd::Tab((s.as_bytes()[0] - b'1') as usize),
                "f" => Cmd::Full,
                "m" => {
                    return r
                        .materials
                        .as_ref()
                        .map(|a| Action::Open(Request::Materials(Box::new(a.set.clone()))));
                }
                "r" | "q" | "t" => return None,
                _ => return Some(Action::Idle),
            },
            _ => return Some(Action::Idle),
        };
        Some(op(cmd))
    }
    pub(in crate::canvas) fn wheel(&mut self, step: f32) {
        self.wheel += step;
        if self.wheel.abs() >= 0.8 {
            self.turn(if self.wheel < 0. { 1 } else { -1 });
            self.wheel = 0.;
        }
    }
    fn turn(&mut self, by: i8) {
        if self.source().is_some() {
            if let Some(index) = &mut self.source_offset {
                *index = index
                    .saturating_add_signed(by as isize)
                    .min(self.source_last);
            }
        } else if self.visible() {
            self.page = self.page.saturating_add_signed(by as isize).min(self.last);
        }
    }
    pub(in crate::canvas) fn act(&mut self, r: Option<&Review>, cmd: Cmd, proxy: &Proxy) {
        match cmd {
            Cmd::CloseSource => {
                self.source = None;
                self.hidden = self.retract;
                self.retract = false;
            }
            Cmd::ReadSource => {} // The host enters the reader.
            Cmd::Toggle => {
                self.hidden = self.visible();
                self.full = false;
            }
            Cmd::Infer => {
                if self.tab == 2
                    && self.visible()
                    && self.source.is_none()
                    && let Some(r) = r
                {
                    self.page = 0;
                    let proxy = proxy.clone();
                    r.ask_local(move || {
                        let _ = proxy.send_event(UserEvent::MediaReady);
                    });
                }
            }
            Cmd::Tab(i) => {
                self.source = None;
                self.tab = i;
                self.hidden = false;
                self.full = false;
                self.page = 0;
                self.last = 0;
            }
            Cmd::Page(d) => self.turn(d),
            Cmd::Full => self.full = !self.full && r.is_some_and(|r| !r.images.is_empty()),
            Cmd::Step(_) | Cmd::Image(_) => {
                let Some(r) = r else { return };
                let index = match cmd {
                    Cmd::Step(d) => self.index(r).saturating_add_signed(d as isize),
                    Cmd::Image(i) => i,
                    _ => unreachable!(),
                };
                if let Some(pic) = r.images.get(index) {
                    self.selected = Some(pic.media.file_id.clone());
                }
            }
        }
    }
}

struct Note {
    heading: String,
    body: String,
    by: String,
    action: Option<Action>,
    tone: Color,
}

impl Note {
    fn record(s: &Statement, p: Colors) -> Self {
        let (label, tone) = match s.kind {
            Kind::Choice => ("当时的选择", p.accent),
            Kind::Comparison => ("对照中的判断", p.accent),
            Kind::Cost if s.text.contains("就接受") => ("取舍的理由", p.output),
            Kind::Cost if s.text.contains("只能") => ("方案的局限", p.output),
            Kind::Cost if s.text.contains("代价") || s.text.contains("损失") => {
                ("接受的代价", p.output)
            }
            Kind::Cost => ("取舍与代价", p.output),
            Kind::Limit => ("证据边界", p.muted),
            Kind::Observed => ("文件记录", p.accent),
            Kind::Reported => ("文稿记载 · 未核对", p.muted),
            Kind::Interpretation if s.origin == Origin::Ai => ("原文标注的 AI 推测", p.output),
            Kind::Interpretation => ("待核实 · 未标为 AI", p.muted),
        };
        Self {
            heading: label.into(),
            body: s.text.clone(),
            by: citation(&s.source),
            action: Some(proof(&s.source)),
            tone,
        }
    }
    fn message(label: &str, body: &str, p: Colors) -> Self {
        Self {
            heading: label.into(),
            body: body.to_owned(),
            by: String::new(),
            action: None,
            tone: p.muted,
        }
    }
}
fn notes(r: &Review, tab: usize, p: Colors) -> Vec<Note> {
    let mut list = vec![];
    match tab {
        0 => {
            list.extend(r.reading().map(|s| Note::record(s, p)));
            if list.is_empty() {
                list.push(Note::message(
                    "暂无取舍记录",
                    "还没找到明确写下的选择或代价。可在局部画布核对与这张图相关的文件。",
                    p,
                ));
            }
            list.extend(
                r.statements
                    .iter()
                    .filter(|s| s.origin == Origin::Uncertain)
                    .map(|s| Note::record(s, p)),
            );
        }
        1 => {
            if let Some(audit) = &r.materials {
                let [base, other, current] = &audit.set.versions;
                for m in &audit.maps {
                    list.push(Note {
                        heading: format!("{} · {} × {}", m.name, m.size[0], m.size[1]),
                        tone: p.accent,
                        body: format!(
                            "{}与{}比较，{}。与{}比较，{}。",
                            current.label,
                            base.label,
                            m.base.describe(),
                            other.label,
                            m.component.describe()
                        ),
                        by: "贴图核对 M".into(),
                        action: Some(Action::Open(Request::Materials(Box::new(
                            audit.set.clone(),
                        )))),
                    });
                }
            }
            list.extend(
                r.statements
                    .iter()
                    .filter(|s| s.origin == Origin::File)
                    .map(|s| Note::record(s, p)),
            );
            if r.comparisons > 0 {
                list.push(Note {
                    heading: "出图对照".into(),
                    body: format!(
                        "这一版有 {} 组同名画面。可逐组核对机位与出图参数。",
                        r.comparisons
                    ),
                    by: "版本脉络 V".into(),
                    action: edition(r),
                    tone: p.accent,
                });
            }
            for t in &r.trail {
                list.push(Note {
                    heading: "原始依据".into(),
                    body: t.label.clone(),
                    by: citation(&t.source),
                    action: Some(proof(&t.source)),
                    tone: p.muted,
                });
            }
            list.extend(
                r.statements
                    .iter()
                    .filter(|s| s.kind == Kind::Reported)
                    .map(|s| Note::record(s, p)),
            );
            if list.is_empty() {
                list.push(Note::message(
                    "暂无文件对照",
                    "未找到能直接核对的文件差异。",
                    p,
                ));
            }
        }
        _ => {
            let selected = r.excerpts();
            let mut cited = vec![];
            match r.status() {
                Status::Idle if selected.is_empty() => list.push(Note::message(
                    "暂无可用摘录",
                    "缺少明确的创作记录，暂不推测。",
                    p,
                )),
                Status::Idle => (),
                Status::Thinking => list.push(Note::message(
                    "本机正在推测",
                    "可以继续浏览，结果只留在当前回看页。",
                    p,
                )),
                Status::Error(message) => list.push(Note::message("没有生成推测", message, p)),
                Status::Done {
                    text,
                    citations,
                    model_ms,
                    total_ms,
                } => {
                    let timing = if let Some(ms) = model_ms {
                        format!("模型 {} ms · 共 {} ms", ms, total_ms)
                    } else {
                        format!("请求共 {} ms", total_ms)
                    };
                    list.push(Note {
                        heading: "AI 推测 · 未确认".into(),
                        body: text,
                        by: timing,
                        action: None,
                        tone: p.output,
                    });
                    cited = citations;
                }
            }
            for (i, row) in selected.into_iter().enumerate() {
                let mut entry = Note::record(row, p);
                let k = i + 1;
                entry.heading = if cited.contains(&k) {
                    format!("摘录 {k} · 模型引用")
                } else {
                    format!("摘录 {k}")
                };
                list.push(entry);
            }
            list.extend(
                r.statements
                    .iter()
                    .filter(|s| s.origin == Origin::Ai)
                    .map(|s| Note::record(s, p)),
            );
        }
    }
    list
}

impl Frame<'_> {
    pub(super) fn decision_badge(&mut self, cover: usize, [x, y, w, _]: Rect, request: Request) {
        let area = [x + w - 91., y + 8., 83., 30.];
        let hot = self.control(area, Action::Inspect { cover, request });
        if hot > 0. || self.hover == Some(cover) {
            self.panel(
                area,
                10.,
                mix(opacity(rgb(0x101019), 0.87), rgb(0x30292b), hot),
                CLEAR,
            );
            self.centered(
                [area[0] + 41.5, area[1] + 15.],
                70.,
                14.,
                rgb(0xffffff),
                "取舍  H",
            );
        }
    }

    fn wrap_note(&self, body: &str, w: f32, em: f32) -> Vec<String> {
        wrap(body, w - 6., em, |part| self.measure_title(part, em))
    }
    pub(super) fn inspector(&mut self, r: Option<&Review>, state: &mut ReviewState, rect: Rect) {
        if let Some(r) = r {
            self.notebook(r, state, rect);
        } else if let Some(page) = state.source().cloned()
            && let Some(source) = &page.evidence
        {
            let [x, y, w, h] = rect;
            self.text([x, y + 19.], w, 15., true, self.colors.ink, "关系证据");
            self.quotation(source, state, [x, y + 56., w, h - 56.]);
        } else {
            self.text(
                [rect[0], rect[1] + 19.],
                rect[2],
                15.,
                false,
                self.colors.muted,
                "正在核对创作取舍…",
            );
        }
    }
    fn notebook(&mut self, r: &Review, state: &mut ReviewState, [x, y, w, h]: Rect) {
        let p = self.colors;
        let mut cursor = x;
        for (i, name) in ["作者判断", "文件事实", "AI 推测"].iter().enumerate() {
            cursor += self.switch_label([cursor, y + 14.], name, state.tab == i, op(Cmd::Tab(i)));
        }
        if let Some(page) = state.source().cloned()
            && let Some(source) = &page.evidence
        {
            self.quotation(source, state, [x, y + 56., w, h - 56.]);
            return;
        }
        let mut start = y + 67.;
        if state.tab == 2
            && !r.excerpts().is_empty()
            && matches!(r.status(), Status::Idle | Status::Error(_))
        {
            let count = r.excerpts().len();
            self.chip(
                [x, y + 55., 145., 38.],
                "请本机 AI 推测",
                true,
                op(Cmd::Infer),
            );
            self.text(
                [x + 158., y + 79.],
                w - 158.,
                13.,
                false,
                p.muted,
                &format!("仅使用下方 {count} 条摘录"),
            );
            start += 56.;
        }
        let bottom = y + h - 49.;
        let mut pages = vec![vec![]];
        let mut top = start;
        let em = (w / 23.).clamp(15., 16.);
        let pitch = em * 1.6;
        let available = (bottom - start).max(110.);
        for entry in notes(r, state.tab, p) {
            let lines = self.wrap_note(&entry.body, w - 6., em);
            let max_lines = (((available - 43.) / pitch).floor() as usize).max(1);
            for chunk in lines.chunks(max_lines) {
                let height = 39. + chunk.len() as f32 * pitch;
                if top > start
                    && (top + height > bottom
                        || (state.tab == 0 && pages.len() == 1 && pages[0].len() == 5))
                {
                    pages.push(vec![]);
                    top = start;
                }
                pages.last_mut().unwrap().push((
                    top,
                    height,
                    entry.heading.clone(),
                    chunk.to_vec(),
                    entry.by.clone(),
                    entry.action.clone(),
                    entry.tone,
                ));
                top += height + if h >= 740. { 26. } else { 17. };
            }
        }
        state.last = pages.len() - 1;
        state.page = state.page.min(state.last);
        for (j, (top, height, heading, body, by, action, tone)) in
            pages.swap_remove(state.page).into_iter().enumerate()
        {
            let rect = [x - 11., top - 7., w + 20., height + 9.];
            let hot = action.clone().map_or(0., |a| self.control(rect, a));
            if hot > 0. {
                self.panel(rect, 12., opacity(p.wash, p.wash[3] * hot), CLEAR);
            }
            if j > 0 {
                self.line([x, top - 17.], [x + w, top - 17.], 1., p.border);
            }
            let used = (self.measure_title(&heading, 14.) + 4.).min(w * 0.5);
            self.text([x, top + 14.], used, 14., true, tone, &heading);
            let linked = action.is_some();
            if !by.is_empty() {
                let width = (self.measure_title(&by, 13.) + 4.).min(w - used - 28.);
                self.text(
                    [x + w - width - 17., top + 14.],
                    width,
                    13.,
                    false,
                    mix(p.muted, p.ink, hot),
                    &by,
                );
                if linked {
                    self.glyph(x + w - 6., top + 9., Icon::Next, p.muted);
                }
            }
            for (i, line) in body.iter().enumerate() {
                self.text(
                    [x, top + 26. + pitch * (i as f32 + 0.82)],
                    w,
                    em,
                    false,
                    p.ink,
                    line,
                );
            }
        }
        let baseline = y + h - 18.;
        if state.last != 0 {
            self.round_icon(
                [x + w - 116., baseline],
                Icon::Back,
                (state.page > 0).then(|| op(Cmd::Page(-1))),
            );
            self.centered(
                [x + w - 67., baseline],
                60.,
                14.,
                p.muted,
                &format!("{} / {}", state.page + 1, state.last + 1),
            );
            self.round_icon(
                [x + w - 18., baseline],
                Icon::Next,
                (state.page < state.last).then(|| op(Cmd::Page(1))),
            );
        }
        let hint = match state.tab {
            0 if r.truncated => "仅部分摘录 · 点文字查原文",
            0 => "点文字核对原文及署名",
            1 => "文件对照只说明实际差异",
            _ => "推测不写入作品或证据链",
        };
        let available = if state.last == 0 { w } else { w - 139. };
        self.text([x, baseline + 5.], available, 13., false, p.muted, hint);
    }
}

impl Canvas {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::canvas) fn draw_review(
        &mut self,
        r: &Review,
        fonts: &FontSet,
        [pw, ph, sf]: [f32; 3],
        dark: bool,
        _back: bool,
        message: Option<&str>,
        proxy: &Proxy,
    ) {
        let state = self.review.as_mut().unwrap();
        self.plot = [0.; 2];
        self.hits.clear();
        self.ink.begin();
        let scale = sf.min(pw / 445.).min(ph / 388.);
        let [w, h] = [pw / scale, ph / scale];
        let p = palette(dark);
        let ix = state.index(r);
        let pic = r.images.get(ix);
        if let Some(pic) = pic
            && self.viewer.display_for(&pic.media).is_none()
        {
            self.viewer.start(&pic.media, proxy, false);
        }
        let display = pic
            .and_then(|p| self.viewer.display_for(&p.media))
            .unwrap_or_default();
        let tint = display
            .frame
            .as_ref()
            .map_or(p.ground, |im| self.design.tint(im, dark));
        let tint = if dark {
            tint
        } else {
            std::array::from_fn(|k| p.ground[k] + (tint[k] - p.ground[k]) * 0.42)
        };
        let mut f = Frame {
            ink: &mut self.ink,
            feedback: &mut self.feedback,
            fonts,
            hits: &mut self.hits,
            hover: self.hover,
            scale,
            offset: [0.; 2],
            colors: p,
        };
        f.backdrop([w, h], tint, h);
        let pad = (w * 0.031).clamp(23., 50.);
        let toggle = op(Cmd::Full);
        let width = w - 2. * pad;
        let bottom = h - if state.full { 65. } else { 158. };
        let mut area = [pad, 10., width, bottom - 10.];
        if let Some(image) = &display.frame {
            // Only the artwork is interactive, never the empty letterbox.
            let ratio = image.width().max(1) as f32 / image.height().max(1) as f32;
            let height = area[3].min(width / ratio);
            let iw = height * ratio;
            area[0] += (width - iw) * 0.5;
            area[1] += (area[3] - height) * if state.full { 0.5 } else { 0.43 };
            area[2] = iw;
            area[3] = height;
        }
        let y = area[1] + area[3] + 34.;
        if let Some(pic) = pic {
            let hot = f.control(area, toggle);
            if let Some(img) = &display.frame {
                if state.full {
                    f.ink.picture(0, f.rect(area), img);
                } else {
                    let [left, top, iw, ih] = area;
                    for spread in [1., 3., 6., 10.] {
                        f.panel(
                            [left - spread / 2., top + 6., iw + spread, ih + spread / 2.],
                            16. + spread / 2.,
                            opacity(rgb(0x140f12), if dark { 0.1 } else { 0.03 }),
                            CLEAR,
                        );
                    }
                    f.ink.round_picture(0, f.rect(area), img, 16. * scale);
                    if iw >= 86. && ih >= 86. {
                        f.media_mark([left + iw - 28., top + ih - 28.], Icon::Expand, hot);
                    }
                }
            } else {
                let note = display.error.as_deref().unwrap_or("正在读取画面…");
                f.centered(
                    [pad + width * 0.5, area[1] + area[3] * 0.5],
                    width - 22.,
                    16.,
                    p.muted,
                    note,
                );
            }
            let (title, detail) = pic.label.split_once('，').unwrap_or((&pic.label, ""));
            f.text(
                [pad, y + 6.],
                width - 148.,
                19.,
                true,
                p.ink,
                if state.full { &pic.label } else { title },
            );
            if !state.full {
                let caption = pic
                    .source
                    .as_ref()
                    .map(citation)
                    .unwrap_or_else(|| pic.media.path.clone());
                let caption = if detail.is_empty() {
                    caption
                } else {
                    format!("{detail}   ·   {caption}")
                };
                let hot = pic.source.as_ref().map_or(0., |s| {
                    f.control([pad, y + 10., width - 150., 28.], proof(s))
                });
                f.text(
                    [pad, y + 30.],
                    width - 152.,
                    13.5,
                    false,
                    mix(p.muted, p.ink, hot),
                    &caption,
                );
            }
            let count = r.images.len();
            if count > 1 {
                let end = pad + width;
                f.round_icon(
                    [end - 121., y + 4.],
                    Icon::Back,
                    (ix > 0).then(|| op(Cmd::Step(-1))),
                );
                f.centered(
                    [end - 69., y + 4.],
                    64.,
                    14.,
                    p.muted,
                    &format!("{} / {count}", ix + 1),
                );
                f.round_icon(
                    [end - 17., y + 4.],
                    Icon::Next,
                    (ix + 1 < count).then(|| op(Cmd::Step(1))),
                );
            }
            if !state.full {
                f.filmstrip(r, &mut self.viewer, proxy, [pad, y + 48., width], ix);
            }
        } else {
            f.centered(
                [pad + width * 0.5, h * 0.51],
                width - 18.,
                19.,
                p.muted,
                "没有可直接核对的本地画面",
            );
        }
        if let Some(text) = message {
            let cw = (f.measure_title(text, 14.) + 50.).min(w - 40.);
            f.panel([(w - cw) * 0.5, h - 60., cw, 44.], 22., p.paper, p.border);
            f.centered([w * 0.5, h - 38.], cw - 28., 14., p.ink, text);
        }
    }
}

impl Frame<'_> {
    fn filmstrip(
        &mut self,
        r: &Review,
        viewer: &mut Viewer,
        proxy: &Proxy,
        [x, y, w]: [f32; 3],
        ix: usize,
    ) {
        let p = self.colors;
        let n = ((w / 91.).floor() as usize).clamp(3, 9);
        let first = ix
            .saturating_sub(n / 2)
            .min(r.images.len().saturating_sub(n));
        let slot = (w / n as f32).min(115.);
        for (j, study) in r.images.iter().skip(first).take(n).enumerate() {
            let k = first + j;
            let x = x + slot * j as f32;
            let rect = [x, y, slot - 9., 54.];
            let active = ix == k;
            let hot = self.control(rect, op(Cmd::Image(k)));
            if active || hot > 0. {
                self.ink.rect(
                    self.rect([x - 2., y - 2., rect[2] + 4., rect[3] + 4.]),
                    10. * self.scale,
                    CLEAR,
                    2. * self.scale,
                    if active {
                        p.accent
                    } else {
                        opacity(p.muted, hot)
                    },
                );
            }
            self.panel(rect, 8., p.wash, CLEAR);
            if let Some(poster) = viewer.poster(&study.media, proxy, false) {
                self.ink
                    .round_picture(1 + j, self.rect(rect), &poster.pixels, 7. * self.scale);
            }
        }
    }
}

// Use the reader's kinsoku rules for short quotations too. Rebalance the
// final two lines rather than leaving punctuation or a single word alone.
fn wrap(body: &str, width: f32, em: f32, advance: impl Fn(&str) -> f32) -> Vec<String> {
    use moheng::layout::{is_no_line_end, is_no_line_start};
    let mut out = vec![];
    for paragraph in body.lines() {
        let parts = paragraph.graphemes(true).collect::<Vec<_>>();
        let mut positions = vec![0.];
        for part in &parts {
            positions.push(positions.last().unwrap() + advance(part));
        }
        let mut start = 0;
        while start < parts.len() {
            let available = positions[parts.len()] - positions[start];
            let limit = if available > width && available - width < 5. * em {
                (available - 6. * em).max(width * 0.65)
            } else {
                width
            };
            let end = positions
                .partition_point(|&v| v <= positions[start] + limit + 0.01)
                .saturating_sub(1)
                .max(start + 1);
            let split = (start + 1..=end)
                .rev()
                .find(|&i| {
                    if i == parts.len() {
                        return true;
                    }
                    let before = parts[i - 1].chars().last().unwrap();
                    let after = parts[i].chars().next().unwrap();
                    let word =
                        |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-');
                    !(is_no_line_start(after)
                        || is_no_line_end(before)
                        || word(before) && word(after))
                })
                .unwrap_or(end);
            let line = parts[start..split].concat();
            if !line.trim().is_empty() {
                out.push(line.trim().to_owned());
            }
            start = split;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotations_keep_cjk_punctuation_units_and_short_last_lines_together() {
        let input = "主稿在月窗的石壁后加了约 0.19 px 厚的柔光衬片，灯芯和衬片分别发光。";
        let words = wrap(input, 15., 1., |_| 1.);
        assert!(words.iter().any(|s| s.contains("0.19")));
        let input = "三角雪見主稿的月窗在夜间识别更清楚，白天损失了透景。";
        let lines = wrap(input, 25., 1., |_| 1.);
        assert_eq!(lines.concat(), input);
        assert!(
            lines
                .iter()
                .all(|s| s.chars().count() >= 5 && s.chars().count() <= 25 && !s.starts_with('。'))
        );
    }
}

//! A local scene is always bound to one carrier and optionally one fragment.
//! Changing the visible strip never changes that scope.
use super::*;
use crate::{
    UserEvent,
    canvas::Camera,
    lineage::{CanvasArt, MediaKind},
};
use winit::event_loop::EventLoopProxy;

const HEAD: f32 = 56.;
const FOOT: f32 = 190.;

fn cover<'a>(art: &'a CanvasArt, id: &'a str, version: &'a str, status: &'a str) -> Jacket<'a> {
    let title = art.media.as_ref().map_or_else(
        || display_title(art.role, &art.title, &art.caption, version),
        |m| m.title.as_str(),
    );
    Jacket {
        id,
        title,
        role: art.role,
        style: cover_style(art.role, &art.title, &art.preview, art.attempt),
        version,
        status,
        media: art.media.as_ref(),
        excerpt: &art.preview,
        lines: art.line.map(|line| (line, line)),
        illustrations: &art.illustrations,
    }
}
fn relation(b: &Branch) -> Request {
    if let [e] = b.evidence.as_slice() {
        Request::Proof(e.key.clone())
    } else {
        Request::Proofs(
            b.evidence
                .iter()
                .map(|e| (e.key.clone(), e.file.clone(), e.line))
                .collect(),
        )
    }
}
pub(in crate::canvas) fn explore(m: &Neighborhood) -> Action {
    let project = m.identity.path.split('/').next().unwrap_or_default();
    Action::Open(Request::Explore(
        project.to_owned(),
        m.identity.work_id.clone(),
    ))
}
pub(in crate::canvas) fn version_view(m: &Neighborhood) -> Option<Action> {
    // Keep V available to cycle potential targets of a timed passage.
    if m.cue().is_some() {
        return None;
    }
    let location = m.edition.as_ref()?;
    let (project, _) = m.identity.path.split_once('/')?;
    Some(Action::Open(Request::Editions(
        project.to_owned(),
        location.clone(),
    )))
}
fn whole(m: &Neighborhood) -> Action {
    Action::Open(Request::Canvas(Focus {
        expected_file: Some(m.identity.file_id.clone()),
        ..Focus::new(m.identity.path.clone())
    }))
}
fn cue(m: &Neighborhood) -> Option<usize> {
    m.fragments.iter().position(|f| {
        f.kind == "timed"
            && m.inputs
                .iter()
                .chain(&m.outputs)
                .any(|b| b.local_fragments.contains(&f.id))
    })
}
pub(in crate::canvas) fn local_primary(m: &Neighborhood) -> (String, Action) {
    if let Some(f) = m.selected_fragment() {
        if let Some(cue) = m.cue()
            && !cue.targets.files.is_empty()
        {
            return ("播放片段".into(), Action::Screen(Screen::Open));
        }
        return (
            format!("片段原文   ·   第 {} 行", f.line),
            Action::Open(Request::Slice(m.focus.clone())),
        );
    }
    if let Some(media) = &m.art.media {
        let name = match media.kind {
            MediaKind::Image => "查看大图",
            MediaKind::Audio => "试听音频",
            MediaKind::Video => "播放视频",
        };
        return (name.into(), Action::Screen(Screen::Open));
    }
    if let Some(i) = cue(m) {
        return (
            format!("查看片段   ·   第 {} 行", m.fragments[i].line),
            Action::Open(Request::Canvas(m.fragment_focus(i))),
        );
    }
    if let Some(md) = &m.art.markdown {
        return ("阅读原文".into(), Action::ReadMarkdown(md.clone()));
    }
    if let Some(k) = &m.art.proof {
        return ("查看摘录".into(), Action::Open(Request::Proof(k.clone())));
    }
    if let Some(key) = version_proof(m) {
        return (
            "核对版本出处".into(),
            Action::Open(Request::Proof(key.into())),
        );
    }
    if let Some(b) = m.outputs.first().or_else(|| m.inputs.first()) {
        return ("查看关系出处".into(), Action::Open(relation(b)));
    }
    (
        "查看文件关系".into(),
        Action::Open(Request::Work(m.identity.path.clone())),
    )
}

fn version_proof(m: &Neighborhood) -> Option<&str> {
    let id = &m.identity;
    id.versions
        .iter()
        .find(|v| v.id == id.version_id)?
        .proof
        .as_deref()
}

fn files(m: &Neighborhood) -> &[String] {
    let id = &m.identity;
    id.versions
        .iter()
        .find(|v| v.id == id.version_id)
        .map_or(&[], |v| v.files.as_slice())
}

fn page_start(first: usize, count: usize, n: usize) -> usize {
    first.min(count.saturating_sub(n))
}

impl Frame<'_> {
    fn reach(&mut self, m: &Neighborhood, lib: &mut Library<'_>, input: bool, first: usize) {
        let (group, sign, row, heading) = if input {
            (&m.inputs, -1., 3, "依据与输入")
        } else {
            (&m.outputs, 1., 4, "采用与输出")
        };
        let p = self.colors;
        let start = page_start(first, group.len(), 2);
        let x = sign * 455.;
        let items = &group[start..(start + 2).min(group.len())];
        let cy = if items.len() < 2 { -146. } else { -235. };
        if items.is_empty() {
            let txt = if input {
                "暂无直接依据"
            } else {
                "暂无采用记录"
            };
            self.centered([x, -50.], 198., 15., p.muted, txt);
            return;
        }
        self.text(
            [x - 87., cy + 5.],
            139.,
            14.,
            true,
            p.muted,
            &format!("{heading}   {}", group.len()),
        );
        if group.len() > 2 {
            self.round_icon(
                [x + 52., cy],
                Icon::Back,
                (start > 0).then(|| Action::Page(row, start.saturating_sub(2))),
            );
            self.round_icon(
                [x + 93., cy],
                Icon::Next,
                (start + 2 < group.len()).then_some(Action::Page(row, start + 2)),
            );
        }
        for (k, b) in items.iter().enumerate() {
            let d = k as f32 - (items.len() - 1) as f32 * 0.5;
            let y = d * 222. - 10.;
            let t = &b.target;
            let j = cover(&b.art, &t.work_id, &t.version_label, t.status);
            let target = Focus {
                fragment: b.target_fragment.clone(),
                expected_file: Some(t.file_id.clone()),
                ..Focus::new(t.path.clone())
            };
            let mut sub = j.subtitle();
            if t.path.split('/').next() != m.identity.path.split('/').next() {
                sub = format!(
                    "{}   ·   {}",
                    t.path.split('/').next().unwrap_or("跨项目"),
                    sub
                );
            }
            let near = [sign * 223., -40. + d * 75.];
            let far = [x - sign * 88., y];
            let (a, bp) = if input { (far, near) } else { (near, far) };
            let note = match b.evidence.as_slice() {
                [e] => e.contribution.as_deref().unwrap_or(""),
                _ => "",
            };
            let (label, detail) = match note.split_once('的') {
                Some((_, part)) => (b.short_label(), part.trim()),
                None if note.is_empty() => (b.short_label(), ""),
                None if note.chars().count() <= 5 => (note, ""),
                _ => (b.short_label(), note),
            };
            self.thread(a, bp, label, 1, relation(b), detail);
            self.satellite(
                &j,
                lib,
                row * 2 + k,
                [x, y],
                Action::Open(Request::Canvas(target)),
                &sub,
            );
        }
    }

    fn subject(&mut self, m: &Neighborhood, j: &Jacket, pic: &artwork::Picture, choice: usize) {
        let p = self.colors;
        let (name, cmd) = local_primary(m);
        self.focal(j, pic, [-223., -155., 446., 223.], cmd.clone());
        if let Some(f) = m.selected_fragment() {
            self.centered([0., 103.], 445., 18., p.ink, &f.title);
            if let Some(cue) = m.cue()
                && let Some(file) = cue.targets.files.get(choice)
            {
                self.chip([-209., 128., 115., 40.], &name, true, cmd);
                self.chip(
                    [-85., 128., 102., 40.],
                    "片段原文",
                    false,
                    Action::Open(Request::Slice(m.focus.clone())),
                );
                self.chip([26., 128., 102., 40.], "整个文件", false, whole(m));
                self.round_icon([158., 148.], Icon::Dots, Some(Action::Details));
                let n = cue.targets.files.len();
                let text = if n > 1 {
                    format!("{} / {n}   ·   {}   ·   换片 V  ›", choice + 1, file.path)
                } else if cue.targets.unavailable {
                    format!("{}   ·   其他版本不可用", file.path)
                } else {
                    file.path.clone()
                };
                let hot = n > 1 && self.hit([-215., 173., 430., 31.], Action::NextFile);
                self.centered(
                    [0., 189.],
                    431.,
                    13.,
                    if hot || n > 1 { p.accent } else { p.muted },
                    &text,
                );
            } else {
                self.chip([-166., 128., 175., 40.], &name, true, cmd);
                self.chip([20., 128., 101., 40.], "整个文件", false, whole(m));
                self.round_icon([151., 148.], Icon::Dots, Some(Action::Details));
                if let Some(cue) = m.cue() {
                    self.centered(
                        [0., 189.],
                        432.,
                        13.,
                        p.muted,
                        if cue.targets.unavailable {
                            "媒体未收录或路径待核对  ·  可查原文"
                        } else {
                            "文稿未指明可播放的媒体  ·  可查原文"
                        },
                    );
                }
            }
        } else {
            self.chip([-112., 99., 170., 41.], &name, true, cmd);
            self.round_icon([91., 119.], Icon::Dots, Some(Action::Details));
        }
    }

    fn local_header(&mut self, m: &Neighborhood, w: f32, _back: bool) {
        let p = self.colors;
        let id = &m.identity;
        let mut label = id
            .path
            .split_once('/')
            .map_or(id.path.as_str(), |(_, tail)| tail)
            .replace('/', "   /   ");
        if let Some(part) = m.selected_fragment() {
            label.push_str(&format!("    ·    第 {} 行", part.line));
        }
        self.text([28., 32.], w - 222., 14., false, p.muted, &label);
        self.nav_item(
            [w - 162., 27., 136.],
            Icon::Files,
            "关系清单  L",
            Action::Open(Request::Work(id.path.clone())),
        );
    }

    fn dossier(&mut self, m: &Neighborhood, [w, h]: [f32; 2]) {
        let p = self.colors;
        let item = &m.identity;
        let mut rows = vec![];
        if let Some(f) = m.selected_fragment() {
            rows.push((
                format!("片段原文    ·    第 {} 行", f.line),
                Action::Open(Request::Slice(m.focus.clone())),
            ));
        }
        if let Some(md) = &m.art.markdown {
            rows.push(("阅读原文".to_owned(), Action::ReadMarkdown(md.clone())));
        } else if let Some(k) = &m.art.proof {
            rows.push((
                "查看摘录".to_owned(),
                Action::Open(Request::Proof(k.clone())),
            ));
        }
        if let Some(key) = version_proof(m) {
            rows.push((
                "核对版本出处".to_owned(),
                Action::Open(Request::Proof(key.into())),
            ));
        }
        rows.push((
            format!("其他线索    ·    {}", m.clues),
            Action::Open(Request::Clues(item.path.clone())),
        ));
        rows.push((
            "文件关系清单".to_owned(),
            Action::Open(Request::Work(item.path.clone())),
        ));
        let x = (w - 536.) * 0.5;
        let height = 236. + rows.len() as f32 * 45.;
        let y = (h - height) * 0.5;
        self.hit([0., 0., w, h], Action::Details);
        self.panel([0., 0., w, h], 0., opacity(rgb(0), 0.62), CLEAR);
        let area = [x, y, 536., height];
        self.hit(area, Action::Details);
        self.panel(area, 22., p.paper, p.border);
        self.text([x + 30., y + 46.], 421., 23., true, p.ink, "作品与出处");
        self.round_icon([x + 488., y + 38.], Icon::Back, Some(Action::Details));
        let note = if let Some(rev) = &item.revision {
            format!("{}   ·   内容指纹  {}", item.version_label, &rev[..10])
        } else {
            format!(
                "{}   ·   {}",
                item.version_label,
                if item.status == "文件" {
                    "文件已收录"
                } else {
                    "仅有记录，未核验原件"
                }
            )
        };
        for (k, (title, text)) in [
            (
                "文件",
                if item.path.contains("/〈") {
                    label(&item.path)
                } else {
                    item.path.as_str()
                },
            ),
            ("版本", note.as_str()),
            ("依据", item.basis.as_str()),
            (
                "摘录",
                m.selected_fragment()
                    .map_or(m.art.preview.as_str(), |f| f.preview.as_str()),
            ),
        ]
        .iter()
        .enumerate()
        {
            let cy = y + 85. + 30. * k as f32;
            self.text([x + 30., cy], 60., 14., false, p.muted, title);
            self.text(
                [x + 92., cy],
                414.,
                14.,
                false,
                p.ink,
                if text.is_empty() { "暂无" } else { text },
            );
        }
        self.line([x + 28., y + 199.], [x + 508., y + 199.], 1., p.border);
        for (k, (name, cmd)) in rows.into_iter().enumerate() {
            let cy = y + 230. + k as f32 * 45.;
            let area = [x + 16., cy - 19., 504., 42.];
            if self.hit(area, cmd) {
                self.panel(area, 11., p.wash, CLEAR);
            }
            self.text([x + 30., cy + 6.], 421., 15., true, p.ink, &name);
            self.glyph(x + 490., cy, Icon::Next, p.muted);
        }
    }

    fn strip(
        &mut self,
        m: &Neighborhood,
        cam: Camera,
        order: &[usize],
        filter: Option<&str>,
        [w, h]: [f32; 2],
        status: Option<&str>,
    ) {
        let p = self.colors;
        let y = h - FOOT + 29.;
        let tab = cam.tab;
        let material = files(m);
        let id = &m.identity;
        let lengths = [id.versions.len(), material.len(), order.len()];
        let mut tx = 37.;
        for (idx, label) in [(2, "局部片段"), (0, "版本"), (1, "文件")] {
            let t = format!("{label}  {}", lengths[idx]);
            tx += self.switch_label([tx, y], &t, tab == idx, Action::Section(idx));
        }
        let count = lengths[tab];
        let n = (((w - 72.) / if tab == 0 { 158. } else { 232. }).floor() as usize).clamp(3, 8);
        let first = page_start(cam.first[tab], count, n);
        if let Some(q) = filter {
            let msg = if q.is_empty() {
                "输入标题、时码或 L20".to_string()
            } else {
                format!("{q}    ×")
            };
            self.nav_item([w - 371., y, 198.], Icon::Find, &msg, Action::Find);
        }
        if count > n {
            self.round_icon(
                [w - 106., y],
                Icon::Back,
                (first > 0).then(|| Action::Page(tab, first.saturating_sub(n))),
            );
            self.round_icon(
                [w - 58., y],
                Icon::Next,
                (first + n < count).then_some(Action::Page(tab, first + n)),
            );
        }
        let width = (w - 72.) / n as f32;
        if count == 0 {
            self.text(
                [37., y + 70.],
                w - 84.,
                16.,
                false,
                p.muted,
                if filter.is_some() {
                    "没有匹配的片段"
                } else {
                    "没有可定位的片段"
                },
            );
        }
        for i in first..(first + n).min(count) {
            let x = 36. + (i - first) as f32 * width;
            let (above, title, action, on) = match tab {
                0 => {
                    let v = &id.versions[i];
                    (
                        if v.files.iter().all(|path| path.contains("/〈")) {
                            format!("{} 条记录", v.files.len())
                        } else {
                            format!("{} 份文件", v.files.len())
                        },
                        v.label.as_str(),
                        Action::Open(Request::Canvas(
                            m.carrier_focus(v.guide.as_ref().unwrap_or(&v.files[0])),
                        )),
                        v.id == id.version_id,
                    )
                }
                1 => {
                    let file = &material[i];
                    (
                        id.version_label.clone(),
                        label(file),
                        Action::Open(Request::Canvas(m.carrier_focus(file))),
                        *file == id.path,
                    )
                }
                _ => {
                    let f = &m.fragments[order[i]];
                    let kind = match f.kind.as_str() {
                        "timed"
                            if m.timeline
                                .for_fragment(Some(&f.id))
                                .is_some_and(|c| !c.targets.files.is_empty()) =>
                        {
                            "可播放"
                        }
                        "timed" => "时码",
                        "section" => "章节",
                        "excerpt" => "摘录",
                        _ => "原文",
                    };
                    (
                        format!("{kind}    ·    第 {} 行", f.line),
                        f.title.as_str(),
                        Action::Open(Request::Canvas(m.fragment_focus(order[i]))),
                        m.selected.as_ref() == Some(&f.id),
                    )
                }
            };
            let area = [x - 9., y + 30., width - 7., 68.];
            let hot = self.hit(area, action);
            if hot || on {
                self.panel(area, 12., p.wash, CLEAR);
            }
            self.line(
                [x, y + 35.],
                [x + width - 26., y + 35.],
                if on { 2.4 } else { 1. },
                if on || hot { p.accent } else { p.border },
            );
            self.text(
                [x, y + 59.],
                width - 25.,
                13.,
                false,
                if on { p.accent } else { p.muted },
                &above,
            );
            self.text(
                [x, y + 85.],
                width - 23.,
                16.,
                true,
                if hot || on { p.accent } else { p.ink },
                title,
            );
        }
        let hint = if filter.is_some() {
            "回车打开第一条    ·    Esc 退出查找"
        } else if m.skipped_texts > 0 {
            "部分文本未解析，请查看清单"
        } else if m.selected.is_some() {
            "仅显示能定位到所选片段的关系    ·    点连线查原文"
        } else {
            "点作品继续追踪   ·   点连线查原文   ·   点 … 看文件和版本"
        };
        self.text(
            [36., h - 25.],
            w - 272.,
            14.,
            false,
            p.muted,
            status.unwrap_or(hint),
        );
        self.zoom_bar([w - 192., h - 31.], cam.zoom, Action::Zoom);
    }
}

impl Canvas {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::canvas) fn draw(
        &mut self,
        m: &Neighborhood,
        fonts: &FontSet,
        [pw, ph, sf]: [f32; 3],
        dark: bool,
        back: bool,
        status: Option<&str>,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        let unit = plot_unit([pw, ph, sf]);
        let [w, h] = [pw / unit, ph / unit];
        let fit = ((w - 52.) / 1110.).min((h - HEAD - FOOT) / 502.).min(1.48);
        self.plot = [HEAD * unit, (h - FOOT) * unit];
        self.center = [pw / 2., (self.plot[0] + self.plot[1]) * 0.5];
        let choice = self.choice_index(m);
        self.hits.clear();
        self.ink.begin();
        let mut lib = Library {
            design: &mut self.design,
            viewer: &mut self.viewer,
            proxy,
        };
        let id = &m.identity;
        let mut current = cover(&m.art, &id.work_id, &id.version_label, id.status);
        if let Some(f) = m.selected_fragment() {
            // Do not use the whole-file excerpt for an unrelated selected cue.
            if f.kind == "section" && f.preview.is_empty() {
                current.excerpt = &f.title;
                current.lines = Some((f.line, f.line));
            } else {
                current.excerpt = &f.preview;
                current.lines = Some((f.line, f.end_line));
            }
        }
        let pic = lib.hero(&current);
        let tint = lib.tint(&pic, dark);
        let mut f = Frame {
            ink: &mut self.ink,
            feedback: &mut self.feedback,
            fonts,
            hits: &mut self.hits,
            hover: self.hover,
            scale: unit,
            offset: [0.; 2],
            colors: palette(dark),
        };
        let [dx, dy] = self.camera.pan;
        f.landscape([w, h], tint, HEAD, self.camera.zoom, [dx / unit, dy / unit]);
        f.scale = unit * fit * self.camera.zoom;
        f.offset = [self.center[0] + dx, self.center[1] + dy];
        f.reach(m, &mut lib, true, self.camera.first[3]);
        f.reach(m, &mut lib, false, self.camera.first[4]);
        f.subject(m, &current, &pic, choice);
        f.scale = unit;
        f.offset = [0.; 2];
        f.trim_plot([w, h], tint, HEAD, FOOT);
        f.local_header(m, w, back);
        f.strip(
            m,
            self.camera,
            if self.filter.is_some() {
                &self.matches
            } else {
                &self.order
            },
            self.filter.as_deref(),
            [w, h],
            status,
        );
        if self.details {
            f.dossier(m, [w, h]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragment_and_relation_strips_keep_short_final_pages_reachable() {
        for n in [2, 4, 7] {
            for len in 0..22 {
                let first = page_start(usize::MAX, len, n);
                assert_eq!((first + n).min(len), len);
                assert_eq!(page_start(0, len, n), 0);
                for selected in 0..len {
                    let start = page_start(selected, len, n);
                    assert!((start..start + n).contains(&selected));
                }
            }
        }
    }
}

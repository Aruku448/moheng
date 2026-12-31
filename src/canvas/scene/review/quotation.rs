//! Keep links and embedded content inert. The reader exposes the literal
//! source including Markdown syntax, hashes and neighbouring lines.
use super::*;
use crate::lineage::Proof;

fn readable(raw: &str, markdown: bool) -> String {
    use pulldown_cmark::{Event, Parser};
    if !markdown {
        return raw.to_owned();
    }
    let text: String = Parser::new(raw)
        .filter_map(|e| match e {
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                Some(t.into_string())
            }
            _ => None,
        })
        .collect();
    if text.trim().is_empty() {
        raw.to_owned()
    } else {
        text
    }
}

impl Frame<'_> {
    pub(super) fn quotation(&mut self, src: &Proof, state: &mut ReviewState, [x, y, w, h]: Rect) {
        let p = self.colors;
        let filename = src.file.rsplit('/').next().unwrap_or(&src.file);
        let folder = src
            .file
            .rsplit_once('/')
            .map(|(path, _)| path.rsplit('/').next().unwrap_or(path));
        let md = filename.to_lowercase().ends_with(".md")
            || filename.to_lowercase().ends_with(".markdown");
        let title_width = if let Some(file) = &src.markdown {
            self.chip(
                [x + w - 88., y - 6., 88., 34.],
                "阅读原文",
                false,
                Action::ReadMarkdown(file.clone()),
            );
            w - 96.
        } else {
            w
        };
        self.text(
            [x, y + 19.],
            title_width,
            17.,
            true,
            p.ink,
            &format!("{}  ·  第 {} 行", filename, src.line),
        );
        self.text(
            [x, y + 44.],
            w,
            13.,
            false,
            p.muted,
            &format!(
                "{}  ·  版本已核对  {}",
                folder.unwrap_or("原文"),
                src.version.get(..8).unwrap_or(&src.version)
            ),
        );
        let mut top = y + 64.;
        if let Some(part) = &src.contribution {
            for text in self.wrap_note(part, w, 14.).iter().take(2) {
                self.text([x, top + 14.], w, 14., true, p.accent, text);
                top += 22.;
            }
            top += 8.;
        }
        let mut lines = Vec::new();
        let pitch = 25.;
        let capacity = ((y + h - top - 70.) / pitch).floor().max(2.) as usize;
        let mut focus = 0;
        // Bound line breaking even for machine-produced single-line files.
        for (number, raw) in &src.lines {
            if raw.trim().is_empty() && *number != src.line {
                continue;
            }
            let mut excerpt: String = raw.chars().take(1800).collect();
            if excerpt.len() < raw.len() {
                excerpt.push('…');
            }
            let content = readable(&excerpt, md);
            if *number == src.line {
                focus = lines.len();
            }
            for (i, text) in self
                .wrap_note(&content, w - 51., 15.)
                .into_iter()
                .enumerate()
            {
                lines.push((*number, i == 0, text));
            }
        }
        let n = lines.len().div_ceil(capacity).max(1);
        state.source_last = n - 1;
        let index = state.source_offset.unwrap_or(focus / capacity).min(n - 1);
        state.source_offset = Some(index);
        for (i, (number, begin, text)) in lines
            .iter()
            .skip(index * capacity)
            .take(capacity)
            .enumerate()
        {
            let dy = top + i as f32 * pitch;
            let primary = *number == src.line;
            if primary {
                self.panel(
                    [x - 7., dy, w + 14., pitch],
                    0.,
                    opacity(p.accent, 0.085),
                    CLEAR,
                );
                self.panel([x - 7., dy, 2.5, pitch], 0., p.accent, CLEAR);
            }
            if *begin {
                self.text(
                    [x + 3., dy + 17.],
                    39.,
                    12.,
                    true,
                    if primary { p.accent } else { p.muted },
                    &number.to_string(),
                );
            }
            self.text(
                [x + 44., dy + 18.],
                w - 44.,
                15.,
                false,
                if primary { p.ink } else { p.muted },
                text,
            );
        }
        let cy = y + h - 19.;
        self.chip(
            [x, cy - 18., 90., 36.],
            "收起原文",
            false,
            op(Cmd::CloseSource),
        );
        self.chip(
            [x + 98., cy - 18., 90., 36.],
            "完整证据",
            false,
            op(Cmd::ReadSource),
        );
        if n > 1 {
            self.round_icon(
                [x + w - 73., cy],
                Icon::Back,
                (index > 0).then_some(op(Cmd::Page(-1))),
            );
            self.round_icon(
                [x + w - 17., cy],
                Icon::Next,
                (index < n - 1).then_some(op(Cmd::Page(1))),
            );
            self.centered(
                [x + w - 45., cy],
                28.,
                12.,
                p.muted,
                &format!("{}/{}", index + 1, n),
            );
        }
    }
}

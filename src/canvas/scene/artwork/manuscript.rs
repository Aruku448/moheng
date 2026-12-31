//! Typeset only text from the verified excerpt. Never derive a timecode from
//! the filename, a neighbouring work, or the position of a card on the board.
use super::*;
use unicode_segmentation::UnicodeSegmentation;

fn headline(value: &str) -> Option<(&str, &str)> {
    let text = value.trim_start_matches([' ', '|']);
    let without = text.strip_prefix("时长 ").unwrap_or(text);
    let (mark, rest) = without.split_at(
        without
            .find(|c: char| !c.is_ascii_digit() && c != ':' && c != '.')
            .unwrap_or(without.len()),
    );
    if mark.contains(':')
        && mark
            .split(':')
            .all(|s| s.as_bytes().first().is_some_and(u8::is_ascii_digit))
    {
        return Some((mark, rest.trim_start_matches([' ', '，', '|'])));
    }
    if let Some((title, body)) = text.split_once('　')
        && (2..=9).contains(&title.chars().count())
        && !body.trim().is_empty()
    {
        return Some((title, body.trim_start()));
    }
    None
}

// Break first at a natural boundary when available, otherwise at a whole
// grapheme. Keep the last row for the renderer's normal truncation mark.
fn break_at(value: &str, width: f32, advance: impl Fn(&str) -> f32) -> usize {
    let mut x = 0.;
    let mut soft = 0;
    for (i, part) in value.grapheme_indices(true) {
        x += advance(part);
        if i > 0 && x > width {
            return if soft > 0 { soft } else { i };
        }
        if x >= width * 0.55 && (part.trim().is_empty() || "，。？！、：；,”」』".contains(part))
        {
            soft = i + part.len();
        }
    }
    value.len()
}

impl Frame<'_> {
    pub(super) fn typeset(&mut self, j: &Jacket, [x, y, w, h]: Rect, wide: bool) {
        let Some((line, end)) = j.lines else { return };
        let light = matches!(
            j.style,
            "诗译" | "分镜" | "分镜稿" | "演出本" | "文稿" | "来源" | "构想"
        );
        let ink = rgb(if j.role == "诗译" {
            0x5c2230
        } else if light {
            0x1d2a3a
        } else {
            0xfff8f0
        });
        let tx = x + w * if wide { 0.585 } else { 0.112 };
        let span = w * if wide { 0.335 } else { 0.79 };
        let compact = w < 118. || h < 105.;
        let mut text = j.excerpt.trim().trim_matches('|').trim();
        let heading = headline(text);
        if wide {
            let mark = if line == end {
                format!("原文  /  第 {line} 行")
            } else {
                format!("摘录  /  第 {line}–{end} 行")
            };
            let meta = (h * 0.07).clamp(10., 15.);
            let top = y + h * 0.223;
            self.text([tx, top], span, meta, true, opacity(ink, 0.83), &mark);
            self.line(
                [tx, top + h * 0.064],
                [tx + span, top + h * 0.064],
                0.85,
                opacity(ink, 0.44),
            );
        } else if j.role == "代码" || j.role == "数据" {
            self.text(
                [tx, y + h * 0.212],
                span,
                (h * 0.08).max(9.),
                true,
                opacity(ink, 0.66),
                &format!("L{line}"),
            );
        } else if heading.is_none() && !text.starts_with(['「', '『', '“']) {
            self.text(
                [tx - 0.012 * w, y + 0.38 * h],
                span,
                h * 0.30,
                true,
                opacity(ink, 0.67),
                "“",
            );
        }
        // Keep each half of a short dialogue intact. Do not leave a closing
        // quote by itself on a new line when the text is set as a small tile.
        if !wide
            && j.role == "诗译"
            && let Some((a, b)) = text.split_once('　')
            && [a, b].iter().all(|v| (2..=15).contains(&v.chars().count()))
        {
            for (n, phrase) in [a, b].iter().enumerate() {
                self.fitted(
                    [tx, y + h * (0.433 + 0.21 * n as f32)],
                    span,
                    h * 0.127,
                    h * 0.043,
                    ink,
                    phrase,
                );
            }
            self.line(
                [tx, y + h * 0.753],
                [tx + span * 0.24, y + h * 0.753],
                1.4,
                opacity(ink, 0.65),
            );
            return;
        }
        let size;
        let rows;
        let start;
        let leading;
        if let Some((lead, body)) = heading {
            self.fitted(
                [tx, y + h * if wide { 0.554 } else { 0.458 }],
                span,
                h * 0.248,
                h * 0.10,
                ink,
                lead,
            );
            let top = y + h * if wide { 0.70 } else { 0.638 };
            let em = (h * 0.081).clamp(9., 20.);
            // Keep a time range or a short technical line intact, including
            // thousands separators. A table delimiter ends the first cell.
            if let Some((a, b)) = body.split_once('|').or_else(|| {
                let n = body.find('。')? + '。'.len_utf8();
                Some(body.split_at(n))
            }) && a.chars().count() <= 22
                && !a.trim().is_empty()
            {
                self.fitted([tx, top], span, em, em * 0.76, ink, a.trim());
                if !compact {
                    self.text([tx, top + em * 1.39], span, em, false, ink, b.trim());
                }
                return;
            }
            text = body;
            size = em;
            rows = if compact { 1 } else { 2 };
            start = top;
            leading = size * 1.36;
        } else {
            let code = matches!(j.role, "代码" | "数据");
            size = if code {
                (h * 0.083).clamp(9., 18.)
            } else {
                (h * if wide { 0.098 } else { 0.114 }).clamp(10., 24.)
            };
            rows = if compact {
                3
            } else if code {
                5
            } else {
                4
            };
            start = y + h * if wide { 0.405 } else { 0.36 };
            leading = (h * if wide { 0.424 } else { 0.48 } / ((rows - 1) as f32).max(1.))
                .min(size * 1.43);
        }
        for n in 0..rows {
            if text.is_empty() {
                break;
            }
            let at = if n + 1 == rows {
                text.len()
            } else {
                break_at(text, span - size * 0.32, |g| self.measure_title(g, size))
            };
            let (row, tail) = text.split_at(at);
            self.text(
                [tx, start + leading * n as f32],
                span,
                size,
                n == 0,
                ink,
                row.trim_end(),
            );
            text = tail.trim_start();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_enlarge_marks_present_in_the_excerpt() {
        assert_eq!(headline("时长 05:19，60 fps"), Some(("05:19", "60 fps")));
        assert_eq!(
            headline("04:09.50 至 04:40 | 第 20 镜"),
            Some(("04:09.50", "至 04:40 | 第 20 镜"))
        );
        assert_eq!(headline("开演以前　九页。"), Some(("开演以前", "九页。")));
        assert_eq!(headline("2026 年的作品"), None);
        assert_eq!(headline("第 20 镜 · V04"), None);
    }
    #[test]
    fn lines_prefer_a_clause_and_do_not_split_graphemes() {
        let phrase = "在窗前，望向远方";
        assert_eq!(&phrase[..break_at(phrase, 5., |_| 1.)], "在窗前，");
        let accent = "a\u{301}b";
        assert_eq!(&accent[..break_at(accent, 1., |_| 1.)], "a\u{301}");
    }
}

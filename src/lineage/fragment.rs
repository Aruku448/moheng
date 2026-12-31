//! Ranges always address a verified text revision. Times are claims in the
//! document, not positions verified against an external recording.
use super::{
    Fallible, MediaKind,
    store::{self, Catalog, Item},
};
use moheng::{images::percent_decode, span::Span};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use serde::Serialize;
use std::{collections::BTreeMap, path::Path, sync::LazyLock};

// Separate budgets keep many ordinary links from crowding out timed evidence.
const MAX_SECTIONS: usize = 128;
const MAX_TIMED: usize = 512;
const MAX_LINES: usize = 384;

#[derive(Clone, Debug, Serialize)]
pub struct Fragment {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub file_id: String,
    pub version_id: String,
    pub revision: String,
    pub line: usize,
    pub end_line: usize,
    // Bounding range in bytes. For excerpts only the member spans are selected.
    pub start: usize,
    pub end: usize,
    pub spans: Vec<[usize; 2]>,
    #[serde(skip)]
    pub(super) clock: Option<Span>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub preview: String,
    /// Match only a unique, unabridged heading. Display text is truncated.
    #[serde(skip)]
    pub(super) heading_slug: Option<String>,
}

fn verified<'a>(catalog: &'a Catalog, id: &str) -> Fallible<Option<(&'a Item, &'a str, String)>> {
    let Some(item) = catalog.items.get(id) else {
        return Ok(None);
    };
    let Some(hash) = &item.hash else {
        return Ok(None);
    };
    let path = catalog.path(id).ok_or("片段路径无效")?;
    let text = store::read_text(&path)?;
    if blake3::hash(text.as_bytes()).to_hex().as_str() != hash {
        return Err("片段来源版本发生变化，请重新查询".into());
    }
    Ok(Some((item, hash, text)))
}

fn compact(text: &str, limit: usize) -> String {
    text.trim()
        .chars()
        .take(limit)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn visible(markdown: &str) -> String {
    // Parse plain text locally. Don't include link destinations in canvas labels.
    let end = markdown
        .char_indices()
        .nth(1024)
        .map_or(markdown.len(), |(i, _)| i);
    Parser::new(&markdown[..end])
        .filter_map(|e| match e {
            Event::Text(t) | Event::Code(t) => Some(t.into_string()),
            _ => None,
        })
        .collect::<String>()
}

struct Source<'a> {
    file_id: &'a str,
    version_id: &'a str,
    revision: &'a str,
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> Source<'a> {
    fn new(file_id: &'a str, version_id: &'a str, revision: &'a str, text: &'a str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(pos, _)| pos + 1));
        Self {
            file_id,
            version_id,
            revision,
            text,
            starts,
        }
    }
    fn number(&self, byte: usize) -> usize {
        self.starts.partition_point(|&x| x <= byte)
    }
    fn row(&self, number: usize) -> Span {
        let start = self.starts[number - 1];
        let end = self.starts.get(number).copied().unwrap_or(self.text.len());
        let row = self.text[start..end].trim_end_matches(['\r', '\n']);
        Span::new(start, start + row.len())
    }
    fn fragment(&self, kind: &str, title: &str, spans: &[Span], preview: &str) -> Fragment {
        let start = spans[0].start;
        let end = spans.last().unwrap().end;
        let mut hash = blake3::Hasher::new();
        for component in [self.file_id, self.version_id, self.revision, kind] {
            hash.update(component.as_bytes()).update(&[0]);
        }
        for span in spans {
            hash.update(&(span.start as u64).to_le_bytes())
                .update(&(span.end as u64).to_le_bytes());
        }
        Fragment {
            id: format!("frag-{}", &hash.finalize().to_hex()[..32]),
            kind: kind.into(),
            title: compact(title, 96),
            file_id: self.file_id.into(),
            version_id: self.version_id.into(),
            revision: self.revision.into(),
            line: self.number(start),
            end_line: self.number(end - 1),
            start,
            end,
            spans: spans.iter().map(|s| [s.start, s.end]).collect(),
            clock: None,
            start_ms: None,
            end_ms: None,
            preview: compact(preview, 160),
            heading_slug: None,
        }
    }

    fn selection(&self, spans: &[Span]) -> Fallible<Fragment> {
        if spans.is_empty() || spans.len() > 4096 {
            return Err("选区为空或片段过多".into());
        }
        let mut end = 0;
        let mut preview = String::new();
        for &span in spans {
            if span.is_empty() || span.start < end {
                return Err("选区范围无效".into());
            }
            let part = self
                .text
                .get(span.as_range())
                .ok_or("选区与当前文本不匹配")?;
            if preview.len() < 640 {
                if !preview.is_empty() {
                    preview.push_str(" … ")
                }
                preview.extend(part.chars().take(160));
            }
            end = span.end;
        }
        Ok(self.fragment("excerpt", "选文摘录", spans, &preview))
    }

    fn extract(&self, markdown: bool, mut facts: BTreeMap<usize, &str>) -> Vec<Fragment> {
        let mut out = Vec::new();
        if markdown {
            let mut headings = Vec::new();
            let mut duplicates = BTreeMap::new();
            let mut timed = BTreeMap::new();
            let mut clock = Clock::default();
            for (event, range) in
                Parser::new_ext(self.text, Options::ENABLE_TABLES).into_offset_iter()
            {
                if let Some(mark) = clock.observe(self.text, &event, &range) {
                    timed.insert(self.number(range.start), mark);
                }
                if let Event::Start(Tag::Heading { .. }) = event {
                    // Later headings can make an earlier anchor ambiguous,
                    // including headings beyond the fragment display budget.
                    let title = visible(&self.text[range.clone()]);
                    let slug = moheng::index::slugify_heading(&title);
                    if let Some(seen) = duplicates.get_mut(&slug) {
                        *seen = true;
                    } else if headings.len() < MAX_SECTIONS {
                        duplicates.insert(slug.clone(), false);
                    }
                    if headings.len() <= MAX_SECTIONS {
                        let slug = (!slug.is_empty() && range.len() <= 1024).then_some(slug);
                        headings.push((range.start, range.end, title, slug));
                    }
                }
            }
            // A chapter stops at the next heading, including a lower-level one.
            headings.push((self.text.len(), self.text.len(), String::new(), None));
            for pair in headings.windows(2).take(MAX_SECTIONS) {
                let (start, body, ref title, ref slug) = pair[0];
                let end = pair[1].0;
                let lead = self.text[body..end]
                    .trim_start()
                    .lines()
                    .next()
                    .unwrap_or("");
                let mut section =
                    self.fragment("section", title, &[Span::new(start, end)], &visible(lead));
                section.heading_slug = slug
                    .as_ref()
                    .filter(|s| duplicates.get(*s) == Some(&false))
                    .cloned();
                out.push(section);
            }
            for (
                n,
                Mark {
                    start,
                    end,
                    raw,
                    span: clock,
                },
            ) in timed
            {
                let span = self.row(n);
                let line = &self.text[span.as_range()];
                let label = facts.remove(&n).unwrap_or("");
                let title = if label.is_empty() {
                    raw
                } else {
                    format!("{} · {raw}", compact(label, 48))
                };
                let mut fragment =
                    self.fragment("timed", &title, &[span], &visible(line.trim_matches('|')));
                fragment.clock = Some(clock);
                fragment.start_ms = Some(start);
                fragment.end_ms = end;
                out.push(fragment);
            }
        }
        for (n, label) in facts.into_iter().take(MAX_LINES) {
            let span = self.row(n);
            if span.is_empty() {
                continue;
            }
            let row = &self.text[span.as_range()];
            let title = if label.is_empty() {
                format!("第 {n} 行")
            } else {
                label.to_owned()
            };
            let plain;
            let preview = if markdown {
                plain = visible(row.trim_matches('|'));
                &plain
            } else {
                row
            };
            out.push(self.fragment("line", &title, &[span], preview));
        }
        out.sort_by_key(|f| (f.start, f.end));
        out
    }
}

fn millis(text: &str) -> Option<u64> {
    let (whole, sub) = text.split_once('.').unwrap_or((text, ""));
    let mut fields = whole.rsplit(':');
    let sec = fields.next()?.parse::<u64>().ok()?;
    let min = fields.next()?.parse::<u64>().ok()?;
    let hours = fields.next();
    if sec >= 60 || (hours.is_some() && min >= 60) {
        return None;
    }
    let hour = hours.unwrap_or("0").parse::<u64>().ok()?;
    let ms = if sub.is_empty() {
        0
    } else {
        sub.parse::<u64>().ok()? * 10u64.pow(3 - sub.len() as u32)
    };
    Some((hour * 3600 + min * 60 + sec) * 1000 + ms)
}

// Keep ordinary Markdown navigation intact. This only checks the shape of a
// link. It never resolves a path, reads a media file, or requests a URL.
fn av_link(dest: &str) -> bool {
    let dest = dest.strip_prefix("file://").unwrap_or(dest);
    let raw = dest.split(['?', '#']).next().unwrap_or_default();
    if raw.starts_with("//") || raw.split('/').next().unwrap_or_default().contains(':') {
        return false;
    }
    let path = percent_decode(raw);
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        MediaKind::of(&ext.to_ascii_lowercase()),
        Some(MediaKind::Audio | MediaKind::Video)
    )
}

// The reader's hit regions and the reverse timeline must agree on the
// *same bytes*. A wrapped range or a second table cell cannot redirect a
// click. No path lookup or media load occurs while laying out a document.
#[derive(Default)]
struct Clock<'a> {
    skip: usize,
    link: Option<Option<&'a str>>,
    next_row: usize,
    count: usize,
}
struct Mark {
    start: u64,
    end: Option<u64>,
    raw: String,
    span: Span,
}
impl<'a> Clock<'a> {
    fn observe(
        &mut self,
        source: &'a str,
        event: &Event<'_>,
        range: &std::ops::Range<usize>,
    ) -> Option<Mark> {
        if self.count >= MAX_TIMED {
            return None;
        }
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::Image { .. }) => self.skip += 1,
            Event::End(TagEnd::CodeBlock | TagEnd::Image) => self.skip -= 1,
            Event::Start(Tag::Link { dest_url, .. }) => {
                let label = source[range.clone()]
                    .strip_prefix('[')
                    .and_then(|s| s.split_once(']'))
                    .map(|(label, _)| label.trim());
                self.link = Some(label.filter(|_| av_link(dest_url)));
            }
            Event::End(TagEnd::Link) => self.link = None,
            Event::Text(text)
                if self.skip == 0 && range.start >= self.next_row && text.contains(':') =>
            {
                let (start, end, raw) = time_mark(text)?;
                if self.link.is_some_and(|label| label != Some(raw.as_str())) {
                    return None;
                }
                let begin = range.start + source[range.clone()].find(&raw)?;
                self.next_row = source[range.start..]
                    .find('\n')
                    .map_or(source.len(), |at| range.start + at + 1);
                self.count += 1;
                return Some(Mark {
                    start,
                    end,
                    span: Span::new(begin, begin + raw.len()),
                    raw,
                });
            }
            _ => {}
        }
        None
    }
}

pub(crate) fn time_marks(source: &str) -> Vec<Span> {
    if source.len() > 2 * 1024 * 1024 || !source.contains(':') {
        return Vec::new();
    }
    let mut clock = Clock::default();
    Parser::new_ext(source, Options::ENABLE_TABLES)
        .into_offset_iter()
        .filter_map(|(event, range)| clock.observe(source, &event, &range).map(|m| m.span))
        .take(MAX_TIMED)
        .collect()
}

fn time_mark(s: &str) -> Option<(u64, Option<u64>, String)> {
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
        let stamp = r"(?:[0-9]{1,4}:)?[0-9]{1,4}:[0-9]{2}(?:\.[0-9]{1,3})?";
        Regex::new(&format!(
            r"({stamp})(?:\s*(?:至|到|-->|–|—|-|~|～)\s*({stamp}))?"
        ))
        .unwrap()
    });
    let s = s.trim();
    let captures = CLOCK.captures(s)?;
    let mark = captures.get(0)?;
    let left = &s[..mark.start()];
    let right = &s[mark.end()..];
    if left.ends_with([':', '.'])
        || left.ends_with(|c: char| c.is_ascii_digit())
        || right.starts_with([':', '.'])
        || right.starts_with(|c: char| c.is_ascii_digit())
    {
        return None;
    }
    let start = millis(&captures[1])?;
    let end = if let Some(stop) = captures.get(2) {
        let end = millis(stop.as_str())?;
        if end <= start {
            return None;
        }
        Some(end)
    } else {
        // Only a leading, unambiguous cue. Do not turn two points joined
        // with “与” into an interval, or infer a missing end from the next row.
        if !left.is_empty()
            || right
                .trim_start()
                .starts_with(['与', '至', '到', '-', '–', '—', '~', '～'])
        {
            return None;
        }
        None
    };
    Some((start, end, mark.as_str().to_owned()))
}

pub(super) fn fragments(
    catalog: &Catalog,
    id: &str,
    file_id: &str,
    version_id: &str,
) -> Fallible<Vec<Fragment>> {
    let Some((item, revision, text)) = verified(catalog, id)? else {
        return Ok(Vec::new());
    };
    Ok(from_text(id, item, file_id, version_id, revision, &text))
}

pub(super) fn from_text(
    id: &str,
    item: &Item,
    file_id: &str,
    version_id: &str,
    revision: &str,
    text: &str,
) -> Vec<Fragment> {
    let source = Source::new(file_id, version_id, revision, text);
    // A single row may credit several inputs. Retain all names in the preview
    // and avoid choosing any one of them as the name of that row.
    let mut facts = BTreeMap::new();
    for fact in &item.facts {
        if fact.line > 0 && fact.line <= source.starts.len() {
            let label = facts.entry(fact.line).or_insert("");
            if let Some(name) = fact.label.as_deref() {
                if label.is_empty() {
                    *label = name
                } else if *label != name {
                    *label = "多处链接"
                }
            }
        }
    }
    let markdown = matches!(store::extension(Path::new(id)).as_str(), "md" | "markdown");
    source.extract(markdown, facts)
}

pub(super) fn excerpt(
    catalog: &Catalog,
    id: &str,
    file_id: &str,
    version_id: &str,
    spans: &[Span],
) -> Fallible<Fragment> {
    let (_, revision, text) = verified(catalog, id)?.ok_or("无可核对的摘录来源")?;
    Source::new(file_id, version_id, revision, &text).selection(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timed_record_is_anchored_in_the_text() {
        let row = "| 04:09.50 至 04:40 | [场景 V04](a.blend) |";
        let md = format!(
            "# 甲\r\n| 时间 | 工程 |\r\n| -- | -- |\r\n{row}\r\n## 乙\r\n```text\r\n00:10 至 00:30\r\n```\r\n"
        );
        let f = Source::new("f", "v", "r", &md).extract(true, BTreeMap::from([(4, "场景 V04")]));
        assert_eq!(f.iter().filter(|f| f.kind == "section").count(), 2);
        assert_eq!(f.iter().filter(|f| f.kind == "timed").count(), 1);
        let part = f.iter().find(|f| f.kind == "timed").unwrap();
        assert_eq!((part.start_ms, part.end_ms), (Some(249500), Some(280000)));
        assert_eq!(part.line, 4);
        assert_eq!(&md[part.start..part.end], row);
        assert!(part.title.contains("场景 V04"));
    }
    #[test]
    fn excerpt_keeps_only_selected_units() {
        let spans = [Span::new(0, 3), Span::new(4, 7)];
        let source = Source::new("f", "v", "r", "甲X乙");
        let part = source.selection(&spans).unwrap();
        assert_eq!(part.preview, "甲 … 乙");
        assert_ne!(part.id, source.selection(&[Span::new(0, 7)]).unwrap().id);
        assert_ne!(
            part.id,
            Source::new("f", "v", "new", "甲X乙")
                .selection(&spans)
                .unwrap()
                .id
        );
        assert!(source.selection(&[Span::new(1, 3)]).is_err());
        assert!(source.selection(&[Span::new(0, 9)]).is_err());
    }
    #[test]
    fn identity_includes_scope_and_byte_offsets() {
        let text = "甲\n甲";
        let rows = BTreeMap::from([(1, ""), (2, "")]);
        let make =
            |file, version| Source::new(file, version, "r", text).extract(false, rows.clone());
        let f = make("f", "v");
        assert_eq!(f.len(), 2);
        assert_ne!(f[0].id, f[1].id);
        assert_ne!(f[0].id, make("g", "v")[0].id);
        assert_ne!(f[0].id, make("f", "new")[0].id);
        assert_eq!(f[0].id, make("f", "v")[0].id);
        assert_eq!((f[1].line, f[1].start, f[1].end), (2, 4, 7));
    }
    #[test]
    fn time_limits() {
        assert_eq!(time_mark("01:00:01.001–01:00:02").unwrap().0, 3601001);
        assert!(time_mark("01:60:00 至 02:00:00").is_none());
        assert!(time_mark("03:02 至 03:01").is_none());
        assert!(time_mark("00:08 与 01:34").is_none());
    }
}

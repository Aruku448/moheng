//! Only promote linked material when its own clause supplies the relation.
//! A link to a document and an explanation of a third work are distinct facts.
use super::extract::{Fact, Kind, Merge, Target};
use moheng::images::percent_decode;
use pulldown_cmark::{Event, Options, Parser, Tag};
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

struct Link {
    range: Range<usize>,
    span: [usize; 2],
    path: String,
    label: String,
    anchor: Option<String>,
    image: bool,
}

impl Link {
    fn fact(&self, to: Target, kind: Kind, line: usize, quote: &str) -> Fact {
        let mut fact = Fact::new(Target::Local(self.path.clone()), to, kind, line, quote);
        fact.evidence_span = Some(self.span);
        fact.from_anchor = self.anchor.clone();
        if !self.label.is_empty() {
            fact.label = Some(self.label.clone());
        }
        fact
    }
}

static QUALIFIER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)未|没|不|否|无意|取消|撤回|废弃|停用|弃用|放弃|拒绝|避免|计划|拟|将|想|打算|准备|考虑|建议|应该|应当|可能|或许|希望|预期|预计|尝试|可选|可供|可以|待|若|假如|如果|据说|传闻|示例|举例|例如|吗|[?？]|~~|\b(not|never|no|may|might|will|could|would|should|if|plans?|planned|proposed|example|without)\b"
).unwrap()
});
static ACTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:采用|沿用|使用|选用|复用|取用|采纳|用了|\b(?:adopts?|adopted|uses?|used))(?:了)?[：: ]*$"
).unwrap()
});
static BASIS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:来源|依据|来自|基于|源自|出自|改编自|取材自|参考了|\b(?:source|based on|derived from|adapted from))[：: ]*$"
).unwrap()
});

fn direct_kind(link: &Link, before: &str, after: &str) -> Kind {
    if link.image {
        return Kind::Embed;
    }
    let before = before
        .rsplit(['。', '！', '；', ';', '|'])
        .next()
        .unwrap_or("")
        .trim();
    let after = after
        .split(['。', '！', '；', ';', '|'])
        .next()
        .unwrap_or("")
        .trim();
    if QUALIFIER.is_match(before) || QUALIFIER.is_match(after) {
        return Kind::Reference;
    }
    if ACTIVE.is_match(before) {
        return Kind::Adopted;
    }
    if BASIS.is_match(before) || matches!(link.label.as_str(), "创作依据" | "来源" | "原始素材")
    {
        return Kind::Basis;
    }
    Kind::Reference
}

// A shot table may name the input in a link, then explicitly repeat its
// version in the following sentence. Keep the complete timed row as proof.
fn repeats_version(label: &str, after: &str) -> bool {
    static VERSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\bV\d+(?:\.\d+)*\b").unwrap());
    let statement = after
        .trim_start_matches([' ', '。', '：'])
        .split(['。', '；', '|'])
        .next()
        .unwrap_or("");
    let mut versions = VERSION.find_iter(label);
    let Some(v) = versions.next() else {
        return false;
    };
    versions.next().is_none()
        && ["这一段", "本段", "该段", "此处"]
            .iter()
            .any(|s| statement.starts_with(s))
        && (statement.contains("沿用") || statement.contains("采用"))
        && !QUALIFIER.is_match(statement)
        && VERSION
            .find_iter(statement)
            .any(|m| m.as_str().eq_ignore_ascii_case(v.as_str()))
}

fn edition_prefix(s: &str) -> Option<u32> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:第?([〇一二三四五六七八九十0-9]{1,4})[版稿]|[Vv](\d{1,6}))").unwrap()
    });
    if s.starts_with("初版") || s.starts_with("初稿") {
        return Some(1);
    }
    let c = VERSION.captures(s)?;
    super::identity::ordinal(c.get(1).or_else(|| c.get(2))?.as_str())
}

// Only an explicit pair in the caption can give a dashed comparison.
// A multi-way contact sheet or a stray number is not a two-way comparison.
pub(super) fn comparison(label: &str) -> Option<(u32, u32)> {
    if QUALIFIER.is_match(label)
        || !(label.contains("对照")
            || label.contains("比较")
            || label.contains("对比")
            || (label.contains('左') && label.contains('右')))
    {
        return None;
    }
    static VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"初版|第?[〇一二三四五六七八九十0-9]{1,4}版|[Vv][0-9]{1,6}").unwrap()
    });
    let mut matches = VERSION.find_iter(label);
    let a = edition_prefix(matches.next()?.as_str())?;
    let b = edition_prefix(matches.next()?.as_str())?;
    (matches.next().is_none() && a != b).then_some((a.min(b), a.max(b)))
}

// Two separate predicates explicitly point at the authoring document here.
// Do not interpret "A uses B" or just two items in a list this way.
fn composite(before: &str, bridge: &str, tail: &str) -> Option<(String, Option<u32>)> {
    static BASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:本作|本版|新版|此版|这版|这一版|第?[〇一二三四五六七八九十0-9]+[版稿]|[Vv]\d+)?\s*以$").unwrap()
    });
    static SWAP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^为(?:底|底本|基础|基底|底稿)\s*[,，]\s*(?:只|仅)?(?:把|将)([^，,。；;？！|]{1,48}?)(?:换成|替换成|替换为|改用|改成)$").unwrap()
    });
    let before = before.rsplit(['。', '！', '；', ';', '|']).next()?.trim();
    if !BASE.is_match(before) || QUALIFIER.is_match(tail) {
        return None;
    }
    let captures = SWAP.captures(bridge.trim())?;
    let part = captures[1].trim();
    if part.is_empty() || QUALIFIER.is_match(part) {
        return None;
    }
    Some((part.to_owned(), edition_prefix(before)))
}

fn line_facts(links: &[Link], line: usize, quote: &str, out: &mut Vec<Fact>) {
    let mut i = 0;
    while i < links.len() {
        let first = &links[i];
        let start = if i == 0 { 0 } else { links[i - 1].range.end };
        let end = links.get(i + 1).map_or(quote.len(), |l| l.range.start);
        let before = quote.get(start..first.range.start).unwrap_or("");
        let after = quote.get(first.range.end..end).unwrap_or("");
        if let Some(second) = links.get(i + 1)
            && !first.image
            && !second.image
            && !QUALIFIER.is_match(before)
        {
            let next = links.get(i + 2).map_or(quote.len(), |l| l.range.start);
            let tail = quote
                .get(second.range.end..next)
                .unwrap_or("")
                .split(['。', '；', '|'])
                .next()
                .unwrap_or("")
                .trim();
            let verb = after.trim().trim_start_matches(['已', '经']).trim();
            if first.path != second.path
                && let Some((part, result)) = composite(before, after, tail)
            {
                let mut base = first.fact(Target::Here, Kind::Basis, line, quote);
                let mut component = second.fact(Target::Here, Kind::Adopted, line, quote);
                base.contribution = Some("底本".to_owned());
                component.contribution = Some(part);
                for (fact, link) in [(&mut base, first), (&mut component, second)] {
                    fact.merge = Some(Merge {
                        start: first.span[0],
                        source: edition_prefix(&link.label),
                        result,
                    });
                }
                out.extend([base, component]);
                i += 2;
                continue;
            }
            let relation = if QUALIFIER.is_match(tail) || QUALIFIER.is_match(after) {
                None
            } else if matches!(verb, "被" | "由")
                && ["采用", "沿用", "使用", "复用"]
                    .iter()
                    .any(|s| tail.starts_with(s))
            {
                Some((first, second, Kind::Adopted))
            } else if ACTIVE.find(verb).is_some_and(|m| m.start() == 0) {
                Some((second, first, Kind::Adopted))
            } else if BASIS.find(verb).is_some_and(|m| m.start() == 0) {
                Some((second, first, Kind::Basis))
            } else {
                None
            };
            if let Some((source, product, kind)) = relation {
                let mut fact = source.fact(Target::Local(product.path.clone()), kind, line, quote);
                fact.to_anchor = product.anchor.clone();
                fact.evidence_span = Some([first.span[0], second.span[1]]);
                out.push(fact);
                i += 2;
                continue;
            }
        }
        let kind = if links.len() == 1
            && !first.image
            && !QUALIFIER.is_match(before)
            && repeats_version(&first.label, after)
        {
            Kind::Adopted
        } else if i > 0 && !first.image && !before.contains(['。', '；', ';', '|', '！']) {
            // An unresolved two-link clause must not fall back to attributing
            // its second link to the reporting document.
            Kind::Reference
        } else {
            direct_kind(first, before, after)
        };
        out.push(first.fact(Target::Here, kind, line, quote));
        i += 1;
    }
}

// Edition notes sometimes attribute a specific design decision in prose
// without a link. Require a named part and an affirmative predicate, in
// ordinary prose. Neither an ordinal nor "looks the same" proves reuse.
fn attributed_parts(text: &str, out: &mut Vec<Fact>) {
    if !text.contains("沿用") && !text.contains("恢复") {
        return;
    }
    static PART: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^\s*(?:[-+*]\s+)?|[。；]\s*)(?:\*\*(?P<bold>[\p{Han}A-Za-z、]{1,20})\*\*|(?P<list>[\p{Han}]{2,8}、[\p{Han}]{2,8}))\s*(?P<claim>沿用|逐格恢复|恢复)\s*(?P<version>初版|第?[〇一二三四五六七八九十0-9]{1,4}版)(?:的|[。，；]|$)").unwrap()
    });
    let mut prose = Vec::new();
    let mut exclude = 0;
    for (ev, span) in Parser::new(text).into_offset_iter() {
        match ev {
            Event::Start(
                Tag::CodeBlock(_)
                | Tag::BlockQuote(_)
                | Tag::Link { .. }
                | Tag::Image { .. }
                | Tag::Heading { .. },
            ) => exclude += 1,
            Event::End(
                pulldown_cmark::TagEnd::CodeBlock
                | pulldown_cmark::TagEnd::BlockQuote(_)
                | pulldown_cmark::TagEnd::Link
                | pulldown_cmark::TagEnd::Image
                | pulldown_cmark::TagEnd::Heading(_),
            ) => exclude -= 1,
            Event::Text(_) if exclude == 0 => prose.push(span),
            _ => {}
        }
    }
    let mut offset = 0;
    for (line, raw) in text.split_inclusive('\n').enumerate() {
        let quote = raw.trim_end_matches(['\n', '\r']);
        let start = offset;
        offset += raw.len();
        if !quote.contains("沿用") && !quote.contains("恢复") {
            continue;
        }
        for cap in PART.captures_iter(quote) {
            let part = cap.name("bold").or_else(|| cap.name("list")).unwrap();
            let version = cap.name("version").unwrap();
            let end = quote[version.end()..]
                .split(['。', '；'])
                .next()
                .unwrap_or("");
            let lo = start + cap.name("claim").unwrap().start();
            let hi = start + version.end();
            let range = prose.partition_point(|r| r.end <= lo);
            if !prose
                .get(range)
                .is_some_and(|r| r.start <= lo && hi <= r.end)
                || QUALIFIER.is_match(part.as_str())
                || QUALIFIER.is_match(end)
            {
                continue;
            }
            let number = version
                .as_str()
                .trim_start_matches('第')
                .trim_end_matches('版');
            let ordinal = if number == "初" {
                Some(1)
            } else {
                super::identity::ordinal(number)
            };
            let Some(n) = ordinal else { continue };
            let mut fact = Fact::new(Target::Here, Target::Here, Kind::Adopted, line + 1, quote);
            fact.contribution = Some(part.as_str().to_owned());
            fact.label = Some(version.as_str().to_owned());
            fact.from_edition = Some(n);
            fact.evidence_span = Some([lo, hi]);
            out.push(fact);
        }
    }
}

pub(super) fn facts(text: &str) -> Vec<Fact> {
    let mut out = Vec::new();
    let mut links = vec![];
    let mut current = 0;
    let mut line_no = 1;
    let mut line = text.lines().next().unwrap_or("");
    for (event, range) in Parser::new_ext(text, Options::ENABLE_TABLES).into_offset_iter() {
        let (raw, image) = match event {
            Event::Start(Tag::Link { dest_url, .. }) => (dest_url, false),
            Event::Start(Tag::Image { dest_url, .. }) => (dest_url, true),
            _ => continue,
        };
        let raw = raw.strip_prefix("file://").unwrap_or(&raw);
        let path = raw.split(['#', '?']).next().unwrap_or("");
        if path.is_empty()
            || path.starts_with("//")
            || path.split('/').next().unwrap_or("").contains(':')
        {
            continue;
        }
        if range.start >= current + line.len() {
            line_facts(&links, line_no, line, &mut out);
            links.clear();
            let prefix = &text[current..range.start];
            line_no += prefix.bytes().filter(|b| *b == b'\n').count();
            current += prefix.rfind('\n').map_or(0, |p| p + 1);
            line = text[current..].lines().next().unwrap_or("");
        }
        let anchor = raw
            .split_once('#')
            .map(|(_, a)| percent_decode(a))
            .filter(|a| !a.is_empty());
        let raw = &text[range.clone()];
        let label = raw
            .trim_start_matches('!')
            .strip_prefix('[')
            .and_then(|s| s.split_once(']'))
            .map_or("", |(s, _)| s)
            .trim();
        links.push(Link {
            span: [range.start, range.end],
            range: (range.start - current)..(range.end - current).min(line.len()),
            path: percent_decode(path),
            anchor,
            label: label.to_owned(),
            image,
        });
    }
    line_facts(&links, line_no, line, &mut out);
    attributed_parts(text, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local(path: &str) -> Target {
        Target::Local(path.into())
    }

    #[test]
    fn adoption_in_a_timed_row_must_repeat_the_linked_version() {
        let row =
            "| 00:04.20 至 00:13 | [场景 V03](</tmp/work/场景 v03.blend>)。本段沿用双语 V03。 |";
        let md = format!("# 试映\n\n| 时间 | 说明 |\n| --- | --- |\n{row}\n");
        let claims = facts(&md);
        assert_eq!(claims.len(), 1);
        let f = &claims[0];
        assert_eq!(f.line, 5);
        assert_eq!(f.quote, row);
        assert_eq!(f.kind, Kind::Adopted);
        assert_eq!(f.label.as_deref(), Some("场景 V03"));
        assert_eq!(f.from, local("/tmp/work/场景 v03.blend"));
        assert_eq!(f.to, Target::Here);
        assert_eq!(
            facts(&md.replace("双语 V03", "双语 V02"))[0].kind,
            Kind::Reference
        );
    }
    #[test]
    fn records_the_direction_of_adoption_in_a_third_document() {
        for text in [
            "[成片](b.mp4)采用了[分镜](a.blend)",
            "[分镜](a.blend) 被 [成片](b.mp4) 采用。",
        ] {
            let rows = facts(text);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].kind, Kind::Adopted);
            assert_eq!(rows[0].from, local("a.blend"));
            assert_eq!(rows[0].to, local("b.mp4"));
        }
    }
    #[test]
    fn intentions_and_mentions_are_not_adoption() {
        for line in [
            "目录：[原文](a.md)",
            "若采用[草稿](a.md)，就需要重排。",
            "计划采用[原文](a.md)",
            "未采用[原文](a.md)",
            "采用了[原文](a.md)吗？",
            "假如[成片](b.mp4)采用[分镜](a.blend)",
            "[分镜](a.blend)被[成片](b.mp4)采用？",
            "[片段](v.mp4)。故事沿用另一份材料。",
        ] {
            let rows = facts(line);
            assert!(
                !rows.is_empty() && rows.iter().all(|f| f.kind == Kind::Reference),
                "{line}: {rows:?}"
            );
        }
    }
    #[test]
    fn markdown_events_keep_local_evidence_and_skip_code_and_network_links() {
        let md = "采用了[素材](a.mp4)\r\n\r\n创作依据：[底稿][a]\n\n[a]: b%20c.md#第二章\n\n![封面](image.png)\n\n`采用[x](y)`\n\n```\n采用[x](y)\n```\n\n[远程](https://example.org)\n";
        let rows = facts(md);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, Kind::Adopted);
        assert_eq!(rows[1].kind, Kind::Basis);
        assert_eq!(rows[1].line, 3);
        assert_eq!(rows[1].from, local("b c.md"));
        assert_eq!(rows[2].kind, Kind::Embed);
    }
}

//! Descriptive hints for a card. These never create a link, a version or
//! a verdict about an experiment. Only the selected carrier can supply text.
use super::{
    Catalog, Fallible, Media, MediaKind, Proof, Work,
    extract::{Kind, Target},
    fragment::Fragment,
    graph,
    identity::Identity,
    printable, store,
};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
pub struct Discovery {
    // A reference for display only. It cannot become this file's media action.
    #[serde(skip)]
    pub illustrations: Vec<Illustration>,
    pub role: &'static str,
    pub title: String,
    pub preview: String,
    pub line: Option<usize>,
    pub proof: Option<String>,
    pub reason: String,
    pub attempt: bool,
    // A citation describes an absent object. Never offer it as the object's
    // own preview or give it a view-* key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub citation: Option<Citation>,
}

#[derive(Serialize)]
pub struct Citation {
    pub note: String,
    pub key: String,
}

pub(super) fn citation(e: &super::graph::Evidence) -> Option<Citation> {
    if e.truncated
        || !matches!(
            store::extension(Path::new(&e.file)).as_str(),
            "md" | "markdown"
        )
    {
        return None;
    }
    let note = prose(&e.quote).trim_matches([' ', '|']).replace('|', "·");
    (note.chars().count() >= 6 && !note.contains("](")).then(|| Citation {
        note: printable(&note.chars().take(160).collect::<String>()),
        key: e.key.clone(),
    })
}

// Match whole English words ("contest" isn't a test). Ignore the project and
// parent directory names so a folder name doesn't label everything below it.
fn cue(s: &str, words: &'static str) -> Option<&'static str> {
    words.split_whitespace().find(|&word| {
        if word.is_ascii() {
            s.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|token| token.eq_ignore_ascii_case(word))
        } else {
            s.contains(word)
        }
    })
}

const EXPERIMENTS: &str = "实验 试验 检验 试镜 试作 样片 对照测试 原型 experiment experiments trial prototype benchmark test";
const ATTEMPTS: &str = "草案 草图 样稿 初稿 试拍 试制 试录 排练 尝试 废稿 放弃 失败 未采用 撤回 负面结果 draft sketch demo rehearsal attempt failed abandoned rejected";

fn classify(category: &'static str, name: &str, text: &str) -> (&'static str, String, bool) {
    let attempt = cue(name, ATTEMPTS).or_else(|| cue(name, EXPERIMENTS));
    if matches!(category, "文稿" | "分镜稿" | "试听记录" | "试映记录") {
        for (role, terms) in [
            (
                "回顾",
                "回顾 复盘 手记 旁批 批读 审读 创作记录 retrospective review",
            ),
            ("试映记录", "试映 试播 screening"),
            ("试听记录", "试听 试音 audition"),
            ("分镜", "分镜 镜表 storyboard"),
            ("演出本", "演出本 剧本 演出脚本 screenplay"),
            ("诗译", "诗译 译诗 诗歌翻译"),
            ("实验", EXPERIMENTS),
            (
                "设计",
                "设计 方案 构想 草案 规划 运镜 排练 design concept sketch",
            ),
            (
                "来源",
                "底本 原件 原稿 来源 考据 校勘 扫图 先例 provenance sources",
            ),
            ("数据", "测量 数据集 measurements dataset"),
            ("索引", "交接 目录 索引 导航 入口 index handover"),
        ] {
            if let Some(word) = cue(name, terms) {
                return (
                    role,
                    format!("题名或标注含「{word}」"),
                    attempt.is_some() || matches!(role, "试映记录" | "试听记录"),
                );
            }
        }
    }
    if category == "文稿" {
        let sections = head(text, true)
            .filter_map(|(_, s)| s.strip_prefix("##"))
            .filter(|s| !s.contains("]("))
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(word) = cue(
            &sections,
            "检验 负面结果 实验结果 试验结果 测试结果 experiments benchmarks",
        ) {
            return ("实验", format!("章节含「{word}」"), true);
        }
        if cue(&sections, "结果 results").is_some()
            && head(text, true)
                .any(|(_, s)| !s.contains("](") && cue(s, "实验 试验 experiment").is_some())
        {
            return ("实验", "含实验说明及结果小节".into(), true);
        }
        if cue(name, "readme").is_some() {
            return ("索引", "项目或目录说明".into(), attempt.is_some());
        }
    }
    let role = if category == "分镜稿" {
        "分镜"
    } else {
        category
    };
    let reason = attempt.map_or_else(
        || format!("文件类型或标注 · {role}"),
        |w| format!("题名或标注含「{w}」"),
    );
    (role, reason, attempt.is_some())
}

// Keep visible inline text, never a Markdown destination. Navigation with
// no prose of its own is a poor excerpt (and often references other works).
fn prose(line: &str) -> String {
    let (mut linked, mut body) = (false, false);
    let mut out = String::new();
    for event in Parser::new(line) {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => linked = true,
            Event::End(TagEnd::Link | TagEnd::Image) => linked = false,
            Event::Text(s) | Event::Code(s) => {
                body |= !linked && s.chars().any(char::is_alphanumeric);
                out.push_str(&s);
            }
            _ => {}
        }
    }
    if body { out } else { String::new() }
}

const HEAD: usize = 96;
fn head(text: &str, markdown: bool) -> impl Iterator<Item = (usize, &str)> {
    let mut block = None;
    let lines = text
        .lines()
        .take(HEAD)
        .enumerate()
        .filter(|(_, s)| !s.is_empty() && s.len() <= 4096)
        .map(|(i, s)| (i + 1, s.trim()));
    let frontmatter = if markdown && lines.clone().next() == Some((1, "---")) {
        lines
            .clone()
            .skip(1)
            .find(|(_, s)| matches!(*s, "---" | "..."))
            .map_or(0, |(n, _)| n)
    } else {
        0
    };
    lines.filter(move |(n, s)| {
        if *n <= frontmatter || s.is_empty() {
            return false;
        }
        if !markdown {
            return true;
        }
        if let Some(end) = block {
            if s.starts_with(end) {
                block = None;
            }
            return false;
        }
        block = ["```", "~~~"].into_iter().find(|m| s.starts_with(m));
        if *s == "$$" {
            block = Some("$$");
        }
        block.is_none()
    })
}

// Prefer a creative intention or an observed outcome over a build command,
// warning, table heading or front matter. Ties keep the earliest line.
fn prose_rank(n: usize, line: &str, value: &str, results: bool) -> u8 {
    if line.starts_with('#') {
        return 1;
    }
    if line.starts_with('|')
        || line.contains('`')
        || (n <= 4 && line.contains(['·', '／']))
        || (line.starts_with('*') && line.ends_with('*') && !line.starts_with("**"))
        || cue(
            value,
            "工作目录 临时目录 本目录 本机 运行命令 执行命令 重写",
        )
        .is_some()
    {
        return 2;
    }
    const OUTCOME: &str = "决定放弃 没有确认 停止尝试 失败原因 暂停原因 未采用 未合入 已撤回 观察到 abandoned rejected";
    if cue(value, OUTCOME).is_some()
        || (results && value.contains(['%', '％']) && value.contains(['。', '.']))
    {
        return 7;
    }
    if (n <= 16
        && [
            "我想",
            "我们想",
            "我希望",
            "想让",
            "目标是",
            "「",
            "“",
            "I want",
            "We want",
        ]
        .iter()
        .any(|s| value.starts_with(s)))
        || (results && (value.contains(['%', '％']) || value.chars().count() >= 12))
    {
        return 6;
    }
    if n <= 32 && value.contains(['%', '％']) && value.contains(['。', '.']) {
        return 5;
    }
    if line.starts_with('[') || value.chars().count() < 8 {
        return 3;
    }
    4
}

fn excerpt(text: &str, ext: &str) -> Option<(usize, String)> {
    let mut best = None;
    let mut score = 0;
    let mut results = false;
    for (n, line) in head(text, matches!(ext, "md" | "markdown")) {
        let mut value = line.to_owned();
        let rank = match ext {
            "md" | "markdown" => {
                if line.starts_with('#') {
                    results = cue(
                        line,
                        "结果 观察 差异 结论 读表 测试 observations results findings",
                    )
                    .is_some();
                }
                value = prose(line);
                if value.trim().is_empty()
                    || value
                        .split_whitespace()
                        .any(|s| s.starts_with('/') && s[1..].contains('/'))
                {
                    continue;
                }
                prose_rank(n, line, &value, results)
            }
            "txt" | "toml" | "csv" => 7,
            _ => {
                if line.starts_with("#!") || line.starts_with("#[") || line.starts_with("set -") {
                    continue;
                }
                if [
                    "def ",
                    "fn ",
                    "pub fn ",
                    "class ",
                    "struct ",
                    "function ",
                    "\"\"\"",
                    "//! ",
                    "/// ",
                ]
                .iter()
                .any(|s| line.starts_with(s))
                {
                    7
                } else if line.starts_with('#')
                    || line.starts_with("//")
                    || line.starts_with("exec ")
                {
                    3
                } else {
                    1
                }
            }
        };
        if rank > score {
            score = rank;
            best = Some((n, printable(&value.chars().take(160).collect::<String>())));
            if rank == 7 {
                break;
            }
        }
    }
    best
}

fn read(c: &Catalog, file: &str, version: &str, remaining: &mut u64) -> Fallible<String> {
    if c.items.get(file).and_then(|i| i.hash.as_deref()) != Some(version) {
        return Err("原文版本已变化，请重新查询".into());
    }
    c.asset(file)
        .ok_or("原文未收录")?
        .read_verified(version, remaining)
}

pub(super) fn read_verified(c: &Catalog, file: &str, version: &str) -> Fallible<String> {
    let mut budget = store::MAX;
    read(c, file, version, &mut budget)
}

fn key(file: &str, version: &str, line: usize) -> String {
    format!("view-{line}-{}", graph::proof_id(file, version, line))
}

pub(super) fn preview_proof(c: &Catalog, id: &str) -> Fallible<Proof> {
    let line = id
        .strip_prefix("view-")
        .and_then(|s| s.split_once('-'))
        .and_then(|(n, _)| n.parse::<usize>().ok())
        .filter(|n| (1..=HEAD).contains(n))
        .ok_or("原文编号无效")?;
    for (file, item) in &c.items {
        let Some(version) = &item.hash else { continue };
        if id != key(file, version, line) {
            continue;
        }
        let text = read_verified(c, file, version)?;
        if excerpt(&text, &store::extension(Path::new(file))).map(|p| p.0) != Some(line) {
            return Err("摘录行不匹配，请重新查询".into());
        }
        let lines = text
            .lines()
            .enumerate()
            .take(line + 3)
            .filter(|(i, _)| (i + 1).abs_diff(line) <= 3)
            .map(|(i, s)| (i + 1, s.to_owned()))
            .collect();
        return Ok(Proof {
            markdown: c.markdown(file),
            contribution: None,
            file: file.clone(),
            version: version.clone(),
            line,
            lines,
        });
    }
    Err("原文编号不存在或版本已变化，请重新查询".into())
}

pub struct Illustration {
    pub media: Media,
    pub line: usize,
}

// Use exactly the resolver used for evidence, including ambiguity on old paths.
// Only an embed inside this file (and this selected range) qualifies. Do not
// look for similar titles, a cover in a parent folder or remote image URLs.
fn illustrations(
    c: &Catalog,
    resolver: &graph::Resolver,
    file: &str,
    selected: Option<&Fragment>,
) -> Vec<Illustration> {
    let mut result = Vec::new();
    let Some(item) = c.items.get(file) else {
        return result;
    };
    for fact in &item.facts {
        if fact.kind != Kind::Embed || fact.to != Target::Here {
            continue;
        }
        if let Some(f) = selected
            && !fact
                .evidence_span
                .is_some_and(|[start, end]| f.spans.iter().any(|&[a, b]| start < b && end > a))
        {
            continue;
        }
        let path = resolver.resolve(file, &fact.from, fact.label.as_deref());
        if matches!(path.status, "文件" | "原路径已移动")
            && let Some(media) = Media::at(c, &path.id)
            && media.kind == MediaKind::Image
            && !result
                .iter()
                .any(|a: &Illustration| a.media.file_id == media.file_id)
        {
            result.push(Illustration {
                media,
                line: fact.line,
            });
            if result.len() == 3 {
                break;
            }
        }
    }
    result
}

pub(super) struct Budget<'a> {
    bytes: u64,
    left: usize,
    resolver: graph::Resolver<'a>,
}

impl<'a> Budget<'a> {
    pub(super) fn new(c: &'a Catalog, bytes: u64, left: usize) -> Self {
        Self {
            bytes,
            left,
            resolver: graph::Resolver::new(c),
        }
    }
    pub(super) fn card(
        &mut self,
        c: &Catalog,
        id: &Identity,
        caption: &str,
        category: &'static str,
        selected: Option<&Fragment>,
    ) -> Discovery {
        let file = &id.path;
        let item = c.items.get(file);
        let ext = store::extension(Path::new(file));
        let version = id.revision.as_deref();
        let text = version
            .filter(|_| self.left > 0 && self.bytes > 0)
            .and_then(|v| {
                self.left -= 1;
                read(c, file, v, &mut self.bytes).ok()
            });
        let title = &id.work_title;
        let mut hints = format!(
            "{title} {} {}",
            caption,
            file.rsplit('/').next().unwrap_or(file)
        );
        if let Some(sub) = item
            .and_then(|i| i.subtitle.as_deref())
            .filter(|s| !s.contains("](") && !s.contains(['。', '！', '？']))
        {
            hints.push(' ');
            hints.push_str(sub);
        }
        let category = match ext.as_str() {
            "csv" | "json" | "toml" => "数据",
            _ => category,
        };
        let (role, mut reason, mut attempt) =
            classify(category, &hints, text.as_deref().unwrap_or(""));
        let sample = text.as_deref().and_then(|t| excerpt(t, &ext));
        if !attempt
            && let Some((n, value)) = &sample
            && let Some(word) = cue(
                value,
                "本次尝试 决定放弃 最终放弃 已撤回 停止尝试 失败原因 未合入 未采用",
            )
        {
            attempt = true;
            reason = format!("第 {n} 行含「{word}」");
        }
        if id.status != "文件" {
            reason = format!("{} · {reason}", id.status);
        }
        let line = sample.as_ref().map(|p| p.0);
        Discovery {
            illustrations: if text.is_some() && matches!(ext.as_str(), "md" | "markdown") {
                illustrations(c, &self.resolver, file, selected)
            } else {
                vec![]
            },
            citation: None,
            role,
            title: printable(title),
            attempt,
            reason,
            line,
            preview: sample.map(|p| p.1).unwrap_or_default(),
            proof: line.zip(version).map(|(n, v)| key(file, v, n)),
        }
    }
}

pub(super) fn discover(c: &Catalog, works: &[Work]) -> Vec<Discovery> {
    let mut budget = Budget::new(c, 16 * 1024 * 1024, 256);
    works
        .iter()
        .map(|w| budget.card(c, &w.identity, &w.caption, w.category, None))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_do_not_promote_media_or_unrelated_links_to_experiments() {
        assert_eq!(classify("影像", "试映.mp4", "").0, "影像");
        assert_eq!(classify("文稿", "诗译第三稿试听", "").0, "试听记录");
        assert_eq!(classify("文稿", "Summer Storyboard", "").0, "分镜");
        assert!(!classify("文稿", "contest.md", "[实验](experiment.md)").2);
        assert!(!classify("文稿", "Article", "```md\n## 实验结果\n```").2);
        assert!(classify("代码", "abandoned-idea.rs", "").2);
        let doc = "# Light\n\nOur experiment used two lamps.\n## Results\nThe shadows doubled.";
        let (role, _, attempt) = classify("文稿", "Light", doc);
        assert_eq!(role, "实验");
        assert!(attempt);
    }

    #[test]
    fn original_line_survives_markdown_and_navigation() {
        let doc = "# 风\r\n\r\n[跳转](other.md)\r\n![封面](image.png)\r\n\r\n我想让**秋风**吹过[窗台](outside)。";
        assert_eq!(excerpt(doc, "md"), Some((6, "我想让秋风吹过窗台。".into())));
        assert_eq!(excerpt("[跳转](other.md)", "md"), None);
        assert_ne!(key("A/wind.md", "v1", 6), key("A/wind.md", "v2", 6));
    }

    #[test]
    fn observations_outrank_commands_and_header_rows() {
        let doc =
            "# Exposure test\n\n运行 `test`\n## 结果\n|光圈|亮度|\n亮度提高 20%，但边缘过曝。";
        assert_eq!(excerpt(doc, "md").unwrap().0, 6);
        assert_eq!(excerpt("use std::env;\nfn render() {", "rs").unwrap().0, 2);
        assert_eq!(
            excerpt(&format!("{}outside", "\n".repeat(HEAD)), "md"),
            None
        );
    }
}

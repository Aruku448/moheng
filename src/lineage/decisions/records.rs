//! Proof IDs pin the catalog file identity, full text digest and physical line.
//! A line is reread from the verified descriptor, never from a summary.
use super::*;
use crate::lineage::discovery;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use std::{collections::BTreeMap, io::Read, sync::LazyLock};

#[derive(Serialize, Clone)]
pub(crate) struct Source {
    pub file: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub version: String,
    pub proof: String,
}
pub(super) struct Document {
    pub(super) file: String,
    file_id: String,
    version: String,
    pub(super) text: String,
    rows: std::cell::OnceCell<BTreeMap<usize, Row>>,
}

fn key(file_id: &str, version: &str, line: usize) -> String {
    format!(
        "decision-{line}-{}-{version}",
        graph::proof_id(file_id, version, line)
    )
}

impl Document {
    pub(super) fn read(c: &Catalog, file: &str) -> Fallible<Self> {
        let item = c.items.get(file).ok_or("没有可核对的文字记录")?;
        let (text, version) = if let Some(hash) = item.hash.as_ref() {
            (discovery::read_verified(c, file, hash)?, hash.clone())
        } else {
            // HTML/JSON are inert assets. Only an explicit review may read them.
            if !matches!(store::extension(Path::new(file)).as_str(), "html" | "json") {
                return Err("不支持此类记录".into());
            }
            let asset = c.asset(file).ok_or("原件不在项目内")?;
            let reader = asset.open()?;
            const MAX: u64 = 2 * 1024 * 1024;
            if reader.metadata()?.len() > MAX {
                return Err("记录超过核对上限".into());
            }
            let mut text = String::new();
            reader.take(MAX + 1).read_to_string(&mut text)?;
            if text.len() > MAX as usize || text.contains('\0') {
                return Err("记录不是有效文本".into());
            }
            asset.open()?;
            let version = blake3::hash(text.as_bytes()).to_hex().to_string();
            (text, version)
        };
        Ok(Self {
            file: file.to_owned(),
            file_id: identity::file_id(c, file),
            version,
            text,
            rows: Default::default(),
        })
    }
    pub(super) fn source(&self, line: usize) -> Source {
        Source {
            file: self.file.clone(),
            line,
            section: None,
            version: self.version.clone(),
            proof: key(&self.file_id, &self.version, line),
        }
    }

    fn rows(&self) -> &BTreeMap<usize, Row> {
        self.rows.get_or_init(|| visible(&self.text))
    }

    // Keep destinations inert, even for web references. The action always
    // opens the line of the local note which actually cited the source.
    pub(super) fn references(&self) -> impl Iterator<Item = Trace> + '_ {
        self.rows()
            .iter()
            .filter(|(_, row)| !row.ignore && !row.references.is_empty())
            .map(|(&line, row)| Trace {
                label: row.references.join(" · "),
                source: self.source(line),
            })
    }
}

pub(in crate::lineage) fn proof(c: &Catalog, id: &str) -> Fallible<Proof> {
    let line = id
        .strip_prefix("decision-")
        .and_then(|s| s.split_once('-'))
        .and_then(|(s, _)| s.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .ok_or("取舍依据编号无效")?;
    let version = id
        .rsplit('-')
        .next()
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("取舍依据版本无效")?;
    let mut matches = c.items.iter().filter(|(file, item)| {
        if item.hash.as_deref().is_some_and(|hash| hash != version) {
            return false;
        }
        matches!(
            store::extension(Path::new(file)).as_str(),
            "md" | "markdown" | "html" | "json" | "py"
        ) && key(&identity::file_id(c, file), version, line) == id
    });
    let (file, _) = matches
        .next()
        .ok_or("记录已变化或移出范围，请重新查看创作取舍")?;
    if matches.next().is_some() {
        return Err("原文位置不唯一".into());
    }
    let doc = Document::read(c, file)?;
    if doc.version != version {
        return Err("记录已变化，请重新查看创作取舍".into());
    }
    let lines: Vec<_> = doc
        .text
        .lines()
        .enumerate()
        .filter(|(i, _)| (i + 1).abs_diff(line) <= 3)
        .map(|(i, t)| (i + 1, t.to_owned()))
        .collect();
    if !lines.iter().any(|(n, _)| *n == line) {
        return Err("原文行不存在".into());
    }
    Ok(Proof {
        markdown: c.markdown(file),
        file: file.clone(),
        version: doc.version,
        line,
        contribution: None,
        lines,
    })
}

// Associate sentences with *physical* source lines, never with positions in
// rendered Markdown. Keep visible link labels, not destinations or image alt.
// Don't splice around deletions, inline HTML, quotes or code.
#[derive(Default)]
struct Row {
    heading: usize,
    text: String,
    ignore: bool,
    linked: bool,
    references: Vec<String>,
}

fn visible(text: &str) -> BTreeMap<usize, Row> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(n, _)| n + 1));
    let mut rows = BTreeMap::<usize, Row>::new();
    let mut ignored = 0;
    let mut link = None;
    for (event, span) in
        Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH)
            .into_offset_iter()
    {
        let n = starts.partition_point(|&v| v <= span.start);
        if ignored == 0 && matches!(&event, Event::Start(Tag::Image { .. } | Tag::Link { .. })) {
            rows.entry(n).or_default().linked = true;
        }
        match event {
            Event::Start(
                Tag::CodeBlock(_)
                | Tag::BlockQuote(_)
                | Tag::Table(_)
                | Tag::Image { .. }
                | Tag::HtmlBlock,
            ) => ignored += 1,
            Event::End(
                TagEnd::CodeBlock
                | TagEnd::BlockQuote(_)
                | TagEnd::Table
                | TagEnd::Image
                | TagEnd::HtmlBlock,
            ) => ignored -= 1,
            _ if ignored > 0 => (),
            Event::Start(Tag::Link { dest_url, .. }) => {
                if dest_url.starts_with("https://")
                    || dest_url.starts_with("http://")
                    || dest_url.ends_with(".txt")
                    || dest_url.ends_with(".csv")
                {
                    link = Some((n, rows.entry(n).or_default().text.len()));
                }
            }
            Event::End(TagEnd::Link) => {
                if let Some((start, offset)) = link.take()
                    && start == n
                {
                    let row = rows.entry(n).or_default();
                    let label = row.text[offset..].trim();
                    if !label.is_empty()
                        && label.chars().count() <= 45
                        && !label.contains("://")
                        && row.references.len() < 5
                    {
                        row.references.push(label.to_owned());
                    }
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                rows.entry(n).or_default().heading = level as usize
            }
            Event::Start(Tag::Strikethrough) | Event::Code(_) | Event::InlineHtml(_) => {
                for number in n..=starts.partition_point(|&v| v < span.end) {
                    rows.entry(number).or_default().ignore = true;
                }
            }
            Event::Text(t) => rows.entry(n).or_default().text.push_str(&t),
            _ => (),
        }
    }
    rows
}

fn ai(s: &str) -> bool {
    static MARKER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)(?:^|[^a-z])(?:AI|LLM|GPT|ChatGPT|Codex|Claude|Gemini|agent|assistant|人工智能|大模型|模型|助手|机器人)[\s_-]*(?:辅助|的|给出的|提供的)?\s*(?:解读|推测|分析|意见|建议|猜测|推断|生成|回答|判断|总结|结论|点评|解答|认为|草稿|假设|回复|推理|[:：]|$)"
    ).unwrap()
    });
    MARKER.is_match(s)
}

fn has(text: &str, terms: &[&str]) -> bool {
    terms.iter().any(|s| text.contains(s))
}

// A weaker nested label cannot turn an attributed machine answer into a
// human choice. A heading "file facts" alone doesn't verify a measurement.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Attribution {
    #[default]
    Project,
    Reported,
    Tentative,
    Machine,
}
fn attribution(label: &str) -> Attribution {
    if ai(label) {
        Attribution::Machine
    } else if has(
        label,
        &[
            "待确认",
            "尚未确认",
            "未决定",
            "未定稿",
            "假设",
            "推测",
            "猜测",
            "建议",
            "候选方案",
            "待核实",
            "尚未决定",
        ],
    ) {
        Attribution::Tentative
    } else if has(
        label,
        &["文件事实", "实测数据", "测试数据", "核验数据", "文件清单"],
    ) {
        Attribution::Reported
    } else {
        Attribution::Project
    }
}
fn classify(text: &str, origin: Attribution) -> Option<(Origin, Kind)> {
    if origin == Attribution::Machine {
        return Some((Origin::Ai, Kind::Interpretation));
    }
    if origin == Attribution::Tentative
        || has(
            text,
            &[
                "没决定",
                "没有决定",
                "尚未决定",
                "未决定",
                "尚未确认",
                "无法判断",
                "未作决定",
            ],
        )
    {
        return Some((Origin::Uncertain, Kind::Interpretation));
    }
    if origin == Attribution::Reported {
        return Some((Origin::Record, Kind::Reported));
    }
    if has(
        text,
        &[
            "未找到",
            "没有证据",
            "暂无证据",
            "不能证明",
            "无法确认",
            "仍待",
            "待验证",
            "尚未",
            "未验证",
            "仍需验证",
            "未覆盖",
            "仅供",
            "仅适用",
            "不能拿来",
        ],
    ) {
        return Some((Origin::Record, Kind::Limit));
    }
    if has(
        text,
        &[
            "推测",
            "推断",
            "猜测",
            "可能",
            "或许",
            "也许",
            "如果",
            "假如",
            "计划",
            "打算",
            "希望",
            "准备",
            "考虑",
            "预计",
            "似乎",
            "应该",
            "建议",
            "拟采用",
            "假设",
            "未决定",
            "待定",
            "？",
            "?",
        ],
    ) {
        return Some((Origin::Uncertain, Kind::Interpretation));
    }
    if has(
        text,
        &[
            "代价",
            "损失",
            "牺牲",
            "失去了",
            "缺点",
            "让步",
            "妥协",
            "接受了",
            "就接受",
            "只能",
            "仍会",
            "挡住",
            "遮住",
            "偏浅",
            "仍然偏",
            "弊端",
        ],
    ) {
        return Some((Origin::Author, Kind::Cost));
    }
    if has(
        text,
        &[
            "找回了",
            "比起",
            "相比之下",
            "更清楚",
            "更清晰",
            "更透亮",
            "仍可辨认",
            "反而更",
            "优势就消失",
        ],
    ) {
        return Some((Origin::Author, Kind::Comparison));
    }
    if has(
        text,
        &[
            "保留本次归档",
            "保留原文件",
            "保留备份",
            "保留副本",
            "保留原目录",
        ],
    ) {
        return None;
    }
    if has(
        text,
        &[
            "选择了",
            "选用",
            "选定",
            "决定",
            "采用",
            "保留",
            "留下",
            "留住",
            "沿用",
            "恢复",
            "取回",
            "改用",
            "放弃",
            "取舍",
            "为底",
            "换成",
            "只换",
            "基准",
            "定稿",
            "主稿",
            "为了",
            "之所以",
            "看重",
        ],
    ) {
        return Some((Origin::Author, Kind::Choice));
    }
    None
}

impl Document {
    pub(super) fn collect(&self, out: &mut Review, relevant: impl Fn(usize, &str) -> bool) {
        let mut headings = [Attribution::Project; 6];
        let mut section = None;
        let mut speaker = Attribution::Project;
        let named_ai = ai(Path::new(&self.file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(""));
        for (&n, row) in self.rows() {
            if row.heading != 0 {
                if row.heading <= 2 {
                    section = (row.heading == 2 && !row.ignore)
                        .then(|| row.text.chars().take(80).collect::<String>());
                }
                speaker = Attribution::Project;
                headings[row.heading..].fill(Attribution::Project);
                headings[row.heading - 1] = attribution(&row.text);
                continue;
            }
            if row.ignore
                || row.text.len() > 8192
                || (row.text.contains('·') && !row.text.contains(['。', '！', '？', '，']))
            {
                continue;
            }
            let tag = row.text.trim().trim_end_matches(['：', ':']).trim();
            if tag.chars().count() <= 14 && !tag.contains(['。', '，', '！', '？', '：', ':'])
            {
                let source = attribution(tag);
                if source != Attribution::Project
                    || matches!(
                        tag,
                        "作者判断" | "作者" | "原始记录" | "人工复核" | "制作记录"
                    )
                {
                    speaker = source;
                    continue;
                }
            }
            let origin = if named_ai || ai(&row.text) {
                Attribution::Machine
            } else {
                headings.iter().copied().max().unwrap().max(speaker)
            };
            for sentence in row.text.split_inclusive(['。', '！', '？', '；']) {
                let text = sentence.trim();
                if !relevant(n, text) || !(3..=220).contains(&text.chars().count()) {
                    continue;
                }
                if let Some((origin, kind)) = classify(text, origin) {
                    // Bound page construction after matching the exact scope.
                    // A long preceding chapter must not hide this image's note.
                    if out.statements.len() >= 192 {
                        out.truncated = true;
                        return;
                    }
                    out.statements.push(Statement {
                        origin,
                        kind,
                        text: text.into(),
                        source: Source {
                            section: section.clone(),
                            ..self.source(n)
                        },
                    });
                }
            }
        }
    }
}

impl Document {
    pub(super) fn visible_link(&self, line: usize) -> bool {
        self.rows()
            .get(&line)
            .is_some_and(|row| row.linked && !row.ignore)
    }
    pub(super) fn in_chapter(&self, line: usize) -> bool {
        self.rows()
            .range(..line)
            .rev()
            .find(|(_, r)| r.heading > 0)
            .is_some_and(|(_, r)| r.heading > 1)
    }

    // Stop before a sibling heading, even when that next case is only a
    // couple of lines from the indexed picture. A subheading can explain it.
    pub(super) fn sections(&self, anchors: &[usize]) -> Vec<std::ops::Range<usize>> {
        let rows = self.rows();
        anchors
            .iter()
            .filter(|&&n| self.visible_link(n))
            .map(|&line| {
                let (start, depth) = rows
                    .range(..line)
                    .rev()
                    .find(|(_, r)| r.heading > 0)
                    .map(|(&n, r)| (n, r.heading))
                    .unwrap_or((1, 1));
                let end = rows
                    .range(line..)
                    .find(|(_, r)| r.heading > 0 && r.heading <= depth)
                    .map_or(usize::MAX, |(&n, _)| n);
                let radius = if depth == 1 { 6 } else { 24 };
                start.max(line.saturating_sub(radius))..end.min(line + radius + 1)
            })
            .collect()
    }
}

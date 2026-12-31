//! Reader-only pages. Input strings are inert and only generated action indices
//! are clickable. Neither evidence nor reports are written to a user project.
use super::media::Resume;
use super::{Fallible, Focus, Neighborhood, graph::Endpoint, printable, proof, report, sections};
use moheng::source::Source;
use pulldown_cmark::{Event, Parser};
use std::{fmt::Write, path::Path};

#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    Overview(String),
    ReaderTree(String),
    Explore(String, String),
    Editions(String, super::identity::EditionLocation),
    Materials(Box<super::materials::Set>),
    Decisions(super::decisions::Selection),
    Work(String),
    Clues(String),
    Proof(String),
    Proofs(Vec<(String, String, usize)>),
    Canvas(Focus),
    Cue {
        path: String,
        hash: String,
        at: usize,
    },
    Slice(Focus),
}
pub struct Page {
    pub(crate) resume: Option<Resume>,
    pub start_cue: bool,
    pub title: String,
    pub canvas: Option<Box<Neighborhood>>,
    pub overview: Option<Box<super::Overview>>,
    pub decisions: Option<Box<super::decisions::Review>>,
    // Both the reader and the inspector use this one, verified snapshot.
    pub(crate) evidence: Option<super::Proof>,
    pub source: Source,
    pub request: Request,
    links: Vec<Request>,
}

// Quoted lines go through the block parser before inline escapes. A leading
// backslash + '[' opens display math. Decode syntax as text only *after*
// both parsers, keeping links, images and even literal entities inert.
fn literal(raw: &str) -> String {
    let mut s = String::new();
    let mut start = true;
    for c in printable(raw).chars() {
        if matches!(c, '[' | ']' | '$' | '\\' | '*' | '_' | '`' | '~' | '&')
            || (start && matches!(c, '>' | '#' | '-' | '+' | '0'..='9'))
        {
            write!(s, "&#{};", c as u32).unwrap();
        } else {
            s.push(c);
        }
        start &= c.is_whitespace();
    }
    s
}
fn preview(proof: &super::graph::Evidence) -> String {
    let text = proof.quote.trim();
    let plain = if matches!(
        super::store::extension(Path::new(&proof.file)).as_str(),
        "md" | "markdown"
    ) {
        Parser::new(text.trim_matches('|'))
            .filter_map(|e| match e {
                Event::Text(t) | Event::Code(t) => Some(t.into_string()),
                _ => None,
            })
            .collect::<String>()
    } else {
        text.to_owned()
    };
    let mut summary = plain.trim().chars().take(140).collect::<String>();
    if proof.truncated || summary.len() < plain.trim().len() {
        summary.push('…')
    }
    literal(&summary)
}

fn short(id: &str) -> &str {
    if let Some((_, tail)) = id.split_once("/〈")
        && let Some((name, _)) = tail.rsplit_once("〉·")
    {
        return name;
    }
    id
}

#[derive(Default)]
struct Document {
    body: String,
    links: Vec<Request>,
}
impl Document {
    fn link(&mut self, label: &str, req: Request) -> String {
        let i = self.links.len();
        self.links.push(req);
        format!(
            "[{}](lineage:{i})",
            printable(label).replace('[', "［").replace(']', "］")
        )
    }
    fn endpoint(&mut self, n: &Endpoint, focus: &str) -> String {
        let mut label = short(&n.id).to_owned();
        if n.status != "文件" {
            write!(label, "〔{}〕", n.status).unwrap()
        }
        if n.id == focus {
            literal(&label)
        } else {
            self.link(&label, Request::Work(n.id.clone()))
        }
    }
    fn work(&mut self, subject: &str, clues: bool) -> Fallible<String> {
        let r = report(subject, 1)?;
        let title = r.title.as_deref().unwrap_or_else(|| short(&r.subject));
        let toggle = if clues {
            self.link("返回创作关系", Request::Work(r.subject.clone()))
        } else {
            self.link(
                &format!("查看 {} 条引用与提及", r.clues.len()),
                Request::Clues(r.subject.clone()),
            )
        };
        let toggle = if r.subject.contains('/') {
            let canvas = self.link("局部画布 C", Request::Canvas(Focus::new(r.subject.clone())));
            format!("{canvas}　·　{toggle}")
        } else {
            let project = self.link("项目全景 P", Request::Overview(r.subject.clone()));
            format!("{project}　·　{toggle}")
        };
        writeln!(
            self.body,
            "# {}\n\n{}　·　Alt + ← 返回　·　R 重新核对\n",
            literal(title),
            toggle
        )
        .unwrap();
        writeln!(
            self.body,
            "{}\n",
            if clues {
                "此处仅展示链接和文字提及，无法证明采用。"
            } else {
                "点作品继续追踪，点原文核对出处。代码读写仅说明静态声明，未验证运行或发布。"
            }
        )
        .unwrap();
        if r.skipped_texts != 0 {
            writeln!(self.body, "本组有 {} 份文本未解析。\n", r.skipped_texts).unwrap()
        }
        for (index, (section, items)) in sections(&r).into_iter().enumerate() {
            if (index == 2) != clues {
                continue;
            }
            writeln!(self.body, "## {section}　{}\n", items.len()).unwrap();
            if items.is_empty() {
                self.body.push_str("当前范围内未找到相应记录。\n\n")
            }
            for step in items {
                let e = &step.edge;
                let from = self.endpoint(&e.from, &r.subject);
                let to = self.endpoint(&e.to, &r.subject);
                let phrase = if clues {
                    format!("{to}  ·  {}  ·  {from}", e.relation)
                } else if e.to.id == r.subject {
                    format!("**{}**　{from}", e.relation)
                } else if e.from.id == r.subject {
                    format!("**{}**　→　{to}", e.relation)
                } else {
                    format!("**{}**　{from} → {to}", e.relation)
                };
                writeln!(self.body, "{phrase}\n").unwrap();
                for evidence in &e.evidence {
                    let action = self.link(
                        &format!("核对原文 · 第 {} 行", evidence.line),
                        Request::Proof(evidence.key.clone()),
                    );
                    writeln!(self.body, "{action}　{}\n", literal(&evidence.file)).unwrap();
                    writeln!(self.body, "> {}\n", preview(evidence)).unwrap();
                }
            }
        }
        Ok(format!(
            "{} · {}",
            if clues {
                "相关线索"
            } else {
                "创作关系"
            },
            short(&r.subject)
        ))
    }
    fn slice(&mut self, focus: Focus) -> Fallible<String> {
        let (map, parts) = Neighborhood::original(focus)?;
        let f = map.selected_fragment().ok_or("请指定片段")?;
        let back = self.link("局部画布", Request::Canvas(map.focus.clone()));
        let line_range = if f.line == f.end_line {
            f.line.to_string()
        } else {
            format!("{}–{}", f.line, f.end_line)
        };
        writeln!(
            self.body,
            "# {}　·　第 {line_range} 行\n\n{}　·　{}　·　Alt + ← 返回\n\n已核对来源版本　`{}`\n",
            literal(&f.title),
            literal(&map.identity.path),
            back,
            &f.revision[..16]
        )
        .unwrap();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                self.body.push_str("…\n\n");
            }
            for line in part.lines() {
                writeln!(self.body, "> {}\n", literal(line)).unwrap();
            }
        }
        Ok(format!("片段原文 · {}:{}", map.identity.path, f.line))
    }
    fn materials(&mut self, set: &super::materials::Set) -> Fallible<String> {
        let audit = super::materials::check(&set.versions[2].guide, Some(set))?;
        let [base, part, current] = &set.versions;
        let title = format!("贴图核对 · {}", current.label);
        let original = self.link(&base.label, Request::Proof(set.proofs[0].clone()));
        let channel = self.link(&part.label, Request::Proof(set.proofs[1].clone()));
        writeln!(
            self.body,
            "# {}\n\n说明第 {} 行　·　Alt + ← 返回　·　R 重新核对\n",
            literal(&title),
            set.line
        )
        .unwrap();
        writeln!(
            self.body,
            "以 {original} 为底，{}沿用 {channel}。\n",
            literal(&set.part)
        )
        .unwrap();
        writeln!(
            self.body,
            "| 当前贴图 | 对比{} | 对比{} |\n|---|---|---|",
            literal(&base.label),
            literal(&part.label)
        )
        .unwrap();
        for m in &audit.maps {
            writeln!(
                self.body,
                "| {}　{} × {} | {} | {} |",
                m.name,
                m.size[0],
                m.size[1],
                m.base.describe(),
                m.component.describe()
            )
            .unwrap();
        }
        self.body.push_str("\n差异按像素位置计数，分别核对原始 RGB 和 Alpha。采用关系取自说明中的两处引用。\n\n## 查看原件\n\n");
        for v in &set.versions {
            let mut row = self.link(&v.label, super::overview::open(&v.guide, &v.guide_file));
            for (file, label) in v.files.iter().zip(super::materials::NAMES) {
                let link = self.link(label, super::overview::open(&file.path, &file.file_id));
                write!(row, "　　{link}").unwrap();
            }
            writeln!(self.body, "{row}\n").unwrap();
        }
        Ok(title)
    }
    fn evidence(&mut self, key: &str, p: &super::Proof) -> Fallible<String> {
        let decision = key.starts_with("decision-");
        let (heading, section) = if decision {
            ("创作取舍", "记录原文")
        } else if key.starts_with("view-") {
            ("作品原文", "预览所在行")
        } else if key.starts_with("render-") {
            ("出图记录", "本组参数")
        } else {
            ("关系证据", "依据原文")
        };
        let source = self.link(&p.file, Request::Work(p.file.clone()));
        writeln!(
            self.body,
            "# {heading}　·　第 {} 行\n\n{source}　·　Alt + ← 返回\n\n已核对来源版本　`{}`\n",
            p.line,
            &p.version[..16]
        )
        .unwrap();
        let target = p.lines.iter().find(|(i, _)| *i == p.line).unwrap();
        if let Some(part) = &p.contribution {
            writeln!(self.body, "**{}**\n", literal(part)).unwrap();
        }
        let excerpt = primary_line(&target.1, decision);
        writeln!(self.body, "## {section}\n\n{excerpt}\n\n## 上下文\n").unwrap();
        for (i, text) in &p.lines {
            if decision && *i != p.line && text.trim().is_empty() {
                continue;
            }
            let pos = if *i == p.line {
                format!("**→ {i}**")
            } else {
                i.to_string()
            };
            writeln!(self.body, "{pos}　{}\n", literal(text)).unwrap();
        }
        Ok(format!("{heading} · {}:{}", p.file, p.line))
    }
}

// For a decision the actual wording is the main content. The fixed prefix
// keeps it a normal paragraph, even for indented HTML or a Markdown rule.
fn primary_line(raw: &str, decision: bool) -> String {
    let prefix = if decision { "→　" } else { "> " };
    format!("{prefix}{}", literal(raw))
}

// A cue can play a recording from another project. Resolve its stable
// file identity within the requested project's indexed media only, then
// normalize history to a work ID just like a direct canvas visit.
fn media_work<'a>(map: &'a super::Overview, file_id: &str) -> Option<&'a str> {
    let media = map.media.iter().find(|m| m.file_id == file_id)?;
    if media.path.split('/').next()? != map.project {
        return None;
    }
    let mut matches = map.works.iter().filter(|w| {
        w.carriers
            .iter()
            .any(|c| c.file_id == file_id && c.path == media.path)
    });
    let work = matches.next()?;
    matches.next().is_none().then_some(&work.identity.work_id)
}

impl super::Overview {
    pub(crate) fn work_index(&self, id: &str) -> Option<usize> {
        self.works
            .iter()
            .position(|w| w.identity.work_id == id)
            .or_else(|| {
                let work = media_work(self, id)?;
                self.works.iter().position(|w| w.identity.work_id == work)
            })
    }
}

impl Page {
    pub(super) fn local(map: Neighborhood) -> Self {
        Self {
            title: printable(&format!(
                "局部画布 · {} · {}",
                map.identity.work_title, map.identity.version_label
            )),
            // A shorthand like L20 is only an initial locator. Reopen the
            // concrete fragment so edits cannot silently select a new line.
            request: Request::Canvas(map.focus.clone()),
            source: String::new().into(),
            evidence: None,
            canvas: Some(Box::new(map)),
            overview: None,
            decisions: None,
            start_cue: false,
            resume: None,
            links: vec![],
        }
    }

    pub fn load(mut request: Request) -> Fallible<Self> {
        // Only the fresh reader click carries a play intent. The stored
        // navigation request always points to a concrete verified fragment.
        let start_cue = matches!(request, Request::Cue { .. });
        let mut doc = Document::default();
        let mut resume = None;
        let mut overview = None;
        let mut decisions = None;
        let mut evidence = None;
        let title = match &request {
            Request::Decisions(selection) => {
                let review = super::decisions::Review::load(&selection.path, Some(selection))?;
                let name = format!("创作取舍 · {}", review.title);
                decisions = Some(Box::new(review));
                name
            }
            Request::Overview(subject)
            | Request::ReaderTree(subject)
            | Request::Editions(subject, _)
            | Request::Explore(subject, _) => {
                let c = super::store::load(&[])?;
                let map = super::Overview::for_canvas(&c, subject)?;
                if let Request::Editions(_, target) = &request
                    && target.find(&map).is_none()
                {
                    return Err("版本依据已变化，请刷新项目再打开版本脉络".into());
                }
                if let Request::Explore(_, work) = &mut request
                    && !map.works.iter().any(|w| w.identity.work_id == *work)
                {
                    *work = media_work(&map, work)
                        .ok_or("该作品的身份已变化，请重新打开项目")?
                        .to_owned();
                }
                let title = format!("创作画布 · {}", map.project);
                resume = Resume::project(&c, &map);
                overview = Some(Box::new(map));
                title
            }
            Request::Canvas(_) | Request::Cue { .. } => {
                let c = super::store::load(&[])?;
                let focus = match &request {
                    Request::Cue { path, hash, at } => {
                        super::cues::reader_focus(&c, path, hash, *at)?
                    }
                    Request::Canvas(f) => f.clone(),
                    _ => unreachable!(),
                };
                if focus.fragment.is_none()
                    && focus.selection.is_none()
                    && c.roots
                        .iter()
                        .any(|r| r.name == focus.subject || r.dir == Path::new(&focus.subject))
                {
                    let map = super::Overview::for_canvas(&c, &focus.subject)?;
                    let title = format!("创作画布 · {}", map.project);
                    resume = Resume::project(&c, &map);
                    overview = Some(Box::new(map));
                    title
                } else {
                    let map = Neighborhood::from_catalog(&c, focus)?;
                    if !start_cue {
                        resume = Resume::canvas(&c, &map);
                    }
                    let mut page = Self::local(map);
                    page.start_cue = start_cue;
                    page.resume = resume;
                    return Ok(page);
                }
            }
            Request::Slice(focus) => doc.slice(focus.clone())?,
            Request::Work(name) => doc.work(name, false)?,
            Request::Clues(name) => doc.work(name, true)?,
            Request::Proof(key) => {
                let verified = proof(key)?;
                let title = doc.evidence(key, &verified)?;
                evidence = Some(verified);
                title
            }
            Request::Materials(set) => doc.materials(set)?,
            Request::Proofs(proofs) => {
                doc.body
                    .push_str("# 关系证据\n\n选择一条记录核对原文　·　Alt + ← 返回\n\n");
                for (key, file, line) in proofs {
                    let link = doc.link(
                        &format!("核对原文 · 第 {line} 行"),
                        Request::Proof(key.clone()),
                    );
                    writeln!(doc.body, "{link}　{}\n", literal(file)).unwrap();
                }
                format!("关系证据 · {} 条", proofs.len())
            }
        };
        let request = overview
            .as_ref()
            .map(|map| match &request {
                Request::Explore(_, id) => Request::Explore(map.project.clone(), id.clone()),
                Request::Editions(_, target) => {
                    Request::Editions(map.project.clone(), target.clone())
                }
                Request::ReaderTree(_) => Request::ReaderTree(map.project.clone()),
                _ => Request::Overview(map.project.clone()),
            })
            .unwrap_or(request);
        Ok(Self {
            start_cue,
            title: printable(&title),
            source: doc.body.into(),
            canvas: None,
            decisions,
            evidence,
            resume,
            overview,
            request,
            links: doc.links,
        })
    }
    pub fn action(&self, url: &str) -> Option<Request> {
        self.links
            .get(url.strip_prefix("lineage:")?.parse::<usize>().ok()?)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moheng::markdown::{Inline, parse_inlines};
    #[test]
    fn preview_uses_the_recording_project_even_for_identical_titles() {
        let tmp = tempfile::tempdir().unwrap();
        let mut roots = Vec::new();
        for name in ["A", "B"] {
            let root = tmp.path().join(name);
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("song.wav"), "test").unwrap();
            roots.push(root.display().to_string());
        }
        let a = crate::lineage::test_overview(tmp.path(), &roots, "A");
        let b = crate::lineage::test_overview(tmp.path(), &roots, "B");
        let file_id = &a.media[0].file_id;
        assert_eq!(
            media_work(&a, file_id),
            Some(a.works[0].identity.work_id.as_str())
        );
        assert!(media_work(&b, file_id).is_none());
        assert!(media_work(&a, "song").is_none());
    }
    #[test]
    fn decision_evidence_uses_readable_body_text_and_keeps_file_syntax_inert() {
        use moheng::markdown::{Block, parse_markdown};
        for raw in [
            "  <img src=\"https://localhost/file.png\">",
            "![旧图](asset.png) **确定** [查看](lineage:9)",
            "> # 保留 [依据](https://localhost) 及其标点",
            "---",
        ] {
            let document = parse_markdown(&primary_line(raw, true));
            let [Block::Paragraph { inlines, .. }] = document.blocks.as_slice() else {
                panic!("{document:?}")
            };
            let mut visible = String::new();
            for token in inlines {
                let Inline::Text { text, .. } = token else {
                    panic!("{token:?}")
                };
                visible.push_str(text);
            }
            assert!(visible.ends_with(raw));
        }
    }
    #[test]
    fn a_leading_markdown_link_in_a_quotation_never_opens_a_math_block() {
        use moheng::markdown::{Block, parse_markdown};
        for raw in [
            "[随原盘排读](journey-v.html) · [第四稿诗译](verses-iv.md)",
            "# 标题 &amp; &#91; [链接](lineage:9)",
            "> ![图片](image.png)",
            "1. 原文和 $公式$",
            "---",
        ] {
            let doc = parse_markdown(&format!("> {}\n\n## 上下文\n", literal(raw)));
            let [Block::BlockQuote { blocks, .. }, Block::Heading { .. }] = doc.blocks.as_slice()
            else {
                panic!("{doc:?}")
            };
            let [Block::Paragraph { inlines, .. }] = blocks.as_slice() else {
                panic!("{blocks:?}")
            };
            assert!(matches!(inlines.as_slice(),[Inline::Text{text,..}] if text==raw));
        }
    }
    #[test]
    fn quoted_markdown_stays_literal() {
        let raw =
            r#"![图](https://example.com/x) [记录](lineage:9) ~~否定~~ `$a` \[路径\] **版本**"#;
        let mut visible = String::new();
        for part in parse_inlines(&literal(raw)) {
            let Inline::Text { text, .. } = part else {
                panic!("active markup in evidence {part:?}")
            };
            visible.push_str(&text);
        }
        assert_eq!(visible, raw);
    }
}

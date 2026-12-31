//! A separate, opt-in lineage group. Invoked only by lineage commands or L/C/P and timecode clicks.
mod changes;
pub(crate) use changes::Changes;
mod code;
mod cues;
pub(crate) mod decisions;
mod discovery;
pub(crate) mod evolution;
pub(crate) mod layout;
mod panorama;
pub use cues::{Cue, Timeline};
pub(crate) use fragment::time_marks;
mod extract;
mod fragment;
mod graph;
mod identity;
pub(crate) use identity::EditionLocation;
mod materials;
mod media;
mod neighborhood;
mod overview;
mod renders;
mod studio;
mod tracklist;
pub use discovery::Illustration;
pub use media::{Media, MediaKind};
pub use neighborhood::{Branch, CanvasArt, Focus, Neighborhood};
pub use overview::{Overview, Relation, Work};
pub use tracklist::Track;
mod markdown;
mod store;
pub(crate) use store::MarkdownFile;
pub(crate) use store::position::registered_project;
#[cfg(test)]
pub(crate) use store::test_overview;
mod view;
pub use view::{Page, Request};

use graph::{Endpoint, Report, Step};
use std::fmt::Write;
use store::Catalog;
type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

const HELP: &str = "moheng --lineage-index [项目名=]目录 …   选择一组目录，替换上一组
moheng --lineage 成果 [--depth 1..4] [--json]
moheng --lineage-proof 证据编号
moheng --lineage-view 成果
moheng --identity 成果 [--fragment 片段编号] [--json]
moheng --identity 版本说明 --materials [--json]
moheng --decisions 作品画面或说明 [--json]
moheng --canvas 项目或成果 [--fragment 片段编号]
moheng --overview 项目 [--json]
moheng --lineage-projects
moheng --lineage-clear";

fn report(subject: &str, depth: usize) -> Fallible<Report> {
    let catalog = store::load(&[])?;
    resolve_report(&catalog, subject, depth)
}

fn resolve_report(catalog: &Catalog, subject: &str, depth: usize) -> Fallible<Report> {
    let subject = if let Some(id) = subject.strip_prefix("@ex-") {
        let v = super::evidence::recorded_version(&format!("ex-{id}"))?;
        let original = catalog
            .logical(std::path::Path::new(&v.path))
            .ok_or("摘录在已选范围之外")?;
        let mut candidates = catalog
            .items
            .iter()
            .filter(|(id, item)| **id == original || item.previous.contains(&original));
        let (first, _) = candidates.next().ok_or("摘录文件未收录，请核对来源")?;
        if candidates.next().is_some() {
            return Err("摘录的原路径已复用，请核对版本后指定成果".into());
        }
        first.clone()
    } else {
        subject.to_owned()
    };
    graph::query(catalog, &subject, depth)
}

pub(crate) struct Proof {
    pub markdown: Option<std::sync::Arc<MarkdownFile>>,
    pub file: String,
    pub version: String,
    pub line: usize,
    pub contribution: Option<String>,
    pub lines: Vec<(usize, String)>,
}

fn proof(key: &str) -> Fallible<Proof> {
    let catalog = store::load(&[])?;
    if key.starts_with("decision-") {
        return decisions::proof(&catalog, key);
    }
    if key.starts_with("view-") {
        return discovery::preview_proof(&catalog, key);
    }
    if key.starts_with("render-") {
        return renders::proof(&catalog, key);
    }
    for (file, item) in &catalog.items {
        let Some(version) = &item.hash else { continue };
        if let Some(fact) = item.facts.iter().find(|f| {
            if key.starts_with("part-") {
                f.contribution.is_some()
                    && graph::witness_id(
                        file,
                        version,
                        f.line,
                        f.evidence_span,
                        f.contribution.as_deref(),
                    ) == key
            } else {
                graph::proof_id(file, version, f.line) == key
            }
        }) {
            if key.starts_with("part-")
                && let Some(merge) = &fact.merge
                && graph::Resolver::new(&catalog)
                    .conflicting_merges(file)
                    .contains(&merge.start)
            {
                return Err("说明中的版号与文件不符，请重新核对".into());
            }
            if let Some(n) = fact.from_edition
                && identity::prior_guide(&catalog, file, n).is_none()
            {
                return Err("版次依据已变化，请重新查询".into());
            }
            let path = catalog.path(file).ok_or("证据路径无效")?;
            if path.canonicalize()? != path {
                return Err("证据来源已移动".into());
            }
            let text = store::read_text(&path)?;
            if blake3::hash(text.as_bytes()).to_hex().as_str() != version {
                return Err("文件版本已变化，请重新查询".into());
            }
            let lines = text
                .lines()
                .enumerate()
                .filter(|(i, _)| (i + 1).abs_diff(fact.line) <= 3)
                .map(|(i, line)| (i + 1, line.to_owned()))
                .collect::<Vec<_>>();
            if !lines
                .iter()
                .any(|(i, t)| *i == fact.line && t.starts_with(&fact.quote))
            {
                return Err("对应行已变化，请重新查询".into());
            }
            return Ok(Proof {
                markdown: catalog.markdown(file),
                contribution: fact
                    .contribution
                    .as_ref()
                    .filter(|_| key.starts_with("part-"))
                    .map(|part| {
                        format!(
                            "{} · {part}",
                            fact.label.as_deref().unwrap_or(fact.kind.label())
                        )
                    }),
                file: file.clone(),
                version: version.clone(),
                line: fact.line,
                lines,
            });
        }
    }
    Err("证据编号不存在或版本已变化，请重新查询".into())
}

fn describe(n: &Endpoint) -> String {
    if n.status == "文件" {
        n.id.clone()
    } else {
        format!("{}〔{}〕", n.id, n.status)
    }
}

fn sections(r: &Report) -> [(&'static str, &[Step]); 3] {
    [
        ("创作依据与输入", &r.upstream),
        ("采用去向与输出", &r.downstream),
        ("引用与提及 · 仅供查找", &r.clues),
    ]
}
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() && c != '\t' {
                '�'
            } else {
                c
            }
        })
        .collect()
}

fn display_report(r: &Report) -> String {
    let mut s = String::new();
    if let Some(title) = &r.title {
        writeln!(s, "{}", printable(title)).unwrap()
    }
    writeln!(s, "{}\n{}", printable(&r.subject), r.note).unwrap();
    if r.skipped_texts != 0 {
        writeln!(s, "有 {} 份文本未解析", r.skipped_texts).unwrap()
    }
    for (name, steps) in sections(r) {
        writeln!(s, "\n{name}（{}）", steps.len()).unwrap();
        for step in steps {
            let e = &step.edge;
            let (from, to) = (printable(&describe(&e.from)), printable(&describe(&e.to)));
            if e.kind.clue() {
                writeln!(s, "  {to} 〔{}〕 {from}", e.relation).unwrap();
            } else {
                writeln!(s, "  第 {} 跳  {from} → {to} 〔{}〕", step.hop, e.relation).unwrap();
            }
            for p in &e.evidence {
                writeln!(
                    s,
                    "    {}:{}  #{}  版本 {}\n    {}{}",
                    printable(&p.file),
                    p.line,
                    p.key,
                    &p.version[..12],
                    printable(&p.quote),
                    if p.truncated {
                        "…〔已截断，按编号查看原行〕"
                    } else {
                        ""
                    }
                )
                .unwrap()
            }
        }
    }
    s
}

fn summary(c: &Catalog) -> Fallible<()> {
    for r in &c.roots {
        println!("{}  {:?}", r.name, r.dir)
    }
    println!(
        "收录 {} 个文件，{} 份文本未解析\n本机索引 {:?}",
        c.items.len(),
        c.skipped,
        store::cache()?
    );
    Ok(())
}

pub fn run(args: &[String]) -> Fallible<()> {
    match args {
        [op, subject, flag] if op == "--decisions" && flag == "--json" => {
            let review = decisions::Review::load(subject, None)?;
            use std::io::Write;
            if let Err(e) = writeln!(
                std::io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&review)?
            ) && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(e.into());
            }
        }
        [op, project, flag] if op == "--overview" && flag == "--json" => {
            let overview = Overview::load(project)?;
            let out = serde_json::to_string_pretty(&overview)?;
            use std::io::Write;
            if let Err(e) = writeln!(std::io::stdout().lock(), "{out}")
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(e.into());
            }
        }
        [op, subject, rest @ ..] if op == "--identity" => {
            let mut json = false;
            let mut materials = false;
            let mut fragment = None;
            let mut flags = rest.iter();
            while let Some(flag) = flags.next() {
                match flag.as_str() {
                    "--fragment" => fragment = Some(flags.next().ok_or(HELP)?.as_str()),
                    "--materials" => materials = true,
                    "--json" => json = true,
                    _ => return Err(HELP.into()),
                }
            }
            let out = if materials {
                if fragment.is_some() {
                    return Err(HELP.into());
                }
                let audit = materials::check(subject, None)?;
                if json {
                    serde_json::to_string_pretty(&audit)?
                } else {
                    audit.describe()
                }
            } else {
                let map = Neighborhood::load(subject, fragment)?;
                if json {
                    serde_json::to_string_pretty(&map)?
                } else {
                    map.describe()
                }
            };
            use std::io::Write;
            if let Err(e) = writeln!(std::io::stdout().lock(), "{out}")
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(e.into());
            }
        }
        [op, specs @ ..] if op == "--lineage-index" && !specs.is_empty() => {
            summary(&store::load(specs)?)?
        }
        [op] if op == "--lineage-projects" => {
            if store::cache()?.is_file() {
                summary(&store::load(&[])?)?
            } else {
                println!("尚未登记跨项目追踪目录")
            }
        }
        [op] if op == "--lineage-clear" => {
            store::clear()?;
            println!("已清除跨项目追踪索引")
        }
        [op, subject, rest @ ..] if op == "--lineage" => {
            let mut depth = 1;
            let mut json = false;
            let mut flags = rest.iter();
            while let Some(flag) = flags.next() {
                match flag.as_str() {
                    "--depth" => {
                        depth = flags.next().ok_or(HELP)?.parse()?;
                        if !(1..=4).contains(&depth) {
                            return Err("追踪深度为 1 至 4".into());
                        }
                    }
                    "--json" => json = true,
                    _ => return Err(HELP.into()),
                }
            }
            let r = report(subject, depth)?;
            let output = if json {
                serde_json::to_string_pretty(&r)?
            } else {
                display_report(&r)
            };
            use std::io::Write;
            if let Err(e) = writeln!(std::io::stdout().lock(), "{output}")
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(e.into());
            }
        }
        [op, key] if op == "--lineage-proof" => {
            let p = proof(key)?;
            println!("{}:{}\nBLAKE3 {}", printable(&p.file), p.line, p.version);
            if let Some(note) = p.contribution {
                println!("{}", printable(&note));
            }
            for (i, text) in p.lines {
                println!(
                    "{} {i}  {}",
                    if i == p.line { ">" } else { " " },
                    printable(&text)
                )
            }
        }
        [op] if op == "--lineage-help" => println!("{HELP}"),
        _ => return Err(HELP.into()),
    }
    Ok(())
}

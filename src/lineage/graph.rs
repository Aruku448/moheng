//! Each edge has an independent, versioned source. Walking edges never creates a new assertion.
use super::{
    Fallible,
    extract::{Kind, Target},
    store::Catalog,
};
use serde::Serialize;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Eq, PartialEq, Ord, PartialOrd)]
pub struct Endpoint {
    pub id: String,
    pub status: &'static str,
}

#[derive(Debug, Clone, Serialize, Eq, PartialEq, Ord, PartialOrd)]
pub struct Evidence {
    pub file: String,
    pub line: usize,
    pub version: String,
    pub key: String,
    pub quote: String,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contribution: Option<String>,
    #[serde(skip)]
    pub merge: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence_span: Option<[usize; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_anchor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_anchor: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Edge {
    pub from: Endpoint,
    pub to: Endpoint,
    pub kind: Kind,
    pub relation: &'static str,
    pub evidence: Vec<Evidence>,
}
#[derive(Serialize)]
pub struct Step {
    pub hop: usize,
    #[serde(flatten)]
    pub edge: Edge,
}
#[derive(Serialize)]
pub struct Report {
    pub subject: String,
    pub title: Option<String>,
    pub upstream: Vec<Step>,
    pub downstream: Vec<Step>,
    pub clues: Vec<Step>,
    pub skipped_texts: usize,
    pub note: &'static str,
}

pub fn proof_id(file: &str, version: &str, line: usize) -> String {
    blake3::hash(format!("{file}\0{version}\0{line}").as_bytes()).to_hex()[..20].to_owned()
}

// Two contributions on one line have distinct, revision-bound proof links.
// Ordinary proofs retain their existing line-based IDs.
pub(super) fn witness_id(
    file: &str,
    version: &str,
    line: usize,
    span: Option<[usize; 2]>,
    part: Option<&str>,
) -> String {
    if let (Some([lo, hi]), Some(part)) = (span, part) {
        let key = blake3::hash(format!("{file}\0{version}\0{line}\0{lo}\0{hi}\0{part}").as_bytes());
        format!("part-{}", &key.to_hex()[..20])
    } else {
        proof_id(file, version, line)
    }
}

pub(super) fn normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => (),
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            _ => out.push(part),
        }
    }
    Some(out)
}
fn project(id: &str) -> &str {
    id.split('/').next().unwrap_or(id)
}

pub(super) fn external_record(id: &str) -> Option<(&str, &str)> {
    let (label, digest) = id.split_once("/〈")?.1.rsplit_once("〉·")?;
    (digest.len() == 10 && digest.bytes().all(|b| b.is_ascii_hexdigit())).then_some((label, digest))
}

pub(super) struct Resolver<'a> {
    catalog: &'a Catalog,
    prior: BTreeMap<&'a str, BTreeSet<&'a str>>,
    record_names: OnceCell<BTreeMap<(&'a str, PathBuf), &'a str>>,
}

impl<'a> Resolver<'a> {
    // A note can describe a different edition, or its link caption can
    // contradict the resolved file. In either case retain the hyperlinks
    // but don't promote either half of the clause to an attribution.
    pub(super) fn conflicting_merges(&self, source: &str) -> BTreeSet<usize> {
        let mismatch = |id: &str, claim: Option<u32>| {
            claim.is_some_and(|n| {
                super::identity::recorded_edition(self.catalog, id).is_some_and(|v| n != v)
            })
        };
        self.catalog.items[source]
            .facts
            .iter()
            .filter_map(|fact| {
                let claim = fact.merge.as_ref()?;
                let input = self.resolve(source, &fact.from, fact.label.as_deref());
                (mismatch(source, claim.result) || mismatch(&input.id, claim.source))
                    .then_some(claim.start)
            })
            .collect()
    }

    pub(super) fn new(catalog: &'a Catalog) -> Self {
        let mut r = Self {
            catalog,
            prior: BTreeMap::new(),
            record_names: OnceCell::new(),
        };
        for (id, item) in &catalog.items {
            for old in &item.previous {
                r.prior.entry(old).or_default().insert(id);
            }
        }
        r
    }
    fn named(&self, name: &str) -> Option<String> {
        let path = normalize(Path::new(name))?;
        let (head, rest) = path.to_str()?.split_once('/')?;
        let alias = head.to_lowercase();
        let mut hits = self
            .catalog
            .roots
            .iter()
            .filter(|r| r.aliases.contains(&alias));
        let root = hits.next()?;
        hits.next()
            .is_none()
            .then(|| format!("{}/{rest}", root.name))
    }
    // Never canonicalize or stat a path from a document. Match identifiers against
    // the bounded catalog, allowing historical sibling aliases from the v14 snapshot.
    fn location(&self, source: &str, raw: &str) -> Option<PathBuf> {
        let base = self.catalog.path(source)?;
        normalize(&base.parent()?.join(raw))
    }
    fn local(&self, source: &str, raw: &str) -> Option<String> {
        let path = self.location(source, raw)?;
        if let Some(id) = self.catalog.logical(&path) {
            return Some(id);
        }
        if Path::new(raw).is_absolute() {
            return None;
        }
        let owner = self
            .catalog
            .roots
            .iter()
            .find(|r| r.name == project(source))?;
        self.named(path.strip_prefix(owner.dir.parent()?).ok()?.to_str()?)
    }

    // Choose one display label per project and lexical path before resolving
    // either end of an edge. A short label such as V04 remains a search alias.
    fn record_name(&self, source: &str, path: PathBuf) -> Option<&str> {
        let names = self.record_names.get_or_init(|| {
            let mut names = BTreeMap::new();
            for (id, item) in &self.catalog.items {
                for fact in &item.facts {
                    let (Target::Local(raw), Some(name)) = (&fact.from, fact.label.as_deref())
                    else {
                        continue;
                    };
                    if !name.is_empty()
                        && let Some(path) = self.location(id, raw)
                    {
                        let best = names.entry((project(id), path)).or_insert(name);
                        if (name.chars().count(), name) > (best.chars().count(), *best) {
                            *best = name;
                        }
                    }
                }
            }
            names
        });
        names.get(&(project(source), path)).copied()
    }

    pub(super) fn resolve(&self, source: &str, target: &Target, label: Option<&str>) -> Endpoint {
        let make = |id: String, status| Endpoint { id, status };
        let mapped = match target {
            Target::Here => return make(source.into(), "文件"),
            Target::Project(name) => return make(name.clone(), "项目"),
            Target::Local(raw) => self.local(source, raw),
            Target::Named(raw) => self.named(raw),
        };
        if let Some(id) = mapped {
            if self.catalog.items.contains_key(&id) {
                if self.prior.contains_key(id.as_str()) {
                    return make(format!("{id}〔路径复用〕"), "待核对");
                }
                return make(id, "文件");
            }
            if let Some(previous) = self.prior.get(id.as_str()) {
                if previous.len() == 1 {
                    return make(previous.first().unwrap().to_string(), "原路径已移动");
                }
                return make(id, "旧路径有歧义");
            }
            return make(id, "未收录");
        }
        let raw = match target {
            Target::Local(t) | Target::Named(t) => t,
            _ => unreachable!(),
        };
        // Never stat external paths. Resolve relative links from the reporting
        // document's directory, so two logs can refer to the same object.
        let path = match target {
            Target::Local(_) => self.location(source, raw),
            _ => None,
        };
        let scoped = path
            .as_deref()
            .and_then(Path::to_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{source}\0{raw}"));
        let fallback = if path.is_some() { scoped.as_str() } else { raw };
        let name = path
            .and_then(|path| self.record_name(source, path))
            .or(label)
            .filter(|s| !s.is_empty())
            .or_else(|| Path::new(fallback).file_name()?.to_str())
            .unwrap_or("外部对象");
        let key = blake3::hash(scoped.as_bytes()).to_hex();
        make(
            format!("{}/〈{}〉·{}", project(source), name, &key[..10]),
            "仅有记录",
        )
    }
}

pub(super) struct Graph {
    pub(super) edges: Vec<Edge>,
    names: BTreeMap<String, BTreeSet<String>>,
}

impl Graph {
    pub(super) fn build(res: &Resolver) -> Self {
        let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut groups: BTreeMap<(Kind, Endpoint, Endpoint), BTreeSet<Evidence>> = BTreeMap::new();
        for (source, item) in &res.catalog.items {
            if let Some(title) = &item.title {
                names
                    .entry(title.clone())
                    .or_default()
                    .insert(source.clone());
            }
            let Some(hash) = &item.hash else { continue };
            let mut covered = BTreeSet::new();
            let conflicts = res.conflicting_merges(source);
            for fact in &item.facts {
                let disputed = fact
                    .merge
                    .as_ref()
                    .is_some_and(|m| conflicts.contains(&m.start));
                let kind = if disputed { Kind::Reference } else { fact.kind };
                let contribution = fact.contribution.as_deref().filter(|_| !disputed);
                let from = if let Some(ordinal) = fact.from_edition {
                    let Some(id) = super::identity::prior_guide(res.catalog, source, ordinal)
                    else {
                        continue;
                    };
                    Endpoint {
                        id, status: "文件"
                    }
                } else {
                    res.resolve(source, &fact.from, fact.label.as_deref())
                };
                let to = res.resolve(source, &fact.to, None);
                if from.id == to.id {
                    continue;
                }
                if !disputed
                    && let Some(name) = &fact.label
                    && !name.is_empty()
                {
                    names
                        .entry(name.clone())
                        .or_default()
                        .insert(from.id.clone());
                }
                if fact.kind != Kind::Mention {
                    for id in [&from.id, &to.id] {
                        if project(id) != project(source) {
                            covered.insert((fact.line, project(id).to_owned()));
                        }
                    }
                }
                groups
                    .entry((kind, from, to))
                    .or_default()
                    .insert(Evidence {
                        file: source.clone(),
                        line: fact.line,
                        version: hash.clone(),
                        key: witness_id(source, hash, fact.line, fact.evidence_span, contribution),
                        contribution: contribution.map(str::to_owned),
                        merge: fact.merge.as_ref().filter(|_| !disputed).map(|m| m.start),
                        quote: fact.quote.clone(),
                        truncated: fact.truncated,
                        evidence_span: fact.evidence_span,
                        from_anchor: fact.from_anchor.clone(),
                        to_anchor: fact.to_anchor.clone(),
                    });
            }
            // A code path or a link carries a more specific relationship on the same line.
            for (line, name) in covered {
                let key = (
                    Kind::Mention,
                    Endpoint {
                        id: name,
                        status: "项目",
                    },
                    Endpoint {
                        id: source.clone(),
                        status: "文件",
                    },
                );
                if let Some(evidence) = groups.get_mut(&key) {
                    evidence.retain(|e| e.line != line)
                }
            }
        }
        let edges = groups
            .into_iter()
            .filter(|(_, proofs)| !proofs.is_empty())
            .map(|((kind, from, to), proofs)| {
                for id in [&from.id, &to.id] {
                    names.entry(id.clone()).or_default().insert(id.clone());
                }
                Edge {
                    from,
                    to,
                    kind,
                    relation: kind.label(),
                    evidence: proofs.into_iter().collect(),
                }
            })
            .collect();
        Self { edges, names }
    }
    pub(super) fn subject(&self, res: &Resolver, query: &str) -> Fallible<String> {
        let c = res.catalog;
        if query.is_empty() {
            return Err("请指定成果或项目".into());
        }
        if c.roots.iter().any(|r| r.name == query) || c.items.contains_key(query) {
            return Ok(query.into());
        }
        let absolute = normalize(&std::path::absolute(query)?);
        let mut options = BTreeSet::new();
        if let Some(id) = absolute.as_deref().and_then(|p| c.logical(p)) {
            if c.items.contains_key(&id) || c.roots.iter().any(|r| r.name == id) {
                return Ok(id);
            }
            if let Some(prev) = res.prior.get(id.as_str()) {
                options.extend(prev.iter().map(|s| s.to_string()));
            }
        }
        if let Some(prev) = res.prior.get(query) {
            options.extend(prev.iter().map(|s| s.to_string()));
        }
        if let Some(ids) = self.names.get(query) {
            options.extend(ids.iter().cloned())
        }
        // A better caption can appear later. Old full record IDs are still
        // navigable when their project and opaque path digest agree.
        if let Some((_, digest)) = external_record(query) {
            for edge in &self.edges {
                for end in [&edge.from, &edge.to] {
                    if end.status == "仅有记录"
                        && project(&end.id) == project(query)
                        && external_record(&end.id).is_some_and(|(_, key)| key == digest)
                    {
                        options.insert(end.id.clone());
                    }
                }
            }
        }
        if options.is_empty() {
            for root in &c.roots {
                if root.aliases.contains(&query.to_lowercase()) {
                    options.insert(root.name.clone());
                }
            }
            let suffix = format!("/{query}");
            for id in c.items.keys() {
                if id.ends_with(&suffix) {
                    options.insert(id.clone());
                }
            }
        }
        match options.len() {
            0 => Err("未在已选范围内找到该成果，请使用项目名/相对路径或完整链接标题".into()),
            1 => Ok(options.pop_first().unwrap()),
            _ => Err(format!("名称有歧义，请指定完整标识 {options:?}").into()),
        }
    }
    fn report(&self, subject: String, depth: usize, skipped: usize) -> Report {
        let mut result = Report {
            subject: subject.clone(),
            title: None,
            upstream: vec![],
            downstream: vec![],
            clues: vec![],
            skipped_texts: skipped,
            note: "按依据 → 成果排列。只展示逐条证据，静态代码未验证实际运行或发布，链接与提及不代表采用。",
        };
        let whole = !subject.contains('/');
        let hit = |id: &str| {
            if whole {
                project(id) == subject
            } else {
                id == subject
            }
        };
        for edge in &self.edges {
            if edge.kind.clue() && hit(&edge.from.id) != hit(&edge.to.id) {
                result.clues.push(Step {
                    hop: 1,
                    edge: edge.clone(),
                });
            }
        }
        for upstream in [true, false] {
            let mut visited = BTreeSet::new();
            let mut frontier = BTreeSet::new();
            let mut reported = BTreeSet::new();
            for hop in 1..=depth {
                let mut next = BTreeSet::new();
                for (idx, edge) in self.edges.iter().enumerate() {
                    if edge.kind.clue() || reported.contains(&idx) {
                        continue;
                    }
                    let (current, other) = if upstream {
                        (&edge.to, &edge.from)
                    } else {
                        (&edge.from, &edge.to)
                    };
                    let matches = if hop == 1 {
                        hit(&current.id) && !hit(&other.id)
                    } else {
                        frontier.contains(&current.id) && !hit(&other.id)
                    };
                    if !matches {
                        continue;
                    }
                    reported.insert(idx);
                    let side = if upstream {
                        &mut result.upstream
                    } else {
                        &mut result.downstream
                    };
                    side.push(Step {
                        hop,
                        edge: edge.clone(),
                    });
                    if matches!(other.status, "文件" | "未收录" | "原路径已移动")
                        && visited.insert(other.id.clone())
                    {
                        next.insert(other.id.clone());
                    }
                }
                if next.is_empty() {
                    break;
                }
                frontier = next;
            }
        }
        result
    }
}

pub fn query(catalog: &Catalog, subject: &str, depth: usize) -> Fallible<Report> {
    let resolver = Resolver::new(catalog);
    let graph = Graph::build(&resolver);
    let id = graph.subject(&resolver, subject)?;
    let title = catalog.items.get(&id).and_then(|item| item.title.clone());
    let mut report = graph.report(id, depth, catalog.skipped);
    report.title = title;
    Ok(report)
}

//! On-demand reading of the records behind a picture. Nothing collected here
//! is written back to the lineage graph, layout, source files or index.
use super::{
    Catalog, Fallible, Media, MediaKind, Proof,
    extract::Target,
    graph::{self, Resolver},
    identity, store,
};
use serde::Serialize;
use std::path::Path;

mod inference;
mod pairs;
mod records;
pub(crate) use inference::Status;
use records::Document;
pub(crate) use records::Source;
pub(super) use records::proof;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    pub path: String,
    pub file_id: Option<String>,
    pub revision: Option<String>,
}
impl Selection {
    pub(crate) fn file(path: &str, id: &str) -> Self {
        Self {
            path: path.to_owned(),
            file_id: Some(id.into()),
            revision: None,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Review {
    #[serde(skip)]
    inference: inference::Session,
    pub file_id: String,
    pub title: String,
    pub subject: String,
    pub guide: Option<String>,
    pub images: Vec<Picture>,
    pub statements: Vec<Statement>,
    pub truncated: bool,
    pub trail: Vec<Trace>,
    pub materials: Option<super::materials::Audit>,
    pub comparisons: usize,
    pub edition: Option<identity::EditionLocation>,
}

#[derive(Serialize)]
pub(crate) struct Trace {
    pub label: String,
    pub source: Source,
}

#[derive(Serialize)]
pub(crate) struct Picture {
    pub media: Media,
    pub label: String,
    pub source: Option<Source>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Origin {
    Author,
    Record,
    Ai,
    Uncertain,
    File,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Choice,
    Comparison,
    Reported,
    Cost,
    Limit,
    Interpretation,
    Observed,
}

#[derive(Serialize)]
pub(crate) struct Statement {
    pub origin: Origin,
    pub kind: Kind,
    pub text: String,
    pub source: Source,
}

fn markdown(id: &str) -> bool {
    matches!(store::extension(Path::new(id)).as_str(), "md" | "markdown")
}

struct Context<'a> {
    c: &'a Catalog,
    resolver: Resolver<'a>,
    project: &'a str,
}

impl Context<'_> {
    fn resolved(&self, file: &str) -> Vec<(&super::extract::Fact, String)> {
        let mut out = Vec::new();
        for f in &self.c.items[file].facts {
            if !matches!(f.from, Target::Local(_)) {
                continue;
            }
            let end = self.resolver.resolve(file, &f.from, f.label.as_deref());
            if matches!(end.status, "文件" | "原路径已移动")
                && end.id.split('/').next() == Some(self.project)
                && self.c.items.contains_key(&end.id)
            {
                out.push((f, end.id));
            }
        }
        out
    }
    fn links(&self, file: &str) -> Vec<(usize, String)> {
        self.resolved(file)
            .into_iter()
            .map(|(f, id)| (f.line, id))
            .collect()
    }
    fn guide(&self, id: &str) -> Option<String> {
        if let Some(guide) = identity::edition_guide(self.c, id) {
            return Some(guide.clone());
        }
        if markdown(id) {
            return Some(id.to_owned());
        }
        let mut linked = self.c.items.keys().filter(|file| {
            file.split('/').next() == Some(self.project)
                && markdown(file)
                && self.links(file).iter().any(|(_, target)| target == id)
        });
        let dirs = identity::origin(id, &self.c.items[id]);
        let mut candidates: Vec<_> = linked.by_ref().collect();
        candidates.sort_by_key(|file| {
            std::cmp::Reverse(
                identity::origin(file, &self.c.items[*file])
                    .parent()
                    .filter(|p| dirs.starts_with(p))
                    .map(|p| p.components().count())
                    .unwrap_or(0),
            )
        });
        let file = *candidates.first()?;
        if candidates.len() > 1 {
            let parent = identity::origin(file, &self.c.items[file]).parent()?;
            if !dirs.starts_with(parent)
                || Some(parent)
                    == identity::origin(candidates[1], &self.c.items[candidates[1]]).parent()
            {
                return None;
            }
        }
        Some(file.clone())
    }
    fn cases(&self, guide: &str, out: &mut Review) {
        let targets: std::collections::HashSet<_> = out
            .images
            .iter()
            .filter(|p| p.source.is_some())
            .map(|p| p.media.path.clone())
            .collect();
        if targets.is_empty() {
            return;
        }
        let mut budget = 12;
        for (file, item) in &self.c.items {
            if file == guide
                || file.split('/').next() != Some(self.project)
                || !markdown(file)
                || identity::edition_guide(self.c, file).is_some()
                || !item
                    .facts
                    .iter()
                    .any(|f| f.kind == super::extract::Kind::Embed)
            {
                continue;
            }
            let anchors: Vec<_> = self
                .resolved(file)
                .into_iter()
                .filter(|(f, target)| {
                    f.kind == super::extract::Kind::Embed && targets.contains(target.as_str())
                })
                .map(|(f, _)| f.line)
                .collect();
            if anchors.is_empty() {
                continue;
            }
            if budget == 0 {
                out.truncated = true;
                break;
            }
            budget -= 1;
            if let Ok(doc) = Document::read(self.c, file) {
                let sections = doc.sections(&anchors);
                doc.collect(out, |n, _| sections.iter().any(|s| s.contains(&n)));
            }
        }
    }
}

impl Review {
    pub(crate) fn load(subject: &str, expected: Option<&Selection>) -> Fallible<Self> {
        let c = store::load(&[])?;
        let id = super::resolve_report(&c, subject, 1)?.subject;
        let file_id = identity::file_id(&c, &id);
        if !c.items.contains_key(&id)
            || expected.is_some_and(|old| {
                old.file_id.as_ref().is_some_and(|fid| fid != &file_id)
                    || old
                        .revision
                        .as_ref()
                        .is_some_and(|rev| c.asset(&id).is_none_or(|a| a.revision_key() != *rev))
            })
        {
            return Err("请从项目中重新选择已有文件".into());
        }
        let cx = Context {
            c: &c,
            resolver: Resolver::new(&c),
            project: id.split_once('/').ok_or("请选择作品画面或说明")?.0,
        };
        let pair = cx.pair(&id);
        let guide = pair
            .as_ref()
            .map(|p| p.guide.clone())
            .or_else(|| cx.guide(&id));
        let mut out = Self {
            title: guide
                .as_ref()
                .and_then(|g| c.items[g].title.clone())
                .unwrap_or_else(|| id.rsplit('/').next().unwrap().to_string()),
            inference: Default::default(),
            file_id,
            subject: id.clone(),
            guide: guide.clone(),
            images: vec![],
            statements: vec![],
            truncated: false,
            trail: vec![],
            materials: None,
            comparisons: 0,
            edition: identity::location(&c, &id),
        };
        out.picture(&c, &id, None);
        if let Some(file) = guide {
            let doc = Document::read(&c, &file)?;
            if out.edition.is_some() {
                out.edition_context(&c, &file)?;
            }
            let mut links = cx.resolved(&file);
            links.retain(|(fact, _)| doc.visible_link(fact.line));
            links.sort_by_key(|(fact, _)| fact.line);
            let anchors: Vec<_> = links
                .iter()
                .filter(|(_, p)| p == &id)
                .map(|(fact, _)| fact.line)
                .collect();
            let by_reference = out.edition.is_none() && pair.is_none() && id != file;
            if by_reference && anchors.is_empty() {
                out.guide = None;
                out.title = id.rsplit('/').next().unwrap_or(&id).to_owned();
                out.pin(&c)?;
                return Ok(out);
            }
            let scoped = by_reference
                && (anchors.iter().any(|&n| doc.in_chapter(n))
                    || links.iter().any(|(_, p)| {
                        p != &id
                            && MediaKind::of(&store::extension(Path::new(p)))
                                == Some(MediaKind::Image)
                    }));
            let scope = if scoped {
                doc.sections(&anchors)
            } else {
                vec![]
            };
            let belongs = |line: usize| !scoped || scope.iter().any(|r| r.contains(&line));
            doc.collect(&mut out, |n, _| belongs(n));
            if let Some(pair) = &pair {
                pair.collect(&cx, &mut out)?;
            }
            out.trail
                .extend(doc.references().filter(|t| belongs(t.source.line)).take(12));
            for (fact, target) in links {
                if !belongs(fact.line) {
                    continue;
                }
                out.picture(&c, &target, Some(doc.source(fact.line)));
                if let Some(label) = fact
                    .label
                    .as_deref()
                    .filter(|s| s.chars().count() <= 68 && !s.chars().any(char::is_control))
                    && let Some(p) = out.images.iter_mut().find(|p| p.media.path == target)
                    && p.label == p.media.title
                    && p.source.as_ref().is_some_and(|src| src.file == file)
                {
                    p.label = label.to_owned();
                }
            }
            cx.cases(&file, &mut out);
            let mut seen = std::collections::HashSet::new();
            out.statements
                .retain(|s| seen.insert((s.origin, s.text.clone())));
            out.prioritize();
        }
        out.pin(&c)?;
        Ok(out)
    }

    // A comparison re-render belongs to the experiment's archive. Its own
    // column, however, can show an earlier edition. Only bring in the exact
    // row and link the verified render record, never all neighbouring files.
    fn edition_context(&mut self, c: &Catalog, file: &str) -> Fallible<()> {
        let catalog = super::Overview::from_catalog(c, file)?;
        let Some((i, k)) = self
            .edition
            .as_ref()
            .and_then(|edition| edition.find(&catalog))
        else {
            return Ok(());
        };
        let Some(book) = catalog.evolutions.iter().find(|b| b.work == i) else {
            return Ok(());
        };
        let stage = &book.stages[k];
        self.comparisons = stage.comparisons.iter().map(|cmp| cmp.rows.len()).sum();
        self.materials = stage
            .materials
            .as_ref()
            .and_then(|set| super::materials::measure(c, set).ok());
        for group in &stage.comparisons {
            let Some(row) = group.rows.iter().find(|row| {
                row.media
                    .iter()
                    .any(|&m| catalog.media[m].path == self.subject)
            }) else {
                continue;
            };
            let source = row.record.as_ref().and_then(|record| {
                let raw = super::renders::proof(c, &record.proof).ok()?;
                let src = Source {
                    file: raw.file,
                    version: raw.version,
                    line: raw.line,
                    section: None,
                    proof: record.proof.clone(),
                };
                self.trail.push(Trace {
                    label: record.caption.clone(),
                    source: src.clone(),
                });
                Some(src)
            });
            for (&v, &m) in group.editions.iter().zip(&row.media) {
                let path = &catalog.media[m].path;
                self.picture(c, path, source.clone());
                let version = &catalog.works[i].identity.versions[v];
                if let Some(pic) = self.images.iter_mut().find(|p| p.media.path == *path) {
                    pic.label = format!(
                        "{} · {}  /  {}",
                        version.label, book.stages[v].name, row.name
                    );
                }
            }
            break;
        }
        Ok(())
    }

    fn picture(&mut self, c: &Catalog, id: &str, src: Option<Source>) {
        if let Some(m) = Media::at(c, id).filter(|m| m.kind == MediaKind::Image) {
            if let Some(p) = self.images.iter_mut().find(|p| p.media.path == id) {
                if p.source.is_none() {
                    p.source = src;
                }
            } else if self.images.len() < 64 {
                self.images.push(Picture {
                    label: m.title.clone(),
                    media: m,
                    source: src,
                });
            } else {
                self.truncated = true;
            }
        }
    }
}

// Order quotations, never rewrite them. A short first reading should include
// a decision, the trade-off, and any explicit limit, before technical detail.
impl Review {
    pub(crate) fn reading(&self) -> impl Iterator<Item = &Statement> {
        self.statements
            .iter()
            .filter(|r| r.origin == Origin::Author || r.kind == Kind::Limit)
    }

    fn prioritize(&mut self) {
        let rank = |s: &Statement| {
            let says = |words: &[&str]| words.iter().any(|x| s.text.contains(x));
            match s.kind {
                Kind::Choice if says(&["为底", "主稿", "决定", "选择了", "定稿"]) => 0,
                Kind::Choice if says(&["为了", "看重", "因为"]) => 1,
                Kind::Choice => 2,
                Kind::Comparison => 3,
                Kind::Cost if says(&["接受", "损失", "牺牲"]) => 4,
                Kind::Cost if says(&["代价", "只能"]) => 5,
                Kind::Cost => 6,
                Kind::Limit if says(&["证据", "未找到"]) => 7,
                Kind::Limit => 8,
                _ => 9,
            }
        };
        self.statements.sort_by_cached_key(rank);
        // One item per role on the first pass. Two notes describing the
        // same decision should never crowd the cost off the first screen.
        let mut seen = std::collections::HashSet::new();
        let mut primary = std::collections::HashSet::new();
        for row in self.reading() {
            let role = match rank(row) {
                0..=2 => 0,
                3 => 1,
                4 => 2,
                5..=6 => 3,
                _ => 4,
            };
            if seen.insert(role) {
                primary.insert(row.text.clone());
            }
        }
        self.statements
            .sort_by_key(|row| !primary.contains(row.text.as_str()));
    }
}

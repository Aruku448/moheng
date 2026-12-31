//! Project-wide projection of the same graph as the local canvas. A card can
//! summarize several carriers. Relations always point at the actual endpoints.
use super::{
    Catalog, Fallible, Focus, Media, MediaKind, Request,
    extract::{Kind, Target},
    graph::{Evidence, Graph, Resolver},
    identity::{self, Identity},
    store,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Serialize)]
pub struct Work {
    pub identity: Identity,
    pub category: &'static str,
    pub caption: String,
    pub aliases: Vec<String>,
    pub inputs: usize,
    pub outputs: usize,
    pub relations: usize,
    pub files: usize,
    pub carriers: Vec<Carrier>,
    // Representative editorial link (often the project's own table of
    // contents). This is NOT treated as evidence of adoption.
    pub reference: Option<String>,
    #[serde(skip)]
    search: String,
}

#[derive(Serialize)]
pub struct Carrier {
    pub path: String,
    pub version: String,
    pub file_id: String,
    pub status: &'static str,
    pub caption: String,
    pub category: &'static str,
    pub reference: Option<String>,
    #[serde(skip)]
    pub(crate) markdown: Option<std::sync::Arc<super::MarkdownFile>>,
    #[serde(skip)]
    terms: Vec<String>,
}
impl Carrier {
    pub(crate) fn decisions(&self) -> Request {
        Request::Decisions(super::decisions::Selection::file(&self.path, &self.file_id))
    }

    pub fn open(&self) -> Request {
        open(&self.path, &self.file_id)
    }
}

#[derive(Clone, Serialize)]
pub struct Side {
    pub title: String,
    pub version: String,
    pub status: &'static str,
    pub work_id: String,
    pub file_id: String,
}

#[derive(Serialize)]
pub struct Relation {
    pub from: String,
    pub to: String,
    pub source: Side,
    pub product: Side,
    pub relation: &'static str,
    pub kind: Kind,
    pub evidence: Vec<Evidence>,
}

#[derive(Serialize)]
pub struct Overview {
    #[serde(skip)]
    pub(crate) panorama: super::panorama::Panorama,
    #[serde(skip)]
    pub(crate) changes: std::sync::Arc<super::Changes>,
    #[serde(skip)]
    pub(crate) presented: std::sync::OnceLock<()>,
    #[serde(skip)]
    pub(crate) position: Option<super::store::position::Position>,
    #[serde(skip)]
    pub(crate) entry: Option<usize>,
    #[serde(skip)]
    pub timeline: super::Timeline,
    pub project: String,
    pub title: String,
    pub files: usize,
    pub media: Vec<Media>,
    pub tracks: Vec<super::Track>,
    pub works: Vec<Work>,
    pub relations: Vec<Relation>,
    pub studio: super::studio::Studio,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub evolutions: Vec<super::evolution::Evolution>,
    pub clues: usize,
    pub skipped_texts: usize,
    pub projects: Vec<String>,
    #[serde(skip)]
    pub lanes: Vec<(&'static str, Vec<usize>)>,
}

fn owner(path: &str) -> &str {
    path.split('/').next().unwrap_or(path)
}
fn ext(path: &str) -> String {
    store::extension(Path::new(path))
}
fn media(e: &str) -> bool {
    MediaKind::of(e).is_some()
        || matches!(e, "blend" | "kra" | "psd" | "glb" | "obj" | "svg" | "pdf")
}
fn category(e: &str, name: &str) -> &'static str {
    if let Some(kind) = MediaKind::of(e) {
        return match kind {
            MediaKind::Image => "图像",
            MediaKind::Audio => "录音",
            MediaKind::Video => "影像",
        };
    }
    match e {
        "blend" | "glb" | "obj" | "bbmodel" | "mtl" => "工程",
        "kra" | "psd" | "svg" => "图像",
        "rs" | "py" | "js" | "mjs" | "cjs" | "ts" | "go" | "sh" | "cpp" | "c" | "h" | "wgsl"
        | "glsl" | "qml" => "代码",
        "md" | "markdown" | "html" | "txt" | "docx" | "pdf" => {
            if name.contains("分镜") {
                "分镜稿"
            } else if name.contains("试映") {
                "试映记录"
            } else if name.contains("试听") {
                "试听记录"
            } else {
                "文稿"
            }
        }
        _ => "资料",
    }
}

#[derive(Default)]
struct Notes {
    labels: BTreeSet<String>,
    extension: Option<String>,
    reference: Option<(usize, String, String)>,
    inputs: usize,
    outputs: usize,
    edges: Vec<usize>,
    leaf: Option<String>,
}
impl Notes {
    fn direct(&self) -> usize {
        self.inputs + self.outputs
    }
    fn describe<'a>(&'a self, item: &'a Identity) -> (&'a str, String, &'static str) {
        let extension = self.extension.clone().unwrap_or_else(|| ext(&item.path));
        let leaf = self
            .leaf
            .as_deref()
            .or_else(|| item.path.rsplit('/').next())
            .unwrap_or("");
        let caption = self
            .reference
            .as_ref()
            .map(|(_, name, _)| name)
            .filter(|name| **name != item.work_title && name.chars().count() > 2)
            .cloned()
            .unwrap_or_else(|| leaf.to_owned());
        let mut role = format!("{} {}", item.work_title, caption);
        if self.labels.contains("分镜") {
            role.push_str(" 分镜");
        }
        let category = category(&extension, &role);
        (leaf, caption, category)
    }
}

// Resolve editorial labels exclusively against the in-memory catalog. In a
// one-hop view only keep notes for the exact paths already on the canvas.
fn collect_labels(
    c: &Catalog,
    resolver: &Resolver,
    id: &str,
    item: &store::Item,
    notes: &mut BTreeMap<String, Notes>,
    project_wide: bool,
) {
    for fact in &item.facts {
        let Target::Local(raw) = &fact.from else {
            continue;
        };
        let end = resolver.resolve(id, &fact.from, fact.label.as_deref());
        if owner(&end.id) != owner(id) || !end.id.contains('/') {
            continue;
        }
        let n = if project_wide {
            notes.entry(end.id.clone()).or_default()
        } else if let Some(n) = notes.get_mut(&end.id) {
            n
        } else {
            continue;
        };
        if !c.items.contains_key(&end.id) {
            let extension = ext(raw);
            // Missing media and named shot logs are records, not files.
            // Ordinary links to absent pages stay in the clues list.
            if media(&extension)
                || (end.status == "仅有记录" && matches!(extension.as_str(), "md" | "markdown"))
            {
                n.extension = Some(extension);
                n.leaf = Path::new(raw)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned);
            }
        }
        if let Some(label) = &fact.label {
            n.labels.insert(label.clone());
            if let Some(hash) = item.hash.as_deref() {
                let source = id.split_once('/').unwrap().1;
                let priority = if source.eq_ignore_ascii_case("README.md") {
                    0
                } else if !source.contains('/') {
                    1
                } else {
                    2
                };
                let entry = (
                    priority,
                    label.clone(),
                    super::graph::proof_id(id, hash, fact.line),
                );
                if n.reference.as_ref().is_none_or(|old| entry < *old) {
                    n.reference = Some(entry);
                }
            }
        }
    }
}

pub(super) fn canvas_labels<'a>(
    c: &Catalog,
    ids: impl Iterator<Item = &'a Identity>,
) -> BTreeMap<String, (String, &'static str)> {
    let ids: Vec<_> = ids.collect();
    let projects: BTreeSet<_> = ids.iter().map(|i| owner(&i.path)).collect();
    let mut notes: BTreeMap<_, _> = ids
        .iter()
        .map(|i| (i.path.clone(), Notes::default()))
        .collect();
    let resolver = Resolver::new(c);
    for (file, item) in &c.items {
        if projects.contains(owner(file)) {
            collect_labels(c, &resolver, file, item, &mut notes, false);
        }
    }
    ids.into_iter()
        .map(|i| {
            let (_, caption, category) = notes[&i.path].describe(i);
            (i.path.clone(), (caption, category))
        })
        .collect()
}

impl Work {
    // File and version queries should lead to the match, even if the overview
    // normally opens a different representative. Carriers[0] wins ties.
    pub fn matching(&self, q: &str) -> Option<(u8, usize)> {
        if q.is_empty() {
            return Some((0, 0));
        }
        self.carriers
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let score = if c.terms.iter().take(2).any(|v| v == q) {
                    0
                } else if c.terms.iter().any(|v| v == q) {
                    1
                } else if c.terms.iter().any(|v| v.contains(q)) {
                    2
                } else if self.search.contains(q) {
                    3
                } else {
                    return None;
                };
                Some((score, i))
            })
            .min()
    }
}
impl Side {
    fn new(id: &Identity) -> Self {
        Self {
            title: id.work_title.clone(),
            version: id.version_label.clone(),
            status: id.status,
            work_id: id.work_id.clone(),
            file_id: id.file_id.clone(),
        }
    }
    pub fn open(&self, path: &str) -> Request {
        open(path, &self.file_id)
    }
}
pub(super) fn open(path: &str, file_id: &str) -> Request {
    Request::Canvas(Focus {
        expected_file: Some(file_id.to_owned()),
        ..Focus::new(path.to_owned())
    })
}

impl Relation {
    pub fn proof(&self) -> Request {
        if self.evidence.len() == 1 {
            Request::Proof(self.evidence[0].key.clone())
        } else {
            Request::Proofs(
                self.evidence
                    .iter()
                    .map(|e| (e.key.clone(), e.file.clone(), e.line))
                    .collect(),
            )
        }
    }
    pub fn code(&self) -> bool {
        matches!(self.kind, Kind::Write | Kind::Read | Kind::Generated)
    }
    pub fn cross(&self) -> bool {
        owner(&self.from) != owner(&self.to)
    }
}

fn work(c: &Catalog, items: Vec<Identity>, notes: &BTreeMap<String, Notes>) -> Work {
    // The highest documented edition is the default entry point, not a claim
    // that a work is finished. Keep all carriers, including earlier versions.
    let latest = &items[0].versions.last().unwrap().id;
    let index = items
        .iter()
        .enumerate()
        .max_by_key(|(_, i)| {
            let n = &notes[&i.path];
            (
                &i.version_id == latest,
                i.revision.is_some(),
                n.direct(),
                matches!(ext(&i.path).as_str(), "md" | "markdown"),
                std::cmp::Reverse(&i.path),
            )
        })
        .unwrap()
        .0;
    let mut aliases = BTreeSet::new();
    let mut inputs = 0;
    let mut outputs = 0;
    for i in &items {
        let n = &notes[&i.path];
        aliases.extend(n.labels.iter().cloned());
        inputs += n.inputs;
        outputs += n.outputs;
    }
    let files = items.len();
    let mut items = items;
    items.swap(0, index);
    let mut relations = BTreeSet::new();
    let mut carriers = Vec::new();
    for item in &items {
        let n = &notes[&item.path];
        relations.extend(n.edges.iter().copied());
        let reference = n.reference.as_ref().map(|(_, _, key)| key.clone());
        let (leaf, caption, category) = n.describe(item);
        let mut terms = vec![
            item.path.to_lowercase(),
            leaf.to_lowercase(),
            item.version_label.to_lowercase(),
        ];
        terms.extend(n.labels.iter().map(|s| s.to_lowercase()));
        terms.push(category.to_owned());
        carriers.push(Carrier {
            markdown: c.markdown(&item.path),
            path: item.path.clone(),
            version: item.version_label.clone(),
            file_id: item.file_id.clone(),
            status: item.status,
            category,
            caption,
            reference,
            terms,
        });
    }
    let identity = items.swap_remove(0);
    let search = identity.work_title.to_lowercase();
    Work {
        identity,
        category: carriers[0].category,
        caption: carriers[0].caption.clone(),
        aliases: aliases.into_iter().collect(),
        inputs,
        outputs,
        files,
        relations: relations.len(),
        reference: carriers[0].reference.clone(),
        carriers,
        search,
    }
}

fn rank(w: &Work) -> (bool, usize, bool, bool, usize) {
    (
        w.identity.versions.len() > 1,
        w.identity.versions.len(),
        w.identity.status == "文件",
        w.identity.version_label != "未标版本",
        w.aliases.len() + w.inputs + w.outputs,
    )
}

// Sections are presentation hints. No edges are inferred from the layout.
fn highlights(works: &[Work]) -> Vec<(&'static str, Vec<usize>)> {
    let mut groups: [Vec<usize>; 5] = Default::default();
    for (i, w) in works.iter().enumerate() {
        let group = if w.identity.versions.len() > 1 {
            0
        } else if matches!(w.category, "分镜稿" | "试映记录" | "影像" | "图像" | "工程")
        {
            1
        } else if matches!(w.category, "试听记录" | "录音")
            || [
                "声音", "音频", "逐词", "唱片", "听读", "演出", "歌词", "排练", "诗译",
            ]
            .iter()
            .any(|s| w.identity.work_title.contains(s))
        {
            2
        } else if w.category == "文稿" {
            3
        } else {
            4
        };
        groups[group].push(i);
    }
    let mut out = vec![];
    for (label, mut items) in [
        "多版作品",
        "影像与分镜",
        "声音与演出",
        "文稿与记录",
        "制作与工具",
    ]
    .into_iter()
    .zip(groups)
    {
        if items.is_empty() {
            continue;
        }
        // Prefer a small, varied selection in each lane. Everything, including
        // unlinked files, remains addressable in the material browser.
        let mut seen = BTreeSet::new();
        let mut other = Vec::new();
        items.retain(|&i| {
            if seen.insert(works[i].category) {
                true
            } else {
                other.push(i);
                false
            }
        });
        if label == "影像与分镜" {
            items.sort_by_key(|&i| match works[i].category {
                "分镜稿" => 0,
                "试映记录" => 1,
                "影像" => 2,
                _ => 3,
            });
        }
        items.extend(other);
        items.truncate(6);
        out.push((label, items));
    }
    out
}

impl Overview {
    pub fn load(subject: &str) -> Fallible<Self> {
        Self::from_catalog(&store::load(&[])?, subject)
    }
    pub(super) fn for_canvas(c: &Catalog, subject: &str) -> Fallible<Self> {
        let mut map = Self::from_catalog(c, subject)?;
        map.timeline = super::Timeline::reverse(c, &map.media);
        map.panorama = super::panorama::Panorama::build(&map);
        map.changes = std::sync::Arc::new(super::Changes::compare(c, &map));
        Ok(map)
    }
    pub(super) fn from_catalog(c: &Catalog, subject: &str) -> Fallible<Self> {
        let resolver = Resolver::new(c);
        let graph = Graph::build(&resolver);
        let selected = graph.subject(&resolver, subject)?;
        let project = owner(&selected).to_owned();
        if !c.roots.iter().any(|r| r.name == project) {
            return Err("项目未登记".into());
        }
        let belongs = |s: &str| s.contains('/') && owner(s) == project;
        let mut notes = BTreeMap::<String, Notes>::new();
        let mut records = BTreeSet::new();
        let mut files = 0;
        let mut skipped_texts = 0;
        for (id, item) in &c.items {
            if !belongs(id) {
                continue;
            }
            files += 1;
            if store::readable(Path::new(id)) && item.hash.is_none() {
                skipped_texts += 1;
            }
            notes.entry(id.clone()).or_default();
            collect_labels(c, &resolver, id, item, &mut notes, true);
        }
        records.extend(
            notes
                .iter()
                .filter(|(_, n)| n.extension.is_some())
                .map(|(path, _)| path.clone()),
        );
        let mut direct = vec![];
        let mut references = vec![];
        let mut clues = 0;
        for edge in graph.edges {
            if !belongs(&edge.from.id) && !belongs(&edge.to.id) {
                continue;
            }
            if edge.kind.clue() {
                clues += 1;
                if edge.kind == Kind::Reference && belongs(&edge.from.id) && belongs(&edge.to.id) {
                    references.push(edge);
                }
                continue;
            }
            for end in [&edge.from, &edge.to] {
                if belongs(&end.id) && !c.items.contains_key(&end.id) {
                    records.insert(end.id.clone());
                }
            }
            let from = notes.entry(edge.from.id.clone()).or_default();
            from.outputs += 1;
            from.edges.push(direct.len());
            let to = notes.entry(edge.to.id.clone()).or_default();
            to.inputs += 1;
            to.edges.push(direct.len());
            direct.push(edge);
        }
        let identities = identity::project_identities(c, &project, &records);
        let mut families: BTreeMap<String, Vec<Identity>> = BTreeMap::new();
        let mut sides = BTreeMap::new();
        for item in identities {
            sides.insert(item.path.clone(), Side::new(&item));
            families.entry(item.work_id.clone()).or_default().push(item);
        }
        let mut side = |e: &super::Endpoint| {
            let mut s = sides
                .entry(e.id.clone())
                .or_insert_with(|| Side::new(&identity::identify(c, &e.id)))
                .clone();
            s.status = e.status;
            s
        };
        let mut relations = direct
            .into_iter()
            .map(|e| Relation {
                source: side(&e.from),
                product: side(&e.to),
                from: e.from.id,
                to: e.to.id,
                relation: e.relation,
                kind: e.kind,
                evidence: e.evidence,
            })
            .collect::<Vec<_>>();
        relations.sort_by_key(|edge| {
            let kind = match edge.kind {
                Kind::Adopted => 0,
                Kind::Basis => 1,
                Kind::Embed => 2,
                Kind::Generated => 3,
                _ => 4,
            };
            (
                kind,
                edge.source.version == "未标版本" && edge.product.version == "未标版本",
                !edge.cross(),
            )
        });
        let mut works = families
            .into_values()
            .map(|items| work(c, items, &notes))
            .collect::<Vec<_>>();
        works.sort_by(|a, b| {
            rank(b)
                .cmp(&rank(a))
                .then_with(|| a.identity.path.cmp(&b.identity.path))
        });
        let lanes = highlights(&works);
        let title = c
            .items
            .get(&format!("{project}/README.md"))
            .and_then(|i| i.title.clone())
            .unwrap_or_else(|| project.clone());
        let media = Media::list(c, &project);
        let tracks = super::tracklist::read(c, &project);
        let studio = super::studio::build(c, &works, &relations, references, &media);
        let evolutions = super::evolution::collect(c, &resolver, &works, &relations, &media);
        Ok(Self {
            panorama: Default::default(),
            changes: Default::default(),
            presented: Default::default(),
            position: c.position(&project),
            entry: works
                .iter()
                .position(|w| w.carriers.iter().any(|f| f.path == selected)),
            timeline: Default::default(),
            studio,
            evolutions,
            project,
            title,
            files,
            media,
            tracks,
            works,
            relations,
            clues,
            skipped_texts,
            lanes,
            projects: c.roots.iter().map(|r| r.name.clone()).collect(),
        })
    }
}

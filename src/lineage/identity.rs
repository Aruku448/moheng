//! A work family is a conservative, local grouping. A numbered edition may
//! have several carriers; changing a carrier's bytes only changes its revision.
//! No filesystem access: all paths and proofs come from the selected catalog.
mod directories;
use super::{
    extract::Target,
    graph::{Resolver, external_record, proof_id},
    store::{Catalog, Item, extension},
};
use regex::Regex;
use serde::Serialize;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{LazyLock, OnceLock},
};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Identity {
    pub work_id: String,
    pub work_title: String,
    pub version_id: String,
    pub version_label: String,
    pub file_id: String,
    pub path: String,
    pub status: &'static str,
    pub revision: Option<String>,
    pub basis: String,
    pub versions: Vec<Version>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Version {
    pub id: String,
    pub label: String,
    /// Navigable catalog paths or external record IDs. A record never implies file access.
    pub files: Vec<String>,
    pub proof: Option<String>,
    /// A versioned directory has one description, independent of which
    /// carrier was selected. Other kinds of version have no such entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide: Option<String>,
}

fn key(kind: &str, parts: &[&str]) -> String {
    let mut hash = blake3::Hasher::new();
    for p in parts {
        hash.update(&(p.len() as u64).to_le_bytes());
        hash.update(p.as_bytes());
    }
    format!("{kind}-{}", &hash.finalize().to_hex()[..24])
}
fn scope(c: &Catalog, id: &str) -> String {
    let project = id.split('/').next().unwrap_or(id);
    c.roots
        .iter()
        .find(|r| r.name == project)
        .map(|r| r.dir.to_string_lossy().into_owned())
        .unwrap_or_else(|| project.to_owned())
}

pub(super) fn file_id(c: &Catalog, id: &str) -> String {
    let root = scope(c, id);
    if let Some(item) = c.items.get(id) {
        key("file", &[&root, item.identity.as_deref().unwrap_or(id)])
    } else {
        // Different link labels for the same opaque record do not make new files.
        key(
            "record",
            &[&root, external_record(id).map_or(id, |(_, digest)| digest)],
        )
    }
}

#[derive(Clone, Debug)]
struct Number {
    ordinal: u32,
    series: &'static str,
    label: String,
}

pub(super) fn ordinal(s: &str) -> Option<u32> {
    if let Ok(n) = s.parse() {
        return Some(n);
    }
    let digit = |s: &str| {
        ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"]
            .iter()
            .position(|&d| d == s)
            .map(|v| v as u32)
    };
    if let Some((a, b)) = s.split_once('十') {
        let tens = if a.is_empty() { 1 } else { digit(a)? };
        return Some(tens * 10 + if b.is_empty() { 0 } else { digit(b)? });
    }
    digit(s)
}

// Deliberately restrict Roman numerals to separated filename suffixes. For
// example, the V in a product name must not silently mean a fifth draft.
fn number(s: &str) -> Option<Number> {
    if let Some(n) = s.strip_prefix(['V', 'v'])
        && n.as_bytes().first().is_some_and(u8::is_ascii_digit)
    {
        return Some(Number {
            ordinal: n.parse().ok()?,
            series: "v",
            label: s.to_ascii_uppercase(),
        });
    }
    if s == "初稿" {
        return Some(Number {
            ordinal: 1,
            series: "稿",
            label: s.into(),
        });
    }
    if let Some(n) = s.strip_prefix('第') {
        let series = if n.ends_with('稿') { "稿" } else { "版" };
        return Some(Number {
            ordinal: ordinal(n.strip_suffix(series)?)?,
            series,
            label: s.into(),
        });
    }
    let roman = s.to_ascii_uppercase();
    let n = [
        "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII", "XIII", "XIV",
        "XV", "XVI", "XVII", "XVIII", "XIX", "XX",
    ]
    .iter()
    .position(|&s| s == roman)?;
    Some(Number {
        ordinal: n as u32 + 1,
        series: "roman",
        label: roman,
    })
}

static TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:[-_.\s]+(v[0-9]{1,6}|[ivx]{1,5})|(初稿|第[〇一二三四五六七八九十0-9]{1,4}[稿版]))$").unwrap()
});
static DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?:^|[·／/\s*])\p{Han}{0,8}(初稿|第[〇一二三四五六七八九十0-9]{1,4}[稿版])(?:$|[／/\s*·])").unwrap()
});

fn split_tag(value: &str) -> (&str, Option<Number>) {
    if let Some(cap) = TAIL.captures(value) {
        let base = value[..cap.get(0).unwrap().start()].trim_end_matches([' ', '·', '_', '-', '.']);
        if !base.is_empty() {
            let tag = cap.get(1).or_else(|| cap.get(2)).unwrap().as_str();
            if let Some(n) = number(tag) {
                return (base, Some(n));
            }
        }
    }
    (value, None)
}

fn carrier(p: &Path) -> &'static str {
    match extension(p).as_str() {
        "md" | "markdown" | "html" | "pdf" | "txt" | "docx" => "文稿",
        "webm" | "mp4" | "mkv" | "mov" => "影像",
        "flac" | "mp3" | "ogg" | "wav" => "录音",
        "jpg" | "jpeg" | "png" | "webp" | "svg" => "图像",
        "blend" | "kra" | "psd" | "glb" | "obj" => "工程",
        _ => "",
    }
}
pub(super) fn origin<'a>(id: &'a str, item: &'a Item) -> &'a Path {
    Path::new(if item.origin.is_empty() {
        id
    } else {
        &item.origin
    })
}
fn stem(path: &Path) -> &str {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or("")
}

/// Only live for one catalog revision. Graph, neighborhood and panorama
/// must agree on the same guide, even when hundreds of trials refer to it.
#[derive(Default)]
pub(super) struct DirectoryIndex(OnceLock<BTreeMap<String, directories::Editions>>);

fn editions<'a>(c: &'a Catalog, project: &str) -> Option<&'a directories::Editions> {
    c.directories
        .0
        .get_or_init(|| {
            c.roots
                .iter()
                .map(|root| {
                    let p = Project::new(c, &root.name);
                    (root.name.clone(), directories::Editions::collect(&p))
                })
                .collect()
        })
        .get(project)
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct EditionLocation {
    pub work_id: String,
    pub version_id: String,
    pub label: String,
    pub title: String,
}

impl EditionLocation {
    pub(crate) fn find(&self, map: &super::Overview) -> Option<(usize, usize)> {
        let book = map
            .evolutions
            .iter()
            .find(|b| map.works[b.work].identity.work_id == self.work_id)?;
        let k = map.works[book.work]
            .identity
            .versions
            .iter()
            .position(|v| v.id == self.version_id)?;
        Some((book.work, k))
    }
}

pub(super) fn location(c: &Catalog, path: &str) -> Option<EditionLocation> {
    let item = c.items.get(path)?;
    let (project, _) = path.split_once('/')?;
    editions(c, project)?.locate(origin(path, item))
}

pub(super) fn edition_guide<'a>(c: &'a Catalog, path: &str) -> Option<&'a String> {
    let item = c.items.get(path)?;
    let (project, _) = path.split_once('/')?;
    editions(c, project)?.guide(origin(path, item))
}

// Share only within the current immutable catalog. A single lookup need not
// resolve any references when the file itself declares the edition.
struct Project<'a> {
    catalog: &'a Catalog,
    prefix: String,
    scope: String,
    resolver: OnceCell<Resolver<'a>>,
    drafts: OnceCell<BTreeMap<String, String>>,
}

impl<'a> Project<'a> {
    fn new(catalog: &'a Catalog, name: &str) -> Self {
        Self {
            catalog,
            prefix: format!("{name}/"),
            scope: scope(catalog, name),
            resolver: OnceCell::new(),
            drafts: OnceCell::new(),
        }
    }

    fn files(&self) -> impl Iterator<Item = (&String, &Item)> {
        self.catalog
            .items
            .range(self.prefix.clone()..)
            .take_while(|(id, _)| id.starts_with(&self.prefix))
    }

    fn resolver(&self) -> &Resolver<'a> {
        self.resolver.get_or_init(|| Resolver::new(self.catalog))
    }

    // A bare name alone never implies v1. Keep the first explicit witness
    // in the same deterministic order as the catalog.
    fn first_draft(&self, id: &str) -> Option<String> {
        self.drafts
            .get_or_init(|| {
                let mut proofs = BTreeMap::new();
                for (source, item) in self.files() {
                    let Some(hash) = &item.hash else { continue };
                    for f in &item.facts {
                        if f.label.as_deref() == Some("初稿") {
                            let target = self.resolver().resolve(source, &f.from, None);
                            proofs
                                .entry(target.id)
                                .or_insert_with(|| proof_id(source, hash, f.line));
                        }
                    }
                }
                proofs
            })
            .get(id)
            .cloned()
    }
}

#[derive(Clone)]
struct Edition {
    work: String,
    title: String,
    number: Number,
    basis: &'static str,
    proof: Option<String>,
    spelling: String,
}

fn edition(project: &Project, id: &str, item: &Item) -> Option<Edition> {
    let file = origin(id, item);
    let class = carrier(file);
    if class.is_empty() {
        return None;
    }
    let (base, suffix) = split_tag(stem(file));
    let title = item.title.as_deref().unwrap_or(base);
    let (title, heading) = split_tag(title);
    let declared = heading.or_else(|| {
        static QUOTED_TITLE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new("《[^《》]*》").unwrap());
        let subtitle = item.subtitle.as_deref()?;
        // Punctuation and edition labels inside a cited title belong to the
        // cited work. Only read declarations outside those brackets.
        let subtitle = QUOTED_TITLE.replace_all(subtitle, " ");
        if subtitle.contains(['[', '。', '，', '?', '？']) {
            return None;
        }
        let cap = DECLARATION.captures(&subtitle)?;
        number(&cap[1])
    });
    let mut proof = None;
    let (number, basis) = match (suffix, declared) {
        (Some(a), Some(b))
            if a.ordinal == b.ordinal && (a.series == "roman" || a.series == b.series) =>
        {
            (b, "文件名与标题或副标题中的版次一致")
        }
        (Some(_), Some(_)) => return None,
        (Some(n), None) => (n, "按同目录、同名词干和版号推测"),
        (None, Some(n)) => (n, "标题或副标题标注了版次"),
        (None, None) if item.title.is_some() => {
            proof = Some(project.first_draft(id)?);
            (number("初稿")?, "同项目的链接明确标注初稿")
        }
        _ => return None,
    };
    // Family keys include the medium and publication series. Keep a storyboard
    // and a screening apart even if both happen to be numbered one.
    let folder = file.parent()?.to_str()?;
    let series = if number.series == "roman" {
        "稿"
    } else {
        number.series
    };
    let work = key("work", &[&project.scope, folder, base, class, series]);
    Some(Edition {
        work,
        title: title.into(),
        number,
        basis,
        proof,
        spelling: stem(file).to_owned(),
    })
}

fn version_id(work: &str, n: u32) -> String {
    key("version", &[work, &n.to_string()])
}

impl Identity {
    fn finish(&mut self, edition: &Edition, versions: &BTreeMap<u32, Version>) {
        self.work_id = edition.work.clone();
        self.work_title = edition.title.clone();
        self.version_id = version_id(&self.work_id, edition.number.ordinal);
        self.basis = edition.basis.into();
        self.versions = versions.values().cloned().collect();
        if let Some(active) = self.versions.iter_mut().find(|v| v.id == self.version_id) {
            self.version_label = active.label.clone();
            if let Some(i) = active.files.iter().position(|p| p == &self.path) {
                active.files[..=i].rotate_right(1);
            }
        }
    }
}

fn add(versions: &mut BTreeMap<u32, Version>, e: &Edition, path: &str) {
    let v = versions.entry(e.number.ordinal).or_insert_with(|| Version {
        id: version_id(&e.work, e.number.ordinal),
        label: e.number.label.clone(),
        files: vec![],
        proof: e.proof.clone(),
        guide: None,
    });
    if v.proof.is_none() {
        v.proof = e.proof.clone()
    }
    if e.number.series != "roman" {
        v.label = e.number.label.clone();
    }
    v.files.push(path.to_owned());
}

#[derive(Default)]
struct Family {
    versions: BTreeMap<u32, Version>,
    names: BTreeMap<u32, (String, Vec<String>)>,
    title: Option<String>,
    conflict: Option<&'static str>,
}

impl Family {
    fn include(&mut self, id: &str, item: &Item, e: &Edition) {
        if self.conflict.is_some() {
            return;
        }
        // A sequence of differently titled journal entries can also have
        // Roman suffixes. A shared stem alone does not make them revisions.
        if item.title.is_some() {
            if self.title.as_ref().is_some_and(|t| t != &e.title) {
                self.conflict = Some("同名系列的标题不同，保留独立文件");
                return;
            }
            self.title = Some(e.title.clone());
        }
        // Duplicate numbering with two spellings or two files of one format
        // is ambiguous. Do not silently pick a winner.
        let seen = self
            .names
            .entry(e.number.ordinal)
            .or_insert_with(|| (e.spelling.clone(), Vec::new()));
        let ext = extension(origin(id, item));
        if seen.0 != e.spelling || seen.1.contains(&ext) {
            self.conflict = Some("版号重复，保留独立文件");
            return;
        }
        seen.1.push(ext);
        add(&mut self.versions, e, id);
    }

    fn apply(&self, active: &Edition, out: &mut Identity) {
        if let Some(reason) = self.conflict {
            out.basis = reason.into();
            return;
        }
        out.finish(active, &self.versions);
        if let Some(title) = &self.title {
            out.work_title.clone_from(title);
        }
    }
}

fn local(project: &Project, id: &str, item: &Item, out: &mut Identity) {
    let Some(active) = edition(project, id, item) else {
        return;
    };
    let current = origin(id, item);
    let base = split_tag(stem(current)).0;
    let mut family = Family::default();
    for (other, v) in project.files() {
        let file = origin(other, v);
        if file.parent() == current.parent()
            && split_tag(stem(file)).0 == base
            && let Some(e) = edition(project, other, v)
            && e.work == active.work
        {
            family.include(other, v, &e);
            if family.conflict.is_some() {
                break;
            }
        }
    }
    family.apply(&active, out);
}

// A production log may list external shot revisions in a table. Require a
// shot number and revision in the text AND a matching path component. Paths
// are only strings from the evidence, never opened or canonicalized.
fn shot(label: &str, row: &str, raw: &str) -> Option<(String, String, Number)> {
    static SHOT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^第\s*([0-9]+)\s*镜\s*(V[0-9]+)(?:\s*动作记录)?$").unwrap()
    });
    static PREFIX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*\|?\s*第\s*([0-9]+)\s*镜\s*\[V[0-9]+\]").unwrap());
    let (num, tag) = if let Some(c) = SHOT.captures(label) {
        (c[1].to_owned(), number(&c[2])?)
    } else {
        let n = number(label)?;
        if n.series != "v" {
            return None;
        }
        (PREFIX.captures(row)?[1].to_owned(), n)
    };
    let p = Path::new(raw);
    if !p.is_absolute() {
        return None;
    }
    for ancestor in p.ancestors() {
        let (name, version) = split_tag(stem(ancestor));
        if name.split(['-', '_', ' ']).next() == Some(num.as_str())
            && version.is_some_and(|v| v.series == "v" && v.ordinal == tag.ordinal)
        {
            return Some((
                ancestor.parent()?.to_str()?.into(),
                format!("第 {num} 镜"),
                tag,
            ));
        }
    }
    None
}

#[derive(Default)]
struct Shots {
    work_of: BTreeMap<String, String>,
    members: BTreeMap<String, Vec<(String, Edition)>>,
}

impl Shots {
    fn collect(project: &Project) -> Self {
        let mut found = Vec::new();
        for (source, item) in project.files() {
            let Some(hash) = &item.hash else { continue };
            for f in &item.facts {
                let (Target::Local(raw), Some(label)) = (&f.from, &f.label) else {
                    continue;
                };
                if !label.contains(['V', 'v']) {
                    continue;
                }
                let Some((folder, title, number)) = shot(label, &f.quote, raw) else {
                    continue;
                };
                let endpoint = project.resolver().resolve(source, &f.from, Some(label));
                if endpoint.status != "仅有记录" {
                    continue;
                }
                let work = key("work", &[&project.scope, &folder, &title]);
                let e = Edition {
                    work,
                    title,
                    number,
                    basis: "镜号、版号和记录路径相符，未读取外部文件",
                    proof: Some(proof_id(source, hash, f.line)),
                    spelling: raw.clone(),
                };
                found.push((f.kind, endpoint.id, e));
            }
        }
        // Prefer an adoption or basis over a log link when switching editions.
        found.sort_by_key(|(kind, _, _)| *kind);
        let mut index = Self::default();
        let mut seen = BTreeSet::new();
        for (_, path, e) in found {
            if seen.insert((e.work.clone(), path.clone())) {
                index
                    .work_of
                    .entry(path.clone())
                    .or_insert_with(|| e.work.clone());
                index
                    .members
                    .entry(e.work.clone())
                    .or_default()
                    .push((path, e));
            }
        }
        index
    }

    fn apply(&self, out: &mut Identity) {
        let Some(work) = self.work_of.get(&out.path) else {
            return;
        };
        let group = &self.members[work];
        let Some((id, active)) = group.iter().find(|(p, _)| p == &out.path) else {
            return;
        };
        // A log and a render can both bear the same number. The selected
        // carrier supplies the proof for the current version.
        let mut versions = BTreeMap::new();
        add(&mut versions, active, id);
        for (path, e) in group {
            if path != id {
                add(&mut versions, e, path);
            }
        }
        out.finish(active, &versions);
    }
}

fn independent(c: &Catalog, id: &str) -> Identity {
    let item = c.items.get(id);
    let external = item.is_none() && external_record(id).is_some();
    let status = if item.is_some() {
        "文件"
    } else if external {
        "仅有记录"
    } else if !id.contains('/') {
        "项目"
    } else {
        "未收录"
    };
    let file_id = file_id(c, id);
    let revision = item.and_then(|v| v.hash.clone());
    let work_id = key("work", &[&file_id]);
    let version_id = key(
        "version",
        &[&work_id, revision.as_deref().unwrap_or("unknown")],
    );
    let name = external_record(id)
        .map(|(s, _)| s)
        .unwrap_or_else(|| id.rsplit('/').next().unwrap_or(id));
    let work_title = item
        .and_then(|v| v.title.clone())
        .unwrap_or_else(|| name.into());
    let version_label = "未标版本".to_owned();
    Identity {
        work_id,
        work_title,
        file_id,
        revision,
        path: id.into(),
        status,
        basis: if item.is_some() {
            "缺少明确版次，独立保留"
        } else {
            "只有登记或引用，原件未核验"
        }
        .into(),
        versions: vec![Version {
            id: version_id.clone(),
            label: version_label.clone(),
            files: vec![id.to_owned()],
            proof: None,
            guide: None,
        }],
        version_id,
        version_label,
    }
}

pub(super) fn identify(c: &Catalog, id: &str) -> Identity {
    let mut out = independent(c, id);
    let Some((name, _)) = id.split_once('/') else {
        return out;
    };
    let project = Project::new(c, name);
    if let Some(item) = c.items.get(id) {
        if !directories::candidate(origin(id, item))
            || !editions(c, name).is_some_and(|d| d.apply(&mut out))
        {
            local(&project, id, item, &mut out)
        }
    } else if external_record(id).is_some() {
        Shots::collect(&project).apply(&mut out)
    }
    out
}

pub(super) fn recorded_edition(c: &Catalog, path: &str) -> Option<u32> {
    editions(c, path.split_once('/')?.0)?.ordinal(path)
}

pub(super) fn prior_guide(c: &Catalog, source: &str, ordinal: u32) -> Option<String> {
    let (project, _) = source.split_once('/')?;
    editions(c, project)?.predecessor(source, ordinal)
}

/// Classify each file once, then copy just its family into its identity.
/// The record filter controls returned paths, not the other known editions
/// or the witnesses available when opening those records.
pub(super) fn project_identities(
    c: &Catalog,
    project: &str,
    records: &BTreeSet<String>,
) -> Vec<Identity> {
    let directories = editions(c, project);
    let project = Project::new(c, project);
    let mut families: BTreeMap<String, Family> = BTreeMap::new();
    let mut files = Vec::new();
    for (id, item) in project.files() {
        let active = (!directories.is_some_and(|d| d.contains(id)))
            .then(|| edition(&project, id, item))
            .flatten();
        if let Some(e) = &active {
            families
                .entry(e.work.clone())
                .or_default()
                .include(id, item, e);
        }
        files.push((id, active));
    }
    let mut result = Vec::with_capacity(files.len());
    for (id, active) in files {
        let mut out = independent(c, id);
        if let Some(e) = active {
            families[&e.work].apply(&e, &mut out);
        } else if let Some(dirs) = directories {
            dirs.apply(&mut out);
        }
        result.push(out);
    }
    let shots = OnceCell::new();
    for id in records {
        if !id.starts_with(&project.prefix) || c.items.contains_key(id) {
            continue;
        }
        let mut out = independent(c, id);
        if external_record(id).is_some() {
            shots
                .get_or_init(|| Shots::collect(&project))
                .apply(&mut out);
        }
        result.push(out);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lineage::extract::{Fact, Kind};
    use serde_json::json;

    fn catalog(paths: &[&str]) -> Catalog {
        let mut c: Catalog = serde_json::from_value(json!({
            "roots":[{"name":"A", "dir":"/A", "aliases":["a"]}],
            "root_keys":[], "items":{}, "skipped":0
        }))
        .unwrap();
        for p in paths {
            let item = serde_json::from_value(json!({
                "stamp":"", "identity":p, "origin":p, "hash":"before", "facts":[], "previous":[]
            }))
            .unwrap();
            c.items.insert((*p).into(), item);
        }
        c
    }

    #[test]
    fn overview_matches_exact_edition_and_rejects_a_reused_path() {
        use crate::lineage::{Neighborhood, Overview, Request};
        let old = "A/story-v01.md";
        let latest = "A/story-v02.md";
        let mut c = catalog(&[old, latest]);
        let map = Overview::from_catalog(&c, "A").unwrap();
        assert_eq!(map.works.len(), 1);
        let work = &map.works[0];
        assert_eq!(work.carriers[work.matching("").unwrap().1].path, latest);
        let (_, index) = work.matching("story-v01.md").unwrap();
        let Request::Canvas(focus) = work.carriers[index].open() else {
            panic!("expected a local canvas");
        };
        assert_eq!(focus.subject, old);
        assert_eq!(
            focus.expected_file.as_deref(),
            Some(file_id(&c, old).as_str())
        );
        c.items.get_mut(old).unwrap().identity = Some("replacement".into());
        let error = Neighborhood::from_catalog(&c, focus).err().unwrap();
        assert!(error.to_string().contains("复用"));
    }

    fn check_batch(c: &Catalog, records: &BTreeSet<String>) {
        let mut expected: BTreeSet<_> = c
            .items
            .keys()
            .chain(records)
            .filter(|id| id.starts_with("A/"))
            .cloned()
            .collect();
        for result in project_identities(c, "A", records) {
            assert!(
                expected.remove(&result.path),
                "unexpected or duplicate {}",
                result.path
            );
            assert_eq!(result, identify(c, &result.path));
        }
        assert!(expected.is_empty(), "omitted {expected:?}");
    }

    #[test]
    fn project_batch_preserves_each_carrier_proof_and_conflict() {
        let mut c = catalog(&[
            "A/story.md",
            "A/story-ii.md",
            "A/story-ii.pdf",
            "A/story-iii.md",
            "A/cut-v1.md",
            "A/cut-v01.md",
            "A/log-ii.md",
            "A/log-iii.md",
            "A/unknown.rs",
            "A2/story-ii.md",
            "B/story.md",
        ]);
        for name in ["A/story.md", "A/story-ii.md", "A/story-iii.md"] {
            c.items.get_mut(name).unwrap().title = Some("雨".into());
        }
        c.items.get_mut("A/log-ii.md").unwrap().title = Some("排练".into());
        c.items.get_mut("A/log-iii.md").unwrap().title = Some("演出".into());
        let mut moved = c.items.remove("A/story-ii.md").unwrap();
        moved.previous.push("A/story-ii.md".into());
        c.items.insert("A/sub/renamed.md".into(), moved);
        let mut fact = Fact::new(
            Target::Local("story.md".into()),
            Target::Here,
            Kind::Reference,
            4,
            "[初稿](story.md)",
        );
        fact.label = Some("初稿".into());
        c.items.get_mut("A/story-iii.md").unwrap().facts.push(fact);
        check_batch(
            &c,
            &BTreeSet::from([
                "A/story.md".into(),
                "A/missing.md".into(),
                "A2/missing.md".into(),
                "B".into(),
            ]),
        );
    }

    #[test]
    fn family_requires_a_matching_scope_stem_and_edition() {
        let mut c = catalog(&[
            "A/story.md",
            "A/story-iv.md",
            "A/story-v.md",
            "A/poem-iv.md",
            "A/book/story-iii.md",
            "B/story-iii.md",
        ]);
        for item in c.items.values_mut() {
            item.title = Some("同名作品".into());
        }
        c.items.get_mut("A/story-iv.md").unwrap().subtitle = Some("第四稿".into());
        let fourth = identify(&c, "A/story-iv.md");
        assert_eq!(fourth.versions.len(), 2);
        assert_eq!(fourth.version_label, "第四稿");
        assert_ne!(fourth.work_id, identify(&c, "A/poem-iv.md").work_id);
        assert_ne!(fourth.work_id, identify(&c, "A/story.md").work_id);

        let mut fact = Fact::new(
            Target::Local("story.md".into()),
            Target::Here,
            Kind::Reference,
            2,
            "[初稿](story.md)",
        );
        fact.label = Some("初稿".into());
        c.items.get_mut("A/story-v.md").unwrap().facts.push(fact);
        let first = identify(&c, "A/story.md");
        assert_eq!(first.work_id, fourth.work_id);
        assert_eq!(first.versions.len(), 3);
        assert_eq!(
            first.versions[0].proof,
            Some(proof_id("A/story-v.md", "before", 2))
        );
    }

    #[test]
    fn named_version_survives_edits_and_moves_across_carriers() {
        let mut c = catalog(&["A/text-v01.md", "A/text-v01.pdf", "A/text-v01.mp4"]);
        let original = identify(&c, "A/text-v01.md");
        let pdf = identify(&c, "A/text-v01.pdf");
        assert_eq!(original.versions[0].files.len(), 2);
        assert_eq!(original.version_id, pdf.version_id);
        assert_ne!(original.file_id, pdf.file_id);
        assert_ne!(original.work_id, identify(&c, "A/text-v01.mp4").work_id);
        let mut moved = c.items.remove("A/text-v01.md").unwrap();
        moved.hash = Some("after".into());
        c.items.insert("A/folder/renamed.md".into(), moved);
        let after = identify(&c, "A/folder/renamed.md");
        assert_eq!(original.work_id, after.work_id);
        assert_eq!(original.version_id, after.version_id);
        assert_eq!(original.file_id, after.file_id);
        assert_ne!(original.revision, after.revision);
        assert_eq!(after.versions[0].files[0], "A/folder/renamed.md");
    }

    #[test]
    fn conflicting_numbers_do_not_merge() {
        let mut c = catalog(&["A/draft-v01.md", "A/draft-v1.md", "A/book-iv.md"]);
        c.items.get_mut("A/book-iv.md").unwrap().title = Some("书 第三稿".into());
        assert_ne!(
            identify(&c, "A/draft-v01.md").version_id,
            identify(&c, "A/draft-v1.md").version_id
        );
        assert_eq!(identify(&c, "A/book-iv.md").version_label, "未标版本");
    }

    #[test]
    fn journal_entries_and_identical_titles_in_different_series_stay_distinct() {
        let mut c = catalog(&[
            "A/log-ii.md",
            "A/log-iii.md",
            "A/film.md",
            "A/film-v01.md",
            "A/notes.md",
        ]);
        for (path, title) in [
            ("A/log-ii.md", "排练"),
            ("A/log-iii.md", "演出"),
            ("A/film.md", "雨"),
            ("A/film-v01.md", "雨 V01"),
            ("A/notes.md", "后记"),
        ] {
            c.items.get_mut(path).unwrap().title = Some(title.into());
        }
        c.items.get_mut("A/film.md").unwrap().subtitle =
            Some("**《初稿，雨》分镜 ／ 第一版**".into());
        c.items.get_mut("A/notes.md").unwrap().subtitle = Some("《雨 第三稿》".into());
        assert_ne!(
            identify(&c, "A/log-ii.md").work_id,
            identify(&c, "A/log-iii.md").work_id
        );
        assert_eq!(identify(&c, "A/notes.md").version_label, "未标版本");
        let storyboard = identify(&c, "A/film.md");
        assert_eq!(storyboard.version_label, "第一版");
        assert_ne!(storyboard.work_id, identify(&c, "A/film-v01.md").work_id);
    }

    #[test]
    fn shot_records_require_agreeing_shot_and_version_without_assuming_a_file() {
        let row = "| 第 16 镜 [V03](...) → [V04](...) |";
        assert!(shot("V04", row, "/shots/16-v04/README.md").is_some());
        assert!(shot("V04", row, "/shots/17-v04/README.md").is_none());
        assert!(shot("V04", row, "/shots/16-v03/README.md").is_none());
        let mut c = catalog(&["A/log.md", "A/screen.md"]);
        let mut log = Fact::new(
            Target::Local("/shots/16-v03/README.md".into()),
            Target::Here,
            Kind::Reference,
            3,
            row,
        );
        log.label = Some("V03".into());
        let mut later = log.clone();
        later.from = Target::Local("/shots/16-v04/README.md".into());
        later.label = Some("V04".into());
        let mut adopted = Fact::new(
            Target::Local("/shots/16 sample v04.blend".into()),
            Target::Here,
            Kind::Adopted,
            5,
            "采用第 16 镜 V04",
        );
        adopted.label = Some("第 16 镜 V04".into());
        let start = Resolver::new(&c).resolve("A/log.md", &log.from, log.label.as_deref());
        c.items.get_mut("A/log.md").unwrap().facts = vec![log, later];
        c.items.get_mut("A/screen.md").unwrap().facts = vec![adopted];
        let record = identify(&c, &start.id);
        assert_eq!(record.status, "仅有记录");
        assert!(record.revision.is_none());
        assert_eq!(record.versions.len(), 2);
        let next = &record.versions[1];
        assert_eq!(next.files.len(), 2);
        assert!(next.files[0].contains("第 16 镜 V04"));
        assert_eq!(next.proof, Some(proof_id("A/screen.md", "before", 5)));
        check_batch(&c, &BTreeSet::from([start.id]));
        check_batch(&c, &next.files.iter().cloned().collect());
    }
}

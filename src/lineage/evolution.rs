//! Edition-scale view inside a work. File endpoints stay intact: the project
//! graph deliberately has no self-loops, so use the original relations here.
//! Folder membership is a way to browse, never a claim of adoption.
use super::{
    Catalog, Media, MediaKind, Relation, Work,
    extract::{Kind, Target},
    graph::{Resolver, proof_id},
    identity, printable,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Serialize)]
pub(crate) struct Evolution {
    pub work: usize,
    pub stages: Vec<Stage>,
    pub links: Vec<Passage>,
}

#[derive(Serialize)]
pub(crate) struct Stage {
    pub name: String,
    pub guide: usize,
    pub cover: Option<usize>,
    pub groups: Vec<Group>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub materials: Option<Box<super::materials::Set>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comparisons: Vec<Comparison>,
}

/// A second lens on the original images, not new files or graph edges.
#[derive(Serialize)]
pub(crate) struct Comparison {
    pub source: String,
    pub editions: Vec<usize>,
    pub rows: Vec<ComparisonRow>,
}

#[derive(Serialize)]
pub(crate) struct ComparisonRow {
    pub name: String,
    pub media: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<super::renders::Record>,
}

#[derive(Serialize)]
pub(crate) struct Group {
    pub name: String,
    pub items: Vec<Study>,
}

#[derive(Serialize)]
pub(crate) struct Study {
    pub work: usize,
    pub carrier: usize,
    pub media: Option<usize>,
    pub proof: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Passage {
    pub from: usize,
    pub to: usize,
    /// None means an explicitly captioned comparison, never inheritance.
    pub relation: Option<usize>,
    #[serde(skip)]
    pub merge: Option<usize>,
    pub label: String,
    pub proof: String,
    pub line: usize,
}

fn ordinal(s: &str) -> Option<u32> {
    if s == "初版" {
        return Some(1);
    }
    identity::ordinal(
        s.trim_start_matches(['第', 'V', 'v'])
            .trim_end_matches('版'),
    )
}

fn group_name(rel: &Path, carrier: bool) -> String {
    if carrier {
        return "工程与材质".into();
    }
    match rel.parent().and_then(Path::to_str).unwrap_or("") {
        "" => "同版资料".into(),
        "source" => "原稿 · source".into(),
        path => printable(&path.replace('/', " / ")),
    }
}

fn priority(group: &Group) -> u8 {
    if group.name == "预览" {
        0
    } else if group.name == "工程与材质" {
        3
    } else if group.name.starts_with("原稿") {
        4
    } else if group.items.iter().any(|i| i.media.is_some()) {
        1
    } else {
        5
    }
}

// The rendered alternatives are a convenience for inspection only. Require
// two independently documented inputs, this edition, and the same filename
// in all three numbered subdirectories of one experiment.
fn comparisons(
    c: &Catalog,
    works: &[Work],
    media: &[Media],
    book: &Evolution,
    k: usize,
) -> Vec<Comparison> {
    let work = &works[book.work];
    let inputs: BTreeSet<_> = book
        .links
        .iter()
        .filter(|l| l.to == k && l.from < k && l.relation.is_some())
        .map(|l| l.from)
        .collect();
    if inputs.len() != 2 {
        return Vec::new();
    }
    let editions: Vec<_> = inputs.into_iter().chain([k]).collect();
    let ordinals: Vec<_> = editions
        .iter()
        .filter_map(|&v| ordinal(&work.identity.versions[v].label))
        .collect();
    if ordinals.len() != 3 {
        return Vec::new();
    }
    let stage = &book.stages[k];
    let guide = &work.carriers[stage.guide].path;
    let dir = identity::origin(guide, &c.items[guide]).parent().unwrap();
    let mut sets = BTreeMap::<_, BTreeMap<_, [Option<usize>; 3]>>::new();
    let mut ambiguous = BTreeSet::new();
    for i in stage
        .groups
        .iter()
        .flat_map(|g| &g.items)
        .filter_map(|t| t.media)
    {
        let image = &media[i];
        if image.kind != MediaKind::Image {
            continue;
        }
        let path = identity::origin(&image.path, &c.items[&image.path]);
        let Some(folder) = path.parent() else {
            continue;
        };
        let Some(n) = folder
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(ordinal)
        else {
            continue;
        };
        let Some(col) = ordinals.iter().position(|&num| num == n) else {
            continue;
        };
        let Some(source) = folder
            .parent()
            .and_then(|p| p.strip_prefix(dir).ok())
            .and_then(Path::to_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let row = sets.entry(source).or_default().entry(name).or_default();
        if row[col].replace(i).is_some() {
            ambiguous.insert((source, name));
        }
    }
    sets.into_iter()
        .filter_map(|(source, set)| {
            let mut records = super::renders::linked(c, works, stage, &dir.join(source));
            let mut rows: Vec<_> = set
                .into_iter()
                .filter_map(|(name, row)| {
                    if ambiguous.contains(&(source, name)) {
                        return None;
                    }
                    Some(ComparisonRow {
                        name: printable(name),
                        media: row.into_iter().collect::<Option<Vec<_>>>()?,
                        record: records.remove(name),
                    })
                })
                .collect();
            if rows.iter().all(|r| r.record.is_some()) {
                rows.sort_by_key(|r| r.record.as_ref().map(|s| s.line));
            }
            (!rows.is_empty()).then(|| Comparison {
                source: printable(source),
                editions: editions.clone(),
                rows,
            })
        })
        .collect()
}

pub(super) fn collect(
    c: &Catalog,
    resolver: &Resolver,
    works: &[Work],
    relations: &[Relation],
    media: &[Media],
) -> Vec<Evolution> {
    let mut books = Vec::new();
    let mut by_dir = BTreeMap::new();
    let mut by_guide = BTreeMap::new();
    let mut refs = BTreeMap::new();
    let pictures: BTreeMap<_, _> = media
        .iter()
        .enumerate()
        .map(|(i, m)| (m.path.as_str(), i))
        .collect();
    for (work, w) in works.iter().enumerate() {
        let versions = &w.identity.versions;
        if !versions.iter().all(|v| v.guide.is_some()) || versions.len() < 2 {
            continue;
        }
        let index = books.len();
        let mut stages = Vec::new();
        let mut links = Vec::new();
        let mut numbered = BTreeMap::new();
        for (k, version) in versions.iter().enumerate() {
            let id = version.guide.as_deref().unwrap();
            let guide = w.carriers.iter().position(|f| f.path == id).unwrap();
            let dir = identity::origin(id, &c.items[id]).parent().unwrap();
            by_dir.insert(dir, (index, k));
            by_guide.insert(id, (index, k));
            if let Some(n) = ordinal(&version.label) {
                numbered.insert(n, k);
            }
            let item = &c.items[id];
            let name = item
                .title
                .as_deref()
                .and_then(|s| s.split_once(['·', '・', '｜', '　']))
                .map(|(_, n)| n.trim())
                .filter(|s| !s.is_empty() && *s != version.label)
                .unwrap_or(&w.identity.work_title);
            let mut embedded = Vec::new();
            for fact in &item.facts {
                if fact.to != Target::Here || !matches!(fact.from, Target::Local(_)) {
                    continue;
                }
                let end = resolver.resolve(id, &fact.from, fact.label.as_deref());
                if !matches!(end.status, "文件" | "原路径已移动") {
                    continue;
                }
                let Some(hash) = item.hash.as_deref() else {
                    continue;
                };
                let proof = proof_id(id, hash, fact.line);
                if let Some(&mi) = pictures.get(end.id.as_str())
                    && media[mi].kind == MediaKind::Image
                {
                    if fact.kind == Kind::Embed {
                        embedded.push((fact.line, mi));
                    }
                    if let Some((a, b)) =
                        fact.label.as_deref().and_then(super::markdown::comparison)
                        && let (Some(&from), Some(&to)) = (numbered.get(&a), numbered.get(&b))
                        && to == k
                        && from < to
                    {
                        links.push(Passage {
                            from,
                            to,
                            relation: None,
                            merge: None,
                            label: "对照".into(),
                            proof: proof.clone(),
                            line: fact.line,
                        });
                    }
                }
                refs.entry((index, k, end.id))
                    .or_insert_with(|| (proof, fact.label.as_deref().map(printable)));
            }
            stages.push(Stage {
                name: printable(name),
                guide,
                cover: embedded.into_iter().min().map(|(_, i)| i),
                groups: vec![],
                materials: None,
                comparisons: vec![],
            });
        }
        books.push(Evolution {
            work,
            stages,
            links,
        });
    }
    if books.is_empty() {
        return books;
    }
    for (ri, r) in relations.iter().enumerate() {
        let (Some(&(i, from)), Some(&(j, to))) =
            (by_guide.get(r.from.as_str()), by_guide.get(r.to.as_str()))
        else {
            continue;
        };
        if i != j || from == to || !matches!(r.kind, Kind::Adopted | Kind::Basis | Kind::Generated)
        {
            continue;
        }
        for ev in &r.evidence {
            let label = ev
                .contribution
                .as_deref()
                .unwrap_or_else(|| r.short_label());
            books[i].links.push(Passage {
                from,
                to,
                relation: Some(ri),
                merge: ev.merge,
                label: printable(label),
                proof: ev.key.clone(),
                line: ev.line,
            });
        }
    }
    // Resolve against the closest *confirmed* directory, not a path prefix.
    // For example, a re-render in release 6 / RTest / 4 belongs to the trial
    // in release 6. It is not an additional carrier of release 4.
    let mut grouped = BTreeMap::<_, Vec<Study>>::new();
    for (wi, w) in works.iter().enumerate() {
        for (carrier, f) in w.carriers.iter().enumerate() {
            if f.status != "文件" || by_guide.contains_key(f.path.as_str()) {
                continue;
            }
            let path = identity::origin(&f.path, &c.items[&f.path]);
            let Some((dir, &(i, k))) = path
                .ancestors()
                .skip(1)
                .find_map(|a| by_dir.get(a).map(|n| (a, n)))
            else {
                continue;
            };
            let group = group_name(path.strip_prefix(dir).unwrap(), books[i].work == wi);
            let (proof, caption) = refs
                .remove(&(i, k, f.path.clone()))
                .map_or((None, None), |(proof, label)| (Some(proof), label));
            grouped.entry((i, k, group)).or_default().push(Study {
                work: wi,
                carrier,
                media: pictures.get(f.path.as_str()).copied(),
                proof,
                caption,
            });
        }
    }
    for ((i, k, name), mut items) in grouped {
        let stage = &mut books[i].stages[k];
        items.sort_by(|a, b| {
            let file = |x: &Study| &works[x.work].carriers[x.carrier].path;
            let rank = |x: &Study| (x.media.is_none(), x.media != stage.cover, x.proof.is_none());
            rank(a).cmp(&rank(b)).then_with(|| file(a).cmp(file(b)))
        });
        stage.groups.push(Group { name, items });
    }
    for book in &mut books {
        book.links
            .sort_by_key(|l| (l.to, l.from, l.relation.is_none(), l.line));
        for k in 0..book.stages.len() {
            let sets = comparisons(c, works, media, book, k);
            let materials = super::materials::linked(c, &works[book.work], book, k);
            let stage = &mut book.stages[k];
            stage.materials = materials.map(Box::new);
            stage.comparisons = sets;
            stage.groups.sort_by_key(priority);
            if stage.cover.is_none() {
                stage.cover = stage
                    .groups
                    .iter()
                    .flat_map(|g| &g.items)
                    .filter_map(|i| i.media)
                    .find(|&i| media[i].kind == MediaKind::Image);
            }
        }
    }
    books
}

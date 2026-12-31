//! A directory can name an edition. Require a matching work title on a
//! top-level guide in *each* sibling directory. A comparison can identify an
//! unnumbered first edition, but is never an edge between those editions.
use super::*;
use crate::lineage::{MediaKind, markdown};

pub(super) fn candidate(path: &Path) -> bool {
    match extension(path).as_str() {
        "md" | "markdown" => stem(path) == "说明" || stem(path).eq_ignore_ascii_case("readme"),
        "bbmodel" => true,
        "obj" | "mtl" | "png" => path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "LabPBR"),
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Editions {
    roots: BTreeMap<std::path::PathBuf, String>,
    by_file: BTreeMap<String, Edition>,
    versions: BTreeMap<String, BTreeMap<u32, Version>>,
}

struct Guide<'a> {
    id: &'a str,
    item: &'a Item,
    number: Option<Number>,
}

fn guide<'a>(id: &'a str, item: &'a Item) -> Option<((&'a str, &'a str), Guide<'a>)> {
    let title = item.title.as_deref()?;
    let path = origin(id, item);
    if !matches!(extension(path).as_str(), "md" | "markdown") || !candidate(path) {
        return None;
    }
    let dir = path.parent()?;
    let (name, number) = split_tag(dir.file_name()?.to_str()?);
    let heading = title.split(['·', '・', '｜', '　']).next()?.trim();
    if name != heading || name.is_empty() {
        return None;
    }
    if number
        .as_ref()
        .is_some_and(|n| !matches!(n.series, "版" | "v") || n.ordinal == 0)
    {
        return None;
    }
    // The only possible role for a bare directory is a corroborated
    // first edition. A contradictory number anywhere in the title wins.
    let expected = number.as_ref().map_or(1, |n| n.ordinal);
    if title
        .split(['·', '・', '｜', '　'])
        .skip(1)
        .map(str::trim)
        .filter_map(|s| {
            super::number(s).map(|n| n.ordinal).or_else(|| {
                if s == "初版" {
                    Some(1)
                } else {
                    s.strip_suffix('版').and_then(super::ordinal)
                }
            })
        })
        .any(|ordinal| ordinal != expected)
    {
        return None;
    }
    Some(((dir.parent()?.to_str()?, name), Guide { id, item, number }))
}

fn first_witness(project: &Project, g: &Guide) -> Option<String> {
    static PAIR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(初版|第一版)(与|和|、|及|至|/)(第二版|二版|第2版).*(对照|对比|比较)")
            .unwrap()
    });
    if g.number.as_ref()?.ordinal != 2 {
        return None;
    }
    let hash = g.item.hash.as_deref()?;
    let dir = origin(g.id, g.item).parent()?;
    let f = g.item.facts.iter().find(|f| {
        if f.to != Target::Here
            || !matches!(f.from, Target::Local(_))
            || !f
                .label
                .as_deref()
                .is_some_and(|s| PAIR.is_match(s) && markdown::comparison(s) == Some((1, 2)))
        {
            return false;
        }
        let end = project
            .resolver()
            .resolve(g.id, &f.from, f.label.as_deref());
        matches!(end.status, "文件" | "原路径已移动")
            && project.catalog.items.get(&end.id).is_some_and(|item| {
                let path = origin(&end.id, item);
                path.starts_with(dir) && MediaKind::of(&extension(path)) == Some(MediaKind::Image)
            })
    })?;
    Some(proof_id(g.id, hash, f.line))
}

impl Editions {
    pub(super) fn collect(project: &Project) -> Self {
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (id, item) in project.files() {
            if let Some((group, g)) = guide(id, item) {
                groups.entry(group).or_default().push(g);
            }
        }
        let mut result = Self::default();
        for ((parent, name), group) in groups {
            if group.len() < 2 {
                continue;
            }
            let mut numbers = BTreeSet::new();
            let mut series = BTreeSet::new();
            let mut conflict = false;
            for g in &group {
                if let Some(n) = &g.number {
                    series.insert(n.series);
                    conflict |= !numbers.insert(n.ordinal);
                }
            }
            if conflict || series.len() != 1 {
                continue;
            }
            let first = (!numbers.contains(&1)
                && group.iter().filter(|g| g.number.is_none()).count() == 1)
                .then(|| group.iter().find_map(|g| first_witness(project, g)))
                .flatten();
            if numbers.len() + usize::from(first.is_some()) < 2 {
                continue;
            }
            let work = key(
                "work",
                &[&project.scope, parent, name, "directory-editions"],
            );
            let versions = result.versions.entry(work.clone()).or_default();
            for g in group {
                let (number, proof, basis) = match g.number {
                    Some(n) => (n, None, "同级目录版号和说明中的作品名相符"),
                    None if first.is_some() => (
                        number("第一版").unwrap(),
                        first.clone(),
                        "作品名与目录相符，第二版说明明确列出初版对照",
                    ),
                    None => continue,
                };
                let e = Edition {
                    work: work.clone(),
                    title: name.to_owned(),
                    number,
                    proof,
                    basis,
                    spelling: String::new(),
                };
                add(versions, &e, g.id);
                versions.get_mut(&e.number.ordinal).unwrap().guide = Some(g.id.to_owned());
                let dir = origin(g.id, g.item).parent().unwrap();
                result.roots.insert(dir.to_owned(), g.id.to_owned());
                result.by_file.insert(g.id.to_owned(), e);
            }
        }
        if !result.by_file.is_empty() {
            result.include_carriers(project);
        }
        result
    }

    // One named project and its single complete LabPBR export. Leave
    // variants, source studies and comparison renders individually navigable.
    // Match the original logical paths (never open or follow a model file).
    fn include_carriers(&mut self, project: &Project) {
        let mut folders = BTreeMap::<_, Vec<_>>::new();
        for (id, item) in project.files() {
            let path = origin(id, item);
            if let Some(dir) = path.parent()
                && candidate(path)
            {
                folders.entry(dir).or_default().push((path, id));
            }
        }
        let mut addenda = Vec::new();
        for (id, e) in &self.by_file {
            let item = &project.catalog.items[id];
            let Some(dir) = origin(id, item).parent() else {
                continue;
            };
            let normalized = |value: &str| {
                value
                    .split(['·', '・'])
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join("·")
            };
            let title = normalized(item.title.as_deref().unwrap_or(""));
            let models: Vec<_> = folders[dir]
                .iter()
                .filter(|(p, _)| {
                    extension(p) == "bbmodel"
                        && (normalized(stem(p)) == title || stem(p) == e.title)
                })
                .collect();
            let [(_, model)] = models.as_slice() else {
                continue;
            };
            let mut assets = vec![*model];
            if let Some(export) = folders.get(dir.join("LabPBR").as_path()) {
                let mesh: Vec<_> = export
                    .iter()
                    .filter(|(p, _)| extension(p) == "obj")
                    .collect();
                if let [(obj, _)] = mesh.as_slice() {
                    let bundle: Option<Vec<_>> = [".obj", ".mtl", ".png", "_n.png", "_s.png"]
                        .into_iter()
                        .map(|suffix| {
                            let filename = format!("{}{suffix}", stem(obj));
                            let mut hits = export.iter().filter(|(p, _)| p.ends_with(&filename));
                            let id = hits.next()?.1;
                            hits.next().is_none().then_some(id)
                        })
                        .collect();
                    if let Some(bundle) = bundle {
                        assets.extend(bundle);
                    }
                }
            }
            for path in assets {
                let mut carrier = e.clone();
                carrier.basis = "与本版说明同名的工程或其唯一成套的 LabPBR 导出";
                addenda.push((path.clone(), carrier));
            }
        }
        for (path, carrier) in addenda {
            self.versions
                .get_mut(&carrier.work)
                .unwrap()
                .get_mut(&carrier.number.ordinal)
                .unwrap()
                .files
                .push(path.clone());
            self.by_file.insert(path, carrier);
        }
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.by_file.contains_key(id)
    }

    pub(super) fn ordinal(&self, id: &str) -> Option<u32> {
        Some(self.by_file.get(id)?.number.ordinal)
    }

    pub(super) fn guide(&self, path: &Path) -> Option<&String> {
        path.parent()?
            .ancestors()
            .find_map(|dir| self.roots.get(dir))
    }

    pub(super) fn locate(&self, path: &Path) -> Option<EditionLocation> {
        let guide = self.guide(path)?;
        let e = &self.by_file[guide];
        let v = &self.versions[&e.work][&e.number.ordinal];
        Some(EditionLocation {
            work_id: e.work.clone(),
            version_id: v.id.clone(),
            title: e.title.clone(),
            label: v.label.clone(),
        })
    }

    pub(super) fn predecessor(&self, source: &str, ordinal: u32) -> Option<String> {
        let e = self.by_file.get(source)?;
        let book = &self.versions[&e.work];
        if ordinal >= e.number.ordinal || book[&e.number.ordinal].guide.as_deref() != Some(source) {
            return None;
        }
        book.get(&ordinal)?.guide.clone()
    }

    pub(super) fn apply(&self, out: &mut Identity) -> bool {
        let Some(e) = self.by_file.get(&out.path) else {
            return false;
        };
        out.finish(e, &self.versions[&e.work]);
        true
    }
}

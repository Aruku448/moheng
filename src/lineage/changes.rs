//! Compare two *observed* projects. Never rescan, write the baseline during
//! comparison, or turn a persisted digest back into a navigation request.
use super::{
    Catalog, Fallible, Overview, Relation, Request, graph, identity, store::position::Position,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Changes {
    pub first: bool,
    pub items: Vec<Change>,
    badges: Vec<Option<(usize, usize)>>,
    pending: Option<Pending>,
}

pub(crate) struct Change {
    pub work: Option<usize>,
    pub label: &'static str,
    pub detail: String,
    pub action: Option<Request>,
}

struct Pending {
    position: Position,
    previous: Option<blake3::Hash>,
    bytes: Vec<u8>,
}

impl Changes {
    /// First row in the changes sheet and the total number of rows for this work.
    pub fn badge(&self, i: usize) -> Option<(usize, usize)> {
        self.badges.get(i).copied().flatten()
    }

    pub(crate) fn can_acknowledge(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn acknowledge(&self) -> Fallible<()> {
        let p = self.pending.as_ref().ok_or("无法保存上次查看记录")?;
        p.position.acknowledge(&p.bytes, p.previous)
    }

    pub(crate) fn compare(c: &Catalog, map: &Overview) -> Self {
        let Some(position) = c.position(&map.project).map(|p| p.changes()) else {
            return Self::default();
        };
        let Ok(bytes) = position.read_checked() else {
            return Self::default();
        };
        let old = bytes
            .as_deref()
            .and_then(|b| serde_json::from_slice::<Snapshot>(b).ok())
            .filter(|s| s.version == 1 && s.scope == position.key);
        let mut result = Self {
            first: old.is_none(),
            ..Self::default()
        };
        let (now, links) = Snapshot::capture(c, map, position.key.clone());
        if let Some(old) = old {
            result.items = now.diff(&old, map, links);
            if !result.items.is_empty() {
                result.badges.resize(map.works.len(), None);
                for (row, item) in result.items.iter().enumerate() {
                    if let Some(i) = item.work {
                        result.badges[i].get_or_insert((row, 0)).1 += 1;
                    }
                }
            }
        }
        if let Ok(new) = serde_json::to_vec(&now)
            && position.fits(&new)
        {
            result.pending = Some(Pending {
                position,
                previous: bytes.as_deref().map(blake3::hash),
                bytes: new,
            });
        }
        result
    }
}

// The persisted format has no paths, titles, quotes, navigation tokens, or
// filesystem metadata. Length framing keeps arbitrary filenames unambiguous.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
struct Digest(String);

impl TryFrom<String> for Digest {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(Self(s))
        } else {
            Err("无效的变化摘要")
        }
    }
}

fn digest(fields: &[&str]) -> Digest {
    let mut h = blake3::Hasher::new_derive_key("moheng/changes/v1");
    for s in fields {
        h.update(&(s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    }
    Digest(h.finalize().to_hex()[..32].to_owned())
}
fn file(id: &str) -> Digest {
    digest(&["file", id])
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u8,
    scope: String,
    files: BTreeMap<Digest, Entry>,
    proofs: Vec<Witness>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    path: Digest,
    // Foreign endpoints and documents are only used to recognise an
    // unchanged assertion across moves or an editor's atomic file save.
    local: Option<Edition>,
}
#[derive(Serialize, Deserialize)]
struct Edition {
    work: Digest,
    version: Digest,
    revision: Digest,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Pair {
    from: Digest,
    to: Digest,
    kind: Digest,
}
#[derive(Serialize, Deserialize)]
struct Witness {
    pair: Pair,
    document: Digest,
    row: Digest,
}

type Links<'a> = BTreeMap<Pair, Vec<&'a Relation>>;

fn path_key(path: &str) -> Digest {
    digest(&["path", path])
}

impl Snapshot {
    fn capture<'a>(c: &Catalog, map: &'a Overview, scope: String) -> (Self, Links<'a>) {
        let mut files = BTreeMap::new();
        for w in &map.works {
            for f in &w.carriers {
                let Some(item) = c.items.get(&f.path) else {
                    continue;
                };
                files.insert(
                    file(&f.file_id),
                    Entry {
                        path: path_key(&f.path),
                        local: Some(Edition {
                            work: digest(&["work", &w.identity.work_id]),
                            version: digest(&["edition", &f.version]),
                            revision: digest(&["revision", item.change_marker()]),
                        }),
                    },
                );
            }
        }
        let mut endpoint = |path: &str, id: &str| {
            let key = file(id);
            if c.items.contains_key(path) {
                files.entry(key.clone()).or_insert_with(|| Entry {
                    path: path_key(path),
                    local: None,
                });
            }
            key
        };
        let mut proofs = Vec::new();
        let mut links = Links::new();
        for r in &map.relations {
            // A log can attest to an external object without granting file
            // access. Ambiguous or missing local targets cannot be followed.
            if r.kind.clue()
                || ![r.source.status, r.product.status]
                    .iter()
                    .all(|s| matches!(*s, "文件" | "原路径已移动" | "仅有记录" | "项目"))
                || r.evidence.is_empty()
                || r.evidence.iter().any(|e| {
                    c.items.get(&e.file).and_then(|i| i.hash.as_ref()) != Some(&e.version)
                        || graph::witness_id(
                            &e.file,
                            &e.version,
                            e.line,
                            e.evidence_span,
                            e.contribution.as_deref(),
                        ) != e.key
                })
            {
                continue;
            }
            let pair = Pair {
                from: endpoint(&r.from, &r.source.file_id),
                to: endpoint(&r.to, &r.product.file_id),
                kind: digest(&["kind", r.kind.label()]),
            };
            for e in &r.evidence {
                // Proof keys, byte offsets and line numbers are revision-bound.
                // Compare just this witness, including its two fragment anchors.
                proofs.push(Witness {
                    pair: pair.clone(),
                    document: endpoint(&e.file, &identity::file_id(c, &e.file)),
                    row: digest(&[
                        "row",
                        &e.quote,
                        if e.truncated { "partial" } else { "full" },
                        e.from_anchor.as_deref().unwrap_or(""),
                        e.to_anchor.as_deref().unwrap_or(""),
                    ]),
                });
            }
            links.entry(pair).or_default().push(r);
        }
        (
            Self {
                version: 1,
                scope,
                files,
                proofs,
            },
            links,
        )
    }

    // Prefer a known file identity over a reused pathname. Only an otherwise
    // unmatched pair can represent an atomic save at the same location.
    fn replacements(&self, old: &Self) -> BTreeMap<Digest, Digest> {
        let by_path: BTreeMap<_, _> = self
            .files
            .iter()
            .filter(|(id, _)| !old.files.contains_key(*id))
            .map(|(id, entry)| (&entry.path, id))
            .collect();
        old.files
            .iter()
            .filter(|(id, _)| !self.files.contains_key(*id))
            .filter_map(|(id, entry)| Some((id.clone(), (*by_path.get(&entry.path)?).clone())))
            .collect()
    }

    fn diff(&self, old: &Self, map: &Overview, links: Links<'_>) -> Vec<Change> {
        let replacements = self.replacements(old);
        let current = |id: &Digest| replacements.get(id).unwrap_or(id).clone();
        let prior: BTreeMap<_, _> = old
            .files
            .iter()
            .filter_map(|(id, e)| Some((current(id), (e, e.local.as_ref()?))))
            .collect();
        let mut items = Vec::new();
        self.file_changes(&prior, map, &mut items);
        self.relation_changes(old, map, links, current, &mut items);
        items
    }
}

fn short(s: &str, limit: usize) -> String {
    let mut chars = s.chars();
    let mut out: String = chars.by_ref().take(limit - 1).collect();
    if let Some(last) = chars.next() {
        out.push(if chars.next().is_some() { '…' } else { last });
    }
    super::printable(&out)
}

impl Snapshot {
    fn file_changes(
        &self,
        prior: &BTreeMap<Digest, (&Entry, &Edition)>,
        map: &Overview,
        out: &mut Vec<Change>,
    ) {
        let known: BTreeSet<_> = prior.values().map(|(_, v)| &v.work).collect();
        let versions: BTreeSet<_> = prior.values().map(|(_, v)| (&v.work, &v.version)).collect();
        for (i, w) in map.works.iter().enumerate() {
            let card = &map.studio.cards[i];
            let family = digest(&["work", &w.identity.work_id]);
            let group: Vec<_> = w
                .carriers
                .iter()
                .filter_map(|f| {
                    let id = file(&f.file_id);
                    let now = self.files.get(&id)?;
                    Some((f, now, now.local.as_ref()?, prior.get(&id).copied()))
                })
                .collect();
            let new = !known.contains(&family) && group.iter().all(|(_, _, _, old)| old.is_none());
            let mut added = BTreeSet::new();
            for (f, entry, current, previous) in group {
                let new_version =
                    f.version != "未标版本" && !versions.contains(&(&family, &current.version));
                let title = short(&card.title, 28);
                let leaf = f.path.rsplit('/').next().unwrap_or(&f.path);
                let detail = if card.title == leaf {
                    short(leaf, 54)
                } else {
                    format!("{title} · {}", short(leaf, 23))
                };
                let mut push = |label, detail| {
                    out.push(Change {
                        work: Some(i),
                        label,
                        detail,
                        action: Some(f.open()),
                    })
                };
                if new {
                    push(
                        if card.attempt {
                            "新增尝试"
                        } else {
                            "新增作品"
                        },
                        detail,
                    );
                    break;
                }
                if previous.is_some_and(|(before, _)| before.path != entry.path) {
                    let path = f
                        .path
                        .split_once('/')
                        .map_or(f.path.as_str(), |(_, tail)| tail);
                    let target = match path.char_indices().rev().nth(53) {
                        Some((i, c)) => format!("…{}", &path[i + c.len_utf8()..]),
                        None => path.to_owned(),
                    };
                    push("移动改名", super::printable(&target));
                }
                if previous.is_some_and(|(_, old)| old.revision == current.revision) {
                    continue;
                }
                if new_version && previous.is_none_or(|(_, old)| old.version != current.version) {
                    if added.insert(&current.version) {
                        push("新版本", format!("{title} · {}", short(&f.version, 23)));
                    }
                } else if previous.is_none() {
                    push("新增文件", detail);
                } else if matches!(f.category, "文稿" | "分镜稿" | "试映记录" | "试听记录")
                {
                    push("改稿", detail);
                } else {
                    push("文件更新", detail);
                }
            }
        }
        let removed = prior
            .keys()
            .filter(|id| !self.files.contains_key(*id))
            .count();
        if removed > 0 {
            out.push(Change {
                work: None,
                label: "移出范围",
                detail: format!("{removed} 份文件已不在当前索引中"),
                action: None,
            });
        }
    }

    fn relation_changes(
        &self,
        old: &Self,
        map: &Overview,
        links: Links<'_>,
        current: impl Fn(&Digest) -> Digest,
        out: &mut Vec<Change>,
    ) {
        // Keep repeated attestations, but ignore their order in the document.
        let grouped = |snapshot: &Self, prior: bool| {
            let mut groups = BTreeMap::<Pair, Vec<(Digest, Digest)>>::new();
            for w in &snapshot.proofs {
                let mut key = w.pair.clone();
                let mut doc = w.document.clone();
                if prior {
                    key.from = current(&key.from);
                    key.to = current(&key.to);
                    doc = current(&doc);
                }
                groups.entry(key).or_default().push((doc, w.row.clone()));
            }
            for rows in groups.values_mut() {
                rows.sort_unstable();
            }
            groups
        };
        let mut before = grouped(old, true);
        let now = grouped(self, false);
        let owners: BTreeMap<_, _> = map
            .works
            .iter()
            .enumerate()
            .flat_map(|(i, w)| w.carriers.iter().map(move |f| (file(&f.file_id), i)))
            .collect();
        let owner = |p: &Pair| owners.get(&p.to).or_else(|| owners.get(&p.from)).copied();
        // Keep creative relationships ahead of technical edges. The digest
        // order is only useful for matching, not for reading the summary.
        let mut links: Vec<_> = links.into_iter().collect();
        links.sort_by_key(|(_, rows)| {
            let r = rows[0];
            (r.code(), !r.cross(), r.kind, &r.to, &r.from)
        });
        for (pair, relations) in links {
            let label = match before.remove(&pair) {
                Some(rows) if rows == now[&pair] => continue,
                Some(_) => "证据变化",
                None => "新增关系",
            };
            let r = relations[0];
            let name = |path: &str, title: &str, version: &str| {
                let project = path.split('/').next().unwrap_or(path);
                let prefix = if project == map.project {
                    String::new()
                } else {
                    format!("{project} · ")
                };
                let suffix = if version == "未标版本" {
                    String::new()
                } else {
                    format!(" {version}")
                };
                short(&format!("{prefix}{title}{suffix}"), 21)
            };
            let source = name(&r.from, &r.source.title, &r.source.version);
            let product = name(&r.to, &r.product.title, &r.product.version);
            let action = if relations.len() == 1 {
                r.proof()
            } else {
                Request::Proofs(
                    relations
                        .iter()
                        .flat_map(|r| &r.evidence)
                        .map(|e| (e.key.clone(), e.file.clone(), e.line))
                        .collect(),
                )
            };
            out.push(Change {
                work: owner(&pair),
                label,
                detail: format!("{source} → {product} · {}", r.short_label()),
                action: Some(action),
            });
        }
        let mut missing = BTreeMap::<Option<usize>, usize>::new();
        for p in before.keys() {
            *missing.entry(owner(p)).or_default() += 1;
        }
        for (work, count) in missing {
            let name = work
                .map(|i| format!("{} · ", short(&map.studio.cards[i].title, 30)))
                .unwrap_or_default();
            out.push(Change {
                work,
                label: "不再可核对",
                detail: format!("{name}{count} 条关系缺少可核对的原证据"),
                action: None,
            });
        }
    }
}

#[cfg(test)]
mod tests;

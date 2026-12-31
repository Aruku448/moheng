//! Work-level projection. Layout is a reading aid only. Never manufacture
//! relationships from similar titles, file dates, roles or shared directories.
use super::{
    Catalog, Media, Relation, Work,
    discovery::{self, Discovery},
    extract::Kind,
    graph::Edge,
};
use serde::Serialize;
use std::{cmp::Reverse, collections::BTreeMap};

#[derive(Serialize)]
pub struct Studio {
    // Parallel to Overview.works, including off-board records.
    pub cards: Vec<Discovery>,
    pub links: Vec<Link>,
    pub rows: Vec<Vec<usize>>,
    #[serde(skip)]
    pub incident: Vec<Vec<usize>>,
    #[serde(skip)]
    pub cross: Vec<Vec<usize>>,
    #[serde(skip)]
    pub media: Vec<Option<usize>>,
}

// For an ordinary link, from is the referenced file and to is the document
// containing the link, exactly as in Graph. It has no derivation direction.
#[derive(Serialize)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    pub from_file: usize,
    pub to_file: usize,
    pub direct: Option<usize>,
    pub key: String,
    pub label: &'static str,
    pub caption: Option<String>,
    // All ordinary link occurrences. Direct evidence lives on the relation.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub occurrences: Vec<(String, usize)>,
}
impl Link {
    /// Only a recorded relation between visible endpoints can guide placement.
    /// For an ordinary hyperlink, `from` does not even imply a direction.
    pub(crate) fn guides_layout(&self, m: &super::Overview) -> bool {
        self.visible_relation(m, &m.panorama)
    }

    pub(super) fn visible_relation(
        &self,
        m: &super::Overview,
        board: &super::panorama::Panorama,
    ) -> bool {
        self.from != self.to
            && board.row(self.from).is_some()
            && board.row(self.to).is_some()
            && self.direct.is_some_and(|r| {
                let rel = &m.relations[r];
                !rel.kind.clue() && !rel.cross() && !rel.evidence.is_empty()
            })
    }

    pub fn other(&self, i: usize) -> usize {
        if i == self.from { self.to } else { self.from }
    }
    pub fn carrier(&self, i: usize) -> usize {
        if i == self.from {
            self.from_file
        } else {
            self.to_file
        }
    }
}

impl Studio {
    // A document can link to many editions of one work. Draw one branch
    // per direction and verb, retaining every file pair for the proof menu.
    pub fn branches(&self, i: usize) -> Vec<Vec<usize>> {
        let mut index = BTreeMap::new();
        let mut groups = Vec::<Vec<usize>>::new();
        for &k in &self.incident[i] {
            let l = &self.links[k];
            let slot = *index.entry((l.from, l.to, l.label)).or_insert_with(|| {
                groups.push(vec![]);
                groups.len() - 1
            });
            groups[slot].push(k);
        }
        groups
    }
}

impl super::Overview {
    pub fn link_proof(&self, group: &[usize]) -> super::Request {
        let mut rows = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for &k in group {
            let l = &self.studio.links[k];
            if let Some(j) = l.direct {
                for e in &self.relations[j].evidence {
                    if seen.insert(&e.key) {
                        rows.push((e.key.clone(), e.file.clone(), e.line));
                    }
                }
            } else {
                for (key, line) in &l.occurrences {
                    if seen.insert(key) {
                        rows.push((
                            key.clone(),
                            self.works[l.to].carriers[l.to_file].path.clone(),
                            *line,
                        ));
                    }
                }
            }
        }
        if rows.len() == 1 {
            super::Request::Proof(rows.pop().unwrap().0)
        } else {
            super::Request::Proofs(rows)
        }
    }
}

impl Relation {
    pub fn short_label(&self) -> &'static str {
        label(self.kind)
    }
}

pub(super) fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::Adopted => "采用",
        Kind::Basis => "依据",
        Kind::Generated => "生成",
        Kind::Write => "写入",
        Kind::Read => "读取",
        Kind::Embed => "嵌入",
        Kind::Reference | Kind::Mention => "链接",
    }
}

pub(super) fn build(
    c: &Catalog,
    works: &[Work],
    relations: &[Relation],
    refs: Vec<Edge>,
    media: &[Media],
) -> Studio {
    let mut cards = discovery::discover(c, works);
    let files: BTreeMap<_, _> = works
        .iter()
        .enumerate()
        .flat_map(|(i, w)| {
            w.carriers
                .iter()
                .enumerate()
                .map(move |(k, f)| (f.path.as_str(), (i, k)))
        })
        .collect();
    let mut pictures = vec![None; works.len()];
    for (i, m) in media.iter().enumerate() {
        if let Some(&(w, 0)) = files.get(m.path.as_str()) {
            pictures[w] = Some(i);
        }
    }
    let mut links = vec![];
    let mut visible: Vec<_> = works.iter().map(|w| w.identity.status == "文件").collect();
    let labels: BTreeMap<_, _> = refs
        .iter()
        .map(|e| &e.to.id)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|file| c.items.get(file).map(|item| (file, item)))
        .flat_map(|(file, item)| {
            item.facts
                .iter()
                .filter(|f| f.kind == Kind::Reference)
                .filter_map(move |f| Some(((file.as_str(), f.evidence_span?), f.label.as_deref()?)))
        })
        .collect();
    let mut add = |a: &str,
                   b: &str,
                   kind: Kind,
                   direct: Option<usize>,
                   evidence: &[super::graph::Evidence]| {
        let Some(first) = evidence.first() else {
            return;
        };
        let (Some(&(from, from_file)), Some(&(to, to_file))) = (files.get(a), files.get(b)) else {
            return;
        };
        if from == to {
            return;
        }
        if direct.is_some() {
            for (i, f) in [(from, from_file), (to, to_file)] {
                if works[i].identity.status == "仅有记录" {
                    visible[i] = true;
                    if f == 0 && cards[i].citation.is_none() {
                        cards[i].citation = discovery::citation(first);
                    }
                }
            }
        } else if works[from].identity.status != "文件" || works[to].identity.status != "文件" {
            return;
        }
        links.push(Link {
            from,
            to,
            from_file,
            to_file,
            direct,
            label: label(kind),
            key: first.key.clone(),
            caption: first
                .evidence_span
                .and_then(|span| labels.get(&(b, span)))
                .filter(|_| direct.is_none())
                .map(|s| super::printable(s)),
            occurrences: if direct.is_none() {
                evidence.iter().map(|e| (e.key.clone(), e.line)).collect()
            } else {
                vec![]
            },
        });
    };
    let mut cross = vec![vec![]; works.len()];
    for (i, r) in relations.iter().enumerate() {
        if r.cross() {
            for path in [&r.from, &r.to] {
                if let Some(&(w, _)) = files.get(path.as_str()) {
                    cross[w].push(i);
                }
            }
            continue;
        }
        add(&r.from, &r.to, r.kind, Some(i), &r.evidence);
    }
    for r in &refs {
        add(&r.from.id, &r.to.id, r.kind, None, &r.evidence);
    }
    let mut incident = vec![vec![]; works.len()];
    for (k, l) in links.iter().enumerate() {
        incident[l.from].push(k);
        incident[l.to].push(k);
    }
    let importance: Vec<_> = works
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let card = &cards[i];
            let role = match card.role {
                "诗译" | "演出本" | "分镜" | "试映记录" | "试听记录" | "设计" => {
                    14
                }
                "实验" | "录音" | "影像" | "图像" | "工程" => 12,
                "索引" => -22,
                "代码" | "数据" | "资料" => -6,
                "回顾" => 1,
                _ => 6,
            };
            // Include abandoned or revised experiments even if the only
            // corroborating link is a plain reference to an earlier attempt.
            let decision = card.attempt
                && [
                    "已撤回",
                    "决定放弃",
                    "最终放弃",
                    "停止尝试",
                    "未采用",
                    "失败原因",
                    "abandoned",
                    "rejected",
                ]
                .iter()
                .any(|word| card.preview.contains(word));
            role + 18 * i32::from(decision)
                + 6 * (w.identity.versions.len().min(5) as i32 - 1)
                + 5 * i32::from(card.attempt)
                - ((incident[i].len() / w.files).saturating_sub(12).min(30) as i32)
        })
        .collect();
    let weights: Vec<_> = links
        .iter()
        .map(|l| {
            let evidence = match l.direct.map(|j| relations[j].kind) {
                Some(Kind::Adopted | Kind::Basis) => 32,
                Some(Kind::Embed) => 15,
                Some(_) => 6,
                None => 0,
            };
            importance[l.from]
                + importance[l.to]
                + evidence
                + 9 * i32::from(l.from_file == 0)
                + 9 * i32::from(l.to_file == 0)
        })
        .collect();
    for edges in &mut incident {
        edges.sort_by_key(|&k| (links[k].direct.is_none(), Reverse(weights[k])));
    }
    let rows = arrange(&cards, &links, &weights, &incident, &importance, visible);
    Studio {
        cards,
        links,
        rows,
        incident,
        cross,
        media: pictures,
    }
}

// Pack short, disjoint paths. The first few paths favour contrasting types
// of work. Thereafter the sorted order suffices even for very large indexes.
fn arrange(
    cards: &[Discovery],
    links: &[Link],
    weights: &[i32],
    incident: &[Vec<usize>],
    importance: &[i32],
    mut free: Vec<bool>,
) -> Vec<Vec<usize>> {
    let mut order: Vec<_> = (0..links.len()).collect();
    order.sort_by_key(|&k| Reverse(weights[k]));
    let mut seen = std::collections::BTreeSet::new();
    let mut rows = vec![];
    for pos in 0..order.len() {
        let valid = |l: &Link| free[l.from] && free[l.to];
        if rows.len() < 3 {
            let bonus = |i: usize| if seen.contains(cards[i].role) { 0 } else { 15 };
            let Some((best, _)) = order[pos..]
                .iter()
                .enumerate()
                .filter(|(_, k)| valid(&links[**k]))
                .max_by_key(|&(_, &k)| {
                    let l = &links[k];
                    (weights[k] + bonus(l.from) + bonus(l.to), Reverse(k))
                })
            else {
                break;
            };
            order.swap(pos, pos + best);
        }
        let l = &links[order[pos]];
        if !valid(l) {
            continue;
        }
        // Keep a direct edge left to right. Plain links can connect at
        // either end. Prefer a continuation involving the very same carrier.
        let neighbor = [l.from, l.to]
            .into_iter()
            .flat_map(|i| incident[i].iter().map(move |&k| (i, k)))
            .filter(|&(i, k)| {
                let e = &links[k];
                valid(e)
                    && e.other(i) != l.other(i)
                    && (e.direct.is_none() || (i == l.from) == (e.to == i))
            })
            .max_by_key(|&(i, k)| {
                let e = &links[k];
                let j = e.other(i);
                (
                    weights[k] - importance[i]
                        + 10 * i32::from(e.carrier(i) == l.carrier(i))
                        + 6 * i32::from((i == l.from) == (e.to == i))
                        + 6 * i32::from(cards[j].role != cards[i].role),
                    Reverse(k),
                )
            });
        let mut row = vec![l.from, l.to];
        if let Some((i, k)) = neighbor {
            let j = links[k].other(i);
            if i == l.from {
                row.insert(0, j)
            } else {
                row.push(j)
            }
        }
        for &i in &row {
            free[i] = false;
            seen.insert(cards[i].role);
        }
        rows.push(row);
    }
    let mut rest: Vec<_> = (0..free.len()).filter(|&i| free[i]).collect();
    rest.sort_by_key(|&i| Reverse(importance[i]));
    rows.extend(rest.chunks(3).map(|v| v.to_vec()));
    rows
}

//! Reading paths for the project panorama. A lane is a layout hint,
//! never a statement about authorship, chronology or adoption. Only Studio
//! links can supply the renderer with an edge, direction or evidence.
use super::{Overview, extract::Kind};
use std::{cmp::Reverse, collections::BTreeMap};

#[derive(Default)]
pub(crate) struct Panorama {
    pub lanes: Vec<Lane>,
    pub count: usize,
    pub attempts: usize,
    by_work: Vec<Option<usize>>,
    incoming: Vec<Vec<Source>>,
}

/// One source *work*, with all the directed, evidenced file pairs that
/// connect it to the result. Never derived from a row, title or position.
pub(crate) struct Source {
    pub work: usize,
    pub links: Vec<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Lane {
    pub title: String,
    pub works: Vec<usize>,
    has_attempt: bool,
}

// Use the roles already discovered in the catalog. A topic can also stand
// alone, e.g. a folder of independent sketches with no documents linking them.
pub(super) fn topic(role: &str) -> &'static str {
    match role {
        "影像" | "分镜" | "试映记录" => "影像创作",
        "录音" | "试听记录" => "声音创作",
        "诗译" => "诗歌翻译",
        "演出本" => "演出创作",
        "设计" => "构思与设计",
        "图像" => "图像创作",
        "实验" => "实验与验证",
        "回顾" => "创作回顾",
        "来源" => "原始素材",
        "文稿" => "文稿写作",
        "工程" | "代码" => "工程与实现",
        _ => "相关资料",
    }
}

fn title(m: &Overview, works: &[usize], center: usize) -> &'static str {
    let has = |role: &str| works.iter().any(|&i| m.studio.cards[i].role == role);
    if has("试映记录") && has("分镜") {
        "分镜与试映"
    } else if has("诗译") && has("试听记录") {
        "诗译与试听"
    } else if has("演出本") && has("设计") {
        "演出构思"
    } else if has("分镜") && has("设计") {
        "分镜设计"
    } else if has("图像") && has("设计") {
        "视觉设计"
    } else if has("实验") {
        "实验与验证"
    } else {
        topic(m.studio.cards[center].role)
    }
}

// Stronger than a coincidental same-role match, weaker than a recorded
// adoption. These hints are evaluated only on existing links.
fn affinity(a: &str, b: &str) -> i32 {
    match (a, b) {
        ("诗译", "试听记录") | ("试听记录", "诗译") => 20,
        ("来源", "诗译") | ("诗译", "来源") => 16,
        ("设计", "演出本" | "分镜" | "图像") | ("演出本" | "分镜" | "图像", "设计") => {
            14
        }
        _ if a != b && topic(a) == topic(b) => 14,
        _ if a == b && !matches!(a, "索引" | "资料" | "回顾") => 9,
        _ => 0,
    }
}

// When only references connect the neighbours, prefer materials on the
// left and playable works or retrospectives on the right. No date is inferred.
fn column(role: &str) -> u8 {
    match role {
        "来源" => 0,
        "试映记录" | "试听记录" | "演出本" | "影像" | "录音" => 2,
        "回顾" => 3,
        _ => 1,
    }
}

fn prominence(m: &Overview, i: usize) -> i32 {
    let card = &m.studio.cards[i];
    let base = match card.role {
        "索引" => -20,
        "代码" | "数据" | "资料" => 0,
        "回顾" | "文稿" => 5,
        "实验" | "来源" => 8,
        _ => 12,
    };
    let versions = m.works[i].identity.versions.len().saturating_sub(1);
    // Experiments that were explicitly set aside should still be discoverable.
    let decision = card.attempt
        && [
            "撤回",
            "放弃",
            "未采用",
            "失败",
            "停止尝试",
            "rejected",
            "abandoned",
        ]
        .iter()
        .any(|word| card.preview.contains(word));
    base + 2 * versions.min(4) as i32
        + 55 * i32::from(m.works[i].identity.versions[0].guide.is_some())
        + 4 * i32::from(card.attempt)
        + 8 * i32::from(decision)
        + 4 * i32::from(m.studio.media[i].is_some())
}

struct Neighbor {
    i: usize,
    left: bool,
    direct: bool,
    score: i32,
}

// Find a short path through i in two scans of its edges. Never enumerate
// every pair of neighbours of a document with thousands of references.
fn path(m: &Overview, free: &[bool], scores: &[i32], i: usize) -> (i32, Vec<usize>) {
    let role = m.studio.cards[i].role;
    let best = |first: Option<&Neighbor>| {
        m.studio.incident[i]
            .iter()
            .filter_map(|&k| {
                let link = &m.studio.links[k];
                let j = link.other(i);
                let left = link.to == i;
                let direct = link.direct.is_some();
                if !free[j]
                    || first.is_some_and(|a| a.i == j || (a.left == left && a.direct && direct))
                {
                    return None;
                }
                let evidence = match link.direct.map(|r| m.relations[r].kind) {
                    Some(Kind::Adopted | Kind::Basis | Kind::Generated) => 40,
                    Some(_) => 20,
                    None => 0,
                };
                let other = m.studio.cards[j].role;
                let material = other == "来源"
                    && link.caption.as_deref().is_some_and(|s| {
                        ["原词", "原文", "原稿", "原图", "原声", "底本", "素材"]
                            .iter()
                            .any(|word| s.contains(word))
                    });
                let score = scores[j]
                    + evidence
                    + affinity(role, other)
                    + 6 * i32::from(material)
                    + 5 * i32::from(link.from_file == 0 && link.to_file == 0)
                    + 6 * i32::from(first.is_some_and(|a| m.studio.cards[a.i].role != other))
                    + 2 * i32::from(first.is_some_and(|a| a.left != left));
                (score >= 0 || direct).then_some(Neighbor {
                    i: j,
                    left,
                    direct,
                    score,
                })
            })
            .max_by_key(|n| (n.score, Reverse(n.i)))
    };
    let Some(a) = best(None) else {
        return (scores[i], vec![i]);
    };
    let mut score = scores[i] + a.score;
    let b = best(Some(&a));
    // Ordinary references can be read either way. Keep any directed
    // relationship in its recorded order, even when traversing a fork.
    let mut left = a.left;
    let mut works = vec![a.i, i];
    if let Some(b) = b {
        let ca = column(m.studio.cards[a.i].role);
        let cb = column(m.studio.cards[b.i].role);
        if b.direct {
            left = !b.left;
        } else if !a.direct && ca != cb {
            left = ca < cb;
        }
        score += b.score;
        works.push(b.i);
    }
    if !left {
        works.reverse();
    }
    (score, works)
}

// Grow only the chosen seed, never every candidate. Studio orders each
// adjacency list by evidence and relevance. Follow recorded directions
// outwards on the right and inwards on the left. Reserving each work on
// entry also terminates cycles, even when several editions share an edge.
fn extend(m: &Overview, free: &mut [bool], works: &mut Vec<usize>) {
    for forward in [true, false] {
        while let Some(&end) = works.last() {
            let next = m.studio.incident[end].iter().find_map(|&k| {
                let edge = &m.studio.links[k];
                let other = edge.other(end);
                (edge.direct.is_some() && (edge.from == end) == forward && free[other])
                    .then_some(other)
            });
            let Some(i) = next else { break };
            free[i] = false;
            works.push(i);
        }
        works.reverse();
    }
}

impl Panorama {
    pub fn sources(&self, result: usize) -> &[Source] {
        self.incoming.get(result).map_or(&[], Vec::as_slice)
    }

    fn sources_for(&self, m: &Overview, work: usize) -> Vec<Source> {
        let mut slots = BTreeMap::new();
        let mut sources = Vec::new();
        for &k in &m.studio.incident[work] {
            let link = &m.studio.links[k];
            if link.to != work || !link.visible_relation(m, self) {
                continue;
            }
            let slot = *slots.entry(link.from).or_insert_with(|| {
                sources.push(Source {
                    work: link.from,
                    links: Vec::new(),
                });
                sources.len() - 1
            });
            sources[slot].links.push(k);
        }
        sources
    }

    /// Index in the unfiltered panorama. Some catalog records have no card.
    pub fn row(&self, i: usize) -> Option<usize> {
        self.by_work.get(i).copied().flatten()
    }

    /// Keep the surrounding works so an attempt retains its context.
    #[cfg(test)]
    pub fn rows(&self, trials: bool) -> impl Iterator<Item = &Lane> {
        self.lanes
            .iter()
            .filter(move |lane| !trials || lane.has_attempt)
    }

    pub(crate) fn build(m: &Overview) -> Self {
        let mut free = vec![false; m.works.len()];
        let mut scores = vec![0; m.works.len()];
        let mut order = Vec::new();
        for &i in m.studio.rows.iter().flatten() {
            if !free[i] {
                free[i] = true;
                scores[i] = prominence(m, i);
                order.push(i);
            }
        }
        // Stable ties preserve the original editorial order. Each adjacency
        // list is visited a bounded number of times, including for cycles.
        order.sort_by_cached_key(|&i| Reverse(path(m, &free, &scores, i).0));
        let mut ranked = Vec::new();
        let mut rest = BTreeMap::<_, Vec<usize>>::new();
        for i in order {
            if !free[i] {
                continue;
            }
            let (score, mut works) = path(m, &free, &scores, i);
            for &j in &works {
                free[j] = false;
            }
            if works.len() == 1 {
                rest.entry(topic(m.studio.cards[i].role))
                    .or_default()
                    .push(i);
            } else {
                extend(m, &mut free, &mut works);
                ranked.push((score, title(m, &works, i), works));
            }
        }
        for (name, works) in rest {
            // Balance large collections of unlinked materials across both
            // axes. Nearby works share a topic, never an inferred edge.
            let width = works.len().isqrt().max(3);
            let groups = works.len().div_ceil(width);
            for group in works.chunks(works.len().div_ceil(groups)) {
                let rank = group.iter().map(|&i| scores[i]).max().unwrap();
                ranked.push((rank, name, group.to_vec()));
            }
        }
        ranked.sort_by_key(|r| Reverse(r.0));
        // Prefer different directions on the first screen without promoting
        // a lone administrative file above every other creative path.
        for k in 1..ranked.len().min(3) {
            let first = (k..ranked.len())
                .max_by_key(|&i| {
                    let fresh = !ranked[..k].iter().any(|r| r.1 == ranked[i].1);
                    (ranked[i].0 + 24 * i32::from(fresh), Reverse(i))
                })
                .unwrap();
            ranked[k..=first].rotate_right(1);
        }
        let mut map = Self {
            lanes: Vec::with_capacity(ranked.len()),
            by_work: vec![None; m.works.len()],
            ..Self::default()
        };
        for (row, (_, title, works)) in ranked.into_iter().enumerate() {
            let mut has_attempt = false;
            for &i in &works {
                map.by_work[i] = Some(row);
                map.count += 1;
                if m.studio.cards[i].attempt {
                    map.attempts += 1;
                    has_attempt = true;
                }
            }
            map.lanes.push(Lane {
                title: title.into(),
                works,
                has_attempt,
            });
        }
        map.incoming = (0..m.works.len()).map(|i| map.sources_for(m, i)).collect();
        map
    }
}

#[cfg(test)]
mod tests;

//! A project layout is a personal arrangement, never an input to discovery
//! or a source of relations. Indices are valid only for the current overview.
use super::{Overview, Work};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use unicode_segmentation::UnicodeSegmentation;

const INVALID: &str = "项目布局记录无效，已保留原记录";
const STALE: &str = "作品或布局已更新，请按 R 刷新";
const MAX_ROWS: usize = 100_000;

const COORD_LIMIT: i32 = 100_000_000;
const STEP: i32 = 226;

mod growth;
pub(crate) mod spacing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    pub work: usize,
    pub at: [i32; 2],
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub title: String,
    pub at: [i32; 2],
    pub parent: Option<usize>,
    /// A work in the parent direction. Lost anchors fall back to that direction.
    pub fork: Option<usize>,
    pub items: Vec<Placement>,
}

impl Row {
    pub fn empty(title: String, at: [i32; 2]) -> Self {
        Self {
            title,
            at,
            parent: None,
            fork: None,
            items: Vec::new(),
        }
    }
}

// The initial spacing also reproduces each occupied v1 slot exactly.
// Only reading a legacy file is tied to three columns.
fn initial_card(col: usize, label_y: i32) -> [i32; 2] {
    [-92 + 314 * col as i32, label_y - 2]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub rows: Vec<Row>,
    index: blake3::Hash,
    previous: Option<blake3::Hash>,
    dirty: bool,
}

// An old history page may contain just as many works in a different order.
fn index(m: &Overview) -> blake3::Hash {
    let mut h = blake3::Hasher::new();
    if let Some(p) = &m.position {
        h.update(p.key.as_bytes());
    }
    for w in &m.works {
        h.update(w.identity.work_id.as_bytes());
    }
    h.finalize()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved<R = SavedRow> {
    schema: u8,
    project: String,
    rows: Vec<R>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedRow {
    title: String,
    at: [i32; 2],
    parent: Option<usize>,
    fork: Option<String>,
    items: Vec<SavedItem>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedItem {
    at: [i32; 2],
    card: Card,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyRow {
    title: String,
    cells: [Option<Card>; 3],
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Card {
    work: String,
    files: Vec<String>,
    text: Option<String>,
    pinned: bool,
}

// An editor may atomically replace the file. Require the same path *and*
// heading for a manuscript. Without a heading, require identical contents.
// Never match a replacement image or recording on a filename alone.
fn text_key(w: &Work) -> Option<String> {
    let id = &w.identity;
    let revision = id.revision.as_deref()?;
    let (_, relative) = id.path.split_once('/')?;
    let leaf = relative.rsplit('/').next()?;
    // A numbered file without a heading can have a title inferred from
    // its stem. That label is not evidence that a replacement is related.
    let inferred = leaf == id.work_title
        || (id.basis == "按同目录、同名词干和版号推测" && leaf.starts_with(&id.work_title));
    let title = if inferred { revision } else { &id.work_title };
    let mut h = blake3::Hasher::new_derive_key("moheng/layout/text/v1");
    h.update(relative.as_bytes())
        .update(&[0])
        .update(title.as_bytes());
    Some(h.finalize().to_hex()[..32].to_owned())
}

impl Card {
    fn of(w: &Work, pinned: bool) -> Self {
        // External records use the work key alone. They don't establish a
        // physical carrier that could be recovered under a new work key.
        let mut files: Vec<_> = w
            .carriers
            .iter()
            .filter(|c| c.status == "文件")
            .map(|c| c.file_id.clone())
            .collect();
        files.sort_unstable();
        Self {
            work: w.identity.work_id.clone(),
            files,
            text: text_key(w),
            pinned,
        }
    }
}

fn valid_title(title: &str) -> bool {
    !title.trim().is_empty()
        && title.len() <= 512
        && title.graphemes(true).count() <= 24
        && !title.chars().any(char::is_control)
}

fn key(s: &str, prefix: &str, digits: usize) -> bool {
    s.strip_prefix(prefix)
        .is_some_and(|id| id.len() == digits && id.bytes().all(|c| c.is_ascii_hexdigit()))
}

impl Saved {
    fn decode(bytes: &[u8]) -> Result<Self, String> {
        if let Ok(saved) = serde_json::from_slice::<Self>(bytes)
            && saved.schema == 2
        {
            return Ok(saved);
        }
        let old: Saved<LegacyRow> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if old.schema != 1 || old.rows.len() > MAX_ROWS {
            return Err(INVALID.into());
        }
        let rows = old
            .rows
            .into_iter()
            .enumerate()
            .map(|(r, row)| {
                let y = r as i32 * STEP - 249;
                let items = row
                    .cells
                    .into_iter()
                    .enumerate()
                    .filter_map(|(c, card)| {
                        Some(SavedItem {
                            at: initial_card(c, y),
                            card: card?,
                        })
                    })
                    .collect();
                SavedRow {
                    title: row.title,
                    at: [-257, y],
                    parent: None,
                    fork: None,
                    items,
                }
            })
            .collect();
        Ok(Self {
            schema: 2,
            project: old.project,
            rows,
        })
    }

    fn validate(&self, project: &str) -> Result<(), String> {
        if self.schema != 2 || self.project != project || self.rows.len() > MAX_ROWS {
            return Err(INVALID.into());
        }
        let mut works = BTreeMap::new();
        let mut files = BTreeSet::new();
        let mut centers = BTreeSet::new();
        let mut valid_at = |at: [i32; 2]| {
            at.iter().all(|v| (-COORD_LIMIT..=COORD_LIMIT).contains(v)) && centers.insert(at)
        };
        for (r, row) in self.rows.iter().enumerate() {
            if !valid_title(&row.title) || !valid_at(row.at) {
                return Err(INVALID.into());
            }
            for item in &row.items {
                let card = &item.card;
                if !valid_at(item.at)
                    || !key(&card.work, "work-", 24)
                    || works.insert(&card.work, r).is_some()
                    || card
                        .files
                        .iter()
                        .any(|id| !key(id, "file-", 24) || !files.insert(id))
                    || card.text.as_ref().is_some_and(|id| !key(id, "", 32))
                {
                    return Err(INVALID.into());
                }
            }
        }
        // An ancestor visited on a previous walk is already known to be
        // rooted. Seeing it twice on this walk implies a cycle.
        let mut visited = vec![None; self.rows.len()];
        for (r, row) in self.rows.iter().enumerate() {
            if let Some(id) = &row.fork
                && (row.parent.is_none() || works.get(id).copied() != row.parent)
            {
                return Err(INVALID.into());
            }
            let mut next = Some(r);
            while let Some(i) = next {
                if i >= visited.len() || visited[i] == Some(r) {
                    return Err(INVALID.into());
                }
                if visited[i].is_some() {
                    break;
                }
                visited[i] = Some(r);
                next = self.rows[i].parent;
            }
        }
        Ok(())
    }

    fn reconcile(self, m: &Overview, previous: blake3::Hash) -> Layout {
        // Resolve all prior placements before assigning any new ones. A
        // moved file must beat a different file now occupying its old path.
        let mut works = BTreeMap::new();
        let mut files = BTreeMap::new();
        let mut texts = BTreeMap::new();
        for &i in m.panorama.lanes.iter().flat_map(|l| &l.works) {
            let w = &m.works[i];
            works.insert(&w.identity.work_id, i);
            for c in &w.carriers {
                files.insert(&c.file_id, i);
            }
            if let Some(k) = text_key(w) {
                texts.insert(k, i);
            }
        }
        // Higher ranks win a family merge. Don't transfer a pin when a
        // family splits ambiguously or several cards tie for the same slot.
        let resolve = |card: &Card| {
            let same_work = works.get(&card.work).copied();
            if card.files.is_empty() {
                return Some((3, same_work?));
            }
            // A family key can be reused at the old path. Follow the
            // surviving carriers first, even if the key still exists.
            let mut matches = card.files.iter().filter_map(|id| files.get(id).copied());
            if let Some(i) = matches.next() {
                let rank = if same_work == Some(i) { 3 } else { 2 };
                return matches.all(|j| j == i).then_some((rank, i));
            }
            // No old file survived. The work key alone is insufficient.
            Some((1, *texts.get(card.text.as_ref()?)?))
        };
        let mut claims = vec![((0, 0), None); m.works.len()];
        for item in self.rows.iter().flat_map(|row| &row.items) {
            if let Some((rank, i)) = resolve(&item.card) {
                // Newly identified directory editions used to occupy several
                // independent slots. Keep a unique pin first, otherwise the
                // current guide's position. Two pins are still ambiguous.
                let identity = &m.works[i].identity;
                let preference = if rank == 2 && identity.versions.iter().any(|v| v.guide.is_some())
                {
                    if item.card.pinned {
                        2
                    } else {
                        u8::from(item.card.files.contains(&identity.file_id))
                    }
                } else {
                    0
                };
                let rank = (rank, preference);
                let (best, claim) = &mut claims[i];
                if rank > *best {
                    *best = rank;
                    *claim = Some(&item.card.work);
                } else if rank == *best {
                    *claim = None;
                }
            }
        }
        // Key forks by the old work they actually pointed at. Looking up
        // that old name in the new catalog could pick a replacement work.
        let kept: BTreeMap<_, _> = claims
            .into_iter()
            .enumerate()
            .filter_map(|(i, (_, id))| Some((id?, i)))
            .collect();
        let mut dirty = false;
        let mut holes = Vec::new();
        let mut rows = Vec::with_capacity(self.rows.len());
        for old in &self.rows {
            let mut row = Row::empty(old.title.clone(), old.at);
            row.parent = old.parent;
            row.fork = old.fork.as_ref().and_then(|id| kept.get(id).copied());
            dirty |= old.fork.is_some() && row.fork.is_none();
            for item in &old.items {
                let Some(&work) = kept.get(&item.card.work) else {
                    holes.push(item.at);
                    dirty = true;
                    continue;
                };
                let pinned = item.card.pinned;
                row.items.push(Placement {
                    work,
                    pinned,
                    at: item.at,
                });
                dirty |= item.card != Card::of(&m.works[work], pinned);
            }
            rows.push(row);
        }
        let mut layout = Layout {
            rows,
            index: index(m),
            previous: Some(previous),
            dirty,
        };
        layout.grow(m, &holes);
        layout
    }
}

impl Layout {
    pub fn initial(m: &Overview) -> Self {
        let mut layout = Self {
            rows: Vec::new(),
            index: index(m),
            previous: None,
            dirty: false,
        };
        layout.grow(m, &[]);
        layout
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn load(m: &Overview) -> Result<Self, String> {
        let p = m.position.as_ref().ok_or(STALE)?.layout();
        let Some(bytes) = p.read_checked().map_err(|e| e.to_string())? else {
            return Ok(Self::initial(m));
        };
        // Defer an upgrade write until the next edit or a catalog change.
        let saved = Saved::decode(&bytes)?;
        saved.validate(&p.key)?;
        Ok(saved.reconcile(m, blake3::hash(&bytes)))
    }

    pub fn save(&mut self, m: &Overview) -> Result<(), String> {
        if index(m) != self.index {
            return Err(STALE.into());
        }
        let p = m.position.as_ref().ok_or(STALE)?.layout();
        let mut saved = Saved {
            schema: 2,
            project: p.key.clone(),
            rows: Vec::with_capacity(self.rows.len()),
        };
        let mut owner = vec![None; m.works.len()];
        let mut seen = 0;
        for (r, row) in self.rows.iter().enumerate() {
            let mut items = Vec::with_capacity(row.items.len());
            for item in &row.items {
                let i = item.work;
                if m.panorama.row(i).is_none() || owner[i].replace(r).is_some() {
                    return Err(INVALID.into());
                }
                seen += 1;
                items.push(SavedItem {
                    at: item.at,
                    card: Card::of(&m.works[i], item.pinned),
                });
            }
            saved.rows.push(SavedRow {
                title: row.title.clone(),
                at: row.at,
                parent: row.parent,
                fork: None,
                items,
            });
        }
        if seen != m.panorama.count {
            return Err(INVALID.into());
        }
        for (row, out) in self.rows.iter().zip(&mut saved.rows) {
            if let Some(i) = row.fork {
                let from = owner.get(i).copied().flatten().ok_or(INVALID)?;
                if Some(from) == row.parent {
                    out.fork = Some(m.works[i].identity.work_id.clone());
                }
            }
        }
        saved.validate(&p.key)?;
        let bytes = serde_json::to_vec(&saved).map_err(|e| e.to_string())?;
        p.save_layout(&bytes, self.previous)
            .map_err(|e| e.to_string().replace("请刷新后再试", "请按 R 刷新后再试"))?;
        // Moving an anchor into another direction disconnects it. Only
        // commit this normalization if the optimistic save succeeded.
        for (row, out) in self.rows.iter_mut().zip(&saved.rows) {
            if out.fork.is_none() {
                row.fork = None;
            }
        }
        self.previous = Some(blake3::hash(&bytes));
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests;

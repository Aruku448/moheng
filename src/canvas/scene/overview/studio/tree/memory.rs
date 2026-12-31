//! One project, one small local bookmark. Never serialize a render frame,
//! graph indices, document contents, proof actions, open files or playback.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
struct Bookmark {
    schema: u32,
    project: String,
    explore: bool,
    in_tree: bool,
    feature: Option<String>,
    trials: bool,
    anchor: Option<String>,
    overview: View,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before_fit: Option<View>,
    tree: Tree,
    other_trees: BTreeMap<String, Tree>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    editions: Option<editions::Session>,
}

impl View {
    pub(in crate::canvas::scene::overview::studio) fn valid(&self) -> bool {
        (0.01..=2.4).contains(&self.zoom) && self.pan.iter().all(|p| p.is_finite())
    }
}

// Validate only the requested paths using the same rules that build the
// actual tree. Folded ancestors are traversed here without opening them.
// Extra neighbours can move a previously opened child past a batch boundary.
#[derive(Default)]
pub(super) struct Recovery<'a> {
    needed: BTreeSet<&'a str>,
    pages: BTreeMap<String, usize>,
}
impl<'a> Recovery<'a> {
    fn remember(&mut self, path: &'a str) {
        let mut p = path;
        while self.needed.insert(p) {
            let Some((parent, _)) = p.rsplit_once('/') else {
                break;
            };
            p = parent;
        }
    }
    pub(super) fn include(&mut self, parent: &str, path: &str, rank: usize) -> bool {
        if !self.needed.contains(path) {
            return false;
        }
        if rank >= BATCH {
            let limit = self.pages.entry(parent.to_owned()).or_default();
            *limit = (*limit).max((rank / BATCH + 1) * BATCH);
        }
        true
    }
}

impl Tree {
    fn restore(&mut self, map: &Overview) -> bool {
        if self.root_index(map).is_none() {
            return false;
        }
        if !self.camera.valid() {
            self.camera = View::default();
        }
        self.previous_view = self.previous_view.take().filter(View::valid);
        let mut recovery = Recovery::default();
        for p in self
            .open
            .iter()
            .chain(self.limits.keys())
            .chain([&self.pick])
        {
            // A valid path never recurses through an ancestor. Bound the
            // prefix set too, even if a damaged file contains many separators.
            if p.len() <= 32768 && p.matches('/').count() <= map.works.len().min(512) {
                recovery.remember(p);
            }
        }
        let paths = self.project(map, Some(&mut recovery), false);
        let pages = recovery.pages;
        let valid: BTreeSet<_> = paths.iter().map(|n| n.path.as_str()).collect();
        let mut seen = BTreeSet::new();
        self.open
            .retain(|p| valid.contains(p.as_str()) && seen.insert(p.clone()));
        self.limits
            .retain(|p, k| valid.contains(p.as_str()) && *k >= BATCH);
        for (p, limit) in pages {
            let count = self.limits.entry(p).or_default();
            *count = (*count).max(limit);
        }
        let nodes = self.layout(map);
        if !nodes.iter().any(|n| n.path == self.pick) {
            // A deleted edge must not silently switch to the same work
            // in another branch. Reveal the closest surviving ancestor.
            let n = nodes
                .iter()
                .filter(|n| {
                    self.pick
                        .strip_prefix(&n.path)
                        .is_some_and(|tail| tail.starts_with('/'))
                })
                .max_by_key(|n| n.path.len())
                .unwrap_or(&nodes[0]);
            self.pick = n.path.clone();
            self.camera.pan = n.pos.map(|v| -v * self.camera.zoom);
            self.previous_view = None;
        }
        true
    }
}

impl Gallery {
    pub(in crate::canvas) fn bookmark(&self, map: &Overview) -> Option<Vec<u8>> {
        let s = &self.studio;
        let mut tree = s.tree.clone();
        tree.settle();
        let mark = Bookmark {
            schema: 1,
            project: map.position.as_ref()?.key.clone(),
            explore: s.explore,
            in_tree: s.in_tree,
            feature: s
                .feature
                .selected(map)
                .or_else(|| feature::opening(map))
                .map(|i| map.works[i].identity.work_id.clone()),
            trials: s.trials,
            anchor: s.anchor.clone(),
            before_fit: s
                .spotlight
                .as_ref()
                .map_or(&s.before_fit, |f| &f.before_fit)
                .clone(),
            overview: s
                .spotlight
                .as_ref()
                .map_or(&s.overview, |f| &f.original)
                .clone(),
            tree,
            other_trees: s.other_trees.clone(),
            editions: (!s.editions.work.is_empty()).then(|| s.editions.clone()),
        };
        serde_json::to_vec(&mark).ok()
    }

    pub(in crate::canvas) fn reopen(map: &Overview) -> Option<Self> {
        let slot = map.position.as_ref()?;
        let mut m: Bookmark = serde_json::from_slice(&slot.read()?).ok()?;
        if m.schema != 1 || m.project != slot.key {
            return None;
        }
        let mut gallery = Self::default();
        let s = &mut gallery.studio;
        s.explore = m.explore;
        s.trials = m.trials;
        s.anchor = m.anchor;
        if m.overview.valid() {
            s.overview = m.overview;
            s.before_fit = m.before_fit.filter(View::valid);
        }
        if let Some(id) = m.feature
            && let Some(i) = map.works.iter().position(|w| w.identity.work_id == id)
        {
            s.feature.focus(map, i);
        }
        if m.tree.restore(map) {
            s.tree = m.tree;
            s.in_tree = m.in_tree;
        } else if m.in_tree {
            s.explore = false;
        }
        m.other_trees
            .retain(|id, t| *id == t.root && *id != s.tree.root && t.restore(map));
        s.other_trees = m.other_trees;
        if let Some(mut e) = m.editions
            && e.reconcile(map)
        {
            s.editions = e;
        }
        Some(gallery)
    }
}

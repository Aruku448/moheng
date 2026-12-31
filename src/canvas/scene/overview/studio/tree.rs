//! A path is a particular occurrence of a work. Keep only paths, batches and
//! cameras in history. Rebuild the slots and proof handles from this Overview
//! each time, including after a refresh that reorders works or carriers.
use super::*;
use crate::canvas::TreeControl;
use crate::canvas::motion::{EXPAND, FOLD, Transition};
use std::{collections::BTreeMap, time::Instant};

mod draw;
mod memory;
const BATCH: usize = 3;
const STEP: f32 = 222.;
const SIDE: f32 = 442.;
const NEXT: f32 = 344.;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Tree {
    pub(super) camera: View,
    root: String,
    pick: String,
    // Oldest first. Folding a branch leaves the state below it intact.
    open: Vec<String>,
    limits: BTreeMap<String, usize>,
    #[serde(skip)]
    motion: Option<Pan>,
    #[serde(skip)]
    branches: BTreeMap<String, Transition>,
    #[serde(skip)]
    extent: [f32; 4],
    pub(super) previous_view: Option<View>,
}
#[derive(Clone)]
struct Pan {
    progress: Transition,
    from: [f32; 2],
    to: [f32; 2],
    opening: Option<String>,
}

#[derive(Debug)]
enum Branch {
    Root,
    Local(Vec<usize>),
    Cross(usize),
    Editions(usize),
}
struct Node {
    path: String,
    parent: usize,
    // For an external endpoint or a strip of versions, i is the local work.
    i: usize,
    carrier: usize,
    edge: Branch,
    back: Option<usize>,
    pos: [f32; 2],
    reveal: f32,
    moving_parent: Option<usize>,
    closing: bool,
    expanded: bool,
    count: usize,
    remaining: usize,
}

struct ColumnSpan {
    moving_parent: Option<usize>,
    bottom: f32,
    reveal: f32,
}

impl Node {
    fn children(&self, map: &Overview) -> [Vec<Branch>; 2] {
        let mut out: [Vec<_>; 2] = Default::default();
        if self.back.is_some() || !matches!(self.edge, Branch::Local(_) | Branch::Root) {
            return out;
        }
        let id = &map.works[self.i].identity;
        // Only the first fork splits by direction. Deeper branches grow
        // outwards on their side. Arrows always use the source in the graph.
        let side = |outgoing: bool| {
            usize::from(if matches!(self.edge, Branch::Root) {
                outgoing
            } else {
                self.pos[0] > 0.
            })
        };
        for &k in &map.studio.cross[self.i] {
            out[side(map.relations[k].source.work_id == id.work_id)].push(Branch::Cross(k));
        }
        let mut groups = map.studio.branches(self.i);
        // Show evidence of creation first. The reverse traversal of this
        // exact edge is redundant, but an opposite verb is independent.
        groups.sort_by_key(|g| map.studio.links[g[0]].direct.is_none());
        for group in groups {
            if matches!(&self.edge, Branch::Local(incoming) if *incoming == group) {
                continue;
            }
            let l = &map.studio.links[group[0]];
            out[side(l.from == self.i)].push(Branch::Local(group));
        }
        if id.versions.len() > 1 {
            for start in (0..id.versions.len()).step_by(4) {
                let list = &mut out[side(false)];
                let offset = (start / 4 + usize::from(!list.is_empty())).min(list.len());
                list.insert(offset, Branch::Editions(start));
            }
        }
        out
    }
}

impl Tree {
    pub(super) fn locate(&self) -> Op {
        Op::TreePick(self.pick.clone())
    }
    pub(super) fn confirm(&self, map: &Overview) -> Option<Action> {
        let nodes = self.layout(map);
        let n = self.picked(&nodes)?;
        Some(if let Some(index) = n.back {
            op(Op::TreePick(nodes[index].path.clone()))
        } else if n.count == 0 {
            Action::Open(map.works[n.i].carriers[n.carrier].open())
        } else {
            n.toggle(TreeControl::Cover)
        })
    }
    fn root_index(&self, map: &Overview) -> Option<usize> {
        map.works
            .iter()
            .position(|w| w.identity.work_id == self.root)
    }

    // Breadth first. A node owns a lane in its own column. Only columns
    // *beyond* a newly opened branch may need to make room. Never re-root.
    fn layout(&self, map: &Overview) -> Vec<Node> {
        self.project(map, None, false)
    }
    fn project(
        &self,
        map: &Overview,
        mut recovery: Option<&mut memory::Recovery>,
        drawing: bool,
    ) -> Vec<Node> {
        let Some(i) = self.root_index(map) else {
            return vec![];
        };
        let mut nodes = vec![Node {
            path: self.root.clone(),
            parent: 0,
            i,
            carrier: 0,
            edge: Branch::Root,
            back: None,
            pos: [0., 0.],
            reveal: 1.,
            moving_parent: None,
            closing: false,
            expanded: false,
            count: 0,
            remaining: 0,
        }];
        let mut cursor = 0;
        let mut columns: BTreeMap<i32, Vec<ColumnSpan>> = BTreeMap::new();
        while cursor < nodes.len() {
            let n = &nodes[cursor];
            let sides = n.children(map);
            let count = sides.iter().map(Vec::len).sum();
            let path = n.path.clone();
            let [x, y] = n.pos;
            let i = n.i;
            let expanded = count > 0 && self.open.contains(&path);
            // A retracting subtree lives only in the picture, never in the
            // selection, persistence or navigation projections.
            let transition = drawing.then(|| self.branches.get(&path)).flatten();
            let reveal = n.reveal * transition.map_or(1., |t| t.value);
            let moving_parent = transition.map(|_| cursor).or(n.moving_parent);
            let closing = n.closing || !expanded;
            nodes[cursor].count = count;
            nodes[cursor].expanded = expanded;
            if expanded || recovery.is_some() || transition.is_some() {
                let limit = self.limits.get(&path).copied().unwrap_or(BATCH);
                for (side, list) in sides.into_iter().enumerate().filter(|(_, l)| !l.is_empty()) {
                    let sign = if side == 0 { -1. } else { 1. };
                    let nx = sign * if x == 0. { SIDE } else { x.abs() + NEXT };
                    let top = y - (list.len().min(BATCH) - 1) as f32 * 0.5 * STEP;
                    // Siblings folding under the same parent keep their
                    // spacing. Other branches reclaim that space gradually.
                    let column = columns.entry(nx as i32).or_default();
                    let mut next = top;
                    for span in column.iter() {
                        if span.moving_parent == moving_parent {
                            next = next.max(span.bottom);
                        } else {
                            next += (span.bottom - next).max(0.) * span.reveal;
                        }
                    }
                    nodes[cursor].remaining += list.len().saturating_sub(limit);
                    for (rank, edge) in list.into_iter().enumerate() {
                        if recovery.is_none() && rank >= limit {
                            break;
                        }
                        let (j, carrier, suffix) = match &edge {
                            Branch::Local(g) => {
                                let l = &map.studio.links[g[0]];
                                let j = l.other(i);
                                (
                                    j,
                                    l.carrier(j),
                                    format!(
                                        "{}:{}:{}",
                                        l.from == i,
                                        l.label,
                                        map.works[j].identity.work_id
                                    ),
                                )
                            }
                            Branch::Cross(k) => {
                                let r = &map.relations[*k];
                                (
                                    i,
                                    0,
                                    format!(
                                        "x:{}:{}:{}",
                                        r.source.file_id, r.relation, r.product.file_id
                                    ),
                                )
                            }
                            Branch::Editions(start) => (i, 0, format!("v:{start}")),
                            Branch::Root => unreachable!(),
                        };
                        let child = format!("{path}/{suffix}");
                        if let Some(r) = recovery.as_mut()
                            && !r.include(&path, &child, rank)
                        {
                            continue;
                        }
                        let mut back = None;
                        if matches!(edge, Branch::Local(_)) {
                            let mut a = cursor;
                            loop {
                                if nodes[a].i == j {
                                    back = Some(a);
                                    break;
                                }
                                if a == 0 {
                                    break;
                                }
                                a = nodes[a].parent;
                            }
                        }
                        nodes.push(Node {
                            path: child,
                            parent: cursor,
                            i: j,
                            carrier,
                            edge,
                            back,
                            pos: [nx, next],
                            reveal,
                            moving_parent,
                            closing,
                            expanded: false,
                            count: 0,
                            remaining: 0,
                        });
                        next += STEP;
                    }
                    // One bound per contiguous run, even for a large subtree.
                    if let Some(span) = column
                        .last_mut()
                        .filter(|s| s.moving_parent == moving_parent)
                    {
                        span.bottom = next;
                    } else if reveal > 0. {
                        column.push(ColumnSpan {
                            moving_parent,
                            bottom: next,
                            reveal,
                        });
                    }
                }
            }
            cursor += 1;
        }
        nodes
    }

    fn picked<'a>(&self, nodes: &'a [Node]) -> Option<&'a Node> {
        nodes
            .iter()
            .find(|n| n.path == self.pick)
            .or_else(|| nodes.first())
    }
    pub(super) fn selection(&self, map: &Overview) -> Option<(usize, usize)> {
        self.picked(&self.layout(map)).map(|n| (n.i, n.carrier))
    }
    pub(super) fn constrain(&mut self) {
        let v = &mut self.camera;
        for k in 0..2 {
            let margin = if k == 0 { EW * 0.35 } else { EH * 0.35 };
            v.pan[k] = v.pan[k].clamp(
                -self.extent[k + 2] * v.zoom - margin,
                -self.extent[k] * v.zoom + margin,
            );
        }
    }
    // Pointer down fixes the drag origin at the last displayed position.
    // Until a drag actually starts, a second click can still reverse the pan.
    pub(super) fn hold(&mut self) {
        if let Some(pan) = &mut self.motion {
            pan.progress = Transition::at(pan.progress.value);
        }
    }
    pub(super) fn interrupt(&mut self) {
        self.motion = None;
        self.previous_view = None;
    }
    // Both history and disk bookmarks keep the intended endpoint, or the
    // actual position if the user has already taken over the camera.
    fn settle(&mut self) {
        if let Some(m) = self.motion.take()
            && m.progress.moving()
        {
            self.camera.pan = if m.progress.target == 0. {
                m.from
            } else {
                m.to
            };
        }
        self.branches.clear();
    }

    pub(super) fn fit(&mut self, map: &Overview, span: [f32; 2]) {
        self.motion = None;
        self.branches.clear();
        if let Some(old) = self.previous_view.take() {
            self.camera = old;
            return;
        }
        let mut min = [-212f32, -163f32];
        let mut max = [212f32, 185f32];
        for node in self.layout(map).iter().skip(1) {
            for (k, margin) in [107., 113.].into_iter().enumerate() {
                min[k] = min[k].min(node.pos[k] - margin);
                max[k] = max[k].max(node.pos[k] + margin);
            }
        }
        self.previous_view = Some(self.camera.clone());
        let zoom = (span[0] / (max[0] - min[0]))
            .min(span[1] / (max[1] - min[1]))
            .clamp(0.01, 1.0);
        self.camera = View {
            zoom,
            pan: [0, 1].map(|k| -0.5 * (max[k] + min[k]) * zoom),
        };
    }

    // Move only as far as needed to reveal the next tile. Keep the zoom and
    // both world axes unchanged when there is already room.
    fn act(&mut self, map: &Overview, action: Op, span: [f32; 2]) {
        let (path, fold, pick) = match action {
            // Dispatch using the live branch state. The same painted control
            // may be clicked twice before the next redraw.
            Op::TreeToggle(k, _) => {
                let fold = self.open.contains(&k);
                (k, fold, false)
            }
            Op::TreeExpand(k) => (k, false, false),
            Op::TreeFold(k) => (k, true, false),
            Op::TreePick(k) => (k, false, true),
            _ => return,
        };
        let before = self.layout(map);
        let Some(n) = before.iter().find(|n| n.path == path) else {
            return;
        };
        let previous = self.motion.take();
        self.previous_view = None;
        self.pick = path.clone();
        let mut target = n.pos;
        let mut pad = [
            if matches!(n.edge, Branch::Root) {
                210.
            } else {
                106.
            },
            112.,
        ];
        let now = Instant::now();
        let ms = if fold { FOLD } else { EXPAND };
        if !pick && n.count > 0 {
            self.open.retain(|k| k != &path);
            if !fold {
                if n.expanded {
                    let limit = self.limits.entry(path.clone()).or_insert(BATCH);
                    *limit = limit.saturating_add(BATCH);
                }
                self.open.push(path.clone());
                let next = self.layout(map);
                let children: Vec<_> = next
                    .iter()
                    .skip(1)
                    .filter(|c| next[c.parent].path == path)
                    .filter(|c| !n.expanded || !before.iter().any(|old| old.path == c.path))
                    .take(BATCH)
                    .collect();
                // Keep the whole new batch visible when it fits. A re-opened
                // root can have two sides, and should stay in place.
                if let (Some(first), Some(last)) = (children.first(), children.last())
                    && (n.pos[0] != 0. || n.expanded)
                {
                    // Do not slide the parent out of view merely to fit a
                    // third sibling. New batches, however, should be revealed.
                    target = first.pos;
                    if n.expanded {
                        target[1] = (first.pos[1] + last.pos[1]) * 0.5;
                        pad[1] = 110. + (last.pos[1] - first.pos[1]).abs() * 0.5;
                    } else if let Some(closest) = children.iter().min_by(|a, b| {
                        (a.pos[1] - n.pos[1])
                            .abs()
                            .total_cmp(&(b.pos[1] - n.pos[1]).abs())
                    }) {
                        target[1] = closest.pos[1];
                    }
                }
            }
            if fold || !n.expanded {
                let reveal = self
                    .branches
                    .entry(path.clone())
                    .or_insert_with(|| Transition::at(if fold { 1. } else { 0. }));
                let goal = if fold { 0. } else { 1. };
                reveal.aim(goal, ms, now);
                // Only reverse the automatic nudge belonging to this exact
                // occurrence. A drag or wheel has already cancelled it.
                if let Some(mut pan) = previous.filter(|p| p.opening.as_ref() == Some(&path)) {
                    pan.progress.aim(goal, ms, now);
                    self.motion = Some(pan);
                    return;
                }
            }
        }
        let from = self.camera.pan;
        let mut to = from;
        for k in 0..2 {
            let margin = pad[k];
            let room = (span[k] * 0.5 - margin * self.camera.zoom).max(0.);
            let screen = from[k] + target[k] * self.camera.zoom;
            to[k] += screen.clamp(-room, room) - screen;
        }
        if to != from {
            let mut progress = Transition::default();
            progress.aim(1., ms, now);
            let opening = (!pick && !fold && !n.expanded).then_some(path);
            self.motion = Some(Pan {
                progress,
                from,
                to,
                opening,
            });
        }
    }
    // Explicitly interruptible. No timer, history navigation or media tick
    // ever changes the selected work.
    pub(super) fn frame(&mut self, map: &Overview, now: Instant) -> Layout {
        self.branches.retain(|_, reveal| {
            reveal.advance(now);
            reveal.moving()
        });
        if let Some(a) = &mut self.motion {
            if a.progress.moving() {
                let progress = a.progress.advance(now);
                self.camera.pan = [0, 1].map(|k| a.from[k] + (a.to[k] - a.from[k]) * progress);
            }
            if !a.progress.moving()
                && a.opening
                    .as_ref()
                    .is_none_or(|p| !self.branches.contains_key(p))
            {
                self.motion = None;
            }
        }
        let mut nodes = self.project(map, None, true);
        self.extent = [0.; 4];
        for n in &mut nodes {
            for k in 0..2 {
                self.extent[k] = self.extent[k].min(n.pos[k]);
                self.extent[k + 2] = self.extent[k + 2].max(n.pos[k]);
            }
            n.pos[0] -= n.pos[0].signum() * (1. - n.reveal) * 28.;
        }
        let active = nodes.iter().position(|n| n.path == self.pick).unwrap_or(0);
        if let Some(n) = nodes.get(active) {
            self.pick = n.path.clone();
        }
        Layout { nodes, active }
    }
    pub(super) fn escape(&self, map: &Overview) -> Op {
        let nodes = self.layout(map);
        self.open
            .iter()
            .rev()
            .find(|p| **p != self.root && nodes.iter().any(|n| n.expanded && n.path == **p))
            .map(|p| Op::TreeFold(p.clone()))
            .unwrap_or(Op::Trails)
    }
}
pub(super) struct Layout {
    nodes: Vec<Node>,
    active: usize,
}

impl State {
    pub(super) fn visit(&mut self, map: &Overview, i: usize) {
        self.explore = true;
        // A trip through G, C or a media view should preserve the same
        // occurrence, even if another branch has the same work.
        if self.in_tree {
            let layout = self.tree.layout(map);
            if self.tree.picked(&layout).is_some_and(|n| n.i == i) {
                return;
            }
            if let Some(n) = layout
                .iter()
                .find(|n| n.i == i && matches!(n.edge, Branch::Root | Branch::Local(_)))
            {
                self.tree_action(map, Op::TreePick(n.path.clone()));
                return;
            }
        }
        self.enter(map, i);
    }
    pub(super) fn enter(&mut self, map: &Overview, i: usize) {
        self.explore = true;
        let id = &map.works[i].identity.work_id;
        if self.tree.root != *id {
            if !self.tree.root.is_empty() {
                self.tree.settle();
                self.other_trees
                    .insert(self.tree.root.clone(), std::mem::take(&mut self.tree));
            }
            self.tree = self.other_trees.remove(id).unwrap_or_else(|| Tree {
                root: id.clone(),
                pick: id.clone(),
                open: vec![id.clone()],
                ..Tree::default()
            });
        }
        self.in_tree = true;
        if self.tree.pick != *id {
            self.tree.act(map, Op::TreePick(id.clone()), self.span);
        }
    }
    pub(super) fn tree_action(&mut self, map: &Overview, cmd: Op) {
        if self.in_tree {
            self.tree.act(map, cmd, self.span);
        }
    }
}

impl Gallery {
    pub(in crate::canvas) fn tree_moving(&self) -> bool {
        let s = &self.studio;
        !s.away
            && !s.editions.showing
            && s.explore
            && s.in_tree
            && (s.tree.motion.is_some() || !s.tree.branches.is_empty())
    }
}

#[cfg(test)]
mod tests;

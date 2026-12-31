//! Place only unclaimed works. The saved arrangement is the starting set,
//! including directions created by hand. No name or proximity is evidence.
use super::{
    Layout, Overview, Placement, Row,
    spacing::{Footprint::*, Space, first},
};
use crate::lineage::{extract::Kind, panorama::topic};
use std::{cmp::Reverse, collections::BinaryHeap};

// Prefer a documented creative decision to an incidental input. Within a
// tier, grow towards products before following a link back to a new source.
// Studio's stable edge order resolves ties. A row owns a single placement,
// while the panorama keeps the full set of sources independently.
#[derive(PartialOrd, Ord, PartialEq, Eq)]
struct Candidate {
    waiting: bool,
    secondary: bool,
    upstream: bool,
    edge: usize,
}

struct Growth<'a> {
    m: &'a Overview,
    rows: &'a mut Vec<Row>,
    space: Space,
    locations: Vec<Option<(usize, [i32; 2])>>,
    pending: BinaryHeap<Reverse<Candidate>>,
    remaining: Vec<usize>,
    prepared: Vec<bool>,
    continued: Vec<bool>,
}

impl Layout {
    pub(super) fn grow(&mut self, m: &Overview, holes: &[[i32; 2]]) {
        let mut locations = vec![None; m.works.len()];
        let mut count = 0;
        for (r, row) in self.rows.iter().enumerate() {
            for item in &row.items {
                locations[item.work] = Some((r, item.at));
                count += 1;
            }
        }
        if count == m.panorama.count {
            return;
        }
        self.dirty = true;
        let mut g = Growth {
            m,
            space: Space::new(&self.rows, holes),
            rows: &mut self.rows,
            locations,
            pending: BinaryHeap::new(),
            remaining: (0..m.works.len())
                .map(|i| m.panorama.sources(i).iter().map(|s| s.links.len()).sum())
                .collect(),
            prepared: vec![false; m.works.len()],
            continued: vec![false; m.works.len()],
        };
        // Resolve all existing endpoints before the first insertion, even
        // if the new work sorts ahead of its source in the new panorama.
        for i in 0..m.works.len() {
            if g.locations[i].is_some() {
                g.offer(i);
            }
        }
        g.expand();
        // Only components with no route to the saved board start below it.
        for lane in &m.panorama.lanes {
            for (k, &work) in lane.works.iter().enumerate() {
                if g.locations[work].is_none() {
                    g.seed(&lane.title, &lane.works[k..]);
                    g.expand();
                }
            }
        }
    }
}

impl Growth<'_> {
    fn offer(&mut self, anchor: usize) {
        for &edge in &self.m.studio.incident[anchor] {
            let link = &self.m.studio.links[edge];
            if !link.guides_layout(self.m) {
                continue;
            }
            let upstream = link.to == anchor;
            if self.locations[link.other(anchor)].is_some() {
                self.continued[link.from] = true;
                continue;
            }
            let kind = self.m.relations[link.direct.unwrap()].kind;
            let secondary = !matches!(kind, Kind::Adopted | Kind::Basis | Kind::Generated);
            // Give the other arms a chance to arrive first. Each incoming
            // link gets offered once. The last one releases this result at
            // normal priority. Earlier offers stay available to break cycles.
            let work = link.other(anchor);
            if !upstream {
                self.remaining[work] -= 1;
            }
            self.pending.push(Reverse(Candidate {
                waiting: self.remaining[work] != 0,
                secondary,
                upstream,
                edge,
            }));
        }
    }

    fn put(&mut self, row: usize, work: usize, at: [i32; 2]) {
        self.rows[row].items.push(Placement {
            work,
            at,
            pinned: false,
        });
        self.space.occupy(Cover, at);
        self.locations[work] = Some((row, at));
        self.offer(work);
    }

    fn start(&mut self, title: &str, work: usize, via: Option<(usize, bool)>) -> usize {
        let row = if let Some((anchor, upstream)) = via {
            let (parent, pos) = self.locations[anchor].unwrap();
            let mut row = Row::empty(title.to_owned(), self.space.branch(pos, upstream));
            row.parent = Some(parent);
            row.fork = Some(anchor);
            row
        } else {
            Row::empty(title.to_owned(), self.space.below(-257))
        };
        self.start_row(row, work)
    }

    fn start_row(&mut self, row: Row, work: usize) -> usize {
        let at = row.at;
        self.space.occupy(Label, at);
        let r = self.rows.len();
        self.rows.push(row);
        self.put(r, work, first(at));
        r
    }

    fn tail(&self, i: usize) -> Option<usize> {
        let (r, _) = self.locations[i]?;
        (!self.continued[i] && self.rows[r].items.last()?.work == i).then_some(r)
    }

    // A separate chain may not yet have a single offer in the queue.
    // Start it beside the known arm. Never invent a fork to link two
    // independent roots. Leave cycles to the ordinary frontier.
    fn start_inputs(&mut self, result: usize, beside: [i32; 2]) -> bool {
        let inputs = self.m.panorama.sources(result);
        if inputs.len() < 2 || self.prepared[result] {
            return false;
        }
        self.prepared[result] = true;
        let mut started = false;
        for source in inputs {
            if self.locations[source.work].is_some() {
                continue;
            }
            let (root, steps) = self.origin(source.work);
            if self.locations[root].is_some() || !self.m.panorama.sources(root).is_empty() {
                continue;
            }
            let at = [
                beside[0].saturating_sub(steps.saturating_mul(314)),
                beside[1],
            ];
            let Some(label) = self.space.parallel(at) else {
                continue;
            };
            let title = topic(self.m.studio.cards[root].role);
            self.start_row(Row::empty(title.to_owned(), label), root);
            started = true;
        }
        started
    }

    fn junction(&self, work: usize) -> Option<(usize, [i32; 2])> {
        let sources = self.m.panorama.sources(work);
        if sources.len() < 2 {
            return None;
        }
        let mut left = i32::MAX;
        let mut right = i32::MIN;
        let mut top = i32::MAX;
        let mut bottom = i32::MIN;
        for source in sources {
            let (_, [x, y]) = self.locations[source.work]?;
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
        // Don't strand a result halfway across an intentionally spread-out
        // arrangement. In that case grow locally from a single branch.
        if right - left > 3 * 314 || bottom - top > 4 * super::STEP {
            return None;
        }
        let row = sources.iter().find_map(|s| self.tail(s.work))?;
        Some((row, self.space.junction(right, (top + bottom) / 2)?))
    }

    fn expand(&mut self) {
        while let Some(Reverse(next)) = self.pending.pop() {
            let link = &self.m.studio.links[next.edge];
            let (source, work) = if next.upstream {
                (link.to, link.from)
            } else {
                (link.from, link.to)
            };
            // Several carriers, several parents, or a cycle can lead here.
            if self.locations[work].is_some() {
                continue;
            }
            let (_, at) = self.locations[source].unwrap();
            if next.upstream && !self.prepared[source] {
                // A later import can complete a result already pinned in place.
                let beside = self
                    .m
                    .panorama
                    .sources(source)
                    .iter()
                    .filter_map(|s| self.locations[s.work].map(|(_, p)| p))
                    .find(|p| p[0] < at[0])
                    .unwrap_or([at[0] - 328, at[1]]);
                if self.start_inputs(source, beside) {
                    self.pending.push(Reverse(next));
                    continue;
                }
            } else if !next.upstream && self.remaining[work] > 0 && self.start_inputs(work, at) {
                self.pending.push(Reverse(next));
                continue;
            }
            if let Some((r, pos)) = self.junction(work) {
                self.put(r, work, pos);
                continue;
            }
            if !next.upstream
                && let Some(r) = self.tail(source)
                && let Some(pos) = self.space.continuation(at)
            {
                self.put(r, work, pos);
            } else {
                // Never insert between existing neighbours or fill a user's
                // empty branch. A blocked continuation can branch as well.
                self.start(
                    topic(self.m.studio.cards[work].role),
                    work,
                    Some((source, next.upstream)),
                );
            }
        }
    }

    // A suggested lane may start halfway along a new chain or contain
    // siblings grouped by topic. Reach one source first. This walk runs
    // once per connected component and terminates even for a closed loop.
    fn origin(&self, mut work: usize) -> (usize, i32) {
        let mut visited = std::collections::BTreeSet::new();
        while let Some(parent) = self.m.panorama.sources(work).first() {
            if !visited.insert(work) {
                break;
            }
            work = parent.work;
        }
        (work, visited.len() as i32)
    }

    fn seed(&mut self, title: &str, works: &[usize]) {
        let (mut last, _) = self.origin(works[0]);
        let r = self.start(title, last, None);
        if last != works[0] {
            return;
        }
        // Preserve the recommended path and its ordinary reference context.
        // Stop before packing a separate directed chain into a topic group.
        for &work in &works[1..] {
            if self.locations[work].is_some() {
                break;
            }
            let guides = |i: usize| {
                self.m.studio.incident[i]
                    .iter()
                    .map(|&k| &self.m.studio.links[k])
                    .filter(|l| l.guides_layout(self.m))
            };
            if !guides(work).any(|l| l.from == last)
                && (guides(work).next().is_some() || guides(last).any(|l| l.from == last))
            {
                break;
            }
            if self.m.panorama.sources(work).len() > 1 {
                self.start_inputs(work, self.locations[last].unwrap().1);
                // Continue the suggested path only when all arms are ready.
                let Some((row, pos)) = self.junction(work) else {
                    break;
                };
                self.put(row, work, pos);
                if row != r {
                    break;
                }
                last = work;
                continue;
            }
            let Some(pos) = self.space.continuation(self.locations[last].unwrap().1) else {
                break;
            };
            self.put(r, work, pos);
            last = work;
        }
    }
}

//! The saved plane uses cover centres in world units. Temporary filters are
//! compact projections and never participate in editing or persistence.
use super::*;
use crate::lineage::layout::Row;

impl Gallery {
    pub(in crate::canvas) fn scroll_plane(&mut self, step: f32) -> bool {
        if self.naming() {
            return true;
        }
        let s = &mut self.studio;
        if s.editions.showing && !s.away && !s.recent.open {
            s.editions.camera.pan[0] += step.clamp(-3., 3.) * 160.;
            s.constrain();
            return true;
        }
        if !s.explore || s.away || s.in_tree || s.recent.open {
            return false;
        }
        s.overview.pan[0] += step.clamp(-3., 3.) * 160.;
        s.constrain();
        true
    }
}

impl State {
    pub(super) fn filtered(&self) -> bool {
        self.trials || self.spotlight.is_some()
    }
    pub(super) fn label_at(&self, rank: usize, row: &Row) -> [f32; 2] {
        if self.filtered() {
            [-257., rank as f32 * DY - 249.]
        } else {
            row.at.map(|v| v as f32)
        }
    }
    pub(super) fn item_at(&self, rank: usize, row: &Row, index: usize) -> [f32; 2] {
        if self.filtered() {
            [
                -92. + panorama::STRIDE * index as f32,
                rank as f32 * DY - 251.,
            ]
        } else {
            row.items[index].at.map(|v| v as f32)
        }
    }

    pub(super) fn vertical_range(&self) -> (f32, f32) {
        if self.filtered() || self.editor.rows().is_empty() {
            return (0., self.rows.saturating_sub(3) as f32 * DY);
        }
        let (lo, hi) = self
            .editor
            .rows()
            .iter()
            .flat_map(|r| std::iter::once(r.at[1] - 2).chain(r.items.iter().map(|p| p.at[1])))
            .fold((0, 0), |(lo, hi), v| (lo.min(v), hi.max(v)));
        ((lo as f32 + 251.).min(0.), (hi as f32 - 201.).max(0.))
    }

    pub(super) fn end_space(&mut self) {
        self.before_fit = None;
        let y = self.vertical_range().1;
        self.overview.pan = [0., -y * self.overview.zoom];
        if !self.filtered()
            && let Some(last) = self.editor.rows().last()
        {
            self.show_point(last.at);
        }
    }
    // Pan the minimum distance necessary to show both the artwork and its
    // caption, including on horizontally extended paths.
    pub(super) fn show_point(&mut self, at: [i32; 2]) {
        let v = &mut self.overview;
        for k in 0..2 {
            let span = if self.span[k] > 0. {
                self.span[k]
            } else {
                [panorama::WIDTH, EH][k]
            };
            let pos = (at[k] as f32 + [0., 28.][k]) * v.zoom + v.pan[k];
            let radius = (span * 0.5 - [120., 108.][k] * v.zoom).max(0.);
            v.pan[k] += pos.clamp(-radius, radius) - pos;
        }
    }
    pub(super) fn locate_item(&mut self, m: &Overview, i: usize) {
        let (_, rows) = self.directions(m);
        let Some((r, c)) = self.editor.location(i) else {
            return;
        };
        let Some(rank) = rows.iter().position(|&n| n == r) else {
            return;
        };
        let pt = self.item_at(rank, &self.editor.rows()[r], c);
        self.overview = View {
            pan: [-pt[0], -pt[1] - 25.],
            zoom: 1.,
        };
        self.before_fit = None;
        self.anchor = Some(m.works[i].identity.work_id.clone());
    }
    pub(super) fn fit_space(&mut self, m: &Overview) {
        if let Some(view) = self.before_fit.take() {
            self.overview = view;
            return;
        }
        let (_, rows) = self.directions(m);
        let mut lo = [-668_f32, -171.];
        let mut hi = [-415_f32, 166.];
        let mut include = |[x, y]: [f32; 2]| {
            lo[0] = lo[0].min(x - 126.);
            lo[1] = lo[1].min(y - 99.);
            hi[0] = hi[0].max(x + 126.);
            hi[1] = hi[1].max(y + 145.);
        };
        for (rank, &r) in rows.iter().enumerate() {
            let row = &self.editor.rows()[r];
            include(self.label_at(rank, row));
            for c in 0..row.items.len() {
                include(self.item_at(rank, row, c));
            }
        }
        let zoom = (self.span[0] / (hi[0] - lo[0]))
            .min(self.span[1] / (hi[1] - lo[1]))
            .clamp(0.01, 1.);
        self.before_fit = Some(self.overview.clone());
        self.overview = View {
            pan: [0, 1].map(|k| -(lo[k] + hi[k]) * 0.5 * zoom),
            zoom,
        };
    }
    // Only an explicit jump from the changes sheet can frame a new merge.
    // Refresh itself must leave the user's camera alone.
    pub(super) fn frame_change(&mut self, m: &Overview, i: usize) {
        self.anchor = Some(m.works[i].identity.work_id.clone());
        self.center_on_work(m, i);
        if self.filtered() {
            return;
        }
        let Some((r, c)) = self.editor.location(i) else {
            return;
        };
        let row = &self.editor.rows()[r];
        let target = row.items[c].at;
        let inputs = m.panorama.sources(i);
        if inputs.len() > 1 {
            let mut lo = target;
            let mut hi = target;
            for input in inputs {
                if let Some((r, c)) = self.editor.location(input.work) {
                    let at = self.editor.rows()[r].items[c].at;
                    for d in 0..2 {
                        lo[d] = lo[d].min(at[d]);
                        hi[d] = hi[d].max(at[d]);
                    }
                }
            }
            if let Some(view) = self.connection_view(lo, hi) {
                self.overview = view;
                return;
            }
        }
        let previous = if c == 0 {
            row.fork
        } else {
            Some(row.items[c - 1].work)
        };
        let Some(other) = previous.filter(|&j| {
            m.studio.incident[i].iter().any(|&k| {
                let l = &m.studio.links[k];
                l.other(i) == j && l.guides_layout(m)
            })
        }) else {
            return;
        };
        let Some((pr, pc)) = self.editor.location(other) else {
            return;
        };
        if let Some(view) = self.connection_view(self.editor.rows()[pr].items[pc].at, target) {
            self.overview = view;
        }
    }

    fn connection_view(&self, a: [i32; 2], b: [i32; 2]) -> Option<View> {
        let required = [0, 1].map(|d| (a[d] - b[d]).abs() as f32 + [264., 250.][d]);
        let zoom = (self.span[0] / required[0])
            .min(self.span[1] / required[1])
            .min(1.);
        // A manually distant source should never reduce a work to a dot.
        (zoom >= 0.70).then(|| View {
            pan: [0, 1].map(|d| -((a[d] + b[d]) as f32 * 0.5 + [0., 25.][d]) * zoom),
            zoom,
        })
    }
    pub(super) fn center_on_work(&mut self, m: &Overview, i: usize) {
        self.editor.ensure(m);
        let Some((r, c)) = self.editor.location(i) else {
            return;
        };
        if self.trials && !self.editor.trial(m, r) {
            self.trials = false;
        }
        let (_, rows) = self.directions(m);
        let Some(rank) = rows.iter().position(|&n| n == r) else {
            return;
        };
        let [x, y] = self.item_at(rank, &self.editor.rows()[r], c);
        self.rows = rows.len();
        self.before_fit = None;
        let (lo, hi) = self.vertical_range();
        let horizontal = if (-520. ..=536.).contains(&x) { 0. } else { -x };
        self.overview = View {
            zoom: 1.,
            pan: [horizontal, -(y + 25.).clamp(lo, hi)],
        };
    }
}

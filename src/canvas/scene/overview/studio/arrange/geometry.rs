//! Drag feedback and the committed edit share the very same world-space
//! target. Only the dragged work can yield to a nearby occupied position.
use super::*;
use crate::lineage::layout::spacing::{Footprint::*, near};

#[derive(Clone, Copy)]
pub(super) struct Drag {
    pub source: Edit,
    pub point: [f32; 2],
    pub offset: [f32; 2],
}

pub(super) fn plus(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}

// Clearance includes the title and pin below a work, and the fork button
// below a label. The original v1 pitch and its intentional holes still fit.
fn vacant(rows: &[Row], at: Point, except: Option<Edit>, label: bool) -> bool {
    let shape = if label { Label } else { Cover };
    if shape.overlaps(at, Project, [-550, -15]) {
        return false;
    }
    for (r, row) in rows.iter().enumerate() {
        if except == Some(Edit::Label(r)) {
            continue;
        }
        if shape.overlaps(at, Label, row.at)
            || row
                .items
                .iter()
                .enumerate()
                .any(|(c, p)| except != Some(Edit::Cell(r, c)) && shape.overlaps(at, Cover, p.at))
        {
            return false;
        }
    }
    true
}
pub(super) fn free_spot(rows: &[Row], at: Point, src: Edit) -> Option<Point> {
    if vacant(rows, at, Some(src), false) {
        return Some(at);
    }
    // A small overlap stops at a neighbouring edge. A crowded drop is
    // cancelled instead of teleporting the work or moving bystanders.
    let mut candidates = Vec::new();
    let mut edges = |b: Point, w: i32, h: i32| {
        if near(at, b, w, h) {
            for dx in [-w, w] {
                candidates.push([b[0] + dx, at[1]]);
            }
            for dy in [-h, h] {
                candidates.push([at[0], b[1] + dy]);
            }
        }
    };
    edges([-550, -15], 222, 272);
    for (r, row) in rows.iter().enumerate() {
        edges(row.at, 165, 171);
        for (c, p) in row.items.iter().enumerate() {
            if src != Edit::Cell(r, c) {
                edges(p.at, 228, 207);
            }
        }
    }
    let distance = |a: &Point| (at[0] - a[0]).abs() + (at[1] - a[1]).abs();
    candidates.sort_by_key(distance);
    candidates
        .into_iter()
        .take(20)
        .find(|p| distance(p) <= 130 && vacant(rows, *p, Some(src), false))
}

pub(super) fn empty_spot(rows: &[Row], r: usize) -> Option<Point> {
    let row = &rows[r];
    let at = plus(row.at, [165, -2]);
    (row.items.is_empty() && vacant(rows, at, None, false)).then_some(at)
}

pub(super) fn next_spot(rows: &[Row], r: usize, src: Edit) -> Point {
    let row = &rows[r];
    let mut at = row
        .items
        .iter()
        .enumerate()
        .filter(|(c, _)| src != Edit::Cell(r, *c))
        .max_by_key(|(_, p)| p.at[0])
        .map_or(plus(row.at, [165, -2]), |(_, p)| plus(p.at, [314, 0]));
    // March past occupied intervals in one sorted sweep.
    let mut stops = vec![(-550, -15, 222, 272)];
    for (j, other) in rows.iter().enumerate() {
        stops.push((other.at[0], other.at[1], 165, 171));
        for (c, p) in other.items.iter().enumerate() {
            if src != Edit::Cell(j, c) {
                stops.push((p.at[0], p.at[1], 228, 207));
            }
        }
    }
    stops.sort_unstable_by_key(|&(x, _, w, _)| x - w);
    for (x, y, w, h) in stops {
        if near(at, [x, y], w, h) {
            at[0] = x + w + 34;
        }
    }
    at
}

pub(super) fn new_origin(rows: &[Row], parent: Option<usize>, fork: Option<usize>) -> Point {
    let bottom = rows
        .iter()
        .flat_map(|r| std::iter::once(r.at[1]).chain(r.items.iter().map(|p| p.at[1] + 2)))
        .max()
        .unwrap_or(-475);
    let Some(parent) = parent else {
        return [-257, bottom + 226];
    };
    let row = &rows[parent];
    let origin = row
        .items
        .iter()
        .find(|p| Some(p.work) == fork)
        .map_or(row.at, |p| p.at);
    let right = row
        .items
        .iter()
        .map(|p| p.at[0])
        .max()
        .unwrap_or(row.at[0])
        .max(origin[0]);
    let clear = |at| vacant(rows, at, None, true) && vacant(rows, plus(at, [165, -2]), None, false);
    // Prefer neighbouring open space. If both sides are full, continue
    // outward from the end of the path, alternating above and below it.
    for x in [origin[0] + 244, right + 244, right + 636] {
        for dy in [226, -226, 452, -452, 678, -678] {
            let at = [x, origin[1] + dy];
            if clear(at) {
                return at;
            }
        }
    }
    [origin[0] + 244, bottom + 226]
}
pub(super) fn translate(row: &mut Row, at: Point) {
    let offset = [at[0] - row.at[0], at[1] - row.at[1]];
    row.at = at;
    for p in &mut row.items {
        p.at = plus(p.at, offset);
    }
}
pub(super) fn fits_at(rows: &[Row], r: usize, at: Point) -> bool {
    let except = Some(Edit::Label(r));
    let offset = [at[0] - rows[r].at[0], at[1] - rows[r].at[1]];
    vacant(rows, at, except, true)
        && rows[r]
            .items
            .iter()
            .all(|p| vacant(rows, plus(p.at, offset), except, false))
}
pub(super) fn swap_groups(rows: &mut [Row], r: usize, t: usize) -> bool {
    let (a, b) = (rows[r].at, rows[t].at);
    translate(&mut rows[r], b);
    translate(&mut rows[t], a);
    fits_at(rows, r, b) && fits_at(rows, t, a)
}

impl State {
    pub(super) fn pointer_world(&self, p: [f32; 2]) -> [f32; 2] {
        [0, 1].map(|k| {
            ((p[k] - self.center[k]) / self.fit - self.overview.pan[k]) / self.overview.zoom
        })
    }
    fn in_plot(&self, p: [f32; 2]) -> bool {
        self.fit > 0.
            && (0..2).all(|k| (p[k] - self.center[k]).abs() <= self.span[k] * self.fit * 0.5)
    }
    pub(super) fn drop_target(&self) -> Option<Edit> {
        let drag = self.editor.movable()?;
        if !self.in_plot(drag.point) {
            return None;
        }
        let cursor = self.pointer_world(drag.point);
        let pointer = cursor.map(|k| k.round() as i32);
        for (r, row) in self.editor.rows().iter().enumerate() {
            if drag.source != Edit::Label(r) && near(pointer, row.at, 55, 40) {
                return Some(Edit::Label(r));
            }
            if let Edit::Cell(_, _) = drag.source {
                if row.items.is_empty()
                    && near(pointer, plus(row.at, [165, -2]), 108, 69)
                    && empty_spot(self.editor.rows(), r).is_some()
                {
                    return Some(Edit::Label(r));
                }
                for (c, p) in row.items.iter().enumerate() {
                    if drag.source != Edit::Cell(r, c)
                        && near(pointer, plus(p.at, [0, 24]), 108, 98)
                    {
                        return Some(Edit::Cell(r, c));
                    }
                }
            }
        }
        Some(Edit::Place(
            [0, 1].map(|i| (cursor[i] + drag.offset[i]).round() as i32),
        ))
    }
}

impl Gallery {
    pub(in crate::canvas) fn place_selected(&self, point: [f32; 2]) -> Option<Action> {
        let s = &self.studio;
        (self.organizing() && s.editor.selected.is_some() && !self.naming() && s.in_plot(point))
            .then(|| {
                action(Edit::Place(
                    s.pointer_world(point).map(|k| k.round() as i32),
                ))
            })
    }
    pub(in crate::canvas) fn drag_edit(
        &mut self,
        down: Option<&Action>,
        start: [f32; 2],
        point: [f32; 2],
    ) -> bool {
        if !self.organizing() || self.naming() {
            return false;
        }
        let s = &mut self.studio;
        if let Some(drag) = &mut s.editor.drag {
            drag.point = point;
            return true;
        }
        let Some(Action::Gallery(Op::Arrange(source @ (Edit::Cell(_, _) | Edit::Label(_))))) = down
        else {
            return false;
        };
        let e = &s.editor;
        if !e.valid(*source) || s.fit <= 0. {
            return true;
        }
        let at = match *source {
            Edit::Cell(r, c) => e.rows()[r].items[c].at,
            Edit::Label(r) => e.rows()[r].at,
            _ => return false,
        };
        let origin = s.pointer_world(start);
        let offset = [0, 1].map(|k| at[k] as f32 - origin[k]);
        s.editor.message = e.locked(*source);
        s.editor.drag = Some(Drag {
            source: *source,
            point,
            offset,
        });
        true
    }
}

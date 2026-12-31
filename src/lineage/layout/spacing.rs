//! Automatic and manual placement use the same clearances, including the
//! controls that appear only when the user switches to editing.
use super::{COORD_LIMIT, Row, STEP};
use Footprint::*;
use std::collections::BTreeMap;

type Point = [i32; 2];

pub(crate) fn near(a: Point, b: Point, w: i32, h: i32) -> bool {
    (a[0] - b[0]).abs() < w && (a[1] - b[1]).abs() < h
}

#[derive(Copy, Clone)]
pub(crate) enum Footprint {
    Cover,
    Label,
    Project,
}

impl Footprint {
    pub(crate) fn overlaps(self, at: Point, other: Self, pos: Point) -> bool {
        let (w, h) = match (self, other) {
            (Cover, Cover) => (228, 207),
            (Label, Label) => (119, 132),
            (Cover, Label) | (Label, Cover) => (165, 171),
            (Label, Project) | (Project, Label) => (164, 226),
            _ => (222, 272),
        };
        near(at, pos, w, h)
    }
}

// All clearance radii are smaller than one bucket. A drag can afford a
// linear scan, but opening a project should not scan every card per insert.
fn bucket(at: Point) -> Point {
    at.map(|n| n.div_euclid(320))
}

pub(super) struct Space {
    cells: BTreeMap<Point, Vec<(Footprint, Point)>>,
    bottom: i32,
    overflow: i32,
}

impl Space {
    pub(super) fn new(rows: &[Row], holes: &[Point]) -> Self {
        let mut space = Self {
            cells: BTreeMap::new(),
            bottom: -249 - STEP,
            overflow: -COORD_LIMIT + 2,
        };
        for row in rows {
            space.occupy(Label, row.at);
            if row.items.is_empty() {
                // Leave the drop target of an empty manual fork usable.
                space.occupy(Cover, first(row.at));
            }
            for item in &row.items {
                space.occupy(Cover, item.at);
            }
        }
        for &at in holes {
            space.occupy(Cover, at);
        }
        space
    }

    pub(super) fn occupy(&mut self, shape: Footprint, at: Point) {
        self.bottom = self
            .bottom
            .max(at[1] + if matches!(shape, Cover) { 2 } else { 0 });
        self.cells.entry(bucket(at)).or_default().push((shape, at));
    }

    fn free(&self, shape: Footprint, at: Point) -> bool {
        if at.iter().any(|n| n.abs() > COORD_LIMIT) || shape.overlaps(at, Project, [-550, -15]) {
            return false;
        }
        let [x, y] = bucket(at);
        for a in x - 1..=x + 1 {
            for b in y - 1..=y + 1 {
                if let Some(neighbors) = self.cells.get(&[a, b])
                    && neighbors.iter().any(|&(k, p)| shape.overlaps(at, k, p))
                {
                    return false;
                }
            }
        }
        true
    }

    pub(super) fn continuation(&self, [x, y]: Point) -> Option<Point> {
        let pos = [x + 314, y];
        self.free(Cover, pos).then_some(pos)
    }

    /// A separate input starts its own direction alongside an existing one.
    pub(super) fn parallel(&self, [x, y]: Point) -> Option<Point> {
        [1, -1, 2, -2, 3, -3]
            .into_iter()
            .map(|dy| [x - 165, y + 2 + dy * STEP])
            .find(|&at| self.free(Label, at) && self.free(Cover, first(at)))
    }

    /// Make room for the incoming curves. Only the new cover may yield.
    pub(super) fn junction(&self, right: i32, middle: i32) -> Option<Point> {
        [328, 408, 514]
            .into_iter()
            .map(|dx| [right + dx, middle])
            .find(|&p| self.free(Cover, p))
    }

    pub(super) fn branch(&mut self, [x, y]: Point, upstream: bool) -> Point {
        // The canvas opens at its top left. Prefer placing alternative
        // outcomes below the source and additional inputs above it.
        let direction = if upstream { -1 } else { 1 };
        for dx in [244, 558, 872] {
            for offset in [1, -1, 2, -2, 3, -3] {
                let at = [x + dx, y + 2 + direction * offset * STEP];
                if self.free(Label, at) && self.free(Cover, first(at)) {
                    return at;
                }
            }
        }
        self.below((x + 244).min(COORD_LIMIT - 165))
    }

    pub(super) fn below(&mut self, x: i32) -> Point {
        let mut y = self.bottom + STEP;
        while y <= COORD_LIMIT {
            let at = [x, y];
            if self.free(Label, at) && self.free(Cover, first(at)) {
                return at;
            }
            y += STEP;
        }
        // An old card at the very bottom of the permitted world must not
        // prevent a subsequent save. Walk the unused space from the top.
        while self.overflow <= COORD_LIMIT {
            let at = [x, self.overflow];
            self.overflow += STEP;
            if self.free(Label, at) && self.free(Cover, first(at)) {
                return at;
            }
        }
        // More full rows than a layout file can hold. Validation will
        // reject the write without replacing the user's previous layout.
        [x, y]
    }
}

pub(super) fn first([x, y]: Point) -> Point {
    [x + 165, y - 2]
}

//! A placement belongs to one editable row. The evidence leading into it can
//! belong to many rows. Derive those connections from the current catalogue
//! on every frame, including after a swap, a refresh or an undo.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

type Point = [f32; 2];
type End = (usize, Point);
type Tile = (usize, Point, Color);
type Bounds = [f32; 4];

#[derive(Default)]
pub(super) struct Routes {
    adjacent: Vec<(End, End, Color)>,
    forks: BTreeSet<(usize, usize)>,
    handled: BTreeSet<(usize, usize)>,
}

impl Routes {
    pub(super) fn neighbours(&mut self, a: End, b: End, ink: Color) {
        self.adjacent.push((a, b, ink));
    }

    pub(super) fn fork(&mut self, source: usize, result: usize) {
        self.forks.insert((source, result));
    }

    pub(super) fn finish(self, f: &mut Frame<'_>, m: &Overview, tiny: bool) {
        for ((i, a), (j, b), ink) in self.adjacent {
            if !self.handled.contains(&(i.min(j), i.max(j))) {
                f.path_segment(m, i, j, a, b, ink, tiny);
            }
        }
    }

    pub(super) fn join(
        &mut self,
        f: &mut Frame<'_>,
        m: &Overview,
        cards: &[Tile],
        labels: impl Iterator<Item = Point>,
        tiny: bool,
        [left, top, right, bottom]: Bounds,
    ) {
        let positions: BTreeMap<_, _> = cards.iter().map(|&(i, p, ink)| (i, (p, ink))).collect();
        // A turn around a stacked pair must not carry the proof off
        // screen when both endpoints are still visible. Try the other
        // side before falling back to the source view.
        let mut occupied = vec![
            [-656., -162., -425., 148.],
            [f32::MIN, f32::MIN, left, f32::MAX],
            [right, f32::MIN, f32::MAX, f32::MAX],
            [left, f32::MIN, right, top],
            [left, bottom, right, f32::MAX],
        ];
        for &(_, [x, y], _) in cards {
            occupied.push([x - 110., y - 74., x + 110., y + 123.]);
        }
        for [x, y] in labels {
            occupied.push([x - 58., y - 36., x + 58., y + 66.]);
        }
        let adjacent: BTreeSet<_> = self
            .adjacent
            .iter()
            .map(|&((a, _), (b, _), _)| (a.min(b), a.max(b)))
            .collect();
        for &(result, target, _) in cards {
            let inputs = m.panorama.sources(result);
            if tiny && inputs.len() < 2 {
                continue;
            }
            let mut ends = Vec::new();
            for source in inputs {
                let i = source.work;
                let pair = (i.min(result), i.max(result));
                if self.forks.contains(&(i, result))
                    || (inputs.len() == 1 && adjacent.contains(&pair))
                {
                    continue;
                }
                // A blocked or off-screen merge must not fall through to a
                // straight neighbour path and put a proof behind a cover.
                self.handled.insert(pair);
                if let Some(&(at, ink)) = positions.get(&i) {
                    ends.push((source, at, ink));
                }
            }
            // Bound the number of ports on a cover. The source view keeps
            // every input, including ones outside the viewport.
            ends.sort_by(|a, b| {
                let length = |p: Point| (p[0] - target[0]).hypot(p[1] - target[1]);
                length(a.1).total_cmp(&length(b.1))
            });
            ends.truncate(4);
            ends.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
            let n = ends.len();
            for (k, (source, from, ink)) in ends.into_iter().enumerate() {
                if tiny {
                    // Retain the shape of the merge when zoomed out. At
                    // this scale the only click targets are the works.
                    f.line(from, target, 5., opacity(ink, 0.87));
                    continue;
                }
                let port = (k as f32 - (n as f32 - 1.) / 2.) * if n == 2 { 54. } else { 28. };
                if let Some(route) = Route::plan(from, target, port, &occupied) {
                    let note = route.draw(f, m, &source.links, ink);
                    occupied.push(note);
                }
            }
        }
    }
}

const STEPS: usize = 32;
struct Route {
    points: [Point; STEPS + 1],
    label: Point,
}

fn clear([x, y]: Point, rx: f32, ry: f32, occupied: &[Bounds]) -> bool {
    !occupied
        .iter()
        .any(|&[l, t, r, b]| x + rx > l && x - rx < r && y + ry > t && y - ry < b)
}

impl Route {
    fn plan([x, y]: Point, [u, v]: Point, port: f32, occupied: &[Bounds]) -> Option<Self> {
        // A short horizontal gap gives a clean fan into the left or right
        // edge. Stacked works can turn around either side of the covers.
        if (u - x).abs() >= 300. {
            let side = (u - x).signum();
            let a = x + 114. * side;
            let b = u - 114. * side;
            let across = |t: f32, smooth: f32| [a + (b - a) * t, y + (v + port - y) * smooth];
            if let Some(route) = Self::try_path(across, occupied) {
                return Some(route);
            }
        }
        // Aligned attempts can hide a longer input behind the nearer
        // cover. Look for a clear channel above the row, then below the
        // captions. Enter the result from that edge, leaving its side free.
        if (u - x).abs() >= 456. && (v - y).abs() < 185. {
            let side = (u - x).signum();
            let a = x + 52. * side;
            let b = u - (52. + port * 0.55) * side;
            for (edge, sign) in [(-78., -1.), (130., 1.)] {
                let rise = sign * (18. + (v - y).abs() * 0.75);
                let bypass = |t: f32, smooth: f32| {
                    [
                        a + (b - a) * smooth,
                        y + edge + (v - y) * smooth + rise * 4. * t * (1. - t),
                    ]
                };
                if let Some(route) = Self::try_path(bypass, occupied) {
                    return Some(route);
                }
            }
        }
        if (v - y).abs() >= 185. {
            // Leave the centre free for the incoming arrow from the
            // preceding work when both paths use the same side.
            let start = y + 26. * (v - y).signum();
            for side in [1., -1.] {
                let a = x + 114. * side;
                let b = u + 114. * side;
                let height = 70. + 0.5 * (u - x).abs();
                let around = |t: f32, smooth: f32| {
                    [
                        a + (b - a) * smooth + side * height * 4. * t * (1. - t),
                        start + (v + port - start) * smooth,
                    ]
                };
                if let Some(route) = Self::try_path(around, occupied) {
                    return Some(route);
                }
            }
        }
        None
    }

    fn try_path(curve: impl Fn(f32, f32) -> Point, occupied: &[Bounds]) -> Option<Self> {
        let points = std::array::from_fn(|i| {
            let t = i as f32 / STEPS as f32;
            curve(t, t * t * (3. - 2. * t))
        });
        // Avoid drawing through a third cover or placing a clickable proof
        // behind a title. The count on the result remains reachable.
        if points.iter().any(|&p| !clear(p, 1., 1., occupied)) {
            return None;
        }
        let label = [16, 13, 19, 10, 22]
            .map(|i| points[i])
            .into_iter()
            .find(|&p| clear(p, 36., 16., occupied))?;
        Some(Self { points, label })
    }

    fn draw(&self, f: &mut Frame<'_>, m: &Overview, links: &[usize], ink: Color) -> Bounds {
        let [x, y] = self.label;
        let first = &m.studio.links[links[0]];
        let text = if links
            .iter()
            .any(|&k| m.studio.links[k].label != first.label)
        {
            "多种关系".to_owned()
        } else if links.len() > 1 {
            format!("{} · 多份", first.label)
        } else if first.from_file != 0 || first.to_file != 0 {
            let file = if first.from_file != 0 {
                graph::edition(m, first.from, first.from_file, 0)
            } else {
                graph::edition(m, first.to, first.to_file, 0)
            };
            if file.chars().count() <= 3 {
                format!("{} · {file}", first.label)
            } else {
                format!("{} · 其他文件", first.label)
            }
        } else {
            first.label.to_owned()
        };
        let area = [x - 34., y - 15., 68., 30.];
        let hot = f.hit(area, Action::Open(m.link_proof(links)));
        let c = if hot { f.colors.ink } else { ink };
        for p in self.points.windows(2) {
            f.line(p[0], p[1], if hot { 2.4 } else { 1.65 }, c);
        }
        f.path_arrow(self.points[STEPS - 1], self.points[STEPS], c);
        let w = (f.measure_title(&text, 13.) + 16.).min(area[2]);
        f.panel(
            [x - w / 2., y - 13., w, 26.],
            13.,
            if hot { ink } else { f.colors.ground },
            CLEAR,
        );
        f.centered(
            [x, y],
            w - 6.,
            13.,
            if hot { f.colors.ground } else { c },
            &text,
        );
        [x - 34., y - 15., x + 34., y + 15.]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lineage::test_overview;
    use std::fs;

    #[test]
    fn merge_routes_expose_each_proof_once_and_never_hit_through_a_cover() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Book");
        fs::create_dir(&root).unwrap();
        for (name, text) in [
            ("a.md", "# 光"),
            ("b.md", "# 雾"),
            ("memo.md", "# 备忘"),
            (
                "cut.md",
                "# 成品\n\n依据[光](a.md)调整。\n\n采用[雾](b.md)。",
            ),
        ] {
            fs::write(root.join(name), text).unwrap();
        }
        let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
        let id = |name: &str| {
            m.works
                .iter()
                .position(|w| w.identity.path.ends_with(name))
                .unwrap()
        };
        let (a, b, c) = (id("/a.md"), id("/b.md"), id("/cut.md"));
        let fonts = FontSet::load();
        let ink = rgb(0x70c000);
        for (from, other, end, block) in [
            ([60., 90.], [360., 350.], [688., 90.], false),
            ([60., 90.], [360., 300.], [688., 90.], true),
            // The author aligned both inputs with the result. A link
            // around the nearer source should still be readable.
            ([60., 260.], [374., 260.], [688., 260.], false),
            // A source dragged above the result, near the right edge.
            ([1281., 200.], [668., 588.], [1104., 467.], false),
        ] {
            let mut canvas = Canvas::default();
            canvas.ink.begin();
            let mut f = Frame {
                ink: &mut canvas.ink,
                feedback: &mut canvas.feedback,
                hits: &mut canvas.hits,
                fonts: &fonts,
                hover: None,
                scale: 1.,
                offset: [0.; 2],
                colors: palette(true),
            };
            let mut routes = Routes::default();
            routes.neighbours((a, from), (c, end), ink);
            let mut cards = vec![(a, from, ink), (b, other, ink), (c, end, ink)];
            if block {
                cards.push((id("/memo.md"), [374., 90.], ink));
            }
            routes.join(
                &mut f,
                &m,
                &cards,
                std::iter::empty(),
                false,
                [0., 0., 1440., 884.],
            );
            routes.finish(&mut f, &m, false);
            for source in m.panorama.sources(c) {
                let request = Action::Open(m.link_proof(&source.links));
                let hits = canvas.hits.iter().filter(|h| h.action == request).count();
                assert_eq!(
                    hits,
                    usize::from(!block || source.work != a),
                    "block={block} origin={}",
                    source.work
                );
            }
            for hit in &canvas.hits {
                let [x, y, w, h] = hit.area;
                assert!(
                    x >= 0. && x + w <= 1440. && y >= 0. && y + h <= 884.,
                    "proof outside the canvas at {x},{y}"
                );
                let middle = [x + w / 2., y + h / 2.];
                assert!(canvas.hits[canvas.hit(middle).unwrap()].action == hit.action);
                assert!(
                    cards
                        .iter()
                        .all(|(_, p, _)| (p[0] - middle[0]).abs() >= 108. + w / 2.
                            || (p[1] - middle[1]).abs() >= 69. + h / 2.)
                );
            }
        }
    }
}

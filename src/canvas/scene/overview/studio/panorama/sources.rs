//! A temporary, paged projection. It never edits rows or persists its own
//! camera. Even widely separated or obscured sources get a clear route.
use super::*;

pub(super) const BATCH: usize = 3;

#[derive(Clone, Default)]
pub(in super::super) struct SourcePage {
    index: usize,
    last: usize,
    shown: Vec<usize>,
}

impl SourcePage {
    // Sort by the user's actual layout rather than catalogue priority. Keep
    // just this page's link indices, recomputed after any catalogue change.
    pub(super) fn rows(&mut self, m: &Overview, i: usize, editor: &arrange::Editor) -> Vec<usize> {
        let inputs = m.panorama.sources(i);
        let mut order = Vec::with_capacity(inputs.len());
        for (k, input) in inputs.iter().enumerate() {
            if let Some((r, c)) = editor.location(input.work) {
                let [x, y] = editor.rows()[r].items[c].at;
                order.push((y, x, k, r));
            }
        }
        order.sort_unstable();
        self.last = order.len().saturating_sub(1) / BATCH;
        self.index = self.index.min(self.last);
        self.shown.clear();
        order
            .into_iter()
            .skip(self.index * BATCH)
            .take(BATCH)
            .map(|(_, _, k, r)| {
                self.shown.push(k);
                r
            })
            .collect()
    }

    pub(super) fn multiple(&self) -> bool {
        self.last > 0
    }

    pub(super) fn can_turn(&self, d: i8) -> bool {
        if d < 0 {
            self.index > 0
        } else {
            self.index < self.last
        }
    }
}

impl State {
    pub(in super::super) fn source_page(&self) -> Option<&SourcePage> {
        self.spotlight.as_ref()?.source_page.as_ref()
    }

    pub(in super::super) fn turn_sources(&mut self, step: Option<i8>) {
        let Some(page) = self.spotlight.as_mut().and_then(|s| s.source_page.as_mut()) else {
            return;
        };
        page.index = match step {
            None => page.last,
            Some(0) => 0,
            Some(d) => page.index.saturating_add_signed(d as isize).min(page.last),
        };
        self.overview = View::default();
    }
}

// Use the preferred file among the ones that actually occur in this
// relation. The proof menu retains every file and every cited passage.
fn endpoint(m: &Overview, i: usize, links: impl Iterator<Item = usize>) -> usize {
    links
        .map(|k| m.studio.links[k].carrier(i))
        .min()
        .unwrap_or(0)
}

// Keep a single, obvious arrow uncluttered. A lone source still needs
// access to the full group when several files or decisions were used.
pub(super) fn needs_button(m: &Overview, result: usize) -> bool {
    match m.panorama.sources(result) {
        [] => false,
        [one] => one.links.len() > 1,
        _ => true,
    }
}

pub(super) fn illustrations(m: &Overview, i: usize) -> bool {
    let sources = m.panorama.sources(i);
    !sources.is_empty()
        && m.evolutions.iter().any(|b| b.work == i)
        && sources.iter().all(|s| {
            s.links.iter().all(|&k| {
                let l = &m.studio.links[k];
                l.label == "嵌入"
                    && m.media.iter().any(|img| {
                        img.kind == MediaKind::Image
                            && img.file_id == m.works[l.from].carriers[l.from_file].file_id
                    })
            })
        })
}

impl Frame<'_> {
    pub(super) fn source_button(&mut self, m: &Overview, i: usize, [x, y]: [f32; 2]) {
        let count = m.panorama.sources(i).len();
        let unit = if illustrations(m, i) {
            "张插图"
        } else {
            "个来源"
        };
        let p = self.colors;
        let area = [x, y, 88., 26.];
        let hot = self.hit(area, op(Op::Sources(i)));
        let ink = if hot { p.ground } else { p.accent };
        self.panel(
            area,
            13.,
            if hot {
                p.accent
            } else {
                opacity(p.accent, 0.13)
            },
            CLEAR,
        );
        for dy in [-4., 4.] {
            let a = [x + 11., y + 13. + dy];
            self.panel([a[0] - 1.6, a[1] - 1.6, 3.2, 3.2], 1.6, ink, CLEAR);
            self.line(a, [x + 18., y + 13.], 1.3, ink);
        }
        self.line([x + 18., y + 13.], [x + 23., y + 13.], 1.3, ink);
        self.centered(
            [x + 54., y + 13.],
            56.,
            13.,
            ink,
            &format!("{count} {unit}"),
        );
    }

    pub(super) fn sources(
        &mut self,
        m: &Overview,
        lib: &mut Library<'_>,
        s: &State,
        result: usize,
        page: &SourcePage,
    ) {
        let inputs = m.panorama.sources(result);
        let first = page.index * BATCH;
        let end = (first + BATCH).min(inputs.len());
        let shown = &page.shown;
        let p = self.colors;
        for (k, &slot) in shown.iter().enumerate() {
            let source = &inputs[slot];
            let i = source.work;
            let Some(r) = s.editor.row(i) else { continue };
            let row = &s.editor.rows()[r];
            let ink = colour(p, row_tone(row.parent, r));
            let order = k as f32 - (shown.len() - 1) as f32 * 0.5;
            let y = order * 218. - 25.;
            self.fitted([-592., y + 3.], 150., 18., 13., ink, &row.title);
            let jump = self.hit([-597., y + 11., 128., 34.], op(Op::Locate(i)));
            self.text(
                [-592., y + 33.],
                144.,
                14.,
                jump,
                if jump { ink } else { p.muted },
                "在全景定位   ›",
            );
            let carrier = endpoint(m, i, source.links.iter().copied());
            self.work_tile(m, lib, s, (i, carrier), k, [-410., y + 25.]);
            let a = [-188., y];
            let b = [78., -52. + order * 75.];
            self.source_line(m, &source.links, a, b, ink);
        }
        let (title, unit) = if illustrations(m, result) {
            ("张版本插图", "张")
        } else {
            ("个创作来源", "个")
        };
        let label = if inputs.len() > BATCH {
            format!(
                "{} {title}    ·    第 {}–{} {unit}",
                inputs.len(),
                first + 1,
                end
            )
        } else {
            format!("{} {title}", inputs.len())
        };
        self.text([84., -211.], 414., 17., true, p.accent, &label);
        let carrier = endpoint(
            m,
            result,
            inputs.iter().flat_map(|s| s.links.iter().copied()),
        );
        let j = jacket(m, result, carrier);
        let area = [84., -186., 420., 268.];
        let hot = self.hit(area, op(Op::Node(result)));
        let pic = lib.tile(&j, area);
        self.jacket_tile(&j, &pic, BATCH, area);
        let title = self.hit([84., 86., 420., 79.], op(Op::Feature(result)));
        if s.editor.pinned(result) {
            self.pin_icon([492., 116.], p.accent);
        }
        self.fitted(
            [84., 125.],
            391.,
            31.,
            21.,
            if hot || title { p.accent } else { p.ink },
            j.title,
        );
        self.text([84., 156.], 420., 16., false, p.muted, &j.subtitle());
        let (name, action) = feature::playing_carrier(m, result, carrier, lib.viewer);
        self.chip([84., 180., 124., 40.], name, true, action);
        self.chip(
            [220., 180., 124., 40.],
            "在全景定位",
            false,
            op(Op::Locate(result)),
        );
        if m.evolutions.iter().any(|b| b.work == result) {
            self.chip(
                [356., 180., 135., 40.],
                "版本脉络 V",
                false,
                editions::command(crate::canvas::EditionAction::Show(result, None)),
            );
        }
    }

    fn source_line(&mut self, m: &Overview, links: &[usize], a: [f32; 2], b: [f32; 2], ink: Color) {
        let link = &m.studio.links[links[0]];
        let verbs = links
            .iter()
            .map(|&k| m.studio.links[k].label)
            .collect::<std::collections::BTreeSet<_>>();
        let title = verbs.into_iter().collect::<Vec<_>>().join(" · ");
        let proof = m.link_proof(links);
        let caption = match &proof {
            Request::Proofs(lines) => {
                let files = links
                    .iter()
                    .map(|&k| {
                        let l = &m.studio.links[k];
                        (l.from_file, l.to_file)
                    })
                    .collect::<std::collections::BTreeSet<_>>();
                if files.len() > 1 {
                    format!("{} 组文件 · {} 处证据", files.len(), lines.len())
                } else {
                    format!("{} 处证据", lines.len())
                }
            }
            _ => {
                let rel = &m.relations[link.direct.unwrap()];
                let mut parts = Vec::new();
                for (side, i, k) in [
                    ("源", link.from, link.from_file),
                    ("稿", link.to, link.to_file),
                ] {
                    if k != 0 {
                        parts.push(format!("{side}·{}", graph::edition(m, i, k, 0)));
                    }
                }
                parts.push(format!("第 {} 行", rel.evidence[0].line));
                parts.join("   ")
            }
        };
        let [x, y] = [0, 1].map(|d| (a[d] + b[d]) * 0.5);
        let hot = self.hit([x - 81., y - 22., 162., 56.], Action::Open(proof));
        let c = if hot { self.colors.ink } else { ink };
        self.branch_curve(a, b, c, 0.96);
        self.path_arrow([b[0] - 10., b[1]], b, c);
        let w = (self.measure_title(&title, 15.) + 27.).clamp(72., 172.);
        self.panel(
            [x - w * 0.5, y - 16., w, 32.],
            16.,
            if hot { ink } else { self.colors.ground },
            CLEAR,
        );
        self.centered(
            [x, y],
            w - 14.,
            15.,
            if hot { self.colors.ground } else { ink },
            &title,
        );
        self.centered(
            [x, y + 28.],
            165.,
            13.,
            if hot { ink } else { self.colors.muted },
            &caption,
        );
    }
}

#[cfg(test)]
mod tests;

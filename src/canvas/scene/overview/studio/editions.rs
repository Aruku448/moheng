//! A reversible zoom into one work. No project coordinates or pins are
//! changed. Only stable edition IDs and opaque disclosure keys are saved.
use super::*;
use crate::{
    canvas::EditionAction as Cmd,
    lineage::evolution::{Comparison, Evolution, Group},
};
use std::collections::{BTreeMap, BTreeSet};

mod draw;
#[cfg(test)]
mod tests;

pub(super) fn command(cmd: Cmd) -> Action {
    op(Op::Editions(cmd))
}

impl Gallery {
    // Frame an identified work once, without changing any saved positions.
    // A user-entered document or a stored camera always takes precedence.
    pub(in crate::canvas) fn frame_editions(&mut self, m: &Overview) {
        let work = match m.entry {
            Some(i) => match target(m, i, 0) {
                Some(Cmd::Show(work, _)) => work,
                _ => return,
            },
            None => match m.evolutions.first() {
                Some(book) => book.work,
                None => return,
            },
        };
        let s = &mut self.studio;
        s.locate_item(m, work);
        s.feature.focus(m, work);
    }

    // Selecting the notebook on a cover moves the keyboard focus only.
    // Do not recenter or expand the stage under the pointer.
    pub(in crate::canvas) fn focus_cover(
        &mut self,
        m: &Overview,
        loc: &crate::lineage::EditionLocation,
    ) {
        let s = &mut self.studio.editions;
        if s.showing && !self.studio.away && s.work == loc.work_id && loc.find(m).is_some() {
            s.focus.clone_from(&loc.version_id);
        }
    }

    pub(in crate::canvas) fn show_versions(&mut self, m: &Overview, work: usize, i: usize) {
        let s = &mut self.studio;
        s.away = false;
        s.recent.open = false;
        s.editor.close();
        let first = s.editions.work != m.works[work].identity.work_id;
        s.editions.act(m, Cmd::Show(work, Some(i)), s.span);
        s.editions.frame_inputs |= first;
    }
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(in crate::canvas::scene::overview::studio) struct Session {
    pub(super) showing: bool,
    pub(super) work: String,
    pub(super) camera: View,
    focus: String,
    // Only the first explicit entry into a version, never a restored camera.
    #[serde(skip)]
    frame_inputs: bool,
    expanded: BTreeSet<String>,
    // Exceptions to the default: the first group opens with the edition.
    toggled: BTreeSet<String>,
    // Match every file in a comparison. Reordering or replacing only the
    // middle frame must not silently change the comparison on the next visit.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    comparing: BTreeMap<String, Vec<String>>,
    // Unwind only automatic framing. Manual drags and zooms always win.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    framing: BTreeMap<String, (View, View)>,
}

fn group_key(id: &str, g: &Group) -> String {
    blake3::hash(format!("{id}\0{}", g.name).as_bytes()).to_hex()[..24].to_owned()
}

fn compare_key(id: &str, c: &Comparison) -> String {
    blake3::hash(format!("{id}\0compare\0{}", c.source).as_bytes()).to_hex()[..24].to_owned()
}

fn version<'a>(m: &'a Overview, b: &Evolution, i: usize) -> &'a str {
    &m.works[b.work].identity.versions[i].id
}

// Enter at a specific study's edition, even when that study has its own
// card in the panorama. A work card itself resumes the last exploration.
pub(super) fn target(m: &Overview, work: usize, carrier: usize) -> Option<Cmd> {
    for b in &m.evolutions {
        if work == b.work && carrier == 0 {
            return Some(Cmd::Show(work, None));
        }
        for (i, s) in b.stages.iter().enumerate() {
            if (work == b.work && s.guide == carrier)
                || s.groups
                    .iter()
                    .flat_map(|g| &g.items)
                    .any(|t| t.work == work && t.carrier == carrier)
            {
                return Some(Cmd::Show(b.work, Some(i)));
            }
        }
    }
    None
}

impl State {
    pub(super) fn version_entry(&self, m: &Overview) -> Option<Action> {
        let visible = || {
            let id = self.visible_work.as_ref()?;
            Some((m.works.iter().position(|w| &w.identity.work_id == id)?, 0))
        };
        let focus = if !self.explore {
            self.feature.selected(m).map(|i| (i, 0))
        } else if self.in_tree {
            self.tree.selection(m)
        } else {
            visible()
        };
        focus
            .and_then(|(i, k)| target(m, i, k))
            .or_else(|| {
                (self.explore && !self.in_tree)
                    .then_some(Cmd::Show(m.evolutions.first()?.work, None))
            })
            .map(command)
    }
}

// Sibling inputs to one result share a column, with room for a separate
// connector between them. No line ever follows from their order alone.
const GAP: f32 = 414.;
const ROW: f32 = 174.;
const HEIGHT: f32 = 630.;
const COMPARE_HEIGHT: f32 = 276.;
const SIDE_X: f32 = 498.;
const SIDE_SCALE: f32 = 1.62;

// The right edge of a finished merge has room to compare all three images
// without obscuring the two incoming branches. Earlier merges unfold down
// the study column and leave later editions in place.
fn beside(b: &Evolution, i: usize, k: usize) -> bool {
    i + 1 == b.stages.len() && k == 0
}

#[derive(Clone, Copy)]
struct Node {
    x: f32,
    y: f32,
    up: bool,
}

fn layout(b: &Evolution) -> Vec<Node> {
    let mut parents = vec![BTreeSet::new(); b.stages.len()];
    for l in &b.links {
        if l.relation.is_some() {
            parents[l.to].insert(l.from);
        }
    }
    let mut out = Vec::with_capacity(b.stages.len());
    let mut x = 0.;
    while out.len() < b.stages.len() {
        let i = out.len();
        let pair = parents
            .get(i + 2)
            .is_some_and(|s| s.contains(&i) && s.contains(&(i + 1)));
        if pair {
            out.push(Node {
                x,
                y: -ROW - 25.,
                up: true,
            });
            out.push(Node {
                x,
                y: ROW - 25.,
                up: false,
            });
        } else {
            out.push(Node {
                x,
                y: -25.,
                up: false,
            });
        }
        x += GAP;
    }
    for p in &mut out {
        p.x -= (x - GAP) * 0.5;
    }
    out
}

impl Session {
    pub(super) fn book<'a>(&self, m: &'a Overview) -> Option<&'a Evolution> {
        m.evolutions
            .iter()
            .find(|b| m.works[b.work].identity.work_id == self.work)
    }
    pub(super) fn selected(&self, m: &Overview, b: &Evolution) -> usize {
        m.works[b.work]
            .identity
            .versions
            .iter()
            .position(|v| v.id == self.focus)
            .unwrap_or(b.stages.len() - 1)
    }
    fn open(&self, id: &str, g: &Group, k: usize) -> bool {
        (k == 0) ^ self.toggled.contains(&group_key(id, g))
    }
    fn row(&self, m: &Overview, id: &str, c: &Comparison) -> Option<usize> {
        let images = self.comparing.get(&compare_key(id, c))?;
        c.rows
            .iter()
            .position(|r| r.media.iter().map(|&i| &m.media[i].file_id).eq(images))
    }
    fn unframe(&mut self, key: &str) {
        if let Some((prior, automatic)) = self.framing.remove(key)
            && self.camera == automatic
            && prior.valid()
            && prior.zoom >= 0.18
        {
            self.camera = prior;
        }
    }
    pub(super) fn reconcile(&mut self, m: &Overview) -> bool {
        let Some(book) = self.book(m) else {
            return false;
        };
        let versions = &m.works[book.work].identity.versions;
        if !versions.iter().any(|v| v.id == self.focus) {
            self.focus = versions.last().unwrap().id.clone();
            self.reset();
        }
        self.expanded
            .retain(|id| versions.iter().any(|v| &v.id == id));
        if !self.camera.valid() || self.camera.zoom < 0.18 {
            self.reset();
        }
        true
    }
    pub(super) fn reset(&mut self) {
        self.camera = View::default();
    }
    fn reveal(&mut self, m: &Overview, b: &Evolution, i: usize, span: [f32; 2]) {
        // Keep the edition in view while opening outwards. Do not translate
        // the other columns, even when several editions are left expanded.
        let p = layout(b)[i];
        self.focus = version(m, b, i).to_owned();
        let cam = &mut self.camera;
        if self.expanded.contains(&self.focus) {
            let z = cam.zoom.clamp(1.25, 1.9);
            let y = (span[1] * 0.5 - 165. * z).max(0.);
            cam.zoom = z;
            cam.pan = [-p.x * z, -p.y * z + if p.up { y } else { -y }];
        } else {
            cam.pan = [-p.x * cam.zoom, -p.y * cam.zoom];
        }
    }
    fn compare(
        &mut self,
        m: &Overview,
        b: &Evolution,
        i: usize,
        k: usize,
        delta: i8,
        span: [f32; 2],
    ) {
        let c = &b.stages[i].comparisons[k];
        let id = version(m, b, i);
        let key = compare_key(id, c);
        let row = self.row(m, id, c);
        let side = beside(b, i, k);
        let open = (side || self.expanded.contains(id)) && row.is_some();
        if open && delta == 0 {
            self.comparing.remove(&key);
            self.unframe(&key);
            return;
        }
        let pos =
            (row.unwrap_or(0) as isize + delta as isize).rem_euclid(c.rows.len() as isize) as usize;
        self.focus = id.to_owned();
        if !side {
            self.expanded.insert(self.focus.clone());
        }
        let files = c.rows[pos]
            .media
            .iter()
            .map(|&mi| m.media[mi].file_id.clone())
            .collect();
        self.comparing.insert(key.clone(), files);
        if !open {
            let prior = self.camera.clone();
            let n = layout(b)[i];
            if side {
                let z = (span[0] / 1420.).min(span[1] / 650.).clamp(0.55, 2.3);
                self.camera = View {
                    zoom: z,
                    pan: [-(n.x + 118.) * z, -(n.y + 25.) * z],
                };
            } else {
                let z = (span[1] / 585.).clamp(1., 2.3);
                let extra: f32 = b.stages[i].comparisons[..k]
                    .iter()
                    .map(|prev| {
                        if self.row(m, id, prev).is_some() {
                            54. + COMPARE_HEIGHT
                        } else {
                            54.
                        }
                    })
                    .sum();
                let dy = if n.up { -133. - extra } else { 185. + extra };
                self.camera = View {
                    zoom: z,
                    pan: [-n.x * z, -(n.y + dy) * z],
                };
            }
            self.framing.insert(key, (prior, self.camera.clone()));
        }
    }
    pub(super) fn act(&mut self, m: &Overview, cmd: Cmd, span: [f32; 2]) {
        if let Cmd::Show(work, stage) = cmd {
            let Some(book) = m.evolutions.iter().find(|b| b.work == work) else {
                return;
            };
            let id = &m.works[work].identity.work_id;
            if &self.work != id {
                *self = Self {
                    work: id.clone(),
                    focus: version(m, book, book.stages.len() - 1).to_owned(),
                    ..Self::default()
                };
            }
            self.showing = true;
            if let Some(i) =
                stage.filter(|&i| i < book.stages.len() && self.focus != version(m, book, i))
            {
                self.focus = version(m, book, i).to_owned();
                self.reset();
            }
            self.reconcile(m);
            return;
        }
        let Some(b) = self.book(m) else {
            self.showing = false;
            return;
        };
        match cmd {
            Cmd::Show(..) => unreachable!(),
            Cmd::Leave => self.showing = false,
            Cmd::Reset => self.reset(),
            Cmd::Focus(i) => self.reveal(m, b, i, span),
            Cmd::Toggle(i) => {
                let id = version(m, b, i).to_owned();
                if self.expanded.remove(&id) {
                    self.unframe(&id);
                    self.focus = id;
                } else {
                    let prior = self.camera.clone();
                    self.expanded.insert(id.clone());
                    self.reveal(m, b, i, span);
                    self.framing.insert(id, (prior, self.camera.clone()));
                }
            }
            Cmd::Group(i, k) => {
                let id = version(m, b, i);
                let key = group_key(id, &b.stages[i].groups[k]);
                if !self.toggled.remove(&key) {
                    self.toggled.insert(key);
                }
                self.focus = id.to_owned();
            }
            Cmd::Compare(i, k, delta) => self.compare(m, b, i, k, delta, span),
            Cmd::All => {
                self.framing.clear();
                if self.expanded.len() == b.stages.len() {
                    self.expanded.clear();
                    self.comparing.clear();
                } else {
                    self.expanded.extend(
                        m.works[b.work]
                            .identity
                            .versions
                            .iter()
                            .map(|v| v.id.clone()),
                    );
                }
                self.reset();
                if !self.expanded.is_empty() {
                    self.camera.zoom = 0.68;
                }
            }
        }
    }
    pub(super) fn key(
        &mut self,
        m: &Overview,
        key: &Key,
        ctrl: bool,
        span: [f32; 2],
    ) -> Option<Action> {
        let b = self.book(m)?;
        let i = self.selected(m, b);
        let next = match key {
            Key::Named(NamedKey::Escape | NamedKey::Backspace) => Cmd::Leave,
            Key::Named(NamedKey::Home) => Cmd::Reset,
            Key::Named(NamedKey::Enter) => Cmd::Toggle(i),
            Key::Named(NamedKey::ArrowLeft) => Cmd::Focus(i.saturating_sub(1)),
            Key::Named(NamedKey::ArrowRight) => Cmd::Focus((i + 1).min(b.stages.len() - 1)),
            Key::Named(
                k @ (NamedKey::ArrowUp
                | NamedKey::ArrowDown
                | NamedKey::PageDown
                | NamedKey::PageUp),
            ) => {
                let d = if matches!(k, NamedKey::ArrowUp | NamedKey::PageUp) {
                    1.
                } else {
                    -1.
                };
                self.camera.pan[1] += d * if matches!(k, NamedKey::PageUp | NamedKey::PageDown) {
                    span[1] * 0.78
                } else {
                    92.
                };
                return Some(Action::Idle);
            }
            Key::Character(k) => match k.to_ascii_lowercase().as_str() {
                "q" | "t" | "r" => return None,
                "v" => Cmd::Leave,
                "m" => {
                    let set = b.stages[i].materials.as_ref()?;
                    return Some(Action::Open(Request::Materials(set.clone())));
                }
                "x" if !b.stages[i].comparisons.is_empty() => Cmd::Compare(i, 0, 0),
                s @ ("[" | "]") if !b.stages[i].comparisons.is_empty() => {
                    let k = b.stages[i]
                        .comparisons
                        .iter()
                        .position(|c| self.row(m, &self.focus, c).is_some())
                        .unwrap_or(0);
                    Cmd::Compare(i, k, if s == "]" { 1 } else { -1 })
                }
                "p" => return Some(op(Op::Panorama)),
                "/" => return Some(op(Op::Find)),
                "f" if ctrl => return Some(op(Op::Find)),
                "f" | "0" => Cmd::Reset,
                "+" | "=" => return Some(op(Op::Zoom(1))),
                "-" => return Some(op(Op::Zoom(-1))),
                "a" => return Some(op(Op::Enjoy)),
                "g" => return Some(op(Op::Node(b.work))),
                "c" => {
                    return Some(Action::Open(
                        m.works[b.work].carriers[b.stages[i].guide].open(),
                    ));
                }
                key => match key
                    .parse::<usize>()
                    .ok()
                    .filter(|x| (1..=b.stages.len()).contains(x))
                {
                    Some(k) => Cmd::Toggle(k - 1),
                    None => return Some(Action::Idle),
                },
            },
            _ => return Some(Action::Idle),
        };
        Some(command(next))
    }
}

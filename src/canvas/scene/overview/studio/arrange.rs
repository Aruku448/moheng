//! Editing is confined to the complete panorama. The tree, evidence, media
//! and filtered projections always read their original catalogue identities.
use super::*;
use crate::canvas::Edit;
use crate::lineage::layout::{Layout, Row};
use std::{collections::VecDeque, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

mod draw;
mod geometry;
use geometry::*;
type Point = [i32; 2];
type History = VecDeque<(Arc<Layout>, View)>;
#[cfg(test)]
mod tests;
type Cell = (usize, usize);

fn action(edit: Edit) -> Action {
    op(Op::Arrange(edit))
}

#[derive(Clone, Default)]
pub(super) struct Editor {
    board: Option<Arc<Layout>>,
    locations: Arc<[Option<Cell>]>,
    active: bool,
    selected: Option<Cell>,
    drag: Option<Drag>,
    input: Option<Name>,
    undo: History,
    redo: History,
    error: Option<String>,
    message: Option<&'static str>,
}

#[derive(Clone, Default)]
struct Name {
    row: Option<usize>,
    parent: Option<usize>,
    fork: Option<usize>,
    value: String,
    preedit: String,
    replace: bool,
}

impl Name {
    fn type_text(&mut self, text: &str) {
        self.preedit.clear();
        for ch in text
            .graphemes(true)
            .filter(|s| !s.chars().any(char::is_control))
        {
            if self.replace {
                self.value.clear();
                self.replace = false;
            }
            if self.value.graphemes(true).count() >= 24 || self.value.len() + ch.len() > 512 {
                break;
            }
            self.value.push_str(ch);
        }
    }
    fn key(&mut self, key: &Key, ctrl: bool) -> Action {
        if !self.preedit.is_empty() {
            return Action::Idle;
        }
        match key {
            Key::Named(NamedKey::Escape) => return action(Edit::Cancel),
            Key::Named(NamedKey::Enter) => return action(Edit::Commit),
            Key::Named(NamedKey::Space) => self.type_text(" "),
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                let end = if self.replace {
                    0
                } else {
                    self.value
                        .grapheme_indices(true)
                        .next_back()
                        .map_or(0, |(i, _)| i)
                };
                self.value.truncate(end);
                self.replace = false;
            }
            Key::Named(NamedKey::End | NamedKey::ArrowRight) => self.replace = false,
            Key::Character(k) if ctrl && k.eq_ignore_ascii_case("a") => self.replace = true,
            Key::Character(k) if ctrl && k.eq_ignore_ascii_case("v") => {
                if let Some(text) = clipboard_line() {
                    self.type_text(&text)
                }
            }
            Key::Character(k) if !ctrl => self.type_text(k),
            _ => {}
        }
        Action::Idle
    }
}

// Read only on an explicit paste. The window may be running under XWayland.
fn clipboard_line() -> Option<String> {
    use std::{
        io::Read,
        process::{Command, Stdio},
    };
    let args: &[&str] = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &["wl-paste", "--no-newline", "--type", "text"]
    } else {
        &["xclip", "-selection", "clipboard", "-o"]
    };
    let mut child = Command::new("timeout")
        .arg("0.6")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut buf = Vec::new();
    let result = child.stdout.take()?.take(2048).read_to_end(&mut buf);
    child.wait().ok()?;
    result.ok()?;
    Some(String::from_utf8_lossy(&buf).lines().next()?.to_owned())
}

impl Editor {
    pub(super) fn close(&mut self) {
        self.active = false;
        self.selected = None;
        self.drag = None;
        self.input = None;
        self.message = None;
    }
    pub(super) fn editing(&self) -> bool {
        self.active
    }
    pub(super) fn moving(&self) -> bool {
        self.drag.is_some()
    }
    pub(super) fn rows(&self) -> &[Row] {
        self.board.as_ref().map_or(&[], |b| b.rows.as_slice())
    }
    fn valid(&self, cmd: Edit) -> bool {
        match cmd {
            Edit::Cell(r, c) | Edit::Pin(r, c) => {
                self.rows().get(r).is_some_and(|row| c < row.items.len())
            }
            Edit::Label(r) | Edit::Fork(r) | Edit::Remove(r) | Edit::Empty(r) => {
                r < self.rows().len()
            }
            _ => true,
        }
    }
    fn locked(&self, cmd: Edit) -> Option<&'static str> {
        match cmd {
            Edit::Cell(r, c) if self.rows()[r].items[c].pinned => {
                Some("位置已钉住，取消钉住后才能移动")
            }
            Edit::Label(r) if self.rows()[r].items.iter().any(|p| p.pinned) => {
                Some("方向中有钉住的作品，暂时不能整体移动")
            }
            _ => None,
        }
    }
    fn movable(&self) -> Option<Drag> {
        self.drag.filter(|d| self.locked(d.source).is_none())
    }
    pub(super) fn location(&self, i: usize) -> Option<Cell> {
        self.locations.get(i).copied().flatten()
    }
    pub(super) fn row(&self, i: usize) -> Option<usize> {
        self.locations.get(i).copied().flatten().map(|(r, _)| r)
    }
    fn index(&mut self, m: &Overview) {
        let mut places = vec![None; m.works.len()];
        for (r, row) in self.rows().iter().enumerate() {
            for (col, item) in row.items.iter().enumerate() {
                places[item.work] = Some((r, col));
            }
        }
        self.locations = places.into();
    }
    fn load(&mut self, m: &Overview) {
        let active = self.active;
        *self = Self {
            active,
            ..Default::default()
        };
        let board = Layout::load(m).unwrap_or_else(|e| {
            self.error = Some(e);
            Layout::initial(m)
        });
        self.board = Some(Arc::new(board));
        self.index(m);
    }
    pub(super) fn ensure(&mut self, m: &Overview) {
        if self.board.is_none() {
            self.load(m)
        }
    }
    pub(super) fn trial(&self, m: &Overview, r: usize) -> bool {
        self.rows()[r]
            .items
            .iter()
            .any(|p| m.studio.cards[p.work].attempt)
    }

    fn save(&mut self, m: &Overview, mut board: Layout, cmd: Edit, view: View) -> bool {
        if self.error.is_some() {
            return false;
        }
        if let Err(error) = board.save(m) {
            self.error = Some(error);
            return false;
        }
        let old = self.board.replace(Arc::new(board)).unwrap();
        let target = match cmd {
            Edit::Undo => {
                self.undo.pop_back();
                &mut self.redo
            }
            Edit::Redo => {
                self.redo.pop_back();
                &mut self.undo
            }
            _ => {
                self.redo.clear();
                &mut self.undo
            }
        };
        let limit = (240_000 / (old.rows.len() + m.panorama.count).max(1)).clamp(1, 24);
        target.push_back((old, view));
        while target.len() > limit {
            target.pop_front();
        }
        self.index(m);
        self.selected = None;
        self.input = None;
        self.message = Some("布局已保存");
        true
    }
}

impl Gallery {
    pub(in crate::canvas) fn mount_layout(&mut self, m: &Overview) {
        self.studio.editor.load(m);
    }
    pub(in crate::canvas) fn remember_layout(&mut self, m: &Overview) {
        let e = &mut self.studio.editor;
        if e.error.is_none()
            && let Some(b) = e.board.as_mut()
            && b.dirty()
            && let Err(err) = Arc::make_mut(b).save(m)
        {
            e.error = Some(err);
        }
    }
    pub(in crate::canvas) fn organizing(&self) -> bool {
        let s = &self.studio;
        s.editor.active && s.explore && !s.in_tree && !s.away && !s.recent.open
    }
    pub(in crate::canvas) fn naming(&self) -> bool {
        self.organizing() && self.studio.editor.input.is_some()
    }
    pub(in crate::canvas) fn type_name(&mut self, t: &str) {
        if let Some(n) = self.studio.editor.input.as_mut() {
            n.type_text(t);
            self.studio.editor.message = None;
        }
    }
    pub(in crate::canvas) fn preedit(&mut self, t: &str) {
        if let Some(n) = self.studio.editor.input.as_mut() {
            n.preedit = t.to_owned();
        }
    }
    pub(in crate::canvas) fn dragging_edit(&self) -> bool {
        self.studio.editor.moving()
    }
    pub(in crate::canvas) fn cancel_drag(&mut self) {
        self.studio.editor.drag = None;
    }
    pub(super) fn edit_key(&mut self, key: &Key, ctrl: bool) -> Option<Action> {
        let e = &mut self.studio.editor;
        if let Some(input) = e.input.as_mut() {
            return Some(input.key(key, ctrl));
        }
        if e.moving() {
            return Some(if matches!(key, Key::Named(NamedKey::Escape)) {
                action(Edit::Cancel)
            } else {
                Action::Idle
            });
        }
        match key {
            Key::Named(NamedKey::Escape) => Some(action(Edit::Cancel)),
            Key::Character(c) if ctrl => Some(match c.to_ascii_lowercase().as_str() {
                "z" => action(Edit::Undo),
                "y" => action(Edit::Redo),
                _ => Action::Idle,
            }),
            Key::Character(c) => match c.to_ascii_lowercase().as_str() {
                "o" => Some(action(Edit::Toggle)),
                "n" => Some(action(Edit::New)),
                "b" => Some(
                    e.selected
                        .map_or(Action::Idle, |(r, _)| action(Edit::Fork(r))),
                ),
                "f" => Some(op(Op::FitSpace)),
                "r" | "q" | "t" | "+" | "-" | "=" | "0" => None,
                _ => Some(Action::Idle),
            },
            Key::Named(
                NamedKey::Home
                | NamedKey::End
                | NamedKey::PageUp
                | NamedKey::PageDown
                | NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::ArrowUp
                | NamedKey::ArrowDown,
            ) => None,
            _ => Some(Action::Idle),
        }
    }
}

impl State {
    pub(super) fn edit(&mut self, m: &Overview, cmd: Edit) {
        self.editor.ensure(m);
        if cmd == Edit::Toggle {
            if self.editor.active {
                self.editor.close();
            } else {
                self.unfocus();
                if self.trials {
                    self.trials = false;
                    self.overview = View::default();
                    self.before_fit = None;
                }
                self.editor.active = true;
            }
            return;
        }
        if !self.editor.active || !self.editor.valid(cmd) {
            return;
        }
        if cmd == Edit::Cancel {
            let e = &mut self.editor;
            e.message = None;
            if e.drag.take().is_none() && e.input.take().is_none() && e.selected.take().is_none() {
                e.close();
            }
            return;
        }
        if (self.editor.moving() && cmd != Edit::Drop)
            || (self.editor.input.is_some() && cmd != Edit::Commit)
        {
            return;
        }
        let target = self.drop_target();
        let e = &mut self.editor;
        let drag = e.drag.take();
        e.message = None;
        if e.error.is_some() {
            return;
        }
        let selected = e.selected.map(|(r, c)| Edit::Cell(r, c));
        let pair = match cmd {
            Edit::Cell(r, c) if selected.is_none() || selected == Some(cmd) => {
                e.selected = if selected.is_none() {
                    Some((r, c))
                } else {
                    None
                };
                if e.selected.is_some() && e.rows()[r].items[c].pinned {
                    e.message = Some("已钉住   ·   按 B 从这件作品分叉");
                }
                return;
            }
            Edit::Label(r) if selected.is_none() => {
                e.input = Some(Name {
                    row: Some(r),
                    value: e.rows()[r].title.clone(),
                    replace: true,
                    ..Default::default()
                });
                return;
            }
            Edit::Empty(r) => {
                let Some(src) = selected else {
                    e.message = Some("拖作品到这里，或先选一件作品再点这里");
                    return;
                };
                (src, Edit::Label(r))
            }
            Edit::New | Edit::Fork(_) => {
                let parent = if let Edit::Fork(r) = cmd {
                    Some(r)
                } else {
                    None
                };
                let fork = e
                    .selected
                    .filter(|&(r, _)| Some(r) == parent)
                    .map(|(r, c)| e.rows()[r].items[c].work);
                if fork.is_none()
                    && let Some(reason) = selected.and_then(|cmd| e.locked(cmd))
                {
                    e.message = Some(reason);
                    return;
                }
                e.input = Some(Name {
                    parent,
                    fork,
                    ..Default::default()
                });
                return;
            }
            Edit::Drop => {
                let Some(d) = drag else { return };
                if let Some(reason) = e.locked(d.source) {
                    e.message = Some(reason);
                    return;
                }
                let Some(dest) = target else { return };
                (d.source, dest)
            }
            Edit::Cell(..) | Edit::Label(_) | Edit::Place(_) => {
                let Some(src) = selected else { return };
                (src, cmd)
            }
            _ => (cmd, cmd),
        };
        let (src, dst) = pair;
        if let Some(reason) = e.locked(src).or_else(|| {
            if matches!(dst, Edit::Cell(..)) || matches!(src, Edit::Label(_)) {
                e.locked(dst)
            } else {
                None
            }
        }) {
            e.message = Some(reason);
            return;
        }
        let mut next = (**e.board.as_ref().unwrap()).clone();
        let rows = &mut next.rows;
        let mut reveal = None;
        let mut restore = None;
        match pair {
            (Edit::Cell(r, c), Edit::Cell(t, u)) => {
                // Exchange works; each world-space position stays where it was.
                let item = rows[r].items[c].work;
                rows[r].items[c].work = rows[t].items[u].work;
                rows[t].items[u].work = item;
            }
            (Edit::Cell(r, c), Edit::Label(t)) => {
                let at = next_spot(rows, t, src);
                let mut p = rows[r].items.remove(c);
                p.at = at;
                rows[t].items.push(p);
                reveal = Some(at);
            }
            (Edit::Cell(r, c), Edit::Place(at)) => {
                let Some(pos) = free_spot(rows, at, src) else {
                    e.message = Some("这里放不下，请换一处空白");
                    return;
                };
                rows[r].items[c].at = pos;
                reveal = Some(pos);
            }
            (Edit::Label(r), Edit::Label(t)) => {
                if !swap_groups(rows, r, t) {
                    e.message = Some("方向换位会遮住其他作品，请选择空白处");
                    return;
                }
            }
            (Edit::Label(r), Edit::Place(at)) => {
                if !fits_at(rows, r, at) {
                    e.message = Some("这里已有作品或方向，请拖到更开阔的位置");
                    return;
                }
                translate(&mut rows[r], at);
            }
            (Edit::Pin(r, c), _) => rows[r].items[c].pinned ^= true,
            (Edit::Remove(r), _) if rows[r].items.is_empty() => {
                let old = rows.remove(r);
                for row in rows.iter_mut() {
                    if row.parent == Some(r) {
                        row.parent = old.parent;
                        row.fork = old.fork;
                    }
                    if let Some(i) = &mut row.parent
                        && *i > r
                    {
                        *i -= 1;
                    }
                }
            }
            (Edit::Commit, _) => {
                let Some(input) = e.input.as_ref() else {
                    return;
                };
                let title = input.value.trim();
                if title.is_empty() {
                    e.message = Some("请填写方向名");
                    return;
                }
                if let Some(r) = input.row {
                    rows[r].title = title.into();
                } else {
                    let at = new_origin(rows, input.parent, input.fork);
                    let mut row = Row::empty(title.into(), at);
                    row.parent = input.parent;
                    row.fork = input.fork;
                    if let Some((r, c)) = e.selected
                        && row.fork.is_none()
                    {
                        let mut item = rows[r].items.remove(c);
                        item.at = plus(at, [165, -2]);
                        row.items.push(item);
                    }
                    reveal = Some(plus(at, [165, -2]));
                    rows.push(row);
                }
            }
            (Edit::Undo | Edit::Redo, _) => {
                let stack = if cmd == Edit::Undo { &e.undo } else { &e.redo };
                let Some((previous, view)) = stack.back() else {
                    return;
                };
                *rows = previous.rows.clone();
                restore = Some(view.clone());
            }
            _ => return,
        }
        if *rows == e.rows() {
            e.input = None;
            return;
        }
        if e.save(m, next, cmd, self.overview.clone()) {
            self.rows = e.rows().len();
            self.before_fit = None;
            if let Some(view) = restore {
                self.overview = view;
            }
            if let Some(at) = reveal {
                self.show_point(at);
            }
            self.constrain();
        }
    }
}

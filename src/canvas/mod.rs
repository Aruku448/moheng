//! Native project overview and one-hop lineage viewer. History shares one window transport.
mod motion;
mod navigation;
mod workspace;
pub(super) use workspace::Destination;
use workspace::{View, Workspace};
mod paint;
mod playback;
mod scene;
mod session;
mod viewer;
use super::*;
use lineage::{Focus, Neighborhood, Request};
use scene::{Gallery, Screen};
pub(super) use session::ReaderDock;
use session::Transport;
pub(super) use viewer::Playback;

#[derive(Clone)]
pub struct Saved {
    workspace: Workspace,
    // Weak only. Back can redisplay the very same recording but cannot
    // resurrect stopped playback, replace a new selection or start a worker.
    screening: Option<std::sync::Weak<std::sync::Mutex<viewer::Display>>>,
    choice: Option<String>,
    filter: Option<String>,
    camera: Camera,
    gallery: Option<Gallery>,
    review: Option<scene::ReviewState>,
    image: bool,
}

#[derive(Clone, Copy, Default)]
struct Camera {
    pan: [f32; 2],
    zoom: f32,
    // First visible version, file, fragment, input and output respectively.
    first: [usize; 5],
    tab: usize,
}

#[derive(Clone, PartialEq, Eq)]
enum Action {
    HeaderTab(View),
    Switch(View),
    Inspector,
    Search,
    Up,
    ReadMarkdown(Arc<lineage::MarkdownFile>),
    Open(Request),
    Inspect { cover: usize, request: Request },
    Review(scene::ReviewCommand),
    Page(usize, usize),
    Zoom(i8),
    Back,
    Find,
    Idle,
    Overview,
    ReaderTree,
    Gallery(GalleryAction),
    Screen(Screen),
    Transport(Transport),
    Details,
    Section(usize),
    NextCue(String),
    NextFile,
    Trace(Request),
}

struct Hit {
    area: [f32; 4],
    action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    Toggle,
    Cell(usize, usize),
    Pin(usize, usize),
    Label(usize),
    Empty(usize),
    Fork(usize),
    Place([i32; 2]),
    Remove(usize),
    New,
    Commit,
    Cancel,
    Undo,
    Redo,
    Drop,
}

#[derive(Clone, PartialEq, Eq)]
enum EditionAction {
    Show(usize, Option<usize>),
    Leave,
    Toggle(usize),
    Group(usize, usize),
    Compare(usize, usize, i8),
    Focus(usize),
    All,
    Reset,
}

#[derive(Clone, PartialEq, Eq)]
enum TreeControl {
    Cover,
    Toolbar,
    Caption,
}

#[derive(Clone, PartialEq, Eq)]
enum GalleryAction {
    Editions(EditionAction),
    Arrange(Edit),
    FitSpace,
    Locate(usize),
    Board,
    TreeFold(String),
    TreeToggle(String, TreeControl),
    TreeExpand(String),
    TreePick(String),
    TreeFit,
    Explore,
    Feature(usize),
    Previous,
    ShelfFilter(usize),
    ShelfMove(i8),
    Connections(i8),
    More,
    Node(usize),
    Trails,
    Panorama,
    SpotlightLinks(usize),
    Sources(usize),
    Unfocus,
    Changes,
    AllChanges,
    BrowseChanges(i8),
    ChangedWork(usize),
    ChangeAt(usize),
    Trials,
    Zoom(i8),
    Step(i8),
    Preview(usize),
    Behind,
    Enjoy,
    Choose(usize),
    Play(usize),
    Toggle,
    Expand,
    Mute,
    Skip(i8),
    Seek,
    Tab(usize),
    Spotlight(usize),
    Find,
    Filter(String),
    Scope(usize),
    NextProject,
    ScrollTop,
}

#[derive(Default)]
pub struct Canvas {
    workspace: Workspace,
    inspecting: Option<Arc<Request>>,
    last_saved: Option<blake3::Hash>,
    camera: Camera,
    gallery: Option<Gallery>,
    review: Option<scene::ReviewState>,
    design: scene::Design,
    sidebar: scene::Sidebar,
    feedback: motion::Feedback,
    shelf: scene::Shelf,
    viewer: viewer::Viewer,
    screening: bool,
    clip: Option<usize>,
    choice: Option<String>,
    details: bool,
    ink: paint::Ink,
    hits: Vec<Hit>,
    drag: Option<([f32; 2], [f32; 2])>,
    pressed: Option<(usize, Action)>,
    hover: Option<usize>,
    pointer: Option<[f32; 2]>,
    center: [f32; 2],
    plot: [f32; 2],
    dock_top: f32,
    body: [f32; 4],
    order: Vec<usize>,
    filter: Option<String>,
    matches: Vec<usize>,
}

impl Canvas {
    // History and refresh can change candidate ordering. Remember the
    // selected recording by identity, never by the old list position.
    fn choice_index(&self, map: &Neighborhood) -> usize {
        self.choice
            .as_ref()
            .and_then(|id| {
                map.cue()?
                    .targets
                    .files
                    .iter()
                    .position(|m| &m.file_id == id)
            })
            .unwrap_or_default()
    }

    fn trace_key(&self, key: &Key) -> Option<Action> {
        let Key::Character(k) = key else { return None };
        let canvas = match k.to_ascii_lowercase().as_str() {
            "c" => true,
            "e" => false,
            _ => return None,
        };
        self.timeline_action(canvas)
    }

    fn timeline_action(&self, canvas: bool) -> Option<Action> {
        self.hits.iter().find_map(|hit| {
            let Action::Trace(request) = &hit.action else {
                return None;
            };
            (matches!(request, Request::Canvas(_)) == canvas).then(|| hit.action.clone())
        })
    }
    pub fn gallery_search(&self) -> bool {
        self.filter.is_some() || self.gallery.as_ref().is_some_and(Gallery::searching)
    }
    pub fn saved(&self) -> Saved {
        Saved {
            workspace: self.workspace.clone(),
            screening: if self.screening && !self.showing_image() {
                self.viewer.playback.token()
            } else {
                None
            },
            choice: self.choice.clone(),
            filter: self.filter.clone(),
            camera: self.camera,
            gallery: self.gallery.clone(),
            review: self.review.clone(),
            image: self.showing_image(),
        }
    }

    pub fn restore(
        page: &Arc<lineage::Page>,
        saved: Option<Saved>,
        playback: &Playback,
        proxy: &EventLoopProxy<UserEvent>,
    ) -> Option<Self> {
        let fresh = saved.is_none();
        let screening = saved
            .as_ref()
            .and_then(|s| s.screening.as_ref())
            .is_some_and(|token| {
                token.strong_count() > 0 && playback.token().is_some_and(|p| p.ptr_eq(token))
            });
        let image = saved.as_ref().is_some_and(|s| s.image);
        let mut saved = saved;
        let mut workspace = saved
            .as_mut()
            .map(|s| std::mem::take(&mut s.workspace))
            .unwrap_or_default();
        let prior = saved.as_ref().and_then(|s| s.review.clone());
        let mut canvas = Self::from_page(page, saved)?;
        if page.decisions.is_some() {
            workspace.art_root |= fresh;
            workspace.inspected = Some(page.clone());
        } else if workspace.inspected.is_some()
            || prior.as_ref().is_some_and(|r| r.source().is_some())
        {
            canvas.review = prior;
        }
        canvas.workspace = workspace;
        canvas.viewer.playback = playback.clone();
        canvas.viewer.page = Some(page.clone());
        if fresh {
            canvas.viewer.restore_paused(proxy);
            // Keep the edition selector in sync even before Y opens the
            // paused frame. Other fragments retain their own choice.
            if let Some(map) = page.canvas.as_ref()
                && let Some(cue) = map.cue()
                && playback
                    .cue_in(&map.timeline)
                    .is_some_and(|active| active.focus == cue.focus)
            {
                canvas.choice = playback.media().map(|m| m.file_id);
            }
        }
        if screening && let Some(map) = page.canvas.as_deref() {
            canvas.resume_screen(map);
        }
        if image
            && let Some(media) = page.canvas.as_ref().and_then(|m| m.art.media.as_ref())
            && media.kind == lineage::MediaKind::Image
        {
            canvas.viewer.start(media, proxy, false);
            canvas.screening = true;
        }
        Some(canvas)
    }

    fn from_page(page: &lineage::Page, saved: Option<Saved>) -> Option<Self> {
        if let Some(review) = &page.decisions {
            let mut state = saved.and_then(|s| s.review).unwrap_or_default();
            state.reconcile(review);
            return Some(Self {
                review: Some(state),
                ..Self::default()
            });
        }
        if let Some(map) = page.overview.as_ref() {
            let mut last_saved = None;
            let gallery = if let Some(mut g) = saved.and_then(|state| state.gallery) {
                // History and R may refer to different catalog orderings.
                g.mount_layout(map);
                g
            } else {
                let saved = Gallery::reopen(map);
                let first_visit = saved.is_none();
                let mut g = saved.unwrap_or_else(Gallery::panorama);
                g.mount_layout(map);
                if first_visit {
                    g.frame_editions(map);
                }
                last_saved = g.bookmark(map).map(|b| blake3::hash(&b));
                if let Request::Explore(_, id) = &page.request {
                    g.explore_work(map, id);
                } else if let Request::Editions(_, target) = &page.request
                    && let Some((work, i)) = target.find(map)
                {
                    g.show_versions(map, work, i);
                } else if matches!(page.request, Request::ReaderTree(_)) {
                    g.return_to_tree(map);
                }
                g
            };
            return Some(Self {
                last_saved,
                gallery: Some(gallery),
                ..Self::default()
            });
        }
        let map = page.canvas.as_ref()?;
        let camera = saved.as_ref().map(|s| s.camera);
        // Surface fragments carrying a direct relationship before other cues.
        let linked: std::collections::HashSet<_> = map
            .inputs
            .iter()
            .chain(&map.outputs)
            .flat_map(|b| &b.local_fragments)
            .collect();
        let mut order: Vec<_> = (0..map.fragments.len()).collect();
        order.sort_by_key(|&i| {
            let f = &map.fragments[i];
            (
                f.kind != "excerpt",
                !linked.contains(&f.id),
                match f.kind.as_str() {
                    "timed" => 0,
                    "line" => 1,
                    _ => 2,
                },
            )
        });
        let version = map
            .identity
            .versions
            .iter()
            .position(|v| v.id == map.identity.version_id)
            .unwrap_or(0);
        let selected = order
            .iter()
            .position(|&i| Some(&map.fragments[i].id) == map.selected.as_ref())
            .unwrap_or(0);
        let file = map
            .identity
            .versions
            .get(version)
            .and_then(|v| v.files.iter().position(|id| id == &map.identity.path))
            .unwrap_or(0);
        let mut canvas = Self {
            choice: saved.as_ref().and_then(|s| s.choice.clone()),
            camera: camera.unwrap_or(Camera {
                pan: [0.; 2],
                zoom: 1.,
                first: [version, file, selected, 0, 0],
                tab: if !map.fragments.is_empty() {
                    2
                } else if map.identity.versions.len() > 1 {
                    0
                } else {
                    1
                },
            }),
            order,
            ..Self::default()
        };
        if let Some(q) = saved.and_then(|s| s.filter) {
            let start = canvas.camera.first[2];
            canvas.filter(map, Some(q));
            canvas.camera.first[2] = start;
        }
        Some(canvas)
    }
    fn filter(&mut self, map: &Neighborhood, value: Option<String>) {
        self.camera.tab = 2;
        self.matches.clear();
        self.camera.first[2] = 0;
        self.filter = value;
        let Some(query) = &self.filter else { return };
        let q = query.trim().to_lowercase();
        let number = q.strip_prefix('l').and_then(|s| s.parse::<usize>().ok());
        self.matches.extend(self.order.iter().copied().filter(|&i| {
            let f = &map.fragments[i];
            if let Some(n) = number {
                return f.line == n;
            }
            q.is_empty()
                || f.title.to_lowercase().contains(&q)
                || f.preview.to_lowercase().contains(&q)
        }));
    }
    fn hit(&self, [x, y]: [f32; 2]) -> Option<usize> {
        self.hits.iter().rposition(|hit| {
            let [a, b, w, h] = hit.area;
            x >= a && x < a + w && y >= b && y < b + h
        })
    }
    fn press_button(&mut self, hit: Option<usize>) {
        self.hover = hit;
        self.pressed = hit.map(|i| {
            let action = &self.hits[i].action;
            self.feedback.down(i, action);
            (i, action.clone())
        });
    }
    fn cursor_icon(&self) -> CursorIcon {
        if self.drag.is_some() {
            CursorIcon::Grabbing
        } else if self
            .hover
            .and_then(|i| self.hits.get(i))
            .is_some_and(|h| h.action != Action::Idle)
        {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        }
    }
    // A cover beneath the pointer has priority over the persistent selection.
    // Only an explicit toolbar action may act as a fallback on empty space.
    fn decision_key(&self, point: [f32; 2]) -> Option<Action> {
        if let Some(focus) = self.hit(point)
            && let Some(request) =
                self.hits
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(i, h)| match &h.action {
                        Action::Inspect { cover, request } if focus == *cover || focus == i => {
                            Some(request)
                        }
                        _ => None,
                    })
        {
            return Some(Action::Open(request.clone()));
        }
        self.hits
            .iter()
            .rev()
            .find(|h| matches!(h.action, Action::Open(Request::Decisions(_))))
            .map(|h| h.action.clone())
    }
    fn zoom(&mut self, step: f32, anchor: [f32; 2]) {
        let new_zoom = (self.camera.zoom * 1.14f32.powf(step)).clamp(0.55, 2.6);
        let ratio = new_zoom / self.camera.zoom;
        for (i, a) in anchor.into_iter().enumerate() {
            self.camera.pan[i] += (a - self.center[i] - self.camera.pan[i]) * (1. - ratio);
        }
        self.camera.zoom = new_zoom;
    }
    fn move_view(&mut self, point: [f32; 2]) {
        if let Some((start, pan)) = self.drag {
            let point = self.body_point(point);
            self.camera.pan = [pan[0] + point[0] - start[0], pan[1] + point[1] - start[1]];
        }
        self.hover = self.hit(point);
    }
}

impl App {
    pub(super) fn show_proof_in_place(&mut self, page: &Arc<lineage::Page>) -> bool {
        if page.evidence.is_none() {
            return false;
        }
        let Some(c) = &mut self.canvas else {
            return false;
        };
        c.cancel_pending_review();
        c.review.get_or_insert_default().show_source(page.clone());
        c.clear_hits();
        self.status_flash = None;
        self.refresh_title();
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
        true
    }

    // G from a reader, local canvas or screening can refer back to a
    // project already visited. Carry the exploration, not the old page,
    // preview, hit indices or gallery filters, into the new projection.
    pub(super) fn recall_tree(&self, page: &lineage::Page) -> Option<Saved> {
        let Request::Explore(_, id) = &page.request else {
            return None;
        };
        let map = page.overview.as_deref()?;
        let mut state = self
            .history_back
            .iter()
            .rev()
            .find_map(|v| {
                let old = v.page.as_ref()?.overview.as_ref()?;
                (old.position.as_ref()?.key == map.position.as_ref()?.key)
                    .then_some(v.camera.as_ref()?)
            })?
            .clone();
        state.gallery.as_mut()?.resume_tree(map, id);
        state.workspace = Workspace::default();
        state.review = None;
        Some(state)
    }

    // Called only for a new, explicit reader click, never history restore.
    pub(super) fn play_reader_cue(&mut self) {
        if self
            .lineage_page
            .as_ref()
            .and_then(|p| p.canvas.as_deref())
            .and_then(Neighborhood::cue)
            .is_some_and(lineage::Cue::unambiguous)
        {
            self.canvas_action(Action::Screen(Screen::Open));
        }
    }
    pub(super) fn open_overview(&mut self) {
        let subject = match self.lineage_page.as_deref() {
            Some(page) => match &page.request {
                Request::Work(name) | Request::Clues(name) => name.clone(),
                Request::Materials(set) => set.versions[2].guide.clone(),
                Request::Decisions(_) => page.decisions.as_ref().unwrap().subject.clone(),
                Request::Canvas(_) => page.canvas.as_ref().unwrap().identity.path.clone(),
                Request::Slice(f) if f.subject.contains('/') => f.subject.clone(),
                Request::Proof(_) | Request::Proofs(_) | Request::Slice(_) => {
                    let Some(project) = self
                        .history_back
                        .iter()
                        .rev()
                        .find_map(|v| v.page.as_ref()?.overview.as_ref())
                    else {
                        return;
                    };
                    project.project.clone()
                }
                _ => return,
            },
            None => {
                let Some(path) = self
                    .file_path
                    .as_ref()
                    .and_then(|p| std::path::absolute(p).ok())
                else {
                    return;
                };
                path.display().to_string()
            }
        };
        // P from a nested fragment or another local hop returns to the last
        // view of this project. Preserve the skipped pages for Alt+Right.
        if self.lineage_page.is_some()
            && let Some(index) = self.history_back.iter().rposition(|v| {
                v.page
                    .as_ref()
                    .and_then(|p| p.overview.as_ref())
                    .is_some_and(|m| subject.split('/').next() == Some(m.project.as_str()))
            })
        {
            self.back_to_project(index);
        } else {
            self.request_lineage(Request::Overview(subject));
        }
    }
    pub(super) fn open_canvas(&mut self) {
        let focus = match self.lineage_page.as_ref().map(|p| &p.request) {
            Some(Request::Work(s) | Request::Clues(s)) => Focus::new(s.clone()),
            Some(Request::Slice(f)) => f.clone(),
            Some(_) => return,
            None => {
                let Some(path) = self
                    .file_path
                    .as_ref()
                    .and_then(|p| std::path::absolute(p).ok())
                else {
                    return;
                };
                let mut focus = Focus::new(path.display().to_string());
                if !self.selected_spans.is_empty() {
                    focus.selection = Some((
                        blake3::hash(self.source.as_bytes()).to_hex().to_string(),
                        self.selected_spans.clone(),
                    ));
                } else if let Some(id) = &self.evidence_id {
                    focus.subject = format!("@{id}");
                }
                focus
            }
        };
        self.request_lineage(Request::Canvas(focus));
    }
    fn canvas_action(&mut self, action: Action) {
        if let Action::Transport(cmd) = action {
            self.transport(cmd);
            return;
        }
        let Some(c) = self.canvas.as_mut() else {
            return;
        };
        c.hover = None;
        if !matches!(action, Action::Details | Action::Up) {
            c.details = false;
        }
        match action {
            Action::Switch(view) | Action::HeaderTab(view) => self.switch_view(view),
            Action::Inspector => self.toggle_inspector(),
            Action::Up => self.up(),
            Action::Search => self.search_workspace(),
            Action::Review(scene::ReviewCommand::ReadSource) => {
                if let Some(page) = c
                    .review
                    .as_ref()
                    .and_then(scene::ReviewState::source)
                    .cloned()
                {
                    self.history_back.push(self.current_visit());
                    self.history_forward.clear();
                    self.show_visit(
                        Visit {
                            page: Some(page),
                            ..Visit::default()
                        },
                        None,
                    );
                }
            }
            Action::Review(cmd) => {
                if let Some(state) = &mut c.review {
                    let review = c
                        .workspace
                        .inspected
                        .as_ref()
                        .and_then(|p| p.decisions.as_deref());
                    state.act(review, cmd, &self.proxy);
                    if review.is_none() && state.source().is_none() {
                        c.review = None;
                    }
                    c.clear_hits();
                    if matches!(
                        cmd,
                        scene::ReviewCommand::Image(_) | scene::ReviewCommand::Step(_)
                    ) {
                        c.workspace.anchor = None;
                    }
                    self.refresh_title();
                }
            }
            Action::Details => {
                c.details = !c.details;
            }
            Action::Screen(cmd) => {
                if let Some(m) = self.lineage_page.as_ref().and_then(|p| p.canvas.as_deref()) {
                    c.screen_action(cmd, m, &self.proxy, self.cursor_pos.0);
                }
            }
            Action::Section(tab) => {
                c.camera.tab = tab;
                c.filter = None;
                if let Some(gpu) = &self.gpu {
                    gpu.window.set_ime_allowed(false);
                }
            }
            Action::Idle | Action::Transport(_) => {}
            Action::Overview => self.open_overview(),
            Action::ReaderTree => self.reader_tree(),
            Action::Gallery(op) => {
                if let Some(g) = c.gallery.as_mut()
                    && let Some(map) = self
                        .lineage_page
                        .as_ref()
                        .and_then(|p| p.overview.as_deref())
                {
                    c.hover = None;
                    if matches!(op, GalleryAction::Arrange(_)) {
                        // A keyboard edit can remove the row under a held mouse.
                        c.pressed = None;
                        c.drag = None;
                        c.hits.clear();
                    }
                    // Only an explicit change of selection retargets the
                    // notebook. Panning, folding the selected branch, paging
                    // or switching the presentation must not replace it.
                    let choosing = matches!(
                        op,
                        GalleryAction::Editions(_)
                            | GalleryAction::TreeFold(_)
                            | GalleryAction::TreeToggle(..)
                            | GalleryAction::TreeExpand(_)
                            | GalleryAction::TreePick(_)
                            | GalleryAction::Choose(_)
                            | GalleryAction::Play(_)
                            | GalleryAction::Preview(_)
                            | GalleryAction::Feature(_)
                            | GalleryAction::Previous
                            | GalleryAction::Node(_)
                            | GalleryAction::ChangedWork(_)
                            | GalleryAction::Locate(_)
                    );
                    let back_to_art = c.workspace.search_from_art
                        && g.searching()
                        && matches!(op, GalleryAction::Find);
                    let prior = choosing.then(|| g.subject(map).local);
                    g.action(op, map, &mut c.viewer, &self.proxy, self.cursor_pos.0);
                    if let Some(gpu) = &self.gpu {
                        gpu.window.set_ime_allowed(g.searching());
                    }
                    if !g.searching() {
                        c.workspace.search_from_art = false;
                    }
                    if back_to_art {
                        return self.switch_view(View::Art);
                    }
                    let target = prior.and_then(|previous| {
                        let now = g.subject(map);
                        (previous != now.local).then_some(now)
                    });
                    if let Some(target) = target {
                        let inspect = c.review.as_ref().is_some_and(scene::ReviewState::visible);
                        c.cancel_pending_review();
                        c.workspace.inspected = None;
                        c.workspace.anchor = None;
                        c.review = None;
                        c.clear_hits();
                        self.cancel_lookup();
                        if inspect && let Some(request) = target.inspect {
                            self.inspect_work(request);
                        }
                    }
                    self.refresh_title();
                }
            }
            Action::NextCue(id) => c.viewer.playback.select_evidence(id),
            Action::NextFile => {
                if let Some(map) = self.lineage_page.as_ref().and_then(|p| p.canvas.as_deref())
                    && let Some(cue) = map.cue()
                    && cue.targets.files.len() > 1
                {
                    let next = (c.choice_index(map) + 1) % cue.targets.files.len();
                    c.choice = Some(cue.targets.files[next].file_id.clone());
                }
            }
            Action::Trace(r) => {
                if let Some(map) = self.lineage_page.as_ref().and_then(|p| p.canvas.as_deref())
                    && matches!(&r,Request::Canvas(f) if map.selected==f.fragment && f.subject==map.identity.path)
                {
                    c.screen_action(Screen::Close, map, &self.proxy, self.cursor_pos.0);
                } else {
                    self.request_lineage(r);
                }
            }
            Action::ReadMarkdown(file) => {
                self.cancel_lookup();
                self.request_load(Destination::Open, "正在打开文稿…", move || {
                    file.read()
                        .map(|(path, source)| Loaded::Markdown(path, source))
                        .map_err(|e| e.to_string())
                });
            }
            Action::Open(r @ Request::Decisions(_)) | Action::Inspect { request: r, .. } => {
                self.inspect_work(r);
            }
            Action::Open(r) => {
                // In-content links to this same subject use the same
                // navigation path as the fixed tabs. Following another
                // work, fragment or document still creates a history visit.
                let next = match &r {
                    Request::Canvas(_)
                        if c.view() != View::Local && c.subject().local.as_ref() == Some(&r) =>
                    {
                        Some(View::Local)
                    }
                    Request::Editions(..) if c.subject().versions.as_ref() == Some(&r) => {
                        Some(View::Versions)
                    }
                    Request::Explore(..) if c.subject().tree.as_ref() == Some(&r) => {
                        Some(View::Tree)
                    }
                    _ => None,
                };
                if let Some(view) = next {
                    self.switch_view(view);
                } else {
                    self.request_lineage(r);
                }
            }
            Action::Back => self.go_back(),
            Action::Find => {
                if let Some(map) = self.lineage_page.as_ref().and_then(|p| p.canvas.as_ref()) {
                    c.filter(map, c.filter.is_none().then(String::new));
                    if let Some(gpu) = &self.gpu {
                        gpu.window.set_ime_allowed(c.filter.is_some());
                    }
                }
            }
            Action::Page(row, start) => c.camera.first[row] = start,
            Action::Zoom(0) => {
                c.camera.pan = [0.; 2];
                c.camera.zoom = 1.;
            }
            Action::Zoom(step) => c.zoom(step as f32, c.center),
        }
    }
    fn draw_canvas(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(gpu), Some(c), Some(page)) =
            (&mut self.gpu, &mut self.canvas, self.lineage_page.as_ref())
        else {
            return;
        };
        let sf = gpu.window.scale_factor() as f32;
        let (w, h) = (gpu.config.width as f32, gpu.config.height as f32);
        if w == 0. || h == 0. {
            return;
        }
        let dark = self.palette.paper_bg.r < 100;
        let back = !self.history_back.is_empty();
        let message = self.status_flash.as_deref();
        let dock = c.dock_height([w, h, sf]);
        c.dock_top = h - dock;
        let screen = [w, h - dock, sf];
        let viewport = c.layout_workspace(screen, Instant::now());
        if let Some(review) = &page.decisions {
            c.draw_review(
                review,
                &self.fonts,
                viewport,
                dark,
                back,
                message,
                &self.proxy,
            );
        } else if let Some(map) = &page.overview {
            c.draw_gallery(map, &self.fonts, viewport, dark, back, message, &self.proxy);
        } else if let Some(map) = &page.canvas {
            if c.screening {
                c.draw_screen(map, &self.fonts, viewport, dark, &self.proxy);
            } else {
                c.draw(map, &self.fonts, viewport, dark, back, message, &self.proxy);
            }
        } else {
            return;
        }
        c.draw_chrome(&self.fonts, screen, dark, back, self.loading_lineage);
        if dock > 0. {
            c.draw_dock(&self.fonts, [w, h, dock], dark);
        }
        let old_hover = c.hover;
        if c.drag.is_none() {
            c.hover = c.pointer.and_then(|point| c.hit(point));
            if old_hover != c.hover {
                gpu.window.set_cursor(c.cursor_icon());
            }
        }
        c.draw_press();
        if c.feedback.finish()
            || old_hover != c.hover
            || c.design.animating()
            || c.sidebar.moving()
            || c.gallery.as_ref().is_some_and(Gallery::tree_moving)
        {
            gpu.window.request_redraw();
        }
        c.ink.upload(
            &mut self.batch,
            &gpu.device,
            &gpu.queue,
            gpu.config.format,
            self.palette,
        );
        match gpu.present(self.batch.as_mut().unwrap(), 0., None, None) {
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                let size = gpu.window.inner_size();
                gpu.resize(size.width, size.height);
                gpu.window.request_redraw();
            }
            Err(wgpu::SurfaceError::OutOfMemory) => event_loop.exit(),
            Ok(()) => self.record_project_visit(),
            _ => {}
        }
    }
    pub(super) fn canvas_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        event: &WindowEvent,
    ) -> bool {
        let Some(c) = self.canvas.as_mut() else {
            return false;
        };
        let point = [self.cursor_pos.0, self.cursor_pos.1];
        let body_point = c.body_point(point);
        let mut action = None;
        match event {
            WindowEvent::RedrawRequested => {
                self.draw_canvas(event_loop);
                return true;
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x as f32, position.y as f32);
                c.pointer = Some([self.cursor_pos.0, self.cursor_pos.1]);
                let prev = c.hover;
                let moving_point = c.body_point([self.cursor_pos.0, self.cursor_pos.1]);
                if let Some(g) = c.gallery.as_mut()
                    && let Some((start, origin)) = c.drag
                {
                    let delta = [moving_point[0] - start[0], moving_point[1] - start[1]];
                    let beyond = delta[0].hypot(delta[1]) > Gallery::DRAG_THRESHOLD;
                    let moving = (beyond || g.dragging_edit())
                        && g.drag_edit(c.pressed.as_ref().map(|(_, a)| a), start, moving_point);
                    if beyond {
                        c.pressed = None;
                    }
                    if !moving {
                        g.drag_to(origin, delta);
                    }
                    c.hover = None;
                } else {
                    c.move_view([self.cursor_pos.0, self.cursor_pos.1]);
                }
                if c.drag.is_none() && prev == c.hover {
                    return true;
                }
            }
            WindowEvent::CursorLeft { .. } | WindowEvent::Focused(false) => {
                c.pointer = None;
                if let Some(g) = &mut c.gallery {
                    g.cancel_drag();
                }
                c.drag = None;
                c.pressed = None;
                c.hover = None;
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let hit = c.hit(point);
                c.pointer = Some(point);
                if *state == ElementState::Pressed {
                    c.press_button(hit);
                    if !c.details
                        && (hit.is_none() || c.gallery.is_some())
                        && !hit.is_some_and(|i| {
                            matches!(c.hits[i].action, Action::Gallery(GalleryAction::Seek))
                        })
                        && c.in_body(point)
                        && (c.plot[0]..c.plot[1]).contains(&body_point[1])
                    {
                        c.drag = Some((
                            body_point,
                            c.gallery
                                .as_mut()
                                .map_or(c.camera.pan, |g| g.origin(body_point)),
                        ));
                    }
                } else {
                    if hit.is_none()
                        && c.pressed.is_none()
                        && let Some((start, _)) = c.drag
                        && (start[0] - body_point[0]).hypot(start[1] - body_point[1])
                            <= Gallery::DRAG_THRESHOLD
                        && let Some(g) = &c.gallery
                    {
                        action = g.place_selected(body_point);
                    }
                    if c.gallery.is_some()
                        && c.drag.is_some_and(|(p, _)| {
                            (p[0] - body_point[0]).hypot(p[1] - body_point[1])
                                > Gallery::DRAG_THRESHOLD
                        })
                    {
                        c.pressed = None;
                    }
                    c.drag = None;
                    if c.gallery.as_ref().is_some_and(Gallery::dragging_edit) {
                        action = Some(Action::Gallery(GalleryAction::Arrange(Edit::Drop)));
                    }
                    // The active cue can change between press and release.
                    if let Some((i, down)) = c.pressed.take()
                        && hit.is_some_and(|j| down.same_button(i, j, &c.hits[j]))
                    {
                        action = Some(down);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let step = match delta {
                    MouseScrollDelta::LineDelta(_, v) => *v,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 95.,
                };
                if point[1] >= c.dock_top {
                    return true;
                }
                if point[1] < c.body[1] {
                    return true;
                }
                if point[0] >= c.body[2]
                    && let Some(r) = c.review.as_mut()
                {
                    if c.details || c.gallery.as_ref().is_some_and(Gallery::busy) {
                        return true;
                    }
                    r.wheel(step);
                    c.hover = None;
                } else if let Some(g) = c.gallery.as_mut() {
                    let dx = match delta {
                        MouseScrollDelta::LineDelta(x, _) => *x,
                        MouseScrollDelta::PixelDelta(p) => p.x as f32 / 95.,
                    };
                    let lateral = if self.modifiers.state().shift_key() {
                        step
                    } else {
                        dx
                    };
                    if lateral.abs() <= f32::EPSILON || !g.scroll_plane(lateral) {
                        g.wheel(body_point, step);
                    }
                    c.hover = None;
                } else if !c.details && (c.plot[0]..c.plot[1]).contains(&body_point[1]) {
                    c.zoom(step.clamp(-3., 3.), body_point);
                }
            }
            WindowEvent::Ime(winit::event::Ime::Preedit(text, _))
                if c.gallery.as_ref().is_some_and(Gallery::naming) =>
            {
                if let Some(g) = &mut c.gallery {
                    g.preedit(text);
                }
            }
            WindowEvent::Ime(winit::event::Ime::Commit(text)) if c.gallery.is_some() => {
                if let Some(g) = c.gallery.as_mut() {
                    g.commit(text);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let mods = self.modifiers.state();
                if !mods.alt_key()
                    && mods.control_key()
                    && !c.details
                    && !c.gallery.as_ref().is_some_and(Gallery::busy)
                    && matches!(&event.logical_key, Key::Character(s) if s.eq_ignore_ascii_case("f"))
                {
                    if !event.repeat && !c.gallery_search() {
                        action = Some(Action::Search);
                    }
                } else if !mods.alt_key()
                    && !mods.control_key()
                    && let Some(cmd) = c.workspace_key(&event.logical_key, point)
                {
                    if !event.repeat {
                        action = Some(cmd);
                    }
                } else if let Some(review) = self
                    .lineage_page
                    .as_ref()
                    .and_then(|p| p.decisions.as_ref())
                    && let Some(state) = &c.review
                {
                    if mods.alt_key() || mods.control_key() {
                        return false;
                    }
                    if let Some(a) = state.key(review, &event.logical_key) {
                        if !event.repeat || matches!(a, Action::Review(_)) {
                            action = Some(a);
                        }
                    } else {
                        return false;
                    }
                } else if !mods.alt_key()
                    && !mods.control_key()
                    && (c.screening || !c.gallery_search())
                    && !c.gallery.as_ref().is_some_and(Gallery::organizing)
                    && let Some(trace) = c.trace_key(&event.logical_key)
                {
                    if !event.repeat {
                        action = Some(trace);
                    }
                } else if c.screening {
                    if self.modifiers.state().alt_key() {
                        return false;
                    }
                    if !event.repeat
                        || matches!(
                            event.logical_key,
                            Key::Named(NamedKey::ArrowRight | NamedKey::ArrowLeft)
                        )
                    {
                        action = Screen::key(&event.logical_key).map(Action::Screen);
                        if let Key::Character(k) = &event.logical_key
                            && !mods.control_key()
                            && k.eq_ignore_ascii_case("q")
                        {
                            event_loop.exit();
                        }
                    }
                } else if c.details {
                    if self.modifiers.state().alt_key() {
                        return false;
                    }
                    if matches!(
                        event.logical_key,
                        Key::Named(NamedKey::Escape | NamedKey::Backspace)
                    ) {
                        action = Some(Action::Details);
                    }
                } else if let Some(g) = &mut c.gallery
                    && let Some(map) = self.lineage_page.as_ref().and_then(|p| p.overview.as_ref())
                {
                    let mods = self.modifiers.state();
                    if mods.alt_key() {
                        return false;
                    }
                    if event.repeat
                        && g.organizing()
                        && !g.naming()
                        && matches!(event.logical_key, Key::Character(_))
                    {
                        return true;
                    }
                    if event.repeat
                        && matches!(
                            event.logical_key,
                            Key::Named(NamedKey::Space | NamedKey::Enter | NamedKey::Escape)
                        )
                        && !g.searching()
                    {
                        return true;
                    }
                    match g.key(map, &event.logical_key, mods.control_key()) {
                        Some(a) => action = Some(a),
                        None => return false,
                    }
                } else if let Some(mut query) = c.filter.clone()
                    && let Some(map) = self.lineage_page.as_ref().and_then(|p| p.canvas.as_ref())
                    && !self.modifiers.state().alt_key()
                {
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) => action = Some(Action::Find),
                        Key::Named(NamedKey::Enter) => {
                            if let Some(&i) = c.matches.first() {
                                action = Some(Action::Open(Request::Canvas(map.fragment_focus(i))));
                            }
                        }
                        Key::Named(NamedKey::Backspace) => {
                            query.pop();
                            c.filter(map, Some(query));
                        }
                        Key::Character(s) if query.len() < 240 => {
                            query.push_str(s);
                            c.filter(map, Some(query));
                        }
                        _ => {}
                    }
                } else {
                    match &event.logical_key {
                        Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight)
                            if self.modifiers.state().alt_key() =>
                        {
                            return false;
                        }
                        Key::Named(NamedKey::Backspace) => action = Some(Action::Back),
                        Key::Named(NamedKey::Enter) if !event.repeat => {
                            if let Some(m) =
                                self.lineage_page.as_ref().and_then(|p| p.canvas.as_deref())
                            {
                                action = Some(scene::local_primary(m).1);
                            }
                        }
                        Key::Named(NamedKey::Escape) if !self.history_back.is_empty() => {
                            action = Some(Action::Back)
                        }
                        Key::Named(NamedKey::Escape) => return false,
                        Key::Character(k) => match k.to_ascii_lowercase().as_str() {
                            "p" => action = Some(Action::Overview),
                            "g" => {
                                if let Some(m) =
                                    self.lineage_page.as_ref().and_then(|p| p.canvas.as_deref())
                                {
                                    action = Some(scene::explore(m));
                                }
                            }
                            "i" => action = Some(Action::Details),
                            "v" => {
                                action = self
                                    .lineage_page
                                    .as_ref()
                                    .and_then(|p| p.canvas.as_deref())
                                    .and_then(scene::version_view)
                                    .or(Some(Action::NextFile))
                            }
                            "1" | "2" | "3" => {
                                action = Some(Action::Section(match k.as_str() {
                                    "1" => 2,
                                    "2" => 0,
                                    _ => 1,
                                }))
                            }

                            "l" => {
                                if let Some(map) =
                                    self.lineage_page.as_ref().and_then(|p| p.canvas.as_ref())
                                {
                                    action =
                                        Some(Action::Open(Request::Work(map.identity.path.clone())))
                                }
                            }
                            "/" => action = Some(Action::Find),
                            "f" if self.modifiers.state().control_key() => {
                                action = Some(Action::Find)
                            }
                            "r" => self.reload_file(),
                            "t" => self.cycle_theme(),
                            "q" => event_loop.exit(),
                            "+" | "=" => action = Some(Action::Zoom(1)),
                            "-" => action = Some(Action::Zoom(-1)),
                            "0" => action = Some(Action::Zoom(0)),
                            _ => {}
                        },
                        _ => {}
                    }
                }
            }
            _ => return false,
        }
        if let Some(action) = action {
            self.canvas_action(action);
        }
        if let (Some(gpu), Some(c)) = (&self.gpu, &self.canvas) {
            gpu.window.set_cursor(c.cursor_icon());
            gpu.window.request_redraw();
        }
        true
    }
}

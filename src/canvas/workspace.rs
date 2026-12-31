//! Sibling views share a subject and the window player. Keep at most one
//! detached project and one local camera, not a history of tab changes.
//! Opening a different document still uses normal reader history.
use super::*;
use lineage::{
    Page,
    decisions::{Review, Selection},
};
use scene::ReviewCommand;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Art,
    Tree,
    Versions,
    Local,
    Project,
    Wall,
    Files,
}

impl View {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Art => "作品",
            Self::Tree => "创作树",
            Self::Versions => "版本脉络",
            Self::Local => "局部画布",
            Self::Project => "项目全景",
            Self::Wall => "作品墙",
            Self::Files => "项目资料",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Destination {
    Open,
    Inspect,
    Search,
    Switch(View),
}

#[derive(Clone)]
struct Local {
    page: Arc<Page>,
    camera: Camera,
    choice: Option<String>,
    filter: Option<String>,
}

#[derive(Default, Clone)]
pub(super) struct Workspace {
    pub(super) inspected: Option<Arc<Page>>,
    // Keep the concrete file and occurrence, including any selected fragment.
    // A guide discovered for this file must not become the selection.
    pub(super) anchor: Option<Subject>,
    pub(super) project: Option<(Arc<Page>, Gallery)>,
    local: Option<Local>,
    // A picture has no gallery of its own. Searching borrows the project
    // browser, then gives the picture back when the search is dismissed.
    pub(super) search_from_art: bool,
    pub(super) art_root: bool,
}

// A target is always derived from a stable identity, never a shelf index,
// screen coordinate or the text of the header.
#[derive(Default, Clone)]
pub(super) struct Subject {
    pub project: String,
    pub name: String,
    pub subtitle: String,
    pub shot: String,
    pub recording: bool,
    pub local: Option<Request>,
    pub inspect: Option<Request>,
    pub tree: Option<Request>,
    pub versions: Option<Request>,
}
impl Subject {
    pub(super) fn edition(&mut self, loc: &lineage::EditionLocation) {
        let variant = self.name.strip_prefix(&loc.title).unwrap_or_default();
        self.subtitle = format!("{}   /   {}{}", self.project, loc.label, variant);
        self.name = loc.title.clone();
        self.versions = Some(Request::Editions(self.project.clone(), loc.clone()));
    }
    fn picture(r: &Review, state: &scene::ReviewState) -> Self {
        let project = r.subject.split('/').next().unwrap_or_default().to_owned();
        let mut result = Self {
            name: r.title.clone(),
            subtitle: project.clone(),
            project: project.clone(),
            ..Self::default()
        };
        if let Some(loc) = &r.edition {
            result.edition(loc);
        }
        if let Some(photo) = r.images.get(state.index(r)) {
            result.shot = photo.label.clone();
            result.local = Some(photo.media.canvas());
            result.inspect = Some(photo.media.decisions());
            result.tree = Some(Request::Explore(project, photo.media.file_id.clone()));
        } else {
            result.local = Some(Request::Canvas(Focus {
                expected_file: Some(r.file_id.clone()),
                ..Focus::new(r.subject.clone())
            }));
            result.inspect = Some(Request::Decisions(Selection::file(&r.subject, &r.file_id)));
            result.tree = Some(Request::ReaderTree(r.subject.clone()));
        }
        result
    }
    fn neighborhood(m: &Neighborhood) -> Self {
        let identity = &m.identity;
        let project = identity
            .path
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let inspect = (identity.status == "文件").then(|| {
            m.art
                .media
                .as_ref()
                .filter(|media| media.path == identity.path)
                .map(|media| media.decisions())
                .unwrap_or_else(|| {
                    Request::Decisions(Selection::file(&identity.path, &identity.file_id))
                })
        });
        let mut result = Self {
            name: identity.work_title.clone(),
            subtitle: project.clone(),
            project: project.clone(),
            local: Some(Request::Canvas(m.focus.clone())),
            recording: m
                .art
                .media
                .as_ref()
                .is_some_and(|x| x.kind != lineage::MediaKind::Image),
            inspect,
            tree: Some(Request::Explore(project, identity.work_id.clone())),
            ..Self::default()
        };
        if let Some(loc) = &m.edition {
            result.edition(loc);
        }
        result
    }

    fn request(&self, view: View) -> Option<Request> {
        match view {
            View::Local => self.local.clone(),
            View::Tree => self.tree.clone(),
            View::Versions => self.versions.clone(),
            View::Art if self.recording => self.tree.clone(),
            View::Art => self.inspect.clone().or_else(|| self.tree.clone()),
            View::Project | View::Wall | View::Files => {
                Some(Request::Overview(self.project.clone()))
            }
        }
    }
}

impl Canvas {
    // R re-resolves the active sheet. A cached guide, proof or inference
    // belongs to the previous snapshot, even when its title is unchanged.
    pub(crate) fn for_refresh(&self) -> (Saved, Option<Request>) {
        let mut saved = self.saved();
        saved.workspace = Workspace {
            art_root: self.workspace.art_root,
            ..Workspace::default()
        };
        let mut inspect = None;
        if self
            .viewer
            .page
            .as_ref()
            .is_some_and(|p| p.decisions.is_some())
        {
            if let Some(state) = &mut saved.review {
                state.forget_source();
            }
        } else if let Some(state) = saved.review.take()
            && state.visible()
            && self.workspace.inspected.is_some()
        {
            inspect = self.subject().inspect;
        }
        (saved, inspect)
    }

    pub(super) fn cancel_pending_review(&mut self) {
        if self.inspecting.take().is_some() && self.workspace.inspected.is_none() {
            self.review = None;
            self.clear_hits();
        }
    }

    fn current_target(&self) -> Subject {
        if let Some(page) = &self.viewer.page {
            if let Some(m) = &page.canvas {
                return Subject::neighborhood(m);
            }
            if let (Some(m), Some(g)) = (&page.overview, &self.gallery) {
                return g.subject(m);
            }
            if let (Some(r), Some(state)) = (&page.decisions, &self.review) {
                return Subject::picture(r, state);
            }
        }
        Subject::default()
    }

    pub(super) fn subject(&self) -> Subject {
        let mut current = self
            .workspace
            .anchor
            .clone()
            .unwrap_or_else(|| self.current_target());
        if self.screening
            && self.clip.is_some()
            && let Some(map) = self.viewer.page.as_ref().and_then(|p| p.canvas.as_ref())
            && let Action::Open(tree) = self.screen_tree(map)
        {
            current.tree = Some(tree);
        }
        if let Some(r) = self
            .workspace
            .inspected
            .as_ref()
            .and_then(|p| p.decisions.as_ref())
            && let Some(state) = &self.review
            && !current.recording
            && !r.images.is_empty()
        {
            let mut picture = Subject::picture(r, state);
            // The representative picture of a guide is not a new
            // selection. Keep the original branch and concrete fragment.
            // Explicit steps along the filmstrip clear the anchor.
            picture.tree = current.tree.or(picture.tree);
            picture.local = current.local.or(picture.local);
            return picture;
        }
        current
    }

    pub(super) fn can_reveal(&self, origin: &Arc<Page>) -> bool {
        let w = &self.workspace;
        if w.local
            .as_ref()
            .is_some_and(|l| Arc::ptr_eq(&l.page, origin))
        {
            return self.cached(&origin.request).is_some()
                && self.subject().local == Some(origin.request.clone());
        }
        w.project
            .as_ref()
            .is_some_and(|(p, _)| Arc::ptr_eq(p, origin))
    }
    pub(super) fn view(&self) -> View {
        if let Some(g) = &self.gallery {
            return g.view();
        }
        if self
            .viewer
            .page
            .as_ref()
            .is_some_and(|p| p.decisions.is_some())
        {
            View::Art
        } else {
            View::Local
        }
    }
    // A tab switch never pushes a document visit. An artwork opened
    // directly is the root; when arriving from a gallery, that gallery
    // remains the parent even if the inspector has never been opened.
    pub(super) fn parent_view(&self) -> Option<View> {
        let w = &self.workspace;
        if w.art_root && w.inspected.is_some() {
            return (self.view() != View::Art).then_some(View::Art);
        }
        if self.gallery.is_some() {
            return None;
        }
        if let Some((_, g)) = &w.project {
            let parent = g.view();
            if parent != self.view() && self.subject().request(parent).is_some() {
                return Some(parent);
            }
            return Some(View::Tree);
        }
        (self.view() == View::Art && w.local.is_some()).then_some(View::Local)
    }

    pub(crate) fn workspace_title(&self) -> Option<String> {
        let subject = self.subject();
        let mut name = format!("墨衡 · {}", self.view().name());
        if let Some(state) = &self.review
            && state.visible()
        {
            name.push_str(" · 创作取舍");
        }
        let title = self
            .workspace
            .inspected
            .as_ref()
            .and_then(|p| p.decisions.as_ref())
            .filter(|r| !r.images.is_empty() && !subject.recording)
            .map_or(subject.name.as_str(), |r| r.title.as_str());
        if !title.is_empty() {
            name.push_str(&format!(" · {title}"));
        }
        if !subject.shot.is_empty() {
            name.push_str(&format!(" · {}", subject.shot));
        }
        if let Some(proof) = self
            .review
            .as_ref()
            .and_then(scene::ReviewState::source)
            .and_then(|p| p.evidence.as_ref())
        {
            name.push_str(&format!(" · {}:{}", proof.file, proof.line));
            if let Some(part) = &proof.contribution {
                name.push_str(&format!(" · {part}"));
            }
        }
        Some(name)
    }

    pub(super) fn workspace_key(&self, key: &Key, point: [f32; 2]) -> Option<Action> {
        if self.gallery_search() || self.details || self.gallery.as_ref().is_some_and(Gallery::busy)
        {
            return None;
        }
        let open = self
            .review
            .as_ref()
            .is_some_and(scene::ReviewState::visible);
        if open && point[0] >= self.body[2] && point[1] > self.body[1] && point[1] < self.dock_top {
            match key {
                Key::Named(NamedKey::PageUp) => {
                    return Some(Action::Review(ReviewCommand::Page(-1)));
                }
                Key::Named(NamedKey::PageDown) => {
                    return Some(Action::Review(ReviewCommand::Page(1)));
                }
                Key::Character(s)
                    if self.workspace.inspected.is_some()
                        && matches!(s.as_str(), "1" | "2" | "3") =>
                {
                    return Some(Action::Review(ReviewCommand::Tab(
                        (s.as_bytes()[0] - b'1') as usize,
                    )));
                }
                _ => (),
            }
        }
        match key {
            Key::Named(NamedKey::Escape | NamedKey::Backspace) => Some(Action::Up),
            Key::Character(k) => match k.to_ascii_lowercase().as_str() {
                "h" if open => Some(Action::Inspector),
                "h" => match self.decision_key(point) {
                    Some(Action::Open(r)) if self.subject().inspect.as_ref() != Some(&r) => {
                        Some(Action::Open(r))
                    }
                    _ => Some(Action::Inspector),
                },
                "g" => Some(Action::Switch(View::Tree)),
                "c" => Some(Action::Switch(View::Local)),
                "v" if !self.screening
                    && self
                        .viewer
                        .page
                        .as_ref()
                        .and_then(|p| p.canvas.as_ref())
                        .is_some_and(|m| m.cue().is_some()) =>
                {
                    Some(Action::NextFile)
                }
                "v" if self.subject().versions.is_some() => Some(Action::Switch(View::Versions)),
                "v" if self.gallery.is_some() => Some(Action::Idle),
                "p" => Some(Action::Switch(View::Project)),
                "a" => Some(Action::Switch(View::Wall)),
                "b" => Some(Action::Switch(View::Files)),
                "/" => Some(Action::Search),
                _ => None,
            },
            _ => None,
        }
    }

    fn cached(&self, request: &Request) -> Option<Arc<Page>> {
        match request {
            Request::Decisions(_) => self.workspace.inspected.clone(),
            Request::Canvas(f) => {
                let local = self.workspace.local.as_ref()?;
                let m = local.page.canvas.as_ref()?;
                (m.focus == *f
                    || (m.identity.path == f.subject
                        && f.expected_file
                            .as_ref()
                            .is_none_or(|s| *s == m.identity.file_id)
                        && m.selected == f.fragment
                        && f.selection.is_none()))
                .then(|| local.page.clone())
            }
            _ => {
                let page = if self.gallery.is_some() {
                    self.viewer.page.as_ref()?
                } else {
                    &self.workspace.project.as_ref()?.0
                };
                let m = page.overview.as_ref()?;
                let available = match request {
                    Request::Explore(project, id) => {
                        *project == m.project && m.work_index(id).is_some()
                    }
                    Request::Editions(project, loc) => {
                        *project == m.project && loc.find(m).is_some()
                    }
                    Request::Overview(project) => *project == m.project,
                    _ => false,
                };
                available.then(|| page.clone())
            }
        }
    }

    fn swap_surface(&mut self, page: &Arc<Page>, view: View, proxy: &EventLoopProxy<UserEvent>) {
        let subject = self.subject();
        self.workspace.search_from_art = false;
        self.workspace.anchor = Some(subject.clone());
        let old = self.viewer.page.as_ref().unwrap().clone();
        let same = Arc::ptr_eq(&old, page);
        if !same {
            if let Some(g) = self.gallery.take() {
                self.workspace.project = Some((old, g));
            } else if old.canvas.is_some() {
                self.workspace.local = Some(Local {
                    page: old,
                    camera: self.camera,
                    choice: self.choice.take(),
                    filter: self.filter.take(),
                });
            }
            self.viewer.page = Some(page.clone());
            if let Some(map) = &page.canvas {
                let mut fresh = Self::from_page(page, None).unwrap();
                if let Some(last) = self.workspace.local.take()
                    && Arc::ptr_eq(&last.page, page)
                {
                    fresh.camera = last.camera;
                    fresh.choice = last.choice;
                    if last.filter.is_some() {
                        let first = fresh.camera.first;
                        fresh.filter(map, last.filter);
                        fresh.camera.first = first;
                    }
                }
                self.order = fresh.order;
                self.matches = fresh.matches;
                self.choice = fresh.choice;
                self.filter = fresh.filter;
                self.camera = fresh.camera;
            } else if page.overview.is_some() {
                if let Some((saved, gallery)) = self.workspace.project.take()
                    && Arc::ptr_eq(&saved, page)
                {
                    self.gallery = Some(gallery);
                } else {
                    let fresh = Self::from_page(page, None).unwrap();
                    self.gallery = fresh.gallery;
                    self.last_saved = fresh.last_saved;
                }
            }
        }
        self.screening = false;
        self.clip = None;
        self.details = false;
        self.clear_hits();
        if let Some(state) = &mut self.review {
            state.unzoom();
        }
        if let (Some(m), Some(g)) = (&page.overview, &mut self.gallery) {
            g.switch(m, view, &subject, &mut self.viewer, proxy);
        }
    }
}

impl App {
    pub(super) fn cancel_lookup(&mut self) {
        if self.loading_lineage.is_some() {
            self.navigation += 1;
            self.loading_lineage = None;
            self.status_flash = None;
            self.refresh_title();
        }
    }

    // The inspector and the main view load independently. A slot belongs
    // to this canvas only, and expires on close, refresh or retargeting.
    // A rapid H → G → V can finish in either order.
    pub(crate) fn inspect_work(&mut self, target: Request) {
        let Some(c) = &mut self.canvas else {
            return;
        };
        if c.inspecting.as_deref() == Some(&target) {
            return;
        }
        let ticket = Arc::new(target);
        c.inspecting = Some(ticket.clone());
        if c.workspace.inspected.is_none() {
            c.review = Some(scene::ReviewState::default());
            c.clear_hits();
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = Page::load((*ticket).clone())
                .map(Arc::new)
                .map_err(|e| e.to_string());
            let _ = proxy.send_event(UserEvent::ReviewReady(ticket, result));
        });
        self.refresh_title();
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    pub(crate) fn review_ready(&mut self, ticket: Arc<Request>, result: Result<Arc<Page>, String>) {
        let Some(c) = &mut self.canvas else {
            return;
        };
        if !c
            .inspecting
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(pending, &ticket))
        {
            return;
        }
        match result {
            Ok(page) => {
                c.inspecting = None;
                self.arrive(Destination::Inspect, page);
            }
            Err(error) => {
                c.cancel_pending_review();
                self.status_flash = Some(error);
                self.refresh_title();
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
        }
    }

    pub(crate) fn arrive(&mut self, destination: Destination, page: Arc<Page>) {
        self.save_tree();
        let Some(c) = &mut self.canvas else {
            return;
        };
        if let Some(r) = &page.decisions
            && c.workspace
                .inspected
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &page))
        {
            c.inspecting = None;
            let mut current = c.subject();
            if matches!(destination, Destination::Inspect)
                && current.inspect.as_ref() != Some(&page.request)
            {
                if let Some(g) = &mut c.gallery
                    && let Some(m) = c.viewer.page.as_ref().and_then(|p| p.overview.as_ref())
                    && let Some(loc) = &r.edition
                {
                    g.focus_cover(m, loc);
                }
                current = c.current_target();
                if current.inspect.as_ref() != Some(&page.request) && !r.images.is_empty() {
                    current = Subject::picture(r, &scene::ReviewState::default());
                }
            }
            c.workspace.anchor = Some(current);
            let mut state = scene::ReviewState::default();
            if matches!(destination, Destination::Switch(View::Art))
                && let Some(source) = c.review.as_ref().and_then(scene::ReviewState::source)
            {
                state.show_source(source.clone());
            }
            state.reconcile(r);
            if matches!(destination, Destination::Switch(_))
                && !c.review.as_ref().is_some_and(scene::ReviewState::visible)
            {
                state.act(Some(r), ReviewCommand::Toggle, &self.proxy);
            }
            c.workspace.inspected = Some(page.clone());
            c.review = Some(state);
        }
        // A text-only work still has its original document artwork and
        // reading action in the project. Keep its notes in the same pane.
        if matches!(destination, Destination::Switch(View::Art))
            && page.decisions.as_ref().is_some_and(|r| r.images.is_empty())
            && !c.workspace.art_root
            && let Some(target @ Request::Explore(..)) = c.subject().tree
        {
            if let Some(project) = c.cached(&target) {
                self.arrive(destination, project);
            } else {
                self.request_page(target, destination);
            }
            return;
        }
        let search = matches!(destination, Destination::Search);
        if let Destination::Switch(view) = if search {
            Destination::Switch(View::Files)
        } else {
            destination
        } {
            c.swap_surface(&page, view, &self.proxy);
            c.workspace.search_from_art = search;
            self.lineage_page = Some(page.clone());
            self.source = page.source.clone();
        }
        if !matches!(destination, Destination::Inspect) {
            self.navigation += 1;
            self.loading_lineage = None;
            self.status_flash = None;
        } else if self.loading_lineage.is_none() {
            self.status_flash = None;
        }
        c.clear_hits();
        if let Some(gpu) = &self.gpu {
            gpu.window.set_ime_allowed(c.gallery_search());
            gpu.window.set_cursor(CursorIcon::Default);
            gpu.window.request_redraw();
        }
        self.refresh_title();
        if search {
            self.canvas_action(Action::Gallery(GalleryAction::Find));
        }
    }

    pub(super) fn search_workspace(&mut self) {
        let Some(c) = &self.canvas else { return };
        if c.gallery.is_some() {
            self.canvas_action(Action::Gallery(GalleryAction::Find));
        } else if c.view() == View::Local {
            if c.screening {
                self.canvas_action(Action::Screen(Screen::Close));
            }
            self.canvas_action(Action::Find);
        } else {
            let request = Request::Overview(c.subject().project);
            if let Some(page) = c.cached(&request) {
                self.arrive(Destination::Search, page);
            } else {
                self.request_page(request, Destination::Search);
            }
        }
    }

    pub(super) fn switch_view(&mut self, view: View) {
        let Some(canvas) = &self.canvas else { return };
        // A visible timecode owns C, whether triggered from the keyboard
        // or the header. A background player never retargets the canvas.
        if view == View::Local
            && let Some(trace) = canvas.timeline_action(true)
        {
            self.canvas_action(trace);
            return;
        }
        if canvas.view() == view {
            if canvas.screening {
                self.canvas_action(Action::Screen(Screen::Close));
            }
            self.cancel_lookup();
            return;
        }
        let subject = canvas.subject();
        let Some(request) = subject.request(view) else {
            return;
        };
        let destination = Destination::Switch(view);
        let cached = canvas.cached(&request);
        self.cancel_lookup();
        if let Some(page) = cached {
            self.arrive(destination, page);
        } else {
            self.request_page(request, destination);
        }
    }

    pub(super) fn toggle_inspector(&mut self) {
        let Some(c) = &mut self.canvas else { return };
        if c.inspecting.is_some() {
            c.cancel_pending_review();
            self.refresh_title();
        } else if c.review.is_some() {
            self.canvas_action(Action::Review(ReviewCommand::Toggle));
        } else if let Some(target) = c.subject().inspect {
            self.inspect_work(target);
        }
    }

    pub(super) fn up(&mut self) {
        if self.loading_lineage.is_some() {
            self.cancel_lookup();
            self.refresh_title();
            return;
        }
        let Some(c) = &mut self.canvas else { return };
        let state = c.review.as_ref();
        let action = if c.details {
            Action::Details
        } else if c.filter.is_some() {
            Action::Find
        } else if let Some(g) = &mut c.gallery
            && (g.searching() || g.busy())
            && let Some(m) = self.lineage_page.as_ref().and_then(|p| p.overview.as_ref())
        {
            g.key(m, &Key::Named(NamedKey::Escape), false)
                .unwrap_or(Action::Idle)
        } else if state.is_some_and(scene::ReviewState::full) {
            Action::Review(ReviewCommand::Full)
        } else if state.and_then(scene::ReviewState::source).is_some() {
            Action::Review(ReviewCommand::CloseSource)
        } else if state.is_some_and(scene::ReviewState::visible) {
            Action::Inspector
        } else if c.screening {
            Action::Screen(Screen::Close)
        } else if let Some(parent) = c.parent_view() {
            Action::Switch(parent)
        } else if let Some(g) = &mut c.gallery
            && let Some(m) = self.lineage_page.as_ref().and_then(|p| p.overview.as_ref())
        {
            g.key(m, &Key::Named(NamedKey::Escape), false)
                .unwrap_or(Action::Back)
        } else {
            Action::Back
        };
        self.canvas_action(action);
    }
}

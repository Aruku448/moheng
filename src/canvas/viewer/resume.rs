//! Paused reopening is independent of the active canvas, selection or tree.
//! The session owns the clock and the evidence choice even in the reader.
use super::*;
use crate::canvas::scene::timeline::Trace;

#[derive(Default)]
pub(super) struct Memory {
    preferred: Option<String>,
    pub(super) detached: bool,
    saved: Option<blake3::Hash>,
    checked: Option<Instant>,
}

impl Session {
    fn timeline(&self) -> Option<&Timeline> {
        let page = self.origin.as_ref()?;
        page.canvas
            .as_ref()
            .map(|m| &m.timeline)
            .or_else(|| page.overview.as_ref().map(|m| &m.timeline))
    }

    fn selected(&self, state: State) -> Option<&Cue> {
        let book = self.timeline()?;
        Trace::new(
            book,
            &self.media,
            state,
            book.for_fragment(self.fragment.as_deref()),
            self.memory.preferred.as_deref(),
        )
        .current
    }

    fn checkpoint(&mut self, force: bool) {
        let Some(view) = self.snapshot() else { return };
        let state = view.state;
        if !state.ready
            || view.error.is_some()
            || !state.position.is_finite()
            || state.position < 0.
        {
            return;
        }
        if !force
            && state.playing
            && self
                .memory
                .checked
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.memory.checked = Some(Instant::now());
        let cue = self
            .timeline()
            .and_then(|book| book.for_fragment(self.fragment.as_deref()));
        let selected = self.selected(state).and_then(|q| q.focus.fragment.clone());
        let Some(bytes) = self.media.bookmark(
            (state.position * 1000.).round() as u64,
            state.muted,
            cue,
            !self.memory.detached && !state.manual_seek,
            selected,
        ) else {
            return;
        };
        let digest = blake3::hash(&bytes);
        if self.memory.saved == Some(digest) {
            return;
        }
        match self.media.save_playback(&bytes) {
            Ok(()) => self.memory.saved = Some(digest),
            Err(e) => eprintln!("无法保存上次预览：{e}"),
        }
    }
}

impl Playback {
    pub(crate) fn checkpoint(&self, force: bool) {
        if let Some(session) = self.0.borrow_mut().as_mut() {
            session.checkpoint(force);
        }
    }

    pub(in crate::canvas) fn forget_and_stop(&self) {
        if let Some(session) = self.0.take()
            && let Some(saved) = session.memory.saved
            && let Err(e) = session.media.forget_playback(saved)
        {
            eprintln!("无法清除上次预览：{e}");
        }
    }

    pub(in crate::canvas) fn evidence(&self) -> Option<String> {
        self.0.borrow().as_ref()?.memory.preferred.clone()
    }

    pub(in crate::canvas) fn select_evidence(&self, id: String) {
        if let Some(session) = self.0.borrow_mut().as_mut() {
            session.memory.preferred = Some(id);
            session.checkpoint(true);
        }
    }

    pub(in crate::canvas) fn evidence_caption(&self, state: State) -> Option<String> {
        let active = self.0.borrow();
        let cue = active.as_ref()?.selected(state)?;
        let label = cue.basis.as_deref().unwrap_or(&cue.preview);
        let point = if cue.end.is_none() {
            "起点标记 · "
        } else {
            ""
        };
        Some(format!("{point}第 {} 行    {}", cue.line, label))
    }
}

impl Viewer {
    pub(in crate::canvas) fn restore_paused(&mut self, proxy: &Proxy) {
        if self.playback.active() {
            return;
        }
        let Some(page) = self.page.clone() else {
            return;
        };
        let Some(saved) = &page.resume else { return };
        // A stop or a newer session may have landed during the background
        // projection. Never resurrect an old bookmark in that case.
        if !saved.current() {
            return;
        }
        let fragment = saved
            .origin
            .as_ref()
            .and_then(|p| p.canvas.as_ref())
            .and_then(|map| map.selected.clone());
        self.begin(
            &saved.media,
            proxy,
            Start::Restore {
                position_ms: saved.position_ms,
                clip: saved.clip,
            },
            fragment,
            saved.muted,
        );
        if let Some(session) = self.playback.0.borrow_mut().as_mut() {
            if let Some(origin) = &saved.origin
                && origin.request != page.request
            {
                session.origin = Some(origin.clone());
            }
            session.memory = Memory {
                preferred: saved.evidence.clone(),
                detached: saved.origin.is_some() && saved.clip.is_none(),
                saved: Some(saved.digest),
                checked: None,
            };
        }
    }
}

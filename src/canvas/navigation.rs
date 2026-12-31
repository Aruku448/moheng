//! Reader actions operate on the project view, independently of playback.
use super::*;

impl App {
    fn reader_source(&self) -> Option<String> {
        match self.lineage_page.as_deref().map(|p| &p.request) {
            Some(Request::Work(name) | Request::Clues(name)) => Some(name.clone()),
            Some(Request::Slice(f)) => Some(f.subject.clone()),
            Some(Request::Materials(set)) => Some(set.versions[2].guide.clone()),
            Some(Request::Proof(_) | Request::Proofs(_)) => {
                self.history_back.iter().rev().find_map(|v| {
                    let page = v.page.as_ref()?;
                    page.canvas
                        .as_ref()
                        .map(|map| map.identity.path.clone())
                        .or_else(|| page.decisions.as_ref().map(|review| review.subject.clone()))
                })
            }
            None => Some(
                std::path::absolute(self.file_path.as_ref()?)
                    .ok()?
                    .display()
                    .to_string(),
            ),
            _ => None,
        }
    }

    fn tree_in_history(&self, scope: Option<&str>) -> Option<usize> {
        self.history_back.iter().rposition(|v| {
            v.page
                .as_ref()
                .and_then(|p| p.overview.as_ref())
                .or_else(|| {
                    v.camera
                        .as_ref()?
                        .workspace
                        .project
                        .as_ref()?
                        .0
                        .overview
                        .as_ref()
                })
                .is_some_and(|m| {
                    scope.is_none_or(|key| m.position.as_ref().is_some_and(|p| p.key == key))
                })
        })
    }
    // A chain of ordinary documents and anchors can cross project boundaries.
    // Its point of departure is the last canvas, never an older unrelated page.
    fn reader_origin(&self) -> Option<usize> {
        if self.lineage_page.is_some() {
            return None;
        }
        let i = self.history_back.iter().rposition(|v| v.page.is_some())?;
        self.history_back[i].camera.as_ref().map(|_| i)
    }

    pub(crate) fn sync_reader_dock(&mut self) {
        if self.canvas.is_some() {
            self.reader_dock = None;
            return;
        }
        let label = if self.reader_origin().is_some() {
            Some("返回创作树  G")
        } else if self.lineage_page.is_some() {
            if self.tree_in_history(None).is_some() {
                Some("返回创作树  G")
            } else {
                self.reader_source().map(|_| "创作树  G")
            }
        } else {
            self.file_path
                .as_deref()
                .and_then(lineage::registered_project)
                .map(|(key, stored)| {
                    if stored || self.tree_in_history(Some(&key)).is_some() {
                        "返回创作树  G"
                    } else {
                        "创作树  G"
                    }
                })
        };
        let back =
            !self.history_back.is_empty() && (label.is_some() || self.lineage_page.is_some());
        self.reader_dock = ReaderDock::new(&self.playback, label, back);
    }

    pub(crate) fn reader_tree(&mut self) {
        if self.canvas.is_some() {
            return;
        }
        if let Some(i) = self.reader_origin() {
            self.back_to_project(i);
            self.switch_view(View::Tree);
            return;
        }
        let scope = if self.lineage_page.is_none() {
            let Some((key, _)) = self
                .file_path
                .as_deref()
                .and_then(lineage::registered_project)
            else {
                self.status_flash = Some("当前文稿不在已登记的项目中".into());
                self.refresh_title();
                return;
            };
            Some(key)
        } else {
            None
        };
        // Proofs are opened from a particular work and camera. Restore
        // that visit first, even when the tree is a detached sibling view.
        if matches!(
            self.lineage_page.as_deref().map(|p| &p.request),
            Some(
                Request::Proof(_) | Request::Proofs(_) | Request::Materials(_) | Request::Slice(_)
            )
        ) && let Some(i) = self.history_back.iter().rposition(|v| v.camera.is_some())
        {
            self.back_to_project(i);
            self.switch_view(View::Tree);
        } else if let Some(i) = self.tree_in_history(scope.as_deref()) {
            // Go back to the original occurrence and leave intervening
            // evidence and reader scroll positions available to Alt+Right.
            let v = &mut self.history_back[i];
            if let (Some(g), Some(map)) = (
                v.camera.as_mut().and_then(|s| s.gallery.as_mut()),
                v.page.as_ref().and_then(|p| p.overview.as_ref()),
            ) {
                g.return_to_tree(map);
            }
            self.back_to_project(i);
            self.switch_view(View::Tree);
        } else if let Some(subject) = self.reader_source() {
            self.request_lineage(Request::ReaderTree(subject));
        }
    }

    pub(super) fn back_to_project(&mut self, index: usize) {
        self.history_forward.push(self.current_visit());
        self.history_forward
            .extend(self.history_back.drain(index + 1..).rev());
        let previous = self.history_back.pop().unwrap();
        self.restore(previous);
    }
}

impl App {
    // Commit once after a burst of input, and synchronously before replacing
    // the view or closing the window. Animation frames never schedule writes.
    pub(crate) fn tree_input(&mut self, event: &WindowEvent) {
        if self.canvas.as_ref().is_some_and(|c| c.gallery.is_some())
            && matches!(
                event,
                WindowEvent::KeyboardInput { .. }
                    | WindowEvent::MouseWheel { .. }
                    | WindowEvent::MouseInput {
                        state: ElementState::Released,
                        ..
                    }
            )
        {
            self.save_tree_at = Some(Instant::now() + std::time::Duration::from_millis(450));
        }
    }
    pub(crate) fn save_tree(&mut self) {
        self.save_tree_at = None;
        let Some(map) = self
            .lineage_page
            .as_ref()
            .and_then(|p| p.overview.as_deref())
        else {
            return;
        };
        let Some(canvas) = self.canvas.as_mut() else {
            return;
        };
        let Some(slot) = map.position.as_ref() else {
            return;
        };
        let Some(bytes) = canvas.gallery.as_ref().and_then(|g| g.bookmark(map)) else {
            return;
        };
        let digest = blake3::hash(&bytes);
        if canvas.last_saved == Some(digest) {
            return;
        }
        match slot.save(&bytes) {
            Ok(()) => canvas.last_saved = Some(digest),
            Err(e) => {
                eprintln!("无法保存创作树位置：{e}");
                self.status_flash = Some("无法保存创作树位置，仍可继续浏览".into());
            }
        }
    }
}

// Opening a document, running a CLI query or resolving a background request
// does not count as seeing the project. History can replay an older Page
// without moving the comparison baseline backwards.
impl App {
    pub(super) fn record_project_visit(&mut self) {
        if !self
            .canvas
            .as_ref()
            .and_then(|c| c.gallery.as_ref())
            .is_some_and(Gallery::viewing_changes)
        {
            return;
        }
        let Some(map) = self.lineage_page.as_ref().and_then(|p| p.overview.as_ref()) else {
            return;
        };
        if let Some(g) = self.canvas.as_mut().and_then(|c| c.gallery.as_mut()) {
            g.remember_layout(map);
        }
        let Some(slot) = &map.position else { return };
        if map.presented.set(()).is_err() || !map.changes.can_acknowledge() {
            return;
        }
        self.seen_projects.remove(&slot.key);
        if map.changes.first {
            if let Err(e) = map.changes.acknowledge() {
                eprintln!("无法记录本次项目全景：{e}");
                self.status_flash = Some("未能保存起点，下次打开时将重新核对".into());
            }
        } else {
            self.seen_projects
                .insert(slot.key.clone(), map.changes.clone());
        }
    }

    pub(crate) fn finish_project_visits(&mut self) {
        for changes in std::mem::take(&mut self.seen_projects).into_values() {
            if let Err(e) = changes.acknowledge() {
                eprintln!("未更新项目全景，下次仍会显示之前的变化：{e}");
            }
        }
    }
}

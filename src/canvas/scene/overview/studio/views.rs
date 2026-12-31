//! Resolve the active occurrence and edition before changing views. A
//! selected child may appear on several branches or in different editions.
use super::*;
use crate::canvas::{
    EditionAction,
    workspace::{Subject, View},
};

impl Gallery {
    pub(in crate::canvas) fn view(&self) -> View {
        let s = &self.studio;
        if s.away {
            if self.behind { View::Files } else { View::Wall }
        } else if s.editions.showing {
            View::Versions
        } else if !s.explore {
            View::Art
        } else if s.in_tree {
            View::Tree
        } else {
            View::Project
        }
    }
    pub(in crate::canvas) fn busy(&self) -> bool {
        self.organizing() || self.studio.recent.open || self.studio.feature.menu
    }
    pub(in crate::canvas) fn can_step_back(&self) -> bool {
        self.view() != View::Project || self.studio.spotlight.is_some() || self.studio.trials
    }
    fn current(&self, m: &Overview) -> Option<(usize, usize)> {
        let s = &self.studio;
        match self.view() {
            View::Tree => s.tree.selection(m),
            View::Versions => {
                let b = s.editions.book(m)?;
                Some((b.work, b.stages[s.editions.selected(m, b)].guide))
            }
            View::Art => s
                .feature
                .selected(m)
                .or_else(|| feature::opening(m))
                .map(|i| (i, 0)),
            View::Wall => {
                let Request::Canvas(f) = self.wall_target(m)? else {
                    return None;
                };
                m.works.iter().enumerate().find_map(|(i, w)| {
                    w.carriers
                        .iter()
                        .position(|c| c.path == f.subject)
                        .map(|j| (i, j))
                })
            }
            _ => s
                .visible_work
                .as_deref()
                .and_then(|id| m.work_index(id))
                .or(m.entry)
                .or_else(|| s.feature.selected(m))
                .or_else(|| feature::opening(m))
                .map(|i| (i, 0)),
        }
    }

    pub(in crate::canvas) fn subject(&self, m: &Overview) -> Subject {
        let mut target = Subject {
            project: m.project.clone(),
            subtitle: m.project.clone(),
            name: m.title.clone(),
            ..Subject::default()
        };
        let Some((i, k)) = self.current(m) else {
            return target;
        };
        let work = &m.works[i];
        let file = &work.carriers[k];
        target.local = if self.view() == View::Wall {
            self.wall_target(m)
        } else {
            Some(file.open())
        };
        target.recording = m.studio.media[i]
            .and_then(|k| m.media.get(k))
            .is_some_and(|media| media.kind != MediaKind::Image && media.file_id == file.file_id);
        target.tree = Some(Request::Explore(
            m.project.clone(),
            work.identity.work_id.clone(),
        ));
        target.name = m.studio.cards[i].title.clone();
        target.inspect = (file.status == "文件").then(|| file.decisions());
        if let Some(EditionAction::Show(w, stage)) = editions::target(m, i, k)
            && let Some(book) = m.evolutions.iter().find(|b| b.work == w)
        {
            let index = if self.view() == View::Versions {
                self.studio.editions.selected(m, book)
            } else {
                stage.unwrap_or(book.stages.len() - 1)
            };
            let id = &m.works[w].identity;
            let version = &id.versions[index];
            let stage = &book.stages[index];
            target.edition(&crate::lineage::EditionLocation {
                work_id: id.work_id.clone(),
                version_id: version.id.clone(),
                title: id.work_title.clone(),
                label: version.label.clone(),
            });
            if self.view() == View::Versions {
                target.subtitle.push_str(&format!(" · {}", stage.name));
                if let Some(cover) = stage.cover {
                    target.inspect = Some(m.media[cover].decisions());
                }
            }
        }
        target
    }

    pub(in crate::canvas) fn switch(
        &mut self,
        m: &Overview,
        view: View,
        subject: &Subject,
        viewer: &mut Viewer,
        proxy: &Proxy,
    ) {
        self.studio.recent.open = false;
        self.studio.feature.menu = false;
        if self.studio.away {
            self.board_action(Op::Board, m, viewer);
        }
        match view {
            View::Tree | View::Art => {
                let i = if let Some(Request::Explore(_, id)) = &subject.tree {
                    m.work_index(id)
                } else {
                    m.entry
                };
                if let Some(i) = i {
                    if view == View::Tree {
                        self.studio.editions.showing = false;
                        if !self.studio.in_tree
                            && self.studio.tree.selection(m).is_some_and(|(j, _)| j == i)
                        {
                            self.studio.in_tree = true;
                        }
                        self.studio.visit(m, i);
                        self.studio.feature.focus(m, i);
                    } else {
                        self.board_action(Op::Feature(i), m, viewer);
                    }
                } else {
                    self.return_to_tree(m);
                }
            }
            View::Versions => {
                if let Some(Request::Editions(_, loc)) = &subject.versions
                    && let Some((work, i)) = loc.find(m)
                {
                    self.show_versions(m, work, i);
                }
            }
            View::Project => self.board_action(Op::Panorama, m, viewer),
            View::Wall | View::Files => {
                self.action(
                    if view == View::Wall {
                        Op::Enjoy
                    } else {
                        Op::Behind
                    },
                    m,
                    viewer,
                    proxy,
                    0.,
                );
                if view == View::Wall {
                    let id = match (&subject.inspect, &subject.local) {
                        (Some(Request::Decisions(p)), _) => p.file_id.as_deref(),
                        (_, Some(Request::Canvas(f))) => f.expected_file.as_deref(),
                        _ => None,
                    };
                    if let Some(id) = id {
                        self.select_file(m, id);
                    }
                }
            }
            View::Local => (),
        }
    }
}

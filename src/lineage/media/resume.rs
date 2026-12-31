//! Store identifiers and a clock only. A bookmark cannot name a file to open,
//! supply clip boundaries, or manufacture an evidence link.
use super::{Catalog, Media, MediaKind, identity, store};
use crate::lineage::{Cue, Fallible, Focus, Neighborhood, Overview, Page};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use store::position::Position;

#[derive(Serialize, Deserialize)]
struct Script {
    file: String,
    revision: String,
    fragment: String,
    bounded: bool,
}

#[derive(Serialize, Deserialize)]
struct Bookmark {
    schema: u8,
    file: String,
    revision: String,
    position_ms: u64,
    muted: bool,
    script: Option<Script>,
    evidence: Option<String>,
}

// The verified origin can be in another project or contain a manual choice
// between several media. It never carries an instruction to play.
pub(crate) struct Resume {
    pub media: Media,
    pub origin: Option<Arc<Page>>,
    pub position_ms: u64,
    pub muted: bool,
    pub clip: Option<(u64, Option<u64>)>,
    pub evidence: Option<String>,
    pub digest: blake3::Hash,
    slot: Position,
}

impl Media {
    fn slots(&self) -> impl Iterator<Item = Position> {
        let primary = self.source.position().playback();
        let other = self
            .script
            .as_ref()
            .map(|s| s.position().playback())
            .filter(|slot| slot.key != primary.key);
        std::iter::once(primary).chain(other)
    }

    pub(crate) fn bookmark(
        &self,
        position_ms: u64,
        muted: bool,
        cue: Option<&Cue>,
        bounded: bool,
        evidence: Option<String>,
    ) -> Option<Vec<u8>> {
        if self.kind == MediaKind::Image {
            return None;
        }
        let script = match &self.script {
            Some(s) => Some(Script {
                file: cue?.focus.expected_file.clone()?,
                revision: s.revision_key(),
                fragment: cue?.focus.fragment.clone()?,
                bounded,
            }),
            None => None,
        };
        serde_json::to_vec(&Bookmark {
            schema: 1,
            file: self.file_id.clone(),
            revision: self.source.revision_key(),
            position_ms,
            muted,
            script,
            evidence,
        })
        .ok()
    }

    pub(crate) fn save_playback(&self, bytes: &[u8]) -> Fallible<()> {
        for slot in self.slots() {
            slot.save(bytes)?;
        }
        Ok(())
    }

    pub(crate) fn forget_playback(&self, saved: blake3::Hash) -> Fallible<()> {
        for slot in self.slots() {
            slot.forget(saved)?;
        }
        Ok(())
    }
}

impl Bookmark {
    fn matches(&self, media: &Media) -> bool {
        media.kind != MediaKind::Image
            && media.file_id == self.file
            && media.source.revision_key() == self.revision
    }

    fn script_origin(&self, c: &Catalog) -> Option<(Media, Arc<Page>)> {
        let script = self.script.as_ref()?;
        // Rebuild the original local projection, including ambiguous targets
        // omitted by the reverse timeline. No path is accepted from disk.
        let mut matches = c
            .items
            .iter()
            .filter(|(id, item)| item.hash.is_some() && identity::file_id(c, id) == script.file);
        let (id, _) = matches.next()?;
        if matches.next().is_some() || c.asset(id)?.revision_key() != script.revision {
            return None;
        }
        let map = Neighborhood::from_catalog(
            c,
            Focus {
                subject: id.clone(),
                expected_file: Some(script.file.clone()),
                fragment: Some(script.fragment.clone()),
                selection: None,
            },
        )
        .ok()?;
        let cue = map.cue()?;
        if cue.focus.fragment.as_ref() != Some(&script.fragment) {
            return None;
        }
        let media = cue.targets.files.iter().find(|m| self.matches(m))?.clone();
        Some((media, Arc::new(Page::local(map))))
    }
}

impl Resume {
    pub(crate) fn current(&self) -> bool {
        self.slot
            .read()
            .is_some_and(|b| blake3::hash(&b) == self.digest)
    }

    pub(in crate::lineage) fn project(c: &Catalog, map: &Overview) -> Option<Self> {
        Self::resolve(c, map.position.as_ref()?.playback(), &map.media)
    }
    pub(in crate::lineage) fn canvas(c: &Catalog, map: &Neighborhood) -> Option<Self> {
        if let Some(media) = &map.art.media {
            return Self::local(c, media);
        }
        // An explicit fragment may reopen its own preview but must never
        // pick a different clip or auto-select an alternative edition.
        let cue = map.cue()?;
        let slot = c.asset(&map.identity.path)?.position().playback();
        let saved = Self::resolve(c, slot, &[])?;
        let origin = saved.origin.as_ref()?.canvas.as_ref()?.cue()?;
        (cue.focus == origin.focus).then_some(saved)
    }

    fn local(c: &Catalog, media: &Media) -> Option<Self> {
        if media.kind == MediaKind::Image {
            return None;
        }
        let resume = Self::resolve(
            c,
            media.source.position().playback(),
            std::slice::from_ref(media),
        )?;
        resume.media.same_recording(media).then_some(resume)
    }

    fn resolve(c: &Catalog, slot: Position, candidates: &[Media]) -> Option<Self> {
        let bytes = slot.read()?;
        let mark: Bookmark = serde_json::from_slice(&bytes).ok()?;
        if mark.schema != 1 || mark.position_ms > (1 << 53) {
            return None;
        }
        let (media, origin, clip) = if let Some((media, page)) = mark.script_origin(c) {
            let cue = page.canvas.as_ref()?.cue()?;
            let clip = if mark.script.as_ref()?.bounded {
                if mark.position_ms < cue.start || cue.end.is_some_and(|end| mark.position_ms > end)
                {
                    return None;
                }
                Some((cue.start, cue.end))
            } else {
                None
            };
            (media, Some(page), clip)
        } else {
            // A revised manuscript cannot impose its old range or authorize
            // a cross-project choice. The unchanged local cut can still open.
            let media = candidates.iter().find(|m| mark.matches(m))?;
            (media.clone(), None, None)
        };
        if !media.slots().any(|s| s.key == slot.key) {
            return None;
        }
        Some(Self {
            media,
            origin,
            clip,
            position_ms: mark.position_ms,
            muted: mark.muted,
            evidence: mark.evidence,
            digest: blake3::hash(&bytes),
            slot,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use store::test_catalog;

    #[test]
    fn cross_project_choice_keeps_the_exact_cut_and_detaches_after_a_scrub() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = tmp.path().join("Notes");
        let edit = tmp.path().join("Edit");
        fs::create_dir(&notes).unwrap();
        fs::create_dir(&edit).unwrap();
        for name in ["one.mp4", "two.mp4"] {
            fs::write(edit.join(name), name).unwrap();
        }
        let doc = notes.join("script.md");
        fs::write(
            &doc,
            "[视频](../Edit/one.mp4) · [视频](../Edit/two.mp4)\n\n00:01 至 00:03 试镜",
        )
        .unwrap();
        let roots = [notes.display().to_string(), edit.display().to_string()];
        let c = test_catalog(tmp.path(), &roots);
        let map = Neighborhood::from_catalog(&c, Focus::new("Notes/script.md".into())).unwrap();
        let cue = &map.timeline.items[0];
        assert_eq!(cue.targets.files.len(), 2);
        let chosen = &cue.targets.files[1];
        let bytes = chosen
            .bookmark(2317, true, Some(cue), true, cue.focus.fragment.clone())
            .unwrap();
        let raw = std::str::from_utf8(&bytes).unwrap();
        for secret in ["Notes", "script.md", "试镜", "two.mp4", "playing"] {
            assert!(!raw.contains(secret));
        }
        chosen.save_playback(&bytes).unwrap();
        let c = test_catalog(tmp.path(), &[]);
        let from_notes = Overview::for_canvas(&c, "Notes").unwrap();
        let from_edit = Overview::for_canvas(&c, "Edit").unwrap();
        assert!(from_edit.timeline.items.is_empty());
        for view in [&from_notes, &from_edit] {
            let r = Resume::project(&c, view).unwrap();
            assert!(r.current() && r.muted && r.media.same_recording(chosen));
            assert_eq!(r.position_ms, 2317);
            assert_eq!(r.clip, Some((1000, Some(3000))));
            assert_eq!(r.evidence, cue.focus.fragment);
            let page = r.origin.unwrap();
            assert!(!page.start_cue);
            assert!(page.canvas.as_ref().unwrap().cue().unwrap().focus == cue.focus);
        }
        assert!(Resume::local(&c, &cue.targets.files[0]).is_none());
        assert!(Resume::canvas(&c, &map).is_none());
        let exact = Neighborhood::from_catalog(&c, cue.focus.clone()).unwrap();
        assert!(
            Resume::canvas(&c, &exact)
                .unwrap()
                .media
                .same_recording(chosen)
        );
        let old = Resume::project(&c, &from_notes).unwrap();
        let write = |bounded| {
            chosen
                .save_playback(
                    &chosen
                        .bookmark(8721, false, Some(cue), bounded, None)
                        .unwrap(),
                )
                .unwrap()
        };
        write(true);
        assert!(!old.current());
        assert!(Resume::project(&c, &from_notes).is_none());
        write(false);
        let free = Resume::project(&c, &from_edit).unwrap();
        assert_eq!(free.position_ms, 8721);
        assert!(free.clip.is_none() && free.evidence.is_none());
        fs::write(&doc, "[视频](../Edit/one.mp4)\n\n00:01 至 00:03 更新").unwrap();
        let c = test_catalog(tmp.path(), &[]);
        let reopen = |name| Resume::project(&c, &Overview::for_canvas(&c, name).unwrap());
        assert!(reopen("Notes").is_none());
        let plain = reopen("Edit").unwrap();
        assert!(
            plain.media.same_recording(chosen) && plain.origin.is_none() && plain.clip.is_none()
        );
        chosen.forget_playback(free.digest).unwrap();
        assert!(chosen.slots().all(|slot| slot.read().is_none()));
    }

    #[test]
    fn unchanged_local_recording_survives_script_edits_but_not_a_recut_or_a_broken_record() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Film");
        fs::create_dir(&dir).unwrap();
        let file = dir.join("film.mp4");
        let doc = dir.join("take.md");
        fs::write(&file, "v1").unwrap();
        fs::write(&doc, "[视频](film.mp4)\n\n00:10 至 00:20 初稿").unwrap();
        let c = test_catalog(tmp.path(), &[dir.display().to_string()]);
        let map = Overview::for_canvas(&c, "Film").unwrap();
        let cue = &map.timeline.items[0];
        let media = &cue.targets.files[0];
        let bytes = media
            .bookmark(16234, false, Some(cue), true, cue.focus.fragment.clone())
            .unwrap();
        let slot = c.position("Film").unwrap().playback();
        for bad in [b"invalid".as_slice(), b"{}", br#"{"schema":2}"#] {
            slot.save(bad).unwrap();
            assert!(Resume::project(&c, &map).is_none());
        }
        media.save_playback(&bytes).unwrap();
        fs::write(&doc, "[视频](film.mp4)\n\n00:10 至 00:22 新字幕").unwrap();
        let c = test_catalog(tmp.path(), &[]);
        let edited = Overview::for_canvas(&c, "Film").unwrap();
        let r = Resume::project(&c, &edited).unwrap();
        assert_eq!(r.position_ms, 16234);
        assert!(r.clip.is_none() && r.origin.is_none());
        assert!(
            edited
                .timeline
                .for_fragment(r.evidence.as_deref())
                .is_none()
        );
        fs::write(&file, "longer v2").unwrap();
        let c = test_catalog(tmp.path(), &[]);
        let recut = Overview::for_canvas(&c, "Film").unwrap();
        assert!(Resume::project(&c, &recut).is_none());
        assert!(media.open().is_err());
        let current = &recut.media[0];
        current
            .save_playback(&current.bookmark(555, false, None, false, None).unwrap())
            .unwrap();
        media.forget_playback(r.digest).unwrap();
        assert_eq!(Resume::local(&c, current).unwrap().position_ms, 555);
        current
            .forget_playback(Resume::local(&c, current).unwrap().digest)
            .unwrap();
        assert!(Resume::project(&c, &recut).is_none());
    }
}

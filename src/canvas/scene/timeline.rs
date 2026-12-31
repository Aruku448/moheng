//! Shared time-to-evidence controls for the full player and the media wall.
//! Clock changes only affect which already-verified records are visible.
use super::*;
use crate::{
    canvas::playback::State,
    lineage::{Cue, Media, Timeline},
};

pub(in crate::canvas) struct Trace<'a> {
    all: Vec<&'a Cue>,
    pub(in crate::canvas) current: Option<&'a Cue>,
    next: Option<&'a str>,
    index: usize,
    count: usize,
    ready: bool,
    limited: bool,
}
impl<'a> Trace<'a> {
    pub(in crate::canvas) fn new(
        book: &'a Timeline,
        media: &'a Media,
        state: State,
        origin: Option<&'a Cue>,
        preferred: Option<&str>,
    ) -> Self {
        let choice = origin.and_then(|c| c.focus.fragment.as_deref());
        let all: Vec<_> = book.for_media(&media.file_id, choice).collect();
        let mut ms = (state.position * 1000.).round() as u64;
        if state.ended {
            ms = ms.saturating_sub(1);
        }
        let mut active = vec![];
        if state.ready {
            for &cue in &all {
                if cue.covers(ms) {
                    active.push(cue);
                }
            }
            // A point without an end is offered as an explicitly labelled
            // navigation mark only. Do not infer adoption over an interval.
            if active.is_empty()
                && let Some(last) = all.iter().filter(|q| q.start <= ms).max_by_key(|q| q.start)
                && last.end.is_none()
            {
                active.extend(
                    all.iter()
                        .copied()
                        .filter(|q| q.start == last.start && q.end.is_none()),
                );
            }
        }
        if let Some(i) = active
            .iter()
            .position(|q| q.focus.fragment.as_deref() == choice)
        {
            active.rotate_left(i);
        }
        let count = active.len();
        // Match the chosen evidence within the currently valid time span.
        // A position in the old list is meaningless after an index refresh.
        let index = preferred
            .and_then(|id| {
                active
                    .iter()
                    .position(|q| q.focus.fragment.as_deref() == Some(id))
            })
            .unwrap_or(0);
        let next = (count > 1)
            .then(|| active[(index + 1) % count].focus.fragment.as_deref())
            .flatten();
        Self {
            all,
            current: active.get(index).copied(),
            next,
            index,
            count,
            ready: state.ready,
            limited: book.limited,
        }
    }
    pub(super) fn visible(&self) -> bool {
        !self.all.is_empty() || self.limited
    }
}

fn stamp(ms: u64) -> String {
    let mut t = super::screening::time(ms as f64 / 1000.);
    if !ms.is_multiple_of(1000) {
        let frac = format!(".{:03}", ms % 1000);
        t.push_str(frac.strip_suffix('0').unwrap_or(&frac));
    }
    t
}
impl Frame<'_> {
    pub(super) fn cue_marks(&mut self, trace: &Trace<'_>, a: f32, b: f32, y: f32, duration: f64) {
        let p = self.colors;
        let x = |ms: u64| a + (b - a) * (ms as f64 / (duration * 1000.)).min(1.) as f32;
        for cue in &trace.all {
            let start = x(cue.start);
            if start >= b {
                continue;
            }
            self.line([start, y - 9.], [start, y - 4.], 1.5, p.muted);
        }
        if let Some(cue) = trace.current
            && let Some(end) = cue.end
        {
            self.line([x(cue.start), y + 8.], [x(end), y + 8.], 2.5, p.accent);
        }
    }
    pub(super) fn cue_row(&mut self, trace: &Trace<'_>, [x, y, w, h]: Rect) {
        let p = self.colors;
        let Some(cue) = trace.current else {
            let note = if !trace.ready && !trace.all.is_empty() {
                "播放时可查看对应的文稿和依据"
            } else if trace.limited {
                "部分时码文稿未核对"
            } else {
                "此处没有对应的时段记录"
            };
            self.text([x, y + h * 0.6], w, 13., false, p.muted, note);
            return;
        };
        let compact = w < 468.;
        let row_h = if compact { 32. } else { 36. };
        let width = if compact { 74. } else { 104. };
        let gap = 7.;
        let right = x + w;
        let mut left = right - width;
        let name = match (cue.basis.is_some(), compact) {
            (true, false) => "查证据   E",
            (false, false) => "看原文   E",
            (true, true) => "查证据",
            (false, true) => "看原文",
        };
        self.chip(
            [left, y + (h - row_h) / 2., width, row_h],
            name,
            false,
            Action::Trace(cue.evidence()),
        );
        left -= width + gap;
        self.chip(
            [left, y + (h - row_h) / 2., width, row_h],
            if compact { "画布" } else { "局部画布  C" },
            false,
            Action::Trace(Request::Canvas(cue.focus.clone())),
        );
        if let Some(next) = trace.next {
            let width = if compact { 50. } else { 70. };
            left -= width + gap;
            self.chip(
                [left, y + (h - row_h) / 2., width, row_h],
                &format!("{}/{} ›", trace.index + 1, trace.count),
                false,
                Action::NextCue(next.to_owned()),
            );
        }
        let available = left - x - 10.;
        let mark = if let Some(end) = cue.end {
            format!("{} – {}", stamp(cue.start), stamp(end))
        } else {
            format!("起点标记  {}", stamp(cue.start))
        };
        let note = if compact {
            format!(
                "{}第 {} 行",
                if cue.end.is_none() { "起点 · " } else { "" },
                cue.line
            )
        } else {
            format!(
                "{}    ·    第 {} 行    ·    {}",
                mark, cue.line, cue.focus.subject
            )
        };
        self.text([x, y + 13.], available, 12.5, true, p.accent, &note);
        let summary = cue.basis.as_ref().map_or_else(
            || cue.preview.clone(),
            |basis| {
                if available > 430. && !cue.preview.is_empty() {
                    format!("{basis}    ·    {}", cue.preview)
                } else {
                    basis.clone()
                }
            },
        );
        self.text([x, y + 36.], available, 15., true, p.ink, &summary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn overlaps_gaps_and_the_held_end_follow_the_visible_frame() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Edit");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("clip.mp4"), "media").unwrap();
        fs::write(
            root.join("notes.md"),
            "[成片](clip.mp4)\n\n00:01 至 00:03 甲\n\n00:02.500 至 00:04 乙\n\n00:05 起 还原",
        )
        .unwrap();
        let board =
            crate::lineage::test_overview(tmp.path(), &[root.display().to_string()], "Edit");
        let book = &board.timeline;
        let media = &board.media[0];
        let trace =
            |position: f64, ended: bool, choice: Option<usize>, preferred: Option<usize>| {
                Trace::new(
                    book,
                    media,
                    State {
                        ready: true,
                        position,
                        ended,
                        ..State::default()
                    },
                    choice.map(|i| &book.items[i]),
                    preferred.and_then(|i| book.items[i].focus.fragment.as_deref()),
                )
            };
        assert!(
            Trace::new(book, media, State::default(), None, None)
                .current
                .is_none()
        );
        assert!(trace(0.99, false, None, None).current.is_none());
        assert_eq!(trace(2.5, false, None, None).count, 2);
        assert_eq!(trace(2.5, false, Some(1), None).current.unwrap().line, 5);
        assert_eq!(trace(2.5, false, Some(1), Some(0)).current.unwrap().line, 3);
        assert_eq!(trace(3., true, Some(0), None).current.unwrap().line, 3);
        assert_eq!(trace(3., false, Some(0), Some(0)).current.unwrap().line, 5);
        assert_eq!(
            trace(2.5, false, Some(1), Some(0)).next,
            book.items[1].focus.fragment.as_deref()
        );
        assert_eq!(trace(2.5, false, None, Some(1)).current.unwrap().line, 5);
        assert!(trace(4.2, false, None, Some(1)).current.is_none());
        let point = trace(5.98, false, None, None).current.unwrap();
        assert_eq!(point.line, 7);
        assert!(!point.covers(5980));
        assert_eq!(stamp(249500), "04:09.50");
        assert_eq!(stamp(3001), "00:03.001");
    }
}

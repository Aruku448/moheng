//! The worker already measured the text visible in the reader. Index time
//! marks once per immutable source and remap only their visible rectangles on
//! layout changes. A click still needs revision and media checks in lineage.
use super::App;
use crate::lineage::time_marks as marks;
use moheng::{
    fonts::{FontSet, TextFace},
    mapping::{HitEntry, HitKind},
    span::{DocRect, Span},
};

#[derive(Default)]
pub(super) struct Cues {
    marks: Option<Vec<Span>>,
    visible: Vec<(DocRect, usize)>,
}

impl App {
    pub(super) fn hit_cue(&self, doc_x: f32, doc_y: f32) -> Option<usize> {
        if self.lineage_page.is_some() || self.file_path.is_none() || self.hits.is_empty() {
            return None;
        }
        self.cues.at(doc_x, doc_y)
    }
}

impl Cues {
    pub(super) fn layout(&mut self, source: &str, hits: &[HitEntry], fonts: &FontSet) {
        self.visible.clear();
        let marks = self.marks.get_or_insert_with(|| marks(source));
        if marks.is_empty() {
            return;
        }
        for hit in hits {
            if hit.kind != HitKind::Text || hit.span.is_empty() {
                continue;
            }
            let i = marks.partition_point(|s| s.end <= hit.span.start);
            if let Some(mark) = marks.get(i)
                && hit.span.intersects(*mark)
                && let Some(rect) = region(source, hit, *mark, fonts)
            {
                // Keep a single, continuous target for "04:09.50 至 04:40"
                // even when the layout splits the words. Respect line wraps.
                if let Some((last, byte)) = self.visible.last_mut()
                    && *byte == mark.start
                    && rect.y < last.bottom()
                    && last.y < rect.bottom()
                {
                    *last = last.union(rect);
                } else {
                    self.visible.push((rect, mark.start));
                }
            }
        }
    }

    pub(super) fn rects(&self) -> impl Iterator<Item = DocRect> + '_ {
        self.visible.iter().map(|&(r, _)| r)
    }

    fn at(&self, x: f32, y: f32) -> Option<usize> {
        self.visible.iter().find_map(|&(r, byte)| {
            (x >= r.x && x < r.right() && y >= r.y && y < r.bottom()).then_some(byte)
        })
    }
}

fn region(source: &str, hit: &HitEntry, mark: Span, fonts: &FontSet) -> Option<DocRect> {
    let run = source.get(hit.span.as_range())?;
    let r = hit.rect;
    // Link glyphs share their full Markdown span. Only the visible label
    // qualified above, and the destination must not enter width calculations.
    if (mark.start <= hit.span.start && hit.span.end <= mark.end) || run.starts_with('[') {
        return Some(r);
    }
    // The layout may merge a timestamp and adjacent prose into one run.
    // Use advances rather than byte counts to split mixed CJK/Latin text.
    let start = mark.start.saturating_sub(hit.span.start);
    let end = (mark.end - hit.span.start).min(run.len());
    let width = |s: &str| fonts.run_width(s, TextFace::Regular, 16.);
    let scale = r.w / width(run);
    let left = width(run.get(..start)?) * scale;
    let right = width(run.get(..end)?) * scale;
    (right > left).then(|| DocRect::new(r.x + left, r.y, right - left, r.h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use moheng::{mapping::collect_chunk_hits, math::MathEngine, viewport::Viewport};

    #[test]
    fn only_visible_time_marks_and_explicit_media_labels() {
        let text = "# 试映\n\n时长 05:19\n\n00:08 与 01:34\n\n[00:03](demo.webm)\n\n[00:04](notes.md)\n\n[00:05](https://site.invalid/a.mp4)\n\n[链接](00:06)\n\n![00:07](x.jpg)\n\n`00:08`\n\n~~~\n00:09\n~~~\n\n00:10–00:12 镜头";
        let found: Vec<_> = marks(text)
            .into_iter()
            .map(|span| &text[span.as_range()])
            .collect();
        assert_eq!(found, ["00:03", "00:10–00:12"]);
    }

    #[test]
    fn both_ends_of_a_range_in_a_rendered_table_hit_the_same_source_byte() {
        let text = "# 片段\n\n| 时间 | 依据 |\n| --- | --- |\n| 04:09.50 至 04:40 | 第 20 镜 |\n\n02:00action。\n\n[02:04](clip.mp4)";
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let mut vp = Viewport::new(text, 850, 1.25);
        vp.ensure_chunks_for_byte_range(Span::new(0, text.len()), &fonts, &mut math)
            .unwrap();
        let hits: Vec<_> = (0..vp.chunk_count())
            .flat_map(|i| collect_chunk_hits(&vp, i, &fonts))
            .collect();
        let mut cues = Cues::default();
        cues.layout(text, &hits, &fonts);
        assert_eq!(cues.rects().count(), 3);
        let target = text.find("04:09").unwrap();
        for word in ["04:09", "04:40", "依据", "镜"] {
            let at = text.find(word).unwrap();
            let r = hits.iter().find(|h| h.span.contains_byte(at)).unwrap().rect;
            assert_eq!(
                cues.at(r.x + r.w / 2., r.y + r.h / 2.),
                word.starts_with("04").then_some(target)
            );
        }
        let at = text.find("02:00").unwrap();
        let r = hits.iter().find(|h| h.span.contains_byte(at)).unwrap().rect;
        assert_eq!(cues.at(r.x + 2., r.y + 2.), Some(at));
        assert_eq!(cues.at(r.right() - 2., r.y + 2.), None);
        let label = text.find("02:04").unwrap();
        let r = hits
            .iter()
            .find(|h| h.span.contains_byte(label))
            .unwrap()
            .rect;
        assert_eq!(cues.at(r.right() - 2., r.y + 2.), Some(label));
        cues.layout(text, &[], &fonts);
        assert_eq!(cues.rects().count(), 0);
    }
}

//! Bidirectional mapping between document-space rectangles and raw Markdown byte spans.

use crate::fonts::{FontSet, quantize_em};
use crate::layout::LayoutElement;
use crate::math::MathEngine;
use crate::span::{DocRect, Span};
use crate::viewport::Viewport;

/// Kind of rendered content hit in document space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    Text,
    Math,
    Image,
}

/// A visible text, formula or picture region paired with its document-level byte span.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitEntry {
    pub rect: DocRect,
    pub span: Span,
    pub kind: HitKind,
}

/// Result of mapping a document-space selection rectangle back to Markdown source.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionMapping {
    pub spans: Vec<Span>,
    pub rects: Vec<DocRect>,
    pub union_rect: Option<DocRect>,
    pub text: String,
}

/// Compute the accurate document-space bounding box for a `Text` or `Math` layout element.
///
/// `y_offset` is the chunk translation offset (`Viewport::chunk_elements` returns this,
/// i.e. `prefix(chunk_idx)` because elements already include `top_margin`).
pub fn element_doc_rect(elem: &LayoutElement, y_offset: f32, fonts: &FontSet) -> Option<DocRect> {
    match elem {
        LayoutElement::Text {
            x,
            baseline_y,
            text,
            face,
            em_px,
            ..
        } => {
            if text.is_empty() {
                return None;
            }
            let (_, q_em) = quantize_em(*em_px);
            let (asc, desc) = fonts.line_ascent_descent(*face, q_em);
            let h = asc + desc;
            let w: f32 = fonts.run_width(text, *face, q_em);
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            Some(DocRect::new(*x, *baseline_y - asc + y_offset, w, h))
        }
        LayoutElement::Math {
            x,
            baseline_y,
            formula,
            ..
        } => {
            let h = formula.height_px + formula.depth_px;
            if formula.width_px <= 0.0 || h <= 0.0 {
                return None;
            }
            Some(DocRect::new(
                *x,
                *baseline_y - formula.height_px + y_offset,
                formula.width_px,
                h,
            ))
        }
        LayoutElement::Image { x, y, w, h, .. } => {
            if *w <= 0.0 || *h <= 0.0 {
                None
            } else {
                Some(DocRect::new(*x, *y + y_offset, *w, *h))
            }
        }
        LayoutElement::Rect { .. } | LayoutElement::HLine { .. } => None,
    }
}

/// Collect all document-space hit entries for a cached chunk.
///
/// Chunk-local element spans are shifted by `chunk_range.start` so returned `HitEntry::span`
/// values are valid UTF-8 byte ranges in `viewport.source()`.
pub fn collect_chunk_hits(viewport: &Viewport, chunk_idx: usize, fonts: &FontSet) -> Vec<HitEntry> {
    let Some(chunk_range) = viewport.chunk_ranges().get(chunk_idx) else {
        return Vec::new();
    };
    let Some((elements, dy)) = viewport.chunk_elements(chunk_idx) else {
        return Vec::new();
    };
    let base_byte = chunk_range.start;

    let mut out = Vec::new();
    for elem in elements {
        let (kind, local_span) = match elem {
            LayoutElement::Text { span, .. } => (HitKind::Text, *span),
            LayoutElement::Math { span, .. } => (HitKind::Math, *span),
            LayoutElement::Image { span, .. } => (HitKind::Image, *span),
            LayoutElement::Rect { .. } | LayoutElement::HLine { .. } => continue,
        };
        if local_span.is_empty() {
            continue;
        }
        let Some(rect) = element_doc_rect(elem, dy, fonts) else {
            continue;
        };
        out.push(HitEntry {
            rect,
            span: local_span.offset(base_byte),
            kind,
        });
    }
    out
}

/// Map a document-space rectangle back to the overlapping Markdown source spans and text.
///
/// Contiguous spans (or spans separated by at most 4 bytes of whitespace / inline Markdown
/// delimiters) are merged while genuinely non-contiguous gaps are preserved as separate spans.
pub fn rect_to_source(
    viewport: &mut Viewport,
    rect: DocRect,
    fonts: &FontSet,
    math: &mut MathEngine,
) -> SelectionMapping {
    let Some((first, last)) = viewport.ensure_chunks_for_doc_rect(rect, fonts, math) else {
        return SelectionMapping {
            spans: Vec::new(),
            rects: Vec::new(),
            union_rect: None,
            text: String::new(),
        };
    };

    let mut raw_spans = Vec::new();
    let mut rects = Vec::new();
    let mut union_rect: Option<DocRect> = None;

    for chunk_idx in first..last {
        for hit in collect_chunk_hits(viewport, chunk_idx, fonts) {
            if hit.rect.intersects(rect) {
                raw_spans.push(hit.span);
                rects.push(hit.rect);
                union_rect = Some(match union_rect {
                    Some(u) => u.union(hit.rect),
                    None => hit.rect,
                });
            }
        }
    }

    let source = viewport.source();
    let spans = merge_spans(source, raw_spans);
    let mut text = String::new();
    for (i, s) in spans.iter().enumerate() {
        if i > 0 {
            text.push('\n');
        }
        if let Some(slice) = source.get(s.as_range()) {
            text.push_str(slice);
        }
    }

    SelectionMapping {
        spans,
        rects,
        union_rect,
        text,
    }
}

/// Map a document-level byte `span` to all intersecting document-space element rectangles.
///
/// Only chunks overlapping `span` are lazily laid out.
pub fn source_to_rects(
    viewport: &mut Viewport,
    span: Span,
    fonts: &FontSet,
    math: &mut MathEngine,
) -> Vec<DocRect> {
    let Some((first, last)) = viewport.ensure_chunks_for_byte_range(span, fonts, math) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for chunk_idx in first..last {
        let Some((elements, dy)) = viewport.chunk_elements(chunk_idx) else {
            continue;
        };
        let Some(chunk_range) = viewport.chunk_ranges().get(chunk_idx) else {
            continue;
        };
        let base_byte = chunk_range.start;
        for elem in elements {
            match elem {
                LayoutElement::Text {
                    x,
                    baseline_y,
                    text,
                    face,
                    em_px,
                    span: local_span,
                    ..
                } => {
                    if local_span.is_empty() {
                        continue;
                    }
                    let doc_span = local_span.offset(base_byte);
                    if doc_span.intersects(span) {
                        if let Some(r) = crate::search::text_sub_rect(
                            text,
                            *x,
                            *baseline_y,
                            doc_span,
                            span,
                            *face,
                            *em_px,
                            dy,
                            fonts,
                        ) {
                            out.push(r);
                        }
                    }
                }
                LayoutElement::Math {
                    span: local_span, ..
                }
                | LayoutElement::Image {
                    span: local_span, ..
                } => {
                    if !local_span.is_empty() && local_span.offset(base_byte).intersects(span) {
                        if let Some(r) = element_doc_rect(elem, dy, fonts) {
                            out.push(r);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Return the top-most document-space Y coordinate matching `span`, if any.
pub fn source_to_scroll_y(
    viewport: &mut Viewport,
    span: Span,
    fonts: &FontSet,
    math: &mut MathEngine,
) -> Option<f32> {
    source_to_rects(viewport, span, fonts, math)
        .into_iter()
        .map(|r| r.y)
        .reduce(f32::min)
}

/// Collect all layout elements intersecting `rect`
/// together with each chunk's Y translation offset `dy`.
pub fn collect_elements_in_rect(
    viewport: &mut Viewport,
    rect: DocRect,
    fonts: &FontSet,
    math: &mut MathEngine,
) -> Vec<(LayoutElement, f32)> {
    let Some((first, last)) = viewport.ensure_chunks_for_doc_rect(rect, fonts, math) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for chunk_idx in first..last {
        let Some((elements, dy)) = viewport.chunk_elements(chunk_idx) else {
            continue;
        };
        for elem in elements {
            let elem_rect = match elem {
                LayoutElement::Rect { x, y, w, h, .. } => {
                    Some(DocRect::new(*x, *y + dy, *w, *h))
                }
                LayoutElement::HLine {
                    x, y, w, thickness, ..
                } => {
                    let h = (*thickness).max(1.0);
                    Some(DocRect::new(*x, *y - *thickness * 0.5 + dy, *w, h))
                }
                LayoutElement::Text { .. }
                | LayoutElement::Math { .. }
                | LayoutElement::Image { .. } => element_doc_rect(elem, dy, fonts),
            };
            if let Some(er) = elem_rect {
                if er.intersects(rect) {
                    out.push((elem.clone(), dy));
                }
            }
        }
    }
    out
}

fn merge_spans(source: &str, mut spans: Vec<Span>) -> Vec<Span> {
    spans.retain(|s| !s.is_empty());
    if spans.is_empty() {
        return spans;
    }
    spans.sort_by_key(|s| (s.start, s.end));

    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for cur in spans {
        if let Some(prev) = merged.last_mut() {
            if cur.start <= prev.end {
                *prev = prev.union(cur);
                continue;
            }
            let gap = cur.start - prev.end;
            if gap <= 4 {
                if let Some(between) = source.get(prev.end..cur.start) {
                    if between.chars().all(is_mergeable_gap_char) {
                        *prev = prev.union(cur);
                        continue;
                    }
                }
            }
        }
        merged.push(cur);
    }
    merged
}

#[inline]
fn is_mergeable_gap_char(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '*' | '_' | '`' | '$' | '\\' | '(' | ')' | '[' | ']')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_span(src: &str, needle: &str) -> Span {
        let start = src
            .find(needle)
            .unwrap_or_else(|| panic!("needle not found: {needle:?}"));
        Span::new(start, start + needle.len())
    }

    #[test]
    fn source_to_rects_and_back_for_english_cjk_and_math() {
        let src = "# Heading Title\n\nHello **world** with 中文内容 and $e^{i\\pi} + 1 = 0$ inline.\n\n$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$\n";
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let mut vp = Viewport::new(src, 1024, 1.0);

        for needle in ["Heading Title", "world", "中文内容", "$e^{i\\pi} + 1 = 0$"] {
            let target = find_span(src, needle);
            let rects = source_to_rects(&mut vp, target, &fonts, &mut math);
            assert!(!rects.is_empty(), "expected rects for {needle:?}");

            let scroll_y = source_to_scroll_y(&mut vp, target, &fonts, &mut math);
            assert!(scroll_y.is_some(), "expected scroll_y for {needle:?}");

            let mapped = rect_to_source(&mut vp, rects[0], &fonts, &mut math);
            assert!(
                !mapped.spans.is_empty() && !mapped.text.is_empty(),
                "expected non-empty reverse mapping for {needle:?}"
            );
            assert!(
                mapped.spans.iter().any(|s| s.intersects(target)),
                "expected mapped spans {:?} to intersect target {:?} for {needle:?}",
                mapped.spans,
                target
            );
        }
    }

    #[test]
    fn display_math_round_trip_and_elements_in_rect() {
        let src = "Before paragraph.\n\n$$\nE = mc^2\n$$\n\nAfter paragraph.\n";
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let mut vp = Viewport::new(src, 1024, 1.0);

        let math_span = find_span(src, "$$\nE = mc^2\n$$");
        let rects = source_to_rects(&mut vp, math_span, &fonts, &mut math);
        assert!(!rects.is_empty());

        let elems = collect_elements_in_rect(&mut vp, rects[0].expand(8.0), &fonts, &mut math);
        assert!(
            elems
                .iter()
                .any(|(e, _)| matches!(e, LayoutElement::Math { .. }))
        );
        assert!(
            elems
                .iter()
                .any(|(e, _)| matches!(e, LayoutElement::Rect { .. }))
        );
    }

    #[test]
    fn merge_spans_preserves_non_contiguous_gaps() {
        let src = "alpha **beta** gamma delta epsilon zeta";
        let s1 = find_span(src, "alpha");
        let s2 = find_span(src, "beta");
        let s3 = find_span(src, "epsilon");

        let merged = merge_spans(src, vec![s1, s2, s3]);
        assert_eq!(merged.len(), 2);
        assert_eq!(&src[merged[0].as_range()], "alpha **beta");
        assert_eq!(&src[merged[1].as_range()], "epsilon");
    }

    #[test]
    fn blockquote_and_code_block_spans_slice_valid_utf8() {
        let src = "> Quoted 中文 line\n\n```rust\nlet x = 1;\nlet y = 2;\n```\n";
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let mut vp = Viewport::new(src, 1024, 1.0);

        let quote_span = find_span(src, "Quoted 中文 line");
        let quote_rects = source_to_rects(&mut vp, quote_span, &fonts, &mut math);
        assert!(!quote_rects.is_empty());
        let quote_union = quote_rects.iter().copied().fold(DocRect::default(), |a, b| a.union(b));
        let mapped_quote = rect_to_source(&mut vp, quote_union, &fonts, &mut math);
        assert!(mapped_quote.text.contains("Quoted 中文 line"));

        let code_line = find_span(src, "let y = 2;");
        let code_rects = source_to_rects(&mut vp, code_line, &fonts, &mut math);
        assert!(!code_rects.is_empty());
        let code_union = code_rects
            .iter()
            .copied()
            .fold(DocRect::default(), |a, b| a.union(b));
        let mapped_code = rect_to_source(&mut vp, code_union, &fonts, &mut math);
        assert_eq!(mapped_code.text, "let y = 2;");
    }

    #[test]
    fn crlf_line_endings_keep_exact_spans() {
        let src = "# Title\r\n\r\nFirst line.\r\nSecond line.\r\n";
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let mut vp = Viewport::new(src, 1024, 1.0);

        let target = find_span(src, "Second line.");
        let rects = source_to_rects(&mut vp, target, &fonts, &mut math);
        assert!(!rects.is_empty());

        let union = rects.iter().copied().fold(DocRect::default(), |a, b| a.union(b));
        let mapped = rect_to_source(&mut vp, union, &fonts, &mut math);
        assert_eq!(mapped.text, "Second line.");
    }

    #[test]
    fn empty_inputs_return_empty_results() {
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let mut vp = Viewport::new("", 1024, 1.0);

        assert!(source_to_rects(&mut vp, Span::empty(), &fonts, &mut math).is_empty());
        assert!(source_to_scroll_y(&mut vp, Span::new(0, 5), &fonts, &mut math).is_none());
        let mapping = rect_to_source(&mut vp, DocRect::new(0.0, 0.0, 100.0, 100.0), &fonts, &mut math);
        assert!(mapping.spans.is_empty());
        assert!(mapping.rects.is_empty());
        assert!(mapping.union_rect.is_none());
        assert!(mapping.text.is_empty());
    }
}

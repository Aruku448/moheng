//! Lightweight, AST-free chunking and height estimation for very long Markdown documents.
//!
//! Splits source text on safe blank-line boundaries near [`TARGET_CHUNK_BYTES`] without
//! cutting fenced code blocks, `$$` display math blocks, tables, or lists. Oversized
//! plain paragraphs (larger than [`SOFT_SPLIT_THRESHOLD_BYTES`]) are soft-split near
//! [`TARGET_CHUNK_BYTES`], preferring sentence-ending boundaries and falling back to
//! Unicode grapheme cluster boundaries while respecting kinsoku punctuation rules and
//! protecting inline math, code spans, links, and autolinks.

use std::collections::HashSet;
use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::theme::Theme;

/// Target chunk size in UTF-8 bytes.
pub const TARGET_CHUNK_BYTES: usize = 4200;

/// Plain paragraphs exceeding this size (UTF-8 bytes) are soft-split near [`TARGET_CHUNK_BYTES`].
pub const SOFT_SPLIT_THRESHOLD_BYTES: usize = 8192;

/// Preferred search half-window around [`TARGET_CHUNK_BYTES`] when looking for a sentence end.
const SENTENCE_WINDOW_BYTES: usize = 1200;

/// Maximum remaining tail size kept unsplit to avoid tiny trailing chunks.
const SOFT_SPLIT_TAIL_LIMIT: usize = TARGET_CHUNK_BYTES + TARGET_CHUNK_BYTES / 2;

/// Splits `source` into contiguous, non-overlapping, gap-free UTF-8 byte ranges.
///
/// - An empty document returns `vec![0..0]`.
/// - A small document (`<= TARGET_CHUNK_BYTES`) returns `vec![0..source.len()]`.
/// - Larger documents are split near [`TARGET_CHUNK_BYTES`] only at safe blank-line
///   boundaries so fenced code blocks, `$$` math blocks, tables, lists, and paragraphs
///   are never cut in half.
pub fn split(source: &str) -> Vec<Range<usize>> {
    let total = source.len();
    if total <= TARGET_CHUNK_BYTES {
        return vec![0..total];
    }

    let safe_boundaries = collect_safe_boundaries(source);
    let coarse = if safe_boundaries.is_empty() {
        vec![0..total]
    } else {
        let mut ranges = Vec::with_capacity(total / TARGET_CHUNK_BYTES + 2);
        let mut chunk_start = 0usize;
        let mut idx = 0usize;

        while chunk_start < total {
            let remaining = total - chunk_start;
            if remaining <= TARGET_CHUNK_BYTES {
                ranges.push(chunk_start..total);
                break;
            }

            let target = chunk_start + TARGET_CHUNK_BYTES;
            let mut chosen: Option<usize> = None;

            while idx < safe_boundaries.len() && safe_boundaries[idx] <= chunk_start {
                idx += 1;
            }

            if idx >= safe_boundaries.len() {
                ranges.push(chunk_start..total);
                break;
            }

            // Advance to the first safe boundary at or after `target`, then pick whichever
            // of the boundary before `target` or at/after `target` is closer to `target`.
            while idx < safe_boundaries.len() && safe_boundaries[idx] < target {
                chosen = Some(safe_boundaries[idx]);
                idx += 1;
            }

            let split_at = match (chosen, safe_boundaries.get(idx).copied()) {
                (Some(before), Some(after)) => {
                    if after - target <= target - before {
                        idx += 1;
                        after
                    } else {
                        before
                    }
                }
                (Some(before), None) => before,
                (None, Some(after)) => {
                    idx += 1;
                    after
                }
                (None, None) => total,
            };

            debug_assert!(split_at > chunk_start && split_at <= total);
            debug_assert!(source.is_char_boundary(split_at));
            ranges.push(chunk_start..split_at);
            chunk_start = split_at;
        }

        if ranges.is_empty() {
            ranges.push(0..total);
        }

        ranges
    };

    if !coarse.iter().any(|r| r.len() > SOFT_SPLIT_THRESHOLD_BYTES) {
        return coarse;
    }

    let mut result = Vec::with_capacity(coarse.len());
    for range in coarse {
        if range.len() > SOFT_SPLIT_THRESHOLD_BYTES {
            let chunk = &source[range.clone()];
            if is_soft_splittable_paragraph(chunk) {
                soft_split_paragraph(chunk, range.start, &mut result);
                continue;
            }
        }
        result.push(range);
    }

    if result.is_empty() {
        result.push(0..total);
    }

    result
}

/// Roughly estimates the rendered height of a Markdown chunk (excluding paper margins)
/// using character and line counts without parsing an AST.
pub fn estimate(chunk: &str, width: u32, sf: f32) -> f32 {
    if chunk.is_empty() {
        return 0.0;
    }

    let sf = sf.max(0.5);
    let vw = width as f32;
    let desk_mx = (Theme::DESK_MARGIN_X * sf).min(vw * 0.04);
    let paper_w = (Theme::MAX_PAGE_WIDTH * sf).min((vw - desk_mx * 2.0).max(200.0 * sf));
    let pad_x = (Theme::PAGE_PADDING_X * sf).min(paper_w * 0.12);
    let content_w = (paper_w - pad_x * 2.0).max(120.0 * sf);

    let body_em = Theme::BASE_FONT_SIZE * sf;
    let body_line_h = body_em * Theme::LINE_HEIGHT_RATIO;
    let code_em = Theme::CODE_FONT_SIZE * sf;
    let code_line_h = code_em * Theme::CODE_LINE_HEIGHT_RATIO;

    let mut height = 0.0f32;
    let mut fence: Option<(u8, usize)> = None;
    let mut in_math = false;

    for raw_line in chunk.split('\n') {
        let line = raw_line.trim_end_matches('\r');

        if let Some((ch, min_len)) = fence {
            height += wrapped_lines(line, code_em, 0.6, content_w) * code_line_h;
            if is_fence_close(line, ch, min_len) {
                fence = None;
            }
            continue;
        }

        if in_math {
            height += body_line_h * 1.4;
            if line.contains("$$") {
                in_math = false;
            }
            continue;
        }

        if let Some(open) = parse_fence_open(line) {
            fence = Some(open);
            height += code_line_h * 1.2;
            continue;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            height += body_line_h * 0.55;
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("$$") {
            height += body_line_h * 1.6;
            if !rest.contains("$$") {
                in_math = true;
            }
            continue;
        }

        if is_atx_heading(line) {
            let lines = wrapped_lines(line, body_em * 1.25, 0.58, content_w);
            height += lines * body_line_h * 1.35 + body_line_h * 0.35;
            continue;
        }

        height += wrapped_lines(line, body_em, 0.55, content_w) * body_line_h;
    }

    height.max(0.0)
}

/// Collects byte offsets immediately after safe blank-line runs.
fn collect_safe_boundaries(source: &str) -> Vec<usize> {
    let total = source.len();
    let mut boundaries = Vec::new();
    let mut pos = 0usize;
    let mut fence: Option<(u8, usize)> = None;
    let mut in_math = false;
    let mut in_list = false;

    while pos < total {
        let (content, next_pos) = read_line(source, pos);

        if let Some((ch, min_len)) = fence {
            if is_fence_close(content, ch, min_len) {
                fence = None;
            }
            pos = next_pos;
            continue;
        }

        if in_math {
            if content.contains("$$") {
                in_math = false;
            }
            pos = next_pos;
            continue;
        }

        if is_blank(content) {
            // Consume the entire contiguous run of blank lines as one boundary candidate.
            let mut run_end = next_pos;
            while run_end < total {
                let (ahead, ahead_end) = read_line(source, run_end);
                if is_blank(ahead) {
                    run_end = ahead_end;
                } else {
                    break;
                }
            }

            if run_end < total {
                let (next_content, _) = read_line(source, run_end);
                let inside_loose_list =
                    in_list && (is_list_item(next_content) || is_indented(next_content));
                if !inside_loose_list {
                    boundaries.push(run_end);
                    in_list = false;
                }
            }

            pos = run_end;
            continue;
        }

        if let Some(open) = parse_fence_open(content) {
            fence = Some(open);
            in_list = false;
            pos = next_pos;
            continue;
        }

        let trimmed = content.trim();
        if let Some(rest) = trimmed.strip_prefix("$$") {
            if !rest.contains("$$") {
                in_math = true;
            }
            in_list = false;
            pos = next_pos;
            continue;
        }

        if is_list_item(content) {
            in_list = true;
        } else if in_list && is_indented(content) {
            // Still inside a list item continuation.
        } else {
            in_list = false;
        }

        pos = next_pos;
    }

    boundaries
}

/// Returns true when a coarse chunk is a plain paragraph (possibly with soft line
/// breaks and trailing blank lines) that is safe to soft-split.
///
/// Protects fenced code blocks, `$$` display math blocks, tables, lists, headings,
/// blockquotes, thematic breaks, and indented code blocks.
fn is_soft_splittable_paragraph(chunk: &str) -> bool {
    let total = chunk.len();
    let mut pos = 0usize;
    let mut seen_content = false;
    let mut seen_trailing_blank = false;

    while pos < total {
        let (line, next_pos) = read_line(chunk, pos);
        if is_blank(line) {
            if seen_content {
                seen_trailing_blank = true;
            }
            pos = next_pos;
            continue;
        }

        if seen_trailing_blank {
            return false;
        }
        seen_content = true;

        if parse_fence_open(line).is_some()
            || is_indented_code(line)
            || is_list_item(line)
            || is_atx_heading(line)
        {
            return false;
        }

        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.starts_with("$$")
            || trimmed.starts_with('|')
            || trimmed.starts_with('>')
            || is_thematic_break(trimmed)
        {
            return false;
        }

        pos = next_pos;
    }

    seen_content
}

#[inline]
fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[inline]
fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// Scans `text[scan_lo..scan_hi]` for the closest safe sentence-ending boundary in
/// `[win_start, win_end]` and the closest safe grapheme boundary overall.
#[allow(clippy::too_many_arguments)]
fn scan_window_candidates(
    text: &str,
    scan_lo: usize,
    scan_hi: usize,
    chunk_start: usize,
    target: usize,
    win_start: usize,
    win_end: usize,
    protected: &[Range<usize>],
) -> (Option<usize>, Option<usize>) {
    if scan_lo >= scan_hi {
        return (None, None);
    }
    let mut span_idx = protected.partition_point(|r| r.end <= scan_lo);
    let mut best_sentence: Option<usize> = None;
    let mut best_grapheme: Option<usize> = None;
    let mut prev_grapheme: Option<&str> = None;
    let mut just_saw_sentence_end = false;

    for (rel_pos, next_g) in text[scan_lo..scan_hi].grapheme_indices(true) {
        let pos = scan_lo + rel_pos;
        let Some(prev_g) = prev_grapheme else {
            prev_grapheme = Some(next_g);
            continue;
        };

        if is_sentence_end_punct(prev_g, next_g) {
            just_saw_sentence_end = true;
        } else if !is_closing_punct(prev_g) {
            just_saw_sentence_end = false;
        }

        prev_grapheme = Some(next_g);

        if pos <= chunk_start || pos >= text.len() {
            continue;
        }

        while span_idx < protected.len() && protected[span_idx].end <= pos {
            span_idx += 1;
        }
        let in_protected = span_idx < protected.len()
            && protected[span_idx].start < pos
            && pos < protected[span_idx].end;
        if in_protected || is_line_end_forbidden(prev_g) || is_line_start_forbidden(next_g) {
            continue;
        }

        if just_saw_sentence_end && pos >= win_start && pos <= win_end {
            let better = match best_sentence {
                None => true,
                Some(cur) => pos.abs_diff(target) <= cur.abs_diff(target),
            };
            if better {
                best_sentence = Some(pos);
            }
        }

        let better_g = match best_grapheme {
            None => true,
            Some(cur) => pos.abs_diff(target) <= cur.abs_diff(target),
        };
        if better_g {
            best_grapheme = Some(pos);
        }
    }

    (best_sentence, best_grapheme)
}

/// Soft-splits an oversized plain paragraph near [`TARGET_CHUNK_BYTES`] by scanning only
/// local UTF-8 windows around each target split offset.
///
/// Prefers sentence-ending boundaries within `±SENTENCE_WINDOW_BYTES` of the target,
/// falls back to the nearest safe grapheme boundary, respects Chinese/ASCII kinsoku
/// rules, and never cuts inside protected inline spans.
fn soft_split_paragraph(text: &str, base_offset: usize, out: &mut Vec<Range<usize>>) {
    let total = text.len();
    if total <= SOFT_SPLIT_THRESHOLD_BYTES {
        out.push(base_offset..base_offset + total);
        return;
    }

    const FAST_HALF_WINDOW: usize = 384;
    const CONTEXT_PAD: usize = 32;

    let protected = collect_protected_spans(text);
    let mut chunk_start = 0usize;

    while total - chunk_start > SOFT_SPLIT_TAIL_LIMIT {
        let target = chunk_start + TARGET_CHUNK_BYTES;
        let win_start = target.saturating_sub(SENTENCE_WINDOW_BYTES).max(chunk_start);
        let win_end = (target + SENTENCE_WINDOW_BYTES).min(total);

        // Fast path: any sentence end within ±FAST_HALF_WINDOW is strictly closer to `target`
        // than any sentence end outside it, so we avoid scanning the full ±SENTENCE_WINDOW_BYTES.
        let fast_lo = target.saturating_sub(FAST_HALF_WINDOW).max(win_start);
        let fast_hi = (target + FAST_HALF_WINDOW).min(win_end);
        let scan_lo = floor_char_boundary(text, fast_lo.saturating_sub(CONTEXT_PAD).max(chunk_start));
        let scan_hi = ceil_char_boundary(text, (fast_hi + CONTEXT_PAD).min(total));

        let (mut best_sentence, mut best_grapheme) = scan_window_candidates(
            text, scan_lo, scan_hi, chunk_start, target, fast_lo, fast_hi, &protected,
        );

        if best_sentence.is_none() && (fast_lo > win_start || fast_hi < win_end) {
            let full_lo =
                floor_char_boundary(text, win_start.saturating_sub(CONTEXT_PAD).max(chunk_start));
            let full_hi = ceil_char_boundary(text, (win_end + CONTEXT_PAD).min(total));
            let (s, g) = scan_window_candidates(
                text, full_lo, full_hi, chunk_start, target, win_start, win_end, &protected,
            );
            best_sentence = s;
            if let Some(g_pos) = g {
                best_grapheme = match best_grapheme {
                    Some(cur) if cur.abs_diff(target) <= g_pos.abs_diff(target) => Some(cur),
                    _ => Some(g_pos),
                };
            }
        }

        let split_at = if let Some(s) = best_sentence {
            Some(s)
        } else if let Some(g) = best_grapheme {
            Some(g)
        } else {
            // Fallback when a giant protected span or kinsoku run covers the entire window:
            // check just before the left edge (down to chunk_start) and right after any covering span.
            let mut candidate: Option<usize> = None;
            let left_hi = ceil_char_boundary(text, (win_start + CONTEXT_PAD).min(total));
            if left_hi > chunk_start {
                let (_, g_left) = scan_window_candidates(
                    text,
                    chunk_start,
                    left_hi,
                    chunk_start,
                    target,
                    win_start,
                    win_end,
                    &protected,
                );
                candidate = g_left;
            }
            // Jump past any protected span covering `win_end` to find the first safe right boundary.
            let mut right_start = win_end;
            let idx = protected.partition_point(|r| r.end <= right_start);
            if idx < protected.len()
                && protected[idx].start < right_start
                && right_start < protected[idx].end
            {
                right_start = protected[idx].end;
            }
            if right_start < total {
                let r_lo =
                    floor_char_boundary(text, right_start.saturating_sub(CONTEXT_PAD).max(chunk_start));
                let mut span_idx = protected.partition_point(|r| r.end <= r_lo);
                let mut prev_g: Option<&str> = None;
                for (rel_pos, next_g) in text[r_lo..total].grapheme_indices(true) {
                    let pos = r_lo + rel_pos;
                    let Some(pg) = prev_g else {
                        prev_g = Some(next_g);
                        continue;
                    };
                    prev_g = Some(next_g);
                    if pos <= chunk_start || pos < right_start {
                        continue;
                    }
                    while span_idx < protected.len() && protected[span_idx].end <= pos {
                        span_idx += 1;
                    }
                    let in_prot = span_idx < protected.len()
                        && protected[span_idx].start < pos
                        && pos < protected[span_idx].end;
                    if !in_prot && !is_line_end_forbidden(pg) && !is_line_start_forbidden(next_g) {
                        candidate = match candidate {
                            Some(cur) if cur.abs_diff(target) <= pos.abs_diff(target) => Some(cur),
                            _ => Some(pos),
                        };
                        break;
                    }
                }
            }
            candidate
        };

        match split_at {
            Some(pos) if pos > chunk_start && pos < total => {
                debug_assert!(text.is_char_boundary(pos));
                out.push(base_offset + chunk_start..base_offset + pos);
                chunk_start = pos;
            }
            _ => break,
        }
    }

    if chunk_start < total {
        out.push(base_offset + chunk_start..base_offset + total);
    }
}

/// Collects sorted, merged byte ranges for inline spans that must not be split:
/// code spans (`` `...` ``), inline/display math (`$...$` / `$$...$$`),
/// links/images (`[...](...)` / `[...][...]`), and autolinks (`<https://...>`).
///
/// Runs in O(n) forward time with guards against unmatched delimiters.
fn collect_protected_spans(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut spans: Vec<Range<usize>> = Vec::new();
    let mut bracket_stack: Vec<usize> = Vec::new();
    let mut failed_backtick_lens: HashSet<usize> = HashSet::new();

    let mut has_single_dollar = bytes.contains(&b'$');
    let mut has_double_dollar = has_single_dollar;
    let last_backtick = bytes.iter().rposition(|&b| b == b'`');
    let last_gt = bytes.iter().rposition(|&b| b == b'>');

    let mut i = 0usize;
    while i < len {
        let b = bytes[i];

        // Backslash escape outside code spans.
        if b == b'\\' && i + 1 < len {
            let next_char_len = text[i + 1..].chars().next().map_or(1, char::len_utf8);
            i += 1 + next_char_len;
            continue;
        }

        // Inline code span: `...`, ``...``, etc.
        if b == b'`' {
            let start = i;
            let mut ticks = 0usize;
            while i < len && bytes[i] == b'`' {
                ticks += 1;
                i += 1;
            }
            if let Some(last) = last_backtick {
                if i <= last && !failed_backtick_lens.contains(&ticks) {
                    if let Some(end) = find_closing_backticks(bytes, i, ticks) {
                        spans.push(start..end);
                        i = end;
                    } else {
                        failed_backtick_lens.insert(ticks);
                    }
                }
            }
            continue;
        }

        // Inline math ($...$) or inline display math ($$...$$).
        if b == b'$' {
            let start = i;
            if i + 1 < len && bytes[i + 1] == b'$' {
                i += 2;
                if has_double_dollar {
                    if let Some(end) = find_closing_double_dollar(bytes, i) {
                        spans.push(start..end);
                        i = end;
                    } else {
                        has_double_dollar = false;
                    }
                }
            } else {
                i += 1;
                if has_single_dollar {
                    if let Some(end) = find_closing_single_dollar(bytes, i) {
                        spans.push(start..end);
                        i = end;
                    } else {
                        has_single_dollar = false;
                    }
                }
            }
            continue;
        }

        // Autolinks: <http://...>, <https://...>, <ftp://...>, <mailto:...>
        if b == b'<' {
            if let Some(last) = last_gt {
                if i < last {
                    if let Some(end) = match_autolink(bytes, i) {
                        spans.push(i..end);
                        i = end;
                        continue;
                    }
                }
            }
        }

        // Link / image opener.
        if b == b'[' {
            bracket_stack.push(i);
            i += 1;
            continue;
        }

        // Link / image closer.
        if b == b']' {
            if let Some(start) = bracket_stack.pop() {
                if i + 1 < len && bytes[i + 1] == b'(' {
                    if let Some(end) = find_closing_link_paren(bytes, i + 2) {
                        spans.push(start..end);
                        i = end;
                        continue;
                    }
                } else if i + 1 < len && bytes[i + 1] == b'[' {
                    if let Some(end) = find_closing_ref_bracket(bytes, i + 2) {
                        spans.push(start..end);
                        i = end;
                        continue;
                    }
                }
            }
            i += 1;
            continue;
        }

        i += 1;
    }

    if spans.len() > 1 {
        spans.sort_unstable_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(spans.len());
        for span in spans {
            if let Some(last) = merged.last_mut() {
                if span.start <= last.end {
                    if span.end > last.end {
                        last.end = span.end;
                    }
                    continue;
                }
            }
            merged.push(span);
        }
        return merged;
    }

    spans
}

fn find_closing_backticks(bytes: &[u8], mut i: usize, target_len: usize) -> Option<usize> {
    let len = bytes.len();
    while i < len {
        if bytes[i] == b'`' {
            let mut count = 0usize;
            while i < len && bytes[i] == b'`' {
                count += 1;
                i += 1;
            }
            if count == target_len {
                return Some(i);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn find_closing_single_dollar(bytes: &[u8], mut i: usize) -> Option<usize> {
    let len = bytes.len();
    while i < len {
        let b = bytes[i];
        if b == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        if b == b'$' {
            // Skip `$$` runs while looking for a closing single `$`.
            if i + 1 < len && bytes[i + 1] == b'$' {
                while i < len && bytes[i] == b'$' {
                    i += 1;
                }
                continue;
            }
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

fn find_closing_double_dollar(bytes: &[u8], mut i: usize) -> Option<usize> {
    let len = bytes.len();
    while i + 1 < len {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == b'$' && bytes[i + 1] == b'$' {
            return Some(i + 2);
        }
        i += 1;
    }
    None
}

fn match_autolink(bytes: &[u8], start: usize) -> Option<usize> {
    let rest = &bytes[start + 1..];
    let has_scheme = rest.starts_with(b"https://")
        || rest.starts_with(b"http://")
        || rest.starts_with(b"ftp://")
        || rest.starts_with(b"mailto:");
    if !has_scheme {
        return None;
    }

    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'>' {
            return Some(i + 1);
        }
        if b.is_ascii_whitespace() || b == b'<' {
            return None;
        }
        i += 1;
    }
    None
}

fn find_closing_link_paren(bytes: &[u8], mut i: usize) -> Option<usize> {
    let len = bytes.len();
    let mut depth = 1usize;
    while i < len {
        let b = bytes[i];
        if b == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        } else if b.is_ascii_whitespace() {
            return None;
        }
        i += 1;
    }
    None
}

fn find_closing_ref_bracket(bytes: &[u8], mut i: usize) -> Option<usize> {
    let len = bytes.len();
    while i < len {
        let b = bytes[i];
        if b == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        if b == b']' {
            return Some(i + 1);
        }
        if b == b'[' || b == b'\n' || b == b'\r' {
            return None;
        }
        i += 1;
    }
    None
}

#[inline]
fn is_line_start_forbidden(grapheme: &str) -> bool {
    if grapheme == "\r\n" {
        return true;
    }
    let mut chars = grapheme.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }
    matches!(
        ch,
        '。' | '，'
            | '、'
            | '；'
            | '：'
            | '？'
            | '！'
            | '．'
            | '）'
            | '】'
            | '》'
            | '」'
            | '』'
            | '〕'
            | '〉'
            | '｝'
            | '］'
            | '”'
            | '’'
            | '·'
            | '—'
            | '…'
            | '～'
            | 'ー'
            | '々'
            | '〃'
            | '％'
            | '‰'
            | '.'
            | ','
            | ';'
            | ':'
            | '?'
            | '!'
            | ')'
            | ']'
            | '}'
            | '>'
            | '%'
            | '~'
            | '\n'
            | '\r'
    )
}

#[inline]
fn is_line_end_forbidden(grapheme: &str) -> bool {
    let mut chars = grapheme.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }
    matches!(
        ch,
        '（' | '【'
            | '《'
            | '「'
            | '『'
            | '〔'
            | '〈'
            | '｛'
            | '［'
            | '“'
            | '‘'
            | '('
            | '['
            | '{'
            | '<'
            | '¥'
            | '￥'
            | '$'
    )
}

#[inline]
fn is_sentence_end_punct(prev_g: &str, next_g: &str) -> bool {
    let mut chars = prev_g.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }
    match ch {
        '。' | '！' | '？' | '；' | '!' | '?' | ';' => true,
        '.' => next_g
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_whitespace() || b >= 0x80),
        _ => false,
    }
}

#[inline]
fn is_closing_punct(grapheme: &str) -> bool {
    let mut chars = grapheme.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }
    matches!(
        ch,
        '”' | '’'
            | '）'
            | '】'
            | '》'
            | '」'
            | '』'
            | '〕'
            | '〉'
            | '｝'
            | '］'
            | ')'
            | ']'
            | '}'
            | '"'
            | '\''
    )
}

#[inline]
fn is_indented_code(line: &str) -> bool {
    line.starts_with('\t') || line.starts_with("    ")
}

fn is_thematic_break(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let ch = bytes[0];
    if !matches!(ch, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for &b in bytes {
        if b == ch {
            count += 1;
        } else if !matches!(b, b' ' | b'\t') {
            return false;
        }
    }
    count >= 3
}

/// Reads a single line starting at `pos`, returning `(content_without_eol, next_pos)`.
#[inline]
fn read_line(source: &str, pos: usize) -> (&str, usize) {
    let rest = &source[pos..];
    match rest.find('\n') {
        Some(rel) => {
            let line = &rest[..rel];
            let content = line.strip_suffix('\r').unwrap_or(line);
            (content, pos + rel + 1)
        }
        None => {
            let content = rest.strip_suffix('\r').unwrap_or(rest);
            (content, source.len())
        }
    }
}

#[inline]
fn is_blank(line: &str) -> bool {
    line.bytes().all(|b| b == b' ' || b == b'\t')
}

#[inline]
fn is_indented(line: &str) -> bool {
    line.starts_with('\t') || line.starts_with("  ")
}

/// Parses an opening fenced code block marker (`` ``` `` or `~~~`, up to 3 leading spaces).
fn parse_fence_open(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i] == b' ' && i < 3 {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }

    let marker = bytes[i];
    if marker != b'`' && marker != b'~' {
        return None;
    }

    let start = i;
    while i < bytes.len() && bytes[i] == marker {
        i += 1;
    }
    let count = i - start;
    if count < 3 {
        return None;
    }

    // Per CommonMark, backtick fence info strings may not contain backticks.
    if marker == b'`' && bytes[i..].contains(&b'`') {
        return None;
    }

    Some((marker, count))
}

/// Returns true if `line` closes a fenced code block started with `(marker, min_len)`.
fn is_fence_close(line: &str, marker: u8, min_len: usize) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i] == b' ' && i < 3 {
        i += 1;
    }

    let start = i;
    while i < bytes.len() && bytes[i] == marker {
        i += 1;
    }
    if i - start < min_len {
        return false;
    }

    bytes[i..].iter().all(|&b| b == b' ' || b == b'\t')
}

/// Returns true if `line` begins an unordered (`-`, `*`, `+`) or ordered (`1.`, `1)`) list item.
fn is_list_item(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return false;
    }

    if matches!(bytes[0], b'-' | b'*' | b'+') {
        return bytes.len() == 1 || matches!(bytes[1], b' ' | b'\t');
    }

    let mut digits = 0usize;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() && digits < 9 {
        digits += 1;
    }
    if digits > 0 && digits < bytes.len() && matches!(bytes[digits], b'.' | b')') {
        let after = digits + 1;
        return after == bytes.len() || matches!(bytes[after], b' ' | b'\t');
    }

    false
}

/// Returns true if `line` looks like an ATX heading (`#`..`######` followed by whitespace or EOL).
fn is_atx_heading(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i] == b' ' && i < 3 {
        i += 1;
    }

    let start = i;
    while i < bytes.len() && bytes[i] == b'#' && i - start < 6 {
        i += 1;
    }
    let hashes = i - start;
    hashes > 0 && (i == bytes.len() || matches!(bytes[i], b' ' | b'\t'))
}

/// Estimates how many wrapped visual lines a single source line occupies.
#[inline]
fn wrapped_lines(line: &str, em_px: f32, ascii_ratio: f32, content_w: f32) -> f32 {
    let mut units = 0.0f32;
    for ch in line.chars() {
        units += if ch == '\t' {
            ascii_ratio * 4.0
        } else if ch.is_ascii() {
            ascii_ratio
        } else {
            1.0
        };
    }

    let px = units * em_px;
    (px / content_w).ceil().max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_contiguous_coverage(source: &str, ranges: &[Range<usize>]) {
        assert!(
            !ranges.is_empty(),
            "split must always return at least one range"
        );
        assert_eq!(ranges[0].start, 0, "first range must start at 0");
        assert_eq!(
            ranges.last().unwrap().end,
            source.len(),
            "last range must end at source.len()"
        );

        let mut prev_end = 0usize;
        for r in ranges {
            assert_eq!(r.start, prev_end, "ranges must be contiguous without gaps");
            assert!(r.start <= r.end, "range start must not exceed end");
            assert!(
                source.is_char_boundary(r.start),
                "start must be UTF-8 boundary"
            );
            assert!(source.is_char_boundary(r.end), "end must be UTF-8 boundary");
            prev_end = r.end;
        }
    }

    #[test]
    fn empty_document_returns_single_empty_range() {
        let ranges = split("");
        assert_eq!(ranges, vec![0..0]);
        assert_contiguous_coverage("", &ranges);
    }

    #[test]
    fn small_document_returns_single_range() {
        let doc = "# 标题\n\n这是一段简短的测试文字。";
        let ranges = split(doc);
        assert_eq!(ranges, vec![0..doc.len()]);
        assert_contiguous_coverage(doc, &ranges);
    }

    #[test]
    fn splits_long_document_at_blank_lines_with_utf8() {
        let para = "墨衡阅读器支持中文排版的禁则处理与行内公式渲染，这是一段用于测试分块边界的自然段落。\n\n";
        let doc = para.repeat(120);
        let ranges = split(&doc);
        assert!(ranges.len() >= 2, "expected multiple chunks for long doc");
        assert_contiguous_coverage(&doc, &ranges);

        for r in &ranges[..ranges.len() - 1] {
            let chunk = &doc[r.clone()];
            assert!(
                chunk.ends_with("\n\n"),
                "non-final chunk should end at blank line"
            );
        }
    }

    #[test]
    fn does_not_split_inside_fenced_code_block() {
        let mut doc = String::new();
        doc.push_str(&"前置段落内容，用于填满第一块的空间。\n\n".repeat(10));
        doc.push_str("```rust\n");
        for i in 0..250 {
            doc.push_str(&format!("let value_{i} = {i};\n\n"));
        }
        doc.push_str("```\n\n结尾段落。\n");

        let ranges = split(&doc);
        assert_contiguous_coverage(&doc, &ranges);

        for r in &ranges {
            let chunk = &doc[r.clone()];
            let fence_count = chunk
                .lines()
                .filter(|l| l.trim_start().starts_with("```"))
                .count();
            assert_eq!(
                fence_count % 2,
                0,
                "fenced code block must not be cut across chunks"
            );
        }
    }

    #[test]
    fn does_not_split_inside_tilde_fence() {
        let mut doc = String::new();
        doc.push_str("~~~python\n");
        for i in 0..250 {
            doc.push_str(&format!("def f{i}():\n    return {i}\n\n"));
        }
        doc.push_str("~~~\n\nAfter fence.\n");

        let ranges = split(&doc);
        assert_contiguous_coverage(&doc, &ranges);

        for r in &ranges {
            let chunk = &doc[r.clone()];
            let count = chunk
                .lines()
                .filter(|l| l.trim_start().starts_with("~~~"))
                .count();
            assert_eq!(count % 2, 0, "tilde fenced block must stay intact");
        }
    }

    #[test]
    fn does_not_split_inside_display_math_block() {
        let mut doc = String::new();
        doc.push_str("Intro paragraph.\n\n$$\n");
        for i in 0..250 {
            doc.push_str(&format!("x_{i} = \\frac{{a_{i}}}{{b_{i}}}\n\n"));
        }
        doc.push_str("$$\n\nOutro paragraph.\n");

        let ranges = split(&doc);
        assert_contiguous_coverage(&doc, &ranges);

        for r in &ranges {
            let chunk = &doc[r.clone()];
            let count = chunk.lines().filter(|l| l.trim() == "$$").count();
            assert_eq!(count % 2, 0, "display math block must stay intact");
        }
    }

    #[test]
    fn single_line_display_math_does_not_trap_subsequent_splits() {
        let mut doc = String::new();
        doc.push_str("$$E = mc^2$$\n\n");
        doc.push_str(&"A normal paragraph line for chunk splitting tests.\n\n".repeat(160));

        let ranges = split(&doc);
        assert!(ranges.len() >= 2);
        assert_contiguous_coverage(&doc, &ranges);
    }

    #[test]
    fn does_not_split_inside_table() {
        let mut doc = String::new();
        doc.push_str("| 列一 | 列二 | 列三 |\n| --- | --- | --- |\n");
        for i in 0..220 {
            doc.push_str(&format!("| 行{i}A | 行{i}B | 行{i}C |\n"));
        }
        doc.push_str("\n表格结束后的段落。\n");

        let ranges = split(&doc);
        assert_contiguous_coverage(&doc, &ranges);
        assert_eq!(ranges.len(), 2, "table should stay intact in one chunk");
        assert!(doc[ranges[0].clone()].contains("| --- |"));
        assert!(!doc[ranges[1].clone()].contains('|'));
    }

    #[test]
    fn does_not_split_inside_loose_list() {
        let mut doc = String::new();
        for i in 0..160 {
            doc.push_str(&format!(
                "- 列表项 {i}：这里包含一段较长的描述文字用于超过目标字节数。\n\n  缩进续行内容 {i}。\n\n"
            ));
        }
        doc.push_str("列表结束后的普通段落。\n");

        let ranges = split(&doc);
        assert_contiguous_coverage(&doc, &ranges);
        assert_eq!(ranges.len(), 2, "loose list should stay intact");
        assert!(doc[ranges[1].clone()].starts_with("列表结束后的普通段落。"));
    }

    #[test]
    fn soft_splits_single_huge_paragraph_at_sentence_end() {
        let doc = "这是一个没有空行的超长段落。".repeat(300);
        let ranges = split(&doc);
        assert!(ranges.len() >= 2, "huge paragraph should be soft-split");
        assert_contiguous_coverage(&doc, &ranges);

        for r in &ranges[..ranges.len() - 1] {
            let chunk = &doc[r.clone()];
            assert!(
                chunk.ends_with('。'),
                "non-final soft chunk should prefer splitting at sentence end"
            );
            assert!(
                chunk.len() <= SOFT_SPLIT_THRESHOLD_BYTES,
                "soft chunk should stay near TARGET_CHUNK_BYTES, got {}",
                chunk.len()
            );
        }
    }

    #[test]
    fn soft_splits_long_paragraph_at_grapheme_boundary_without_sentence_end() {
        // Contains combining marks and ZWJ emoji clusters, with no sentence punctuation.
        let unit = "中e\u{0301}文👨‍👩‍👧‍👦字";
        let doc = unit.repeat(600);
        let ranges = split(&doc);
        assert!(ranges.len() >= 2);
        assert_contiguous_coverage(&doc, &ranges);

        let grapheme_boundaries: std::collections::HashSet<usize> = doc
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(doc.len()))
            .collect();

        for r in &ranges {
            assert!(
                grapheme_boundaries.contains(&r.start),
                "split start {} must be a Unicode grapheme boundary",
                r.start
            );
            assert!(
                grapheme_boundaries.contains(&r.end),
                "split end {} must be a Unicode grapheme boundary",
                r.end
            );
        }
    }

    #[test]
    fn soft_split_respects_kinsoku_punctuation() {
        let doc = "中文排版的禁则处理（包括避头和避尾标点），不会把“引号”或句末标点错误地切分到下一行开头。".repeat(160);
        let ranges = split(&doc);
        assert!(ranges.len() >= 2);
        assert_contiguous_coverage(&doc, &ranges);

        for pair in ranges.windows(2) {
            let left = &doc[pair[0].clone()];
            let right = &doc[pair[1].clone()];
            let prev_g = left.graphemes(true).last().unwrap();
            let next_g = right.graphemes(true).next().unwrap();
            assert!(
                !is_line_end_forbidden(prev_g),
                "chunk must not end with line-end-forbidden punctuation: {prev_g:?}"
            );
            assert!(
                !is_line_start_forbidden(next_g),
                "next chunk must not start with line-start-forbidden punctuation: {next_g:?}"
            );
        }
    }

    #[test]
    fn soft_split_keeps_sentence_closing_quote_together() {
        let doc = "“这是一段用于测试句末引号跟随切分的长段落文字。”".repeat(220);
        let ranges = split(&doc);
        assert!(ranges.len() >= 2);
        assert_contiguous_coverage(&doc, &ranges);

        for r in &ranges[..ranges.len() - 1] {
            let chunk = &doc[r.clone()];
            assert!(
                chunk.ends_with("。”"),
                "sentence-end split should stay after closing quote"
            );
        }
    }

    #[test]
    fn soft_split_protects_inline_math_code_and_links() {
        let prefix = "普通前置文字".repeat(220);
        let suffix = "普通后置文字".repeat(400);

        let spans = [
            format!("${}$", "a_i + b_i + ".repeat(150)),
            format!("`{}`", "let x = foo(bar); ".repeat(100)),
            format!(
                "[{}](https://example.com/{})",
                "链接文字".repeat(120),
                "a_(b)/".repeat(60)
            ),
            format!("$${}$$", "\\frac{x}{y} + ".repeat(120)),
        ];

        for span in spans {
            let mut doc = String::new();
            doc.push_str(&prefix);
            let span_start = doc.len();
            doc.push_str(&span);
            let span_end = doc.len();
            doc.push_str(&suffix);

            let ranges = split(&doc);
            assert_contiguous_coverage(&doc, &ranges);
            assert!(
                ranges.len() >= 2,
                "expected soft split around protected span"
            );
            assert!(
                ranges
                    .iter()
                    .any(|r| r.start <= span_start && span_end <= r.end),
                "protected span {span_start}..{span_end} must stay intact in one chunk, got ranges: {ranges:?}"
            );
        }
    }

    #[test]
    fn soft_split_million_bytes_no_blank_lines() {
        let sentence = "墨衡超大无空行段落线性分块测试。";
        let repeat = 1_000_000 / sentence.len() + 1;
        let doc = sentence.repeat(repeat);
        assert!(doc.len() >= 1_000_000);

        let ranges = split(&doc);
        assert_contiguous_coverage(&doc, &ranges);
        assert!(
            ranges.len() > 150 && ranges.len() < 400,
            "expected roughly ~238 chunks for ~1MB doc, got {}",
            ranges.len()
        );
    }

    #[test]
    fn handles_crlf_line_endings() {
        let para = "Windows 换行测试段落，包含多字节中文字符。\r\n\r\n";
        let doc = para.repeat(180);
        let ranges = split(&doc);
        assert!(ranges.len() >= 2);
        assert_contiguous_coverage(&doc, &ranges);
    }

    #[test]
    fn estimate_scales_with_length_scale_and_width() {
        assert_eq!(estimate("", 1200, 1.0), 0.0);

        let short = "短文本";
        let long =
            "这是一段用于估算高度的较长中文文本，宽度变窄时会自动折行，从而增加总高度。".repeat(20);

        let h_short = estimate(short, 1000, 1.0);
        let h_long = estimate(&long, 1000, 1.0);
        assert!(h_short > 0.0);
        assert!(h_long > h_short);

        let h_narrow = estimate(&long, 420, 1.0);
        assert!(
            h_narrow > h_long,
            "narrower viewport should wrap more and estimate taller"
        );

        let h_hidpi = estimate(&long, 1000, 2.0);
        assert!(
            h_hidpi > h_long,
            "higher scale factor should estimate taller"
        );
    }
}

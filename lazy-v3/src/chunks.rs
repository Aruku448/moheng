//! Lightweight, AST-free chunking and height estimation for very long Markdown documents.
//!
//! Splits source text on safe blank-line boundaries near [`TARGET_CHUNK_BYTES`] without
//! cutting fenced code blocks, `$$` display math blocks, tables, lists, or paragraphs.

use std::ops::Range;

use crate::theme::Theme;

/// Target chunk size in UTF-8 bytes.
pub const TARGET_CHUNK_BYTES: usize = 4200;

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
    if safe_boundaries.is_empty() {
        return vec![0..total];
    }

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
    fn does_not_split_single_huge_paragraph() {
        let doc = "这是一个没有空行的超长段落。".repeat(300);
        let ranges = split(&doc);
        assert_eq!(ranges, vec![0..doc.len()]);
        assert_contiguous_coverage(&doc, &ranges);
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

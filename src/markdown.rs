//! Focused Markdown AST parser with inline & display LaTeX math support.

mod references;

use crate::span::Span;
pub(crate) use references::References;

#[derive(Debug, Clone)]
pub struct Document {
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        span: Span,
    },
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    DisplayMath {
        latex: String,
        span: Span,
    },
    CodeBlock {
        lang: String,
        code: String,
        span: Span,
        line_spans: Vec<Span>,
    },
    BlockQuote {
        blocks: Vec<Block>,
        span: Span,
    },
    ListItem {
        depth: usize,
        marker: String,
        inlines: Vec<Inline>,
        span: Span,
    },
    Table {
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        span: Span,
    },
    HorizontalRule {
        span: Span,
    },
    Image {
        alt: String,
        src: String,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub enum Inline {
    Text {
        text: String,
        span: Span,
    },
    Bold {
        inlines: Vec<Inline>,
        span: Span,
    },
    Italic {
        inlines: Vec<Inline>,
        span: Span,
    },
    Strikethrough {
        inlines: Vec<Inline>,
        span: Span,
    },
    Code {
        text: String,
        span: Span,
    },
    Math {
        latex: String,
        span: Span,
    },
    Link {
        text: String,
        url: String,
        span: Span,
    },
    Image {
        alt: String,
        src: String,
        span: Span,
    },
    LineBreak {
        span: Span,
    },
}

#[derive(Clone, Copy)]
struct LineSlice<'a> {
    start: usize,
    text: &'a str,
}

impl<'a> LineSlice<'a> {
    #[inline]
    fn end(&self) -> usize {
        self.start + self.text.len()
    }
}

fn split_lines_with_offsets(input: &str) -> Vec<LineSlice<'_>> {
    let mut lines = Vec::new();
    let bytes = input.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let line_end = if i > start && bytes[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            lines.push(LineSlice {
                start,
                text: &input[start..line_end],
            });
            start = i + 1;
        }
        i += 1;
    }
    if start < bytes.len() {
        let line_end = if bytes[bytes.len() - 1] == b'\r' {
            bytes.len() - 1
        } else {
            bytes.len()
        };
        lines.push(LineSlice {
            start,
            text: &input[start..line_end],
        });
    }
    lines
}

#[inline]
fn trim_start_offset(start: usize, s: &str) -> (usize, &str) {
    let trimmed = s.trim_start();
    let delta = s.len() - trimmed.len();
    (start + delta, trimmed)
}

#[inline]
fn trim_offset(start: usize, s: &str) -> (usize, &str) {
    let t_start = s.trim_start();
    let lead = s.len() - t_start.len();
    let trimmed = t_start.trim_end();
    (start + lead, trimmed)
}

pub fn parse_markdown(input: &str) -> Document {
    parse_markdown_chunk(input, 0, &References::new(input))
}

pub(crate) fn parse_markdown_chunk(input: &str, offset: usize, refs: &References) -> Document {
    let mut lines = split_lines_with_offsets(input);
    for line in &mut lines {
        if refs.is_definition(offset + line.start..offset + line.end()) {
            line.text = "";
        }
    }
    let blocks = parse_blocks(&lines, refs);
    Document { blocks }
}

fn parse_blocks(lines: &[LineSlice<'_>], refs: &References) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let raw_line = lines[i];
        let raw = raw_line.text;
        let (t_start, trimmed) = trim_offset(raw_line.start, raw);

        // Empty anchor tags mark a destination, not a visible paragraph.
        if trimmed.is_empty() || crate::index::explicit_anchor(trimmed).is_some() {
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~).
        if let Some(fence_len) = fence_marker(trimmed) {
            let fence_ch = trimmed.chars().next().unwrap();
            let lang = trimmed[fence_len..].trim().to_string();
            let block_start = t_start;
            let mut block_end = t_start + trimmed.len();
            i += 1;
            let mut code_lines = Vec::new();
            let mut line_spans = Vec::new();
            while i < lines.len() {
                let cl = lines[i];
                let (_, t) = trim_offset(cl.start, cl.text);
                if t.len() >= fence_len
                    && t.chars().all(|c| c == fence_ch)
                    && t.starts_with(&fence_ch.to_string().repeat(fence_len))
                {
                    block_end = cl.end();
                    i += 1;
                    break;
                }
                code_lines.push(cl.text);
                line_spans.push(Span::new(cl.start, cl.end()));
                block_end = cl.end();
                i += 1;
            }
            blocks.push(Block::CodeBlock {
                lang,
                code: code_lines.join("\n"),
                span: Span::new(block_start, block_end),
                line_spans,
            });
            continue;
        }

        // Display math block: $$ ... $$
        if let Some(after_open) = trimmed.strip_prefix("$$") {
            let block_start = t_start;
            if let Some(inner) = after_open.strip_suffix("$$") {
                if !inner.trim().is_empty() {
                    blocks.push(Block::DisplayMath {
                        latex: inner.trim().to_string(),
                        span: Span::new(block_start, t_start + trimmed.len()),
                    });
                    i += 1;
                    continue;
                }
            }
            let mut block_end = t_start + trimmed.len();
            let mut math_lines = Vec::new();
            if !after_open.trim().is_empty() {
                math_lines.push(after_open.trim().to_string());
            }
            i += 1;
            while i < lines.len() {
                let ml = lines[i];
                let line = ml.text;
                let t = line.trim();
                block_end = ml.end();
                if let Some(before_close) = t.strip_suffix("$$") {
                    if !before_close.trim().is_empty() {
                        math_lines.push(before_close.trim().to_string());
                    }
                    i += 1;
                    break;
                }
                if t == "$$" {
                    i += 1;
                    break;
                }
                math_lines.push(line.to_string());
                i += 1;
            }
            blocks.push(Block::DisplayMath {
                latex: math_lines.join("\n").trim().to_string(),
                span: Span::new(block_start, block_end),
            });
            continue;
        }

        // Display math block: \[ ... \]
        if let Some(after_open) = trimmed.strip_prefix("\\[") {
            let block_start = t_start;
            if let Some(inner) = after_open.strip_suffix("\\]") {
                blocks.push(Block::DisplayMath {
                    latex: inner.trim().to_string(),
                    span: Span::new(block_start, t_start + trimmed.len()),
                });
                i += 1;
                continue;
            }
            let mut block_end = t_start + trimmed.len();
            let mut math_lines = Vec::new();
            if !after_open.trim().is_empty() {
                math_lines.push(after_open.trim().to_string());
            }
            i += 1;
            while i < lines.len() {
                let ml = lines[i];
                let line = ml.text;
                let t = line.trim();
                block_end = ml.end();
                if let Some(before_close) = t.strip_suffix("\\]") {
                    if !before_close.trim().is_empty() {
                        math_lines.push(before_close.trim().to_string());
                    }
                    i += 1;
                    break;
                }
                math_lines.push(line.to_string());
                i += 1;
            }
            blocks.push(Block::DisplayMath {
                latex: math_lines.join("\n").trim().to_string(),
                span: Span::new(block_start, block_end),
            });
            continue;
        }

        // Horizontal rule (---, ***, ___).
        if is_horizontal_rule(trimmed) {
            blocks.push(Block::HorizontalRule {
                span: Span::new(t_start, t_start + trimmed.len()),
            });
            i += 1;
            continue;
        }

        // ATX Heading (# .. ######).
        if let Some((level, content_rel, content)) = parse_heading(trimmed) {
            blocks.push(Block::Heading {
                level,
                inlines: parse_inlines_at(content, t_start + content_rel, refs),
                span: Span::new(t_start, t_start + trimmed.len()),
            });
            i += 1;
            continue;
        }

        // Blockquote (> ...).
        if trimmed.starts_with('>') {
            let block_start = t_start;
            let mut block_end = raw_line.end();
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let ql = lines[i];
                let (qt_start, qt) = trim_start_offset(ql.start, ql.text);
                if let Some(rest) = qt.strip_prefix('>') {
                    let after_gt = qt_start + 1;
                    let (rest_start, rest) = if let Some(r) = rest.strip_prefix(' ') {
                        (after_gt + 1, r)
                    } else {
                        (after_gt, rest)
                    };
                    quote_lines.push(LineSlice {
                        start: rest_start,
                        text: rest,
                    });
                    block_end = ql.end();
                    i += 1;
                } else {
                    break;
                }
            }
            let inner_blocks = parse_blocks(&quote_lines, refs);
            blocks.push(Block::BlockQuote {
                blocks: inner_blocks,
                span: Span::new(block_start, block_end),
            });
            continue;
        }

        // Pipe table (header row + separator row).
        if trimmed.contains('|')
            && i + 1 < lines.len()
            && is_table_separator(lines[i + 1].text.trim())
        {
            let block_start = t_start;
            let mut block_end = lines[i + 1].end();
            let headers = split_table_row_at(t_start, trimmed)
                .into_iter()
                .map(|(off, c)| parse_inlines_at(c, off, refs))
                .collect();
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() {
                let rl = lines[i];
                let (rt_start, rt) = trim_offset(rl.start, rl.text);
                if rt.is_empty() || !rt.contains('|') {
                    break;
                }
                rows.push(
                    split_table_row_at(rt_start, rt)
                        .into_iter()
                        .map(|(off, c)| parse_inlines_at(c, off, refs))
                        .collect(),
                );
                block_end = rt_start + rt.len();
                i += 1;
            }
            blocks.push(Block::Table {
                headers,
                rows,
                span: Span::new(block_start, block_end),
            });
            continue;
        }

        // Standalone image: ![alt](src)
        if let Some((alt, src)) = parse_standalone_image(trimmed) {
            blocks.push(Block::Image {
                alt,
                src,
                span: Span::new(t_start, t_start + trimmed.len()),
            });
            i += 1;
            continue;
        }

        // List item (unordered or ordered).
        if let Some((depth, marker, content_rel, content)) = parse_list_item(raw) {
            let line_end = raw_line.start + raw.trim_end().len();
            blocks.push(Block::ListItem {
                depth,
                marker,
                inlines: parse_inlines_at(content, raw_line.start + content_rel, refs),
                span: Span::new(t_start, line_end.max(t_start)),
            });
            i += 1;
            continue;
        }

        // Paragraph: collect contiguous normal lines.
        let mut para_lines: Vec<LineSlice<'_>> = Vec::new();
        while i < lines.len() {
            let l = lines[i];
            let (lt_start, lt) = trim_offset(l.start, l.text);
            if lt.is_empty()
                || crate::index::explicit_anchor(lt).is_some()
                || fence_marker(lt).is_some()
                || lt.starts_with("$$")
                || lt.starts_with("\\[")
                || is_horizontal_rule(lt)
                || parse_heading(lt).is_some()
                || lt.starts_with('>')
                || parse_standalone_image(lt).is_some()
                || parse_list_item(l.text).is_some()
                || (lt.contains('|')
                    && i + 1 < lines.len()
                    && is_table_separator(lines[i + 1].text.trim()))
            {
                break;
            }
            para_lines.push(LineSlice {
                start: lt_start,
                text: lt,
            });
            i += 1;
        }
        if para_lines.len() == 1 {
            let pl = para_lines[0];
            if !pl.text.is_empty() {
                blocks.push(Block::Paragraph {
                    inlines: parse_inlines_at(pl.text, pl.start, refs),
                    span: Span::new(pl.start, pl.end()),
                });
            }
        } else if !para_lines.is_empty() {
            let para_start = para_lines.first().unwrap().start;
            let para_end = para_lines.last().unwrap().end();
            let mut inlines = Vec::new();
            let mut prev_end = para_start;
            for (li, line) in para_lines.iter().enumerate() {
                if li > 0 {
                    inlines.push(Inline::LineBreak {
                        span: Span::new(prev_end, line.start),
                    });
                }
                inlines.extend(parse_inlines_at(line.text, line.start, refs));
                prev_end = line.end();
            }
            if !inlines.is_empty() {
                blocks.push(Block::Paragraph {
                    inlines,
                    span: Span::new(para_start, para_end),
                });
            }
        }
    }

    blocks
}

fn fence_marker(trimmed: &str) -> Option<usize> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count >= 3 { Some(count) } else { None }
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let mut ch = None;
    let mut count = 0usize;
    for c in trimmed.chars() {
        if c == ' ' || c == '\t' {
            continue;
        }
        if c == '-' || c == '*' || c == '_' {
            match ch {
                None => ch = Some(c),
                Some(prev) if prev != c => return false,
                _ => {}
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn parse_heading(trimmed: &str) -> Option<(u8, usize, &str)> {
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&level) {
        let rest = &trimmed[level..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            let (rel, content) = trim_offset(level, rest);
            return Some((level as u8, rel, content));
        }
    }
    None
}

fn parse_list_item(raw: &str) -> Option<(usize, String, usize, &str)> {
    let mut spaces = 0usize;
    for b in raw.bytes() {
        match b {
            b' ' => spaces += 1,
            b'\t' => spaces += 4,
            _ => break,
        }
    }
    let depth = spaces / 2;
    let (trim_off, trimmed) = trim_start_offset(0, raw);

    // Unordered: "- ", "* ", "+ " (including task list "- [ ] " / "- [x] ")
    for sym in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(sym) {
            if let Some(task_rest) = rest.strip_prefix("[ ] ") {
                return Some((depth, "☐".to_string(), trim_off + sym.len() + 4, task_rest));
            }
            if let Some(task_rest) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                return Some((depth, "☑".to_string(), trim_off + sym.len() + 4, task_rest));
            }
            let bullet = match depth {
                0 => "•",
                1 => "◦",
                _ => "▪",
            };
            return Some((depth, bullet.to_string(), trim_off + sym.len(), rest));
        }
    }

    // Ordered: "1. " or "1) "
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 6 {
        let after = &trimmed[digits..];
        if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            let marker = format!("{}.", &trimmed[..digits]);
            return Some((depth, marker, trim_off + digits + 2, rest));
        }
    }

    None
}

fn parse_standalone_image(trimmed: &str) -> Option<(String, String)> {
    let rest = trimmed.strip_prefix("![")?;
    let close_bracket = rest.find("](")?;
    if !rest.ends_with(')') {
        return None;
    }
    let alt = rest[..close_bracket].to_string();
    let src = rest[close_bracket + 2..rest.len() - 1].trim().to_string();
    if src.is_empty() || src.contains(')') {
        return None;
    }
    Some((alt, src))
}

fn is_table_separator(trimmed: &str) -> bool {
    if !trimmed.contains('|') && !trimmed.contains('-') {
        return false;
    }
    let cells = split_table_row(trimmed);
    if cells.is_empty() {
        return false;
    }
    cells.iter().all(|c| {
        let c = c.trim();
        !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ') && c.contains('-')
    })
}

fn split_table_row(trimmed: &str) -> Vec<&str> {
    let s = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let s = s.strip_suffix('|').unwrap_or(s);
    s.split('|').map(|c| c.trim()).collect()
}

fn split_table_row_at(base: usize, trimmed: &str) -> Vec<(usize, &str)> {
    let (s, start_off) = if let Some(rest) = trimmed.strip_prefix('|') {
        (rest, base + 1)
    } else {
        (trimmed, base)
    };
    let s = s.strip_suffix('|').unwrap_or(s);
    let mut out = Vec::new();
    let mut off = start_off;
    for part in s.split('|') {
        let (cell_off, cell) = trim_offset(off, part);
        out.push((cell_off, cell));
        off += part.len() + 1;
    }
    out
}

pub fn parse_inlines(input: &str) -> Vec<Inline> {
    parse_inlines_at(input, 0, &References::default())
}

fn parse_inlines_at(input: &str, base: usize, refs: &References) -> Vec<Inline> {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut plain_start = 0;
    let mut buf = String::new();
    let mut buf_start = 0;

    let flush = |plain_start: &mut usize,
                 end: usize,
                 buf: &mut String,
                 buf_start: &mut usize,
                 out: &mut Vec<Inline>| {
        if buf.is_empty() {
            if *plain_start < end {
                let raw = &input[*plain_start..end];
                out.push(Inline::Text {
                    text: crate::highlight::decode_html_entities(raw).into_owned(),
                    span: Span::new(base + *plain_start, base + end),
                });
            }
        } else {
            if *plain_start < end {
                buf.push_str(&input[*plain_start..end]);
            }
            let taken = std::mem::take(buf);
            out.push(Inline::Text {
                text: crate::highlight::decode_html_entities(&taken).into_owned(),
                span: Span::new(base + *buf_start, base + end),
            });
        }
        *plain_start = end;
        *buf_start = end;
    };

    while i < n {
        let b = bytes[i];
        if !matches!(
            b,
            b'\\' | b'$' | b'`' | b'*' | b'_' | b'[' | b'~' | b'!' | b'<'
        ) {
            i += 1;
            continue;
        }

        // Recognize only explicit line breaks. Other HTML stays inert.
        if b == b'<'
            && let Some(tag) = ["<br>", "<br/>", "<br />"].iter().find(|tag| {
                bytes[i..]
                    .get(..tag.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(tag.as_bytes()))
            })
        {
            flush(&mut plain_start, i, &mut buf, &mut buf_start, &mut out);
            out.push(Inline::LineBreak {
                span: Span::new(base + i, base + i + tag.len()),
            });
            i += tag.len();
            plain_start = i;
            buf_start = i;
            continue;
        }

        // Escaped character.
        if b == b'\\' && i + 1 < n {
            // Inline math: \( ... \)
            if bytes[i + 1] == b'(' {
                if let Some(end) = find_bytes(bytes, i + 2, b"\\)") {
                    flush(&mut plain_start, i, &mut buf, &mut buf_start, &mut out);
                    out.push(Inline::Math {
                        latex: input[i + 2..end].trim().to_string(),
                        span: Span::new(base + i, base + end + 2),
                    });
                    i = end + 2;
                    plain_start = i;
                    buf_start = i;
                    continue;
                }
            }
            if matches!(
                bytes[i + 1],
                b'$' | b'*' | b'_' | b'`' | b'\\' | b'[' | b']' | b'{' | b'}' | b'~'
            ) {
                if buf.is_empty() {
                    buf_start = plain_start;
                }
                if plain_start < i {
                    buf.push_str(&input[plain_start..i]);
                }
                buf.push(bytes[i + 1] as char);
                i += 2;
                plain_start = i;
                continue;
            }
        }

        // Inline math: $ ... $ (ignore $$ which is display math or literal).
        if b == b'$' && i + 1 < n && bytes[i + 1] != b'$' {
            let mut j = i + 1;
            let mut found = None;
            while j < n {
                if bytes[j] == b'\\' {
                    j += 1;
                    if j < n {
                        j += input[j..].chars().next().map_or(0, char::len_utf8);
                    }
                    continue;
                }
                if bytes[j] == b'$' {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(end) = found {
                let inner = input[i + 1..end].trim();
                if !inner.is_empty() {
                    flush(&mut plain_start, i, &mut buf, &mut buf_start, &mut out);
                    out.push(Inline::Math {
                        latex: inner.to_string(),
                        span: Span::new(base + i, base + end + 1),
                    });
                    i = end + 1;
                    plain_start = i;
                    buf_start = i;
                    continue;
                }
            }
        }

        // Inline code: ` ... `
        if b == b'`' {
            let mut ticks = 1;
            while i + ticks < n && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            if let Some(end) = find_ticks_bytes(bytes, i + ticks, ticks) {
                flush(&mut plain_start, i, &mut buf, &mut buf_start, &mut out);
                out.push(Inline::Code {
                    text: input[i + ticks..end].trim().to_string(),
                    span: Span::new(base + i, base + end + ticks),
                });
                i = end + ticks;
                plain_start = i;
                buf_start = i;
                continue;
            }
        }

        // Bold: ** ... ** or __ ... __
        if i + 1 < n && ((b == b'*' && bytes[i + 1] == b'*') || (b == b'_' && bytes[i + 1] == b'_'))
        {
            let delim = [b, b];
            if let Some(end) = find_bytes(bytes, i + 2, &delim) {
                flush(&mut plain_start, i, &mut buf, &mut buf_start, &mut out);
                out.push(Inline::Bold {
                    inlines: parse_inlines_at(&input[i + 2..end], base + i + 2, refs),
                    span: Span::new(base + i, base + end + 2),
                });
                i = end + 2;
                plain_start = i;
                buf_start = i;
                continue;
            }
        }

        // Italic: * ... *
        if b == b'*' {
            if let Some(end) = find_byte(bytes, i + 1, b'*') {
                if end > i + 1 {
                    flush(&mut plain_start, i, &mut buf, &mut buf_start, &mut out);
                    out.push(Inline::Italic {
                        inlines: parse_inlines_at(&input[i + 1..end], base + i + 1, refs),
                        span: Span::new(base + i, base + end + 1),
                    });
                    i = end + 1;
                    plain_start = i;
                    buf_start = i;
                    continue;
                }
            }
        }

        // Strikethrough: ~~ ... ~~
        if b == b'~' && i + 1 < n && bytes[i + 1] == b'~' {
            if let Some(end) = find_bytes(bytes, i + 2, b"~~") {
                if end > i + 2 {
                    flush(&mut plain_start, i, &mut buf, &mut buf_start, &mut out);
                    out.push(Inline::Strikethrough {
                        inlines: parse_inlines_at(&input[i + 2..end], base + i + 2, refs),
                        span: Span::new(base + i, base + end + 2),
                    });
                    i = end + 2;
                    plain_start = i;
                    buf_start = i;
                    continue;
                }
            }
        }

        // Both images and captions can use a destination here or a reference
        // defined elsewhere. Unresolved references remain literal text.
        if (b == b'[' || (b == b'!' && bytes.get(i + 1) == Some(&b'[')))
            && let Some((inline, end)) = link_at(input, i, base, refs)
        {
            flush(&mut plain_start, i, &mut buf, &mut buf_start, &mut out);
            out.push(inline);
            i = end;
            plain_start = i;
            buf_start = i;
            continue;
        }

        i += 1;
    }

    flush(&mut plain_start, n, &mut buf, &mut buf_start, &mut out);
    out
}

fn link_at(input: &str, start: usize, base: usize, refs: &References) -> Option<(Inline, usize)> {
    let bytes = input.as_bytes();
    let image = bytes[start] == b'!';
    let label_start = start + if image { 2 } else { 1 };
    let close = find_byte(bytes, label_start, b']')?;
    let label = &input[label_start..close];
    let (url, end) = match bytes.get(close + 1)? {
        b'(' => {
            let end = find_byte(bytes, close + 2, b')')?;
            (input[close + 2..end].trim(), end + 1)
        }
        b'[' => {
            let end = find_byte(bytes, close + 2, b']')?;
            let id = &input[close + 2..end];
            (
                refs.destination(if id.is_empty() { label } else { id })?,
                end + 1,
            )
        }
        _ => return None,
    };
    let span = Span::new(base + start, base + end);
    let inline = if image {
        Inline::Image {
            alt: label.to_owned(),
            src: url.to_owned(),
            span,
        }
    } else {
        Inline::Link {
            text: label.to_owned(),
            url: url.to_owned(),
            span,
        }
    };
    Some((inline, end))
}

#[inline]
fn find_byte(bytes: &[u8], start: usize, target: u8) -> Option<usize> {
    bytes[start..].iter().position(|&b| b == target).map(|p| start + p)
}

#[inline]
fn find_bytes(bytes: &[u8], start: usize, seq: &[u8]) -> Option<usize> {
    if start + seq.len() > bytes.len() {
        return None;
    }
    bytes[start..]
        .windows(seq.len())
        .position(|w| w == seq)
        .map(|p| start + p)
}

fn find_ticks_bytes(bytes: &[u8], start: usize, count: usize) -> Option<usize> {
    let mut i = start;
    while i + count <= bytes.len() {
        if bytes[i..i + count].iter().all(|&b| b == b'`') {
            let after_ok = i + count == bytes.len() || bytes[i + count] != b'`';
            if after_ok {
                return Some(i);
            }
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    None
}

/// Built-in showcase document when launched without a file argument.
pub const DEMO_MARKDOWN: &str = r#"# 墨衡 · Moheng 原生公式阅读器

墨衡是一款基于 **Rust + winit + wgpu** 与 **RaTeX 0.1.15** 构建的原生 Markdown 阅读器。它采用暖白宣纸色底面、中文禁则断行（行头/行尾避头尾）、以及与正文基线严丝合缝对齐的行内数学公式。

> 命令行用法：`moheng path/to/file.md`。支持滚轮、`↑/↓`、`PageUp/PageDown`、`Home/End`、`r` 重新加载与 `Esc` 退出。

## 一、行内公式与中文基线

在中文段落中混排数学符号，例如著名的欧拉恒等式 $e^{i\pi} + 1 = 0$，或者二次方程求根公式 $x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$，其分数线与字母基线会自然贴合当前行的中文字符高度。再看一个带下标的极限表达式 $\lim_{n \to \infty} \left(1 + \frac{1}{n}\right)^n = e$，标点符号「，。；：！？）》】」也不会孤零零地掉到行首。

## 二、块级公式：分式、积分与矩阵

### 1. 高斯积分与伽马函数

$$
\int_{-\infty}^{+\infty} e^{-x^2}\,dx = \sqrt{\pi}, \qquad \Gamma(z) = \int_0^{\infty} t^{z-1} e^{-t}\,dt
$$

### 2. 连分式与级数

$$
\frac{4}{\pi} = 1 + \frac{1^2}{2 + \frac{3^2}{2 + \frac{5^2}{2 + \ddots}}} = \sum_{n=0}^{\infty} \frac{(-1)^n}{2n + 1}
$$

### 3. 矩阵与特征方程

$$
A = \begin{pmatrix}
\cos\theta & -\sin\theta & 0 \\
\sin\theta & \cos\theta & 0 \\
0 & 0 & 1
\end{pmatrix}, \qquad
\det(A - \lambda I) = 0
$$

### 4. 傅里叶变换与麦克斯韦方程组

$$
\hat{f}(\xi) = \int_{-\infty}^{\infty} f(x)\, e^{-2\pi i x \xi}\, dx
$$

$$
\begin{cases}
\nabla \cdot \mathbf{E} = \dfrac{\rho}{\varepsilon_0} \\
\nabla \times \mathbf{B} = \mu_0 \mathbf{J} + \mu_0 \varepsilon_0 \dfrac{\partial \mathbf{E}}{\partial t}
\end{cases}
$$

## 三、代码与结构化内容

```rust
fn main() {
    let formula = r"\int_0^\infty e^{-x^2} dx = \frac{\sqrt{\pi}}{2}";
    println!("RaTeX typesetting: {formula}");
}
```

| 组件 | 职责 | 技术选型 |
| --- | --- | --- |
| 窗口与事件 | 原生窗口、HiDPI、滚轮与按键 | `winit 0.30` |
| 呈现管线 | 纹理上传与全屏着色器 | `wgpu 24` |
| 公式排版 | TeX 解析、盒模型与显示列表 | `RaTeX 0.1.15` |
| 矢量光栅化 | 纸面、线条、根号与字形合成 | `tiny-skia` + `ab_glyph` |

---

- 中文断行禁则：行头避免 `，。、；：！？）》】」』`，行尾避免 `（《【「『`。
- 布局缓存：窗口宽度与缩放不变时，滚动仅重绘视口可见区域。
- 字体嵌入：RaTeX KaTeX TTF 字体直接内嵌，公式开箱即用。
"#;

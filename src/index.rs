//! Markdown index, evidence anchor, semantic-diff classifier, and post-edit
//! relocation engine for Moheng (墨衡).
//!
//! Pure `std` + [`crate::span::Span`] implementation with UTF-8 safe byte-span
//! tracking, ATX heading sectioning, flank-preserved edit detection, fuzzy
//! n-gram relocation fallback, and conservative critical-warning detection.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::span::Span;

const DEFAULT_CONTEXT_CHARS: usize = 64;
const MIN_FLANK_CHARS: usize = 6;
const MIN_BOUNDARY_FLANK_CHARS: usize = 4;
const FUZZY_MIN_SCORE: f32 = 0.45;
const FUZZY_MIN_CONTENT_SIM: f32 = 0.30;
const AMBIGUITY_MARGIN: f32 = 0.08;
const CONTEXT_MARGIN: f32 = 0.08;

/// Deterministic 128-bit FNV-1a content hash returned as 32 lowercase hex characters.
pub fn content_hash(bytes: &[u8]) -> String {
    const FNV_OFFSET_128: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const FNV_PRIME_128: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

    let mut hash = FNV_OFFSET_128;
    for &b in bytes {
        hash ^= b as u128;
        hash = hash.wrapping_mul(FNV_PRIME_128);
    }
    format!("{hash:032x}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocVersion {
    pub path: String,
    pub hash: String,
    pub byte_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingSection {
    pub level: u8,
    pub title: String,
    pub heading_path: Vec<String>,
    pub span: Span,
}

/// Split Markdown into heading sections with full heading paths (ignoring `#` inside fenced code blocks).
pub fn split_sections(text: &str) -> Vec<HeadingSection> {
    let bytes = text.as_bytes();
    let mut sections: Vec<HeadingSection> = Vec::new();
    let mut stack: Vec<(u8, String)> = Vec::new();
    let mut current: Option<(u8, String, Vec<String>, usize)> = None;
    let mut fence: Option<(u8, usize)> = None;

    let mut pos = 0;
    while pos < bytes.len() {
        let line_start = pos;
        let line_end = match bytes[pos..].iter().position(|&b| b == b'\n') {
            Some(rel) => pos + rel + 1,
            None => bytes.len(),
        };
        let line = text[line_start..line_end].trim_end_matches(['\r', '\n']);
        pos = line_end;

        if let Some((fc, flen)) = fence {
            if is_closing_fence(line, fc, flen) {
                fence = None;
            }
            continue;
        }

        if let Some(open) = parse_opening_fence(line) {
            fence = Some(open);
            continue;
        }

        if let Some((level, title)) = parse_atx_heading(line) {
            match current.take() {
                Some((prev_level, prev_title, prev_path, prev_start)) => {
                    sections.push(HeadingSection {
                        level: prev_level,
                        title: prev_title,
                        heading_path: prev_path,
                        span: Span::new(prev_start, line_start),
                    });
                }
                None => {
                    if line_start > 0 && !text[..line_start].trim().is_empty() {
                        sections.push(HeadingSection {
                            level: 0,
                            title: String::new(),
                            heading_path: Vec::new(),
                            span: Span::new(0, line_start),
                        });
                    }
                }
            }

            while stack.last().is_some_and(|(l, _)| *l >= level) {
                stack.pop();
            }
            stack.push((level, title.clone()));
            let path = stack.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>();
            current = Some((level, title, path, line_start));
        }
    }

    match current {
        Some((prev_level, prev_title, prev_path, prev_start)) => {
            sections.push(HeadingSection {
                level: prev_level,
                title: prev_title,
                heading_path: prev_path,
                span: Span::new(prev_start, text.len()),
            });
        }
        None => {
            if !text.trim().is_empty() {
                sections.push(HeadingSection {
                    level: 0,
                    title: String::new(),
                    heading_path: Vec::new(),
                    span: Span::new(0, text.len()),
                });
            }
        }
    }

    sections
}

/// Convert a Markdown heading title into a GitHub/CommonMark-compatible anchor slug.
/// Preserves CJK & alphanumeric characters, lowercases ASCII, and maps whitespace to `-`.
pub fn slugify_heading(title: &str) -> String {
    let mut slug = String::with_capacity(title.len());
    let mut prev_dash = false;
    for ch in title.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch.is_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if ch.is_whitespace() || ch == '-' || ch == '_' || ch == '　' {
            if !slug.is_empty() && !prev_dash {
                slug.push('-');
                prev_dash = true;
            }
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    slug
}

/// A standalone, empty Markdown anchor. Never evaluate arbitrary HTML or
/// consume visible contents, attributes, or surrounding text.
pub(crate) fn explicit_anchor(line: &str) -> Option<&str> {
    let attr = line
        .trim()
        .strip_prefix("<a ")?
        .strip_suffix("></a>")?
        .trim();
    let value = attr
        .strip_prefix("id=")
        .or_else(|| attr.strip_prefix("name="))?;
    let id = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'')?.strip_suffix('\''))?;
    (!id.is_empty() && !id.contains(['"', '\'', '<', '>']) && !id.contains(char::is_whitespace))
        .then_some(id)
}

fn explicit_anchor_target(text: &str, id: &str) -> Option<Span> {
    let mut fence = None;
    let mut matched = false;
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        if let Some((ch, len)) = fence {
            if is_closing_fence(line, ch, len) {
                fence = None;
            }
        } else if let Some(open) = parse_opening_fence(line) {
            fence = Some(open);
        } else if let Some(anchor) = explicit_anchor(line) {
            matched |= anchor == id;
        } else if matched && !line.trim().is_empty() {
            // Several IDs can point at the same visible heading or paragraph.
            return Some(Span::new(start, start + line.len()));
        }
    }
    None
}

/// Locate a visible target for an explicit anchor, heading title or slug.
pub fn find_heading_span(text: &str, anchor: &str) -> Option<Span> {
    let raw = anchor.trim().trim_start_matches('#');
    if raw.is_empty() {
        return None;
    }
    let decoded = crate::images::percent_decode(raw);
    if text.contains("<a ")
        && let Some(span) = explicit_anchor_target(text, &decoded)
    {
        return Some(span);
    }
    let target_slug = slugify_heading(&decoded);
    let sections = split_sections(text);
    // Exact title match first.
    if let Some(sec) = sections
        .iter()
        .find(|s| s.level > 0 && s.title.eq_ignore_ascii_case(&decoded))
    {
        return Some(sec.span);
    }
    // Slug match second.
    sections
        .iter()
        .find(|s| s.level > 0 && slugify_heading(&s.title) == target_slug)
        .map(|s| s.span)
}

/// Return the heading path active at `byte_offset`.
pub fn heading_path_at(sections: &[HeadingSection], byte_offset: usize) -> Vec<String> {
    if sections.is_empty() {
        return Vec::new();
    }
    for sec in sections {
        if sec.span.contains_byte(byte_offset) {
            return sec.heading_path.clone();
        }
    }
    if let Some(last) = sections.last()
        && byte_offset >= last.span.end
    {
        return last.heading_path.clone();
    }
    Vec::new()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceAnchor {
    pub doc_version: DocVersion,
    pub spans: Vec<Span>,
    pub quote: String,
    pub prefix_context: String,
    pub suffix_context: String,
    pub heading_path: Vec<String>,
}

/// Create a `SourceAnchor` from document path, full text, and one or more ordered document byte `Span`s.
/// Captures exact `quote`, ~64-char UTF-8 safe `prefix_context` & `suffix_context`, `heading_path`, and `DocVersion`.
pub fn create_anchor(path: &str, text: &str, spans: &[Span]) -> SourceAnchor {
    let mut normalized: Vec<Span> = spans
        .iter()
        .map(|s| clamp_span(text, *s))
        .filter(|s| !s.is_empty())
        .collect();
    normalized.sort_by_key(|s| (s.start, s.end));

    let quote = if normalized.is_empty() {
        String::new()
    } else if normalized.len() == 1 {
        text[normalized[0].start..normalized[0].end].to_string()
    } else {
        normalized
            .iter()
            .map(|s| &text[s.start..s.end])
            .collect::<Vec<_>>()
            .join("\n")
    };

    let (prefix_context, suffix_context, heading_path) = if let (Some(first), Some(last)) =
        (normalized.first(), normalized.last())
    {
        let sections = split_sections(text);
        (
            prefix_chars_before(text, first.start, DEFAULT_CONTEXT_CHARS),
            suffix_chars_after(text, last.end, DEFAULT_CONTEXT_CHARS),
            heading_path_at(&sections, first.start),
        )
    } else {
        (String::new(), String::new(), Vec::new())
    };

    SourceAnchor {
        doc_version: DocVersion {
            path: path.to_string(),
            hash: content_hash(text.as_bytes()),
            byte_len: text.len(),
        },
        spans: normalized,
        quote,
        prefix_context,
        suffix_context,
        heading_path,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SemanticChange {
    None,
    MinorFormatting,
    ContentModified,
    /// Critical semantic shift: negation added/removed, numbers/thresholds changed, or qualifying restriction added/removed.
    CriticalWarning(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum RelocateStatus {
    /// Document hash unchanged; original spans remain exact.
    Unchanged { spans: Vec<Span> },
    /// Document changed, but the exact quote was uniquely relocated.
    RelocatedExact {
        spans: Vec<Span>,
        heading_changed: bool,
    },
    /// Document changed and the anchored text itself was modified, but uniquely relocated with high confidence.
    RelocatedModified {
        spans: Vec<Span>,
        new_quote: String,
        semantic: SemanticChange,
        confidence: f32,
    },
    /// Multiple equally plausible candidates found; never silently pick one.
    Ambiguous { candidates: Vec<Span> },
    /// Anchor could not be relocated (deleted or rewritten beyond recognition).
    Lost { reason: String },
}

/// Relocate a previously captured `SourceAnchor` in `current_text`.
pub fn relocate_anchor(anchor: &SourceAnchor, current_text: &str) -> RelocateStatus {
    if anchor.quote.is_empty() || anchor.spans.is_empty() {
        return RelocateStatus::Lost {
            reason: "Anchor has empty quote or spans".to_string(),
        };
    }

    // 1. Unchanged fast path.
    if current_text.len() == anchor.doc_version.byte_len
        && content_hash(current_text.as_bytes()) == anchor.doc_version.hash
    {
        return RelocateStatus::Unchanged {
            spans: anchor.spans.clone(),
        };
    }

    if current_text.is_empty() {
        return RelocateStatus::Lost {
            reason: "Document is now empty".to_string(),
        };
    }

    let sections = split_sections(current_text);

    // Multi-span anchors: try exact full-quote match first; otherwise relocate sub-spans individually.
    if anchor.spans.len() > 1 {
        let exact_matches: Vec<(usize, usize)> = current_text
            .match_indices(&anchor.quote)
            .map(|(s, m)| (s, s + m.len()))
            .collect();
        if exact_matches.len() == 1 {
            let (s, e) = exact_matches[0];
            let new_suffix = suffix_chars_after(current_text, e, DEFAULT_CONTEXT_CHARS);
            let warnings = suffix_qualifier_warnings(&anchor.suffix_context, &new_suffix);
            let spans = vec![Span::new(s, e)];
            if !warnings.is_empty() {
                return RelocateStatus::RelocatedModified {
                    spans,
                    new_quote: anchor.quote.clone(),
                    semantic: SemanticChange::CriticalWarning(warnings),
                    confidence: 0.99,
                };
            }
            let heading_changed = heading_path_at(&sections, s) != anchor.heading_path;
            return RelocateStatus::RelocatedExact {
                spans,
                heading_changed,
            };
        }
        return relocate_multi_span(anchor, current_text, &sections);
    }

    relocate_single_quote(
        &anchor.quote,
        &anchor.prefix_context,
        &anchor.suffix_context,
        &anchor.heading_path,
        current_text,
        &sections,
    )
}

fn relocate_multi_span(
    anchor: &SourceAnchor,
    current_text: &str,
    sections: &[HeadingSection],
) -> RelocateStatus {
    let parts: Vec<&str> = anchor.quote.split('\n').collect();
    if parts.len() != anchor.spans.len() {
        return relocate_single_quote(
            &anchor.quote,
            &anchor.prefix_context,
            &anchor.suffix_context,
            &anchor.heading_path,
            current_text,
            sections,
        );
    }

    let mut out_spans = Vec::with_capacity(parts.len());
    let mut new_quotes = Vec::with_capacity(parts.len());
    let mut any_heading_changed = false;
    let mut any_modified = false;
    let mut any_formatting = false;
    let mut warnings = Vec::new();
    let mut min_conf = 1.0f32;

    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        let prefix = if idx == 0 {
            anchor.prefix_context.as_str()
        } else {
            ""
        };
        let suffix = if idx + 1 == parts.len() {
            anchor.suffix_context.as_str()
        } else {
            ""
        };
        match relocate_single_quote(part, prefix, suffix, &anchor.heading_path, current_text, sections) {
            RelocateStatus::Unchanged { spans } => {
                out_spans.extend(spans);
                new_quotes.push((*part).to_string());
            }
            RelocateStatus::RelocatedExact {
                spans,
                heading_changed,
            } => {
                any_heading_changed |= heading_changed;
                out_spans.extend(spans);
                new_quotes.push((*part).to_string());
            }
            RelocateStatus::RelocatedModified {
                spans,
                new_quote,
                semantic,
                confidence,
            } => {
                any_modified = true;
                min_conf = min_conf.min(confidence);
                match semantic {
                    SemanticChange::None => {}
                    SemanticChange::MinorFormatting => any_formatting = true,
                    SemanticChange::ContentModified => {}
                    SemanticChange::CriticalWarning(ws) => warnings.extend(ws),
                }
                out_spans.extend(spans);
                new_quotes.push(new_quote);
            }
            RelocateStatus::Ambiguous { candidates } => {
                return RelocateStatus::Ambiguous { candidates };
            }
            RelocateStatus::Lost { reason } => {
                return RelocateStatus::Lost {
                    reason: format!("Multi-span part {} lost: {reason}", idx + 1),
                };
            }
        }
    }

    if out_spans.is_empty() {
        return RelocateStatus::Lost {
            reason: "No non-empty spans found in multi-span anchor".to_string(),
        };
    }

    out_spans.sort_by_key(|s| (s.start, s.end));
    if any_modified || !warnings.is_empty() {
        let semantic = if !warnings.is_empty() {
            SemanticChange::CriticalWarning(warnings)
        } else if any_formatting && new_quotes.join("\n") != anchor.quote {
            SemanticChange::MinorFormatting
        } else {
            SemanticChange::ContentModified
        };
        RelocateStatus::RelocatedModified {
            spans: out_spans,
            new_quote: new_quotes.join("\n"),
            semantic,
            confidence: min_conf,
        }
    } else {
        RelocateStatus::RelocatedExact {
            spans: out_spans,
            heading_changed: any_heading_changed,
        }
    }
}

fn relocate_single_quote(
    quote: &str,
    prefix_context: &str,
    suffix_context: &str,
    old_heading: &[String],
    current_text: &str,
    sections: &[HeadingSection],
) -> RelocateStatus {
    // 2. Exact quote search.
    let exact: Vec<Span> = current_text
        .match_indices(quote)
        .map(|(start, matched)| Span::new(start, start + matched.len()))
        .collect();

    if !exact.is_empty() {
        if exact.len() == 1 {
            let span = exact[0];
            let new_prefix = prefix_chars_before(current_text, span.start, DEFAULT_CONTEXT_CHARS);
            let new_suffix = suffix_chars_after(current_text, span.end, DEFAULT_CONTEXT_CHARS);
            let exact_ctx_score = context_match_score(
                prefix_context,
                suffix_context,
                old_heading,
                &new_prefix,
                &new_suffix,
                &heading_path_at(sections, span.start),
            );

            // Guard against the case where two duplicate lines existed, the target copy was
            // edited, and the unrelated copy remained exact.
            let has_ctx = !prefix_context.trim().is_empty() || !suffix_context.trim().is_empty();
            if has_ctx && exact_ctx_score < 0.25 {
                if let Some(RelocateStatus::RelocatedModified {
                    spans,
                    new_quote,
                    semantic,
                    confidence,
                }) = try_flank_relocate(
                    quote,
                    prefix_context,
                    suffix_context,
                    old_heading,
                    current_text,
                    sections,
                ) {
                    return RelocateStatus::RelocatedModified {
                        spans,
                        new_quote,
                        semantic,
                        confidence,
                    };
                }
            }

            let warnings = suffix_qualifier_warnings(suffix_context, &new_suffix);
            if !warnings.is_empty() {
                return RelocateStatus::RelocatedModified {
                    spans: vec![span],
                    new_quote: quote.to_string(),
                    semantic: SemanticChange::CriticalWarning(warnings),
                    confidence: 0.99,
                };
            }
            let heading_changed = heading_path_at(sections, span.start) != old_heading;
            return RelocateStatus::RelocatedExact {
                spans: vec![span],
                heading_changed,
            };
        }

        // Multiple exact occurrences: disambiguate using prefix, suffix, and heading path.
        let mut scored: Vec<(Span, f32, String)> = exact
            .iter()
            .map(|&span| {
                let new_prefix =
                    prefix_chars_before(current_text, span.start, DEFAULT_CONTEXT_CHARS);
                let new_suffix = suffix_chars_after(current_text, span.end, DEFAULT_CONTEXT_CHARS);
                let new_heading = heading_path_at(sections, span.start);
                let score = context_match_score(
                    prefix_context,
                    suffix_context,
                    old_heading,
                    &new_prefix,
                    &new_suffix,
                    &new_heading,
                );
                (span, score, new_suffix)
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.start.cmp(&b.0.start)));

        let best = &scored[0];
        let runner_up = &scored[1];
        if best.1 > 0.0 && best.1 - runner_up.1 >= CONTEXT_MARGIN {
            let warnings = suffix_qualifier_warnings(suffix_context, &best.2);
            if !warnings.is_empty() {
                return RelocateStatus::RelocatedModified {
                    spans: vec![best.0],
                    new_quote: quote.to_string(),
                    semantic: SemanticChange::CriticalWarning(warnings),
                    confidence: 0.96,
                };
            }
            let heading_changed = heading_path_at(sections, best.0.start) != old_heading;
            return RelocateStatus::RelocatedExact {
                spans: vec![best.0],
                heading_changed,
            };
        }

        return RelocateStatus::Ambiguous {
            candidates: scored.into_iter().map(|(s, _, _)| s).collect(),
        };
    }

    // 3. Flank-preserved edit detection.
    if let Some(status) = try_flank_relocate(
        quote,
        prefix_context,
        suffix_context,
        old_heading,
        current_text,
        sections,
    ) {
        return status;
    }

    // 4. Fuzzy / n-gram relocation fallback.
    try_fuzzy_relocate(
        quote,
        prefix_context,
        suffix_context,
        old_heading,
        current_text,
        sections,
    )
}

/// Classify semantic differences between old quote and new quote (plus optional suffix context before/after).
pub fn classify_semantic_change(
    old_quote: &str,
    new_quote: &str,
    old_suffix: &str,
    new_suffix: &str,
) -> SemanticChange {
    let mut warnings = suffix_qualifier_warnings(old_suffix, new_suffix);

    let old_nums = extract_numbers(old_quote);
    let new_nums = extract_numbers(new_quote);
    if old_nums != new_nums {
        warnings.push(format!(
            "Numbers/thresholds changed: [{}] -> [{}]",
            old_nums.join(", "),
            new_nums.join(", ")
        ));
    }

    let marker_diffs = detect_normative_marker_changes(old_quote, new_quote);
    warnings.extend(marker_diffs);

    if !warnings.is_empty() {
        return SemanticChange::CriticalWarning(warnings);
    }

    if old_quote == new_quote {
        return SemanticChange::None;
    }

    if normalize_for_formatting(old_quote) == normalize_for_formatting(new_quote) {
        return SemanticChange::MinorFormatting;
    }

    SemanticChange::ContentModified
}

// ---------------------------------------------------------------------------
// Flank-preserved edit detection
// ---------------------------------------------------------------------------

fn try_flank_relocate(
    quote: &str,
    prefix_context: &str,
    suffix_context: &str,
    old_heading: &[String],
    current_text: &str,
    sections: &[HeadingSection],
) -> Option<RelocateStatus> {
    let left_flank = choose_left_flank(prefix_context, current_text)?;
    let right_flank = choose_right_flank(suffix_context, current_text)?;

    let max_mid_bytes = ((quote.len() as f64) * 2.5) as usize + 96;
    let old_sentences = quote.matches('。').count();

    let left_hits: Vec<usize> = current_text
        .match_indices(left_flank)
        .map(|(pos, m)| pos + m.len())
        .collect();
    let right_hits: Vec<usize> = current_text
        .match_indices(right_flank)
        .map(|(pos, _)| pos)
        .collect();

    if left_hits.is_empty() || right_hits.is_empty() {
        return None;
    }

    let mut pairs: Vec<(Span, f32)> = Vec::new();
    let mut first = 0;
    for &l_end in &left_hits {
        while first < right_hits.len() && right_hits[first] <= l_end {
            first += 1;
        }
        for &r_start in &right_hits[first..] {
            let mid_len = r_start - l_end;
            if mid_len > max_mid_bytes {
                break; // right_hits are sorted ascending
            }
            let Some(mid) = current_text.get(l_end..r_start) else {
                continue;
            };
            if mid.trim().is_empty() {
                continue;
            }
            if mid.matches('。').count() > old_sentences + 1 {
                continue;
            }
            // Prefer the tightest valid match per left_end if there are overlapping right_hits.
            let new_prefix = prefix_chars_before(current_text, l_end, DEFAULT_CONTEXT_CHARS);
            let new_suffix = suffix_chars_after(current_text, r_start, DEFAULT_CONTEXT_CHARS);
            let new_heading = heading_path_at(sections, l_end);
            let score = context_match_score(
                prefix_context,
                suffix_context,
                old_heading,
                &new_prefix,
                &new_suffix,
                &new_heading,
            );
            pairs.push((Span::new(l_end, r_start), score));
            break;
        }
    }

    if pairs.is_empty() {
        return None;
    }

    pairs.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.start.cmp(&b.0.start)));

    let winner = if pairs.len() == 1 {
        pairs[0]
    } else if pairs[0].1 - pairs[1].1 >= CONTEXT_MARGIN {
        pairs[0]
    } else {
        return Some(RelocateStatus::Ambiguous {
            candidates: pairs.into_iter().map(|(s, _)| s).collect(),
        });
    };

    let span = winner.0;
    let new_quote = current_text[span.start..span.end].to_string();
    let new_suffix = suffix_chars_after(current_text, span.end, DEFAULT_CONTEXT_CHARS);
    let semantic = classify_semantic_change(quote, &new_quote, suffix_context, &new_suffix);
    let sim = blended_ngram_dice(quote, &new_quote);
    let flank_strength = ((left_flank.chars().count() + right_flank.chars().count()) as f32 / 24.0)
        .clamp(0.0, 1.0);
    let confidence = (0.78 + 0.12 * flank_strength + 0.08 * sim).clamp(0.75, 0.98);

    Some(RelocateStatus::RelocatedModified {
        spans: vec![span],
        new_quote,
        semantic,
        confidence,
    })
}

/// Find the longest suffix of `prefix_context` that appears in `current_text`
/// and satisfies the minimum anchor length.
fn choose_left_flank<'a>(prefix_context: &'a str, current_text: &str) -> Option<&'a str> {
    let char_indices: Vec<usize> = prefix_context.char_indices().map(|(i, _)| i).collect();
    let total_chars = char_indices.len();
    if total_chars < MIN_BOUNDARY_FLANK_CHARS {
        return None;
    }

    for &start_byte in &char_indices {
        let candidate = &prefix_context[start_byte..];
        let char_len = candidate.chars().count();
        let is_boundary = start_byte == 0
            || prefix_context[..start_byte].ends_with('\n')
            || prefix_context[..start_byte].ends_with('。')
            || prefix_context[..start_byte].ends_with('！')
            || prefix_context[..start_byte].ends_with('？');
        let min_len = if is_boundary {
            MIN_BOUNDARY_FLANK_CHARS
        } else {
            MIN_FLANK_CHARS
        };
        if char_len < min_len {
            break;
        }
        if candidate.trim().is_empty() {
            continue;
        }
        if current_text.contains(candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Find the longest prefix of `suffix_context` that appears in `current_text`
/// and satisfies the minimum anchor length.
fn choose_right_flank<'a>(suffix_context: &'a str, current_text: &str) -> Option<&'a str> {
    let mut end_bytes: Vec<usize> = suffix_context.char_indices().map(|(i, _)| i).collect();
    end_bytes.push(suffix_context.len());
    if end_bytes.len() <= MIN_BOUNDARY_FLANK_CHARS {
        return None;
    }

    for &end_byte in end_bytes.iter().rev() {
        if end_byte == 0 {
            continue;
        }
        let candidate = &suffix_context[..end_byte];
        let char_len = candidate.chars().count();
        let is_boundary = candidate.ends_with('\n')
            || candidate.ends_with('。')
            || candidate.ends_with('！')
            || candidate.ends_with('？');
        let min_len = if is_boundary {
            MIN_BOUNDARY_FLANK_CHARS
        } else {
            MIN_FLANK_CHARS
        };
        if char_len < min_len {
            break;
        }
        if candidate.trim().is_empty() {
            continue;
        }
        if current_text.contains(candidate) {
            return Some(candidate);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Fuzzy / n-gram relocation fallback
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct ScoredCandidate {
    span: Span,
    score: f32,
    content_sim: f32,
}

fn try_fuzzy_relocate(
    quote: &str,
    prefix_context: &str,
    suffix_context: &str,
    old_heading: &[String],
    current_text: &str,
    sections: &[HeadingSection],
) -> RelocateStatus {
    let candidates = build_candidate_spans(current_text, quote);
    if candidates.is_empty() {
        return RelocateStatus::Lost {
            reason: "No candidate segments in updated document".to_string(),
        };
    }

    let quote_norm = normalize_for_formatting(quote);
    let quote_compact = compact_text(&quote_norm);
    let has_ctx = !prefix_context.trim().is_empty()
        || !suffix_context.trim().is_empty()
        || !old_heading.is_empty();

    let mut scored: Vec<ScoredCandidate> = Vec::new();
    for span in candidates {
        let Some(slice) = current_text.get(span.start..span.end) else {
            continue;
        };
        if slice.trim().is_empty() {
            continue;
        }
        let cand_norm = normalize_for_formatting(slice);
        let cand_compact = compact_text(&cand_norm);
        if cand_compact.is_empty() {
            continue;
        }

        let raw_sim = blended_ngram_dice(quote, slice);
        let norm_sim = blended_ngram_dice(&quote_compact, &cand_compact);
        let contain_boost = containment_bonus(&quote_compact, &cand_compact);
        let content_sim = raw_sim.max(norm_sim).max(contain_boost);

        if content_sim < FUZZY_MIN_CONTENT_SIM {
            continue;
        }

        let score = if has_ctx {
            let new_prefix = prefix_chars_before(current_text, span.start, DEFAULT_CONTEXT_CHARS);
            let new_suffix = suffix_chars_after(current_text, span.end, DEFAULT_CONTEXT_CHARS);
            let new_heading = heading_path_at(sections, span.start);
            let ctx_sim = context_overlap(prefix_context, &new_prefix, true) * 0.5
                + context_overlap(suffix_context, &new_suffix, false) * 0.5;
            let h_sim = heading_similarity(old_heading, &new_heading);
            0.72 * content_sim + 0.18 * ctx_sim + 0.10 * h_sim
        } else {
            content_sim
        };

        scored.push(ScoredCandidate {
            span,
            score,
            content_sim,
        });
    }

    if scored.is_empty() {
        return RelocateStatus::Lost {
            reason: "No candidate reached minimum similarity threshold".to_string(),
        };
    }

    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.content_sim.total_cmp(&a.content_sim))
            .then_with(|| a.span.start.cmp(&b.span.start))
    });

    // Keep only best-scoring candidate in each overlapping cluster.
    let mut non_overlapping: Vec<ScoredCandidate> = Vec::new();
    for cand in scored {
        if non_overlapping.iter().all(|k| !k.span.intersects(cand.span)) {
            non_overlapping.push(cand);
            if non_overlapping.len() >= 8 {
                break;
            }
        }
    }

    let best = non_overlapping[0];
    if best.score < FUZZY_MIN_SCORE {
        return RelocateStatus::Lost {
            reason: format!(
                "Best candidate score {:.2} below threshold {:.2}",
                best.score, FUZZY_MIN_SCORE
            ),
        };
    }

    if non_overlapping.len() > 1 {
        let runner = non_overlapping[1];
        if runner.score >= FUZZY_MIN_SCORE - 0.05 && best.score - runner.score < AMBIGUITY_MARGIN {
            let candidates = non_overlapping
                .iter()
                .filter(|c| best.score - c.score < AMBIGUITY_MARGIN)
                .map(|c| c.span)
                .collect();
            return RelocateStatus::Ambiguous { candidates };
        }
    }

    let refined = tighten_span(current_text, best.span);
    let new_quote = current_text[refined.start..refined.end].to_string();
    let new_suffix = suffix_chars_after(current_text, refined.end, DEFAULT_CONTEXT_CHARS);
    let semantic = classify_semantic_change(quote, &new_quote, suffix_context, &new_suffix);

    RelocateStatus::RelocatedModified {
        spans: vec![refined],
        new_quote,
        semantic,
        confidence: best.score.clamp(0.0, 0.98),
    }
}

fn build_candidate_spans(text: &str, quote: &str) -> Vec<Span> {
    let mut lines: Vec<Span> = Vec::new();
    let mut pos = 0;
    for line in text.split('\n') {
        let line_start = pos;
        let line_end = pos + line.len();
        pos = (line_end + 1).min(text.len());
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lead = line.len() - line.trim_start().len();
        let trail = line.len() - line.trim_end().len();
        let s = line_start + lead;
        let e = line_end - trail;
        if s < e {
            lines.push(Span::new(s, e));
        }
    }

    let mut seen: HashSet<Span> = HashSet::new();
    let mut out: Vec<Span> = Vec::new();
    let mut push_span = |s: Span| {
        if !s.is_empty() && seen.insert(s) {
            out.push(s);
        }
    };

    let quote_lines = quote.lines().count().max(1);
    let quote_chars = quote.chars().count();

    // Single lines and sentence segments inside longer lines.
    for &line in &lines {
        push_span(line);
        let line_str = &text[line.start..line.end];
        if line_str.chars().count() > quote_chars + 16
            || line_str.contains(['。', '！', '？'])
        {
            let mut seg_start = line.start;
            for part in line_str.split_inclusive(['。', '！', '？']) {
                let seg_end = seg_start + part.len();
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    let lead = part.len() - part.trim_start().len();
                    let trail = part.len() - part.trim_end().len();
                    push_span(Span::new(seg_start + lead, seg_end - trail));
                }
                seg_start = seg_end;
            }
        }
    }

    // Sliding multi-line windows when quote spans multiple lines or lines may have wrapped.
    let min_win = quote_lines.saturating_sub(1).max(2);
    let max_win = (quote_lines + 1).min(6);
    if quote_lines > 1 || lines.len() > 1 {
        for win in min_win..=max_win {
            if win > lines.len() {
                break;
            }
            for i in 0..=lines.len() - win {
                let s = lines[i].start;
                let e = lines[i + win - 1].end;
                let char_len = text[s..e].chars().count();
                if char_len <= quote_chars.saturating_mul(3) + 80 {
                    push_span(Span::new(s, e));
                }
            }
        }
    }

    out
}

fn tighten_span(text: &str, span: Span) -> Span {
    let Some(slice) = text.get(span.start..span.end) else {
        return span;
    };
    let lead = slice.len() - slice.trim_start().len();
    let trail = slice.len() - slice.trim_end().len();
    let s = span.start + lead;
    let e = span.end - trail;
    if s < e {
        Span::new(s, e)
    } else {
        span
    }
}

// ---------------------------------------------------------------------------
// Scoring helpers
// ---------------------------------------------------------------------------

fn context_match_score(
    old_prefix: &str,
    old_suffix: &str,
    old_heading: &[String],
    new_prefix: &str,
    new_suffix: &str,
    new_heading: &[String],
) -> f32 {
    let mut total_w = 0.0f32;
    let mut sum = 0.0f32;
    if !old_prefix.trim().is_empty() {
        sum += 0.40 * context_overlap(old_prefix, new_prefix, true);
        total_w += 0.40;
    }
    if !old_suffix.trim().is_empty() {
        sum += 0.40 * context_overlap(old_suffix, new_suffix, false);
        total_w += 0.40;
    }
    if !old_heading.is_empty() {
        sum += 0.20 * heading_similarity(old_heading, new_heading);
        total_w += 0.20;
    }
    if total_w > 0.0 {
        sum / total_w
    } else {
        0.0
    }
}

fn context_overlap(old_ctx: &str, new_ctx: &str, is_prefix: bool) -> f32 {
    let a = old_ctx.trim();
    let b = new_ctx.trim();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }

    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let common = if is_prefix {
        a_chars
            .iter()
            .rev()
            .zip(b_chars.iter().rev())
            .take_while(|(x, y)| x == y)
            .count()
    } else {
        a_chars
            .iter()
            .zip(b_chars.iter())
            .take_while(|(x, y)| x == y)
            .count()
    };
    let max_len = a_chars.len().max(b_chars.len()).max(1);
    let edge_sim = common as f32 / max_len as f32;
    let dice = blended_ngram_dice(a, b);
    (0.60 * edge_sim + 0.40 * dice).clamp(0.0, 1.0)
}

fn heading_similarity(old_heading: &[String], new_heading: &[String]) -> f32 {
    if old_heading.is_empty() && new_heading.is_empty() {
        return 0.0;
    }
    if old_heading == new_heading {
        return 1.0;
    }
    if let (Some(a), Some(b)) = (old_heading.last(), new_heading.last()) {
        if a == b {
            return 0.65;
        }
        let sim = blended_ngram_dice(a, b);
        if sim > 0.4 {
            return 0.45 * sim;
        }
    }
    0.0
}

fn containment_bonus(a: &str, b: &str) -> f32 {
    let a_len = a.chars().count();
    let b_len = b.chars().count();
    if a_len < 4 || b_len < 4 {
        return 0.0;
    }
    let ratio = a_len.min(b_len) as f32 / a_len.max(b_len) as f32;
    if (a.contains(b) || b.contains(a)) && ratio >= 0.35 {
        0.55 + 0.40 * ratio
    } else {
        0.0
    }
}

fn blended_ngram_dice(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    let bi = ngram_dice(a, b, 2);
    let tri = ngram_dice(a, b, 3);
    if a.chars().count() < 3 || b.chars().count() < 3 {
        bi
    } else {
        0.55 * bi + 0.45 * tri
    }
}

fn ngram_dice(a: &str, b: &str, n: usize) -> f32 {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.is_empty() || bc.is_empty() {
        return 0.0;
    }
    if ac.len() < n || bc.len() < n {
        let sa: HashSet<char> = ac.into_iter().collect();
        let sb: HashSet<char> = bc.into_iter().collect();
        let inter = sa.intersection(&sb).count();
        return (2.0 * inter as f32) / (sa.len() + sb.len()).max(1) as f32;
    }

    let mut counts: HashMap<&[char], usize> = HashMap::new();
    for w in ac.windows(n) {
        *counts.entry(w).or_insert(0) += 1;
    }
    let total_a = ac.len() - n + 1;
    let total_b = bc.len() - n + 1;
    let mut inter = 0usize;
    for w in bc.windows(n) {
        if let Some(c) = counts.get_mut(w)
            && *c > 0
        {
            *c -= 1;
            inter += 1;
        }
    }
    (2.0 * inter as f32) / (total_a + total_b) as f32
}

// ---------------------------------------------------------------------------
// Semantic change detection
// ---------------------------------------------------------------------------

fn suffix_qualifier_warnings(old_suffix: &str, new_suffix: &str) -> Vec<String> {
    let old_q = extract_qualifier(old_suffix);
    let new_q = extract_qualifier(new_suffix);
    if old_q == new_q {
        return Vec::new();
    }
    if old_q.is_empty() {
        vec![format!("Qualifying restriction added after quote: \"{new_q}\"")]
    } else if new_q.is_empty() {
        vec![format!(
            "Qualifying restriction removed after quote: \"{old_q}\""
        )]
    } else {
        vec![format!(
            "Qualifying restriction changed after quote: \"{old_q}\" -> \"{new_q}\""
        )]
    }
}

/// Bind a following restriction when it explicitly points back or starts with an exception.
fn extract_qualifier(rest: &str) -> String {
    let sentence = rest
        .trim_start()
        .split(['。', '！', '？', '\n'])
        .next()
        .unwrap_or("");
    let s = sentence
        .replace("**", "")
        .replace(|c: char| c.is_whitespace(), "");
    if s.is_empty() {
        return String::new();
    }

    let refers = [
        "以上",
        "上述",
        "前述",
        "此项",
        "这项",
        "本条",
        "该条",
        "此规则",
        "该规则",
    ]
    .iter()
    .any(|x| s.starts_with(x));
    let refers = refers
        || (["该", "此", "这", "前", "上"]
            .iter()
            .any(|x| s.starts_with(x))
            && [
                "条", "项", "做法", "约定", "规定", "要求", "结论", "方案", "流程", "策略",
            ]
            .iter()
            .any(|x| s.chars().take(6).collect::<String>().contains(x)));
    let qualifies = [
        "只保留",
        "截止",
        "有效期",
        "到期",
        "截至",
        "终止",
        "变更",
        "调整为",
        "限时",
        "废止",
        "已废止",
        "失效",
        "取消",
        "撤回",
        "停用",
        "不再",
        "作废",
        "仅",
        "必须",
        "改为",
        "除外",
        "例外",
        "限于",
        "暂停",
        "不适用",
        "替代",
    ]
    .iter()
    .any(|x| s.contains(x));
    let reversal = ["反过来", "反向", "相反", "颠倒", "逆序"]
        .iter()
        .any(|w| s.contains(w))
        && ["执行", "实施", "处理", "操作", "排序"]
            .iter()
            .any(|w| s.contains(w));

    let zh_direct = [
        "但仅",
        "但是仅",
        "除非",
        "仅当",
        "仅限",
        "例外：",
        "例外:",
        "但不适用",
        "已废止",
    ]
    .iter()
    .any(|x| s.starts_with(x));

    let lower = sentence.trim_start().to_ascii_lowercase();
    let en_direct = [
        "except ",
        "only for ",
        "only when ",
        "unless ",
        "no longer ",
        "deprecated",
        "does not apply",
        "do not apply",
    ]
    .iter()
    .any(|x| lower.starts_with(x));

    if reversal || (refers && qualifies) || zh_direct || en_direct {
        s
    } else {
        String::new()
    }
}

/// Extract numeric tokens including ratios (`17/20`), percentages (`85%`), and decimals (`3.14`).
fn extract_numbers(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len() {
                let b = bytes[i];
                if b.is_ascii_digit() {
                    i += 1;
                } else if (b == b'.' || b == b'/')
                    && i + 1 < bytes.len()
                    && bytes[i + 1].is_ascii_digit()
                {
                    i += 1;
                } else {
                    break;
                }
            }
            if i < bytes.len() && bytes[i] == b'%' {
                i += 1;
            }
            out.push(s[start..i].to_string());
        } else {
            // Advance by full UTF-8 char.
            let ch_len = s[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
        }
    }
    out
}

fn detect_normative_marker_changes(old_quote: &str, new_quote: &str) -> Vec<String> {
    let mut warnings = Vec::new();

    // Chinese markers ordered longest-first so e.g. "不再" is matched before "不".
    const ZH_MARKERS: &[&str] = &[
        "不再", "不适用", "没有", "禁止", "取消", "废止", "失效", "暂停", "例外", "除外",
        "必须", "改为", "仅限", "仅当", "仅", "未", "不",
    ];
    let old_zh = count_zh_markers(old_quote, ZH_MARKERS);
    let new_zh = count_zh_markers(new_quote, ZH_MARKERS);
    for &marker in ZH_MARKERS {
        let a = *old_zh.get(marker).unwrap_or(&0);
        let b = *new_zh.get(marker).unwrap_or(&0);
        if b > a {
            warnings.push(format!("Negation/modality added: \"{marker}\""));
        } else if a > b {
            warnings.push(format!("Negation/modality removed: \"{marker}\""));
        }
    }

    // English word-boundary markers (case-insensitive).
    const EN_MARKERS: &[&str] = &[
        "no longer",
        "never",
        "not",
        "without",
        "must",
        "only",
        "except",
        "unless",
        "forbidden",
        "prohibited",
        "deprecated",
    ];
    let old_en = count_en_markers(old_quote, EN_MARKERS);
    let new_en = count_en_markers(new_quote, EN_MARKERS);
    for &marker in EN_MARKERS {
        let a = *old_en.get(marker).unwrap_or(&0);
        let b = *new_en.get(marker).unwrap_or(&0);
        if b > a {
            warnings.push(format!("Negation/modality added: \"{marker}\""));
        } else if a > b {
            warnings.push(format!("Negation/modality removed: \"{marker}\""));
        }
    }

    warnings
}

fn count_zh_markers<'a>(text: &str, markers: &'a [&'a str]) -> BTreeMap<&'a str, usize> {
    let mut counts = BTreeMap::new();
    let mut remaining = text.to_string();
    for &m in markers {
        let n = remaining.matches(m).count();
        if n > 0 {
            counts.insert(m, n);
            // Mask matched marker so shorter substrings like "不" aren't double-counted.
            remaining = remaining.replace(m, "\0");
        }
    }
    counts
}

fn count_en_markers<'a>(text: &str, markers: &'a [&'a str]) -> BTreeMap<&'a str, usize> {
    let lower = text.to_ascii_lowercase();
    let mut counts = BTreeMap::new();
    for &m in markers {
        let mut count = 0;
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(m) {
            let start = search_from + rel;
            let end = start + m.len();
            let left_ok = start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric();
            let right_ok =
                end == lower.len() || !lower.as_bytes()[end].is_ascii_alphanumeric();
            if left_ok && right_ok {
                count += 1;
            }
            search_from = end;
        }
        if count > 0 {
            counts.insert(m, count);
        }
    }
    counts
}

// ---------------------------------------------------------------------------
// Formatting normalization
// ---------------------------------------------------------------------------

fn normalize_for_formatting(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_math = false;

    for (line_idx, raw_line) in s.split('\n').enumerate() {
        if line_idx > 0 {
            out.push(' ');
        }
        let line = raw_line.trim_start();
        let line = line
            .strip_prefix("# ")
            .or_else(|| line.strip_prefix("## "))
            .or_else(|| line.strip_prefix("### "))
            .or_else(|| line.strip_prefix("#### "))
            .or_else(|| line.strip_prefix("> "))
            .or_else(|| line.strip_prefix("- "))
            .or_else(|| line.strip_prefix("* "))
            .unwrap_or(line);

        let chars: Vec<char> = line.chars().collect();
        let mut j = 0;
        while j < chars.len() {
            let ch = chars[j];
            if ch == '$' {
                in_math = !in_math;
                out.push(ch);
                j += 1;
                continue;
            }
            if !in_math {
                // Strip inline Markdown emphasis/code markers outside LaTeX math.
                if matches!(ch, '*' | '_' | '`' | '~') {
                    j += 1;
                    continue;
                }
            }
            if ch.is_whitespace() {
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
                j += 1;
                continue;
            }
            out.push(ch);
            j += 1;
        }
    }

    out.trim().to_string()
}

fn compact_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '|' | '-' | ':' | '：' | '，' | ','))
        .collect()
}

// ---------------------------------------------------------------------------
// Heading / fence helpers (CommonMark ATX)
// ---------------------------------------------------------------------------

fn count_leading_spaces(line: &str) -> Option<(usize, &str)> {
    let mut spaces = 0;
    for b in line.bytes() {
        if b == b' ' {
            spaces += 1;
            if spaces > 3 {
                return None;
            }
        } else {
            break;
        }
    }
    Some((spaces, &line[spaces..]))
}

fn parse_opening_fence(line: &str) -> Option<(u8, usize)> {
    let (_, rest) = count_leading_spaces(line)?;
    let bytes = rest.as_bytes();
    let ch = *bytes.first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let count = bytes.iter().take_while(|&&b| b == ch).count();
    if count < 3 {
        return None;
    }
    if ch == b'`' && bytes[count..].contains(&b'`') {
        return None;
    }
    Some((ch, count))
}

fn is_closing_fence(line: &str, ch: u8, min_len: usize) -> bool {
    let Some((_, rest)) = count_leading_spaces(line) else {
        return false;
    };
    let bytes = rest.as_bytes();
    let count = bytes.iter().take_while(|&&b| b == ch).count();
    if count < min_len {
        return false;
    }
    bytes[count..].iter().all(|&b| b == b' ' || b == b'\t')
}

fn parse_atx_heading(line: &str) -> Option<(u8, String)> {
    let (_, rest) = count_leading_spaces(line)?;
    let bytes = rest.as_bytes();
    let level = bytes.iter().take_while(|&&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    if let Some(&after) = bytes.get(level)
        && after != b' '
        && after != b'\t'
    {
        return None;
    }

    let mut content = rest[level..].trim_matches([' ', '\t']);
    let trimmed_hashes = content.trim_end_matches('#');
    if trimmed_hashes.len() < content.len()
        && (trimmed_hashes.is_empty()
            || trimmed_hashes.ends_with(' ')
            || trimmed_hashes.ends_with('\t'))
    {
        content = trimmed_hashes.trim_end_matches([' ', '\t']);
    }
    Some((level as u8, content.to_string()))
}

// ---------------------------------------------------------------------------
// UTF-8 safe span / context helpers
// ---------------------------------------------------------------------------

fn clamp_span(text: &str, span: Span) -> Span {
    let len = text.len();
    let mut s = span.start.min(len);
    let mut e = span.end.min(len);
    while s < len && !text.is_char_boundary(s) {
        s += 1;
    }
    while e > s && !text.is_char_boundary(e) {
        e -= 1;
    }
    if s >= e {
        Span::empty()
    } else {
        Span::new(s, e)
    }
}

fn prefix_chars_before(text: &str, byte_offset: usize, max_chars: usize) -> String {
    let end = byte_offset.min(text.len());
    let slice = &text[..end];
    if max_chars == 0 {
        return String::new();
    }
    let start = slice.char_indices().rev().nth(max_chars - 1).map_or(0, |(i, _)| i);
    slice[start..].to_owned()
}

fn suffix_chars_after(text: &str, byte_offset: usize, max_chars: usize) -> String {
    let start = byte_offset.min(text.len());
    let slice = &text[start..];
    slice.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_unicode_prefix_matches_reference() {
        let s = "a回路🌙e\u{301}。";
        for (end, _) in s.char_indices().chain([(s.len(), ' ')]) {
            for n in 0..10 {
                let chars: Vec<_> = s[..end].chars().collect();
                let expected: String = chars[chars.len().saturating_sub(n)..].iter().collect();
                assert_eq!(prefix_chars_before(s, end, n), expected);
            }
        }
    }


    fn span_of(text: &str, needle: &str) -> Span {
        let start = text.find(needle).expect("needle must exist");
        Span::new(start, start + needle.len())
    }

    #[test]
    fn hash_is_deterministic_32_hex() {
        let h1 = content_hash(b"moheng");
        let h2 = content_hash(b"moheng");
        let h3 = content_hash(b"moheng!");
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
        assert_eq!(h1.len(), 32);
        assert!(h1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn split_sections_tracks_hierarchy_and_ignores_fences() {
        let md = "preamble\n# Top\nbody\n```md\n## Fake\n```\n## Child\nchild body\n### Grand\ng\n# Second\ns2\n";
        let secs = split_sections(md);
        assert_eq!(secs.len(), 5);
        assert_eq!(secs[0].level, 0);
        assert_eq!(secs[0].heading_path, Vec::<String>::new());
        assert_eq!(secs[1].heading_path, vec!["Top"]);
        assert_eq!(secs[2].heading_path, vec!["Top", "Child"]);
        assert_eq!(secs[3].heading_path, vec!["Top", "Child", "Grand"]);
        assert_eq!(secs[4].heading_path, vec!["Second"]);

        let child_off = md.find("child body").unwrap();
        assert_eq!(heading_path_at(&secs, child_off), vec!["Top", "Child"]);
    }

    #[test]
    fn unchanged_fast_path() {
        let md = "# Spec\n\n最大缓存保持为 2048 个条目。\n";
        let anchor = create_anchor("spec.md", md, &[span_of(md, "最大缓存保持为 2048 个条目。")]);
        assert_eq!(
            relocate_anchor(&anchor, md),
            RelocateStatus::Unchanged {
                spans: anchor.spans.clone()
            }
        );
    }

    #[test]
    fn relocated_exact_after_offset_shift() {
        let old = "# Spec\n\n最大缓存保持为 2048 个条目。\n";
        let new = "# Spec\n\n新增说明段落用于推动偏移量。\n\n最大缓存保持为 2048 个条目。\n";
        let anchor = create_anchor("spec.md", old, &[span_of(old, "最大缓存保持为 2048 个条目。")]);
        match relocate_anchor(&anchor, new) {
            RelocateStatus::RelocatedExact {
                spans,
                heading_changed,
            } => {
                assert!(!heading_changed);
                assert_eq!(&new[spans[0].start..spans[0].end], anchor.quote);
            }
            other => panic!("expected RelocatedExact, got {other:?}"),
        }
    }

    #[test]
    fn exact_quote_with_added_suffix_qualifier_warns() {
        let old = "# Rules\n\n所有任务默认并行执行。后续继续记录日志。\n";
        let new = "# Rules\n\n所有任务默认并行执行。但仅限本实验有效。\n";
        let anchor = create_anchor("rules.md", old, &[span_of(old, "所有任务默认并行执行。")]);
        match relocate_anchor(&anchor, new) {
            RelocateStatus::RelocatedModified {
                semantic: SemanticChange::CriticalWarning(ws),
                ..
            } => {
                assert!(!ws.is_empty());
            }
            other => panic!("expected CriticalWarning, got {other:?}"),
        }
    }

    #[test]
    fn wording_and_number_edit_via_flanks() {
        let old = "# Config\n\n前缀保持不变用于锚定：最大缓存保持为 2048 个条目，后续上下文也很稳定用于界定边界。";
        let new = "# Config\n\n前缀保持不变用于锚定：最大缓存调整为 4096 个条目，后续上下文也很稳定用于界定边界。";
        let anchor = create_anchor("cfg.md", old, &[span_of(old, "最大缓存保持为 2048 个条目")]);
        match relocate_anchor(&anchor, new) {
            RelocateStatus::RelocatedModified {
                new_quote,
                semantic: SemanticChange::CriticalWarning(ws),
                confidence,
                ..
            } => {
                assert_eq!(new_quote, "最大缓存调整为 4096 个条目");
                assert!(confidence >= 0.75);
                assert!(ws.iter().any(|w| w.contains("2048") && w.contains("4096")));
            }
            other => panic!("expected RelocatedModified with number warning, got {other:?}"),
        }
    }

    #[test]
    fn negation_warning_in_chinese_and_english() {
        match classify_semantic_change("默认启用增量渲染。", "默认不再启用增量渲染。", "", "") {
            SemanticChange::CriticalWarning(ws) => {
                assert!(ws.iter().any(|w| w.contains("不再")));
            }
            other => panic!("expected CriticalWarning, got {other:?}"),
        }

        match classify_semantic_change(
            "Cache invalidation is enabled for all views.",
            "Cache invalidation is not enabled for all views.",
            "",
            "",
        ) {
            SemanticChange::CriticalWarning(ws) => {
                assert!(ws.iter().any(|w| w.contains("not")));
            }
            other => panic!("expected CriticalWarning, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_quote_ambiguous_vs_disambiguated() {
        let dup_same = "# A\n\n重复句子保持完全一致。\n\n# B\n\n重复句子保持完全一致。\n";
        let anchor_a = create_anchor(
            "dup.md",
            dup_same,
            &[span_of(dup_same, "重复句子保持完全一致。")],
        );
        // Shift document without changing context of either duplicate -> still disambiguated by heading A.
        let shifted = "# A\n\n前言。\n\n重复句子保持完全一致。\n\n# B\n\n重复句子保持完全一致。\n";
        match relocate_anchor(&anchor_a, shifted) {
            RelocateStatus::RelocatedExact { spans, .. } => {
                assert!(spans[0].start < shifted.find("# B").unwrap());
            }
            other => panic!("expected heading-disambiguated exact match, got {other:?}"),
        }

        // Remove headings & distinguishers so both duplicates are equally plausible -> Ambiguous.
        let plain_old = "同一段话在这里出现。";
        let plain_new = "同一段话在这里出现。\n\n同一段话在这里出现。\n";
        let anchor_plain = create_anchor("p.md", plain_old, &[span_of(plain_old, "同一段话在这里出现。")]);
        match relocate_anchor(&anchor_plain, plain_new) {
            RelocateStatus::Ambiguous { candidates } => {
                assert_eq!(candidates.len(), 2);
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
    }

    #[test]
    fn heading_rename_and_moved_section() {
        let old = "# OldTitle\n\n这里是跨章节迁移的独特证据句子，用于测试重定位。\n";
        let new = "# Other\n\n无关内容。\n\n# NewTitle\n\n这里是跨章节迁移的独特证据句子，用于测试重定位。\n";
        let anchor = create_anchor(
            "move.md",
            old,
            &[span_of(old, "这里是跨章节迁移的独特证据句子，用于测试重定位。")],
        );
        match relocate_anchor(&anchor, new) {
            RelocateStatus::RelocatedExact {
                spans,
                heading_changed,
            } => {
                assert!(heading_changed);
                assert_eq!(&new[spans[0].start..spans[0].end], anchor.quote);
            }
            other => panic!("expected RelocatedExact with heading_changed, got {other:?}"),
        }
    }

    #[test]
    fn deleted_quote_is_lost() {
        let old = "# Sec\n\n这条独特的证据语句将会被完全删除。\n\n另一段毫无关系的内容。\n";
        let new = "# Sec\n\n另一段毫无关系的内容。\n";
        let anchor = create_anchor("del.md", old, &[span_of(old, "这条独特的证据语句将会被完全删除。")]);
        match relocate_anchor(&anchor, new) {
            RelocateStatus::Lost { .. } => {}
            other => panic!("expected Lost, got {other:?}"),
        }
    }

    #[test]
    fn markdown_table_edit_relocates_with_ratio_warning() {
        let old = "# Metrics\n\n| 指标 | 基线 | 当前 |\n| --- | --- | --- |\n| 命中率 | 17/20 | 85% |\n";
        let new = "# Metrics\n\n| 指标 | 基线 | 当前 |\n| --- | --- | --- |\n| 命中率 | 15/20 | 75% |\n";
        let target = "| 命中率 | 17/20 | 85% |";
        let anchor = create_anchor("metrics.md", old, &[span_of(old, target)]);
        match relocate_anchor(&anchor, new) {
            RelocateStatus::RelocatedModified {
                new_quote,
                semantic: SemanticChange::CriticalWarning(ws),
                ..
            } => {
                assert_eq!(new_quote, "| 命中率 | 15/20 | 75% |");
                assert!(ws.iter().any(|w| w.contains("17/20") && w.contains("15/20")));
            }
            other => panic!("expected table edit CriticalWarning, got {other:?}"),
        }
    }

    #[test]
    fn latex_math_edit_relocates_and_flags_number() {
        let old = "# Math\n\n能量函数定义为 $E = \\alpha x^2 + 0.5 y$，满足收敛条件。\n";
        let new = "# Math\n\n能量函数定义为 $E = \\alpha x^2 + 0.9 y$，满足收敛条件。\n";
        let target = "$E = \\alpha x^2 + 0.5 y$";
        let anchor = create_anchor("math.md", old, &[span_of(old, target)]);
        match relocate_anchor(&anchor, new) {
            RelocateStatus::RelocatedModified {
                new_quote,
                semantic: SemanticChange::CriticalWarning(ws),
                ..
            } => {
                assert_eq!(new_quote, "$E = \\alpha x^2 + 0.9 y$");
                assert!(ws.iter().any(|w| w.contains("0.5") && w.contains("0.9")));
            }
            other => panic!("expected math edit CriticalWarning, got {other:?}"),
        }
    }
}

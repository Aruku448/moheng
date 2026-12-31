//! High-performance document search (Boyer-Moore-Horspool), heading outline
//! navigation, and character-accurate inline geometry helpers.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use crate::fonts::{FontSet, TextFace, quantize_em};
use crate::index::split_sections;
use crate::source::Source;
use crate::span::{DocRect, Span};

/// Options controlling document substring search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub max_matches: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            max_matches: 10_000,
        }
    }
}

/// Find all non-overlapping occurrences of `needle` in `haystack`, returning
/// UTF-8 byte [`Span`]s in ascending order, capped at `opts.max_matches`.
///
/// - Case-sensitive: Boyer-Moore-Horspool (BMH) over raw UTF-8 bytes
///   ($O(n/m)$ average time, zero extra heap allocation).
/// - Case-insensitive + ASCII needle: ASCII-folded BMH directly over
///   `haystack.as_bytes()` with zero allocation of a lowercased haystack.
/// - Case-insensitive + non-ASCII needle: streaming `char_indices()` scan
///   comparing `char::to_lowercase()` without allocating a lowercased haystack.
pub fn find_matches(haystack: &str, needle: &str, opts: SearchOptions) -> Vec<Span> {
    if needle.is_empty() || haystack.is_empty() || opts.max_matches == 0 {
        return Vec::new();
    }

    if opts.case_sensitive {
        find_bmh_exact(haystack.as_bytes(), needle.as_bytes(), opts.max_matches)
    } else if needle.is_ascii() {
        find_bmh_ascii_icase(haystack.as_bytes(), needle.as_bytes(), opts.max_matches)
    } else {
        find_unicode_icase(haystack, needle, opts.max_matches)
    }
}

/// Case-sensitive Boyer-Moore-Horspool over valid UTF-8 byte slices.
///
/// Valid UTF-8 sequences cannot false-match mid-codepoint because leading
/// bytes (`11xxxxxx`), continuation bytes (`10xxxxxx`), and ASCII bytes
/// (`0xxxxxxx`) are disjoint.
fn find_bmh_exact(haystack: &[u8], needle: &[u8], max_matches: usize) -> Vec<Span> {
    let m = needle.len();
    if m > haystack.len() {
        return Vec::new();
    }

    let mut shift = [m; 256];
    for (i, &b) in needle[..m - 1].iter().enumerate() {
        shift[b as usize] = m - 1 - i;
    }

    let mut out = Vec::new();
    let last = m - 1;
    let last_byte = needle[last];
    let prefix = &needle[..last];
    let limit = haystack.len() - m;
    let mut pos = 0;

    while pos <= limit {
        let hb = haystack[pos + last];
        if hb == last_byte && haystack[pos..pos + last] == *prefix {
            out.push(Span::new(pos, pos + m));
            if out.len() >= max_matches {
                break;
            }
            pos += m;
        } else {
            pos += shift[hb as usize];
        }
    }

    out
}

/// ASCII case-insensitive Boyer-Moore-Horspool directly over `haystack` bytes.
///
/// Because `needle` is strictly ASCII (`< 0x80`), it can never match inside a
/// multi-byte UTF-8 sequence (all of whose bytes are `>= 0x80`).
fn find_bmh_ascii_icase(haystack: &[u8], needle: &[u8], max_matches: usize) -> Vec<Span> {
    let m = needle.len();
    if m > haystack.len() {
        return Vec::new();
    }

    let mut shift = [m; 256];
    for (i, &b) in needle[..m - 1].iter().enumerate() {
        let d = m - 1 - i;
        shift[b.to_ascii_lowercase() as usize] = d;
        shift[b.to_ascii_uppercase() as usize] = d;
    }

    let mut out = Vec::new();
    let last = m - 1;
    let last_lower = needle[last].to_ascii_lowercase();
    let prefix = &needle[..last];
    let limit = haystack.len() - m;
    let mut pos = 0;

    while pos <= limit {
        let hb = haystack[pos + last];
        if hb.to_ascii_lowercase() == last_lower
            && haystack[pos..pos + last].eq_ignore_ascii_case(prefix)
        {
            out.push(Span::new(pos, pos + m));
            if out.len() >= max_matches {
                break;
            }
            pos += m;
        } else {
            pos += shift[hb as usize];
        }
    }

    out
}

/// Streaming Unicode case-insensitive search without allocating a lowercased
/// copy of `haystack`.
fn find_unicode_icase(haystack: &str, needle: &str, max_matches: usize) -> Vec<Span> {
    let needle_folded: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    if needle_folded.is_empty() {
        return Vec::new();
    }

    let first_target = needle_folded[0];
    let mut out = Vec::new();
    let mut next_allowed = 0usize;

    for (start_byte, first_ch) in haystack.char_indices() {
        if start_byte < next_allowed {
            continue;
        }

        let mut first_lower = first_ch.to_lowercase();
        if first_lower.next() != Some(first_target) {
            continue;
        }

        let mut ni = 1;
        let mut ok = true;
        for lc in first_lower {
            if ni >= needle_folded.len() || needle_folded[ni] != lc {
                ok = false;
                break;
            }
            ni += 1;
        }
        if !ok {
            continue;
        }

        let after_first = start_byte + first_ch.len_utf8();
        if ni == needle_folded.len() {
            out.push(Span::new(start_byte, after_first));
            if out.len() >= max_matches {
                break;
            }
            next_allowed = after_first;
            continue;
        }

        for (rel_idx, ch) in haystack[after_first..].char_indices() {
            for lc in ch.to_lowercase() {
                if ni >= needle_folded.len() || needle_folded[ni] != lc {
                    ok = false;
                    break;
                }
                ni += 1;
            }
            if !ok {
                break;
            }
            if ni == needle_folded.len() {
                let end_byte = after_first + rel_idx + ch.len_utf8();
                out.push(Span::new(start_byte, end_byte));
                next_allowed = end_byte;
                break;
            }
        }

        if out.len() >= max_matches {
            break;
        }
    }

    out
}

/// Binary-search (`O(log M)`) for the next or previous match relative to
/// `cursor_byte`, wrapping around at the ends of `matches`.
///
/// Assumes `matches` is sorted by `Span::start` ascending.
pub fn next_match_index(matches: &[Span], cursor_byte: usize, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }

    if forward {
        let idx = matches.partition_point(|m| m.start <= cursor_byte);
        Some(if idx < matches.len() { idx } else { 0 })
    } else {
        let idx = matches.partition_point(|m| m.start < cursor_byte);
        Some(if idx > 0 { idx - 1 } else { matches.len() - 1 })
    }
}

/// A single heading entry in the document outline tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    pub level: u8,
    pub title: String,
    pub span: Span,
    pub path: Vec<String>,
}

/// Build the document heading outline by wrapping [`crate::index::split_sections`]
/// and filtering out preamble (`level == 0`) sections.
pub fn build_outline(text: &str) -> Vec<OutlineEntry> {
    split_sections(text)
        .into_iter()
        .filter(|s| s.level > 0)
        .map(|s| OutlineEntry {
            level: s.level,
            title: s.title,
            span: s.span,
            path: s.heading_path,
        })
        .collect()
}

/// Binary-search (`O(log H)`) for the active outline entry containing or
/// preceding `byte_offset`. Returns `None` if `outline` is empty or
/// `byte_offset` precedes the first heading.
pub fn active_outline_index(outline: &[OutlineEntry], byte_offset: usize) -> Option<usize> {
    let idx = outline.partition_point(|e| e.span.start <= byte_offset);
    idx.checked_sub(1)
}

/// Compute the character-accurate bounding rectangle of the intersection
/// between a positioned text run and `target_span`.
///
/// If `run_span.len() != text.len()` (e.g. escaped characters or link syntax
/// where source bytes do not map 1:1 to rendered UTF-8 bytes), falls back
/// safely to the full run rectangle.
#[allow(clippy::too_many_arguments)]
pub fn text_sub_rect(
    text: &str,
    run_x: f32,
    baseline_y: f32,
    run_span: Span,
    target_span: Span,
    face: TextFace,
    em_px: f32,
    y_offset: f32,
    fonts: &FontSet,
) -> Option<DocRect> {
    if !run_span.intersects(target_span) {
        return None;
    }

    let (_, q_em) = quantize_em(em_px);
    let (asc, desc) = fonts.line_ascent_descent(face, q_em);
    let y = baseline_y - asc + y_offset;
    let h = asc + desc;

    if run_span.len() != text.len() {
        let total_w: f32 = fonts.run_width(text, face, q_em);
        return Some(DocRect::new(run_x, y, total_w.max(1.0), h));
    }

    let start_byte = run_span.start.max(target_span.start);
    let end_byte = run_span.end.min(target_span.end);
    if start_byte >= end_byte {
        return None;
    }

    let local_start = start_byte - run_span.start;
    let local_end = end_byte - run_span.start;

    let mut x0 = None;
    let mut x1 = 0.0_f32;
    for (byte_idx, ch, left, right) in fonts.positions(text, face, q_em) {
        if byte_idx >= local_end {
            break;
        }
        if byte_idx + ch.len_utf8() > local_start {
            x0.get_or_insert(left);
            x1 = right;
        }
    }
    let x0 = x0?;
    let x1 = x1.max(x0);

    Some(DocRect::new(run_x + x0, y, (x1 - x0).max(1.0), h))
}

/// Map a horizontal pixel coordinate `query_x` within a text run to the nearest
/// UTF-8 character boundary byte offset in `run_span`, using half-advance
/// midpoint snapping (`pen + adv * 0.5`) and clamping to
/// `[run_span.start, run_span.end]`.
pub fn x_to_char_byte(
    text: &str,
    run_x: f32,
    run_span: Span,
    query_x: f32,
    face: TextFace,
    em_px: f32,
    fonts: &FontSet,
) -> usize {
    if query_x <= run_x || text.is_empty() || run_span.is_empty() {
        return run_span.start;
    }

    let (_, q_em) = quantize_em(em_px);
    let rel_x = query_x - run_x;

    // Non-1:1 source mapping (escaped/link runs): snap safely to run endpoints
    // so we never return a mid-codepoint or syntactically invalid byte offset.
    if run_span.len() != text.len() {
        let total_w: f32 = fonts.run_width(text, face, q_em);
        return if rel_x < total_w * 0.5 {
            run_span.start
        } else {
            run_span.end
        };
    }

    for (byte_idx, _, left, right) in fonts.positions(text, face, q_em) {
        if rel_x < (left + right) * 0.5 {
            return run_span.start + byte_idx;
        }
    }

    run_span.end
}

/// Completed asynchronous search result tied to a specific document and request generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub doc_id: u64,
    pub generation: u64,
    pub query: String,
    pub matches: Vec<Span>,
}

struct SearchRequest {
    doc_id: u64,
    generation: u64,
    source: Source,
    query: String,
    opts: SearchOptions,
}

struct SearchShared {
    source: Source,
    doc_id: u64,
    generation: u64,
    pending: Option<SearchRequest>,
    result: Option<SearchResult>,
    shutdown: bool,
}

/// Bounded single-worker-thread asynchronous full-text search engine.
///
/// Maintains at most one pending request and one completed result so rapid
/// keystrokes coalesce into the latest query, stale results are discarded by
/// `(doc_id, generation)`, document switches invalidate in-flight work, and
/// dropping the worker joins the thread cleanly.
pub struct SearchWorker {
    shared: Arc<(Mutex<SearchShared>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl SearchWorker {
    /// Spawn the background search worker bound to `source`.
    ///
    /// `on_ready` is invoked (without holding the internal lock) only when a
    /// non-stale result is published.
    pub fn new<F>(source: Source, on_ready: F) -> Self
    where
        F: Fn() + Send + 'static,
    {
        let shared = Arc::new((
            Mutex::new(SearchShared {
                source,
                doc_id: 0,
                generation: 0,
                pending: None,
                result: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("moheng-search".to_string())
            .spawn(move || Self::worker_loop(worker_shared, on_ready))
            .expect("failed to spawn moheng-search worker thread");

        Self {
            shared,
            thread: Some(thread),
        }
    }

    fn worker_loop<F>(shared: Arc<(Mutex<SearchShared>, Condvar)>, on_ready: F)
    where
        F: Fn() + Send + 'static,
    {
        let (lock, cvar) = &*shared;
        loop {
            let req = {
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if state.shutdown {
                        return;
                    }
                    if let Some(req) = state.pending.take() {
                        break req;
                    }
                    state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            };

            let matches = find_matches(&req.source, &req.query, req.opts);

            let notify = {
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                if !state.shutdown
                    && state.doc_id == req.doc_id
                    && state.generation == req.generation
                {
                    state.result = Some(SearchResult {
                        doc_id: req.doc_id,
                        generation: req.generation,
                        query: req.query,
                        matches,
                    });
                    true
                } else {
                    false
                }
            };

            if notify {
                on_ready();
            }
        }
    }

    /// Return the active document identifier.
    pub fn current_doc_id(&self) -> u64 {
        let state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        state.doc_id
    }

    /// Return the latest request generation.
    pub fn current_generation(&self) -> u64 {
        let state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        state.generation
    }

    /// Replace the searched document and discard any pending or stale results.
    pub fn set_source(&self, source: Source) -> u64 {
        let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        state.source = source;
        state.doc_id = state.doc_id.wrapping_add(1);
        state.generation = state.generation.wrapping_add(1);
        state.pending = None;
        state.result = None;
        state.doc_id
    }

    /// Cancel any pending or in-flight search and clear unpolled results.
    pub fn cancel(&self) -> u64 {
        let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        state.generation = state.generation.wrapping_add(1);
        state.pending = None;
        state.result = None;
        state.generation
    }

    /// Submit a search request, coalescing over any unstarted pending request.
    ///
    /// Empty queries cancel in-flight work without waking the worker thread.
    pub fn request(&self, query: String, opts: SearchOptions) -> u64 {
        let (lock, cvar) = &*self.shared;
        let (generation, wake) = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.generation = state.generation.wrapping_add(1);
            state.result = None;
            if state.shutdown || query.is_empty() {
                state.pending = None;
                (state.generation, false)
            } else {
                state.pending = Some(SearchRequest {
                    doc_id: state.doc_id,
                    generation: state.generation,
                    source: state.source.clone(),
                    query,
                    opts,
                });
                (state.generation, true)
            }
        };
        if wake {
            cvar.notify_one();
        }
        generation
    }

    /// Take the latest completed result if it still matches `(doc_id, generation)`.
    pub fn poll(&self) -> Option<SearchResult> {
        let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        let res = state.result.take()?;
        if !state.shutdown && res.doc_id == state.doc_id && res.generation == state.generation {
            Some(res)
        } else {
            None
        }
    }

    /// Request shutdown and join the worker thread. Safe to call multiple times.
    pub fn shutdown(&mut self) {
        let (lock, cvar) = &*self.shared;
        {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            state.generation = state.generation.wrapping_add(1);
            state.pending = None;
            state.result = None;
        }
        cvar.notify_all();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SearchWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmh_exact_handles_empty_overlapping_and_max_matches() {
        let exact = SearchOptions {
            case_sensitive: true,
            max_matches: 10_000,
        };
        assert!(find_matches("hello", "", exact).is_empty());
        assert!(find_matches("", "hello", exact).is_empty());
        assert!(find_matches("hi", "hello", exact).is_empty());

        // Self-overlapping patterns match std::str::match_indices non-overlapping semantics.
        let cases = [
            ("ababa", "aba"),
            ("aaaa", "aa"),
            ("aaabaab", "aab"),
            ("abcabcabc", "abc"),
            ("mississippi", "issi"),
        ];
        for (hay, needle) in cases {
            let expected: Vec<Span> = hay
                .match_indices(needle)
                .map(|(s, m)| Span::new(s, s + m.len()))
                .collect();
            assert_eq!(find_matches(hay, needle, exact), expected);
        }

        // Strict max_matches cap.
        let capped = SearchOptions {
            case_sensitive: true,
            max_matches: 2,
        };
        assert_eq!(
            find_matches("aaaaa", "a", capped),
            vec![Span::new(0, 1), Span::new(1, 2)]
        );
        assert!(
            find_matches(
                "aaaaa",
                "a",
                SearchOptions {
                    case_sensitive: true,
                    max_matches: 0,
                }
            )
            .is_empty()
        );
    }

    #[test]
    fn bmh_large_haystack_matches_std_match_indices() {
        // Build a 120KB+ mixed ASCII + CJK haystack.
        let mut hay = String::with_capacity(130_000);
        for i in 0..2500 {
            hay.push_str("Moheng 墨衡 layout engine benchmark line ");
            if i % 17 == 0 {
                hay.push_str("needle_Target_AABAA ");
            }
            if i % 23 == 0 {
                hay.push_str("NEEDLE_target_aabaa ");
            }
            hay.push('\n');
        }
        assert!(hay.len() > 100_000);

        let exact = SearchOptions {
            case_sensitive: true,
            max_matches: 10_000,
        };
        for needle in ["needle_Target_AABAA", "墨衡", "aabaa", "benchmark"] {
            let expected: Vec<Span> = hay
                .match_indices(needle)
                .map(|(s, m)| Span::new(s, s + m.len()))
                .collect();
            assert_eq!(find_matches(&hay, needle, exact), expected);
        }

        // ASCII case-insensitive fast path vs lowercased reference.
        let icase = SearchOptions::default();
        let needle = "Needle_Target_AABAA";
        let lower_hay = hay.to_lowercase();
        let lower_needle = needle.to_lowercase();
        let expected_icase: Vec<Span> = lower_hay
            .match_indices(&lower_needle)
            .map(|(s, m)| Span::new(s, s + m.len()))
            .collect();
        assert_eq!(find_matches(&hay, needle, icase), expected_icase);
        assert!(expected_icase.len() > 200);
    }

    #[test]
    fn unicode_and_cjk_case_insensitive_search() {
        let icase = SearchOptions::default();

        // Mixed CJK + accented Latin + Greek.
        let doc = "第一段：墨衡 Moheng 与 Café 和 CAFÉ，以及 Αλφα / αλφα。";
        let cafe_matches = find_matches(doc, "café", icase);
        assert_eq!(cafe_matches.len(), 2);
        assert_eq!(&doc[cafe_matches[0].as_range()], "Café");
        assert_eq!(&doc[cafe_matches[1].as_range()], "CAFÉ");

        let greek_matches = find_matches(doc, "ΑΛΦΑ", icase);
        assert_eq!(greek_matches.len(), 2);
        assert_eq!(&doc[greek_matches[0].as_range()], "Αλφα");
        assert_eq!(&doc[greek_matches[1].as_range()], "αλφα");

        let cjk_matches = find_matches(doc, "墨衡 moheng", icase);
        assert_eq!(cjk_matches.len(), 1);
        assert_eq!(&doc[cjk_matches[0].as_range()], "墨衡 Moheng");
    }

    #[test]
    fn next_match_index_forward_and_backward_wrap_around() {
        assert_eq!(next_match_index(&[], 0, true), None);
        assert_eq!(next_match_index(&[], 0, false), None);

        let matches = vec![Span::new(10, 15), Span::new(30, 35), Span::new(50, 55)];

        // Forward traversal with wrap-around.
        assert_eq!(next_match_index(&matches, 0, true), Some(0));
        assert_eq!(next_match_index(&matches, 10, true), Some(1));
        assert_eq!(next_match_index(&matches, 20, true), Some(1));
        assert_eq!(next_match_index(&matches, 30, true), Some(2));
        assert_eq!(next_match_index(&matches, 50, true), Some(0));
        assert_eq!(next_match_index(&matches, 99, true), Some(0));

        // Backward traversal with wrap-around.
        assert_eq!(next_match_index(&matches, 0, false), Some(2));
        assert_eq!(next_match_index(&matches, 10, false), Some(2));
        assert_eq!(next_match_index(&matches, 20, false), Some(0));
        assert_eq!(next_match_index(&matches, 30, false), Some(0));
        assert_eq!(next_match_index(&matches, 50, false), Some(1));
        assert_eq!(next_match_index(&matches, 99, false), Some(2));
    }

    #[test]
    fn build_outline_and_active_outline_index() {
        let md = "Preamble text.\n\n# Intro\nHello\n\n## Details\n```md\n# Not a heading\n```\nBody\n\n# Conclusion\nEnd\n";
        let outline = build_outline(md);
        assert_eq!(outline.len(), 3);
        assert_eq!(outline[0].level, 1);
        assert_eq!(outline[0].title, "Intro");
        assert_eq!(outline[0].path, vec!["Intro"]);

        assert_eq!(outline[1].level, 2);
        assert_eq!(outline[1].title, "Details");
        assert_eq!(outline[1].path, vec!["Intro", "Details"]);

        assert_eq!(outline[2].level, 1);
        assert_eq!(outline[2].title, "Conclusion");
        assert_eq!(outline[2].path, vec!["Conclusion"]);

        // Preamble precedes the first heading.
        assert_eq!(active_outline_index(&outline, 0), None);
        assert_eq!(active_outline_index(&outline, outline[0].span.start - 1), None);

        // Exact heading starts and interior offsets.
        assert_eq!(active_outline_index(&outline, outline[0].span.start), Some(0));
        assert_eq!(active_outline_index(&outline, outline[1].span.start - 1), Some(0));
        assert_eq!(active_outline_index(&outline, outline[1].span.start), Some(1));
        assert_eq!(active_outline_index(&outline, outline[2].span.start), Some(2));
        assert_eq!(active_outline_index(&outline, md.len()), Some(2));
    }

    #[test]
    fn text_sub_rect_narrows_mid_line_span_and_handles_fallback() {
        let fonts = FontSet::load();
        let text = "The quick brown fox jumps over the lazy dog";
        let run_span = Span::new(100, 100 + text.len());
        let em_px = 16.0;

        let full_rect = text_sub_rect(
            text,
            50.0,
            120.0,
            run_span,
            run_span,
            TextFace::Regular,
            em_px,
            10.0,
            &fonts,
        )
        .expect("full span should produce rect");

        // Mid-line word "brown fox" (bytes 10..19 inside text).
        let word_start = text.find("brown fox").unwrap();
        let word_end = word_start + "brown fox".len();
        let target_span = Span::new(run_span.start + word_start, run_span.start + word_end);

        let sub_rect = text_sub_rect(
            text,
            50.0,
            120.0,
            run_span,
            target_span,
            TextFace::Regular,
            em_px,
            10.0,
            &fonts,
        )
        .expect("mid-line span should produce rect");

        assert!(sub_rect.x > full_rect.x);
        assert!(sub_rect.right() < full_rect.right());
        assert!(sub_rect.w < full_rect.w);
        assert_eq!(sub_rect.y, full_rect.y);
        assert_eq!(sub_rect.h, full_rect.h);

        // Disjoint span returns None.
        assert!(
            text_sub_rect(
                text,
                50.0,
                120.0,
                run_span,
                Span::new(0, 10),
                TextFace::Regular,
                em_px,
                10.0,
                &fonts,
            )
            .is_none()
        );

        // Non-1:1 escaped/link run falls back to full run rect.
        let link_span = Span::new(200, 220);
        let fallback_rect = text_sub_rect(
            "click",
            50.0,
            120.0,
            link_span,
            Span::new(202, 205),
            TextFace::Regular,
            em_px,
            10.0,
            &fonts,
        )
        .expect("non-1:1 run should fall back to full rect");
        assert_eq!(fallback_rect.x, 50.0);
        assert!(fallback_rect.w >= 1.0);
    }

    #[test]
    fn x_to_char_byte_snaps_at_half_advance_midpoint() {
        let fonts = FontSet::load();
        let text = "AB中";
        let run_x = 20.0;
        let run_span = Span::new(10, 10 + text.len());
        let em_px = 16.0;
        let (_, q_em) = quantize_em(em_px);

        let adv_a = fonts.char_advance('A', TextFace::Regular, q_em);
        let adv_b = fonts.char_advance('B', TextFace::Regular, q_em);
        let adv_cjk = fonts.char_advance('中', TextFace::Regular, q_em);

        // Clamped to start.
        assert_eq!(
            x_to_char_byte(text, run_x, run_span, run_x - 5.0, TextFace::Regular, em_px, &fonts),
            10
        );
        // Just before midpoint of 'A' -> byte 10 ('A').
        assert_eq!(
            x_to_char_byte(
                text,
                run_x,
                run_span,
                run_x + adv_a * 0.49,
                TextFace::Regular,
                em_px,
                &fonts
            ),
            10
        );
        // Just past midpoint of 'A' -> byte 11 ('B').
        assert_eq!(
            x_to_char_byte(
                text,
                run_x,
                run_span,
                run_x + adv_a * 0.51,
                TextFace::Regular,
                em_px,
                &fonts
            ),
            11
        );
        // Just past midpoint of 'B' -> byte 12 ('中').
        assert_eq!(
            x_to_char_byte(
                text,
                run_x,
                run_span,
                run_x + adv_a + adv_b * 0.51,
                TextFace::Regular,
                em_px,
                &fonts
            ),
            12
        );
        // Just before midpoint of '中' -> still byte 12 (UTF-8 boundary).
        assert_eq!(
            x_to_char_byte(
                text,
                run_x,
                run_span,
                run_x + adv_a + adv_b + adv_cjk * 0.49,
                TextFace::Regular,
                em_px,
                &fonts
            ),
            12
        );
        // Past midpoint of '中' -> byte 15 (run_span.end).
        assert_eq!(
            x_to_char_byte(
                text,
                run_x,
                run_span,
                run_x + adv_a + adv_b + adv_cjk * 0.51,
                TextFace::Regular,
                em_px,
                &fonts
            ),
            15
        );
        // Far right -> clamped to run_span.end.
        assert_eq!(
            x_to_char_byte(text, run_x, run_span, run_x + 999.0, TextFace::Regular, em_px, &fonts),
            15
        );
    }

    fn wait_for_ready(rx: &std::sync::mpsc::Receiver<()>) {
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("timed out waiting for SearchWorker ready signal");
    }

    #[test]
    fn search_worker_returns_latest_matches_and_notifies() {
        let (tx, rx) = std::sync::mpsc::channel();
        let src = Source::from("Hello 墨衡 hello world");
        let worker = SearchWorker::new(src, move || {
            let _ = tx.send(());
        });

        let generation_id = worker.request("hello".to_string(), SearchOptions::default());
        wait_for_ready(&rx);

        let result = worker.poll().expect("expected completed search result");
        assert_eq!(result.doc_id, worker.current_doc_id());
        assert_eq!(result.generation, generation_id);
        assert_eq!(result.query, "hello");
        assert_eq!(result.matches, vec![Span::new(0, 5), Span::new(13, 18)]);
        assert!(worker.poll().is_none());
    }

    #[test]
    fn search_worker_coalesces_stale_requests_and_discards_old_results() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut doc = String::with_capacity(200_000);
        for _ in 0..5_000 {
            doc.push_str("alpha beta gamma 墨衡 delta epsilon ");
        }
        doc.push_str("FINAL_UNIQUE_TOKEN");

        let worker = SearchWorker::new(Source::from(doc), move || {
            let _ = tx.send(());
        });

        let _ = worker.request("alpha".to_string(), SearchOptions::default());
        let _ = worker.request("beta".to_string(), SearchOptions::default());
        let _ = worker.request("gamma".to_string(), SearchOptions::default());
        let latest_gen =
            worker.request("FINAL_UNIQUE_TOKEN".to_string(), SearchOptions::default());

        let mut latest_result = None;
        for _ in 0..4 {
            if let Ok(()) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
                if let Some(res) = worker.poll() {
                    latest_result = Some(res);
                    break;
                }
            } else {
                break;
            }
        }

        let res = latest_result.expect("expected latest coalesced result");
        assert_eq!(res.generation, latest_gen);
        assert_eq!(res.query, "FINAL_UNIQUE_TOKEN");
        assert_eq!(res.matches.len(), 1);
        assert!(worker.poll().is_none());
    }

    #[test]
    fn search_worker_switch_document_discards_previous_results() {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = SearchWorker::new(Source::from("old_doc_token old_doc_token"), move || {
            let _ = tx.send(());
        });

        let _old_gen = worker.request("old_doc_token".to_string(), SearchOptions::default());
        let new_doc_id = worker.set_source(Source::from("new_doc_token here"));
        assert!(new_doc_id > 0);
        assert!(worker.poll().is_none());

        let new_gen = worker.request("new_doc_token".to_string(), SearchOptions::default());
        wait_for_ready(&rx);

        let res = worker.poll().expect("expected new document result");
        assert_eq!(res.doc_id, new_doc_id);
        assert_eq!(res.generation, new_gen);
        assert_eq!(res.query, "new_doc_token");
        assert_eq!(res.matches, vec![Span::new(0, 13)]);
    }

    #[test]
    fn search_worker_cancel_and_empty_query_clear_results() {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = SearchWorker::new(Source::from("hello world"), move || {
            let _ = tx.send(());
        });

        let _ = worker.request("hello".to_string(), SearchOptions::default());
        wait_for_ready(&rx);
        let cancel_gen = worker.cancel();
        assert_eq!(worker.current_generation(), cancel_gen);
        assert!(worker.poll().is_none());

        let empty_gen = worker.request(String::new(), SearchOptions::default());
        assert!(empty_gen > cancel_gen);
        assert!(worker.poll().is_none());
    }

    #[test]
    fn search_worker_shutdown_is_idempotent_and_joins() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut worker = SearchWorker::new(Source::from("hello world"), move || {
            let _ = tx.send(());
        });
        let _ = worker.request("hello".to_string(), SearchOptions::default());
        worker.shutdown();
        worker.shutdown();
        let _ = worker.request("world".to_string(), SearchOptions::default());
        assert!(worker.poll().is_none());
    }
}

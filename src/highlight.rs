//! Zero-backtracking $O(n)$ deterministic syntax highlighter and $O(1)$-table
//! HTML entity decoder for Moheng (墨衡).
//!
//! Design invariants:
//! - Pure Rust `std`, zero regex, zero `HashMap` startup cost.
//! - Every emitted [`Token`] is a half-open UTF-8 byte range `[start, end)`
//!   with zero per-token string allocations.
//! - Output tokens are strictly sorted, non-overlapping, valid UTF-8 char
//!   boundaries, and cover the entire non-empty input seamlessly.
//! - Adjacent [`TokenKind::Plain`] runs are automatically coalesced.

use std::borrow::Cow;

use crate::span::Span;

/// Semantic token category for syntax highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Macro,
}

/// A highlighted token referencing a half-open UTF-8 byte range `[start, end)`
/// in the source line or code block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

impl Token {
    #[inline]
    pub const fn new(start: usize, end: usize, kind: TokenKind) -> Self {
        Self { start, end, kind }
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    #[inline]
    pub const fn span(&self) -> Span {
        Span::new(self.start, self.end)
    }

    #[inline]
    pub fn as_str<'a>(&self, source: &'a str) -> &'a str {
        &source[self.start..self.end]
    }
}

/// Supported programming and markup languages for deterministic lexing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
    JsTs,
    Cpp,
    Shell,
    TomlYaml,
    Json,
    Sql,
    Wgsl,
    Plain,
}

impl Language {
    /// Map a fenced-code language tag (case-insensitive) to a [`Language`].
    ///
    /// Trims surrounding whitespace, strips any leading `.`, and takes the
    /// primary token before whitespace or `,` (e.g. `"rust,no_run"` -> `Rust`).
    pub fn from_tag(tag: &str) -> Self {
        let trimmed = tag.trim();
        let primary = trimmed
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .next()
            .unwrap_or("")
            .trim_start_matches('.');

        if primary.eq_ignore_ascii_case("rs") || primary.eq_ignore_ascii_case("rust") {
            Self::Rust
        } else if primary.eq_ignore_ascii_case("py")
            || primary.eq_ignore_ascii_case("python")
            || primary.eq_ignore_ascii_case("python3")
            || primary.eq_ignore_ascii_case("py3")
        {
            Self::Python
        } else if primary.eq_ignore_ascii_case("js")
            || primary.eq_ignore_ascii_case("ts")
            || primary.eq_ignore_ascii_case("tsx")
            || primary.eq_ignore_ascii_case("jsx")
            || primary.eq_ignore_ascii_case("javascript")
            || primary.eq_ignore_ascii_case("typescript")
            || primary.eq_ignore_ascii_case("mjs")
            || primary.eq_ignore_ascii_case("cjs")
        {
            Self::JsTs
        } else if primary.eq_ignore_ascii_case("c")
            || primary.eq_ignore_ascii_case("cpp")
            || primary.eq_ignore_ascii_case("c++")
            || primary.eq_ignore_ascii_case("cc")
            || primary.eq_ignore_ascii_case("cxx")
            || primary.eq_ignore_ascii_case("h")
            || primary.eq_ignore_ascii_case("hpp")
            || primary.eq_ignore_ascii_case("hh")
            || primary.eq_ignore_ascii_case("hxx")
        {
            Self::Cpp
        } else if primary.eq_ignore_ascii_case("sh")
            || primary.eq_ignore_ascii_case("bash")
            || primary.eq_ignore_ascii_case("zsh")
            || primary.eq_ignore_ascii_case("shell")
            || primary.eq_ignore_ascii_case("ps1")
            || primary.eq_ignore_ascii_case("powershell")
            || primary.eq_ignore_ascii_case("pwsh")
            || primary.eq_ignore_ascii_case("fish")
        {
            Self::Shell
        } else if primary.eq_ignore_ascii_case("toml")
            || primary.eq_ignore_ascii_case("yaml")
            || primary.eq_ignore_ascii_case("yml")
        {
            Self::TomlYaml
        } else if primary.eq_ignore_ascii_case("json")
            || primary.eq_ignore_ascii_case("jsonc")
            || primary.eq_ignore_ascii_case("json5")
        {
            Self::Json
        } else if primary.eq_ignore_ascii_case("sql")
            || primary.eq_ignore_ascii_case("postgresql")
            || primary.eq_ignore_ascii_case("postgres")
            || primary.eq_ignore_ascii_case("sqlite")
            || primary.eq_ignore_ascii_case("mysql")
        {
            Self::Sql
        } else if primary.eq_ignore_ascii_case("wgsl")
            || primary.eq_ignore_ascii_case("glsl")
            || primary.eq_ignore_ascii_case("hlsl")
            || primary.eq_ignore_ascii_case("vert")
            || primary.eq_ignore_ascii_case("frag")
        {
            Self::Wgsl
        } else {
            Self::Plain
        }
    }

    #[inline]
    const fn supports_slash_line_comment(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::JsTs | Self::Cpp | Self::Wgsl | Self::Json
        )
    }

    #[inline]
    const fn supports_hash_line_comment(self) -> bool {
        matches!(self, Self::Python | Self::Shell | Self::TomlYaml)
    }

    #[inline]
    const fn supports_dash_line_comment(self) -> bool {
        matches!(self, Self::Sql)
    }

    #[inline]
    const fn supports_block_comment(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::JsTs | Self::Cpp | Self::Wgsl | Self::Json | Self::Sql
        )
    }

    #[inline]
    const fn supports_backtick_string(self) -> bool {
        matches!(self, Self::JsTs | Self::Shell)
    }

    #[inline]
    const fn supports_single_quote_string(self) -> bool {
        matches!(
            self,
            Self::Python | Self::JsTs | Self::Shell | Self::TomlYaml | Self::Sql | Self::Cpp
        )
    }

    #[inline]
    const fn supports_at_decorator(self) -> bool {
        matches!(self, Self::Python | Self::JsTs | Self::Wgsl)
    }

    #[inline]
    const fn supports_pascal_types(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::Python | Self::JsTs | Self::Cpp | Self::Wgsl
        )
    }
}

/// Highlight a single line of source code in strict $O(n)$ time with zero
/// backtracking and zero per-token string allocations.
///
/// `in_block_comment` carries multi-line `/* ... */` state across consecutive
/// lines of the same code block.
pub fn highlight_line(lang: Language, line: &str, in_block_comment: &mut bool) -> Vec<Token> {
    if line.is_empty() {
        return Vec::new();
    }
    let mut tokens = Vec::with_capacity(8);
    highlight_line_into(lang, line, 0, in_block_comment, &mut tokens);
    tokens
}

/// Highlight a multi-line code block in a single pass, preserving exact UTF-8
/// byte offsets into `code` (including newline bytes).
pub fn highlight_code(lang: Language, code: &str) -> Vec<Token> {
    if code.is_empty() {
        return Vec::new();
    }
    if lang == Language::Plain {
        return vec![Token::new(0, code.len(), TokenKind::Plain)];
    }

    let mut tokens = Vec::with_capacity(code.len() / 8 + 4);
    let mut in_block_comment = false;
    let bytes = code.as_bytes();
    let mut line_start = 0;

    while line_start < bytes.len() {
        let mut line_end = line_start;
        while line_end < bytes.len() && bytes[line_end] != b'\n' {
            line_end += 1;
        }
        let has_newline = line_end < bytes.len();
        let content_end = if line_end > line_start && bytes[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };

        if content_end > line_start {
            highlight_line_into(
                lang,
                &code[line_start..content_end],
                line_start,
                &mut in_block_comment,
                &mut tokens,
            );
        }

        let next_start = if has_newline { line_end + 1 } else { line_end };
        if next_start > content_end {
            let nl_kind = if in_block_comment {
                TokenKind::Comment
            } else {
                TokenKind::Plain
            };
            push_token(&mut tokens, content_end, next_start, nl_kind);
        }
        line_start = next_start;
    }

    tokens
}

fn highlight_line_into(
    lang: Language,
    line: &str,
    base: usize,
    in_block_comment: &mut bool,
    tokens: &mut Vec<Token>,
) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return;
    }

    if lang == Language::Plain {
        push_token(tokens, base, base + len, TokenKind::Plain);
        return;
    }

    let mut i = 0;

    // Continue an open multi-line block comment from a previous line.
    if *in_block_comment && lang.supports_block_comment() {
        if let Some(end_idx) = find_block_comment_end(bytes, 0) {
            push_token(tokens, base, base + end_idx, TokenKind::Comment);
            *in_block_comment = false;
            i = end_idx;
        } else {
            push_token(tokens, base, base + len, TokenKind::Comment);
            return;
        }
    }

    while i < len {
        let b = bytes[i];

        // 1. Block comment start: `/* ... */`
        if lang.supports_block_comment() && b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            if let Some(end_idx) = find_block_comment_end(bytes, i + 2) {
                push_token(tokens, base + i, base + end_idx, TokenKind::Comment);
                i = end_idx;
            } else {
                push_token(tokens, base + i, base + len, TokenKind::Comment);
                *in_block_comment = true;
                return;
            }
            continue;
        }

        // 2. Line comments: `//`, `#`, `--`
        if lang.supports_slash_line_comment() && b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            push_token(tokens, base + i, base + len, TokenKind::Comment);
            return;
        }
        if lang.supports_hash_line_comment() && b == b'#' {
            let is_shell_comment = lang != Language::Shell
                || i == 0
                || bytes[i - 1].is_ascii_whitespace()
                || matches!(bytes[i - 1], b';' | b'|' | b'&' | b'(' | b')');
            if is_shell_comment {
                push_token(tokens, base + i, base + len, TokenKind::Comment);
                return;
            }
        }
        if lang.supports_dash_line_comment() && b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            push_token(tokens, base + i, base + len, TokenKind::Comment);
            return;
        }

        // 3. Double-quoted string literal: `"..."`
        if b == b'"' {
            let end = scan_quoted(bytes, i, b'"', true);
            push_token(tokens, base + i, base + end, TokenKind::String);
            i = end;
            continue;
        }

        // 4. Backtick template/command string: `` `...` ``
        if b == b'`' && lang.supports_backtick_string() {
            let end = scan_quoted(bytes, i, b'`', true);
            push_token(tokens, base + i, base + end, TokenKind::String);
            i = end;
            continue;
        }

        // 5. Single quote: Rust char literal vs lifetime, or string/char literal
        if b == b'\'' {
            if lang == Language::Rust {
                let (end, kind) = scan_rust_single_quote(bytes, i);
                push_token(tokens, base + i, base + end, kind);
                i = end;
                continue;
            } else if lang.supports_single_quote_string() {
                let allow_escape = lang != Language::Shell;
                let end = scan_quoted(bytes, i, b'\'', allow_escape);
                push_token(tokens, base + i, base + end, TokenKind::String);
                i = end;
                continue;
            }
        }

        // 6. Rust raw string `r"..."` (1-byte lookahead, zero backtracking)
        if lang == Language::Rust && b == b'r' && i + 1 < len && bytes[i + 1] == b'"' {
            let end = scan_quoted(bytes, i + 1, b'"', false);
            push_token(tokens, base + i, base + end, TokenKind::String);
            i = end;
            continue;
        }

        // 7. Rust attributes (`#[...]`, `#![...]`) and C/C++ preprocessor (`#include`, `#define`)
        if b == b'#' {
            if lang == Language::Rust {
                let is_attr = (i + 1 < len && bytes[i + 1] == b'[')
                    || (i + 2 < len && bytes[i + 1] == b'!' && bytes[i + 2] == b'[');
                if is_attr {
                    let end = scan_rust_attribute(bytes, i);
                    push_token(tokens, base + i, base + end, TokenKind::Macro);
                    i = end;
                    continue;
                }
            } else if lang == Language::Cpp {
                let mut j = i + 1;
                while j < len && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                if j < len && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
                    while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                        j += 1;
                    }
                    push_token(tokens, base + i, base + j, TokenKind::Macro);
                    i = j;
                    continue;
                }
            }
        }

        // 8. Decorators / WGSL attributes: `@decorator`, `@vertex`, `@binding`
        if b == b'@'
            && lang.supports_at_decorator()
            && i + 1 < len
            && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
        {
            let mut j = i + 2;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            push_token(tokens, base + i, base + j, TokenKind::Macro);
            i = j;
            continue;
        }

        // 9. Shell / PowerShell CLI flags: `--flag`, `--long-flag`, `-x`, `-Force`
        if lang == Language::Shell
            && b == b'-'
            && (i == 0
                || bytes[i - 1].is_ascii_whitespace()
                || matches!(bytes[i - 1], b'(' | b'[' | b';' | b'|' | b'&'))
        {
            let is_long_flag = i + 2 < len
                && bytes[i + 1] == b'-'
                && (bytes[i + 2].is_ascii_alphanumeric() || bytes[i + 2] == b'_');
            let is_short_flag = i + 1 < len && bytes[i + 1].is_ascii_alphabetic();
            if is_long_flag || is_short_flag {
                let mut j = if is_long_flag { i + 3 } else { i + 2 };
                while j < len
                    && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
                {
                    j += 1;
                }
                push_token(tokens, base + i, base + j, TokenKind::Macro);
                i = j;
                continue;
            }
        }

        // 10. Numeric literals (decimal, hex, binary, octal, float with exponent, `_` separators)
        if b.is_ascii_digit() {
            let end = scan_number(lang, bytes, i);
            push_token(tokens, base + i, base + end, TokenKind::Number);
            i = end;
            continue;
        }

        // 11. Identifiers, keywords, types, and Rust `foo!` macros
        if b.is_ascii_alphabetic() || b == b'_' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }

            if lang == Language::Rust
                && j < len
                && bytes[j] == b'!'
                && !(j + 1 < len && bytes[j + 1] == b'=')
            {
                push_token(tokens, base + i, base + j + 1, TokenKind::Macro);
                i = j + 1;
                continue;
            }

            let word = &line[i..j];
            let kind = classify_identifier(lang, word);
            push_token(tokens, base + i, base + j, kind);
            i = j;
            continue;
        }

        // 12. Any other ASCII or multi-byte UTF-8 character -> Plain (coalesced)
        let ch_len = utf8_char_len(b);
        push_token(tokens, base + i, base + i + ch_len, TokenKind::Plain);
        i += ch_len;
    }
}

#[inline]
fn push_token(tokens: &mut Vec<Token>, start: usize, end: usize, kind: TokenKind) {
    if start >= end {
        return;
    }
    if kind == TokenKind::Plain {
        if let Some(last) = tokens.last_mut() {
            if last.kind == TokenKind::Plain && last.end == start {
                last.end = end;
                return;
            }
        }
    }
    tokens.push(Token::new(start, end, kind));
}

#[inline]
const fn utf8_char_len(first_byte: u8) -> usize {
    if first_byte < 0x80 {
        1
    } else if first_byte < 0xE0 {
        2
    } else if first_byte < 0xF0 {
        3
    } else {
        4
    }
}

/// Find the byte index immediately *after* the closing `*/`, starting at `from`.
#[inline]
fn find_block_comment_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return Some(i + 2);
        }
        i += 1;
    }
    None
}

/// Scan a quoted string starting at `start` (where `bytes[start] == quote`)
/// until the matching unescaped closing `quote` or end-of-line.
fn scan_quoted(bytes: &[u8], start: usize, quote: u8, allow_escape: bool) -> usize {
    let len = bytes.len();
    let mut j = start + 1;
    while j < len {
        let b = bytes[j];
        if allow_escape && b == b'\\' {
            j += 1;
            if j < len {
                j += utf8_char_len(bytes[j]);
            }
        } else if b == quote {
            return j + 1;
        } else {
            j += utf8_char_len(b);
        }
    }
    len
}

/// Distinguish Rust char literals (`'a'`, `'\n'`, `'\u{1F600}'`, `'中'`) from
/// lifetimes (`'a`, `'static`, `'_`) in $O(1)$ lookahead with zero backtracking.
fn scan_rust_single_quote(bytes: &[u8], start: usize) -> (usize, TokenKind) {
    let len = bytes.len();
    if start + 1 >= len {
        return (len, TokenKind::Plain);
    }

    // Escaped char literal: `'\n'`, `'\\'`, `'\x7f'`, `'\u{...}'`
    if bytes[start + 1] == b'\\' {
        let mut j = start + 2;
        if j < len {
            j += utf8_char_len(bytes[j]);
        }
        while j < len && bytes[j] != b'\'' {
            j += utf8_char_len(bytes[j]);
        }
        if j < len && bytes[j] == b'\'' {
            j += 1;
        }
        return (j, TokenKind::String);
    }

    // Single-character literal: `'x'` (ASCII or multi-byte UTF-8)
    let first_ch_len = utf8_char_len(bytes[start + 1]);
    let after_ch = start + 1 + first_ch_len;
    if bytes[start + 1] != b'\'' && after_ch < len && bytes[after_ch] == b'\'' {
        return (after_ch + 1, TokenKind::String);
    }

    // Lifetime: `'a`, `'static`, `'_`, `'foo_1`
    if bytes[start + 1].is_ascii_alphabetic() || bytes[start + 1] == b'_' {
        let mut j = start + 2;
        while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
            j += 1;
        }
        return (j, TokenKind::Type);
    }

    // Unmatched standalone `'`
    (start + 1, TokenKind::Plain)
}

/// Scan a Rust attribute `#[...]` or `#![...]` on a single line.
fn scan_rust_attribute(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut j = start + 1;
    if j < len && bytes[j] == b'!' {
        j += 1;
    }
    let mut depth: usize = 0;
    while j < len {
        match bytes[j] {
            b'[' => {
                depth += 1;
                j += 1;
            }
            b']' => {
                j += 1;
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return j;
                }
            }
            b'"' => {
                j = scan_quoted(bytes, j, b'"', true);
            }
            b => {
                j += utf8_char_len(b);
            }
        }
    }
    len
}

/// Scan a numeric literal starting at `start` (`bytes[start].is_ascii_digit()`).
fn scan_number(lang: Language, bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut j = start;
    let allow_cpp_sep = lang == Language::Cpp;

    if bytes[j] == b'0' && j + 1 < len {
        match bytes[j + 1] {
            b'x' | b'X' => {
                j += 2;
                while j < len
                    && (bytes[j].is_ascii_hexdigit()
                        || bytes[j] == b'_'
                        || (allow_cpp_sep
                            && bytes[j] == b'\''
                            && j + 1 < len
                            && bytes[j + 1].is_ascii_hexdigit()))
                {
                    j += 1;
                }
                return consume_number_suffix(bytes, j);
            }
            b'b' | b'B' => {
                j += 2;
                while j < len
                    && (matches!(bytes[j], b'0' | b'1' | b'_')
                        || (allow_cpp_sep
                            && bytes[j] == b'\''
                            && j + 1 < len
                            && matches!(bytes[j + 1], b'0' | b'1')))
                {
                    j += 1;
                }
                return consume_number_suffix(bytes, j);
            }
            b'o' | b'O' => {
                j += 2;
                while j < len
                    && (matches!(bytes[j], b'0'..=b'7' | b'_')
                        || (allow_cpp_sep
                            && bytes[j] == b'\''
                            && j + 1 < len
                            && matches!(bytes[j + 1], b'0'..=b'7')))
                {
                    j += 1;
                }
                return consume_number_suffix(bytes, j);
            }
            _ => {}
        }
    }

    // Integer part
    while j < len
        && (bytes[j].is_ascii_digit()
            || bytes[j] == b'_'
            || (allow_cpp_sep
                && bytes[j] == b'\''
                && j + 1 < len
                && bytes[j + 1].is_ascii_digit()))
    {
        j += 1;
    }

    // Fractional part (only consume `.` if followed by a digit so `0..10` and `1.abs()` stay intact)
    if j + 1 < len && bytes[j] == b'.' && bytes[j + 1].is_ascii_digit() {
        j += 1;
        while j < len
            && (bytes[j].is_ascii_digit()
                || bytes[j] == b'_'
                || (allow_cpp_sep
                    && bytes[j] == b'\''
                    && j + 1 < len
                    && bytes[j + 1].is_ascii_digit()))
        {
            j += 1;
        }
    }

    // Scientific exponent: `e10`, `E-3`, `e+5`
    if j < len && matches!(bytes[j], b'e' | b'E') {
        let exp_valid = (j + 1 < len && bytes[j + 1].is_ascii_digit())
            || (j + 2 < len
                && matches!(bytes[j + 1], b'+' | b'-')
                && bytes[j + 2].is_ascii_digit());
        if exp_valid {
            j += 1;
            if j < len && matches!(bytes[j], b'+' | b'-') {
                j += 1;
            }
            while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
                j += 1;
            }
        }
    }

    consume_number_suffix(bytes, j)
}

#[inline]
fn consume_number_suffix(bytes: &[u8], mut j: usize) -> usize {
    if j < bytes.len() && bytes[j].is_ascii_alphabetic() {
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
            j += 1;
        }
    }
    j
}

fn classify_identifier(lang: Language, word: &str) -> TokenKind {
    if is_keyword(lang, word) {
        return TokenKind::Keyword;
    }
    if is_builtin_type(lang, word)
        || (lang.supports_pascal_types() && is_pascal_case(word))
    {
        return TokenKind::Type;
    }
    TokenKind::Plain
}

#[inline]
fn is_pascal_case(word: &str) -> bool {
    let bytes = word.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_uppercase() {
        return false;
    }
    bytes[1..].iter().any(|b| b.is_ascii_lowercase())
}

#[inline]
fn lookup_sorted(table: &[&str], word: &str) -> bool {
    table.binary_search(&word).is_ok()
}

/// Case-insensitive `binary_search` against an all-lowercase sorted table using
/// a stack buffer (zero heap allocation).
fn lookup_sorted_ascii_lowercase(table: &[&str], word: &str) -> bool {
    let bytes = word.as_bytes();
    if bytes.len() > 32 {
        return false;
    }
    let mut buf = [0u8; 32];
    for (dst, &src) in buf.iter_mut().zip(bytes.iter()) {
        *dst = src.to_ascii_lowercase();
    }
    // SAFETY: ASCII lowercasing preserves valid UTF-8.
    let lower = std::str::from_utf8(&buf[..bytes.len()]).unwrap_or("");
    table.binary_search(&lower).is_ok()
}

fn is_keyword(lang: Language, word: &str) -> bool {
    match lang {
        Language::Rust => lookup_sorted(RUST_KEYWORDS, word),
        Language::Python => lookup_sorted(PYTHON_KEYWORDS, word),
        Language::JsTs => lookup_sorted(JSTS_KEYWORDS, word),
        Language::Cpp => lookup_sorted(CPP_KEYWORDS, word),
        Language::Shell => lookup_sorted(SHELL_KEYWORDS, word),
        Language::TomlYaml => lookup_sorted(TOML_YAML_KEYWORDS, word),
        Language::Json => lookup_sorted(JSON_KEYWORDS, word),
        Language::Sql => lookup_sorted_ascii_lowercase(SQL_KEYWORDS, word),
        Language::Wgsl => lookup_sorted(WGSL_KEYWORDS, word),
        Language::Plain => false,
    }
}

fn is_builtin_type(lang: Language, word: &str) -> bool {
    match lang {
        Language::Rust => lookup_sorted(RUST_TYPES, word),
        Language::Python => lookup_sorted(PYTHON_TYPES, word),
        Language::JsTs => lookup_sorted(JSTS_TYPES, word),
        Language::Cpp => lookup_sorted(CPP_TYPES, word),
        Language::Sql => lookup_sorted_ascii_lowercase(SQL_TYPES, word),
        Language::Wgsl => lookup_sorted(WGSL_TYPES, word),
        Language::Shell | Language::TomlYaml | Language::Json | Language::Plain => false,
    }
}

// ============================================================================
// Sorted Static Keyword & Type Tables (verified strictly ascending by tests)
// ============================================================================

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
    "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];

const RUST_TYPES: &[&str] = &[
    "Arc", "Box", "Cow", "Option", "Rc", "Result", "Self", "String", "Vec", "bool", "char", "f32",
    "f64", "i128", "i16", "i32", "i64", "i8", "isize", "str", "u128", "u16", "u32", "u64", "u8",
    "usize",
];

const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case", "class",
    "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if",
    "import", "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return",
    "try", "while", "with", "yield",
];

const PYTHON_TYPES: &[&str] = &[
    "bool",
    "bytearray",
    "bytes",
    "complex",
    "dict",
    "float",
    "frozenset",
    "int",
    "list",
    "object",
    "range",
    "set",
    "str",
    "tuple",
    "type",
];

const JSTS_KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "declare",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "keyof",
    "let",
    "module",
    "namespace",
    "new",
    "null",
    "of",
    "package",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];

const JSTS_TYPES: &[&str] = &[
    "Array",
    "Date",
    "Map",
    "Promise",
    "Record",
    "Set",
    "any",
    "bigint",
    "boolean",
    "never",
    "number",
    "object",
    "string",
    "symbol",
    "undefined",
    "unknown",
];

const CPP_KEYWORDS: &[&str] = &[
    "alignas",
    "alignof",
    "auto",
    "break",
    "case",
    "catch",
    "class",
    "co_await",
    "co_return",
    "co_yield",
    "concept",
    "const",
    "consteval",
    "constexpr",
    "constinit",
    "continue",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "explicit",
    "export",
    "extern",
    "false",
    "for",
    "friend",
    "goto",
    "if",
    "inline",
    "mutable",
    "namespace",
    "new",
    "noexcept",
    "nullptr",
    "operator",
    "private",
    "protected",
    "public",
    "register",
    "requires",
    "return",
    "sizeof",
    "static",
    "static_assert",
    "static_cast",
    "struct",
    "switch",
    "template",
    "this",
    "throw",
    "true",
    "try",
    "typedef",
    "typeid",
    "typename",
    "union",
    "using",
    "virtual",
    "volatile",
    "while",
];

const CPP_TYPES: &[&str] = &[
    "bool",
    "char",
    "char16_t",
    "char32_t",
    "char8_t",
    "double",
    "float",
    "int",
    "int16_t",
    "int32_t",
    "int64_t",
    "int8_t",
    "long",
    "ptrdiff_t",
    "short",
    "signed",
    "size_t",
    "string",
    "string_view",
    "uint16_t",
    "uint32_t",
    "uint64_t",
    "uint8_t",
    "unsigned",
    "vector",
    "void",
    "wchar_t",
];

const SHELL_KEYWORDS: &[&str] = &[
    "break", "case", "continue", "do", "done", "elif", "else", "esac", "exit", "export", "fi",
    "for", "function", "if", "in", "local", "param", "readonly", "return", "select", "set",
    "shift", "source", "then", "trap", "unset", "until", "while",
];

const TOML_YAML_KEYWORDS: &[&str] = &["false", "inf", "nan", "null", "true"];

const JSON_KEYWORDS: &[&str] = &["false", "null", "true"];

const SQL_KEYWORDS: &[&str] = &[
    "all",
    "alter",
    "and",
    "as",
    "asc",
    "between",
    "by",
    "case",
    "check",
    "constraint",
    "create",
    "cross",
    "default",
    "delete",
    "desc",
    "distinct",
    "drop",
    "else",
    "end",
    "exists",
    "false",
    "foreign",
    "from",
    "full",
    "group",
    "having",
    "in",
    "index",
    "inner",
    "insert",
    "into",
    "is",
    "join",
    "key",
    "left",
    "like",
    "limit",
    "not",
    "null",
    "offset",
    "on",
    "or",
    "order",
    "outer",
    "primary",
    "references",
    "right",
    "select",
    "set",
    "table",
    "then",
    "true",
    "union",
    "unique",
    "update",
    "values",
    "view",
    "when",
    "where",
    "with",
];

const SQL_TYPES: &[&str] = &[
    "bigint",
    "blob",
    "bool",
    "boolean",
    "char",
    "date",
    "datetime",
    "decimal",
    "double",
    "float",
    "int",
    "integer",
    "json",
    "jsonb",
    "numeric",
    "real",
    "serial",
    "smallint",
    "text",
    "time",
    "timestamp",
    "uuid",
    "varchar",
];

const WGSL_KEYWORDS: &[&str] = &[
    "alias",
    "break",
    "case",
    "const",
    "const_assert",
    "continue",
    "continuing",
    "default",
    "diagnostic",
    "discard",
    "else",
    "enable",
    "false",
    "fn",
    "for",
    "if",
    "in",
    "layout",
    "let",
    "loop",
    "out",
    "override",
    "private",
    "read",
    "read_write",
    "requires",
    "return",
    "storage",
    "struct",
    "switch",
    "true",
    "uniform",
    "var",
    "while",
    "workgroup",
    "write",
];

const WGSL_TYPES: &[&str] = &[
    "array",
    "atomic",
    "bool",
    "f16",
    "f32",
    "float",
    "i32",
    "int",
    "mat2x2",
    "mat2x3",
    "mat2x4",
    "mat3x2",
    "mat3x3",
    "mat3x4",
    "mat4",
    "mat4x2",
    "mat4x3",
    "mat4x4",
    "ptr",
    "sampler",
    "sampler_comparison",
    "texture_1d",
    "texture_2d",
    "texture_2d_array",
    "texture_3d",
    "texture_cube",
    "texture_depth_2d",
    "texture_storage_2d",
    "u32",
    "uint",
    "vec2",
    "vec2f",
    "vec2i",
    "vec2u",
    "vec3",
    "vec3f",
    "vec3i",
    "vec3u",
    "vec4",
    "vec4f",
    "vec4i",
    "vec4u",
    "void",
];

// ============================================================================
// HTML Entity Decoder
// ============================================================================

/// Maximum length of an HTML entity body between `&` and `;` (bounds lookahead
/// to $O(1)$ per `&`, guaranteeing strict $O(n)$ worst-case complexity).
const MAX_ENTITY_BODY_LEN: usize = 12;

/// Sorted static lookup table of common named HTML entities.
const NAMED_ENTITIES: &[(&str, &str)] = &[
    ("amp", "&"),
    ("apos", "'"),
    ("bull", "\u{2022}"),
    ("copy", "\u{00A9}"),
    ("darr", "\u{2193}"),
    ("divide", "\u{00F7}"),
    ("gt", ">"),
    ("harr", "\u{2194}"),
    ("hellip", "\u{2026}"),
    ("larr", "\u{2190}"),
    ("ldquo", "\u{201C}"),
    ("lsquo", "\u{2018}"),
    ("lt", "<"),
    ("mdash", "\u{2014}"),
    ("middot", "\u{00B7}"),
    ("nbsp", "\u{00A0}"),
    ("ndash", "\u{2013}"),
    ("plusmn", "\u{00B1}"),
    ("quot", "\""),
    ("rarr", "\u{2192}"),
    ("rdquo", "\u{201D}"),
    ("reg", "\u{00AE}"),
    ("rsquo", "\u{2019}"),
    ("times", "\u{00D7}"),
    ("trade", "\u{2122}"),
    ("uarr", "\u{2191}"),
];

/// Decode HTML named and numeric entities (`&amp;`, `&mdash;`, `&#123;`,
/// `&#x1F600;`) in strict $O(n)$ time.
///
/// Zero-allocation fast path: returns `Cow::Borrowed(input)` immediately when
/// `input` contains no `&` (or no decodable entity). Unknown or malformed
/// `&...` sequences are preserved verbatim.
pub fn decode_html_entities(input: &str) -> Cow<'_, str> {
    if !input.contains('&') {
        return Cow::Borrowed(input);
    }

    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out: Option<String> = None;
    let mut last_copied = 0;
    let mut i = 0;

    while i < len {
        if bytes[i] != b'&' {
            i += 1;
            continue;
        }

        // Bounded lookahead for `;` within MAX_ENTITY_BODY_LEN bytes.
        let search_limit = (i + 1 + MAX_ENTITY_BODY_LEN).min(len);
        let mut semi = None;
        let mut j = i + 1;
        while j < search_limit {
            match bytes[j] {
                b';' => {
                    semi = Some(j);
                    break;
                }
                b'&' | b' ' | b'\t' | b'\n' | b'\r' | b'<' => break,
                _ => j += 1,
            }
        }

        if let Some(semi_idx) = semi {
            let body = &input[i + 1..semi_idx];
            if let Some(decoded) = decode_entity_body(body) {
                let buf = out.get_or_insert_with(|| String::with_capacity(len));
                buf.push_str(&input[last_copied..i]);
                match decoded {
                    DecodedEntity::Str(s) => buf.push_str(s),
                    DecodedEntity::Char(c) => buf.push(c),
                }
                i = semi_idx + 1;
                last_copied = i;
                continue;
            }
        }

        i += 1;
    }

    match out {
        Some(mut buf) => {
            buf.push_str(&input[last_copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(input),
    }
}

enum DecodedEntity {
    Str(&'static str),
    Char(char),
}

fn decode_entity_body(body: &str) -> Option<DecodedEntity> {
    if body.is_empty() {
        return None;
    }

    if let Some(rest) = body.strip_prefix('#') {
        let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(hex, 16).ok()?
        } else {
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            rest.parse::<u32>().ok()?
        };
        if code == 0 {
            return None;
        }
        return char::from_u32(code).map(DecodedEntity::Char);
    }

    NAMED_ENTITIES
        .binary_search_by_key(&body, |&(name, _)| name)
        .ok()
        .map(|idx| DecodedEntity::Str(NAMED_ENTITIES[idx].1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verify all strict token invariants for a single line or code block:
    /// sorted, non-overlapping, valid UTF-8 boundaries, no adjacent Plain runs,
    /// and exact lossless reconstruction of the input string.
    fn assert_invariants(input: &str, tokens: &[Token]) {
        if input.is_empty() {
            assert!(tokens.is_empty(), "empty input must yield empty tokens");
            return;
        }

        let mut prev_end = 0;
        let mut prev_kind: Option<TokenKind> = None;
        let mut reconstructed = String::with_capacity(input.len());

        for &tok in tokens {
            assert!(tok.start < tok.end, "token must be non-empty: {tok:?}");
            assert_eq!(
                tok.start, prev_end,
                "tokens must be contiguous without gaps or overlaps: prev_end={prev_end}, tok={tok:?}"
            );
            assert!(
                input.is_char_boundary(tok.start) && input.is_char_boundary(tok.end),
                "token bounds must be valid UTF-8 boundaries: {tok:?}"
            );
            if prev_kind == Some(TokenKind::Plain) {
                assert_ne!(
                    tok.kind,
                    TokenKind::Plain,
                    "adjacent Plain tokens must be coalesced"
                );
            }
            reconstructed.push_str(&input[tok.start..tok.end]);
            prev_end = tok.end;
            prev_kind = Some(tok.kind);
        }

        assert_eq!(prev_end, input.len(), "tokens must cover entire input");
        assert_eq!(reconstructed, input, "concatenation must equal input verbatim");
    }

    fn collect_pairs<'a>(input: &'a str, tokens: &[Token]) -> Vec<(&'a str, TokenKind)> {
        tokens.iter().map(|t| (t.as_str(input), t.kind)).collect()
    }

    #[test]
    fn all_static_tables_are_strictly_sorted() {
        let word_tables: &[(&str, &[&str])] = &[
            ("RUST_KEYWORDS", RUST_KEYWORDS),
            ("RUST_TYPES", RUST_TYPES),
            ("PYTHON_KEYWORDS", PYTHON_KEYWORDS),
            ("PYTHON_TYPES", PYTHON_TYPES),
            ("JSTS_KEYWORDS", JSTS_KEYWORDS),
            ("JSTS_TYPES", JSTS_TYPES),
            ("CPP_KEYWORDS", CPP_KEYWORDS),
            ("CPP_TYPES", CPP_TYPES),
            ("SHELL_KEYWORDS", SHELL_KEYWORDS),
            ("TOML_YAML_KEYWORDS", TOML_YAML_KEYWORDS),
            ("JSON_KEYWORDS", JSON_KEYWORDS),
            ("SQL_KEYWORDS", SQL_KEYWORDS),
            ("SQL_TYPES", SQL_TYPES),
            ("WGSL_KEYWORDS", WGSL_KEYWORDS),
            ("WGSL_TYPES", WGSL_TYPES),
        ];

        for &(name, table) in word_tables {
            for w in table.windows(2) {
                assert!(
                    w[0] < w[1],
                    "table {name} is not strictly sorted: {:?} >= {:?}",
                    w[0],
                    w[1]
                );
            }
        }

        for w in NAMED_ENTITIES.windows(2) {
            assert!(
                w[0].0 < w[1].0,
                "NAMED_ENTITIES is not strictly sorted: {:?} >= {:?}",
                w[0].0,
                w[1].0
            );
        }
    }

    #[test]
    fn language_from_tag_mapping() {
        assert_eq!(Language::from_tag("rs"), Language::Rust);
        assert_eq!(Language::from_tag("RUST,no_run"), Language::Rust);
        assert_eq!(Language::from_tag("py"), Language::Python);
        assert_eq!(Language::from_tag("Python"), Language::Python);
        assert_eq!(Language::from_tag("tsx"), Language::JsTs);
        assert_eq!(Language::from_tag("TypeScript"), Language::JsTs);
        assert_eq!(Language::from_tag("c++"), Language::Cpp);
        assert_eq!(Language::from_tag("hpp"), Language::Cpp);
        assert_eq!(Language::from_tag("bash"), Language::Shell);
        assert_eq!(Language::from_tag("PowerShell"), Language::Shell);
        assert_eq!(Language::from_tag("ps1"), Language::Shell);
        assert_eq!(Language::from_tag("yml"), Language::TomlYaml);
        assert_eq!(Language::from_tag("toml"), Language::TomlYaml);
        assert_eq!(Language::from_tag("jsonc"), Language::Json);
        assert_eq!(Language::from_tag("SQL"), Language::Sql);
        assert_eq!(Language::from_tag("wgsl"), Language::Wgsl);
        assert_eq!(Language::from_tag("glsl"), Language::Wgsl);
        assert_eq!(Language::from_tag("unknown"), Language::Plain);
        assert_eq!(Language::from_tag(""), Language::Plain);
    }

    #[test]
    fn rust_lifetimes_char_literals_macros_and_block_comments() {
        let mut in_comment = false;

        let line1 = "pub fn parse<'a>(s: &'a str, c: char) -> Result<usize, MyErr> {";
        let t1 = highlight_line(Language::Rust, line1, &mut in_comment);
        assert_invariants(line1, &t1);
        assert!(!in_comment);
        let pairs1 = collect_pairs(line1, &t1);
        assert!(pairs1.contains(&("pub", TokenKind::Keyword)));
        assert!(pairs1.contains(&("fn", TokenKind::Keyword)));
        assert!(pairs1.contains(&("'a", TokenKind::Type)));
        assert!(pairs1.contains(&("str", TokenKind::Type)));
        assert!(pairs1.contains(&("Result", TokenKind::Type)));
        assert!(pairs1.contains(&("usize", TokenKind::Type)));
        assert!(pairs1.contains(&("MyErr", TokenKind::Type)));
        assert!(!pairs1.iter().any(|(_, k)| *k == TokenKind::String));

        let line2 = "    let ch = 'a'; let esc = '\\n'; let cjk = '墨'; println!(\"hi\", 0xff_u32);";
        let t2 = highlight_line(Language::Rust, line2, &mut in_comment);
        assert_invariants(line2, &t2);
        let pairs2 = collect_pairs(line2, &t2);
        assert!(pairs2.contains(&("'a'", TokenKind::String)));
        assert!(pairs2.contains(&("'\\n'", TokenKind::String)));
        assert!(pairs2.contains(&("'墨'", TokenKind::String)));
        assert!(pairs2.contains(&("println!", TokenKind::Macro)));
        assert!(pairs2.contains(&("\"hi\"", TokenKind::String)));
        assert!(pairs2.contains(&("0xff_u32", TokenKind::Number)));

        // Multi-line block comment across 3 lines
        let c1 = "let x = 1.5e-3; /* start block";
        let tc1 = highlight_line(Language::Rust, c1, &mut in_comment);
        assert_invariants(c1, &tc1);
        assert!(in_comment);
        assert!(collect_pairs(c1, &tc1).contains(&("1.5e-3", TokenKind::Number)));
        assert!(collect_pairs(c1, &tc1).contains(&("/* start block", TokenKind::Comment)));

        let c2 = "still inside comment with \"string\" and fn";
        let tc2 = highlight_line(Language::Rust, c2, &mut in_comment);
        assert_invariants(c2, &tc2);
        assert!(in_comment);
        assert_eq!(tc2.len(), 1);
        assert_eq!(tc2[0].kind, TokenKind::Comment);

        let c3 = "end comment */ #[derive(Debug)] let y = 0b1010;";
        let tc3 = highlight_line(Language::Rust, c3, &mut in_comment);
        assert_invariants(c3, &tc3);
        assert!(!in_comment);
        let pairs3 = collect_pairs(c3, &tc3);
        assert!(pairs3.contains(&("end comment */", TokenKind::Comment)));
        assert!(pairs3.contains(&("#[derive(Debug)]", TokenKind::Macro)));
        assert!(pairs3.contains(&("let", TokenKind::Keyword)));
        assert!(pairs3.contains(&("0b1010", TokenKind::Number)));
    }

    #[test]
    fn shell_and_powershell_flags_comments_and_strings() {
        let mut in_comment = false;

        let bash = "cargo build --release -p moheng \"hello world\" # build 墨衡";
        let tb = highlight_line(Language::Shell, bash, &mut in_comment);
        assert_invariants(bash, &tb);
        let pb = collect_pairs(bash, &tb);
        assert!(pb.contains(&("--release", TokenKind::Macro)));
        assert!(pb.contains(&("-p", TokenKind::Macro)));
        assert!(pb.contains(&("\"hello world\"", TokenKind::String)));
        assert!(pb.contains(&("# build 墨衡", TokenKind::Comment)));

        let ps = "if ($true) { Get-ChildItem -Path 'C:\\Users' -Recurse } # ps1";
        let tp = highlight_line(Language::Shell, ps, &mut in_comment);
        assert_invariants(ps, &tp);
        let pp = collect_pairs(ps, &tp);
        assert!(pp.contains(&("if", TokenKind::Keyword)));
        assert!(pp.contains(&("-Path", TokenKind::Macro)));
        assert!(pp.contains(&("'C:\\Users'", TokenKind::String)));
        assert!(pp.contains(&("-Recurse", TokenKind::Macro)));
        assert!(pp.contains(&("# ps1", TokenKind::Comment)));
    }

    #[test]
    fn python_decorators_keywords_types_and_comments() {
        let mut in_comment = false;

        let line1 = "@dataclass";
        let t1 = highlight_line(Language::Python, line1, &mut in_comment);
        assert_invariants(line1, &t1);
        assert_eq!(collect_pairs(line1, &t1), vec![("@dataclass", TokenKind::Macro)]);

        let line2 = "def scale(x: float, n: int = 1_000) -> bool: # calc";
        let t2 = highlight_line(Language::Python, line2, &mut in_comment);
        assert_invariants(line2, &t2);
        let p2 = collect_pairs(line2, &t2);
        assert!(p2.contains(&("def", TokenKind::Keyword)));
        assert!(p2.contains(&("float", TokenKind::Type)));
        assert!(p2.contains(&("int", TokenKind::Type)));
        assert!(p2.contains(&("1_000", TokenKind::Number)));
        assert!(p2.contains(&("bool", TokenKind::Type)));
        assert!(p2.contains(&("# calc", TokenKind::Comment)));
    }

    #[test]
    fn jsts_cpp_toml_json_sql_wgsl_and_plain() {
        let mut in_comment = false;

        // JS/TS template string
        let js = "export const msg: string = `hi ${name}`; // note";
        let tjs = highlight_line(Language::JsTs, js, &mut in_comment);
        assert_invariants(js, &tjs);
        let pjs = collect_pairs(js, &tjs);
        assert!(pjs.contains(&("export", TokenKind::Keyword)));
        assert!(pjs.contains(&("const", TokenKind::Keyword)));
        assert!(pjs.contains(&("string", TokenKind::Type)));
        assert!(pjs.contains(&("`hi ${name}`", TokenKind::String)));
        assert!(pjs.contains(&("// note", TokenKind::Comment)));

        // C++ preprocessor + digit separator
        let cpp = "#include <vector> // constexpr int n = 1'000;";
        let tcpp = highlight_line(Language::Cpp, cpp, &mut in_comment);
        assert_invariants(cpp, &tcpp);
        let pcpp = collect_pairs(cpp, &tcpp);
        assert!(pcpp.contains(&("#include", TokenKind::Macro)));
        assert!(pcpp.contains(&("// constexpr int n = 1'000;", TokenKind::Comment)));

        // JSON / JSONC
        let json = "{\"count\": 42, \"ok\": true, \"nil\": null} // jsonc";
        let tjson = highlight_line(Language::Json, json, &mut in_comment);
        assert_invariants(json, &tjson);
        let pjson = collect_pairs(json, &tjson);
        assert!(pjson.contains(&("\"count\"", TokenKind::String)));
        assert!(pjson.contains(&("42", TokenKind::Number)));
        assert!(pjson.contains(&("true", TokenKind::Keyword)));
        assert!(pjson.contains(&("null", TokenKind::Keyword)));
        assert!(pjson.contains(&("// jsonc", TokenKind::Comment)));

        // TOML/YAML
        let toml = "enabled = true # toggle";
        let ttoml = highlight_line(Language::TomlYaml, toml, &mut in_comment);
        assert_invariants(toml, &ttoml);
        let ptoml = collect_pairs(toml, &ttoml);
        assert!(ptoml.contains(&("true", TokenKind::Keyword)));
        assert!(ptoml.contains(&("# toggle", TokenKind::Comment)));

        // SQL (case-insensitive keywords & types + `--` comment)
        let sql = "SELECT id, CAST(x AS VARCHAR) FROM users WHERE active = TRUE -- filter";
        let tsql = highlight_line(Language::Sql, sql, &mut in_comment);
        assert_invariants(sql, &tsql);
        let psql = collect_pairs(sql, &tsql);
        assert!(psql.contains(&("SELECT", TokenKind::Keyword)));
        assert!(psql.contains(&("VARCHAR", TokenKind::Type)));
        assert!(psql.contains(&("FROM", TokenKind::Keyword)));
        assert!(psql.contains(&("WHERE", TokenKind::Keyword)));
        assert!(psql.contains(&("TRUE", TokenKind::Keyword)));
        assert!(psql.contains(&("-- filter", TokenKind::Comment)));

        // WGSL
        let wgsl = "@vertex fn vs_main(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32>";
        let twgsl = highlight_line(Language::Wgsl, wgsl, &mut in_comment);
        assert_invariants(wgsl, &twgsl);
        let pwgsl = collect_pairs(wgsl, &twgsl);
        assert!(pwgsl.contains(&("@vertex", TokenKind::Macro)));
        assert!(pwgsl.contains(&("fn", TokenKind::Keyword)));
        assert!(pwgsl.contains(&("@location", TokenKind::Macro)));
        assert!(pwgsl.contains(&("vec3", TokenKind::Type)));
        assert!(pwgsl.contains(&("f32", TokenKind::Type)));
        assert!(pwgsl.contains(&("@builtin", TokenKind::Macro)));
        assert!(pwgsl.contains(&("vec4", TokenKind::Type)));

        // Plain
        let plain = "plain text 墨衡 123";
        let tplain = highlight_line(Language::Plain, plain, &mut in_comment);
        assert_invariants(plain, &tplain);
        assert_eq!(tplain, vec![Token::new(0, plain.len(), TokenKind::Plain)]);
    }

    #[test]
    fn highlight_code_multiline_invariants() {
        let code = "fn main() {\n    /* multi\n       line */\n    let x: u32 = 42;\n}\n";
        let tokens = highlight_code(Language::Rust, code);
        assert_invariants(code, &tokens);
        let pairs = collect_pairs(code, &tokens);
        assert!(pairs.contains(&("fn", TokenKind::Keyword)));
        assert!(pairs.contains(&("/* multi", TokenKind::Comment)));
        assert!(pairs.contains(&("       line */", TokenKind::Comment)));
        assert!(pairs.contains(&("u32", TokenKind::Type)));
        assert!(pairs.contains(&("42", TokenKind::Number)));
    }

    #[test]
    fn html_entities_zero_alloc_fast_path() {
        let plain = "No ampersands here — 墨衡 renders fast!";
        let res = decode_html_entities(plain);
        assert!(matches!(res, Cow::Borrowed(_)));
        assert_eq!(res.as_ref(), plain);

        // Even with an `&` that isn't a valid entity, zero allocation occurs.
        let no_entity = "Tom & Jerry &unknown; &&&";
        let res2 = decode_html_entities(no_entity);
        assert!(matches!(res2, Cow::Borrowed(_)));
        assert_eq!(res2.as_ref(), no_entity);
    }

    #[test]
    fn html_entities_named_numeric_and_malformed() {
        assert_eq!(
            decode_html_entities("&lt;div&gt;A &amp; B&lt;/div&gt;").as_ref(),
            "<div>A & B</div>"
        );
        assert_eq!(
            decode_html_entities("&quot;hello&quot; &apos;world&apos;").as_ref(),
            "\"hello\" 'world'"
        );
        assert_eq!(
            decode_html_entities("a&mdash;b&ndash;c&hellip;&nbsp;d").as_ref(),
            "a\u{2014}b\u{2013}c\u{2026}\u{00A0}d"
        );
        assert_eq!(
            decode_html_entities("&copy;&reg;&trade;&times;&divide;&plusmn;").as_ref(),
            "\u{00A9}\u{00AE}\u{2122}\u{00D7}\u{00F7}\u{00B1}"
        );
        assert_eq!(
            decode_html_entities("&larr;&rarr;&uarr;&darr;&harr;&middot;&bull;").as_ref(),
            "\u{2190}\u{2192}\u{2191}\u{2193}\u{2194}\u{00B7}\u{2022}"
        );
        assert_eq!(
            decode_html_entities("&lsquo;a&rsquo; &ldquo;b&rdquo;").as_ref(),
            "\u{2018}a\u{2019} \u{201C}b\u{201D}"
        );

        // Decimal & hex numeric entities
        assert_eq!(decode_html_entities("&#65;&#x42;&#X43;").as_ref(), "ABC");
        assert_eq!(decode_html_entities("&#22696;&#x8861;").as_ref(), "墨衡");

        // Malformed / surrogate / invalid code points passed through untouched
        assert_eq!(
            decode_html_entities("&foo; &#; &#x; &#0; &#xD800; &#99999999; &amp").as_ref(),
            "&foo; &#; &#x; &#0; &#xD800; &#99999999; &amp"
        );
    }
}

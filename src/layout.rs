//! Cached document layout engine with CJK kinsoku shori (禁则处理) and baseline-aligned inline math.

use std::sync::Arc;

use crate::config::RemoteImagePolicy;
use crate::fonts::{AdvanceCache, FontSet, TextFace, is_cjk_char, quantize_em};
use crate::highlight::{Language, TokenKind, highlight_line};
use crate::images::{DecodedImage, ImageCache, ImageState, fit_box};
use crate::markdown::{Block, Document, Inline};
use crate::math::{CachedFormula, MathEngine};
use crate::span::{DocRect, Span};
use crate::theme::{Rgba, Theme, ThemePalette};

/// Configurable typography & color options for layout (theme, zoom, page width).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutOptions {
    pub palette: ThemePalette,
    pub zoom: f32,
    pub max_page_width: f32,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            palette: ThemePalette::paper(),
            zoom: 1.0,
            max_page_width: Theme::MAX_PAGE_WIDTH,
        }
    }
}

/// Characters forbidden at the start of a line (行头禁则 / kinsoku start).
#[inline]
pub fn is_no_line_start(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '）'
            | '》'
            | '】'
            | '」'
            | '』'
            | '〉'
            | '〕'
            | '〗'
            | '〙'
            | '〛'
            | '”'
            | '’'
            | '…'
            | '—'
            | '·'
            | '～'
            | '％'
            | '‰'
            | '℃'
            | '℉'
            | '．'
            | ']'
            | ')'
            | '}'
            | '>'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
            | '%'
    )
}

/// Fullwidth CJK punctuation whitespace class `(left_ws_em, right_ws_em)` per CLREQ.
#[inline]
fn cjk_punct_ws(ch: char) -> Option<(f32, f32)> {
    if is_cjk_opening_punct(ch) {
        Some((0.45, 0.05))
    } else if matches!(ch, '！' | '？' | '：' | '；') {
        Some((0.25, 0.25))
    } else if is_cjk_closing_punct(ch) {
        Some((0.05, 0.45))
    } else {
        None
    }
}

/// Fullwidth CJK opening punctuation (CLREQ).
#[inline]
pub fn is_cjk_opening_punct(ch: char) -> bool {
    matches!(
        ch,
        '（' | '《' | '【' | '「' | '『' | '〈' | '〔' | '〖' | '〘' | '〚' | '“' | '‘'
    )
}

/// Fullwidth CJK closing/separating punctuation (CLREQ).
#[inline]
pub fn is_cjk_closing_punct(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '）'
            | '》'
            | '】'
            | '」'
            | '』'
            | '〉'
            | '〕'
            | '〗'
            | '〙'
            | '〛'
            | '”'
            | '’'
    )
}

/// Trailing fullwidth punctuation allowed to hang slightly into the right margin.
#[inline]
pub fn is_hangable_punct(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。' | '、' | '；' | '：' | '！' | '？' | '”' | '’' | '）' | '》' | '】' | '」' | '』'
    )
}

/// Characters forbidden at the end of a line (行尾禁则 / kinsoku end).
#[inline]
pub fn is_no_line_end(ch: char) -> bool {
    matches!(
        ch,
        '（' | '《'
            | '【'
            | '「'
            | '『'
            | '〈'
            | '〔'
            | '〖'
            | '〘'
            | '〚'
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

#[derive(Debug, Clone)]
pub enum LayoutElement {
    /// Filled rounded/plain rectangle background (code blocks, math cards, quotes, rules, table rows).
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Rgba,
        radius: f32,
        border_color: Option<Rgba>,
        border_width: f32,
        span: Span,
    },
    /// A single horizontal line (heading underline, horizontal rule, table border).
    HLine {
        x: f32,
        y: f32,
        w: f32,
        thickness: f32,
        color: Rgba,
    },
    /// Positioned text run sharing a single baseline.
    Text {
        x: f32,
        baseline_y: f32,
        text: String,
        face: TextFace,
        em_px: f32,
        color: Rgba,
        span: Span,
    },
    /// Positioned math formula (inline or display) anchored by its baseline.
    Math {
        x: f32,
        baseline_y: f32,
        formula: Arc<CachedFormula>,
        span: Span,
    },
    /// Positioned external image decoded as premultiplied RGBA8.
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        image: Arc<DecodedImage>,
        span: Span,
    },
}

/// Interactive hyperlink bounding region in chunk-local (or translated document) coordinates.
#[derive(Debug, Clone)]
pub struct LinkRegion {
    pub rect: DocRect,
    pub url: String,
    pub span: Span,
}

pub struct CachedLayout {
    #[allow(dead_code)]
    pub scale_factor: f32,
    pub paper_x: f32,
    pub paper_y: f32,
    pub paper_w: f32,
    pub total_height: f32,
    pub elements: Vec<LayoutElement>,
    pub links: Vec<LinkRegion>,
}

enum AtomText {
    Char(char),
    Owned(String),
}

impl AtomText {
    #[inline]
    fn is_empty(&self) -> bool {
        match self {
            AtomText::Char(_) => false,
            AtomText::Owned(s) => s.is_empty(),
        }
    }

    #[inline]
    fn is_single_space(&self) -> bool {
        match self {
            AtomText::Char(c) => *c == ' ',
            AtomText::Owned(s) => s == " ",
        }
    }

    #[inline]
    fn push_into(&self, dst: &mut String) {
        match self {
            AtomText::Char(c) => dst.push(*c),
            AtomText::Owned(s) => dst.push_str(s),
        }
    }

    #[inline]
    fn into_string(self) -> String {
        match self {
            AtomText::Char(c) => {
                let mut s = String::with_capacity(c.len_utf8());
                s.push(c);
                s
            }
            AtomText::Owned(s) => s,
        }
    }
}

/// Atomic breakable token for inline line breaking.
enum Atom {
    GlyphRun {
        text: AtomText,
        face: TextFace,
        em_px: f32,
        color: Rgba,
        width: f32,
        ascent: f32,
        descent: f32,
        is_code: bool,
        is_space: bool,
        first_char: char,
        last_char: char,
        cjk_boundary: bool,
        span: Span,
        link_url: Option<Arc<str>>,
        is_strike: bool,
    },
    Math {
        formula: Arc<CachedFormula>,
        width: f32,
        span: Span,
    },
    Image {
        image: Arc<DecodedImage>,
        width: f32,
        height: f32,
        line_width: f32,
        span: Span,
    },
}

impl Atom {
    fn width(&self) -> f32 {
        match self {
            Atom::GlyphRun { width, .. } => *width,
            Atom::Math { width, .. } | Atom::Image { width, .. } => *width,
        }
    }

    fn is_space(&self) -> bool {
        matches!(self, Atom::GlyphRun { is_space: true, .. })
    }

    fn starts_no_start(&self) -> bool {
        match self {
            Atom::GlyphRun {
                first_char,
                is_code: false,
                ..
            } => is_no_line_start(*first_char),
            _ => false,
        }
    }

    fn ends_no_end(&self) -> bool {
        match self {
            Atom::GlyphRun {
                last_char,
                is_code: false,
                ..
            } => is_no_line_end(*last_char),
            _ => false,
        }
    }

    #[inline]
    fn line_start_indent(&self) -> f32 {
        match self {
            Atom::GlyphRun {
                first_char,
                em_px,
                is_code: false,
                ..
            } if is_cjk_opening_punct(*first_char) => *em_px * 0.35,
            _ => 0.0,
        }
    }

    #[inline]
    fn hanging_overhang(&self) -> f32 {
        match self {
            Atom::GlyphRun {
                last_char,
                em_px,
                is_code: false,
                ..
            } if is_hangable_punct(*last_char) => *em_px * 0.5,
            _ => 0.0,
        }
    }
}

#[allow(dead_code)]
pub fn build_layout(
    doc: &Document,
    viewport_w: u32,
    scale_factor: f32,
    fonts: &FontSet,
    math: &mut MathEngine,
) -> CachedLayout {
    let mut adv_cache = AdvanceCache::new();
    build_layout_with_cache(doc, viewport_w, scale_factor, fonts, math, &mut adv_cache)
}

pub fn build_layout_with_cache(
    doc: &Document,
    viewport_w: u32,
    scale_factor: f32,
    fonts: &FontSet,
    math: &mut MathEngine,
    adv_cache: &mut AdvanceCache,
) -> CachedLayout {
    let mut images = ImageCache::new(None);
    build_layout_with_cache_and_images(doc, viewport_w, scale_factor, fonts, math, adv_cache, &mut images)
}

pub fn build_layout_with_cache_and_images(
    doc: &Document,
    viewport_w: u32,
    scale_factor: f32,
    fonts: &FontSet,
    math: &mut MathEngine,
    adv_cache: &mut AdvanceCache,
    images: &mut ImageCache,
) -> CachedLayout {
    build_layout_with_options(
        doc,
        viewport_w,
        scale_factor,
        LayoutOptions::default(),
        fonts,
        math,
        adv_cache,
        images,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_layout_with_options(
    doc: &Document,
    viewport_w: u32,
    scale_factor: f32,
    opts: LayoutOptions,
    fonts: &FontSet,
    math: &mut MathEngine,
    adv_cache: &mut AdvanceCache,
    images: &mut ImageCache,
) -> CachedLayout {
    let base_sf = scale_factor.max(0.5);
    let sf = base_sf * opts.zoom.clamp(0.6, 2.4);
    let vw = viewport_w as f32;

    let desk_mx = (Theme::DESK_MARGIN_X * base_sf).min(vw * 0.04);
    let paper_w = (opts.max_page_width * base_sf).min((vw - desk_mx * 2.0).max(200.0 * base_sf));
    let paper_x = ((vw - paper_w) * 0.5).max(0.0);
    let paper_y = Theme::DESK_MARGIN_Y * base_sf;

    let pad_x = (Theme::PAGE_PADDING_X * base_sf).min(paper_w * 0.12);
    let content_x = paper_x + pad_x;
    let content_w = (paper_w - pad_x * 2.0).max(120.0 * base_sf);

    let mut cursor_y = paper_y + Theme::PAGE_PADDING_TOP * base_sf;
    let mut elements = Vec::new();
    let mut links = Vec::new();

    layout_blocks(
        &doc.blocks,
        content_x,
        content_w,
        sf,
        opts.palette.ink,
        &opts.palette,
        &mut cursor_y,
        &mut elements,
        &mut links,
        fonts,
        math,
        adv_cache,
        images,
    );

    let total_height =
        cursor_y + Theme::PAGE_PADDING_BOTTOM * base_sf + Theme::DESK_MARGIN_Y * base_sf;

    CachedLayout {
        scale_factor: base_sf,
        paper_x,
        paper_y,
        paper_w,
        total_height,
        elements,
        links,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_blocks(
    blocks: &[Block],
    x: f32,
    w: f32,
    sf: f32,
    base_color: Rgba,
    palette: &ThemePalette,
    cursor_y: &mut f32,
    elements: &mut Vec<LayoutElement>,
    links: &mut Vec<LinkRegion>,
    fonts: &FontSet,
    math: &mut MathEngine,
    adv_cache: &mut AdvanceCache,
    images: &mut ImageCache,
) {
    let base_em = quantize_em(Theme::BASE_FONT_SIZE * sf).1;

    for (idx, block) in blocks.iter().enumerate() {
        match block {
            Block::Heading {
                level,
                inlines,
                span: _,
            } => {
                if idx > 0 {
                    *cursor_y += match level {
                        1 => 22.0 * sf,
                        2 => 18.0 * sf,
                        _ => 12.0 * sf,
                    };
                }
                let em_px = quantize_em(Theme::heading_size(*level) * sf).1;
                let lines = wrap_inlines(
                    inlines,
                    TextFace::Bold,
                    em_px,
                    palette.heading_ink,
                    palette,
                    w,
                    sf,
                    true,
                    fonts,
                    math,
                    adv_cache,
                    images,
                );
                emit_lines(
                    lines,
                    x,
                    em_px,
                    Theme::HEADING_LINE_HEIGHT_RATIO,
                    sf,
                    true,
                    None,
                    palette,
                    cursor_y,
                    elements,
                    links,
                );
                if *level == 1 {
                    *cursor_y += 10.0 * sf;
                    // Refined vermilion seal accent + delicate full-width hairline.
                    elements.push(LayoutElement::HLine {
                        x,
                        y: *cursor_y,
                        w,
                        thickness: (1.0 * sf).max(1.0),
                        color: palette.rule,
                    });
                    elements.push(LayoutElement::Rect {
                        x,
                        y: *cursor_y - (1.25 * sf).max(1.0),
                        w: (48.0 * sf).min(w * 0.25),
                        h: (2.5 * sf).max(2.0),
                        color: palette.accent,
                        radius: (1.25 * sf).max(1.0),
                        border_color: None,
                        border_width: 0.0,
                        span: Span::empty(),
                    });
                    *cursor_y += 18.0 * sf;
                } else if *level == 2 {
                    *cursor_y += 6.0 * sf;
                    elements.push(LayoutElement::HLine {
                        x,
                        y: *cursor_y,
                        w,
                        thickness: (1.0 * sf).max(1.0),
                        color: palette.rule,
                    });
                    *cursor_y += 14.0 * sf;
                } else {
                    *cursor_y += 8.0 * sf;
                }
            }

            Block::Paragraph { inlines, span: _ } => {
                let lines = wrap_inlines(
                    inlines,
                    TextFace::Regular,
                    base_em,
                    base_color,
                    palette,
                    w,
                    sf,
                    true,
                    fonts,
                    math,
                    adv_cache,
                    images,
                );
                emit_lines(
                    lines,
                    x,
                    base_em,
                    Theme::LINE_HEIGHT_RATIO,
                    sf,
                    true,
                    Some(w),
                    palette,
                    cursor_y,
                    elements,
                    links,
                );
                *cursor_y += 12.0 * sf;
            }

            Block::DisplayMath { latex, span } => {
                *cursor_y += 8.0 * sf;
                let math_em = base_em * 1.12;
                let formula = math.get_or_layout(latex, true, math_em, base_color, fonts);
                let pad_y = 18.0 * sf;
                let pad_x = 18.0 * sf;

                if let Some(ref err) = formula.error {
                    let card_h = base_em * 2.2 + pad_y;
                    elements.push(LayoutElement::Rect {
                        x,
                        y: *cursor_y,
                        w,
                        h: card_h,
                        color: palette.math_bg,
                        radius: 6.0 * sf,
                        border_color: Some(palette.math_error_ink),
                        border_width: (1.0 * sf).max(1.0),
                        span: *span,
                    });
                    let (asc, _) =
                        fonts.line_ascent_descent(TextFace::Mono, Theme::CODE_FONT_SIZE * sf);
                    elements.push(LayoutElement::Text {
                        x: x + pad_x,
                        baseline_y: *cursor_y + pad_y * 0.5 + asc,
                        text: format!("{err}  |  {latex}"),
                        face: TextFace::Mono,
                        em_px: Theme::CODE_FONT_SIZE * sf,
                        color: palette.math_error_ink,
                        span: *span,
                    });
                    *cursor_y += card_h + 14.0 * sf;
                } else {
                    let formula_h = formula.height_px + formula.depth_px;
                    let card_h = formula_h + pad_y * 2.0;
                    elements.push(LayoutElement::Rect {
                        x,
                        y: *cursor_y,
                        w,
                        h: card_h,
                        color: palette.math_bg,
                        radius: 6.0 * sf,
                        border_color: Some(palette.math_border),
                        border_width: (1.0 * sf).max(1.0),
                        span: *span,
                    });
                    let fx = if formula.width_px + pad_x * 2.0 <= w {
                        x + (w - formula.width_px) * 0.5
                    } else {
                        x + pad_x
                    };
                    let baseline_y = *cursor_y + pad_y + formula.height_px;
                    elements.push(LayoutElement::Math {
                        x: fx,
                        baseline_y,
                        formula,
                        span: *span,
                    });
                    *cursor_y += card_h + 14.0 * sf;
                }
            }

            Block::CodeBlock {
                lang,
                code,
                span,
                line_spans,
            } => {
                *cursor_y += 6.0 * sf;
                let code_em = quantize_em(Theme::CODE_FONT_SIZE * sf).1;
                let line_h = code_em * Theme::CODE_LINE_HEIGHT_RATIO;
                let pad_x = 20.0 * sf;
                let pad_y = 15.0 * sf;
                let inner_w = (w - pad_x * 2.0).max(40.0 * sf);
                let header_h = if lang.is_empty() { 0.0 } else { 20.0 * sf };
                let raw_lines: Vec<&str> = if code.is_empty() {
                    vec![""]
                } else {
                    code.lines().collect()
                };
                // Dedent common leading space indent (e.g. code blocks nested inside list items).
                let min_indent = raw_lines
                    .iter()
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| l.bytes().take_while(|&b| b == b' ').count())
                    .min()
                    .unwrap_or(0);

                let mut wrapped: Vec<(String, Span)> = Vec::with_capacity(raw_lines.len());
                for (li, raw_line) in raw_lines.into_iter().enumerate() {
                    let line_span = line_spans.get(li).copied().unwrap_or(*span);
                    let strip = min_indent.min(raw_line.len());
                    let dedented = &raw_line[strip..];
                    let base_span = if !line_span.is_empty() && line_span.start + strip <= line_span.end {
                        Span::new(line_span.start + strip, line_span.end)
                    } else {
                        line_span
                    };
                    if dedented.is_empty() {
                        wrapped.push((String::new(), base_span));
                        continue;
                    }
                    let expanded = dedented.replace('\t', "    ");
                    let exact = expanded.len() == dedented.len() && base_span.len() == dedented.len();
                    wrap_code_line(
                        &expanded,
                        base_span,
                        exact,
                        inner_w,
                        code_em,
                        fonts,
                        adv_cache,
                        &mut wrapped,
                    );
                }

                let card_h = header_h + pad_y * 2.0 + wrapped.len().max(1) as f32 * line_h;

                elements.push(LayoutElement::Rect {
                    x,
                    y: *cursor_y,
                    w,
                    h: card_h,
                    color: palette.code_bg,
                    radius: 8.0 * sf,
                    border_color: Some(palette.code_border),
                    border_width: (1.0 * sf).max(1.0),
                    span: *span,
                });

                let mut ly = *cursor_y + pad_y;
                if !lang.is_empty() {
                    let lang_em = (Theme::CODE_FONT_SIZE - 2.5) * sf;
                    let (asc, _) = fonts.line_ascent_descent(TextFace::Mono, lang_em);
                    elements.push(LayoutElement::Text {
                        x: x + pad_x,
                        baseline_y: ly + asc,
                        text: lang.to_uppercase(),
                        face: TextFace::Mono,
                        em_px: lang_em,
                        color: palette.code_lang_ink,
                        span: Span::empty(),
                    });
                    ly += header_h;
                }

                let (asc, desc) = fonts.line_ascent_descent(TextFace::Mono, code_em);
                let top_pad = ((line_h - (asc + desc)) * 0.5).max(0.0);
                let syntax_lang = Language::from_tag(lang);
                let mut in_block_comment = false;
                for (seg, seg_span) in wrapped {
                    if !seg.is_empty() {
                        let tokens = highlight_line(syntax_lang, &seg, &mut in_block_comment);
                        let exact_seg = !seg_span.is_empty() && seg_span.len() == seg.len();
                        let mut tx = x + pad_x;
                        for tok in tokens {
                            let piece = tok.as_str(&seg);
                            if piece.is_empty() {
                                continue;
                            }
                            let tok_color = match tok.kind {
                                TokenKind::Keyword => palette.syn_keyword,
                                TokenKind::Type => palette.syn_type,
                                TokenKind::String => palette.syn_string,
                                TokenKind::Comment => palette.syn_comment,
                                TokenKind::Number => palette.syn_number,
                                TokenKind::Macro => palette.syn_macro,
                                TokenKind::Plain => palette.ink,
                            };
                            let tok_span = if exact_seg {
                                Span::new(seg_span.start + tok.start, seg_span.start + tok.end)
                            } else {
                                seg_span
                            };
                            let piece_w: f32 = piece
                                .chars()
                                .map(|c| adv_cache.char_advance(fonts, c, TextFace::Mono, code_em))
                                .sum();
                            elements.push(LayoutElement::Text {
                                x: tx,
                                baseline_y: ly + top_pad + asc,
                                text: piece.to_owned(),
                                face: TextFace::Mono,
                                em_px: code_em,
                                color: tok_color,
                                span: tok_span,
                            });
                            tx += piece_w;
                        }
                    }
                    ly += line_h;
                }

                *cursor_y += card_h + 14.0 * sf;
            }

            Block::BlockQuote {
                blocks: inner,
                span,
            } => {
                if let Some((label, accent, bg, stripped_blocks)) =
                    parse_github_alert(inner, palette)
                {
                    *cursor_y += 6.0 * sf;
                    let pad_x = 16.0 * sf;
                    let pad_y = 12.0 * sf;
                    let bar_w = (3.5 * sf).max(3.0);
                    let card_y = *cursor_y;
                    let bg_idx = elements.len();
                    elements.push(LayoutElement::Rect {
                        x,
                        y: card_y,
                        w,
                        h: 0.0,
                        color: bg,
                        radius: 6.0 * sf,
                        border_color: None,
                        border_width: 0.0,
                        span: *span,
                    });
                    let title_em = quantize_em(Theme::CODE_FONT_SIZE * sf * 0.92).1;
                    let (asc, desc) = fonts.line_ascent_descent(TextFace::Bold, title_em);
                    *cursor_y += pad_y;
                    elements.push(LayoutElement::Text {
                        x: x + pad_x,
                        baseline_y: *cursor_y + asc,
                        text: label.to_string(),
                        face: TextFace::Bold,
                        em_px: title_em,
                        color: accent,
                        span: Span::empty(),
                    });
                    *cursor_y += asc + desc + 6.0 * sf;
                    layout_blocks(
                        &stripped_blocks,
                        x + pad_x,
                        (w - pad_x * 2.0).max(80.0 * sf),
                        sf,
                        palette.ink,
                        palette,
                        cursor_y,
                        elements,
                        links,
                        fonts,
                        math,
                        adv_cache,
                        images,
                    );
                    let card_h = (*cursor_y - card_y + pad_y - 8.0 * sf).max(base_em * 2.0);
                    if let LayoutElement::Rect { h, .. } = &mut elements[bg_idx] {
                        *h = card_h;
                    }
                    elements.push(LayoutElement::Rect {
                        x,
                        y: card_y,
                        w: bar_w,
                        h: card_h,
                        color: accent,
                        radius: bar_w * 0.5,
                        border_color: None,
                        border_width: 0.0,
                        span: *span,
                    });
                    *cursor_y = card_y + card_h + 12.0 * sf;
                    continue;
                }

                *cursor_y += 4.0 * sf;
                let bar_w = (3.5 * sf).max(2.5);
                let indent = 18.0 * sf;
                let start_y = *cursor_y;
                layout_blocks(
                    inner,
                    x + indent,
                    (w - indent).max(80.0 * sf),
                    sf,
                    palette.muted_ink,
                    palette,
                    cursor_y,
                    elements,
                    links,
                    fonts,
                    math,
                    adv_cache,
                    images,
                );
                let bar_h = (*cursor_y - start_y - 8.0 * sf).max(base_em);
                elements.push(LayoutElement::Rect {
                    x,
                    y: start_y,
                    w: bar_w,
                    h: bar_h,
                    color: palette.quote_bar,
                    radius: bar_w * 0.5,
                    border_color: None,
                    border_width: 0.0,
                    span: *span,
                });
                *cursor_y += 8.0 * sf;
            }

            Block::ListItem {
                depth,
                marker,
                inlines,
                span: _,
            } => {
                let marker_offset = (*depth as f32 * 22.0 + 4.0) * sf;
                let marker_w: f32 = marker
                    .chars()
                    .map(|c| adv_cache.char_advance(fonts, c, TextFace::Bold, base_em))
                    .sum();
                let indent = ((22.0 + *depth as f32 * 22.0) * sf).max(marker_offset + marker_w + 8.0 * sf);
                let marker_x = x + marker_offset;
                let (asc, desc) = fonts.line_ascent_descent(TextFace::Regular, base_em);
                let line_h = base_em * Theme::LINE_HEIGHT_RATIO;
                let first_baseline_shift = ((line_h - (asc + desc)) * 0.5).max(0.0) + asc;

                elements.push(LayoutElement::Text {
                    x: marker_x,
                    baseline_y: *cursor_y + first_baseline_shift,
                    text: marker.clone(),
                    face: TextFace::Bold,
                    em_px: base_em,
                    color: palette.accent,
                    span: Span::empty(),
                });

                let list_w = (w - indent).max(80.0 * sf);
                let lines = wrap_inlines(
                    inlines,
                    TextFace::Regular,
                    base_em,
                    base_color,
                    palette,
                    list_w,
                    sf,
                    false,
                    fonts,
                    math,
                    adv_cache,
                    images,
                );
                emit_lines(
                    lines,
                    x + indent,
                    base_em,
                    Theme::LINE_HEIGHT_RATIO,
                    sf,
                    false,
                    Some(list_w),
                    palette,
                    cursor_y,
                    elements,
                    links,
                );
                let next_is_list = matches!(blocks.get(idx + 1), Some(Block::ListItem { .. }));
                *cursor_y += if next_is_list { 5.0 * sf } else { 13.0 * sf };
            }

            Block::Table {
                headers,
                rows,
                span,
            } => {
                let cols = headers
                    .len()
                    .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
                if cols == 0 {
                    continue;
                }
                *cursor_y += 8.0 * sf;
                let cell_px = 10.0 * sf;
                let cell_py = 8.0 * sf;
                let cell_em = quantize_em(base_em * 0.92).1;

                // Measure natural per-column widths so short ID/count columns don't waste space.
                let mut col_nat = vec![0.0_f32; cols];
                let mut col_min = vec![44.0 * sf; cols];
                let mut photo_columns = 0;
                for c in 0..cols {
                    let mut has_photo = false;
                    if let Some(h_inlines) = headers.get(c) {
                        has_photo = matches!(h_inlines.as_slice(), [Inline::Image { .. }]);
                        let hw = measure_inlines_natural_w(
                            h_inlines,
                            TextFace::Bold,
                            cell_em,
                            fonts,
                            adv_cache,
                        );
                        col_nat[c] = col_nat[c].max(hw + cell_px * 2.0);
                        col_min[c] = col_min[c].max((hw + cell_px * 2.0).min(w * 0.35));
                    }
                    for row in rows {
                        if let Some(c_inlines) = row.get(c) {
                            has_photo |= matches!(c_inlines.as_slice(), [Inline::Image { .. }]);
                            let cw = measure_inlines_natural_w(
                                c_inlines,
                                TextFace::Regular,
                                cell_em,
                                fonts,
                                adv_cache,
                            );
                            col_nat[c] = col_nat[c].max(cw + cell_px * 2.0);
                        }
                    }
                    if has_photo {
                        // In a mixed row reserve most of a fair column for the
                        // photo even if the next cell contains a long essay.
                        photo_columns += 1;
                        let reserved = (w / cols as f32 * 0.8).min(col_nat[c]);
                        col_min[c] = col_min[c].max(reserved);
                    }
                }
                // Compare photos in equal columns, independent of their
                // captions and the order in which downloads complete.
                let col_widths = if photo_columns == cols {
                    vec![w / cols as f32; cols]
                } else {
                    distribute_table_columns(&col_nat, &col_min, w)
                };
                let inset = |c: usize| cell_px.min(col_widths[c] * 0.18);
                let inner_width = |c: usize| (col_widths[c] - inset(c) * 2.0).max(1.0);
                let mut col_x = Vec::with_capacity(cols);
                let mut acc_x = x;
                for &cw in &col_widths {
                    col_x.push(acc_x);
                    acc_x += cw;
                }

                // Header row.
                let header_y = *cursor_y;
                let mut max_h = cell_em * 1.4 + cell_py * 2.0;
                let mut cell_layouts = Vec::with_capacity(cols);
                for c in 0..cols {
                    let inlines = headers.get(c).map(|v| v.as_slice()).unwrap_or(&[]);
                    let lines = wrap_inlines(
                        inlines,
                        TextFace::Bold,
                        cell_em,
                        palette.heading_ink,
                        palette,
                        inner_width(c),
                        sf,
                        false,
                        fonts,
                        math,
                        adv_cache,
                        images,
                    );
                    let h = measure_lines_height(&lines, cell_em, 1.42) + cell_py * 2.0;
                    max_h = max_h.max(h);
                    cell_layouts.push(lines);
                }
                elements.push(LayoutElement::Rect {
                    x,
                    y: header_y,
                    w,
                    h: max_h,
                    color: palette.table_header_bg,
                    radius: 0.0,
                    border_color: Some(palette.rule),
                    border_width: (1.0 * sf).max(1.0),
                    span: *span,
                });
                for (c, lines) in cell_layouts.into_iter().enumerate() {
                    let mut cy = header_y + cell_py;
                    emit_lines(
                        lines,
                        col_x[c] + inset(c),
                        cell_em,
                        1.42,
                        sf,
                        false,
                        None,
                        palette,
                        &mut cy,
                        elements,
                        links,
                    );
                }
                *cursor_y += max_h;

                // Data rows.
                for (r_idx, row) in rows.iter().enumerate() {
                    let row_y = *cursor_y;
                    let mut r_max_h = cell_em * 1.4 + cell_py * 2.0;
                    let mut r_layouts = Vec::with_capacity(cols);
                    for c in 0..cols {
                        let inlines = row.get(c).map(|v| v.as_slice()).unwrap_or(&[]);
                        let lines = wrap_inlines(
                            inlines,
                            TextFace::Regular,
                            cell_em,
                            base_color,
                            palette,
                            inner_width(c),
                            sf,
                            false,
                            fonts,
                            math,
                            adv_cache,
                            images,
                        );
                        let h = measure_lines_height(&lines, cell_em, 1.42) + cell_py * 2.0;
                        r_max_h = r_max_h.max(h);
                        r_layouts.push(lines);
                    }
                    let bg = if r_idx % 2 == 1 {
                        palette.table_alt_bg
                    } else {
                        palette.paper_bg
                    };
                    elements.push(LayoutElement::Rect {
                        x,
                        y: row_y,
                        w,
                        h: r_max_h,
                        color: bg,
                        radius: 0.0,
                        border_color: Some(palette.rule),
                        border_width: (1.0 * sf).max(1.0),
                        span: *span,
                    });
                    for (c, lines) in r_layouts.into_iter().enumerate() {
                        let mut cy = row_y + cell_py;
                        emit_lines(
                            lines,
                            col_x[c] + inset(c),
                            cell_em,
                            1.42,
                            sf,
                            false,
                            None,
                            palette,
                            &mut cy,
                            elements,
                            links,
                        );
                    }
                    *cursor_y += r_max_h;
                }
                *cursor_y += 14.0 * sf;
            }

            Block::HorizontalRule { span: _ } => {
                *cursor_y += 12.0 * sf;
                elements.push(LayoutElement::HLine {
                    x,
                    y: *cursor_y,
                    w,
                    thickness: (1.2 * sf).max(1.0),
                    color: palette.rule,
                });
                *cursor_y += 16.0 * sf;
            }

            Block::Image { alt, src, span } => {
                *cursor_y += 6.0 * sf;
                let max_h = 560.0 * sf;
                match images.load_state(src) {
                    ImageState::Ready(img) => {
                        let (dw, dh) = fit_box(img.width as f32, img.height as f32, w, max_h);
                        let ix = x + (w - dw) * 0.5;
                        let iy = *cursor_y;
                        elements.push(LayoutElement::Rect {
                            x: ix - 1.0,
                            y: iy - 1.0,
                            w: dw + 2.0,
                            h: dh + 2.0,
                            color: palette.paper_bg,
                            radius: 4.0 * sf,
                            border_color: Some(palette.paper_border),
                            border_width: (1.0 * sf).max(1.0),
                            span: *span,
                        });
                        elements.push(LayoutElement::Image {
                            x: ix,
                            y: iy,
                            w: dw,
                            h: dh,
                            image: img,
                            span: *span,
                        });
                        *cursor_y += dh + 8.0 * sf;
                        if !alt.is_empty() {
                            let cap_em = quantize_em(Theme::CODE_FONT_SIZE * sf * 0.92).1;
                            let (asc, desc) = fonts.line_ascent_descent(TextFace::Regular, cap_em);
                            let display_alt = truncate_to_width(
                                alt,
                                w,
                                TextFace::Regular,
                                cap_em,
                                fonts,
                                adv_cache,
                            );
                            let cap_w: f32 = display_alt
                                .chars()
                                .map(|c| {
                                    adv_cache.char_advance(fonts, c, TextFace::Regular, cap_em)
                                })
                                .sum();
                            elements.push(LayoutElement::Text {
                                x: x + ((w - cap_w) * 0.5).max(0.0),
                                baseline_y: *cursor_y + asc,
                                text: display_alt,
                                face: TextFace::Regular,
                                em_px: cap_em,
                                color: palette.muted_ink,
                                span: *span,
                            });
                            *cursor_y += asc + desc + 6.0 * sf;
                        }
                    }
                    state @ (ImageState::Loading | ImageState::Missing) => {
                        let raw_label = image_status_label(images, &state, src, alt);
                        let cap_em = quantize_em(Theme::CODE_FONT_SIZE * sf).1;
                        let (asc, desc) = fonts.line_ascent_descent(TextFace::Mono, cap_em);
                        let label = truncate_to_width(
                            &raw_label,
                            (w - 24.0 * sf).max(40.0 * sf),
                            TextFace::Mono,
                            cap_em,
                            fonts,
                            adv_cache,
                        );
                        let card_h = asc + desc + 16.0 * sf;
                        elements.push(LayoutElement::Rect {
                            x,
                            y: *cursor_y,
                            w,
                            h: card_h,
                            color: palette.code_bg,
                            radius: 6.0 * sf,
                            border_color: Some(palette.code_border),
                            border_width: (1.0 * sf).max(1.0),
                            span: *span,
                        });
                        elements.push(LayoutElement::Text {
                            x: x + 12.0 * sf,
                            baseline_y: *cursor_y + 8.0 * sf + asc,
                            text: label,
                            face: TextFace::Mono,
                            em_px: cap_em,
                            color: palette.muted_ink,
                            span: *span,
                        });
                        *cursor_y += card_h + 10.0 * sf;
                    }
                }
                *cursor_y += 6.0 * sf;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn wrap_code_line(
    line: &str,
    base_span: Span,
    exact_bytes: bool,
    max_w: f32,
    code_em: f32,
    fonts: &FontSet,
    adv_cache: &mut AdvanceCache,
    out: &mut Vec<(String, Span)>,
) {
    let mut seg_start = 0usize;
    let mut acc_w = 0.0_f32;
    let mut last_soft_break: Option<(usize, f32)> = None;

    for (byte_idx, ch) in line.char_indices() {
        let adv = adv_cache.char_advance(fonts, ch, TextFace::Mono, code_em);
        if acc_w + adv > max_w && byte_idx > seg_start {
            let cut = match last_soft_break {
                Some((brk, brk_w)) if brk > seg_start && brk_w >= max_w * 0.45 => brk,
                _ => byte_idx,
            };
            let span = if exact_bytes {
                Span::new(base_span.start + seg_start, base_span.start + cut)
            } else {
                base_span
            };
            out.push((line[seg_start..cut].to_string(), span));
            seg_start = cut;
            // Recompute accumulated width for remaining prefix [cut..byte_idx] + current ch.
            acc_w = line[seg_start..byte_idx]
                .chars()
                .map(|c| adv_cache.char_advance(fonts, c, TextFace::Mono, code_em))
                .sum::<f32>()
                + adv;
            last_soft_break = None;
        } else {
            acc_w += adv;
        }
        if matches!(ch, ' ' | '/' | ',' | ';') {
            last_soft_break = Some((byte_idx + ch.len_utf8(), acc_w));
        }
    }

    if seg_start < line.len() {
        let span = if exact_bytes {
            Span::new(base_span.start + seg_start, base_span.start + line.len())
        } else {
            base_span
        };
        out.push((line[seg_start..].to_string(), span));
    }
}

fn blend_rgba(fg: Rgba, bg: Rgba, alpha: f32) -> Rgba {
    let mix = |a: u8, b: u8| -> u8 {
        (a as f32 * alpha + b as f32 * (1.0 - alpha))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgba::rgb(mix(fg.r, bg.r), mix(fg.g, bg.g), mix(fg.b, bg.b))
}

fn parse_github_alert(
    blocks: &[Block],
    palette: &ThemePalette,
) -> Option<(&'static str, Rgba, Rgba, Vec<Block>)> {
    let Block::Paragraph { inlines, span } = blocks.first()? else {
        return None;
    };
    let Inline::Text { text, .. } = inlines.first()? else {
        return None;
    };
    let is_dark = (palette.paper_bg.r as u32 * 299
        + palette.paper_bg.g as u32 * 587
        + palette.paper_bg.b as u32 * 114)
        < 128_000;
    let (label, accent, bg) = match (text.trim(), is_dark) {
        ("[!NOTE]", true) => (
            "NOTE",
            palette.link_ink,
            blend_rgba(palette.link_ink, palette.paper_bg, 0.14),
        ),
        ("[!TIP]", true) => (
            "TIP",
            palette.syn_string,
            blend_rgba(palette.syn_string, palette.paper_bg, 0.14),
        ),
        ("[!IMPORTANT]", true) => (
            "IMPORTANT",
            palette.syn_macro,
            blend_rgba(palette.syn_macro, palette.paper_bg, 0.14),
        ),
        ("[!WARNING]", true) => (
            "WARNING",
            palette.syn_number,
            blend_rgba(palette.syn_number, palette.paper_bg, 0.14),
        ),
        ("[!CAUTION]", true) => (
            "CAUTION",
            palette.math_error_ink,
            blend_rgba(palette.math_error_ink, palette.paper_bg, 0.14),
        ),
        ("[!NOTE]", false) => ("NOTE", Rgba::rgb(49, 98, 148), Rgba::rgb(239, 244, 249)),
        ("[!TIP]", false) => ("TIP", Rgba::rgb(46, 118, 78), Rgba::rgb(239, 246, 241)),
        ("[!IMPORTANT]", false) => (
            "IMPORTANT",
            Rgba::rgb(118, 72, 148),
            Rgba::rgb(245, 241, 249),
        ),
        ("[!WARNING]", false) => (
            "WARNING",
            Rgba::rgb(168, 108, 34),
            Rgba::rgb(250, 244, 234),
        ),
        ("[!CAUTION]", false) => (
            "CAUTION",
            Rgba::rgb(168, 56, 48),
            Rgba::rgb(250, 240, 239),
        ),
        _ => return None,
    };
    let mut rest = Vec::with_capacity(blocks.len());
    let mut rem_inlines = &inlines[1..];
    if matches!(rem_inlines.first(), Some(Inline::LineBreak { .. })) {
        rem_inlines = &rem_inlines[1..];
    }
    if !rem_inlines.is_empty() {
        rest.push(Block::Paragraph {
            inlines: rem_inlines.to_vec(),
            span: *span,
        });
    }
    rest.extend_from_slice(&blocks[1..]);
    Some((label, accent, bg, rest))
}

fn image_status_label(cache: &ImageCache, state: &ImageState, src: &str, alt: &str) -> String {
    let status = if matches!(state, ImageState::Loading) {
        "正在加载图片…"
    } else if !crate::images::is_remote_url(src) {
        "本地图片不可用"
    } else {
        match cache.effective_remote_policy() {
            RemoteImagePolicy::Deny => "远程图片已禁用",
            RemoteImagePolicy::CacheOnly => "图片未缓存",
            RemoteImagePolicy::Allow => "图片加载失败 · R 重试",
        }
    };
    if alt.is_empty() {
        status.to_owned()
    } else {
        format!("{status} · {alt}")
    }
}

fn truncate_to_width(
    s: &str,
    max_w: f32,
    face: TextFace,
    em_px: f32,
    fonts: &FontSet,
    adv_cache: &mut AdvanceCache,
) -> String {
    let ellipsis_w = adv_cache.char_advance(fonts, '…', face, em_px);
    let mut acc = 0.0_f32;
    let mut out = String::new();
    for ch in s.chars() {
        let adv = adv_cache.char_advance(fonts, ch, face, em_px);
        if acc + adv + ellipsis_w > max_w && !out.is_empty() {
            out.push('…');
            return out;
        }
        acc += adv;
        out.push(ch);
    }
    out
}

fn measure_inlines_natural_w(
    inlines: &[Inline],
    face: TextFace,
    em_px: f32,
    fonts: &FontSet,
    adv_cache: &mut AdvanceCache,
) -> f32 {
    let mut w = 0.0_f32;
    let mut widest = 0.0_f32;
    for inline in inlines {
        match inline {
            Inline::Text { text: s, .. } | Inline::Link { text: s, .. } => {
                for ch in s.chars() {
                    w += adv_cache.char_advance(fonts, ch, face, em_px);
                }
            }
            Inline::Bold { inlines: inner, .. } => {
                w += measure_inlines_natural_w(inner, TextFace::Bold, em_px, fonts, adv_cache);
            }
            Inline::Italic { inlines: inner, .. } => {
                w += measure_inlines_natural_w(inner, TextFace::Italic, em_px, fonts, adv_cache);
            }
            Inline::Strikethrough { inlines: inner, .. } => {
                w += measure_inlines_natural_w(inner, face, em_px, fonts, adv_cache);
            }
            // A URL or alternative text is not the intrinsic width of a picture.
            Inline::Image { .. } => w += em_px * 16.0,
            Inline::Code { text: code, .. } => {
                let code_em = quantize_em(em_px * 0.88).1;
                for ch in code.chars() {
                    w += adv_cache.char_advance(fonts, ch, TextFace::Mono, code_em);
                }
                w += code_em * 0.55;
            }
            Inline::Math { latex, .. } => {
                w += (latex.chars().count() as f32 * em_px * 0.55).max(em_px);
            }
            Inline::LineBreak { .. } => {
                widest = widest.max(w);
                w = 0.0;
            }
        }
    }
    widest.max(w)
}

fn distribute_table_columns(natural: &[f32], mins: &[f32], total_w: f32) -> Vec<f32> {
    let cols = natural.len();
    if cols == 0 {
        return Vec::new();
    }
    let nat_sum: f32 = natural.iter().sum();
    if nat_sum <= 0.01 {
        return vec![total_w / cols as f32; cols];
    }
    // If all columns fit naturally, give each its natural width plus proportional extra space.
    if nat_sum <= total_w {
        let extra = (total_w - nat_sum) / cols as f32;
        return natural.iter().map(|&n| n + extra).collect();
    }
    // Otherwise allocate minimums first, then distribute remaining width by sqrt-damped excess
    // so short columns stay compact while wide columns get generous room.
    let min_sum: f32 = mins.iter().sum();
    if min_sum >= total_w {
        let scale = total_w / min_sum;
        return mins.iter().map(|&m| m * scale).collect();
    }
    let rem = total_w - min_sum;
    let weights: Vec<f32> = natural
        .iter()
        .zip(mins.iter())
        .map(|(&n, &m)| (n - m).max(0.0).powf(0.75))
        .collect();
    let w_sum: f32 = weights.iter().sum();
    if w_sum <= 0.01 {
        let extra = rem / cols as f32;
        return mins.iter().map(|&m| m + extra).collect();
    }
    mins.iter()
        .zip(weights.iter())
        .map(|(&m, &wt)| m + rem * (wt / w_sum))
        .collect()
}

/// Split any single `Atom::GlyphRun` wider than `max_w` (e.g. long inline code pills or URLs
/// in narrow table columns) into pieces that fit within `max_w`, preferring `/ - . _ :` breaks.
fn split_overwide_atoms(
    atoms: Vec<Atom>,
    max_w: f32,
    fonts: &FontSet,
    adv_cache: &mut AdvanceCache,
) -> Vec<Atom> {
    if max_w <= 0.0 || atoms.iter().all(|a| a.width() <= max_w) {
        return atoms;
    }
    let mut out = Vec::with_capacity(atoms.len() + 4);
    for atom in atoms {
        if atom.width() <= max_w {
            out.push(atom);
            continue;
        }
        let Atom::GlyphRun {
            text,
            face,
            em_px,
            color,
            ascent,
            descent,
            is_code,
            is_space,
            cjk_boundary,
            span,
            link_url,
            is_strike,
            ..
        } = atom
        else {
            out.push(atom);
            continue;
        };
        let s = text.into_string();
        let pill_pad = if is_code { em_px * 0.55 } else { 0.0 };
        let inner_max = (max_w - pill_pad).max(em_px);
        let mut seg_start = 0usize;
        let mut acc_w = 0.0_f32;
        let mut last_soft: Option<(usize, f32)> = None;

        let mut prev = None;
        let piece_span = |start, end| {
            if span.len() == s.len() {
                Span::new(span.start + start, span.start + end)
            } else {
                span
            }
        };
        for (byte_idx, cluster) in unicode_segmentation::UnicodeSegmentation::grapheme_indices(s.as_str(), true) {
            let ch = cluster.chars().next().unwrap();
            let adv = prev.map_or(0.0, |p| fonts.kern(p, ch, face, em_px)) +
                if cluster.len() == ch.len_utf8() {
                    adv_cache.char_advance(fonts, ch, face, em_px)
                } else {
                    fonts.run_width(cluster, face, em_px)
                };
            prev = cluster.chars().next_back();
            if acc_w + adv > inner_max && byte_idx > seg_start {
                let cut = match last_soft {
                    Some((brk, brk_w)) if brk > seg_start && brk_w >= inner_max * 0.4 => brk,
                    _ => byte_idx,
                };
                let piece = &s[seg_start..cut];
                let pw: f32 = fonts.run_width(piece, face, em_px);
                out.push(Atom::GlyphRun {
                    text: AtomText::Owned(piece.to_owned()),
                    face,
                    em_px,
                    color,
                    width: pw + pill_pad,
                    ascent,
                    descent,
                    is_code,
                    is_space,
                    first_char: piece.chars().next().unwrap_or(' '),
                    last_char: piece.chars().last().unwrap_or(' '),
                    cjk_boundary,
                    span: piece_span(seg_start, cut),
                    link_url: link_url.clone(),
                    is_strike,
                });
                seg_start = cut;
                acc_w = fonts.run_width(&s[seg_start..byte_idx + cluster.len()], face, em_px);
                last_soft = None;
            } else {
                acc_w += adv;
            }
            if matches!(ch, '/' | '-' | '.' | '_' | ':') {
                last_soft = Some((byte_idx + cluster.len(), acc_w));
            }
        }
        if seg_start < s.len() {
            let piece = &s[seg_start..];
            let pw: f32 = fonts.run_width(piece, face, em_px);
            out.push(Atom::GlyphRun {
                text: AtomText::Owned(piece.to_owned()),
                face,
                em_px,
                color,
                width: pw + pill_pad,
                ascent,
                descent,
                is_code,
                is_space,
                first_char: piece.chars().next().unwrap_or(' '),
                last_char: piece.chars().last().unwrap_or(' '),
                cjk_boundary,
                span: piece_span(seg_start, s.len()),
                link_url,
                is_strike,
            });
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn wrap_inlines(
    inlines: &[Inline],
    face: TextFace,
    em_px: f32,
    color: Rgba,
    palette: &ThemePalette,
    max_w: f32,
    sf: f32,
    hang_first_left: bool,
    fonts: &FontSet,
    math: &mut MathEngine,
    adv_cache: &mut AdvanceCache,
    images: &mut ImageCache,
) -> Vec<Vec<Atom>> {
    let em_px = quantize_em(em_px).1;
    let mut media = InlineImages {
        cache: images,
        max_w,
        max_h: 560.0 * sf,
    };
    let mut lines = Vec::new();
    let mut seg_atoms = Vec::new();
    let mut first_seg = true;
    for inline in inlines {
        if matches!(inline, Inline::LineBreak { .. }) {
            if !seg_atoms.is_empty() {
                let seg = split_overwide_atoms(
                    std::mem::take(&mut seg_atoms),
                    max_w,
                    fonts,
                    adv_cache,
                );
                lines.extend(wrap_atoms_opts(
                    seg,
                    max_w,
                    sf,
                    em_px,
                    hang_first_left || !first_seg,
                ));
            } else {
                lines.push(Vec::new());
            }
            first_seg = false;
        } else {
            push_inlines_styled(
                std::slice::from_ref(inline),
                face,
                em_px,
                color,
                palette,
                None,
                false,
                fonts,
                math,
                adv_cache,
                &mut seg_atoms,
                &mut media,
            );
        }
    }
    if !seg_atoms.is_empty() {
        let seg = split_overwide_atoms(seg_atoms, max_w, fonts, adv_cache);
        lines.extend(wrap_atoms_opts(
            seg,
            max_w,
            sf,
            em_px,
            hang_first_left || !first_seg,
        ));
    }
    lines
}

#[allow(clippy::too_many_arguments)]
fn push_text_str(
    s: &str,
    base_span: Span,
    face: TextFace,
    em_px: f32,
    color: Rgba,
    link_url: Option<&Arc<str>>,
    is_strike: bool,
    fonts: &FontSet,
    adv_cache: &mut AdvanceCache,
    atoms: &mut Vec<Atom>,
) {
    let (asc, desc) = fonts.line_ascent_descent(face, em_px);
    let exact_bytes = !base_span.is_empty() && base_span.len() == s.len();
    let mut chars = s.char_indices().peekable();
    while let Some((byte_off, ch)) = chars.next() {
        if ch.is_whitespace() {
            let adv = adv_cache.char_advance(fonts, ' ', face, em_px);
            let span = if exact_bytes {
                Span::new(
                    base_span.start + byte_off,
                    base_span.start + byte_off + ch.len_utf8(),
                )
            } else {
                base_span
            };
            atoms.push(Atom::GlyphRun {
                text: AtomText::Char(' '),
                face,
                em_px,
                color,
                width: adv,
                ascent: asc,
                descent: desc,
                is_code: false,
                is_space: true,
                first_char: ' ',
                last_char: ' ',
                cjk_boundary: false,
                span,
                link_url: link_url.cloned(),
                is_strike,
            });
        } else if is_cjk_char(ch) {
            let adv = adv_cache.char_advance(fonts, ch, face, em_px);
            let span = if exact_bytes {
                Span::new(
                    base_span.start + byte_off,
                    base_span.start + byte_off + ch.len_utf8(),
                )
            } else {
                base_span
            };
            atoms.push(Atom::GlyphRun {
                text: AtomText::Char(ch),
                face,
                em_px,
                color,
                width: adv,
                ascent: asc,
                descent: desc,
                is_code: false,
                is_space: false,
                first_char: ch,
                last_char: ch,
                cjk_boundary: true,
                span,
                link_url: link_url.cloned(),
                is_strike,
            });
        } else if is_no_line_start(ch) || is_no_line_end(ch) {
            let adv = adv_cache.char_advance(fonts, ch, face, em_px);
            let span = if exact_bytes {
                Span::new(
                    base_span.start + byte_off,
                    base_span.start + byte_off + ch.len_utf8(),
                )
            } else {
                base_span
            };
            atoms.push(Atom::GlyphRun {
                text: AtomText::Char(ch),
                face,
                em_px,
                color,
                width: adv,
                ascent: asc,
                descent: desc,
                is_code: false,
                is_space: false,
                first_char: ch,
                last_char: ch,
                cjk_boundary: false,
                span,
                link_url: link_url.cloned(),
                is_strike,
            });
        } else {
            // Collect an atomic ASCII/Latin word so words don't split mid-word.
            let mut word = String::new();
            word.push(ch);
            let mut w = adv_cache.char_advance(fonts, ch, face, em_px);
            let mut last_char = ch;
            let mut word_end = byte_off + ch.len_utf8();
            while let Some(&(_, next)) = chars.peek() {
                if next.is_whitespace()
                    || is_cjk_char(next)
                    || is_no_line_start(next)
                    || is_no_line_end(next)
                {
                    break;
                }
                let (next_off, c) = chars.next().unwrap();
                w += fonts.kern(last_char, c, face, em_px) + adv_cache.char_advance(fonts, c, face, em_px);
                word.push(c);
                last_char = c;
                word_end = next_off + c.len_utf8();
            }
            let span = if exact_bytes {
                Span::new(base_span.start + byte_off, base_span.start + word_end)
            } else {
                base_span
            };
            atoms.push(Atom::GlyphRun {
                text: AtomText::Owned(word),
                face,
                em_px,
                color,
                width: w,
                ascent: asc,
                descent: desc,
                is_code: false,
                is_space: false,
                first_char: ch,
                last_char,
                cjk_boundary: false,
                span,
                link_url: link_url.cloned(),
                is_strike,
            });
        }
    }
}

struct InlineImages<'a> {
    cache: &'a mut ImageCache,
    max_w: f32,
    max_h: f32,
}

#[allow(clippy::too_many_arguments)]
fn push_inlines_styled(
    inlines: &[Inline],
    face: TextFace,
    em_px: f32,
    color: Rgba,
    palette: &ThemePalette,
    link_url: Option<&Arc<str>>,
    is_strike: bool,
    fonts: &FontSet,
    math: &mut MathEngine,
    adv_cache: &mut AdvanceCache,
    atoms: &mut Vec<Atom>,
    media: &mut InlineImages<'_>,
) {
    for inline in inlines {
        match inline {
            Inline::Text { text, span } => {
                push_text_str(text, *span, face, em_px, color, link_url, is_strike, fonts, adv_cache, atoms);
            }

            Inline::Bold { inlines: inner, .. } => {
                push_inlines_styled(
                    inner,
                    TextFace::Bold,
                    em_px,
                    color,
                    palette,
                    link_url,
                    is_strike,
                    fonts,
                    math,
                    adv_cache,
                    atoms,
                    media,
                );
            }

            Inline::Italic { inlines: inner, .. } => {
                push_inlines_styled(
                    inner,
                    TextFace::Italic,
                    em_px,
                    color,
                    palette,
                    link_url,
                    is_strike,
                    fonts,
                    math,
                    adv_cache,
                    atoms,
                    media,
                );
            }

            Inline::Strikethrough { inlines: inner, .. } => {
                push_inlines_styled(
                    inner,
                    face,
                    em_px,
                    palette.muted_ink,
                    palette,
                    link_url,
                    true,
                    fonts,
                    math,
                    adv_cache,
                    atoms,
                    media,
                );
            }

            Inline::Code { text: code, span } => {
                let code_em = quantize_em(em_px * 0.88).1;
                let (asc, desc) = fonts.line_ascent_descent(TextFace::Mono, code_em);
                let w: f32 = code
                    .chars()
                    .map(|c| adv_cache.char_advance(fonts, c, TextFace::Mono, code_em))
                    .sum();
                let first_char = code.chars().next().unwrap_or(' ');
                let last_char = code.chars().last().unwrap_or(' ');
                atoms.push(Atom::GlyphRun {
                    text: AtomText::Owned(code.clone()),
                    face: TextFace::Mono,
                    em_px: code_em,
                    color: palette.inline_code_ink,
                    width: w + code_em * 0.55,
                    ascent: asc,
                    descent: desc,
                    is_code: true,
                    is_space: false,
                    first_char,
                    last_char,
                    cjk_boundary: false,
                    span: *span,
                    link_url: link_url.cloned(),
                    is_strike,
                });
            }

            Inline::Math { latex, span } => {
                let formula = math.get_or_layout(latex, false, em_px * 1.02, color, fonts);
                if formula.error.is_some() {
                    let err_em = quantize_em(em_px * 0.88).1;
                    let (asc, desc) = fonts.line_ascent_descent(TextFace::Mono, err_em);
                    let txt = format!("${latex}$");
                    let w: f32 = txt
                        .chars()
                        .map(|c| adv_cache.char_advance(fonts, c, TextFace::Mono, err_em))
                        .sum();
                    atoms.push(Atom::GlyphRun {
                        text: AtomText::Owned(txt),
                        face: TextFace::Mono,
                        em_px: err_em,
                        color: palette.math_error_ink,
                        width: w,
                        ascent: asc,
                        descent: desc,
                        is_code: true,
                        is_space: false,
                        first_char: '$',
                        last_char: '$',
                        cjk_boundary: false,
                        span: *span,
                        link_url: link_url.cloned(),
                        is_strike,
                    });
                } else {
                    let width = formula.width_px;
                    atoms.push(Atom::Math {
                        formula,
                        width,
                        span: *span,
                    });
                }
            }

            Inline::Link { text, url, span } => {
                let shared_url: Arc<str> = Arc::from(url.as_str());
                push_text_str(
                    text,
                    *span,
                    face,
                    em_px,
                    palette.link_ink,
                    Some(&shared_url),
                    is_strike,
                    fonts,
                    adv_cache,
                    atoms,
                );
            }

            Inline::Image { alt, src, span } => match media.cache.load_state(src) {
                ImageState::Ready(image) => {
                    let (width, height) = fit_box(
                        image.width as f32,
                        image.height as f32,
                        media.max_w,
                        media.max_h,
                    );
                    atoms.push(Atom::Image {
                        image,
                        width,
                        height,
                        line_width: media.max_w,
                        span: *span,
                    });
                }
                state @ (ImageState::Loading | ImageState::Missing) => {
                    let label = image_status_label(media.cache, &state, src, alt);
                    let label =
                        truncate_to_width(&label, media.max_w, face, em_px, fonts, adv_cache);
                    let (ascent, descent) = fonts.line_ascent_descent(face, em_px);
                    // This label represents the whole image token, not literal source bytes.
                    atoms.push(Atom::GlyphRun {
                        width: fonts.run_width(&label, face, em_px),
                        first_char: label.chars().next().unwrap_or_default(),
                        last_char: label.chars().next_back().unwrap_or_default(),
                        text: AtomText::Owned(label),
                        face,
                        em_px,
                        color: palette.muted_ink,
                        ascent,
                        descent,
                        is_code: false,
                        is_space: false,
                        cjk_boundary: true,
                        span: *span,
                        link_url: None,
                        is_strike: false,
                    });
                }
            },

            Inline::LineBreak { .. } => {}
        }
    }
}

#[derive(Clone, Copy)]
struct AtomGapInfo {
    is_space: bool,
    is_cjk: bool,
    is_code: bool,
    em_px: f32,
    first_char: char,
    last_char: char,
    is_object: bool,
}

impl AtomGapInfo {
    #[inline]
    fn from_atom(atom: &Atom) -> Self {
        match atom {
            Atom::Math { .. } | Atom::Image { .. } => Self {
                is_space: false,
                is_cjk: false,
                is_code: false,
                em_px: 0.0,
                first_char: '\0',
                last_char: '\0',
                is_object: true,
            },
            Atom::GlyphRun {
                is_space,
                cjk_boundary,
                is_code,
                em_px,
                first_char,
                last_char,
                ..
            } => Self {
                is_space: *is_space,
                is_cjk: *cjk_boundary,
                is_code: *is_code,
                em_px: *em_px,
                first_char: *first_char,
                last_char: *last_char,
                is_object: false,
            },
        }
    }
}

/// Subtle micro-spacing between adjacent CJK and Latin/Math runs, plus CLREQ
/// adjacent fullwidth punctuation compression (e.g. `。”`, `），`, `：「`, `（《`).
#[inline]
fn inter_atom_gap_info(prev: AtomGapInfo, next: AtomGapInfo, sf: f32) -> f32 {
    if prev.is_space || next.is_space {
        return 0.0;
    }
    if !prev.is_object
        && !next.is_object
        && !prev.is_code
        && !next.is_code
        && (prev.em_px - next.em_px).abs() < 0.05
    {
        if let (Some((_, prev_r)), Some((next_l, _))) =
            (cjk_punct_ws(prev.last_char), cjk_punct_ws(next.first_char))
        {
            let squeeze = (prev_r + next_l - 0.14).clamp(0.0, 0.42);
            if squeeze > 0.01 {
                return -squeeze * prev.em_px;
            }
        }
    }
    let prev_word = prev.is_object || prev.last_char.is_alphanumeric();
    let next_word = next.is_object || next.first_char.is_alphanumeric();
    if prev.is_cjk != next.is_cjk && prev_word && next_word {
        2.6 * sf
    } else {
        0.0
    }
}

#[inline]
#[cfg(test)]
fn inter_atom_gap(prev: &Atom, next: &Atom, sf: f32) -> f32 {
    inter_atom_gap_info(AtomGapInfo::from_atom(prev), AtomGapInfo::from_atom(next), sf)
}

/// Returns `(weight, max_stretch_px)` for the inter-atom gap between `prev` and `next`.
///
/// Shared by both the DP line breaker (prefix-summed for O(1) queries) and
/// `compute_line_justify_deltas` so breaking cost and rendered justification agree.
#[inline]
fn gap_stretch_spec(
    prev: AtomGapInfo,
    next: AtomGapInfo,
    base_gap: f32,
    base_em: f32,
) -> (f32, f32) {
    // Only stretch non-compressed gaps (base_gap >= 0).
    if base_gap < 0.0 || base_em <= 0.0 {
        return (0.0, 0.0);
    }
    if prev.is_space || next.is_space {
        (3.0, base_em * 0.45)
    } else if base_gap > 0.0 {
        // CJK <-> Latin/Code micro-gap
        (1.5, base_em * 0.20)
    } else if prev.is_cjk && next.is_cjk {
        (1.0, base_em * 0.14)
    } else {
        (0.0, 0.0)
    }
}

/// Compute badness for a non-final line combining actual elastic gap stretch capacity
/// with normalized width slack.
#[inline]
fn line_break_badness(w: f32, max_w: f32, stretch_cap: f32) -> f32 {
    let slack_px = (max_w - w).max(0.0);
    if slack_px <= 0.5 {
        return 0.0;
    }
    let w_ratio = slack_px / max_w;
    // Saturate strain at capacity. Any further slack remains visible
    // as raggedness, including the limiting case of a rigid line.
    let strain = slack_px / stretch_cap.max(slack_px);
    let excess = (slack_px - stretch_cap).max(0.0) / max_w;
    100.0 * strain * strain * strain + 1200.0 * excess * excess
        + 400.0 * w_ratio * w_ratio * w_ratio
}

#[cfg(test)]
fn wrap_atoms(atoms: Vec<Atom>, max_w: f32, sf: f32) -> Vec<Vec<Atom>> {
    let base_em = atoms
        .iter()
        .find_map(|a| match a {
            Atom::GlyphRun { em_px, .. } => Some(*em_px),
            Atom::Math { .. } | Atom::Image { .. } => None,
        })
        .unwrap_or(16.0 * sf);
    wrap_atoms_opts(atoms, max_w, sf, base_em, true)
}

/// Optimal Knuth-Plass-style dynamic programming line breaker with strict CJK kinsoku
/// rules, CLREQ punctuation compression/hanging, gap-stretch-aware badness, and
/// orphan-line avoidance.
///
/// Uses prefix sums for O(1) line width and stretch capacity queries, precomputed
/// `next_legal_end` jumps to avoid quadratic degradation on long kinsoku runs, and
/// exact `suffix_min_net_end` pruning with no fixed pixel cutoff.
fn wrap_atoms_opts(
    atoms: Vec<Atom>,
    max_w: f32,
    sf: f32,
    base_em: f32,
    hang_first_left: bool,
) -> Vec<Vec<Atom>> {
    let n = atoms.len();
    if n == 0 {
        return Vec::new();
    }

    let max_w = max_w.max(1.0);

    // Precompute inter-atom gaps, stretch capacities, and cumulative sums for O(1) queries.
    let mut previous = None;
    let mut gaps = vec![0.0_f32; n];
    let mut gap_caps = vec![0.0_f32; n];
    let mut prefix_w = vec![0.0_f32; n + 1];
    let mut prefix_cap = vec![0.0_f32; n + 1];
    for i in 0..n {
        let info = AtomGapInfo::from_atom(&atoms[i]);
        if let Some(prev) = previous.replace(info) {
            gaps[i] = inter_atom_gap_info(prev, info, sf);
            gap_caps[i] = gap_stretch_spec(prev, info, gaps[i], base_em).1;
        }
        prefix_w[i + 1] = prefix_w[i] + atoms[i].width() + gaps[i];
        prefix_cap[i + 1] = prefix_cap[i] + gap_caps[i];
    }

    // next_non_space[i]: first index >= i that is not a space (or n).
    let mut next_non_space = vec![n; n + 1];
    for i in (0..n).rev() {
        next_non_space[i] = if atoms[i].is_space() {
            next_non_space[i + 1]
        } else {
            i
        };
    }

    let first_ns = next_non_space[0];
    if first_ns == n {
        return Vec::new();
    }

    let mut last_ns = first_ns;
    for i in (first_ns..n).rev() {
        if !atoms[i].is_space() {
            last_ns = i;
            break;
        }
    }

    // next_legal_end[k]: smallest non-space index t >= k where ending a line at t
    // satisfies strict kinsoku legality (or n). Jumps directly across space runs
    // and arbitrarily long forbidden kinsoku runs without scanning them per `i`.
    let mut next_legal_end = vec![n; n + 1];
    for t in (0..n).rev() {
        let is_legal = !atoms[t].is_space() && {
            let ns = next_non_space[t + 1];
            ns == n || (!atoms[t].ends_no_end() && !atoms[ns].starts_no_start())
        };
        next_legal_end[t] = if is_legal { t } else { next_legal_end[t + 1] };
    }

    // suffix_min_net_end[k]: min_{legal t >= k} (prefix_w[t + 1] - overhang(t)).
    // A legal line (i, t) fits iff net_end(t) <= max_w + prefix_w[i] + gaps[i] + start_indent.
    let mut suffix_min_net_end = vec![f32::INFINITY; n + 1];
    for t in (0..n).rev() {
        let self_net = if next_legal_end[t] == t {
            prefix_w[t + 1] - atoms[t].hanging_overhang()
        } else {
            f32::INFINITY
        };
        suffix_min_net_end[t] = self_net.min(suffix_min_net_end[t + 1]);
    }

    // Backward DP: dp[i] = minimum badness to break atoms[i..n] starting at non-space `i`.
    let mut dp = vec![f32::INFINITY; n + 1];
    let mut chosen = vec![(n, n); n + 1]; // (line_end_exclusive, next_line_start)
    dp[n] = 0.0;

    for i in (first_ns..n).rev() {
        if atoms[i].is_space() {
            dp[i] = dp[i + 1];
            chosen[i] = chosen[i + 1];
            continue;
        }

        let start_indent = if i == first_ns && !hang_first_left {
            0.0
        } else {
            atoms[i].line_start_indent()
        };
        let fit_rhs = max_w + prefix_w[i] + gaps[i] + start_indent;
        let mut best_cost = f32::INFINITY;
        let mut best_choice = (n, n);
        let mut found_fit = false;

        let mut t = next_legal_end[i];
        while t < n {
            let next_start = next_non_space[t + 1];
            let w = (prefix_w[t + 1] - prefix_w[i] - gaps[i] - start_indent).max(0.0);
            let overhang = atoms[t].hanging_overhang();
            let limit = max_w + overhang;

            if w <= limit {
                found_fit = true;
                let badness = if next_start == n {
                    // Gentle orphan-line penalty on very short final lines.
                    if i > first_ns && w < max_w * 0.16 {
                        160.0
                    } else {
                        0.0
                    }
                } else {
                    let cap = (prefix_cap[t + 1] - prefix_cap[i] - gap_caps[i]).max(0.0);
                    let hang_penalty = if w > max_w { 6.0 } else { 0.0 };
                    line_break_badness(w, max_w, cap) + hang_penalty
                };
                let cost = badness + dp[next_start];
                if cost < best_cost {
                    best_cost = cost;
                    best_choice = (t + 1, next_start);
                }
            } else if !found_fit {
                // Forced break on an overfull unbreakable run (e.g. long URL / wide formula).
                let cost = 1_000_000.0 + (w - limit) + dp[next_start];
                if cost < best_cost {
                    best_cost = cost;
                    best_choice = (t + 1, next_start);
                }
                break;
            } else if suffix_min_net_end[t + 1] > fit_rhs {
                // Exact monotonic cutoff: no later legal break can fit even after
                // punctuation compression or hanging overhang.
                break;
            }

            t = next_legal_end[t + 1];
        }

        if !best_cost.is_finite() {
            best_cost = 1_000_000.0;
            best_choice = (last_ns + 1, n);
        }
        dp[i] = best_cost;
        chosen[i] = best_choice;
    }

    // Reconstruct lines by moving atoms in a single O(n) pass (zero Atom::clone).
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut cur = first_ns;
    while cur < n {
        let (end_excl, next_start) = chosen[cur];
        if end_excl > cur {
            ranges.push((cur, end_excl));
        }
        if next_start <= cur {
            break;
        }
        cur = next_start;
    }

    let mut lines = Vec::with_capacity(ranges.len());
    let mut iter = atoms.into_iter().enumerate().peekable();
    for (start, end) in ranges {
        let mut line = Vec::with_capacity(end - start);
        while let Some(&(idx, _)) = iter.peek() {
            if idx < start {
                iter.next();
            } else if idx < end {
                line.push(iter.next().unwrap().1);
            } else {
                break;
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }

    lines
}

fn line_metrics(line: &[Atom], base_em: f32, ratio: f32) -> (f32, f32) {
    let min_line_h = base_em * ratio;
    let mut max_asc = base_em * 0.86;
    let mut max_desc = base_em * 0.24;

    for atom in line {
        match atom {
            Atom::GlyphRun {
                ascent, descent, ..
            } => {
                max_asc = max_asc.max(*ascent);
                max_desc = max_desc.max(*descent);
            }
            Atom::Image { height, .. } => max_asc = max_asc.max(*height),
            Atom::Math { formula, .. } => {
                // Ensure tall inline fractions/roots expand line spacing cleanly without clipping.
                max_asc = max_asc.max(formula.height_px + base_em * 0.08);
                max_desc = max_desc.max(formula.depth_px + base_em * 0.08);
            }
        }
    }

    let content_h = max_asc + max_desc;
    let extra = (min_line_h - content_h).max(0.0);
    let baseline_offset = extra * 0.5 + max_asc;
    let total_h = content_h + extra;
    (baseline_offset, total_h)
}

fn measure_lines_height(lines: &[Vec<Atom>], base_em: f32, ratio: f32) -> f32 {
    lines
        .iter()
        .map(|l| line_metrics(l, base_em, ratio).1)
        .sum()
}

/// Compute per-gap elastic stretch deltas for CLREQ moderate justification on a non-final line.
///
/// Uses weighted TeX-style glue:
/// - Latin word space: weight 3.0, max stretch 0.45em
/// - CJK ↔ Latin/Code boundary: weight 1.5, max stretch 0.20em
/// - CJK ↔ CJK (non-compressed): weight 1.0, max stretch 0.14em
/// - Compressed punctuation pairs / rigid tokens: weight 0.0
///
/// Anti-river guard: never stretches beyond comfortable caps; if a line is forced very short
/// (e.g. by a wide formula or code pill), applies gentle partial justification (`<= 0.55 * C_total`).
fn compute_line_justify_deltas(
    line: &[Atom],
    max_w: f32,
    start_indent: f32,
    base_em: f32,
    sf: f32,
) -> Vec<f32> {
    let n = line.len();
    if n < 2 || max_w <= 0.0 {
        return Vec::new();
    }
    let mut nat_w = -start_indent;
    let mut weights = vec![0.0_f32; n - 1];
    let mut caps = vec![0.0_f32; n - 1];
    let mut prev_info: Option<AtomGapInfo> = None;

    for (i, atom) in line.iter().enumerate() {
        let cur_info = AtomGapInfo::from_atom(atom);
        if let Some(prev) = prev_info {
            let base_gap = inter_atom_gap_info(prev, cur_info, sf);
            nat_w += base_gap;
            let (wt, cap) = gap_stretch_spec(prev, cur_info, base_gap, base_em);
            weights[i - 1] = wt;
            caps[i - 1] = cap;
        }
        nat_w += atom.width();
        prev_info = Some(cur_info);
    }

    // Account for hanging punctuation at the right edge so it stays gently hung.
    let slack = max_w - nat_w;
    if slack <= 0.5 {
        return Vec::new();
    }
    let total_cap: f32 = caps.iter().sum();
    let total_w: f32 = weights.iter().sum();
    if total_cap <= 0.5 || total_w <= 0.0 {
        return Vec::new();
    }

    let target = if slack > total_cap * 1.6 {
        // Forced short line: soft partial justification to avoid visual rivers.
        (total_cap * 0.55).min(slack)
    } else {
        slack.min(total_cap)
    };

    // Water-filling distribution: when any gap saturates its cap, redistribute
    // the remaining target proportionally among the still-unsaturated gaps.
    let mut deltas = vec![0.0_f32; n - 1];
    let mut rem = target;
    let mut active_w = total_w;
    while rem > 1e-4 && active_w > 0.0 {
        let scale = rem / active_w;
        let mut newly_saturated = false;
        for i in 0..(n - 1) {
            if weights[i] <= 0.0 {
                continue;
            }
            let room = caps[i] - deltas[i];
            if room <= 0.0 {
                continue;
            }
            let add = weights[i] * scale;
            if add >= room - 1e-5 {
                deltas[i] = caps[i];
                rem -= room;
                active_w -= weights[i];
                newly_saturated = true;
            }
        }
        if !newly_saturated {
            for i in 0..(n - 1) {
                if weights[i] > 0.0 && deltas[i] < caps[i] {
                    deltas[i] = (deltas[i] + weights[i] * scale).min(caps[i]);
                }
            }
            break;
        }
    }
    deltas
}

#[allow(clippy::too_many_arguments)]
fn emit_lines(
    lines: Vec<Vec<Atom>>,
    x: f32,
    base_em: f32,
    ratio: f32,
    sf: f32,
    hang_first_left: bool,
    justify_w: Option<f32>,
    palette: &ThemePalette,
    cursor_y: &mut f32,
    elements: &mut Vec<LayoutElement>,
    links: &mut Vec<LinkRegion>,
) {
    let line_count = lines.len();
    for (line_idx, line) in lines.into_iter().enumerate() {
        let (baseline_offset, line_h) = line_metrics(&line, base_em, ratio);
        let baseline_y = *cursor_y + baseline_offset;
        let start_indent = if line_idx == 0 && !hang_first_left {
            0.0
        } else {
            line.first().map_or(0.0, Atom::line_start_indent)
        };
        let is_last_line = line_idx + 1 == line_count;
        let justify_deltas = match justify_w {
            Some(mw) if !is_last_line => {
                compute_line_justify_deltas(&line, mw, start_indent, base_em, sf)
            }
            _ => Vec::new(),
        };
        let mut cur_x = x - start_indent;

        let mut merge = false;
        let mut prev_info: Option<AtomGapInfo> = None;
        let mut active_link: Option<(Arc<str>, f32, f32, f32, f32, Span)> = None;
        let mut active_strike: Option<(f32, f32, f32, Rgba)> = None;

        let flush_link = |active: &mut Option<(Arc<str>, f32, f32, f32, f32, Span)>,
                          elements: &mut Vec<LayoutElement>,
                          links: &mut Vec<LinkRegion>| {
            if let Some((url, lx0, lx1, top, bot, span)) = active.take() {
                if lx1 > lx0 {
                    elements.push(LayoutElement::HLine {
                        x: lx0,
                        y: baseline_y + 2.0 * sf,
                        w: lx1 - lx0,
                        thickness: (1.0 * sf).max(1.0),
                        color: Rgba::rgba(
                            palette.link_ink.r,
                            palette.link_ink.g,
                            palette.link_ink.b,
                            140,
                        ),
                    });
                    links.push(LinkRegion {
                        rect: DocRect::new(lx0, top, lx1 - lx0, (bot - top).max(1.0)),
                        url: url.to_string(),
                        span,
                    });
                }
            }
        };
        let flush_strike = |active: &mut Option<(f32, f32, f32, Rgba)>,
                            elements: &mut Vec<LayoutElement>| {
            if let Some((sx0, sx1, sy, color)) = active.take() {
                if sx1 > sx0 {
                    elements.push(LayoutElement::HLine {
                        x: sx0,
                        y: sy,
                        w: sx1 - sx0,
                        thickness: (1.1 * sf).max(1.0),
                        color,
                    });
                }
            }
        };

        let single = line.len() == 1;
        for (atom_idx, atom) in line.into_iter().enumerate() {
            let cur_info = AtomGapInfo::from_atom(&atom);
            if let Some(prev) = prev_info {
                let extra = if atom_idx > 0 {
                    justify_deltas.get(atom_idx - 1).copied().unwrap_or(0.0)
                } else {
                    0.0
                };
                let gap = inter_atom_gap_info(prev, cur_info, sf) + extra;
                cur_x += gap;
                if gap.abs() > 0.005 {
                    merge = false;
                }
            }
            prev_info = Some(cur_info);

            match atom {
                Atom::GlyphRun {
                    text,
                    face,
                    em_px,
                    color,
                    width,
                    ascent,
                    descent,
                    is_code,
                    span,
                    link_url,
                    is_strike,
                    ..
                } => {
                    // Track contiguous link span on this visual line.
                    match (&mut active_link, &link_url) {
                        (Some((cur_u, _, lx1, top, bot, sp)), Some(new_u))
                            if Arc::ptr_eq(cur_u, new_u) =>
                        {
                            *lx1 = cur_x + width;
                            *top = top.min(baseline_y - ascent);
                            *bot = bot.max(baseline_y + descent);
                            *sp = sp.union(span);
                        }
                        _ => {
                            flush_link(&mut active_link, elements, links);
                            if let Some(u) = link_url {
                                active_link = Some((
                                    u,
                                    cur_x,
                                    cur_x + width,
                                    baseline_y - ascent,
                                    baseline_y + descent,
                                    span,
                                ));
                            }
                        }
                    }
                    // Track contiguous strikethrough span on this visual line.
                    if is_strike {
                        match &mut active_strike {
                            Some((_, sx1, _, _)) => *sx1 = cur_x + width,
                            None => {
                                active_strike = Some((
                                    cur_x,
                                    cur_x + width,
                                    baseline_y - ascent * 0.34,
                                    color,
                                ));
                            }
                        }
                    } else {
                        flush_strike(&mut active_strike, elements);
                    }

                    let join = merge;
                    merge = !is_code && !text.is_single_space() && !text.is_empty();
                    if join
                        && merge
                        && let Some(LayoutElement::Text {
                            text: prev,
                            face: pf,
                            em_px: pe,
                            color: pc,
                            span: pspan,
                            ..
                        }) = elements.last_mut()
                        && *pf == face
                        && *pe == em_px
                        && *pc == color
                    {
                        text.push_into(prev);
                        *pspan = pspan.union(span);
                        cur_x += width;
                        continue;
                    }
                    if is_code {
                        let pad_x = em_px * 0.275;
                        let pad_y = em_px * 0.14;
                        let pill_y = baseline_y - ascent - pad_y;
                        let pill_h = ascent + descent + pad_y * 2.0;
                        elements.push(LayoutElement::Rect {
                            x: cur_x,
                            y: pill_y,
                            w: width,
                            h: pill_h,
                            color: palette.inline_code_bg,
                            radius: 4.0 * sf,
                            border_color: Some(palette.code_border),
                            border_width: (0.85 * sf).max(1.0),
                            span,
                        });
                        elements.push(LayoutElement::Text {
                            x: cur_x + pad_x,
                            baseline_y,
                            text: text.into_string(),
                            face,
                            em_px,
                            color,
                            span,
                        });
                    } else if !text.is_empty() && !text.is_single_space() {
                        elements.push(LayoutElement::Text {
                            x: cur_x,
                            baseline_y,
                            text: text.into_string(),
                            face,
                            em_px,
                            color,
                            span,
                        });
                    }
                    cur_x += width;
                }

                Atom::Image {
                    image,
                    width,
                    height,
                    line_width,
                    span,
                } => {
                    flush_link(&mut active_link, elements, links);
                    flush_strike(&mut active_strike, elements);
                    merge = false;
                    let offset = if single {
                        (line_width - width) * 0.5
                    } else {
                        0.0
                    };
                    elements.push(LayoutElement::Image {
                        x: cur_x + offset,
                        y: baseline_y - height,
                        w: width,
                        h: height,
                        image,
                        span,
                    });
                    cur_x += width;
                }
                Atom::Math {
                    formula,
                    width,
                    span,
                } => {
                    flush_link(&mut active_link, elements, links);
                    flush_strike(&mut active_strike, elements);
                    merge = false;
                    elements.push(LayoutElement::Math {
                        x: cur_x,
                        baseline_y,
                        formula,
                        span,
                    });
                    cur_x += width;
                }
            }
        }

        flush_link(&mut active_link, elements, links);
        flush_strike(&mut active_strike, elements);
        *cursor_y += line_h;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_word_keeps_graphemes_and_byte_ranges() {
        let fonts = FontSet::load();
        let s = "e\u{301}e\u{301}e\u{301}e\u{301}";
        let mut atom = glyph('e');
        if let Atom::GlyphRun { text, span, width, .. } = &mut atom {
            *text = AtomText::Owned(s.to_owned());
            *span = Span::new(5, 5 + s.len());
            *width = 80.;
        }
        let parts = split_overwide_atoms(vec![atom], 10., &fonts, &mut AdvanceCache::new());
        assert!(parts.len() > 1);
        let mut at = 5;
        for part in parts {
            let Atom::GlyphRun { text, span, .. } = part else { panic!() };
            assert_eq!(span.start, at);
            assert_eq!(text.into_string(), s[at - 5..span.end - 5]);
            assert_eq!((span.end - 5) % 3, 0);
            at = span.end;
        }
        assert_eq!(at, 5 + s.len());
    }

    fn glyph(ch: char) -> Atom {
        Atom::GlyphRun {
            text: AtomText::Char(ch),
            face: TextFace::Regular,
            em_px: 10.,
            color: Rgba::rgb(0, 0, 0),
            width: 10.,
            ascent: 8.,
            descent: 2.,
            is_code: false,
            is_space: ch == ' ',
            first_char: ch,
            last_char: ch,
            cjk_boundary: ch as u32 > 127,
            span: Span::empty(),
            link_url: None,
            is_strike: false,
        }
    }
    #[test]
    fn punctuation() {
        for text in ["甲乙丙！？丁", "甲乙丙……丁", "甲乙《文》丁"] {
            let expected_len = text.chars().count();
            for width in [30., 40.] {
                let a: Vec<_> = text.chars().map(glyph).collect();
                let lines = wrap_atoms(a, width, 1.);
                assert_eq!(lines.iter().map(Vec::len).sum::<usize>(), expected_len);
                for l in lines {
                    assert!(!l.first().unwrap().starts_no_start());
                    assert!(!l.last().unwrap().ends_no_end());
                }
            }
        }
    }
    #[test]
    fn spacing() {
        for (a, b, g) in [
            ('汉', 'A', 2.6),
            ('A', '汉', 2.6),
            ('。', 'A', 0.),
            ('汉', ' ', 0.),
        ] {
            assert_eq!(inter_atom_gap(&glyph(a), &glyph(b), 1.), g);
        }
    }

    #[test]
    fn clreq_punctuation_compression() {
        // Corner closing + corner closing: 0.45 + 0.05 - 0.14 = 0.36em
        for (a, b) in [('。', '”'), ('）', '，'), ('（', '《')] {
            let g = inter_atom_gap(&glyph(a), &glyph(b), 1.);
            assert!(
                (g - (-3.6)).abs() < 1e-4,
                "expected CLREQ compression -3.6 for {a}{b}, got {g}"
            );
        }
        // Centered + opening (`：《`) or closing + opening (`》（`): capped at -0.42em
        for (a, b) in [('：', '「'), ('》', '（')] {
            let g = inter_atom_gap(&glyph(a), &glyph(b), 1.);
            assert!(
                (g - (-4.2)).abs() < 1e-4,
                "expected CLREQ compression -4.2 for {a}{b}, got {g}"
            );
        }
        // Centered (`！`) + corner closing (`」`): 0.25 + 0.05 - 0.14 = 0.16em (never collides)
        let g_excl = inter_atom_gap(&glyph('！'), &glyph('」'), 1.);
        assert!(
            (g_excl - (-1.6)).abs() < 1e-4,
            "expected gentle compression -1.6 for ！」, got {g_excl}"
        );
        // Normal CJK chars or non-adjacent punctuation should not compress.
        assert_eq!(inter_atom_gap(&glyph('汉'), &glyph('字'), 1.), 0.0);
        assert_eq!(inter_atom_gap(&glyph('汉'), &glyph('。'), 1.), 0.0);
    }

    #[test]
    fn dp_avoids_orphan_last_line_and_hangs_punctuation() {
        // 11 chars of 10px each in a 100px column: greedy produces 10 + 1 (orphan),
        // while DP rebalances into 6+5 / 7+4 / 8+3 / 9+2 to avoid a 1-char orphan.
        let atoms: Vec<_> = "甲乙丙丁戊己庚辛壬癸子".chars().map(glyph).collect();
        let lines = wrap_atoms(atoms, 100.0, 1.0);
        assert_eq!(lines.len(), 2);
        assert!(
            lines.last().unwrap().len() >= 2,
            "DP should avoid a 1-char orphan last line, got {:?}",
            lines.iter().map(Vec::len).collect::<Vec<_>>()
        );

        // 10 CJK chars + trailing period (110px) in a 105px column (max_w + 5px hang = 110px)
        // fits on 1 line cleanly instead of pulling the 10th char to a 2nd line.
        let hang_atoms: Vec<_> = "甲乙丙丁戊己庚辛壬癸。".chars().map(glyph).collect();
        let hang_lines = wrap_atoms(hang_atoms, 105.0, 1.0);
        assert_eq!(hang_lines.len(), 1, "trailing period should hang within 0.5em");
    }

    #[test]
    fn moderate_justification_aligns_without_rivers() {
        let line: Vec<_> = "甲乙丙丁戊己庚辛壬癸".chars().map(glyph).collect();
        // Natural width = 100px, max_w = 108px -> slack = 8px across 9 CJK gaps (cap = 9 * 1.4 = 12.6px)
        let deltas = compute_line_justify_deltas(&line, 108.0, 0.0, 10.0, 1.0);
        let sum: f32 = deltas.iter().sum();
        assert!((sum - 8.0).abs() < 1e-3, "expected full 8px distribution, got {sum}");
        // Huge slack (e.g. forced early wrap): anti-river cap prevents stretching > 0.55 * total_cap
        let huge = compute_line_justify_deltas(&line, 180.0, 0.0, 10.0, 1.0);
        let huge_sum: f32 = huge.iter().sum();
        assert!(huge_sum <= 12.6 * 0.55 + 1e-3, "expected anti-river cap, got {huge_sum}");
    }

    #[test]
    fn justify_redistributes_remaining_slack_after_saturation() {
        // Mixed gap classes with different cap/weight ratios:
        // - CJK <-> Latin micro-gap: w=1.5, cap=2.0  (ratio 1.333, saturates first)
        // - CJK <-> CJK:             w=1.0, cap=1.4  (ratio 1.400, saturates second)
        // - Latin space:             w=3.0, cap=4.5  (ratio 1.500, saturates last)
        let line: Vec<_> = "汉A 汉".chars().map(glyph).collect();
        // Natural width: 4 glyphs * 10 + 1 micro-gap (2.6) = 42.6
        // Stretchable gaps:
        //   (0) 汉<->A: w=1.5, cap=2.0
        //   (1) A<->' ': w=3.0, cap=4.5
        //   (2) ' '<->汉: w=3.0, cap=4.5
        // Total cap = 11.0; pick slack = 10.5 so gap (0) hits cap 2.0 while (1),(2) absorb 8.5.
        let max_w = 42.6 + 10.5;
        let deltas = compute_line_justify_deltas(&line, max_w, 0.0, 10.0, 1.0);
        assert!(
            (deltas[0] - 2.0).abs() < 1e-3,
            "expected micro-gap to saturate at 2.0, got {}",
            deltas[0]
        );
        let sum: f32 = deltas.iter().sum();
        assert!(
            (sum - 10.5).abs() < 1e-3,
            "expected exact redistribution summing to 10.5, got {sum}"
        );
        assert!(deltas[1] <= 4.5 + 1e-4 && deltas[2] <= 4.5 + 1e-4);
        assert!(
            (deltas[1] - 4.25).abs() < 1e-3 && (deltas[2] - 4.25).abs() < 1e-3,
            "expected remaining 8.5 split evenly across equal-weight spaces, got {:?}",
            deltas
        );
    }

    #[test]
    fn dp_badness_uses_actual_line_stretch_capacity() {
        // Equal width (90px in 100px column -> 10px slack), but very different stretch capacity:
        let comfortable = line_break_badness(90.0, 100.0, 20.0);
        let tight = line_break_badness(90.0, 100.0, 5.0);
        let rigid = line_break_badness(90.0, 100.0, 0.0);
        assert!(
            comfortable < tight && tight < rigid,
            "expected comfortable ({comfortable}) < tight ({tight}) < rigid ({rigid})"
        );
    }

    #[test]
    fn dp_no_fixed_24px_pruning_for_large_em_compression() {
        fn large_glyph(ch: char) -> Atom {
            Atom::GlyphRun {
                text: AtomText::Char(ch),
                face: TextFace::Regular,
                em_px: 100.0,
                color: Rgba::rgb(0, 0, 0),
                width: 100.0,
                ascent: 80.0,
                descent: 20.0,
                is_code: false,
                is_space: ch == ' ',
                first_char: ch,
                last_char: ch,
                cjk_boundary: ch as u32 > 127,
                span: Span::empty(),
                link_url: None,
                is_strike: false,
            }
        }
        // With em=100px, "甲。甲" -> "甲：『" compresses by -42px (> 24px!).
        // First two atoms ("甲：" = 200px) fit in max_w=260px.
        // At atom 2 ("「"), raw width is 300 - 42 = 258px <= 260px, which fits!
        // With a longer pair before it: "甲乙：「" in max_w=360px:
        //   "甲乙：" = 300px (fits),
        //   "甲乙：「" = 400 - 42 = 358px (fits!).
        // Now test intermediate > limit + 24px followed by compression back under limit:
        // "甲" (100), "乙" (100), "：" (100 -> 300), "「" (100, gap -42 -> 358),
        // "《" (100, gap -36 -> 422), with max_w = 358px, check "甲乙：「《" vs "甲乙：「":
        let atoms: Vec<_> = "甲乙：「".chars().map(large_glyph).collect();
        let lines = wrap_atoms(atoms, 358.0, 1.0);
        assert_eq!(lines.len(), 1, "compressed CLREQ pair should fit on 1 line");

        // Now force a case where an earlier valid break exists (found_fit = true),
        // the next legal break is > max_w + overhang + 24px at large em, and a later
        // punctuation run compresses back down so it fits within max_w:
        // Wait: "甲" (100) fits in max_w = 260 (w=100).
        // Next: "乙" (200), "：" (300 > 260 + 24 = 284, NOT legal before "「"),
        // "「" (300 + 100 - 42 = 358). With max_w = 360 it all fits on 1 line.
        // Test that no over-24px fixed cutoff breaks large-em hanging punctuation:
        // Trailing '。' has overhang = 0.5 * em = 50px (> 24px).
        let hang: Vec<_> = "甲乙丙。".chars().map(large_glyph).collect();
        let hang_lines = wrap_atoms(hang, 350.0, 1.0);
        assert_eq!(
            hang_lines.len(),
            1,
            "large-em trailing period (50px overhang) should fit without 24px cutoff"
        );
    }

    #[test]
    fn dp_handles_long_kinsoku_runs_cleanly() {
        let mut s = String::from("甲");
        s.extend(std::iter::repeat_n('。', 400));
        s.push('乙');
        let atoms: Vec<_> = s.chars().map(glyph).collect();
        let lines = wrap_atoms(atoms, 100.0, 1.0);
        assert_eq!(lines.iter().map(Vec::len).sum::<usize>(), 402);
        for l in &lines {
            assert!(!l.first().unwrap().starts_no_start());
            assert!(!l.last().unwrap().ends_no_end());
        }

        let mut open_run = String::from("甲");
        open_run.extend(std::iter::repeat_n('「', 400));
        open_run.push('乙');
        let open_atoms: Vec<_> = open_run.chars().map(glyph).collect();
        let open_lines = wrap_atoms(open_atoms, 100.0, 1.0);
        assert_eq!(open_lines.iter().map(Vec::len).sum::<usize>(), 402);
        for l in &open_lines {
            assert!(!l.first().unwrap().starts_no_start());
            assert!(!l.last().unwrap().ends_no_end());
        }
    }

    #[test]
    fn night_math_and_block_colors_use_palette() {
        let night = ThemePalette::night();
        let fonts = FontSet::load();
        let mut math = MathEngine::new();
        let mut adv_cache = AdvanceCache::new();
        let mut images = ImageCache::new(None);
        let doc = Document {
            blocks: vec![
                Block::DisplayMath {
                    latex: "E = mc^2".to_string(),
                    span: Span::new(0, 8),
                },
                Block::DisplayMath {
                    latex: r"\invalid_night_test{".to_string(),
                    span: Span::new(9, 29),
                },
                Block::Paragraph {
                    inlines: vec![Inline::Math {
                        latex: "x + y".to_string(),
                        span: Span::new(30, 35),
                    }],
                    span: Span::new(30, 35),
                },
                Block::BlockQuote {
                    blocks: vec![Block::Paragraph {
                        inlines: vec![
                            Inline::Text {
                                text: "[!NOTE]".to_string(),
                                span: Span::new(36, 43),
                            },
                            Inline::LineBreak {
                                span: Span::new(43, 44),
                            },
                            Inline::Text {
                                text: "night alert".to_string(),
                                span: Span::new(44, 55),
                            },
                        ],
                        span: Span::new(36, 55),
                    }],
                    span: Span::new(36, 55),
                },
                Block::Image {
                    alt: "missing night image".to_string(),
                    src: "does-not-exist-night.png".to_string(),
                    span: Span::new(56, 80),
                },
            ],
        };

        let layout = build_layout_with_options(
            &doc,
            1024,
            1.0,
            LayoutOptions {
                palette: night,
                zoom: 1.0,
                max_page_width: Theme::MAX_PAGE_WIDTH,
            },
            &fonts,
            &mut math,
            &mut adv_cache,
            &mut images,
        );

        let mut saw_math_card = false;
        let mut saw_math_error_card = false;
        let mut saw_math_error_text = false;
        let mut saw_math_glyph_or_rect = false;
        let mut saw_alert_title = false;
        let mut saw_image_placeholder = false;
        let mut saw_image_label = false;

        for elem in &layout.elements {
            match elem {
                LayoutElement::Rect {
                    color,
                    border_color,
                    span,
                    ..
                } => {
                    if *span == Span::new(0, 8) {
                        assert_eq!(*color, night.math_bg);
                        assert_eq!(*border_color, Some(night.math_border));
                        assert_ne!(*color, Theme::MATH_BG);
                        assert_ne!(*border_color, Some(Theme::MATH_BORDER));
                        saw_math_card = true;
                    } else if *span == Span::new(9, 29) {
                        assert_eq!(*color, night.math_bg);
                        assert_eq!(*border_color, Some(night.math_error_ink));
                        assert_ne!(*color, Theme::MATH_BG);
                        assert_ne!(*border_color, Some(Theme::MATH_ERROR_INK));
                        saw_math_error_card = true;
                    } else if *span == Span::new(36, 55) {
                        // Alert card background and bar must stay dark-palette themed.
                        assert_ne!(*color, Rgba::rgb(239, 244, 249));
                    } else if *span == Span::new(56, 80) {
                        assert_eq!(*color, night.code_bg);
                        assert_eq!(*border_color, Some(night.code_border));
                        assert_ne!(*color, Theme::CODE_BG);
                        assert_ne!(*border_color, Some(Theme::CODE_BORDER));
                        saw_image_placeholder = true;
                    }
                }
                LayoutElement::Text {
                    text, color, span, ..
                } => {
                    if *span == Span::new(9, 29) {
                        assert_eq!(*color, night.math_error_ink);
                        assert_ne!(*color, Theme::MATH_ERROR_INK);
                        saw_math_error_text = true;
                    } else if text == "NOTE" {
                        assert_eq!(*color, night.link_ink);
                        saw_alert_title = true;
                    } else if *span == Span::new(56, 80) {
                        assert_eq!(*color, night.muted_ink);
                        assert_ne!(*color, Theme::MUTED_INK);
                        saw_image_label = true;
                    }
                }
                LayoutElement::Math { formula, .. } => {
                    for item in &formula.items {
                        let c = match item {
                            crate::math::MathQuadItem::Rect { color, .. } => *color,
                            crate::math::MathQuadItem::Glyph { color, .. } => *color,
                        };
                        assert_eq!(c, night.ink, "math item must use night ink color");
                        saw_math_glyph_or_rect = true;
                    }
                }
                _ => {}
            }
        }

        assert!(saw_math_card, "expected display math card in layout");
        assert!(saw_math_error_card, "expected display math error card");
        assert!(saw_math_error_text, "expected display math error text");
        assert!(
            saw_math_glyph_or_rect,
            "expected rendered math items using night ink"
        );
        assert!(saw_alert_title, "expected dark NOTE alert heading");
        assert!(saw_image_placeholder, "expected missing image placeholder");
        assert!(saw_image_label, "expected missing image placeholder label");
    }
}

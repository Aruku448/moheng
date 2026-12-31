//! Cached document layout engine with CJK kinsoku shori (禁则处理) and baseline-aligned inline math.

use std::sync::Arc;

use crate::fonts::{FontSet, TextFace, is_cjk_char};
use crate::markdown::{Block, Document, Inline};
use crate::math::{CachedFormula, MathEngine};
use crate::theme::{Rgba, Theme};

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
    },
    /// Positioned math formula (inline or display) anchored by its baseline.
    Math {
        x: f32,
        baseline_y: f32,
        formula: Arc<CachedFormula>,
    },
}

impl LayoutElement {
    pub fn y_bounds(&self) -> (f32, f32) {
        match self {
            LayoutElement::Rect { y, h, .. } => (*y, *y + *h),
            LayoutElement::HLine { y, thickness, .. } => (*y - *thickness, *y + *thickness),
            LayoutElement::Text {
                baseline_y, em_px, ..
            } => (*baseline_y - *em_px * 1.25, *baseline_y + *em_px * 0.55),
            LayoutElement::Math {
                baseline_y,
                formula,
                ..
            } => (
                *baseline_y - formula.height_px - formula.pad_px - 2.0,
                *baseline_y + formula.depth_px + formula.pad_px + 2.0,
            ),
        }
    }
}

pub struct CachedLayout {
    pub viewport_w: u32,
    pub scale_factor: f32,
    pub paper_x: f32,
    pub paper_y: f32,
    pub paper_w: f32,
    pub total_height: f32,
    pub elements: Vec<LayoutElement>,
}

/// Atomic breakable token for inline line breaking.
#[derive(Clone)]
enum Atom {
    GlyphRun {
        text: String,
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
    },
    Math {
        formula: Arc<CachedFormula>,
        width: f32,
    },
}

impl Atom {
    fn width(&self) -> f32 {
        match self {
            Atom::GlyphRun { width, .. } => *width,
            Atom::Math { width, .. } => *width,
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

    fn is_cjk(&self) -> bool {
        match self {
            Atom::GlyphRun { cjk_boundary, .. } => *cjk_boundary,
            Atom::Math { .. } => false,
        }
    }
}

pub fn build_layout(
    doc: &Document,
    viewport_w: u32,
    scale_factor: f32,
    fonts: &FontSet,
    math: &mut MathEngine,
) -> CachedLayout {
    let sf = scale_factor.max(0.5);
    let vw = viewport_w as f32;

    let desk_mx = (Theme::DESK_MARGIN_X * sf).min(vw * 0.04);
    let paper_w = (Theme::MAX_PAGE_WIDTH * sf).min((vw - desk_mx * 2.0).max(200.0 * sf));
    let paper_x = ((vw - paper_w) * 0.5).max(0.0);
    let paper_y = Theme::DESK_MARGIN_Y * sf;

    let pad_x = (Theme::PAGE_PADDING_X * sf).min(paper_w * 0.12);
    let content_x = paper_x + pad_x;
    let content_w = (paper_w - pad_x * 2.0).max(120.0 * sf);

    let mut cursor_y = paper_y + Theme::PAGE_PADDING_TOP * sf;
    let mut elements = Vec::new();

    layout_blocks(
        &doc.blocks,
        content_x,
        content_w,
        sf,
        Theme::INK,
        &mut cursor_y,
        &mut elements,
        fonts,
        math,
    );

    let total_height = cursor_y + Theme::PAGE_PADDING_BOTTOM * sf + Theme::DESK_MARGIN_Y * sf;

    CachedLayout {
        viewport_w,
        scale_factor: sf,
        paper_x,
        paper_y,
        paper_w,
        total_height,
        elements,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_blocks(
    blocks: &[Block],
    x: f32,
    w: f32,
    sf: f32,
    base_color: Rgba,
    cursor_y: &mut f32,
    elements: &mut Vec<LayoutElement>,
    fonts: &FontSet,
    math: &mut MathEngine,
) {
    let base_em = Theme::BASE_FONT_SIZE * sf;

    for (idx, block) in blocks.iter().enumerate() {
        match block {
            Block::Heading { level, inlines } => {
                if idx > 0 {
                    *cursor_y += match level {
                        1 => 22.0 * sf,
                        2 => 18.0 * sf,
                        _ => 12.0 * sf,
                    };
                }
                let em_px = Theme::heading_size(*level) * sf;
                let atoms = tokenize_inlines(
                    inlines,
                    TextFace::Bold,
                    em_px,
                    Theme::HEADING_INK,
                    fonts,
                    math,
                );
                let lines = wrap_atoms(&atoms, w, sf);
                emit_lines(
                    &lines,
                    x,
                    em_px,
                    Theme::HEADING_LINE_HEIGHT_RATIO,
                    sf,
                    cursor_y,
                    elements,
                    fonts,
                );
                if *level == 1 {
                    *cursor_y += 6.0 * sf;
                    elements.push(LayoutElement::HLine {
                        x,
                        y: *cursor_y,
                        w,
                        thickness: (1.5 * sf).max(1.0),
                        color: Theme::ACCENT,
                    });
                    *cursor_y += 14.0 * sf;
                } else if *level == 2 {
                    *cursor_y += 4.0 * sf;
                    elements.push(LayoutElement::HLine {
                        x,
                        y: *cursor_y,
                        w,
                        thickness: (1.0 * sf).max(1.0),
                        color: Theme::RULE,
                    });
                    *cursor_y += 11.0 * sf;
                } else {
                    *cursor_y += 7.0 * sf;
                }
            }

            Block::Paragraph { inlines } => {
                let atoms =
                    tokenize_inlines(inlines, TextFace::Regular, base_em, base_color, fonts, math);
                let lines = wrap_atoms(&atoms, w, sf);
                emit_lines(
                    &lines,
                    x,
                    base_em,
                    Theme::LINE_HEIGHT_RATIO,
                    sf,
                    cursor_y,
                    elements,
                    fonts,
                );
                *cursor_y += 12.0 * sf;
            }

            Block::DisplayMath { latex } => {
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
                        color: Theme::MATH_BG,
                        radius: 6.0 * sf,
                        border_color: Some(Theme::MATH_ERROR_INK),
                        border_width: (1.0 * sf).max(1.0),
                    });
                    let (asc, _) =
                        fonts.line_ascent_descent(TextFace::Mono, Theme::CODE_FONT_SIZE * sf);
                    elements.push(LayoutElement::Text {
                        x: x + pad_x,
                        baseline_y: *cursor_y + pad_y * 0.5 + asc,
                        text: format!("{err}  |  {latex}"),
                        face: TextFace::Mono,
                        em_px: Theme::CODE_FONT_SIZE * sf,
                        color: Theme::MATH_ERROR_INK,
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
                        color: Theme::MATH_BG,
                        radius: 6.0 * sf,
                        border_color: Some(Theme::MATH_BORDER),
                        border_width: (1.0 * sf).max(1.0),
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
                    });
                    *cursor_y += card_h + 14.0 * sf;
                }
            }

            Block::CodeBlock { lang, code } => {
                *cursor_y += 6.0 * sf;
                let code_em = Theme::CODE_FONT_SIZE * sf;
                let line_h = code_em * Theme::CODE_LINE_HEIGHT_RATIO;
                let pad_x = 18.0 * sf;
                let pad_y = 14.0 * sf;
                let header_h = if lang.is_empty() { 0.0 } else { 20.0 * sf };
                let lines: Vec<&str> = if code.is_empty() {
                    vec![""]
                } else {
                    code.lines().collect()
                };
                let card_h = header_h + pad_y * 2.0 + lines.len() as f32 * line_h;

                elements.push(LayoutElement::Rect {
                    x,
                    y: *cursor_y,
                    w,
                    h: card_h,
                    color: Theme::CODE_BG,
                    radius: 6.0 * sf,
                    border_color: Some(Theme::CODE_BORDER),
                    border_width: (1.0 * sf).max(1.0),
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
                        color: Theme::CODE_LANG_INK,
                    });
                    ly += header_h;
                }

                let (asc, desc) = fonts.line_ascent_descent(TextFace::Mono, code_em);
                let top_pad = ((line_h - (asc + desc)) * 0.5).max(0.0);
                for line in lines {
                    if !line.is_empty() {
                        elements.push(LayoutElement::Text {
                            x: x + pad_x,
                            baseline_y: ly + top_pad + asc,
                            text: line.replace('\t', "    "),
                            face: TextFace::Mono,
                            em_px: code_em,
                            color: Theme::INK,
                        });
                    }
                    ly += line_h;
                }

                *cursor_y += card_h + 14.0 * sf;
            }

            Block::BlockQuote { blocks: inner } => {
                *cursor_y += 4.0 * sf;
                let bar_w = (3.5 * sf).max(2.5);
                let indent = 18.0 * sf;
                let start_y = *cursor_y;
                layout_blocks(
                    inner,
                    x + indent,
                    (w - indent).max(80.0 * sf),
                    sf,
                    Theme::MUTED_INK,
                    cursor_y,
                    elements,
                    fonts,
                    math,
                );
                let bar_h = (*cursor_y - start_y - 8.0 * sf).max(base_em);
                elements.push(LayoutElement::Rect {
                    x,
                    y: start_y,
                    w: bar_w,
                    h: bar_h,
                    color: Theme::QUOTE_BAR,
                    radius: bar_w * 0.5,
                    border_color: None,
                    border_width: 0.0,
                });
                *cursor_y += 8.0 * sf;
            }

            Block::ListItem {
                depth,
                marker,
                inlines,
            } => {
                let indent = (22.0 + *depth as f32 * 22.0) * sf;
                let marker_x = x + (*depth as f32 * 22.0 + 4.0) * sf;
                let (asc, desc) = fonts.line_ascent_descent(TextFace::Regular, base_em);
                let line_h = base_em * Theme::LINE_HEIGHT_RATIO;
                let first_baseline_shift = ((line_h - (asc + desc)) * 0.5).max(0.0) + asc;

                elements.push(LayoutElement::Text {
                    x: marker_x,
                    baseline_y: *cursor_y + first_baseline_shift,
                    text: marker.clone(),
                    face: TextFace::Bold,
                    em_px: base_em,
                    color: Theme::ACCENT,
                });

                let atoms =
                    tokenize_inlines(inlines, TextFace::Regular, base_em, base_color, fonts, math);
                let lines = wrap_atoms(&atoms, (w - indent).max(80.0 * sf), sf);
                emit_lines(
                    &lines,
                    x + indent,
                    base_em,
                    Theme::LINE_HEIGHT_RATIO,
                    sf,
                    cursor_y,
                    elements,
                    fonts,
                );
                *cursor_y += 5.0 * sf;
            }

            Block::Table { headers, rows } => {
                let cols = headers
                    .len()
                    .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
                if cols == 0 {
                    continue;
                }
                *cursor_y += 8.0 * sf;
                let col_w = w / cols as f32;
                let cell_px = 10.0 * sf;
                let cell_py = 8.0 * sf;
                let cell_em = base_em * 0.92;

                // Header row.
                let header_y = *cursor_y;
                let mut max_h = cell_em * 1.4 + cell_py * 2.0;
                let mut cell_layouts = Vec::with_capacity(cols);
                for c in 0..cols {
                    let inlines = headers.get(c).map(|v| v.as_slice()).unwrap_or(&[]);
                    let atoms = tokenize_inlines(
                        inlines,
                        TextFace::Bold,
                        cell_em,
                        Theme::HEADING_INK,
                        fonts,
                        math,
                    );
                    let lines = wrap_atoms(&atoms, (col_w - cell_px * 2.0).max(32.0 * sf), sf);
                    let h = measure_lines_height(&lines, cell_em, 1.42) + cell_py * 2.0;
                    max_h = max_h.max(h);
                    cell_layouts.push(lines);
                }
                elements.push(LayoutElement::Rect {
                    x,
                    y: header_y,
                    w,
                    h: max_h,
                    color: Theme::TABLE_HEADER_BG,
                    radius: 0.0,
                    border_color: Some(Theme::RULE),
                    border_width: (1.0 * sf).max(1.0),
                });
                for (c, lines) in cell_layouts.into_iter().enumerate() {
                    let mut cy = header_y + cell_py;
                    emit_lines(
                        &lines,
                        x + c as f32 * col_w + cell_px,
                        cell_em,
                        1.42,
                        sf,
                        &mut cy,
                        elements,
                        fonts,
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
                        let atoms = tokenize_inlines(
                            inlines,
                            TextFace::Regular,
                            cell_em,
                            base_color,
                            fonts,
                            math,
                        );
                        let lines = wrap_atoms(&atoms, (col_w - cell_px * 2.0).max(32.0 * sf), sf);
                        let h = measure_lines_height(&lines, cell_em, 1.42) + cell_py * 2.0;
                        r_max_h = r_max_h.max(h);
                        r_layouts.push(lines);
                    }
                    let bg = if r_idx % 2 == 1 {
                        Theme::TABLE_ALT_BG
                    } else {
                        Theme::PAPER_BG
                    };
                    elements.push(LayoutElement::Rect {
                        x,
                        y: row_y,
                        w,
                        h: r_max_h,
                        color: bg,
                        radius: 0.0,
                        border_color: Some(Theme::RULE),
                        border_width: (1.0 * sf).max(1.0),
                    });
                    for (c, lines) in r_layouts.into_iter().enumerate() {
                        let mut cy = row_y + cell_py;
                        emit_lines(
                            &lines,
                            x + c as f32 * col_w + cell_px,
                            cell_em,
                            1.42,
                            sf,
                            &mut cy,
                            elements,
                            fonts,
                        );
                    }
                    *cursor_y += r_max_h;
                }
                *cursor_y += 14.0 * sf;
            }

            Block::HorizontalRule => {
                *cursor_y += 12.0 * sf;
                elements.push(LayoutElement::HLine {
                    x,
                    y: *cursor_y,
                    w,
                    thickness: (1.2 * sf).max(1.0),
                    color: Theme::RULE,
                });
                *cursor_y += 16.0 * sf;
            }
        }
    }
}

fn tokenize_inlines(
    inlines: &[Inline],
    face: TextFace,
    em_px: f32,
    color: Rgba,
    fonts: &FontSet,
    math: &mut MathEngine,
) -> Vec<Atom> {
    let mut atoms = Vec::new();
    push_inlines(inlines, face, em_px, color, fonts, math, &mut atoms);
    atoms
}

fn push_inlines(
    inlines: &[Inline],
    face: TextFace,
    em_px: f32,
    color: Rgba,
    fonts: &FontSet,
    math: &mut MathEngine,
    atoms: &mut Vec<Atom>,
) {
    for inline in inlines {
        match inline {
            Inline::Text(s) => {
                let (asc, desc) = fonts.line_ascent_descent(face, em_px);
                let mut chars = s.chars().peekable();
                while let Some(ch) = chars.next() {
                    if ch.is_whitespace() {
                        let adv = fonts.char_advance(' ', face, em_px);
                        atoms.push(Atom::GlyphRun {
                            text: " ".to_string(),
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
                        });
                    } else if is_cjk_char(ch) {
                        let adv = fonts.char_advance(ch, face, em_px);
                        atoms.push(Atom::GlyphRun {
                            text: ch.to_string(),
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
                        });
                    } else if is_no_line_start(ch) || is_no_line_end(ch) {
                        let adv = fonts.char_advance(ch, face, em_px);
                        atoms.push(Atom::GlyphRun {
                            text: ch.to_string(),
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
                        });
                    } else {
                        // Collect an atomic ASCII/Latin word so words don't split mid-word.
                        let mut word = String::new();
                        word.push(ch);
                        let mut w = fonts.char_advance(ch, face, em_px);
                        while let Some(&next) = chars.peek() {
                            if next.is_whitespace()
                                || is_cjk_char(next)
                                || is_no_line_start(next)
                                || is_no_line_end(next)
                            {
                                break;
                            }
                            let c = chars.next().unwrap();
                            w += fonts.char_advance(c, face, em_px);
                            word.push(c);
                        }
                        let first_char = word.chars().next().unwrap_or(ch);
                        let last_char = word.chars().last().unwrap_or(ch);
                        atoms.push(Atom::GlyphRun {
                            text: word,
                            face,
                            em_px,
                            color,
                            width: w,
                            ascent: asc,
                            descent: desc,
                            is_code: false,
                            is_space: false,
                            first_char,
                            last_char,
                            cjk_boundary: false,
                        });
                    }
                }
            }

            Inline::Bold(inner) => {
                push_inlines(inner, TextFace::Bold, em_px, color, fonts, math, atoms);
            }

            Inline::Italic(inner) => {
                push_inlines(inner, TextFace::Italic, em_px, color, fonts, math, atoms);
            }

            Inline::Code(code) => {
                let code_em = em_px * 0.88;
                let (asc, desc) = fonts.line_ascent_descent(TextFace::Mono, code_em);
                let w: f32 = code
                    .chars()
                    .map(|c| fonts.char_advance(c, TextFace::Mono, code_em))
                    .sum();
                let first_char = code.chars().next().unwrap_or(' ');
                let last_char = code.chars().last().unwrap_or(' ');
                atoms.push(Atom::GlyphRun {
                    text: code.clone(),
                    face: TextFace::Mono,
                    em_px: code_em,
                    color: Theme::INLINE_CODE_INK,
                    width: w + code_em * 0.55,
                    ascent: asc,
                    descent: desc,
                    is_code: true,
                    is_space: false,
                    first_char,
                    last_char,
                    cjk_boundary: false,
                });
            }

            Inline::Math(latex) => {
                let formula = math.get_or_layout(latex, false, em_px * 1.02, color, fonts);
                if formula.error.is_some() {
                    let (asc, desc) = fonts.line_ascent_descent(TextFace::Mono, em_px * 0.88);
                    let txt = format!("${latex}$");
                    let w: f32 = txt
                        .chars()
                        .map(|c| fonts.char_advance(c, TextFace::Mono, em_px * 0.88))
                        .sum();
                    atoms.push(Atom::GlyphRun {
                        text: txt,
                        face: TextFace::Mono,
                        em_px: em_px * 0.88,
                        color: Theme::MATH_ERROR_INK,
                        width: w,
                        ascent: asc,
                        descent: desc,
                        is_code: true,
                        is_space: false,
                        first_char: '$',
                        last_char: '$',
                        cjk_boundary: false,
                    });
                } else {
                    let width = formula.width_px;
                    atoms.push(Atom::Math { formula, width });
                }
            }

            Inline::Link { text, .. } => {
                push_inlines(
                    &[Inline::Text(text.clone())],
                    face,
                    em_px,
                    Theme::LINK_INK,
                    fonts,
                    math,
                    atoms,
                );
            }
        }
    }
}

/// Subtle micro-spacing between adjacent CJK and Latin/Math runs.
#[inline]
fn inter_atom_gap(prev: &Atom, next: &Atom, sf: f32) -> f32 {
    if prev.is_space() || next.is_space() {
        return 0.0;
    }
    let word = |atom: &Atom, first: bool| match atom {
        Atom::Math { .. } => true,
        Atom::GlyphRun {
            first_char,
            last_char,
            ..
        } => (if first { *first_char } else { *last_char }).is_alphanumeric(),
    };
    if prev.is_cjk() != next.is_cjk() && word(prev, false) && word(next, true) {
        2.6 * sf
    } else {
        0.0
    }
}

fn wrap_atoms(atoms: &[Atom], max_w: f32, sf: f32) -> Vec<Vec<Atom>> {
    if atoms.is_empty() {
        return Vec::new();
    }

    let mut lines: Vec<Vec<Atom>> = Vec::new();
    let mut cur: Vec<Atom> = Vec::new();
    let mut cur_w = 0.0_f32;

    for atom in atoms {
        // Trim leading spaces at start of a wrapped line.
        if cur.is_empty() && atom.is_space() {
            continue;
        }
        let gap = cur.last().map_or(0.0, |p| inter_atom_gap(p, atom, sf));
        let need = atom.width() + gap;

        if !cur.is_empty() && cur_w + need > max_w {
            // Trim trailing spaces from the ending line.
            while cur.last().is_some_and(|a| a.is_space()) {
                cur.pop();
            }

            // Find the last legal boundary, keeping punctuation clusters intact.
            let mut cut = cur.len();
            while cut > 0
                && (cur[cut - 1].ends_no_end() || cur.get(cut).unwrap_or(atom).starts_no_start())
            {
                cut -= 1;
            }
            if cut == 0 {
                if !atom.is_space() {
                    cur.push(atom.clone());
                }
                cur_w = compute_line_width(&cur, sf);
                continue;
            }
            let carry = cur.split_off(cut);
            while cur.last().is_some_and(Atom::is_space) {
                cur.pop();
            }
            lines.push(std::mem::take(&mut cur));

            if !atom.is_space() {
                for c in carry {
                    cur.push(c);
                }
                cur.push(atom.clone());
            } else {
                cur = carry;
            }
            cur_w = compute_line_width(&cur, sf);
        } else {
            cur.push(atom.clone());
            cur_w += need;
        }
    }

    while cur.last().is_some_and(|a| a.is_space()) {
        cur.pop();
    }
    if !cur.is_empty() {
        lines.push(cur);
    }

    lines
}

fn compute_line_width(line: &[Atom], sf: f32) -> f32 {
    let mut w = 0.0;
    for (i, atom) in line.iter().enumerate() {
        if i > 0 {
            w += inter_atom_gap(&line[i - 1], atom, sf);
        }
        w += atom.width();
    }
    w
}

fn line_metrics(line: &[Atom], base_em: f32, ratio: f32) -> (f32, f32, f32) {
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
    (baseline_offset, total_h, max_desc)
}

fn measure_lines_height(lines: &[Vec<Atom>], base_em: f32, ratio: f32) -> f32 {
    lines
        .iter()
        .map(|l| line_metrics(l, base_em, ratio).1)
        .sum()
}

#[allow(clippy::too_many_arguments)]
fn emit_lines(
    lines: &[Vec<Atom>],
    x: f32,
    base_em: f32,
    ratio: f32,
    sf: f32,
    cursor_y: &mut f32,
    elements: &mut Vec<LayoutElement>,
    _fonts: &FontSet,
) {
    for line in lines {
        let (baseline_offset, line_h, _) = line_metrics(line, base_em, ratio);
        let baseline_y = *cursor_y + baseline_offset;
        let mut cur_x = x;

        for (i, atom) in line.iter().enumerate() {
            if i > 0 {
                cur_x += inter_atom_gap(&line[i - 1], atom, sf);
            }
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
                    ..
                } => {
                    if *is_code {
                        let pad_x = *em_px * 0.275;
                        let pad_y = *em_px * 0.14;
                        let pill_y = baseline_y - *ascent - pad_y;
                        let pill_h = *ascent + *descent + pad_y * 2.0;
                        elements.push(LayoutElement::Rect {
                            x: cur_x,
                            y: pill_y,
                            w: *width,
                            h: pill_h,
                            color: Theme::INLINE_CODE_BG,
                            radius: 3.5 * sf,
                            border_color: None,
                            border_width: 0.0,
                        });
                        elements.push(LayoutElement::Text {
                            x: cur_x + pad_x,
                            baseline_y,
                            text: text.clone(),
                            face: *face,
                            em_px: *em_px,
                            color: *color,
                        });
                    } else if !text.is_empty() && text != " " {
                        elements.push(LayoutElement::Text {
                            x: cur_x,
                            baseline_y,
                            text: text.clone(),
                            face: *face,
                            em_px: *em_px,
                            color: *color,
                        });
                    }
                    cur_x += *width;
                }

                Atom::Math { formula, width } => {
                    elements.push(LayoutElement::Math {
                        x: cur_x,
                        baseline_y,
                        formula: Arc::clone(formula),
                    });
                    cur_x += *width;
                }
            }
        }

        *cursor_y += line_h;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn glyph(ch: char) -> Atom {
        Atom::GlyphRun {
            text: ch.to_string(),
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
        }
    }
    #[test]
    fn punctuation() {
        for text in ["甲乙丙！？丁", "甲乙丙……丁", "甲乙《文》丁"] {
            let a: Vec<_> = text.chars().map(glyph).collect();
            for width in [30., 40.] {
                let lines = wrap_atoms(&a, width, 1.);
                assert_eq!(lines.iter().map(Vec::len).sum::<usize>(), a.len());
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
}

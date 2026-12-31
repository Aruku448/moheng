//! Font management for body text (CJK + Latin + Mono) and embedded KaTeX math fonts.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ab_glyph::{Font, FontArc, FontVec, PxScale, ScaleFont};
use ratex_font::{FontId, katex_ttf_glyph_char};
use ratex_katex_fonts::ttf_bytes;

use crate::config::{BodyWeight, FontStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextFace {
    Regular,
    Bold,
    Italic,
    Mono,
}

pub struct FontSet {
    pub body_regular: FontArc,
    pub body_bold: FontArc,
    pub body_italic: FontArc,
    pub mono: FontArc,
    pub cjk: Option<FontArc>,
    pub cjk_bold: Option<FontArc>,
    fallback_fonts: Vec<(FontArc, f32)>,
    katex_fonts: HashMap<FontId, (FontArc, f32)>,
    body_regular_ratio: f32,
    body_bold_ratio: f32,
    body_italic_ratio: f32,
    mono_ratio: f32,
    cjk_ratio: f32,
    cjk_bold_ratio: f32,
    empty_fallback: Arc<HashMap<char, ratex_layout::FallbackGlyphMetrics>>,
}

/// Quantize a pixel em-size to 0.1px increments (minimum 1.0px).
#[inline]
pub fn quantize_em(em_px: f32) -> (u32, f32) {
    let tenths = (em_px * 10.0).round().max(10.0) as u32;
    (tenths, tenths as f32 / 10.0)
}

#[inline]
fn font_scale_ratio(font: &FontArc) -> f32 {
    let upm = font.units_per_em().unwrap_or(1000.0);
    font.height_unscaled() / upm
}

/// Convert a desired em-size in pixels into an `ab_glyph::PxScale` so that
/// `1.0 em` in font design units renders at exactly `em_px` pixels.
#[inline]
pub fn em_to_px_scale(font: &FontArc, em_px: f32) -> PxScale {
    PxScale::from(em_px * font_scale_ratio(font))
}

#[derive(Clone, Copy)]
struct AdvanceEntry {
    key: u64,
    adv: f32,
}

const ADVANCE_CACHE_SIZE: usize = 4096;
const ADVANCE_CACHE_MASK: usize = ADVANCE_CACHE_SIZE - 1;

/// Fixed-size, lock-free direct-mapped cache for `FontSet::char_advance`.
pub struct AdvanceCache {
    entries: Box<[AdvanceEntry; ADVANCE_CACHE_SIZE]>,
}

impl AdvanceCache {
    pub fn new() -> Self {
        Self {
            entries: vec![AdvanceEntry { key: 0, adv: 0.0 }; ADVANCE_CACHE_SIZE]
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_| unreachable!()),
        }
    }

    #[inline]
    pub fn char_advance(&mut self, fonts: &FontSet, ch: char, face: TextFace, em_px: f32) -> f32 {
        let (em_tenths, actual_em) = quantize_em(em_px);
        // Non-zero sentinel guaranteed because em_tenths >= 10.
        let key = ((face as u64) << 56) | ((em_tenths as u64) << 32) | (ch as u64);
        let slot = ((key.wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> 52) as usize & ADVANCE_CACHE_MASK;
        let entry = &mut self.entries[slot];
        if entry.key == key {
            return entry.adv;
        }
        let adv = fonts.char_advance(ch, face, actual_em);
        entry.key = key;
        entry.adv = adv;
        adv
    }
}

impl Default for AdvanceCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Return true if `ch` belongs to a CJK/East-Asian wide script or fullwidth punctuation.
#[inline]
pub fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x00B7 | 0x2014 | 0x2018..=0x2019 | 0x201C..=0x201D | 0x2026
        | 0x2E80..=0x2EFF // CJK Radicals Supplement
        | 0x2F00..=0x2FDF // Kangxi Radicals
        | 0x3000..=0x303F // CJK Symbols and Punctuation
        | 0x3040..=0x309F // Hiragana
        | 0x30A0..=0x30FF // Katakana
        | 0x3100..=0x312F // Bopomofo
        | 0x31C0..=0x31EF // CJK Strokes
        | 0x3200..=0x32FF // Enclosed CJK Letters and Months
        | 0x3300..=0x33FF // CJK Compatibility
        | 0x3400..=0x4DBF // CJK Unified Ideographs Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xAC00..=0xD7AF // Hangul Syllables
        | 0xF900..=0xFAFF // CJK Compatibility Ideographs
        | 0xFE30..=0xFE4F // CJK Compatibility Forms
        | 0xFF00..=0xFFEF // Halfwidth and Fullwidth Forms
        | 0x20000..=0x2A6DF // CJK Unified Ideographs Extension B
        | 0x2A700..=0x2CEAF // Extensions C-E
        | 0x2CEB0..=0x2EBEF // Extension F
        | 0x30000..=0x3134F // Extension G
    )
}

impl FontSet {
    pub fn load() -> Self {
        Self::load_with_prefs(None, None, None)
    }

    pub fn load_with_prefs(
        cjk_pref: Option<&str>,
        latin_pref: Option<&str>,
        mono_pref: Option<&str>,
    ) -> Self {
        Self::load_with_style(FontStyle::Sans, cjk_pref, latin_pref, mono_pref)
    }

    pub fn load_with_style(
        font_style: FontStyle,
        cjk_pref: Option<&str>,
        latin_pref: Option<&str>,
        mono_pref: Option<&str>,
    ) -> Self {
        Self::load_with_options(
            font_style,
            BodyWeight::Regular,
            cjk_pref,
            latin_pref,
            mono_pref,
        )
    }

    pub fn load_with_options(
        font_style: FontStyle,
        body_weight: BodyWeight,
        cjk_pref: Option<&str>,
        latin_pref: Option<&str>,
        mono_pref: Option<&str>,
    ) -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();

        // Support both standalone TTF/OTF and multi-face TTC collections (e.g. Inter.ttc, NotoSerifCJK.ttc).
        let load_face = |id: fontdb::ID| -> Option<FontArc> {
            db.with_face_data(id, |data, index| {
                FontVec::try_from_vec_and_index(data.to_vec(), index)
                    .map(FontArc::new)
                    .ok()
            })
            .flatten()
        };

        let mut seen_ids: HashSet<fontdb::ID> = HashSet::new();

        let find_font = |seen: &mut HashSet<fontdb::ID>,
                         families: &[&str],
                         weight: fontdb::Weight,
                         style: fontdb::Style|
         -> Option<FontArc> {
            for fam in families {
                let query = fontdb::Query {
                    families: &[fontdb::Family::Name(fam)],
                    weight,
                    stretch: fontdb::Stretch::Normal,
                    style,
                };
                if let Some(id) = db.query(&query) {
                    if let Some(font) = load_face(id) {
                        seen.insert(id);
                        return Some(font);
                    }
                }
            }
            None
        };

        let find_first_matching =
            |seen: &mut HashSet<fontdb::ID>,
             predicate: &dyn Fn(&fontdb::FaceInfo) -> bool|
             -> Option<FontArc> {
                for face in db.faces() {
                    if predicate(face) {
                        if let Some(font) = load_face(face.id) {
                            seen.insert(face.id);
                            return Some(font);
                        }
                    }
                }
                None
            };

        // Load KaTeX embedded fonts first so we always have reliable Latin fallbacks!
        let mut katex_fonts = HashMap::new();
        let all_katex: &[(FontId, &str)] = &[
            (FontId::AmsRegular, "KaTeX_AMS-Regular.ttf"),
            (FontId::CaligraphicRegular, "KaTeX_Caligraphic-Regular.ttf"),
            (FontId::FrakturRegular, "KaTeX_Fraktur-Regular.ttf"),
            (FontId::FrakturBold, "KaTeX_Fraktur-Bold.ttf"),
            (FontId::MainBold, "KaTeX_Main-Bold.ttf"),
            (FontId::MainBoldItalic, "KaTeX_Main-BoldItalic.ttf"),
            (FontId::MainItalic, "KaTeX_Main-Italic.ttf"),
            (FontId::MainRegular, "KaTeX_Main-Regular.ttf"),
            (FontId::MathBoldItalic, "KaTeX_Math-BoldItalic.ttf"),
            (FontId::MathItalic, "KaTeX_Math-Italic.ttf"),
            (FontId::SansSerifBold, "KaTeX_SansSerif-Bold.ttf"),
            (FontId::SansSerifItalic, "KaTeX_SansSerif-Italic.ttf"),
            (FontId::SansSerifRegular, "KaTeX_SansSerif-Regular.ttf"),
            (FontId::ScriptRegular, "KaTeX_Script-Regular.ttf"),
            (FontId::Size1Regular, "KaTeX_Size1-Regular.ttf"),
            (FontId::Size2Regular, "KaTeX_Size2-Regular.ttf"),
            (FontId::Size3Regular, "KaTeX_Size3-Regular.ttf"),
            (FontId::Size4Regular, "KaTeX_Size4-Regular.ttf"),
            (FontId::TypewriterRegular, "KaTeX_Typewriter-Regular.ttf"),
        ];
        for &(fid, filename) in all_katex {
            if let Some(bytes) = ttf_bytes(filename) {
                if let Ok(font) = FontArc::try_from_vec(bytes.into_owned()) {
                    let ratio = font_scale_ratio(&font);
                    katex_fonts.insert(fid, (font, ratio));
                }
            }
        }

        let katex_main = katex_fonts
            .get(&FontId::MainRegular)
            .map(|(f, _)| f.clone())
            .expect("embedded KaTeX_Main-Regular.ttf must load");
        let katex_bold = katex_fonts
            .get(&FontId::MainBold)
            .map(|(f, _)| f.clone())
            .unwrap_or_else(|| katex_main.clone());
        let katex_italic = katex_fonts
            .get(&FontId::MainItalic)
            .map(|(f, _)| f.clone())
            .unwrap_or_else(|| katex_main.clone());
        let katex_mono = katex_fonts
            .get(&FontId::TypewriterRegular)
            .map(|(f, _)| f.clone())
            .unwrap_or_else(|| katex_main.clone());

        // Cohesive CJK + Latin stacks matching FontStyle (never mix Sans CJK with Serif Latin!).
        let mut cjk_families: Vec<&str> = Vec::with_capacity(14);
        if let Some(pref) = cjk_pref.map(str::trim).filter(|s| !s.is_empty()) {
            cjk_families.push(pref);
        }
        match font_style {
            FontStyle::Sans => {
                cjk_families.extend_from_slice(&[
                    "PingFang SC",
                    "Noto Sans CJK SC",
                    "Source Han Sans SC",
                    "Hiragino Sans GB",
                    "Microsoft YaHei",
                    "WenQuanYi Micro Hei",
                    "Noto Serif CJK SC",
                    "Noto Sans CJK JP",
                ]);
            }
            FontStyle::Serif => {
                cjk_families.extend_from_slice(&[
                    "Noto Serif CJK SC",
                    "Source Han Serif SC",
                    "AR PL New Sung",
                    "SimSun",
                    "PingFang SC",
                    "Noto Sans CJK SC",
                    "Noto Serif CJK JP",
                ]);
            }
        }

        let (primary_weight, fallback_weight, bold_primary, bold_fallback) = match body_weight {
            BodyWeight::Regular => (
                fontdb::Weight::NORMAL,
                fontdb::Weight::NORMAL,
                fontdb::Weight::SEMIBOLD,
                fontdb::Weight::BOLD,
            ),
            BodyWeight::Medium => (
                fontdb::Weight::MEDIUM,
                fontdb::Weight::NORMAL,
                fontdb::Weight::BOLD,
                fontdb::Weight::SEMIBOLD,
            ),
        };

        let mut cjk = find_font(
            &mut seen_ids,
            &cjk_families,
            primary_weight,
            fontdb::Style::Normal,
        )
        .or_else(|| {
            find_font(
                &mut seen_ids,
                &cjk_families,
                fallback_weight,
                fontdb::Style::Normal,
            )
        });
        if cjk.is_none() {
            // Broader search by family name substring or CJK glyph coverage.
            cjk = find_first_matching(&mut seen_ids, &|face| {
                face.families.iter().any(|(name, _)| {
                    let lower = name.to_lowercase();
                    lower.contains("cjk")
                        || lower.contains("han")
                        || lower.contains("hei")
                        || lower.contains("song")
                        || lower.contains("kai")
                        || lower.contains("ming")
                        || lower.contains("wenquanyi")
                        || lower.contains("yahei")
                })
            });
        }
        if cjk.is_none() {
            // Last resort: inspect loaded faces for the glyph '中' (U+4E2D).
            for face in db.faces() {
                if let Some(font) = load_face(face.id) {
                    if font.glyph_id('中').0 != 0 {
                        seen_ids.insert(face.id);
                        cjk = Some(font);
                        break;
                    }
                }
            }
        }

        // Prefer Semibold (600) for Regular body, Bold (700) for Medium body.
        let cjk_bold = find_font(
            &mut seen_ids,
            &cjk_families,
            bold_primary,
            fontdb::Style::Normal,
        )
        .or_else(|| {
            find_font(
                &mut seen_ids,
                &cjk_families,
                bold_fallback,
                fontdb::Style::Normal,
            )
        })
        .or_else(|| cjk.clone());

        // Latin body font stack matched cohesively to `font_style`.
        let mut body_families: Vec<&str> = Vec::with_capacity(10);
        if let Some(pref) = latin_pref.map(str::trim).filter(|s| !s.is_empty()) {
            body_families.push(pref);
        }
        match font_style {
            FontStyle::Sans => {
                body_families.extend_from_slice(&[
                    "Inter",
                    "Noto Sans",
                    "Liberation Sans",
                    "DejaVu Sans",
                ]);
            }
            FontStyle::Serif => {
                body_families.extend_from_slice(&[
                    "Noto Serif",
                    "Source Serif 4",
                    "Source Serif Pro",
                    "Liberation Serif",
                    "DejaVu Serif",
                    "Georgia",
                ]);
            }
        }
        let body_regular = find_font(
            &mut seen_ids,
            &body_families,
            primary_weight,
            fontdb::Style::Normal,
        )
        .or_else(|| {
            find_font(
                &mut seen_ids,
                &body_families,
                fallback_weight,
                fontdb::Style::Normal,
            )
        })
        .unwrap_or(katex_main);
        let body_bold = find_font(
            &mut seen_ids,
            &body_families,
            bold_primary,
            fontdb::Style::Normal,
        )
        .or_else(|| {
            find_font(
                &mut seen_ids,
                &body_families,
                bold_fallback,
                fontdb::Style::Normal,
            )
        })
        .unwrap_or(katex_bold);
        let body_italic = find_font(
            &mut seen_ids,
            &body_families,
            fontdb::Weight::NORMAL,
            fontdb::Style::Italic,
        )
        .unwrap_or(katex_italic);

        // Monospace font discovery.
        let mut mono_families: Vec<&str> = Vec::with_capacity(9);
        if let Some(pref) = mono_pref.map(str::trim).filter(|s| !s.is_empty()) {
            mono_families.push(pref);
        }
        mono_families.extend_from_slice(&[
            "Maple Mono CN",
            "Maple Mono NF CN",
            "Red Hat Mono",
            "JetBrainsMono Nerd Font",
            "JetBrains Mono",
            "Fira Code",
            "Source Code Pro",
            "Cascadia Mono",
            "Noto Sans Mono",
            "Liberation Mono",
            "DejaVu Sans Mono",
            "Ubuntu Mono",
        ]);
        let mono = find_font(
            &mut seen_ids,
            &mono_families,
            fontdb::Weight::NORMAL,
            fontdb::Style::Normal,
        )
        .unwrap_or(katex_mono);

        // Multi-level fallback chain covering Symbols, Math, Emoji, and secondary CJK faces,
        // deduplicated by `fontdb::ID` and capped at 8 distinct faces.
        const MAX_FALLBACK_FONTS: usize = 8;
        let fallback_families = [
            "Noto Sans Symbols 2",
            "Noto Sans Symbols",
            "DejaVu Sans",
            "DejaVu Serif",
            "Symbola",
            "Noto Emoji",
            "Noto Color Emoji",
            "Noto Sans Math",
            "STIX Two Math",
            "Liberation Sans",
            "FreeSans",
            "Noto Sans CJK SC",
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
            "WenQuanYi Micro Hei",
            "Droid Sans Fallback",
            "Unifont",
        ];
        let mut fallback_fonts: Vec<(FontArc, f32)> = Vec::with_capacity(MAX_FALLBACK_FONTS);
        for fam in fallback_families {
            if fallback_fonts.len() >= MAX_FALLBACK_FONTS {
                break;
            }
            let query = fontdb::Query {
                families: &[fontdb::Family::Name(fam)],
                weight: fontdb::Weight::NORMAL,
                stretch: fontdb::Stretch::Normal,
                style: fontdb::Style::Normal,
            };
            if let Some(id) = db.query(&query) {
                if seen_ids.contains(&id) {
                    continue;
                }
                if let Some(face_info) = db.face(id) {
                    if face_info.index == 0 {
                        if let Some(font) = load_face(id) {
                            seen_ids.insert(id);
                            let ratio = font_scale_ratio(&font);
                            fallback_fonts.push((font, ratio));
                        }
                    }
                }
            }
        }

        let body_regular_ratio = font_scale_ratio(&body_regular);
        let body_bold_ratio = font_scale_ratio(&body_bold);
        let body_italic_ratio = font_scale_ratio(&body_italic);
        let mono_ratio = font_scale_ratio(&mono);
        let cjk_ratio = cjk.as_ref().map_or(1.0, font_scale_ratio);
        let cjk_bold_ratio = cjk_bold.as_ref().map_or(1.0, font_scale_ratio);

        Self {
            body_regular,
            body_bold,
            body_italic,
            mono,
            cjk,
            cjk_bold,
            fallback_fonts,
            katex_fonts,
            body_regular_ratio,
            body_bold_ratio,
            body_italic_ratio,
            mono_ratio,
            cjk_ratio,
            cjk_bold_ratio,
            empty_fallback: Arc::new(HashMap::new()),
        }
    }

    /// Pick the best font, its precomputed scale ratio, and mapped glyph ID.
    #[inline]
    pub fn resolve_text_glyph_with_ratio(
        &self,
        ch: char,
        face: TextFace,
    ) -> (&FontArc, f32, ab_glyph::GlyphId) {
        let (preferred, preferred_ratio) = match face {
            TextFace::Regular => (&self.body_regular, self.body_regular_ratio),
            TextFace::Bold => (&self.body_bold, self.body_bold_ratio),
            TextFace::Italic => (&self.body_italic, self.body_italic_ratio),
            TextFace::Mono => (&self.mono, self.mono_ratio),
        };

        // For TextFace::Mono, let CJK-capable monospace fonts (e.g. Maple Mono CN) render
        // their own 2:1 aligned Chinese glyphs before falling back to proportional CJK.
        if is_cjk_char(ch) && face != TextFace::Mono {
            if face == TextFace::Bold {
                if let Some(ref cf) = self.cjk_bold {
                    let gid = cf.glyph_id(ch);
                    if gid.0 != 0 {
                        return (cf, self.cjk_bold_ratio, gid);
                    }
                }
            }
            if let Some(ref cf) = self.cjk {
                let gid = cf.glyph_id(ch);
                if gid.0 != 0 {
                    return (cf, self.cjk_ratio, gid);
                }
            }
        }

        let gid = preferred.glyph_id(ch);
        if gid.0 != 0 {
            return (preferred, preferred_ratio, gid);
        }

        if let Some(ref cf) = self.cjk {
            let gid = cf.glyph_id(ch);
            if gid.0 != 0 {
                return (cf, self.cjk_ratio, gid);
            }
        }

        let gid = self.body_regular.glyph_id(ch);
        if gid.0 != 0 {
            return (&self.body_regular, self.body_regular_ratio, gid);
        }

        for (fb_font, fb_ratio) in &self.fallback_fonts {
            let gid = fb_font.glyph_id(ch);
            if gid.0 != 0 {
                return (fb_font, *fb_ratio, gid);
            }
        }

        if let Some((km, ratio)) = self.katex_fonts.get(&FontId::MainRegular) {
            let gid = km.glyph_id(ch);
            if gid.0 != 0 {
                return (km, *ratio, gid);
            }
        }

        (preferred, preferred_ratio, preferred.glyph_id(ch))
    }

    /// Pick the best font and mapped glyph ID for a text character in a given style.
    #[allow(dead_code)]
    #[inline]
    pub fn resolve_text_glyph(&self, ch: char, face: TextFace) -> (&FontArc, ab_glyph::GlyphId) {
        let (font, _, gid) = self.resolve_text_glyph_with_ratio(ch, face);
        (font, gid)
    }

    /// Measure the horizontal advance of a single character in pixels.
    #[inline]
    pub fn char_advance(&self, ch: char, face: TextFace, em_px: f32) -> f32 {
        let (font, ratio, gid) = self.resolve_text_glyph_with_ratio(ch, face);
        let scaled = font.as_scaled(PxScale::from(em_px * ratio));
        scaled.h_advance(gid)
    }

    /// Logical pen positions in document pixels, before device pixel snapping.
    /// Keep the GPU atlas fast path separate (it already stores each advance).
    pub fn positions<'a>(&'a self, text: &'a str, face: TextFace, em: f32)
        -> impl Iterator<Item = (usize, char, f32, f32)> + 'a
    {
        let (_, em) = quantize_em(em);
        let mut pen = 0.0;
        let mut prev = None;
        text.char_indices().map(move |(idx, ch)| {
            if let Some(p) = prev {
                pen += self.kern(p, ch, face, em);
            }
            let left = pen;
            pen += self.char_advance(ch, face, em);
            prev = Some(ch);
            (idx, ch, left, pen)
        })
    }

    pub fn run_width(&self, text: &str, face: TextFace, em: f32) -> f32 {
        self.positions(text, face, em).last().map_or(0.0, |p| p.3)
    }

    /// Return the horizontal kerning adjustment in pixels between `prev` and `curr`.
    ///
    /// Fast-returns `0.0` for CJK characters, monospace faces, or pairs that resolve
    /// to different font faces.
    #[inline]
    pub fn kern(&self, prev: char, curr: char, face: TextFace, em_px: f32) -> f32 {
        if face == TextFace::Mono || is_cjk_char(prev) || is_cjk_char(curr) {
            return 0.0;
        }
        let (font_a, ratio_a, gid_a) = self.resolve_text_glyph_with_ratio(prev, face);
        let (font_b, _, gid_b) = self.resolve_text_glyph_with_ratio(curr, face);
        if !std::ptr::eq(font_a, font_b) {
            return 0.0;
        }
        let scaled = font_a.as_scaled(PxScale::from(em_px * ratio_a));
        let k = scaled.kern(gid_a, gid_b);
        if k.is_finite() { k } else { 0.0 }
    }

    /// Measure ascent and descent (positive magnitudes) of the body font in pixels.
    #[inline]
    pub fn line_ascent_descent(&self, face: TextFace, em_px: f32) -> (f32, f32) {
        let (font, ratio) = match face {
            TextFace::Bold => (&self.body_bold, self.body_bold_ratio),
            TextFace::Italic => (&self.body_italic, self.body_italic_ratio),
            TextFace::Mono => (&self.mono, self.mono_ratio),
            TextFace::Regular => (&self.body_regular, self.body_regular_ratio),
        };
        let scaled = font.as_scaled(PxScale::from(em_px * ratio));
        let ascent = scaled.ascent().max(0.0);
        let descent = (-scaled.descent()).max(0.0);
        (ascent, descent)
    }

    /// Resolve a RaTeX math `DisplayItem::GlyphPath` parsed `FontId` + char code with precomputed ratio.
    pub fn resolve_math_glyph_by_id(
        &self,
        font_id: Option<FontId>,
        char_code: u32,
    ) -> (&FontArc, f32, ab_glyph::GlyphId) {
        let ch_raw = char::from_u32(char_code).unwrap_or('\u{FFFD}');
        if let Some(font_id) = font_id {
            match font_id {
                FontId::CjkRegular | FontId::CjkFallback | FontId::EmojiFallback => {
                    if let Some(ref cf) = self.cjk {
                        let gid = cf.glyph_id(ch_raw);
                        if gid.0 != 0 {
                            return (cf, self.cjk_ratio, gid);
                        }
                    }
                    return self.resolve_text_glyph_with_ratio(ch_raw, TextFace::Regular);
                }
                _ => {
                    if let Some((kfont, ratio)) = self.katex_fonts.get(&font_id) {
                        let mapped = katex_ttf_glyph_char(font_id, char_code);
                        let gid = kfont.glyph_id(mapped);
                        if gid.0 != 0 {
                            return (kfont, *ratio, gid);
                        }
                        if mapped != ch_raw {
                            let gid = kfont.glyph_id(ch_raw);
                            if gid.0 != 0 {
                                return (kfont, *ratio, gid);
                            }
                        }
                    }
                }
            }
        }

        if let Some(ref cf) = self.cjk {
            let gid = cf.glyph_id(ch_raw);
            if gid.0 != 0 {
                return (cf, self.cjk_ratio, gid);
            }
        }
        if let Some((main, ratio)) = self.katex_fonts.get(&FontId::MainRegular) {
            let gid = main.glyph_id(ch_raw);
            if gid.0 != 0 {
                return (main, *ratio, gid);
            }
        }
        (
            &self.body_regular,
            self.body_regular_ratio,
            self.body_regular.glyph_id(ch_raw),
        )
    }

    /// Resolve a RaTeX math `DisplayItem::GlyphPath` font name + char code with precomputed ratio.
    #[allow(dead_code)]
    pub fn resolve_math_glyph_with_ratio(
        &self,
        font_name: &str,
        char_code: u32,
    ) -> (&FontArc, f32, ab_glyph::GlyphId) {
        self.resolve_math_glyph_by_id(FontId::parse(font_name), char_code)
    }

    /// Measure fallback metrics in `em` for characters missing from KaTeX fonts (e.g. `\text{中文}`).
    pub fn fallback_metrics_for_text(
        &self,
        latex: &str,
    ) -> Arc<HashMap<char, ratex_layout::FallbackGlyphMetrics>> {
        if latex.is_ascii() {
            return Arc::clone(&self.empty_fallback);
        }
        let mut map: Option<HashMap<char, ratex_layout::FallbackGlyphMetrics>> = None;
        for ch in latex.chars() {
            if is_cjk_char(ch) {
                let m = map.get_or_insert_with(HashMap::new);
                if let Some(ref cf) = self.cjk {
                    let upm = cf.units_per_em().unwrap_or(1000.0) as f64;
                    let gid = cf.glyph_id(ch);
                    let w = cf.h_advance_unscaled(gid) as f64 / upm;
                    let h = cf.ascent_unscaled() as f64 / upm;
                    let d = (-cf.descent_unscaled()) as f64 / upm;
                    m.entry(ch).or_insert(ratex_layout::FallbackGlyphMetrics {
                        width: w.max(0.5),
                        height: h.clamp(0.65, 1.05),
                        depth: d.clamp(0.0, 0.35),
                    });
                } else {
                    m.entry(ch).or_insert(ratex_layout::FallbackGlyphMetrics {
                        width: 1.0,
                        height: 0.88,
                        depth: 0.12,
                    });
                }
            }
        }
        match map {
            Some(m) => Arc::new(m),
            None => Arc::clone(&self.empty_fallback),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_with_prefs_and_kern_are_safe_and_finite() {
        let fonts = FontSet::load_with_prefs(
            Some("NonExistentCjkFontXYZ"),
            Some("NonExistentLatinFontXYZ"),
            Some("NonExistentMonoFontXYZ"),
        );

        for (a, b) in [('A', 'V'), ('T', 'o'), ('W', 'a'), ('f', 'i')] {
            let k = fonts.kern(a, b, TextFace::Regular, 17.0);
            assert!(k.is_finite(), "kern({a:?}, {b:?}) was not finite: {k}");
        }

        // CJK, mixed CJK/Latin, and Mono must fast-return 0.0.
        assert_eq!(fonts.kern('中', '文', TextFace::Regular, 17.0), 0.0);
        assert_eq!(fonts.kern('中', 'A', TextFace::Regular, 17.0), 0.0);
        assert_eq!(fonts.kern('A', 'V', TextFace::Mono, 14.5), 0.0);
    }
}

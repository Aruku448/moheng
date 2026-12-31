//! Font management for body text (CJK + Latin + Mono) and embedded KaTeX math fonts.

use std::collections::HashMap;
use std::sync::Arc;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use ratex_font::{FontId, katex_ttf_glyph_char};
use ratex_katex_fonts::ttf_bytes;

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
    katex_fonts: HashMap<FontId, FontArc>,
}

/// Convert a desired em-size in pixels into an `ab_glyph::PxScale` so that
/// `1.0 em` in font design units renders at exactly `em_px` pixels.
#[inline]
pub fn em_to_px_scale(font: &FontArc, em_px: f32) -> PxScale {
    let upm = font.units_per_em().unwrap_or(1000.0);
    let h = font.height_unscaled();
    PxScale::from(em_px * (h / upm))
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
        let mut db = fontdb::Database::new();
        db.load_system_fonts();

        let load_face = |id: fontdb::ID| -> Option<FontArc> {
            db.with_face_data(id, |data, _index| {
                // ab_glyph's FontArc::try_from_vec only supports single-font TTF/OTF;
                // for TTC collections, try from_vec anyway and ignore failures gracefully.
                FontArc::try_from_vec(data.to_vec()).ok()
            })
            .flatten()
        };

        let find_font =
            |families: &[&str], weight: fontdb::Weight, style: fontdb::Style| -> Option<FontArc> {
                for fam in families {
                    let query = fontdb::Query {
                        families: &[fontdb::Family::Name(fam)],
                        weight,
                        stretch: fontdb::Stretch::Normal,
                        style,
                    };
                    if let Some(id) = db.query(&query) {
                        if let Some(face_info) = db.face(id) {
                            // Prefer non-TTC faces for ab_glyph compatibility when possible.
                            if face_info.index == 0 {
                                if let Some(font) = load_face(id) {
                                    return Some(font);
                                }
                            }
                        }
                    }
                }
                None
            };

        let find_first_matching =
            |predicate: &dyn Fn(&fontdb::FaceInfo) -> bool| -> Option<FontArc> {
                for face in db.faces() {
                    if face.index == 0 && predicate(face) {
                        if let Some(font) = load_face(face.id) {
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
                    katex_fonts.insert(fid, font);
                }
            }
        }

        let katex_main = katex_fonts
            .get(&FontId::MainRegular)
            .cloned()
            .expect("embedded KaTeX_Main-Regular.ttf must load");
        let katex_bold = katex_fonts
            .get(&FontId::MainBold)
            .cloned()
            .unwrap_or_else(|| katex_main.clone());
        let katex_italic = katex_fonts
            .get(&FontId::MainItalic)
            .cloned()
            .unwrap_or_else(|| katex_main.clone());
        let katex_mono = katex_fonts
            .get(&FontId::TypewriterRegular)
            .cloned()
            .unwrap_or_else(|| katex_main.clone());

        // CJK font discovery (prefer Noto Serif/Sans CJK, Source Han, WenQuanYi, Droid).
        let cjk_families = [
            "Noto Serif CJK SC",
            "Source Han Serif SC",
            "Noto Sans CJK SC",
            "Source Han Sans SC",
            "WenQuanYi Micro Hei",
            "WenQuanYi Zen Hei",
            "Droid Sans Fallback",
            "Microsoft YaHei",
            "PingFang SC",
            "Hiragino Sans GB",
            "Noto Serif CJK JP",
            "Noto Sans CJK JP",
            "Noto Sans CJK TC",
        ];

        let mut cjk = find_font(&cjk_families, fontdb::Weight::NORMAL, fontdb::Style::Normal);
        if cjk.is_none() {
            // Broader search by family name substring or CJK glyph coverage.
            cjk = find_first_matching(&|face| {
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
                        cjk = Some(font);
                        break;
                    }
                }
            }
        }

        let cjk_bold = find_font(&cjk_families, fontdb::Weight::BOLD, fontdb::Style::Normal)
            .or_else(|| cjk.clone());

        // Body serif / sans font discovery.
        let body_families = [
            "Noto Serif",
            "Source Serif 4",
            "Source Serif Pro",
            "Liberation Serif",
            "DejaVu Serif",
            "Georgia",
            "Noto Sans",
            "Liberation Sans",
            "DejaVu Sans",
        ];
        let body_regular = find_font(
            &body_families,
            fontdb::Weight::NORMAL,
            fontdb::Style::Normal,
        )
        .unwrap_or(katex_main);
        let body_bold = find_font(&body_families, fontdb::Weight::BOLD, fontdb::Style::Normal)
            .unwrap_or(katex_bold);
        let body_italic = find_font(
            &body_families,
            fontdb::Weight::NORMAL,
            fontdb::Style::Italic,
        )
        .unwrap_or(katex_italic);

        // Monospace font discovery.
        let mono_families = [
            "JetBrains Mono",
            "Fira Code",
            "Source Code Pro",
            "Cascadia Mono",
            "Noto Sans Mono",
            "Liberation Mono",
            "DejaVu Sans Mono",
            "Ubuntu Mono",
        ];
        let mono = find_font(
            &mono_families,
            fontdb::Weight::NORMAL,
            fontdb::Style::Normal,
        )
        .unwrap_or(katex_mono);

        Self {
            body_regular,
            body_bold,
            body_italic,
            mono,
            cjk,
            cjk_bold,
            katex_fonts,
        }
    }

    /// Pick the best font and mapped glyph ID for a text character in a given style.
    pub fn resolve_text_glyph(&self, ch: char, face: TextFace) -> (&FontArc, ab_glyph::GlyphId) {
        let preferred = match face {
            TextFace::Regular => &self.body_regular,
            TextFace::Bold => &self.body_bold,
            TextFace::Italic => &self.body_italic,
            TextFace::Mono => &self.mono,
        };

        if is_cjk_char(ch) {
            if face == TextFace::Bold {
                if let Some(ref cf) = self.cjk_bold {
                    let gid = cf.glyph_id(ch);
                    if gid.0 != 0 {
                        return (cf, gid);
                    }
                }
            }
            if let Some(ref cf) = self.cjk {
                let gid = cf.glyph_id(ch);
                if gid.0 != 0 {
                    return (cf, gid);
                }
            }
        }

        let gid = preferred.glyph_id(ch);
        if gid.0 != 0 {
            return (preferred, gid);
        }

        if let Some(ref cf) = self.cjk {
            let gid = cf.glyph_id(ch);
            if gid.0 != 0 {
                return (cf, gid);
            }
        }

        let gid = self.body_regular.glyph_id(ch);
        if gid.0 != 0 {
            return (&self.body_regular, gid);
        }

        if let Some(km) = self.katex_fonts.get(&FontId::MainRegular) {
            let gid = km.glyph_id(ch);
            if gid.0 != 0 {
                return (km, gid);
            }
        }

        (preferred, preferred.glyph_id(ch))
    }

    /// Measure the horizontal advance of a single character in pixels.
    pub fn char_advance(&self, ch: char, face: TextFace, em_px: f32) -> f32 {
        let (font, gid) = self.resolve_text_glyph(ch, face);
        let scaled = font.as_scaled(em_to_px_scale(font, em_px));
        scaled.h_advance(gid)
    }

    /// Measure ascent and descent (positive magnitudes) of the body font in pixels.
    pub fn line_ascent_descent(&self, face: TextFace, em_px: f32) -> (f32, f32) {
        let font = match face {
            TextFace::Bold => &self.body_bold,
            TextFace::Italic => &self.body_italic,
            TextFace::Mono => &self.mono,
            TextFace::Regular => &self.body_regular,
        };
        let scaled = font.as_scaled(em_to_px_scale(font, em_px));
        let ascent = scaled.ascent().max(0.0);
        let descent = (-scaled.descent()).max(0.0);
        (ascent, descent)
    }

    /// Resolve a RaTeX math `DisplayItem::GlyphPath` font name + char code.
    pub fn resolve_math_glyph(
        &self,
        font_name: &str,
        char_code: u32,
    ) -> (&FontArc, ab_glyph::GlyphId) {
        let ch_raw = char::from_u32(char_code).unwrap_or('\u{FFFD}');
        if let Some(font_id) = FontId::parse(font_name) {
            match font_id {
                FontId::CjkRegular | FontId::CjkFallback | FontId::EmojiFallback => {
                    if let Some(ref cf) = self.cjk {
                        let gid = cf.glyph_id(ch_raw);
                        if gid.0 != 0 {
                            return (cf, gid);
                        }
                    }
                    return self.resolve_text_glyph(ch_raw, TextFace::Regular);
                }
                _ => {
                    if let Some(kfont) = self.katex_fonts.get(&font_id) {
                        let mapped = katex_ttf_glyph_char(font_id, char_code);
                        let gid = kfont.glyph_id(mapped);
                        if gid.0 != 0 {
                            return (kfont, gid);
                        }
                        // Try unmapped char code if different.
                        if mapped != ch_raw {
                            let gid = kfont.glyph_id(ch_raw);
                            if gid.0 != 0 {
                                return (kfont, gid);
                            }
                        }
                    }
                }
            }
        }

        // Fall back to CJK font or KaTeX MainRegular.
        if let Some(ref cf) = self.cjk {
            let gid = cf.glyph_id(ch_raw);
            if gid.0 != 0 {
                return (cf, gid);
            }
        }
        let main = self
            .katex_fonts
            .get(&FontId::MainRegular)
            .unwrap_or(&self.body_regular);
        let gid = main.glyph_id(ch_raw);
        if gid.0 != 0 {
            return (main, gid);
        }
        (&self.body_regular, self.body_regular.glyph_id(ch_raw))
    }

    /// Measure fallback metrics in `em` for characters missing from KaTeX fonts (e.g. `\text{中文}`).
    pub fn fallback_metrics_for_text(
        &self,
        latex: &str,
    ) -> Arc<HashMap<char, ratex_layout::FallbackGlyphMetrics>> {
        let mut map = HashMap::new();
        for ch in latex.chars() {
            if is_cjk_char(ch) {
                if let Some(ref cf) = self.cjk {
                    let upm = cf.units_per_em().unwrap_or(1000.0) as f64;
                    let gid = cf.glyph_id(ch);
                    let w = cf.h_advance_unscaled(gid) as f64 / upm;
                    let h = cf.ascent_unscaled() as f64 / upm;
                    let d = (-cf.descent_unscaled()) as f64 / upm;
                    map.entry(ch).or_insert(ratex_layout::FallbackGlyphMetrics {
                        width: w.max(0.5),
                        height: h.clamp(0.65, 1.05),
                        depth: d.clamp(0.0, 0.35),
                    });
                } else {
                    map.entry(ch).or_insert(ratex_layout::FallbackGlyphMetrics {
                        width: 1.0,
                        height: 0.88,
                        depth: 0.12,
                    });
                }
            }
        }
        Arc::new(map)
    }
}

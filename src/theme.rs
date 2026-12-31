//! Warm white paper theme and typography metrics for Moheng (墨衡).

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn from_ratex(c: ratex_types::color::Color) -> Self {
        Self {
            r: (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            g: (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            b: (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            a: (c.a.clamp(0.0, 1.0) * 255.0).round() as u8,
        }
    }

    pub fn to_skia(self) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(self.r, self.g, self.b, self.a)
    }

    pub fn to_wgpu_clear(self) -> wgpu::Color {
        let srgb_to_linear = |v: u8| -> f64 {
            let s = v as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        wgpu::Color {
            r: srgb_to_linear(self.r),
            g: srgb_to_linear(self.g),
            b: srgb_to_linear(self.b),
            a: self.a as f64 / 255.0,
        }
    }
}

/// Warm rice-paper aesthetic palette.
pub struct Theme;

impl Theme {
    /// Outer window margin / desk tint (slightly warmer than paper).
    pub const DESK_BG: Rgba = Rgba::rgb(241, 236, 227);
    /// Main warm-white paper surface.
    pub const PAPER_BG: Rgba = Rgba::rgb(250, 247, 241);
    /// Subtle paper edge border.
    pub const PAPER_BORDER: Rgba = Rgba::rgb(228, 221, 209);

    /// Primary ink color (deep warm charcoal, easier on eyes than pure #000).
    pub const INK: Rgba = Rgba::rgb(38, 35, 32);
    /// Heading ink (slightly darker & richer).
    pub const HEADING_INK: Rgba = Rgba::rgb(26, 23, 20);
    /// Muted ink for blockquotes, list markers, secondary metadata.
    pub const MUTED_INK: Rgba = Rgba::rgb(104, 96, 86);
    /// Subtle warm accent (vermilion-muted ink seal tone).
    pub const ACCENT: Rgba = Rgba::rgb(154, 72, 54);
    /// Link ink color.
    pub const LINK_INK: Rgba = Rgba::rgb(49, 98, 128);

    /// Fenced code block surface.
    pub const CODE_BG: Rgba = Rgba::rgb(242, 238, 230);
    /// Code block border.
    pub const CODE_BORDER: Rgba = Rgba::rgb(220, 213, 200);
    /// Inline code pill background.
    pub const INLINE_CODE_BG: Rgba = Rgba::rgb(236, 231, 221);
    /// Inline code ink.
    pub const INLINE_CODE_INK: Rgba = Rgba::rgb(122, 52, 42);
    /// Code block language label ink.
    pub const CODE_LANG_INK: Rgba = Rgba::rgb(138, 128, 114);

    /// Display math block soft background tint.
    pub const MATH_BG: Rgba = Rgba::rgb(246, 243, 236);
    /// Display math block border.
    pub const MATH_BORDER: Rgba = Rgba::rgb(228, 221, 209);
    /// Math error fallback ink.
    pub const MATH_ERROR_INK: Rgba = Rgba::rgb(176, 52, 44);

    /// Blockquote left bar color.
    pub const QUOTE_BAR: Rgba = Rgba::rgb(186, 171, 150);
    /// Horizontal rule & heading divider color.
    pub const RULE: Rgba = Rgba::rgb(218, 210, 196);
    /// Table header background.
    pub const TABLE_HEADER_BG: Rgba = Rgba::rgb(238, 233, 224);
    /// Table zebra row background.
    pub const TABLE_ALT_BG: Rgba = Rgba::rgb(246, 243, 236);

    /// Scrollbar thumb color.
    pub const SCROLLBAR_THUMB: Rgba = Rgba::rgba(130, 118, 102, 120);
    /// Scrollbar track color.
    pub const SCROLLBAR_TRACK: Rgba = Rgba::rgba(180, 170, 156, 40);

    // Logical pixel typography metrics (calibrated for 13pt~16.5px crisp reading rhythm).
    pub const BASE_FONT_SIZE: f32 = 16.5;
    pub const CODE_FONT_SIZE: f32 = 14.0;
    pub const LINE_HEIGHT_RATIO: f32 = 1.74;
    pub const HEADING_LINE_HEIGHT_RATIO: f32 = 1.34;
    pub const CODE_LINE_HEIGHT_RATIO: f32 = 1.56;

    pub const MAX_PAGE_WIDTH: f32 = 820.0;
    pub const PAGE_PADDING_X: f32 = 64.0;
    pub const PAGE_PADDING_TOP: f32 = 54.0;
    pub const PAGE_PADDING_BOTTOM: f32 = 104.0;
    pub const DESK_MARGIN_X: f32 = 28.0;
    pub const DESK_MARGIN_Y: f32 = 22.0;

    pub fn heading_size(level: u8) -> f32 {
        match level {
            1 => 28.0,
            2 => 22.0,
            3 => 18.5,
            4 => 16.5,
            5 => 15.0,
            _ => 14.0,
        }
    }
}

/// Complete, calibrated theme palette (Linear-BT.2020 friendly, WCAG AAA body contrast).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemePalette {
    pub desk_bg: Rgba,
    pub paper_bg: Rgba,
    pub paper_border: Rgba,
    pub ink: Rgba,
    pub heading_ink: Rgba,
    pub muted_ink: Rgba,
    pub accent: Rgba,
    pub link_ink: Rgba,
    pub code_bg: Rgba,
    pub code_border: Rgba,
    pub inline_code_bg: Rgba,
    pub inline_code_ink: Rgba,
    pub code_lang_ink: Rgba,
    pub math_bg: Rgba,
    pub math_border: Rgba,
    pub math_error_ink: Rgba,
    pub quote_bar: Rgba,
    pub rule: Rgba,
    pub table_header_bg: Rgba,
    pub table_alt_bg: Rgba,
    pub scrollbar_thumb: Rgba,
    pub scrollbar_track: Rgba,
    pub selection_bg: Rgba,
    pub search_match_bg: Rgba,
    pub search_active_bg: Rgba,
    pub syn_keyword: Rgba,
    pub syn_string: Rgba,
    pub syn_comment: Rgba,
    pub syn_number: Rgba,
    pub syn_type: Rgba,
    pub syn_macro: Rgba,
}

impl Default for ThemePalette {
    fn default() -> Self {
        Self::paper()
    }
}

impl ThemePalette {
    /// Warm rice-paper aesthetic palette matching `Theme::*` (WCAG AAA contrast).
    pub const fn paper() -> Self {
        Self {
            desk_bg: Theme::DESK_BG,
            paper_bg: Theme::PAPER_BG,
            paper_border: Theme::PAPER_BORDER,
            ink: Theme::INK,
            heading_ink: Theme::HEADING_INK,
            muted_ink: Theme::MUTED_INK,
            accent: Theme::ACCENT,
            link_ink: Theme::LINK_INK,
            code_bg: Theme::CODE_BG,
            code_border: Theme::CODE_BORDER,
            inline_code_bg: Theme::INLINE_CODE_BG,
            inline_code_ink: Theme::INLINE_CODE_INK,
            code_lang_ink: Rgba::rgb(100, 92, 82),
            math_bg: Theme::MATH_BG,
            math_border: Theme::MATH_BORDER,
            math_error_ink: Theme::MATH_ERROR_INK,
            quote_bar: Theme::QUOTE_BAR,
            rule: Theme::RULE,
            table_header_bg: Theme::TABLE_HEADER_BG,
            table_alt_bg: Theme::TABLE_ALT_BG,
            scrollbar_thumb: Theme::SCROLLBAR_THUMB,
            scrollbar_track: Theme::SCROLLBAR_TRACK,
            selection_bg: Rgba::rgba(68, 128, 196, 62),
            search_match_bg: Rgba::rgba(235, 196, 72, 105),
            search_active_bg: Rgba::rgba(224, 122, 42, 145),
            syn_keyword: Rgba::rgb(142, 48, 42),
            syn_string: Rgba::rgb(42, 98, 58),
            syn_comment: Rgba::rgb(96, 90, 80),
            syn_number: Rgba::rgb(138, 76, 22),
            syn_type: Rgba::rgb(36, 86, 122),
            syn_macro: Rgba::rgb(106, 56, 128),
        }
    }

    /// Matte-graphite night palette: pure neutral charcoal hierarchy with tight elevation steps.
    pub const fn night() -> Self {
        Self {
            desk_bg: Rgba::rgb(28, 28, 28),           // #1C1C1C
            paper_bg: Rgba::rgb(20, 20, 20),          // #141414
            paper_border: Rgba::rgb(46, 46, 46),      // #2E2E2E
            ink: Rgba::rgb(230, 230, 228),            // #E6E6E4 (~14.8:1)
            heading_ink: Rgba::rgb(245, 245, 244),    // #F5F5F4 (~17.0:1)
            muted_ink: Rgba::rgb(138, 138, 136),      // #8A8A88 (~5.3:1)
            accent: Rgba::rgb(212, 122, 102),         // #D47A66
            link_ink: Rgba::rgb(136, 180, 216),       // #88B4D8
            code_bg: Rgba::rgb(36, 36, 36),           // #242424
            code_border: Rgba::rgb(54, 54, 54),       // #363636
            inline_code_bg: Rgba::rgb(34, 34, 34),    // #222222
            inline_code_ink: Rgba::rgb(224, 224, 222), // #E0E0DE
            code_lang_ink: Rgba::rgb(154, 154, 152),  // #9A9A98 (~5.5:1 on #242424)
            math_bg: Rgba::rgb(34, 34, 34),           // #222222
            math_border: Rgba::rgb(52, 52, 52),       // #343434
            math_error_ink: Rgba::rgb(228, 126, 118), // #E47E76
            quote_bar: Rgba::rgb(82, 82, 82),         // #525252
            rule: Rgba::rgb(54, 54, 54),              // #363636
            table_header_bg: Rgba::rgb(36, 36, 36),   // #242424
            table_alt_bg: Rgba::rgb(26, 26, 26),      // #1A1A1A
            scrollbar_thumb: Rgba::rgba(148, 148, 148, 96),
            scrollbar_track: Rgba::rgba(76, 76, 76, 36),
            selection_bg: Rgba::rgba(110, 158, 214, 64),
            search_match_bg: Rgba::rgba(202, 166, 78, 72),
            search_active_bg: Rgba::rgba(216, 128, 66, 124),
            syn_keyword: Rgba::rgb(223, 138, 126),    // #DF8A7E
            syn_string: Rgba::rgb(154, 194, 148),     // #9AC294
            syn_comment: Rgba::rgb(148, 148, 146),    // #949492 (~5.0:1 on #242424)
            syn_number: Rgba::rgb(216, 174, 118),     // #D8AE76
            syn_type: Rgba::rgb(138, 184, 216),       // #8AB8D8
            syn_macro: Rgba::rgb(194, 156, 214),      // #C29CD6
        }
    }

    /// Crisp high-contrast daylight palette with strong borders and link legibility.
    pub const fn high_contrast() -> Self {
        Self {
            desk_bg: Rgba::rgb(236, 236, 240),
            paper_bg: Rgba::rgb(255, 255, 255),
            paper_border: Rgba::rgb(120, 120, 128),
            ink: Rgba::rgb(12, 12, 14),
            heading_ink: Rgba::rgb(0, 0, 0),
            muted_ink: Rgba::rgb(68, 68, 74),
            accent: Rgba::rgb(168, 24, 24),
            link_ink: Rgba::rgb(0, 66, 168),
            code_bg: Rgba::rgb(245, 246, 248),
            code_border: Rgba::rgb(140, 142, 150),
            inline_code_bg: Rgba::rgb(236, 238, 242),
            inline_code_ink: Rgba::rgb(144, 18, 18),
            code_lang_ink: Rgba::rgb(72, 74, 82),
            math_bg: Rgba::rgb(248, 249, 251),
            math_border: Rgba::rgb(140, 142, 150),
            math_error_ink: Rgba::rgb(184, 16, 16),
            quote_bar: Rgba::rgb(72, 72, 80),
            rule: Rgba::rgb(130, 132, 140),
            table_header_bg: Rgba::rgb(234, 236, 242),
            table_alt_bg: Rgba::rgb(247, 248, 250),
            scrollbar_thumb: Rgba::rgba(72, 72, 80, 170),
            scrollbar_track: Rgba::rgba(180, 182, 190, 80),
            selection_bg: Rgba::rgba(0, 96, 204, 80),
            search_match_bg: Rgba::rgba(255, 214, 0, 150),
            search_active_bg: Rgba::rgba(255, 136, 0, 200),
            syn_keyword: Rgba::rgb(156, 16, 48),
            syn_string: Rgba::rgb(16, 104, 36),
            syn_comment: Rgba::rgb(82, 84, 92),
            syn_number: Rgba::rgb(152, 64, 0),
            syn_type: Rgba::rgb(0, 72, 152),
            syn_macro: Rgba::rgb(108, 24, 144),
        }
    }

    /// Resolve a `ThemePalette` from a `ThemePreset`.
    pub const fn for_preset(preset: crate::config::ThemePreset) -> Self {
        match preset {
            crate::config::ThemePreset::Paper => Self::paper(),
            crate::config::ThemePreset::Night => Self::night(),
            crate::config::ThemePreset::HighContrast => Self::high_contrast(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ThemePreset;

    fn relative_luminance(c: Rgba) -> f64 {
        let lin = |v: u8| -> f64 {
            let s = v as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast_ratio(a: Rgba, b: Rgba) -> f64 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn all_presets_meet_wcag_aa_and_aaa_contrast() {
        for preset in [
            ThemePreset::Paper,
            ThemePreset::Night,
            ThemePreset::HighContrast,
        ] {
            let p = ThemePalette::for_preset(preset);
            // Primary text must meet WCAG AAA (>= 7.0)
            let body = contrast_ratio(p.ink, p.paper_bg);
            assert!(body >= 7.0, "{preset:?} ink/paper_bg = {body:.2}");
            let heading = contrast_ratio(p.heading_ink, p.paper_bg);
            assert!(heading >= 7.0, "{preset:?} heading/paper_bg = {heading:.2}");
            // All secondary text, links & syntax tokens must meet WCAG AA (>= 4.5)
            for (name, fg, bg) in [
                ("muted_ink", p.muted_ink, p.paper_bg),
                ("link_ink", p.link_ink, p.paper_bg),
                ("accent", p.accent, p.paper_bg),
                ("inline_code_ink", p.inline_code_ink, p.inline_code_bg),
                ("code_ink", p.ink, p.code_bg),
                ("code_lang_ink", p.code_lang_ink, p.code_bg),
                ("syn_keyword", p.syn_keyword, p.code_bg),
                ("syn_string", p.syn_string, p.code_bg),
                ("syn_comment", p.syn_comment, p.code_bg),
                ("syn_number", p.syn_number, p.code_bg),
                ("syn_type", p.syn_type, p.code_bg),
                ("syn_macro", p.syn_macro, p.code_bg),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(
                    ratio >= 4.5,
                    "{preset:?} {name} contrast {ratio:.2} < 4.5 (WCAG AA)"
                );
            }
        }
    }
}

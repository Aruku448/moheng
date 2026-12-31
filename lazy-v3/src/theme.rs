//! Warm white paper theme and typography metrics for Moheng (墨衡).

#[derive(Debug, Clone, Copy)]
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

    // Logical pixel typography metrics (multiplied by window scale_factor).
    pub const BASE_FONT_SIZE: f32 = 17.0;
    pub const CODE_FONT_SIZE: f32 = 14.5;
    pub const LINE_HEIGHT_RATIO: f32 = 1.68;
    pub const HEADING_LINE_HEIGHT_RATIO: f32 = 1.32;
    pub const CODE_LINE_HEIGHT_RATIO: f32 = 1.52;

    pub const MAX_PAGE_WIDTH: f32 = 820.0;
    pub const PAGE_PADDING_X: f32 = 56.0;
    pub const PAGE_PADDING_TOP: f32 = 48.0;
    pub const PAGE_PADDING_BOTTOM: f32 = 96.0;
    pub const DESK_MARGIN_X: f32 = 24.0;
    pub const DESK_MARGIN_Y: f32 = 18.0;

    pub fn heading_size(level: u8) -> f32 {
        match level {
            1 => 31.0,
            2 => 25.0,
            3 => 21.0,
            4 => 18.5,
            5 => 16.5,
            _ => 15.0,
        }
    }
}

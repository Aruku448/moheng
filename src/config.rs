//! User configuration (`~/.config/moheng/config.toml`) for Moheng (墨衡).
//!
//! Zero-dependency, hand-rolled flat TOML parser and serializer with atomic
//! persistence and graceful fallback to defaults.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

/// Minimum allowed document zoom factor.
pub const MIN_ZOOM: f32 = 0.6;
/// Maximum allowed document zoom factor.
pub const MAX_ZOOM: f32 = 2.4;

/// Selectable visual theme preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePreset {
    Paper,
    Night,
    HighContrast,
}

impl ThemePreset {
    /// Cycle to the next preset: `Paper -> Night -> HighContrast -> Paper`.
    pub fn next(self) -> Self {
        match self {
            Self::Paper => Self::Night,
            Self::Night => Self::HighContrast,
            Self::HighContrast => Self::Paper,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Night => "night",
            Self::HighContrast => "high_contrast",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "paper" => Some(Self::Paper),
            "night" => Some(Self::Night),
            "high_contrast" | "high-contrast" | "highcontrast" => Some(Self::HighContrast),
            _ => None,
        }
    }
}

/// Selectable maximum page content width preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidthMode {
    Narrow,
    Medium,
    Wide,
}

impl WidthMode {
    pub fn max_page_width(self) -> f32 {
        match self {
            Self::Narrow => 700.0,
            Self::Medium => 820.0,
            Self::Wide => 980.0,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Narrow => "narrow",
            Self::Medium => "medium",
            Self::Wide => "wide",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "narrow" => Some(Self::Narrow),
            "medium" => Some(Self::Medium),
            "wide" => Some(Self::Wide),
            _ => None,
        }
    }
}

/// Network policy for remote Markdown images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteImagePolicy {
    Allow,
    CacheOnly,
    Deny,
}

impl RemoteImagePolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::CacheOnly => "cache_only",
            Self::Deny => "deny",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "allow" => Some(Self::Allow),
            "cache_only" | "cache-only" | "cacheonly" => Some(Self::CacheOnly),
            "deny" => Some(Self::Deny),
            _ => None,
        }
    }
}

/// Cohesive typography pairing: Modern Sans (Inter + PingFang SC) vs Editorial Serif (Noto Serif).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontStyle {
    Sans,
    Serif,
}

impl FontStyle {
    pub fn toggle(self) -> Self {
        match self {
            Self::Sans => Self::Serif,
            Self::Serif => Self::Sans,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sans => "sans",
            Self::Serif => "serif",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sans" | "modern" => Some(Self::Sans),
            "serif" | "editorial" => Some(Self::Serif),
            _ => None,
        }
    }
}

/// Body text weight preference: Regular (400) vs Medium (500, slightly fuller ink).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyWeight {
    Regular,
    Medium,
}

impl BodyWeight {
    pub fn toggle(self) -> Self {
        match self {
            Self::Regular => Self::Medium,
            Self::Medium => Self::Regular,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Regular => "regular",
            Self::Medium => "medium",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "regular" | "normal" | "400" => Some(Self::Regular),
            "medium" | "thick" | "500" => Some(Self::Medium),
            _ => None,
        }
    }
}

/// Persistent user preferences for Moheng.
#[derive(Debug, Clone, PartialEq)]
pub struct UserConfig {
    pub theme: ThemePreset,
    pub font_style: FontStyle,
    pub body_weight: BodyWeight,
    pub zoom: f32,
    pub width_mode: WidthMode,
    pub remote_images: RemoteImagePolicy,
    pub cjk_font: Option<String>,
    pub latin_font: Option<String>,
    pub mono_font: Option<String>,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            theme: ThemePreset::Paper,
            font_style: FontStyle::Sans,
            body_weight: BodyWeight::Regular,
            zoom: 1.0,
            width_mode: WidthMode::Medium,
            remote_images: RemoteImagePolicy::Allow,
            cjk_font: None,
            latin_font: None,
            mono_font: None,
        }
    }
}

/// Return the default configuration file path:
/// `$XDG_CONFIG_HOME/moheng/config.toml` if `XDG_CONFIG_HOME` is set and non-empty,
/// otherwise `$HOME/.config/moheng/config.toml`.
pub fn config_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("moheng").join("config.toml"));
        }
    }
    let home = std::env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("moheng")
            .join("config.toml"),
    )
}

impl UserConfig {
    /// Load user configuration from `config_path()`, returning `Default` silently
    /// if the file is missing or unreadable.
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        match fs::read_to_string(path) {
            Ok(content) => Self::parse(&content),
            Err(_) => Self::default(),
        }
    }

    /// Parse configuration from TOML text (`key = value` lines, ignoring `#` comments
    /// and unknown keys).
    pub fn parse(input: &str) -> Self {
        let mut cfg = Self::default();

        for raw_line in input.lines() {
            let line = strip_comment(raw_line).trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim();
            let val_trimmed = raw_val.trim();
            if val_trimmed.is_empty() {
                continue;
            }

            match key {
                "theme" => {
                    if let Some(s) = parse_toml_string(val_trimmed) {
                        if let Some(preset) = ThemePreset::from_str(&s) {
                            cfg.theme = preset;
                        }
                    }
                }
                "font_style" => {
                    if let Some(s) = parse_toml_string(val_trimmed) {
                        if let Some(style) = FontStyle::from_str(&s) {
                            cfg.font_style = style;
                        }
                    }
                }
                "body_weight" => {
                    if let Some(s) = parse_toml_string(val_trimmed) {
                        if let Some(w) = BodyWeight::from_str(&s) {
                            cfg.body_weight = w;
                        }
                    }
                }
                "zoom" => {
                    let s = parse_toml_string(val_trimmed).unwrap_or_else(|| val_trimmed.to_string());
                    if let Ok(z) = s.trim().parse::<f32>() {
                        if z.is_finite() {
                            cfg.zoom = z.clamp(MIN_ZOOM, MAX_ZOOM);
                        }
                    }
                }
                "width_mode" => {
                    if let Some(s) = parse_toml_string(val_trimmed) {
                        if let Some(mode) = WidthMode::from_str(&s) {
                            cfg.width_mode = mode;
                        }
                    }
                }
                "remote_images" => {
                    if let Some(s) = parse_toml_string(val_trimmed) {
                        if let Some(policy) = RemoteImagePolicy::from_str(&s) {
                            cfg.remote_images = policy;
                        }
                    }
                }
                "cjk_font" => {
                    if let Some(s) = parse_toml_string(val_trimmed) {
                        cfg.cjk_font = non_empty(s);
                    }
                }
                "latin_font" => {
                    if let Some(s) = parse_toml_string(val_trimmed) {
                        cfg.latin_font = non_empty(s);
                    }
                }
                "mono_font" => {
                    if let Some(s) = parse_toml_string(val_trimmed) {
                        cfg.mono_font = non_empty(s);
                    }
                }
                _ => {}
            }
        }

        cfg.zoom = if cfg.zoom.is_finite() {
            cfg.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        };
        cfg
    }

    /// Serialize this configuration to clean, human-editable TOML.
    pub fn to_toml(&self) -> String {
        let zoom = if self.zoom.is_finite() {
            self.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        };
        let zoom_str = if zoom.fract() == 0.0 {
            format!("{zoom:.1}")
        } else {
            format!("{zoom}")
        };

        let mut out = String::with_capacity(256);
        out.push_str("# Moheng (墨衡) user configuration\n");
        out.push_str(&format!("theme = \"{}\"\n", self.theme.as_str()));
        out.push_str(&format!("font_style = \"{}\"\n", self.font_style.as_str()));
        out.push_str(&format!("body_weight = \"{}\"\n", self.body_weight.as_str()));
        out.push_str(&format!("zoom = {zoom_str}\n"));
        out.push_str(&format!("width_mode = \"{}\"\n", self.width_mode.as_str()));
        out.push_str(&format!(
            "remote_images = \"{}\"\n",
            self.remote_images.as_str()
        ));
        if let Some(ref font) = self.cjk_font {
            if !font.trim().is_empty() {
                out.push_str(&format!("cjk_font = \"{}\"\n", escape_toml_string(font)));
            }
        }
        if let Some(ref font) = self.latin_font {
            if !font.trim().is_empty() {
                out.push_str(&format!("latin_font = \"{}\"\n", escape_toml_string(font)));
            }
        }
        if let Some(ref font) = self.mono_font {
            if !font.trim().is_empty() {
                out.push_str(&format!("mono_font = \"{}\"\n", escape_toml_string(font)));
            }
        }
        out
    }

    /// Persist this configuration atomically to `config_path()` using a
    /// same-directory temporary file followed by `fs::rename`.
    pub fn save(&self) -> io::Result<()> {
        let path = config_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "cannot determine config path (neither XDG_CONFIG_HOME nor HOME is set)",
            )
        })?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let content = self.to_toml();
        let pid = std::process::id();
        let tmp_path = path.with_file_name(format!(".config.toml.{pid}.tmp"));

        let write_result = (|| -> io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        if let Err(err) = fs::rename(&tmp_path, &path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        Ok(())
    }
}

fn non_empty(s: String) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Strip `#` comments outside single- or double-quoted strings.
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            match b {
                b'\\' => escaped = true,
                b'"' => in_double = false,
                _ => {}
            }
        } else if in_single {
            if b == b'\'' {
                in_single = false;
            }
        } else {
            match b {
                b'"' => in_double = true,
                b'\'' => in_single = true,
                b'#' => return &line[..i],
                _ => {}
            }
        }
    }
    line
}

/// Parse a TOML basic string (`"..."`), literal string (`'...'`), or bare token.
fn parse_toml_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('"') {
        if trimmed.len() < 2 || !trimmed.ends_with('"') {
            return None;
        }
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => return None,
                }
            } else {
                out.push(ch);
            }
        }
        return Some(out);
    }
    if trimmed.starts_with('\'') {
        if trimmed.len() < 2 || !trimmed.ends_with('\'') {
            return None;
        }
        return Some(trimmed[1..trimmed.len() - 1].to_string());
    }
    Some(trimmed.to_string())
}

fn escape_toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_default_and_custom_config() {
        let default_cfg = UserConfig::default();
        let serialized = default_cfg.to_toml();
        let parsed = UserConfig::parse(&serialized);
        assert_eq!(parsed, default_cfg);

        let custom = UserConfig {
            theme: ThemePreset::Night,
            font_style: FontStyle::Serif,
            body_weight: BodyWeight::Medium,
            zoom: 1.35,
            width_mode: WidthMode::Wide,
            remote_images: RemoteImagePolicy::CacheOnly,
            cjk_font: Some("Noto Serif CJK SC".to_string()),
            latin_font: Some("Source Serif 4".to_string()),
            mono_font: Some("JetBrains Mono".to_string()),
        };
        let toml = custom.to_toml();
        let round_tripped = UserConfig::parse(&toml);
        assert_eq!(round_tripped, custom);
    }

    #[test]
    fn zoom_is_clamped_and_non_finite_ignored() {
        let low = UserConfig::parse("zoom = 0.1\n");
        assert!((low.zoom - MIN_ZOOM).abs() < 1e-6);

        let high = UserConfig::parse("zoom = 9.9\n");
        assert!((high.zoom - MAX_ZOOM).abs() < 1e-6);

        let nan = UserConfig::parse("zoom = NaN\n");
        assert!((nan.zoom - 1.0).abs() < 1e-6);

        let inf = UserConfig::parse("zoom = inf\n");
        assert!((inf.zoom - 1.0).abs() < 1e-6);
    }

    #[test]
    fn comments_and_unknown_keys_are_ignored() {
        let input = r#"
# Top comment
[display]
theme = "high_contrast" # inline comment
zoom = 1.25 # another comment
width_mode = 'narrow'
remote_images = "deny"
unknown_key = "ignored"
another_unknown = 42
cjk_font = "Source Han Serif #SC" # hash inside quotes preserved
latin_font = ""
"#;
        let cfg = UserConfig::parse(input);
        assert_eq!(cfg.theme, ThemePreset::HighContrast);
        assert!((cfg.zoom - 1.25).abs() < 1e-6);
        assert_eq!(cfg.width_mode, WidthMode::Narrow);
        assert_eq!(cfg.remote_images, RemoteImagePolicy::Deny);
        assert_eq!(cfg.cjk_font.as_deref(), Some("Source Han Serif #SC"));
        assert_eq!(cfg.latin_font, None);
        assert_eq!(cfg.mono_font, None);
    }

    #[test]
    fn preset_cycle_and_width_metrics() {
        assert_eq!(ThemePreset::Paper.next(), ThemePreset::Night);
        assert_eq!(ThemePreset::Night.next(), ThemePreset::HighContrast);
        assert_eq!(ThemePreset::HighContrast.next(), ThemePreset::Paper);

        assert_eq!(WidthMode::Narrow.max_page_width(), 700.0);
        assert_eq!(WidthMode::Medium.max_page_width(), 820.0);
        assert_eq!(WidthMode::Wide.max_page_width(), 980.0);
    }
}

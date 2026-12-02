//! UI theme: colors, styles and border types, configurable via `[theme]` in
//! `config.toml`. Pick a built-in preset and optionally override any token.

use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::BorderType;
use serde::{Deserialize, Serialize};

/// Available built-in preset names.
pub const PRESETS: &[&str] = &["default", "tokyo-night", "catppuccin-mocha", "gruvbox", "nord"];

/// `[theme]` section in `config.toml`. Every override is optional; unset fields
/// inherit from `preset` (which defaults to `"default"`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeCfg {
    /// Built-in palette: `default`, `tokyo-night`, `catppuccin-mocha`, `gruvbox`, `nord`.
    pub preset: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_dim: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_fg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popup_border: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning_fg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_fg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub success: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_fg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bar_bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_focused: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_unfocused: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_popup: Option<String>,
}

impl Default for ThemeCfg {
    fn default() -> Self {
        ThemeCfg {
            preset: "default".into(),
            accent: None,
            accent_dim: None,
            accent_fg: None,
            border: None,
            popup_border: None,
            warning: None,
            warning_fg: None,
            error: None,
            error_fg: None,
            success: None,
            muted: None,
            input_bg: None,
            selection_bg: None,
            selection_fg: None,
            cursor_bg: None,
            bar_bg: None,
            surface: None,
            text: None,
            border_focused: None,
            border_unfocused: None,
            border_popup: None,
        }
    }
}

/// Resolved, ready-to-draw theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub accent: Color,
    pub accent_dim: Color,
    pub accent_fg: Color,
    pub border: Color,
    pub popup_border: Color,
    pub warning: Color,
    pub warning_fg: Color,
    pub error: Color,
    pub error_fg: Color,
    pub success: Color,
    /// Secondary/dimmed text color; `None` uses `Modifier::DIM` on the terminal default.
    pub muted: Option<Color>,
    pub input_bg: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    /// Sidebar cursor row background; `None` uses `Modifier::REVERSED`.
    pub cursor_bg: Option<Color>,
    /// Subtle elevated background for the top tab bar, sidebar header, and bottom status bar.
    pub bar_bg: Color,
    /// Slightly lighter elevated surface for active tabs, active workspace row, and subtle chips.
    pub surface: Color,
    /// Primary foreground color on elevated surfaces (`bar_bg` / `surface`).
    pub text: Color,
    pub border_focused: BorderType,
    pub border_unfocused: BorderType,
    pub border_popup: BorderType,
}

impl Default for Theme {
    fn default() -> Self {
        Theme::preset("default").expect("default preset exists")
    }
}

impl Theme {
    /// Look up a built-in preset by name.
    pub fn preset(name: &str) -> Result<Self, String> {
        let key = name.trim().to_ascii_lowercase().replace('_', "-");
        match key.as_str() {
            "default" => Ok(Theme {
                accent: Color::Green,
                accent_dim: Color::LightGreen,
                accent_fg: Color::Black,
                border: Color::DarkGray,
                popup_border: Color::Cyan,
                warning: Color::Yellow,
                warning_fg: Color::Black,
                error: Color::Red,
                error_fg: Color::White,
                success: Color::Green,
                muted: None,
                input_bg: Color::Rgb(40, 44, 52),
                selection_bg: Color::Rgb(70, 90, 140),
                selection_fg: Color::White,
                cursor_bg: Some(Color::Rgb(42, 47, 58)),
                bar_bg: Color::Rgb(24, 27, 34),
                surface: Color::Rgb(40, 45, 56),
                text: Color::Rgb(220, 224, 232),
                border_focused: BorderType::Rounded,
                border_unfocused: BorderType::Rounded,
                border_popup: BorderType::Rounded,
            }),
            "tokyo-night" => Ok(Theme {
                accent: Color::Rgb(122, 162, 247),
                accent_dim: Color::Rgb(61, 89, 161),
                accent_fg: Color::Rgb(26, 27, 38),
                border: Color::Rgb(59, 66, 97),
                popup_border: Color::Rgb(125, 207, 255),
                warning: Color::Rgb(224, 175, 104),
                warning_fg: Color::Rgb(26, 27, 38),
                error: Color::Rgb(247, 118, 142),
                error_fg: Color::Rgb(26, 27, 38),
                success: Color::Rgb(158, 206, 106),
                muted: Some(Color::Rgb(86, 95, 137)),
                input_bg: Color::Rgb(36, 40, 59),
                selection_bg: Color::Rgb(51, 70, 124),
                selection_fg: Color::Rgb(192, 202, 245),
                cursor_bg: Some(Color::Rgb(41, 46, 66)),
                bar_bg: Color::Rgb(22, 22, 30),
                surface: Color::Rgb(41, 46, 66),
                text: Color::Rgb(192, 202, 245),
                border_focused: BorderType::Rounded,
                border_unfocused: BorderType::Rounded,
                border_popup: BorderType::Rounded,
            }),
            "catppuccin-mocha" => Ok(Theme {
                accent: Color::Rgb(137, 180, 250),
                accent_dim: Color::Rgb(116, 199, 236),
                accent_fg: Color::Rgb(30, 30, 46),
                border: Color::Rgb(88, 91, 112),
                popup_border: Color::Rgb(148, 226, 213),
                warning: Color::Rgb(249, 226, 175),
                warning_fg: Color::Rgb(30, 30, 46),
                error: Color::Rgb(243, 139, 168),
                error_fg: Color::Rgb(30, 30, 46),
                success: Color::Rgb(166, 227, 161),
                muted: Some(Color::Rgb(108, 112, 134)),
                input_bg: Color::Rgb(49, 50, 68),
                selection_bg: Color::Rgb(69, 71, 90),
                selection_fg: Color::Rgb(205, 214, 244),
                cursor_bg: Some(Color::Rgb(49, 50, 68)),
                bar_bg: Color::Rgb(24, 24, 37),
                surface: Color::Rgb(49, 50, 68),
                text: Color::Rgb(205, 214, 244),
                border_focused: BorderType::Rounded,
                border_unfocused: BorderType::Rounded,
                border_popup: BorderType::Rounded,
            }),
            "gruvbox" => Ok(Theme {
                accent: Color::Rgb(184, 187, 38),
                accent_dim: Color::Rgb(152, 151, 26),
                accent_fg: Color::Rgb(40, 40, 40),
                border: Color::Rgb(102, 92, 84),
                popup_border: Color::Rgb(131, 165, 152),
                warning: Color::Rgb(250, 189, 47),
                warning_fg: Color::Rgb(40, 40, 40),
                error: Color::Rgb(251, 73, 52),
                error_fg: Color::Rgb(251, 241, 199),
                success: Color::Rgb(184, 187, 38),
                muted: Some(Color::Rgb(146, 131, 116)),
                input_bg: Color::Rgb(60, 56, 54),
                selection_bg: Color::Rgb(80, 73, 69),
                selection_fg: Color::Rgb(235, 219, 178),
                cursor_bg: Some(Color::Rgb(60, 56, 54)),
                bar_bg: Color::Rgb(29, 32, 33),
                surface: Color::Rgb(60, 56, 54),
                text: Color::Rgb(235, 219, 178),
                border_focused: BorderType::Rounded,
                border_unfocused: BorderType::Rounded,
                border_popup: BorderType::Rounded,
            }),
            "nord" => Ok(Theme {
                accent: Color::Rgb(136, 192, 208),
                accent_dim: Color::Rgb(129, 161, 193),
                accent_fg: Color::Rgb(46, 52, 64),
                border: Color::Rgb(76, 86, 106),
                popup_border: Color::Rgb(143, 188, 187),
                warning: Color::Rgb(235, 203, 139),
                warning_fg: Color::Rgb(46, 52, 64),
                error: Color::Rgb(191, 97, 106),
                error_fg: Color::Rgb(236, 239, 244),
                success: Color::Rgb(163, 190, 140),
                muted: Some(Color::Rgb(102, 112, 132)),
                input_bg: Color::Rgb(59, 66, 82),
                selection_bg: Color::Rgb(67, 76, 94),
                selection_fg: Color::Rgb(236, 239, 244),
                cursor_bg: Some(Color::Rgb(59, 66, 82)),
                bar_bg: Color::Rgb(36, 41, 51),
                surface: Color::Rgb(59, 66, 82),
                text: Color::Rgb(236, 239, 244),
                border_focused: BorderType::Rounded,
                border_unfocused: BorderType::Rounded,
                border_popup: BorderType::Rounded,
            }),
            _ => Err(format!("unknown preset `{name}` (expected one of: {})", PRESETS.join(", "))),
        }
    }

    pub fn muted_style(&self) -> Style {
        match self.muted {
            Some(c) => Style::new().fg(c),
            None => Style::new().add_modifier(Modifier::DIM),
        }
    }

    pub fn border_style(&self, focused: bool, active: bool) -> Style {
        let fg = if focused && active {
            self.accent
        } else if focused {
            self.accent_dim
        } else {
            self.border
        };
        Style::new().fg(fg)
    }

    pub fn border_type(&self, focused: bool) -> BorderType {
        if focused { self.border_focused } else { self.border_unfocused }
    }

    pub fn sidebar_cursor_style(&self) -> Style {
        match self.cursor_bg {
            Some(bg) => Style::new().bg(bg),
            None => Style::new().add_modifier(Modifier::REVERSED),
        }
    }

    pub fn badge_accent(&self) -> Style {
        Style::new().bg(self.accent).fg(self.accent_fg).add_modifier(Modifier::BOLD)
    }

    pub fn tab_active(&self) -> Style {
        Style::new().bg(self.surface).fg(self.text).add_modifier(Modifier::BOLD)
    }

    pub fn bar_style(&self) -> Style {
        Style::new().bg(self.bar_bg).fg(self.text)
    }

    pub fn bar_muted(&self) -> Style {
        self.muted_style().bg(self.bar_bg)
    }

    pub fn chip_style(&self) -> Style {
        Style::new().bg(self.surface).fg(self.text)
    }

    pub fn mode_normal(&self) -> Style {
        Style::new().bg(self.surface).fg(self.accent).add_modifier(Modifier::BOLD)
    }

    pub fn badge_warning(&self) -> Style {
        Style::new().bg(self.warning).fg(self.warning_fg).add_modifier(Modifier::BOLD)
    }

    pub fn banner_error(&self) -> Style {
        Style::new().bg(self.error).fg(self.error_fg).add_modifier(Modifier::BOLD)
    }

    pub fn input_style(&self, focused: bool) -> Style {
        if focused { Style::new().bg(self.input_bg) } else { self.muted_style() }
    }

    pub fn copy_selection(&self) -> Style {
        Style::new().bg(self.selection_bg).fg(self.selection_fg)
    }

    pub fn copy_cursor(&self) -> Style {
        Style::new().bg(self.warning).fg(self.warning_fg)
    }

    pub fn copy_match(&self) -> Style {
        Style::new().bg(self.accent_dim).fg(self.accent_fg)
    }

    pub fn keycap(&self) -> Style {
        Style::new().fg(self.accent).add_modifier(Modifier::BOLD)
    }

    pub fn divider_style(&self, focused: bool) -> Style {
        Style::new().fg(if focused { self.accent } else { self.border })
    }
}

impl ThemeCfg {
    /// Resolve preset + any user overrides into a [`Theme`].
    pub fn resolve(&self) -> Result<Theme, String> {
        let mut t = Theme::preset(&self.preset)?;
        apply_color(&mut t.accent, &self.accent, "accent")?;
        apply_color(&mut t.accent_dim, &self.accent_dim, "accent_dim")?;
        apply_color(&mut t.accent_fg, &self.accent_fg, "accent_fg")?;
        apply_color(&mut t.border, &self.border, "border")?;
        apply_color(&mut t.popup_border, &self.popup_border, "popup_border")?;
        apply_color(&mut t.warning, &self.warning, "warning")?;
        apply_color(&mut t.warning_fg, &self.warning_fg, "warning_fg")?;
        apply_color(&mut t.error, &self.error, "error")?;
        apply_color(&mut t.error_fg, &self.error_fg, "error_fg")?;
        apply_color(&mut t.success, &self.success, "success")?;
        apply_opt_color(&mut t.muted, &self.muted, "muted")?;
        apply_color(&mut t.input_bg, &self.input_bg, "input_bg")?;
        apply_color(&mut t.selection_bg, &self.selection_bg, "selection_bg")?;
        apply_color(&mut t.selection_fg, &self.selection_fg, "selection_fg")?;
        apply_opt_color(&mut t.cursor_bg, &self.cursor_bg, "cursor_bg")?;
        apply_color(&mut t.bar_bg, &self.bar_bg, "bar_bg")?;
        apply_color(&mut t.surface, &self.surface, "surface")?;
        apply_color(&mut t.text, &self.text, "text")?;
        apply_border(&mut t.border_focused, &self.border_focused, "border_focused")?;
        apply_border(&mut t.border_unfocused, &self.border_unfocused, "border_unfocused")?;
        apply_border(&mut t.border_popup, &self.border_popup, "border_popup")?;
        Ok(t)
    }
}

fn apply_color(slot: &mut Color, raw: &Option<String>, field: &str) -> Result<(), String> {
    if let Some(s) = raw {
        *slot = parse_color(s).map_err(|e| format!("{field}: {e}"))?;
    }
    Ok(())
}

fn apply_opt_color(slot: &mut Option<Color>, raw: &Option<String>, field: &str) -> Result<(), String> {
    if let Some(s) = raw {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("default") {
            *slot = None;
        } else {
            *slot = Some(parse_color(trimmed).map_err(|e| format!("{field}: {e}"))?);
        }
    }
    Ok(())
}

fn apply_border(slot: &mut BorderType, raw: &Option<String>, field: &str) -> Result<(), String> {
    if let Some(s) = raw {
        *slot = parse_border(s).map_err(|e| format!("{field}: {e}"))?;
    }
    Ok(())
}

/// Parse a color: `#rrggbb`, ANSI 256 index (`0`..`255`), or a standard ANSI color name.
pub fn parse_color(s: &str) -> Result<Color, String> {
    let raw = s.trim();
    if let Some(hex) = raw.strip_prefix('#') {
        if hex.len() != 6 || !hex.is_ascii() {
            return Err(format!("invalid hex color `{raw}` (expected #rrggbb)"));
        }
        let r = u8::from_str_radix(&hex[0..2], 16).map_err(|_| format!("invalid hex color `{raw}`"))?;
        let g = u8::from_str_radix(&hex[2..4], 16).map_err(|_| format!("invalid hex color `{raw}`"))?;
        let b = u8::from_str_radix(&hex[4..6], 16).map_err(|_| format!("invalid hex color `{raw}`"))?;
        return Ok(Color::Rgb(r, g, b));
    }
    if let Ok(idx) = raw.parse::<u8>() {
        return Ok(Color::Indexed(idx));
    }
    let key = raw.to_ascii_lowercase().replace(['-', ' '], "_");
    match key.as_str() {
        "reset" | "default" => Ok(Color::Reset),
        "black" => Ok(Color::Black),
        "red" => Ok(Color::Red),
        "green" => Ok(Color::Green),
        "yellow" => Ok(Color::Yellow),
        "blue" => Ok(Color::Blue),
        "magenta" => Ok(Color::Magenta),
        "cyan" => Ok(Color::Cyan),
        "gray" | "grey" => Ok(Color::Gray),
        "dark_gray" | "dark_grey" | "darkgray" | "darkgrey" => Ok(Color::DarkGray),
        "light_red" | "lightred" => Ok(Color::LightRed),
        "light_green" | "lightgreen" => Ok(Color::LightGreen),
        "light_yellow" | "lightyellow" => Ok(Color::LightYellow),
        "light_blue" | "lightblue" => Ok(Color::LightBlue),
        "light_magenta" | "lightmagenta" => Ok(Color::LightMagenta),
        "light_cyan" | "lightcyan" => Ok(Color::LightCyan),
        "white" => Ok(Color::White),
        _ => Err(format!("unknown color `{raw}` (use #rrggbb, 0-255, or an ANSI color name)")),
    }
}

/// Parse a border style: `plain`, `rounded`, `thick`, `double`.
pub fn parse_border(s: &str) -> Result<BorderType, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "plain" => Ok(BorderType::Plain),
        "rounded" => Ok(BorderType::Rounded),
        "thick" => Ok(BorderType::Thick),
        "double" => Ok(BorderType::Double),
        _ => Err(format!("unknown border `{s}` (expected plain, rounded, thick, or double)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_resolve() {
        for name in PRESETS {
            assert!(Theme::preset(name).is_ok(), "preset {name}");
        }
        assert!(Theme::preset("nonexistent").is_err());
    }

    #[test]
    fn color_parsing() {
        assert_eq!(parse_color("#7aa2f7"), Ok(Color::Rgb(0x7a, 0xa2, 0xf7)));
        assert_eq!(parse_color(" #FF00aa "), Ok(Color::Rgb(0xff, 0x00, 0xaa)));
        assert_eq!(parse_color("42"), Ok(Color::Indexed(42)));
        assert_eq!(parse_color("dark-gray"), Ok(Color::DarkGray));
        assert_eq!(parse_color("Light_Green"), Ok(Color::LightGreen));
        assert_eq!(parse_color("reset"), Ok(Color::Reset));
        assert!(parse_color("#fff").is_err());
        assert!(parse_color("#zzzzzz").is_err());
        assert!(parse_color("256").is_err());
        assert!(parse_color("chartreuse").is_err());
    }

    #[test]
    fn border_parsing() {
        assert_eq!(parse_border("plain"), Ok(BorderType::Plain));
        assert_eq!(parse_border("Rounded"), Ok(BorderType::Rounded));
        assert_eq!(parse_border("thick"), Ok(BorderType::Thick));
        assert_eq!(parse_border("double"), Ok(BorderType::Double));
        assert!(parse_border("dashed").is_err());
    }

    #[test]
    fn overrides_apply_on_top_of_preset() {
        let cfg = ThemeCfg {
            preset: "tokyo-night".into(),
            accent: Some("#ff5500".into()),
            muted: Some("none".into()),
            cursor_bg: Some("none".into()),
            border_focused: Some("double".into()),
            ..ThemeCfg::default()
        };
        let t = cfg.resolve().unwrap();
        assert_eq!(t.accent, Color::Rgb(0xff, 0x55, 0x00));
        assert_eq!(t.muted, None);
        assert_eq!(t.cursor_bg, None);
        assert_eq!(t.border_focused, BorderType::Double);
        // Unoverridden fields still come from tokyo-night.
        assert_eq!(t.error, Color::Rgb(247, 118, 142));
    }
}

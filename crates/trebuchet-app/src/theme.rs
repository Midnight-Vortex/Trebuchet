//! Design system: the two themes "Schatten" (dark) and "Licht" (light), fonts and text sizes.
//!
//! The colors build on the original: the red of the Trebuchet elixir (`app.red.ico`, `TRedBase #c42b1c`) is the
//! accent; green, amber, blue and purple keep their meaning for states (online, pending, postponed, corrupted).
//! Schatten is warm graphite with an ember glow, Licht is parchment and sandstone with a morning light.

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, Style, TextStyle,
    Theme, ThemePreference, Visuals,
};
use std::sync::Arc;

/// Which theme the user chose (`UIConfig.PlateformTheme`: 0 Default = System, 1 Dark, 2 Light).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Schatten,
    Licht,
}

impl ThemeMode {
    pub fn preference(self) -> ThemePreference {
        match self {
            Self::System => ThemePreference::System,
            Self::Schatten => ThemePreference::Dark,
            Self::Licht => ThemePreference::Light,
        }
    }

    /// Value of `UIConfig.PlateformTheme`: 0 system, 1 dark, 2 light.
    pub fn plateform_theme(self) -> i32 {
        match self {
            Self::System => 0,
            Self::Schatten => 1,
            Self::Licht => 2,
        }
    }

    /// From `UIConfig.PlateformTheme`; unknown values follow the system.
    pub fn from_plateform_theme(value: i32) -> Self {
        match value {
            1 => Self::Schatten,
            2 => Self::Licht,
            _ => Self::System,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "schatten" | "dark" | "shadow" => Some(Self::Schatten),
            "licht" | "light" => Some(Self::Licht),
            "system" | "default" => Some(Self::System),
            _ => None,
        }
    }
}

/// Font families besides egui's `Proportional` (Inter Regular) and `Monospace` (Hack, as in the original console).
pub const SEMIBOLD: &str = "semibold";
pub const BOLD: &str = "bold";
pub const ICONS_FILL: &str = "phosphor-fill";

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn icon_fill(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS_FILL.into()))
}

/// Color tokens. Widgets never use raw colors, only these.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// Content area.
    pub bg: Color32,
    /// Navigation column, a step deeper than the content.
    pub sidebar: Color32,
    /// Cards.
    pub surface: Color32,
    /// Sunken areas: inputs, tracks, the console.
    pub well: Color32,
    /// Hover, popups, the selected segment.
    pub raised: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_faint: Color32,
    /// Elixir red.
    pub accent: Color32,
    pub on_accent: Color32,
    /// Fill of the primary button: dark enough for on_accent text (WCAG AA), darker again under the pointer.
    pub primary: Color32,
    pub primary_hover: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub info: Color32,
    pub danger: Color32,
    pub purple: Color32,
    pub neutral: Color32,
    /// Top of the ambient glow: ember in Schatten, sunlight in Licht.
    pub glow: Color32,
    pub card_shadow: Shadow,
    pub console_bg: Color32,
}

impl Palette {
    pub const SCHATTEN: Palette = Palette {
        dark: true,
        bg: Color32::from_rgb(0x16, 0x14, 0x13),
        sidebar: Color32::from_rgb(0x0F, 0x0E, 0x0D),
        surface: Color32::from_rgb(0x1E, 0x1C, 0x1A),
        well: Color32::from_rgb(0x13, 0x12, 0x11),
        raised: Color32::from_rgb(0x29, 0x26, 0x23),
        border: Color32::from_rgb(0x2E, 0x2A, 0x27),
        border_strong: Color32::from_rgb(0x41, 0x3C, 0x37),
        text: Color32::from_rgb(0xEF, 0xE9, 0xE1),
        text_muted: Color32::from_rgb(0xA8, 0x9F, 0x95),
        text_faint: Color32::from_rgb(0x6F, 0x68, 0x61),
        accent: Color32::from_rgb(0xE2, 0x4B, 0x3B),
        on_accent: Color32::from_rgb(0xFF, 0xF7, 0xF4),
        primary: Color32::from_rgb(0xC8, 0x39, 0x2A),
        primary_hover: Color32::from_rgb(0xB0, 0x32, 0x24),
        success: Color32::from_rgb(0x45, 0xC4, 0x84),
        warning: Color32::from_rgb(0xEA, 0xAA, 0x3D),
        info: Color32::from_rgb(0x5C, 0xA4, 0xF2),
        danger: Color32::from_rgb(0xF2, 0x55, 0x4A),
        purple: Color32::from_rgb(0xA9, 0x7C, 0xE8),
        neutral: Color32::from_rgb(0x8A, 0x82, 0x7A),
        glow: Color32::from_rgb(0xE2, 0x4B, 0x3B),
        card_shadow: Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(70) },
        console_bg: Color32::from_rgb(0x0C, 0x0B, 0x0B),
    };

    pub const LICHT: Palette = Palette {
        dark: false,
        bg: Color32::from_rgb(0xF6, 0xF2, 0xEB),
        sidebar: Color32::from_rgb(0xEC, 0xE5, 0xD8),
        surface: Color32::from_rgb(0xFF, 0xFD, 0xF9),
        well: Color32::from_rgb(0xF0, 0xEA, 0xDF),
        raised: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        border: Color32::from_rgb(0xE3, 0xDA, 0xCB),
        border_strong: Color32::from_rgb(0xCF, 0xC3, 0xAF),
        text: Color32::from_rgb(0x24, 0x20, 0x1B),
        text_muted: Color32::from_rgb(0x6A, 0x61, 0x57),
        text_faint: Color32::from_rgb(0x9C, 0x92, 0x86),
        accent: Color32::from_rgb(0xBB, 0x31, 0x20),
        on_accent: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        primary: Color32::from_rgb(0xBB, 0x31, 0x20),
        primary_hover: Color32::from_rgb(0xA3, 0x29, 0x1A),
        success: Color32::from_rgb(0x1E, 0x8A, 0x54),
        warning: Color32::from_rgb(0xA9, 0x6B, 0x00),
        info: Color32::from_rgb(0x25, 0x63, 0xB8),
        danger: Color32::from_rgb(0xC4, 0x2B, 0x1C),
        purple: Color32::from_rgb(0x7B, 0x40, 0xBF),
        neutral: Color32::from_rgb(0x8E, 0x85, 0x79),
        glow: Color32::from_rgb(0xF4, 0xC2, 0x6B),
        card_shadow: Shadow {
            offset: [0, 4],
            blur: 18,
            spread: 0,
            // Premultiplied: rgb(60, 40, 10) at alpha 18. Channels above the alpha would add light (a yellow seam).
            color: Color32::from_rgba_premultiplied(4, 3, 1, 18),
        },
        console_bg: Color32::from_rgb(0xFB, 0xF8, 0xF2),
    };

    pub fn of(theme: Theme) -> &'static Palette {
        match theme {
            Theme::Dark => &Self::SCHATTEN,
            Theme::Light => &Self::LICHT,
        }
    }

    pub fn current(ctx: &egui::Context) -> &'static Palette {
        Self::of(ctx.theme())
    }

    /// Soft background for chips and icon tiles of a color.
    pub fn soft(&self, color: Color32) -> Color32 {
        tint(color, if self.dark { 0.16 } else { 0.12 })
    }
}

/// The color with a reduced opacity (premultiplied correctly).
pub fn tint(color: Color32, alpha: f32) -> Color32 {
    color.gamma_multiply(alpha)
}

/// Fonts: Inter (as the original via Avalonia.Fonts.Inter), Phosphor icons inside text, Hack for consoles.
///
/// The icon fonts hold only the icon code points (see `assets/fonts/README.md`), so they come first in every
/// family: icons resolve to Phosphor, everything else to Inter.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add(&mut fonts, "inter", include_bytes!("../assets/fonts/Inter-Regular.ttf"));
    add(&mut fonts, "inter-semibold", include_bytes!("../assets/fonts/Inter-SemiBold.ttf"));
    add(&mut fonts, "inter-bold", include_bytes!("../assets/fonts/Inter-Bold.ttf"));
    add(&mut fonts, "icons", include_bytes!("../assets/fonts/Phosphor-Icons.ttf"));
    add(&mut fonts, "icons-fill", include_bytes!("../assets/fonts/Phosphor-Icons-Fill.ttf"));

    // egui's fallbacks (emoji) stay at the end; its Ubuntu font is replaced by Inter.
    let mut fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fallbacks.retain(|f| f != "Ubuntu-Light");
    let family = |first: &[&str]| -> Vec<String> {
        first.iter().map(|f| (*f).to_owned()).chain(fallbacks.iter().cloned()).collect()
    };
    fonts.families.insert(FontFamily::Proportional, family(&["icons", "inter"]));
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), family(&["icons", "inter-semibold"]));
    fonts.families.insert(FontFamily::Name(BOLD.into()), family(&["icons", "inter-bold"]));
    fonts.families.insert(FontFamily::Name(ICONS_FILL.into()), family(&["icons-fill", "inter"]));
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        mono.insert(0, "icons".to_owned());
    }
    ctx.set_fonts(fonts);
}

/// Styles for both themes; the active one follows [`ThemeMode`].
pub fn install_styles(ctx: &egui::Context) {
    for theme in [Theme::Dark, Theme::Light] {
        let mut style = (*ctx.style_of(theme)).clone();
        apply(&mut style, Palette::of(theme));
        ctx.set_style_of(theme, style);
    }
}

fn apply(style: &mut Style, p: &Palette) {
    use TextStyle::*;
    style.text_styles = [
        (Heading, bold(22.0)),
        (Body, regular(14.0)),
        (Button, semibold(13.5)),
        (Small, regular(12.0)),
        (Monospace, FontId::monospace(13.0)),
    ]
    .into();

    // An app, not a document: text is not selected by dragging (dragging the header moves the window).
    style.interaction.selectable_labels = false;

    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(10.0, 8.0);
    s.button_padding = egui::vec2(12.0, 6.0);
    s.interact_size = egui::vec2(36.0, 32.0);
    s.combo_height = 320.0;
    s.menu_margin = Margin::same(8);
    s.window_margin = Margin::same(16);
    s.slider_rail_height = 6.0;
    s.icon_width = 16.0;
    s.icon_width_inner = 10.0;

    let v: &mut Visuals = &mut style.visuals;
    *v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_shadow = Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }),
    };
    v.popup_shadow =
        Shadow { offset: [0, 8], blur: 20, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 30 }) };
    if crate::window::low_effects() {
        // Big blurred areas are the dearest thing to draw without a graphics card.
        v.window_shadow = Shadow::NONE;
        v.popup_shadow = Shadow::NONE;
    }
    v.extreme_bg_color = p.well;
    v.text_edit_bg_color = Some(p.well);
    v.faint_bg_color = p.surface;
    v.code.bg_color = p.well;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.danger;
    v.override_text_color = None;
    v.selection.bg_fill = tint(p.accent, if p.dark { 0.45 } else { 0.25 });
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.grid.striped = false;
    v.table.striped = false;
    v.indent_has_left_vline = false;

    let radius = CornerRadius::same(9);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.well;
    w.inactive.weak_bg_fill = p.well;
    w.inactive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = radius;
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = p.raised;
    w.hovered.weak_bg_fill = p.raised;
    w.hovered.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.hovered.fg_stroke = Stroke::new(1.5, p.text);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.raised;
    w.active.weak_bg_fill = p.raised;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.5, p.text);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.raised;
    w.open.weak_bg_fill = p.raised;
    w.open.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = radius;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_values_match_the_csharp_settings() {
        assert_eq!(ThemeMode::System.plateform_theme(), 0);
        assert_eq!(ThemeMode::Schatten.plateform_theme(), 1);
        assert_eq!(ThemeMode::Licht.plateform_theme(), 2);
        assert_eq!(ThemeMode::parse("dark"), Some(ThemeMode::Schatten));
    }
}

//! Colours and fonts of the panels, taken from Zed's theme.

use eda_panels::EdaTheme;
use gpui::{App, px};
use settings::{Settings as _, SettingsStore};
use theme::{ActiveTheme as _, GlobalTheme};
use theme_settings::ThemeSettings;

pub fn init(cx: &mut App) {
    follow(cx);
    cx.observe_global::<GlobalTheme>(follow).detach();
    cx.observe_global::<SettingsStore>(follow).detach();
}

fn follow(cx: &mut App) {
    let theme = current(cx);
    cx.set_global(theme);
}

fn current(cx: &App) -> EdaTheme {
    let colors = cx.theme().colors();
    let status = cx.theme().status();
    let settings = ThemeSettings::get_global(cx);
    let standard = EdaTheme::default();
    EdaTheme {
        background: colors.panel_background,
        surface: colors.surface_background,
        border: colors.border_variant,
        hover: colors.ghost_element_hover,
        selection: colors.ghost_element_selected,
        text: colors.text,
        muted: colors.text_muted,
        accent: colors.text_accent,
        success: status.success,
        warning: status.warning,
        error: status.error,
        signal: status.success,
        // X is red and Z is blue in every theme.
        unknown: standard.unknown,
        high_z: standard.high_z,
        cursor: status.warning,
        ui_font: settings.ui_font.family.clone(),
        mono_font: settings.buffer_font.family.clone(),
        // The rows have a fixed height.
        text_size: (settings.ui_font_size(cx) * 0.8).clamp(px(10.), px(15.)),
    }
}

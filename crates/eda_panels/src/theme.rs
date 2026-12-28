//! Colours and fonts of the panels.

use gpui::{App, Font, FontFeatures, Global, Hsla, Pixels, SharedString, px, rgb, rgba};

/// Defaults to One Dark. An editor replaces it with its own theme through `cx.set_global`.
#[derive(Clone, Debug)]
pub struct EdaTheme {
    pub background: Hsla,
    /// Toolbars and headers.
    pub surface: Hsla,
    pub border: Hsla,
    pub hover: Hsla,
    pub selection: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub error: Hsla,
    /// A known value in a waveform.
    pub signal: Hsla,
    /// X in a waveform.
    pub unknown: Hsla,
    /// Z in a waveform.
    pub high_z: Hsla,
    pub cursor: Hsla,
    pub ui_font: SharedString,
    /// Must be a fixed-width font: the panels compute text widths from one character.
    pub mono_font: SharedString,
    pub text_size: Pixels,
}

impl Global for EdaTheme {}

impl Default for EdaTheme {
    fn default() -> Self {
        Self {
            background: rgb(0x21252B).into(),
            surface: rgb(0x282C34).into(),
            border: rgb(0x3B414D).into(),
            hover: rgba(0xFFFFFF0D).into(),
            selection: rgba(0x61AFEF2E).into(),
            text: rgb(0xD7DAE0).into(),
            muted: rgb(0x8B92A0).into(),
            accent: rgb(0x61AFEF).into(),
            success: rgb(0x98C379).into(),
            warning: rgb(0xE5C07B).into(),
            error: rgb(0xE06C75).into(),
            signal: rgb(0x98C379).into(),
            unknown: rgb(0xE06C75).into(),
            high_z: rgb(0x61AFEF).into(),
            cursor: rgb(0xE5C07B).into(),
            ui_font: ".SystemUIFont".into(),
            mono_font: if cfg!(windows) { "Consolas" } else { "monospace" }.into(),
            text_size: px(12.),
        }
    }
}

/// Colours a signal can be given in the waveform: a name, and the colour on a dark and on a light
/// background. Red and blue stay for X and Z.
pub const SIGNAL_COLORS: [(&str, u32, u32); 8] = [
    ("Green", 0x98C379, 0x2E7D32),
    ("Teal", 0x56B6C2, 0x00838F),
    ("Yellow", 0xE5C07B, 0x8D6E00),
    ("Orange", 0xD19A66, 0xC45500),
    ("Purple", 0xC678DD, 0x8E24AA),
    ("Pink", 0xFF79C6, 0xC2185B),
    ("White", 0xDCDFE4, 0x202124),
    ("Gray", 0x8B92A0, 0x6B7280),
];

impl EdaTheme {
    /// Whether the panels are light, which takes the darker variant of a signal colour.
    pub fn is_light(&self) -> bool {
        self.background.l > 0.5
    }

    /// One of [`SIGNAL_COLORS`], or the colour of the theme.
    pub fn signal_color(&self, choice: Option<usize>) -> Hsla {
        match choice.and_then(|at| SIGNAL_COLORS.get(at)) {
            Some((_, dark, light)) => rgb(if self.is_light() { *light } else { *dark }).into(),
            None => self.signal,
        }
    }

    pub fn signal_color_name(&self, choice: usize) -> &'static str {
        match SIGNAL_COLORS.get(choice) {
            Some(("White", ..)) if self.is_light() => "Black",
            Some((name, ..)) => name,
            None => "Theme",
        }
    }

    pub fn get(cx: &App) -> &Self {
        cx.global()
    }

    /// `mono_font` without ligatures. They would draw `0x` and `<=` as signs of their own.
    pub fn mono(&self) -> Font {
        Font { features: FontFeatures::disable_ligatures(), ..gpui::font(self.mono_font.clone()) }
    }

    /// Width of one character of `mono_font` at `text_size`.
    pub fn char_width(&self, cx: &App) -> Pixels {
        let text = cx.text_system();
        let font = text.resolve_font(&self.mono());
        text.advance(font, self.text_size, '0').map_or(self.text_size * 0.6, |size| size.width)
    }
}

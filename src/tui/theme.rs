use ratatui::style::Color;

use crate::settings::ThemeName;

/// Palette used by every screen. The dark theme is deliberately restrained:
/// a near-black terminal, neutral panels and a single Void-inspired green
/// accent. Status colours are only used for actual state, never decoration.
#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub border: Color,
    pub border_focus: Color,
    pub text: Color,
    pub muted: Color,
    pub primary: Color,
    pub secondary: Color,
    pub accent: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub selection: Color,
}

impl Theme {
    pub fn new(name: ThemeName) -> Self {
        match name {
            ThemeName::Dark => Self {
                bg: Color::Rgb(13, 17, 23),
                surface: Color::Rgb(19, 26, 34),
                surface_alt: Color::Rgb(27, 37, 48),
                border: Color::Rgb(45, 59, 70),
                border_focus: Color::Rgb(126, 231, 135),
                text: Color::Rgb(215, 224, 232),
                muted: Color::Rgb(139, 152, 165),
                primary: Color::Rgb(126, 231, 135),
                secondary: Color::Rgb(165, 214, 167),
                accent: Color::Rgb(86, 212, 221),
                success: Color::Rgb(126, 231, 135),
                warning: Color::Rgb(227, 179, 65),
                error: Color::Rgb(255, 123, 114),
                selection: Color::Rgb(30, 46, 38),
            },
            ThemeName::Light => Self {
                bg: Color::Rgb(246, 248, 250),
                surface: Color::Rgb(255, 255, 255),
                surface_alt: Color::Rgb(238, 242, 245),
                border: Color::Rgb(200, 209, 217),
                border_focus: Color::Rgb(26, 127, 55),
                text: Color::Rgb(31, 35, 40),
                muted: Color::Rgb(92, 103, 115),
                primary: Color::Rgb(26, 127, 55),
                secondary: Color::Rgb(45, 106, 79),
                accent: Color::Rgb(9, 105, 218),
                success: Color::Rgb(26, 127, 55),
                warning: Color::Rgb(154, 103, 0),
                error: Color::Rgb(207, 34, 46),
                selection: Color::Rgb(220, 237, 224),
            },
        }
    }

    /// A subtle background for the currently focused panel.
    pub fn focused_surface(self) -> Color {
        self.surface
    }
}

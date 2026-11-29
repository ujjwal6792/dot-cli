//! Theme colours (spec §12): the `theme` preference picks a palette and
//! `[theme.colors]` overrides its roles.

use ratatui::style::Color;

use crate::prefs::{Colour, Prefs, Theme};

/// The colour of every role the TUI draws with. `folder` and `note` are not
/// roles of `[theme.colors]`: they follow the theme (directories and the
/// repository marker, untracked files and variant badges).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub accent: Color,
    pub border: Color,
    pub selected: Color,
    pub added: Color,
    pub removed: Color,
    pub warning: Color,
    pub error: Color,
    pub muted: Color,
    pub folder: Color,
    pub note: Color,
}

impl Palette {
    /// `dark` is the colours the TUI always drew: the terminal's own 16, which
    /// suit a dark background. `terminal` differs only where it must not guess
    /// (selection is blue, errors bright red). `light` is made of RGB colours
    /// that read on a light background.
    pub fn of(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                accent: Color::Cyan,
                border: Color::DarkGray,
                selected: Color::DarkGray,
                added: Color::Green,
                removed: Color::Red,
                warning: Color::Yellow,
                error: Color::Red,
                muted: Color::DarkGray,
                folder: Color::Blue,
                note: Color::Magenta,
            },
            Theme::Light => Self {
                accent: Color::Rgb(0x01, 0x84, 0xbc),
                border: Color::Rgb(0x80, 0x82, 0x8a),
                selected: Color::Rgb(0xd0, 0xd8, 0xe8),
                added: Color::Rgb(0x2e, 0x7d, 0x32),
                removed: Color::Rgb(0xca, 0x12, 0x43),
                warning: Color::Rgb(0x98, 0x68, 0x01),
                error: Color::Rgb(0xb7, 0x1c, 0x1c),
                muted: Color::Rgb(0x69, 0x6c, 0x77),
                folder: Color::Rgb(0x40, 0x78, 0xf2),
                note: Color::Rgb(0xa6, 0x26, 0xa4),
            },
            Theme::Terminal => Self {
                accent: Color::Cyan,
                border: Color::DarkGray,
                selected: Color::Blue,
                added: Color::Green,
                removed: Color::Red,
                warning: Color::Yellow,
                error: Color::LightRed,
                muted: Color::DarkGray,
                folder: Color::Blue,
                note: Color::Magenta,
            },
        }
    }

    /// The theme of the preferences with its `[theme.colors]` overrides.
    pub fn from_prefs(prefs: &Prefs) -> Self {
        let mut p = Self::of(prefs.theme());
        for (role, colour) in prefs.colours() {
            let slot = match role {
                "accent" => &mut p.accent,
                "border" => &mut p.border,
                "selected" => &mut p.selected,
                "added" => &mut p.added,
                "removed" => &mut p.removed,
                "warning" => &mut p.warning,
                "error" => &mut p.error,
                _ => &mut p.muted,
            };
            *slot = color(colour);
        }
        p
    }
}

/// A preference colour as ratatui's: ANSI names keep their index so the
/// terminal's palette decides them.
pub fn color(c: Colour) -> Color {
    match c {
        Colour::Rgb(r, g, b) => Color::Rgb(r, g, b),
        Colour::Ansi(n) => [
            Color::Black,
            Color::Red,
            Color::Green,
            Color::Yellow,
            Color::Blue,
            Color::Magenta,
            Color::Cyan,
            Color::Gray,
            Color::DarkGray,
            Color::LightRed,
            Color::LightGreen,
            Color::LightYellow,
            Color::LightBlue,
            Color::LightMagenta,
            Color::LightCyan,
            Color::White,
        ][usize::from(n & 15)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_replace_only_their_role_and_bad_ones_are_skipped() {
        let prefs = Prefs::parse(
            "[theme]\nname = \"terminal\"\n[theme.colors]\naccent = \"#102030\"\nadded = \"bright_green\"\nerror = \"nope\"\n",
        );
        let p = Palette::from_prefs(&prefs);
        let base = Palette::of(Theme::Terminal);
        assert_eq!(p.accent, Color::Rgb(0x10, 0x20, 0x30));
        assert_eq!(p.added, Color::LightGreen);
        assert_eq!((p.error, p.border), (base.error, base.border));
        assert_eq!(prefs.problems.len(), 1, "{:?}", prefs.problems);
    }
}

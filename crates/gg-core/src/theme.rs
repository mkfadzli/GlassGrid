//! Preset glass themes: ids (saved per container) and the colours each one draws with.
use serde::{Deserialize, Serialize};

/// A preset theme. Saved in the layout as its kebab-case name, e.g. `"amber-glass"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeId {
    #[default]
    ObsidianGlass,
    FrostedClear,
    AmberGlass,
    MidnightBlue,
    Graphite,
    ArcticWhite,
    SmokyGlass,
    CrimsonGlass,
    MinimalTransparent,
}

/// What a theme draws with. Colours are straight (not premultiplied) RGBA, 0–1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub tint: [f32; 4],
    pub border: [f32; 4],
    pub highlight: [f32; 4],
    pub text: [f32; 4],
    pub radius_dip: f32,
    pub shadow_alpha: f32,
    /// Draw the blurred wallpaper behind the tint (when wallpaper blur is available).
    pub blur: bool,
}

impl ThemeId {
    /// Every preset, in menu order.
    pub const ALL: [ThemeId; 9] = [
        ThemeId::ObsidianGlass,
        ThemeId::FrostedClear,
        ThemeId::AmberGlass,
        ThemeId::MidnightBlue,
        ThemeId::Graphite,
        ThemeId::ArcticWhite,
        ThemeId::SmokyGlass,
        ThemeId::CrimsonGlass,
        ThemeId::MinimalTransparent,
    ];

    /// Display name, as shown in the menu.
    pub fn name(self) -> &'static str {
        match self {
            ThemeId::ObsidianGlass => "Obsidian Glass",
            ThemeId::FrostedClear => "Frosted Clear",
            ThemeId::AmberGlass => "Amber Glass",
            ThemeId::MidnightBlue => "Midnight Blue",
            ThemeId::Graphite => "Graphite",
            ThemeId::ArcticWhite => "Arctic White",
            ThemeId::SmokyGlass => "Smoky Glass",
            ThemeId::CrimsonGlass => "Crimson Glass",
            ThemeId::MinimalTransparent => "Minimal Transparent",
        }
    }

    pub fn theme(self) -> Theme {
        const WHITE_TEXT: [f32; 4] = [1.0, 1.0, 1.0, 0.92];
        let t = |tint, border, highlight, text, radius_dip, shadow_alpha, blur| Theme {
            tint,
            border,
            highlight,
            text,
            radius_dip,
            shadow_alpha,
            blur,
        };
        match self {
            // Exactly the look GlassGrid had before themes existed.
            ThemeId::ObsidianGlass => t(
                [0.08, 0.08, 0.10, 0.42],
                [1.0, 1.0, 1.0, 0.16],
                [1.0, 1.0, 1.0, 0.10],
                WHITE_TEXT,
                12.0,
                0.05,
                true,
            ),
            ThemeId::FrostedClear => t(
                [0.92, 0.94, 0.97, 0.38],
                [1.0, 1.0, 1.0, 0.45],
                [1.0, 1.0, 1.0, 0.35],
                [0.08, 0.09, 0.11, 0.92],
                14.0,
                0.06,
                true,
            ),
            ThemeId::AmberGlass => t(
                [0.36, 0.20, 0.04, 0.48],
                [1.0, 0.78, 0.40, 0.35],
                [1.0, 0.85, 0.55, 0.18],
                [1.0, 0.95, 0.85, 0.95],
                12.0,
                0.06,
                true,
            ),
            ThemeId::MidnightBlue => t(
                [0.04, 0.08, 0.22, 0.55],
                [0.45, 0.60, 1.0, 0.30],
                [0.60, 0.75, 1.0, 0.14],
                [0.90, 0.94, 1.0, 0.95],
                12.0,
                0.06,
                true,
            ),
            ThemeId::Graphite => t(
                [0.20, 0.21, 0.23, 0.70],
                [1.0, 1.0, 1.0, 0.10],
                [1.0, 1.0, 1.0, 0.06],
                [1.0, 1.0, 1.0, 0.90],
                6.0,
                0.08,
                true,
            ),
            ThemeId::ArcticWhite => t(
                [0.97, 0.98, 1.0, 0.72],
                [0.75, 0.80, 0.88, 0.60],
                [1.0, 1.0, 1.0, 0.60],
                [0.10, 0.12, 0.16, 0.95],
                12.0,
                0.07,
                true,
            ),
            ThemeId::SmokyGlass => t(
                [0.14, 0.14, 0.14, 0.30],
                [1.0, 1.0, 1.0, 0.12],
                [1.0, 1.0, 1.0, 0.08],
                WHITE_TEXT,
                16.0,
                0.05,
                true,
            ),
            ThemeId::CrimsonGlass => t(
                [0.30, 0.03, 0.07, 0.50],
                [1.0, 0.45, 0.50, 0.32],
                [1.0, 0.60, 0.65, 0.15],
                [1.0, 0.93, 0.94, 0.95],
                12.0,
                0.06,
                true,
            ),
            // No wallpaper blur at all: just a faint tint and a hairline border.
            ThemeId::MinimalTransparent => t(
                [0.0, 0.0, 0.0, 0.10],
                [1.0, 1.0, 1.0, 0.10],
                [1.0, 1.0, 1.0, 0.05],
                [1.0, 1.0, 1.0, 0.95],
                8.0,
                0.0,
                false,
            ),
        }
    }
}

/// Relative luminance of an RGB colour (Rec. 709 weights; alpha ignored).
pub fn luminance(c: [f32; 4]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsidian_is_todays_look() {
        let t = ThemeId::ObsidianGlass.theme();
        assert_eq!(t.tint, [0.08, 0.08, 0.10, 0.42]);
        assert_eq!(t.border, [1.0, 1.0, 1.0, 0.16]);
        assert_eq!(t.highlight, [1.0, 1.0, 1.0, 0.10]);
        assert_eq!(t.text, [1.0, 1.0, 1.0, 0.92]);
        assert_eq!(t.radius_dip, 12.0);
        assert_eq!(t.shadow_alpha, 0.05);
        assert!(t.blur);
        assert_eq!(ThemeId::default(), ThemeId::ObsidianGlass);
    }

    #[test]
    fn all_nine_distinct_named_and_round_trip() {
        assert_eq!(ThemeId::ALL.len(), 9);
        let mut names: Vec<_> = ThemeId::ALL.iter().map(|t| t.name()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 9);
        for id in ThemeId::ALL {
            assert!(!id.name().is_empty());
            let s = serde_json::to_string(&id).unwrap();
            assert_eq!(serde_json::from_str::<ThemeId>(&s).unwrap(), id);
        }
        assert_eq!(
            serde_json::to_string(&ThemeId::MinimalTransparent).unwrap(),
            "\"minimal-transparent\""
        );
        assert_eq!(ThemeId::ArcticWhite.name(), "Arctic White");
        assert_eq!(ThemeId::ObsidianGlass.name(), "Obsidian Glass");
    }

    #[test]
    fn all_themes_look_different() {
        for (i, a) in ThemeId::ALL.iter().enumerate() {
            for b in &ThemeId::ALL[i + 1..] {
                assert_ne!(a.theme(), b.theme(), "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn light_tints_get_dark_text() {
        for id in ThemeId::ALL {
            let t = id.theme();
            if luminance(t.tint) > 0.5 && t.tint[3] >= 0.3 {
                assert!(luminance(t.text) < 0.25, "{id:?}");
            }
        }
        assert!(luminance(ThemeId::ArcticWhite.theme().text) < 0.25);
        assert!(luminance(ThemeId::FrostedClear.theme().text) < 0.25);
    }

    #[test]
    fn minimal_transparent_has_no_blur_and_faint_tint() {
        let t = ThemeId::MinimalTransparent.theme();
        assert!(!t.blur);
        assert!(t.tint[3] <= 0.15);
    }
}

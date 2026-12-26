//! Which glass background source a container actually gets.

/// Background source for container glass. Names match the honest labels shown to users.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlurKind {
    /// Blurred copy of the monitor's wallpaper (default).
    Wallpaper,
    /// DWM system acrylic backdrop (only where verified to work).
    Acrylic,
    /// Tint only — no blur.
    None,
}

/// Resolve the requested source against what is available right now.
pub fn choose_blur_source(requested: BlurKind, wallpaper_available: bool) -> BlurKind {
    match requested {
        BlurKind::Wallpaper if !wallpaper_available => BlurKind::None,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blur_source_falls_back_when_no_wallpaper() {
        assert_eq!(
            choose_blur_source(BlurKind::Wallpaper, false),
            BlurKind::None
        );
    }
    #[test]
    fn blur_source_keeps_wallpaper() {
        assert_eq!(
            choose_blur_source(BlurKind::Wallpaper, true),
            BlurKind::Wallpaper
        );
        assert_eq!(choose_blur_source(BlurKind::None, true), BlurKind::None);
        assert_eq!(
            choose_blur_source(BlurKind::Acrylic, false),
            BlurKind::Acrylic
        );
    }
}

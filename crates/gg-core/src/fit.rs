//! Where Windows draws the wallpaper image on a monitor, per fit mode.
use crate::geom::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallpaperFit {
    Fill,
    Fit,
    Stretch,
    Tile,
    Center,
    /// Callers pass the virtual-screen rect as `mon`; behaves like `Fill` against it.
    Span,
}

/// Destination rect of the wallpaper image in the same coordinate space as `mon`.
/// For `Tile` it returns the first tile at the monitor origin (callers repeat it).
pub fn wallpaper_dest(img_w: u32, img_h: u32, mon: Rect, fit: WallpaperFit) -> Rect {
    if img_w == 0 || img_h == 0 {
        return mon;
    }
    let (iw, ih) = (img_w as i64, img_h as i64);
    let (mw, mh) = (mon.w as i64, mon.h as i64);
    let centered = |w: i64, h: i64| {
        Rect::new(
            mon.x + ((mw - w) / 2) as i32,
            mon.y + ((mh - h) / 2) as i32,
            w as i32,
            h as i32,
        )
    };
    match fit {
        WallpaperFit::Stretch => mon,
        WallpaperFit::Tile => Rect::new(mon.x, mon.y, img_w as i32, img_h as i32),
        WallpaperFit::Center => centered(iw, ih),
        WallpaperFit::Fill | WallpaperFit::Span | WallpaperFit::Fit => {
            // Compare aspect ratios with integer cross-multiplication (no float rounding drift).
            let wider = iw * mh > mw * ih;
            let cover = !matches!(fit, WallpaperFit::Fit);
            if wider == cover {
                centered(iw * mh / ih, mh) // scale to monitor height
            } else {
                centered(mw, ih * mw / iw) // scale to monitor width
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MON: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn fill_covers_monitor() {
        assert_eq!(
            wallpaper_dest(1000, 500, MON, WallpaperFit::Fill),
            Rect::new(-120, 0, 2160, 1080)
        );
    }
    #[test]
    fn fit_letterboxes() {
        assert_eq!(
            wallpaper_dest(1000, 500, MON, WallpaperFit::Fit),
            Rect::new(0, 60, 1920, 960)
        );
    }
    #[test]
    fn center_native() {
        assert_eq!(
            wallpaper_dest(1000, 500, MON, WallpaperFit::Center),
            Rect::new(460, 290, 1000, 500)
        );
    }
    #[test]
    fn stretch_and_tile() {
        assert_eq!(wallpaper_dest(1000, 500, MON, WallpaperFit::Stretch), MON);
        assert_eq!(
            wallpaper_dest(1000, 500, MON, WallpaperFit::Tile),
            Rect::new(0, 0, 1000, 500)
        );
    }
    #[test]
    fn offset_monitor_and_zero_image() {
        let m = Rect::new(1920, -200, 2560, 1440);
        assert_eq!(wallpaper_dest(2560, 1440, m, WallpaperFit::Fill), m);
        assert_eq!(wallpaper_dest(0, 0, m, WallpaperFit::Fill), m);
    }
}

//! Rectangles, grid snapping and keeping containers reachable on screen.
//! All values are physical pixels; callers scale DIP values by the monitor DPI first.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub const fn right(&self) -> i32 {
        self.x + self.w
    }
    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }
    /// Overlapping region, or `None` when the rectangles do not overlap.
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        (r > x && b > y).then(|| Rect::new(x, y, r - x, b - y))
    }
}

/// Describes the icon grid inside a container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSpec {
    pub cell_w: i32,
    pub cell_h: i32,
    /// Inner padding on every side of the content area.
    pub padding: i32,
    /// Height of the title bar (0 when hidden).
    pub title_h: i32,
}

impl GridSpec {
    /// Smallest container size: one cell plus padding and title.
    pub fn min_size(&self) -> (i32, i32) {
        (
            self.cell_w + 2 * self.padding,
            self.cell_h + 2 * self.padding + self.title_h,
        )
    }

    fn chrome(&self) -> (i32, i32) {
        (2 * self.padding, 2 * self.padding + self.title_h)
    }
}

fn round_div(n: i32, d: i32) -> i32 {
    (n + d / 2).div_euclid(d)
}

/// Snap a requested container size. With `snap`, the content area becomes a whole number
/// of cells (nearest); without it the size is kept. The result is never below `min_size`.
pub fn snap_size(w: i32, h: i32, spec: &GridSpec, snap: bool) -> (i32, i32) {
    let (min_w, min_h) = spec.min_size();
    if !snap {
        return (w.max(min_w), h.max(min_h));
    }
    let (cw, ch) = spec.chrome();
    let cols = round_div(w - cw, spec.cell_w.max(1)).max(1);
    let rows = round_div(h - ch, spec.cell_h.max(1)).max(1);
    (cw + cols * spec.cell_w, ch + rows * spec.cell_h)
}

/// Number of (columns, rows) of whole cells that fit in a container of this size; at least 1×1.
pub fn grid_dims(w: i32, h: i32, spec: &GridSpec) -> (u32, u32) {
    let (cw, ch) = spec.chrome();
    let cols = ((w - cw) / spec.cell_w.max(1)).max(1);
    let rows = ((h - ch) / spec.cell_h.max(1)).max(1);
    (cols as u32, rows as u32)
}

/// Ensure the container's top `grab_h` strip (its title / drag handle) stays reachable.
/// If no work area shows at least `grab_h` pixels of that strip's width, the rect is moved
/// fully inside the nearest work area (size kept, shrunk only if larger than the area).
pub fn clamp_to_work_areas(r: Rect, areas: &[Rect], grab_h: i32) -> Rect {
    if areas.is_empty() {
        return r;
    }
    let strip = Rect::new(r.x, r.y, r.w, grab_h.max(1));
    let reachable = areas
        .iter()
        .filter_map(|a| strip.intersect(a))
        .any(|i| i.w >= grab_h.min(r.w) && i.h >= strip.h.min(grab_h));
    if reachable {
        return r;
    }
    let dist = |a: &Rect| {
        let cx = (r.x + r.w / 2).clamp(a.x, a.right());
        let cy = (r.y + r.h / 2).clamp(a.y, a.bottom());
        let dx = (cx - (r.x + r.w / 2)) as i64;
        let dy = (cy - (r.y + r.h / 2)) as i64;
        dx * dx + dy * dy
    };
    let a = areas
        .iter()
        .min_by_key(|a| dist(a))
        .copied()
        .unwrap_or(areas[0]);
    let w = r.w.min(a.w);
    let h = r.h.min(a.h);
    let x = r.x.clamp(a.x, a.right() - w);
    let y = r.y.clamp(a.y, a.bottom() - h);
    Rect::new(x, y, w, h)
}

/// Icon-only containers: the box height decides the icon size so that this many rows fit.
pub const AUTO_ROWS: u32 = 5;
pub const ICON_MIN_DIP: u32 = 24;
pub const ICON_MAX_DIP: u32 = 128;
/// Icon sizes come in steps of this many DIP (fewer distinct renders; no 1-px jitter).
pub const ICON_STEP_DIP: u32 = 4;
/// A cell is the icon plus a gap of 30 % of the icon.
const CELL_PER_ICON: f32 = 1.3;

/// Edge of one square cell (DIP) for an icon size.
pub fn cell_for_icon(icon_dip: u32) -> f32 {
    icon_dip as f32 * CELL_PER_ICON
}

/// Icon size (DIP) for a content-area height (DIP): 5 rows fit, rounded to a multiple of
/// `ICON_STEP_DIP`, clamped to `ICON_MIN_DIP..=ICON_MAX_DIP`.
pub fn icon_for_height(content_h_dip: f32) -> u32 {
    let raw = content_h_dip.max(0.0) / AUTO_ROWS as f32 / CELL_PER_ICON;
    let step = ICON_STEP_DIP as f32;
    let rounded = ((raw / step).round() * step) as u32;
    rounded.clamp(ICON_MIN_DIP, ICON_MAX_DIP)
}

/// Whole columns of cells that fit in a content width (DIP); at least 1.
pub fn columns_for(content_w_dip: f32, icon_dip: u32) -> u32 {
    ((content_w_dip.max(0.0) / cell_for_icon(icon_dip)).floor() as u32).max(1)
}

/// Pixel cell edge for an icon size at a display scale (the grid draws with this).
/// Fixed icon size of the Apps box: 42 px at 125 % scaling.
pub const APPS_ICON_DIP: f32 = 33.6;

/// Cell (w, h) in DIP for an icon with its name underneath, sized like the desktop's.
pub fn labelled_cell(icon_dip: f32) -> (f32, f32) {
    (icon_dip * 2.25, icon_dip + 40.0)
}

pub fn cell_px(icon_dip: u32, scale: f32) -> i32 {
    (cell_for_icon(icon_dip) * scale).round() as i32
}

/// Icon size for a content height in *pixels*: like `icon_for_height`, then stepped down until
/// 5 rows of whole-pixel cells really fit (rounding up could otherwise clip the 5th row).
pub fn icon_for_height_px(content_h: i32, scale: f32) -> u32 {
    let scale = scale.max(0.01);
    let mut icon = icon_for_height(content_h as f32 / scale);
    while icon > ICON_MIN_DIP && AUTO_ROWS as i32 * cell_px(icon, scale) > content_h {
        icon -= ICON_STEP_DIP;
    }
    icon.max(ICON_MIN_DIP)
}

/// Snap a content area (px) to exactly 5 rows and a whole number of columns of pixel cells.
pub fn snap_auto_size_px(content_w: i32, content_h: i32, scale: f32) -> (i32, i32) {
    let scale = scale.max(0.01);
    let cell = cell_px(icon_for_height_px(content_h, scale), scale).max(1);
    let cols = ((content_w as f32 / cell as f32).round() as i32).max(1);
    (cols * cell, AUTO_ROWS as i32 * cell)
}

/// Snap a content area (DIP) so it holds exactly 5 rows at its icon size and a whole number
/// of columns (nearest, at least 1).
pub fn snap_auto_size(content_w_dip: f32, content_h_dip: f32) -> (f32, f32) {
    let cell = cell_for_icon(icon_for_height(content_h_dip));
    let cols = (content_w_dip.max(0.0) / cell).round().max(1.0);
    (cols * cell, AUTO_ROWS as f32 * cell)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_for_todays_box_is_28() {
        assert_eq!(icon_for_height(181.6), 28);
    }
    #[test]
    fn icon_rounds_to_multiple_of_4() {
        assert_eq!(icon_for_height(300.0), 48); // 46.15 → 48
    }
    #[test]
    fn icon_clamps() {
        assert_eq!(icon_for_height(50.0), 24);
        assert_eq!(icon_for_height(5000.0), 128);
    }
    #[test]
    fn columns_for_todays_box() {
        assert_eq!(columns_for(320.8, 28), 8);
        assert_eq!(columns_for(10.0, 28), 1);
    }
    #[test]
    fn snap_auto_size_tidies_both_axes() {
        let (w, h) = snap_auto_size(330.0, 181.6);
        assert!((h - 182.0).abs() < 0.01, "{h}"); // 5 × 36.4
        assert!((w - 327.6).abs() < 0.01, "{w}"); // 9 × 36.4
    }
    #[test]
    fn icon_px_steps_down_until_five_rows_fit() {
        // 150 %: 272 px content → 28 by DIP, but 5 × cell_px(28) = 275 > 272 → 24 (5 × 47 = 235).
        assert_eq!(icon_for_height_px(272, 1.5), 24);
        // The user's 446×312 box at 125 %: 226 px content, 5 × 45 = 225 fits → stays 28.
        assert_eq!(icon_for_height_px(226, 1.25), 28);
        assert_eq!(snap_auto_size_px(410, 226, 1.25).1, 5 * 45);
        // Never below the minimum, even when nothing fits.
        assert_eq!(icon_for_height_px(10, 1.0), ICON_MIN_DIP);
    }
    #[test]
    fn snap_px_holds_whole_pixel_cells() {
        // 125 %: icon 36 → cell 46.8 DIP → 59 px. The snapped size must hold exactly 7 of the
        // *pixel* cells the grid draws with (a DIP-based snap gave 410 px → only 6 columns).
        // (293 px would no longer hold 5 rows of 59 px; the snap then picks icon 32 instead.)
        let (w, h) = snap_auto_size_px(410, 295, 1.25);
        assert_eq!((w, h), (7 * 59, 5 * 59));
    }
    #[test]
    fn snap_auto_size_minimum_is_one_column_five_rows_of_24() {
        let (w, h) = snap_auto_size(1.0, 1.0);
        assert!(
            (w - 31.2).abs() < 0.01 && (h - 156.0).abs() < 0.01,
            "{w}x{h}"
        );
    }

    const S: GridSpec = GridSpec {
        cell_w: 80,
        cell_h: 90,
        padding: 8,
        title_h: 28,
    };

    #[test]
    fn snap_size_rounds_to_cells() {
        assert_eq!(
            snap_size(250, 300, &S, true),
            (16 + 80 * 3, 28 + 16 + 90 * 3)
        );
    }

    #[test]
    fn snap_size_never_below_min() {
        assert_eq!(snap_size(1, 1, &S, true), S.min_size());
        assert_eq!(snap_size(1, 1, &S, false), S.min_size());
        assert_eq!(snap_size(-500, -500, &S, true), S.min_size());
    }

    #[test]
    fn freeform_keeps_size() {
        assert_eq!(snap_size(333, 444, &S, false), (333, 444));
    }

    #[test]
    fn grid_dims_basic() {
        assert_eq!(grid_dims(16 + 80 * 4 + 10, 28 + 16 + 90 * 2, &S), (4, 2));
        assert_eq!(grid_dims(5, 5, &S), (1, 1));
    }

    #[test]
    fn clamp_to_work_areas_offscreen_moves_back() {
        let area = Rect::new(0, 0, 1920, 1040);
        let r = clamp_to_work_areas(Rect::new(5000, 300, 400, 300), &[area], 28);
        assert!(
            r.x >= 0 && r.right() <= 1920 && r.y >= 0 && r.bottom() <= 1040,
            "{r:?}"
        );
        assert_eq!((r.w, r.h), (400, 300));
        // Above the top edge: title hidden even though the body is visible.
        let r = clamp_to_work_areas(Rect::new(100, -200, 400, 300), &[area], 28);
        assert_eq!(r.y, 0);
    }

    #[test]
    fn clamp_to_work_areas_visible_untouched() {
        let areas = [Rect::new(0, 0, 1920, 1040), Rect::new(1920, 0, 2560, 1400)];
        let r = Rect::new(1800, 100, 400, 300); // straddles both monitors
        assert_eq!(clamp_to_work_areas(r, &areas, 28), r);
    }

    #[test]
    fn clamp_shrinks_oversized() {
        let area = Rect::new(0, 0, 800, 600);
        let r = clamp_to_work_areas(Rect::new(-2000, 0, 1000, 900), &[area], 28);
        assert_eq!(r, Rect::new(0, 0, 800, 600));
    }

    #[test]
    fn labelled_cell_at_apps_size() {
        let (w, h) = labelled_cell(APPS_ICON_DIP);
        assert!(
            (w - 75.6).abs() < 0.01 && (h - 73.6).abs() < 0.01,
            "{w} {h}"
        );
    }
}

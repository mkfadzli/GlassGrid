//! Platform-independent GlassGrid logic: geometry, grid layout, wallpaper fit.
pub mod blur;
pub mod fit;
pub mod geom;

pub use blur::{choose_blur_source, BlurKind};
pub use fit::{wallpaper_dest, WallpaperFit};
pub use geom::{clamp_to_work_areas, grid_dims, snap_size, GridSpec, Rect};

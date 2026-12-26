//! Platform-independent GlassGrid logic: geometry, grid layout, wallpaper fit.
pub mod blur;
pub mod config;
pub mod fit;
pub mod geom;
pub mod icon_cache;
pub mod items;
pub mod layout;
pub mod store;

pub use blur::{choose_blur_source, BlurKind};
pub use config::{
    parse_config, to_json, Config, ConfigError, ContainerCfg, HostMode, Prefs, RendererMode,
    SCHEMA_VERSION,
};
pub use fit::{wallpaper_dest, WallpaperFit};
pub use geom::{clamp_to_work_areas, grid_dims, snap_size, GridSpec, Rect};
pub use items::{
    add_targets, choose_drop_effect, fnv1a64, runas_eligible, DropChoice, ItemRef, ItemTarget,
};
pub use layout::{clamp_scroll, move_within, ItemGrid};
pub use store::{backup_now, backups_to_keep, load, save_atomic, Loaded};

//! Platform-independent GlassGrid logic: geometry, grid layout, wallpaper fit.
pub mod blur;
pub mod classify;
pub mod config;
pub mod fit;
pub mod folder;
pub mod folderops;
pub mod geom;
pub mod icon_cache;
pub mod items;
pub mod layout;
pub mod selection;
pub mod store;
pub mod theme;
pub mod update;

pub use blur::{choose_blur_source, BlurKind};
pub use classify::{is_app_shortcut, on_clash, Clash, LinkInfo};
pub use config::{
    parse_config, to_json, Config, ConfigError, ContainerCfg, ContainerKind, HostMode, Prefs,
    RendererMode, SCHEMA_VERSION,
};
pub use fit::{wallpaper_dest, WallpaperFit};
pub use folderops::{
    apps_folder, box_folders, file_drop_effect, groups_showing, has_live_icon, links_into,
    renamed_path, shortcut_name, with_exceptions, FileDrop,
};
pub use geom::{
    cell_for_icon, cell_px, clamp_to_work_areas, columns_for, grid_dims, icon_for_height,
    icon_for_height_px, labelled_cell, snap_auto_size, snap_auto_size_px, snap_size, GridSpec,
    Rect, APPS_ICON_DIP, AUTO_ROWS, ICON_MAX_DIP, ICON_MIN_DIP, ICON_STEP_DIP,
};
pub use items::{
    add_targets, choose_drop_effect, fnv1a64, runas_eligible, DropChoice, ItemRef, ItemTarget,
};
pub use layout::{clamp_scroll, move_many, move_within, ItemGrid};
pub use selection::{Arrow, Selection};
pub use store::{backup_now, backups_to_keep, load, save_atomic, Loaded};
pub use theme::{luminance, Theme, ThemeId};

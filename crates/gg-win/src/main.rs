//! GlassGrid — glass desktop containers for Windows 11.
#![windows_subsystem = "windows"]

mod app;
mod container;
mod desktop;
mod dialog;
mod dnd;
mod drag;
mod folderbox;
mod folderui;
mod icons;
mod interact;
mod items;
mod launch;
mod logger;
mod manage;
mod menu;
mod mover;
mod moves;
mod probe;
mod render;
mod shellops;
mod startup;
mod store;
mod tooltip;
mod tray;
mod update;
mod util;
mod wallpaper;

fn main() {
    let start = std::time::Instant::now();
    logger::init(start);
    // Window procedures run inside extern "system" frames; a panic there aborts the process.
    // Make sure the reason reaches the log first.
    std::panic::set_hook(Box::new(|info| {
        log::error!("panic: {info}");
        log::logger().flush();
    }));
    let opts = app::Cli::parse(std::env::args().skip(1));
    log::info!("GlassGrid {} starting: {opts:?}", env!("CARGO_PKG_VERSION"));
    if let Err(e) = app::run(opts, start) {
        log::error!("fatal: {e}");
        std::process::exit(1);
    }
}

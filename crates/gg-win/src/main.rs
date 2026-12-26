//! GlassGrid — glass desktop containers for Windows 11.
#![windows_subsystem = "windows"]

mod app;
mod container;
mod desktop;
mod logger;
mod probe;
mod render;
mod startup;
mod tray;
mod util;
mod wallpaper;

fn main() {
    let start = std::time::Instant::now();
    logger::init(start);
    let opts = app::Options::parse(std::env::args().skip(1));
    log::info!("GlassGrid {} starting: {opts:?}", env!("CARGO_PKG_VERSION"));
    if let Err(e) = app::run(opts, start) {
        log::error!("fatal: {e}");
        std::process::exit(1);
    }
}

//! Application state, the hidden owner window, and the message loop.
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gg_core::{BlurKind, Config, ContainerCfg, HostMode, Rect, RendererMode};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::container::{self, ContainerSpec};
use crate::desktop::{self, DesktopWindows, HostKind};
use crate::render::{Gpu, Renderer};
use crate::store::{self, Paths, Persist};
use crate::wallpaper::BlurCache;
use crate::{manage, probe, startup, tray, util};

const MAIN_CLASS: windows::core::PCWSTR = w!("GlassGridMain");
const WM_APP_SECOND_INSTANCE: u32 = WM_APP + 2;
pub const WM_APP_DEVICE_LOST: u32 = WM_APP + 3;
const SPI_SETDESKWALLPAPER_ID: usize = 0x0014;
/// Explorer finishes re-ordering after it reports the desktop as foreground (Win+D), so
/// containers are re-placed again shortly after. One-shot timers: nothing runs while idle.
const RESURFACE_TIMERS: [(usize, u32); 2] = [(1, 80), (2, 300)];

/// Command-line flags. `None` means "use the saved preference".
#[derive(Debug, Clone, Default)]
pub struct Cli {
    pub host: Option<HostKind>,
    pub blur: Option<BlurKind>,
    pub renderer: Option<Renderer>,
    /// `--containers=N`: demo/benchmark layout; the saved layout is neither read nor written.
    pub demo_containers: Option<u32>,
    pub probe_acrylic: bool,
    /// `--after-update=PID`: started by an update; wait for the old process to exit first.
    pub after_update: Option<u32>,
}

impl Cli {
    pub fn parse(args: impl Iterator<Item = String>) -> Self {
        let mut o = Self::default();
        for a in args {
            match a.split_once('=') {
                Some(("--host", "attached")) => o.host = Some(HostKind::Attached),
                Some(("--host", _)) => o.host = Some(HostKind::Bottom),
                Some(("--blur", "none")) => o.blur = Some(BlurKind::None),
                Some(("--blur", "acrylic")) => {
                    // Phase 1 finding: DWM acrylic is not rendered on never-active windows.
                    log::warn!(
                        "--blur=acrylic is unsupported for containers; using wallpaper blur"
                    );
                    o.blur = Some(BlurKind::Wallpaper);
                }
                Some(("--blur", _)) => o.blur = Some(BlurKind::Wallpaper),
                Some(("--containers", n)) => {
                    o.demo_containers = Some(n.parse().unwrap_or(3).clamp(1, 64))
                }
                None if a == "--probe-acrylic" => o.probe_acrylic = true,
                Some(("--after-update", pid)) => o.after_update = pid.parse().ok(),
                Some(("--renderer", "gpu")) => o.renderer = Some(Renderer::Gpu),
                Some(("--renderer", _)) => o.renderer = Some(Renderer::Software),
                _ => log::warn!("ignoring unknown argument {a:?}"),
            }
        }
        o
    }
}

/// Effective settings for this session: command line over saved preferences.
#[derive(Debug, Clone)]
pub struct Options {
    pub host: HostKind,
    pub blur: BlurKind,
    pub renderer: Renderer,
    pub probe_acrylic: bool,
}

impl Options {
    fn resolve(cli: &Cli, prefs: &gg_core::Prefs) -> Self {
        let host = match prefs.host {
            HostMode::Standard => HostKind::Bottom,
            HostMode::Attached => HostKind::Attached,
        };
        let blur = match prefs.blur {
            BlurKind::Acrylic => BlurKind::Wallpaper,
            b => b,
        };
        let renderer = match prefs.renderer {
            RendererMode::Software => Renderer::Software,
            RendererMode::Gpu => Renderer::Gpu,
        };
        Self {
            host: cli.host.unwrap_or(host),
            blur: cli.blur.unwrap_or(blur),
            renderer: cli.renderer.unwrap_or(renderer),
            probe_acrylic: cli.probe_acrylic,
        }
    }
}

pub struct App {
    pub opts: Options,
    gpu: RefCell<Rc<Gpu>>,
    pub blur: RefCell<BlurCache>,
    pub blur_kind: Cell<BlurKind>,
    pub host: Cell<HostKind>,
    pub desktop: Cell<Option<DesktopWindows>>,
    /// Runtime window state per container (ids match `config.containers`).
    pub containers: RefCell<Vec<ContainerSpec>>,
    /// The layout: single source of truth for titles, rects and items.
    pub config: RefCell<Config>,
    pub persist: Persist,
    pub paths: Paths,
    pub dirty: Cell<bool>,
    /// Shell display names by item id (filled on drop and by the icon worker).
    pub names: RefCell<std::collections::HashMap<u64, String>>,
    /// Icon worker (started once the main window exists) and its results.
    pub icons: OnceCell<crate::icons::Icons>,
    pub icon_state: RefCell<crate::icons::IconState>,
    pub main: Cell<HWND>,
    pub start: Instant,
    pub first_frame_logged: Cell<bool>,
    taskbar_created: u32,
}

thread_local! {
    static APP: OnceCell<Rc<App>> = const { OnceCell::new() };
}

/// The application, once initialized (UI thread only).
pub fn app() -> Option<Rc<App>> {
    APP.with(|a| a.get().cloned())
}

impl App {
    pub fn is_ours(&self, hwnd: HWND) -> bool {
        hwnd == self.main.get()
            || self
                .containers
                .borrow()
                .iter()
                .any(|c| c.hwnd == Some(hwnd))
    }

    pub fn container_hwnds(&self) -> Vec<HWND> {
        self.containers
            .borrow()
            .iter()
            .filter_map(|c| c.hwnd)
            .collect()
    }

    /// Where bottom-mode containers belong in z-order right now.
    pub fn gpu(&self) -> Rc<Gpu> {
        self.gpu.borrow().clone()
    }

    /// Where standard-host containers belong: directly above the desktop window. When the
    /// desktop is not (yet) known — early logon, Explorer restarting — returns `HWND_BOTTOM`,
    /// never the top, so containers can't cover apps.
    pub fn bottom_insert_after(&self) -> HWND {
        let valid = self.desktop.get().filter(|d| desktop::is_alive(d.root));
        let desk = match valid {
            Some(d) => Some(d),
            None => {
                let d = desktop::find_desktop();
                self.desktop.set(d);
                d
            }
        };
        match desk {
            Some(d) => {
                desktop::insert_after_for_bottom(&d, |h| self.is_ours(h)).unwrap_or(HWND_TOP)
            }
            None => HWND_BOTTOM,
        }
    }

    pub fn host_label(&self) -> &'static str {
        match self.host.get() {
            HostKind::Bottom => "standard (above desktop)",
            HostKind::Attached => "experimental (attached to desktop)",
        }
    }

    pub fn rebuild_blur(&self) {
        if self.opts.blur != BlurKind::Wallpaper {
            return;
        }
        let t = Instant::now();
        // Bind first: a RefMut in the match scrutinee lives for the whole match (edition 2021).
        let rebuilt = self.blur.borrow_mut().rebuild(&self.gpu());
        let available = match rebuilt {
            Ok(n) => n > 0 || !self.blur.borrow().is_empty(),
            Err(e) => {
                log::warn!("wallpaper blur unavailable: {e}");
                false
            }
        };
        self.blur_kind
            .set(gg_core::choose_blur_source(self.opts.blur, available));
        // Release D2D's cached intermediates (decoder output, effect buffers) used while building.
        // SAFETY: valid device; 0 = release everything not in use.
        unsafe { self.gpu().d2d.ClearResources(0) };
        log::info!(
            "blur source={:?} rebuild_ms={}",
            self.blur_kind.get(),
            t.elapsed().as_millis()
        );
    }

    /// Resolve the desktop windows and pick the effective host (falls back to Bottom).
    fn resolve_host(&self) {
        let forced_fail = std::env::var_os("GG_FORCE_ATTACH_FAIL").is_some();
        let desk = desktop::find_desktop();
        self.desktop.set(desk);
        let host = match (self.opts.host, desk) {
            (HostKind::Attached, Some(d)) if !forced_fail => {
                log::info!(
                    "attached host: defview={:?} icons_parent class={} root class={}",
                    d.defview.0,
                    util::class_name(d.icons_parent),
                    util::class_name(d.root)
                );
                HostKind::Attached
            }
            (HostKind::Attached, _) => {
                log::warn!("attached host unavailable (desktop found={}, forced_fail={forced_fail}), falling back to standard", desk.is_some());
                HostKind::Bottom
            }
            (HostKind::Bottom, _) => HostKind::Bottom,
        };
        if desk.is_none() {
            log::warn!("desktop window not found; containers float at bottom of z-order");
        }
        self.host.set(host);
    }

    fn replace_bottom(&self) -> HWND {
        let after = self.bottom_insert_after();
        for h in self.container_hwnds() {
            desktop::place_above_desktop(h, after);
        }
        after
    }

    fn on_foreground(&self, fg: HWND) {
        if self.host.get() != HostKind::Bottom || self.is_ours(fg) {
            return;
        }
        let class = util::class_name(fg);
        let t = Instant::now();
        let after = self.replace_bottom();
        // Explorer re-orders the desktop window *after* the foreground event, both entering and
        // leaving Show Desktop, so settle again shortly after every foreground change.
        for (id, ms) in RESURFACE_TIMERS {
            // SAFETY: one-shot timers on our own window, killed in WM_TIMER.
            unsafe { SetTimer(Some(self.main.get()), id, ms, None) };
        }
        if desktop::is_desktop_class(&class) {
            let d = self.desktop.get();
            log::info!(
                "desktop foreground ({class} {:?}); root={:?} after={:?} ({}) re-placed in {} us",
                fg.0,
                d.map(|d| d.root.0),
                after.0,
                util::class_name(after),
                t.elapsed().as_micros()
            );
        }
    }

    fn on_explorer_restart(&self) {
        log::info!("Explorer restarted (TaskbarCreated)");
        tray::add(self.main.get());
        self.resolve_host();
        self.rebuild_blur(); // IDesktopWallpaper is served by Explorer
        container::recreate_lost(self);
        if self.host.get() == HostKind::Bottom {
            self.replace_bottom();
        }
        container::invalidate_all(self);
    }

    /// Recreate every GPU object after device loss (driver update, TDR, GPU switch).
    fn recover_device(&self) {
        match Gpu::new(self.opts.renderer) {
            Ok(g) => {
                log::warn!("GPU device lost; recreated");
                *self.gpu.borrow_mut() = Rc::new(g);
                // Bitmaps belong to the old device: drop them and ask again (disk cache hits).
                self.icon_state.borrow_mut().forget_bitmaps();
                for h in self.container_hwnds() {
                    container::reset_render(h);
                }
                self.rebuild_blur();
                container::invalidate_all(self);
            }
            Err(e) => log::error!("GPU device lost and could not be recreated: {e}"),
        }
    }

    fn on_display_change(&self) {
        self.rebuild_blur();
        container::clamp_all(self);
        container::invalidate_all(self);
    }
}

unsafe extern "system" fn foreground_hook(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if let Some(a) = app() {
        a.on_foreground(hwnd);
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = app() else {
        // SAFETY: default handling before the app exists.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    match msg {
        tray::WM_APP_TRAY => {
            let ev = (lp.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                let auto_move = a.config.borrow().prefs.auto_move;
                match tray::show_menu(hwnd, startup::is_enabled(), auto_move, a.host_label()) {
                    Ok(tray::CMD_AUTO_MOVE) => {
                        a.config.borrow_mut().prefs.auto_move = !auto_move;
                        a.mark_dirty();
                        log::info!("move new app shortcuts into Apps = {}", !auto_move);
                        crate::mover::sweep(&a);
                    }
                    Ok(tray::CMD_PUT_BACK) => {
                        let n = crate::mover::put_back(&a);
                        tray::notify(
                            hwnd,
                            "GlassGrid",
                            &format!("Put {n} app shortcuts back on the desktop. Moving new ones is off."),
                        );
                    }
                    Ok(tray::CMD_UPDATE) => {
                        if crate::update::check(hwnd) {
                            tray::notify(hwnd, "GlassGrid", "Checking for a new version…");
                        }
                    }
                    Ok(tray::CMD_NEW_CONTAINER) => {
                        a.new_container();
                    }
                    Ok(tray::CMD_STARTUP) => {
                        let on = !startup::is_enabled();
                        match startup::set_enabled(on) {
                            Ok(()) => log::info!("start with Windows = {on}"),
                            Err(e) => log::error!("failed to change startup setting: {e}"),
                        }
                    }
                    // SAFETY: our own window.
                    Ok(tray::CMD_EXIT) => unsafe {
                        let _ = DestroyWindow(hwnd);
                    },
                    Ok(_) => {}
                    Err(e) => log::error!("tray menu failed: {e}"),
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == crate::mover::TIMER_SETTLE => {
            // SAFETY: our own one-shot timer.
            let _ = unsafe { KillTimer(Some(hwnd), wp.0) };
            crate::mover::sweep(&a);
            LRESULT(0)
        }
        crate::mover::WM_APP_DESKTOP_CHANGED => {
            crate::mover::sweep(&a);
            LRESULT(0)
        }
        crate::update::WM_APP_UPDATE => {
            if crate::update::on_outcome(hwnd) {
                a.save_now();
                // SAFETY: our own window; the updated GlassGrid is waiting for us to exit.
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            LRESULT(0)
        }
        crate::icons::WM_APP_SHELL_CHANGED => {
            // SAFETY: one-shot timer on our own window, killed when it fires.
            unsafe {
                SetTimer(
                    Some(hwnd),
                    crate::icons::TIMER_LIVE_ICONS,
                    crate::icons::LIVE_ICONS_DELAY_MS,
                    None,
                )
            };
            LRESULT(0)
        }
        WM_TIMER if wp.0 == crate::icons::TIMER_LIVE_ICONS => {
            // SAFETY: our own one-shot timer.
            let _ = unsafe { KillTimer(Some(hwnd), wp.0) };
            reload_live_icons(&a);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == manage::TIMER_SAVE => {
            a.save_now();
            LRESULT(0)
        }
        WM_TIMER => {
            // SAFETY: our own one-shot timer.
            let _ = unsafe { KillTimer(Some(hwnd), wp.0) };
            let after = a.replace_bottom();
            log::debug!("resurface pass {}: after={:?}", wp.0, after.0);
            LRESULT(0)
        }
        crate::icons::WM_APP_ICONS_READY => {
            if let Some(icons) = a.icons.get() {
                let results = icons.take_ready();
                a.icon_state
                    .borrow_mut()
                    .absorb(results, &mut a.names.borrow_mut());
                container::invalidate_all(&a);
            }
            LRESULT(0)
        }
        crate::folderbox::WM_APP_FOLDER_CHANGED => {
            crate::folderbox::sync_all(&a);
            LRESULT(0)
        }
        WM_MENUSELECT => {
            crate::menu::on_menu_select(wp);
            LRESULT(0)
        }
        WM_APP_DEVICE_LOST => {
            a.recover_device();
            LRESULT(0)
        }
        WM_APP_SECOND_INSTANCE => {
            log::info!("second instance launch ignored (already running)");
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wp.0 == SPI_SETDESKWALLPAPER_ID => {
            a.on_display_change();
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            a.on_display_change();
            LRESULT(0)
        }
        WM_DESTROY => {
            a.save_now();
            tray::remove(hwnd);
            // SAFETY: ends the message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        m if m == a.taskbar_created && m != 0 => {
            a.on_explorer_restart();
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// The single-instance lock. A scratch data folder (`GG_DATA_DIR`, tests) gets its own lock so a
/// test instance can run next to the user's normal one; a normal launch always uses the plain name.
fn instance_lock_name() -> String {
    use std::hash::{Hash, Hasher};
    let base = "Local\\GlassGrid.SingleInstance";
    match std::env::var_os("GG_DATA_DIR") {
        Some(d) => {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            d.hash(&mut h);
            format!("{base}.{:016x}", h.finish())
        }
        None => base.to_string(),
    }
}

/// Returns false when another instance already runs (it was notified).
fn claim_single_instance() -> bool {
    // SAFETY: named mutex; handle intentionally kept for process lifetime.
    unsafe {
        let name: Vec<u16> = instance_lock_name().encode_utf16().chain([0]).collect();
        let _m = CreateMutexW(None, true, PCWSTR(name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(MAIN_CLASS, None) {
                let _ = PostMessageW(Some(h), WM_APP_SECOND_INSTANCE, WPARAM(0), LPARAM(0));
            }
            return false;
        }
    }
    true
}

/// The `--containers=N` layout: N empty containers in rows (benchmarks, demos).
fn demo_config(n: u32) -> Config {
    let wa = util::work_areas()
        .first()
        .copied()
        .unwrap_or(Rect::new(0, 0, 1920, 1040));
    let s = util::system_dpi() as f32 / 96.0;
    let (w, h) = ((360.0 * s) as i32, (300.0 * s) as i32);
    let gap = (24.0 * s) as i32;
    let per_row = ((wa.w - gap) / (w + gap)).max(1) as u32;
    let containers = (0..n)
        .map(|i| {
            let (c, r) = ((i % per_row) as i32, (i / per_row) as i32);
            ContainerCfg {
                id: u64::from(i) + 1,
                title: format!("Container {}", i + 1),
                rect: Rect::new(wa.x + gap + c * (w + gap), wa.y + gap + r * (h + gap), w, h),
                items: Vec::new(),
                theme: Default::default(),
                kind: Default::default(),
                folder: None,
                icon_dip: None,
            }
        })
        .collect();
    Config {
        next_id: u64::from(n) + 1,
        containers,
        ..Config::default()
    }
}

pub fn run(cli: Cli, start: Instant) -> Result<()> {
    if let Some(pid) = cli.after_update {
        log::info!(
            "updated to {}; waiting for the old process {pid}",
            crate::update::VERSION
        );
        crate::update::wait_for_exit(pid);
    }
    if !claim_single_instance() {
        log::info!("another instance is running; exiting");
        return Ok(());
    }
    let paths = store::paths();
    let (config, persist, notice, _fresh, save_now) = match cli.demo_containers {
        Some(n) => (demo_config(n), Persist::Demo, None, false, false),
        None => {
            let st = store::load_startup(&paths, container::min_size_px(util::system_dpi()));
            let fresh = st.config.is_none();
            (
                st.config.unwrap_or_default(),
                st.persist,
                st.notice,
                fresh,
                st.save_now,
            )
        }
    };
    let opts = Options::resolve(&cli, &config.prefs);
    log::info!(
        "effective options: {opts:?}; layout storage {persist:?} at {}",
        paths.config.display()
    );
    // SAFETY: OLE (STA COM + drag-and-drop) on the UI thread; required by Shell/WIC/OLE objects.
    unsafe { windows::Win32::System::Ole::OleInitialize(None)? };
    let gpu = Gpu::new(opts.renderer)?;
    // SAFETY: registered message name is a static string.
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let app = Rc::new(App {
        opts: opts.clone(),
        gpu: RefCell::new(Rc::new(gpu)),
        blur: RefCell::new(BlurCache::default()),
        blur_kind: Cell::new(opts.blur),
        host: Cell::new(opts.host),
        desktop: Cell::new(None),
        containers: RefCell::new(
            config
                .containers
                .iter()
                .map(|c| ContainerSpec::new(c.id))
                .collect(),
        ),
        config: RefCell::new(config),
        persist,
        paths,
        dirty: Cell::new(false),
        names: RefCell::new(std::collections::HashMap::new()),
        icons: OnceCell::new(),
        icon_state: RefCell::new(crate::icons::IconState::default()),
        main: Cell::new(HWND::default()),
        start,
        first_frame_logged: Cell::new(false),
        taskbar_created,
    });
    APP.with(|a| a.set(app.clone()))
        .map_err(|_| windows::core::Error::empty())?;

    // SAFETY: standard window class registration / creation on this thread.
    unsafe {
        let hinst = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_proc),
            hInstance: hinst,
            lpszClassName: MAIN_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // Hidden top-level (not message-only) so it receives TaskbarCreated broadcasts.
        let main = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            MAIN_CLASS,
            w!("GlassGrid"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )?;
        app.main.set(main);
        let _ = app.icons.set(crate::icons::Icons::start(
            main,
            app.paths.icon_cache.clone(),
        ));
        container::register_class(hinst)?;
    }
    tray::add(app.main.get());
    app.resolve_host();
    app.rebuild_blur();
    // Before any box draws: the icon loader would otherwise hold shortcuts open mid-move.
    if persist == Persist::Normal {
        crate::folderbox::migrate_old_shortcuts(&app);
    }
    container::recreate_lost(&app);
    if persist == Persist::Normal {
        // The Apps box replaces the empty "Apps" group a fresh layout used to get.
        crate::folderbox::ensure_apps_box(&app);
        // Each folder box shows its own folder: sync now, then watch every one of them.
        crate::folderbox::sync_all(&app);
        let folders = gg_core::box_folders(&app.config.borrow());
        for f in folders {
            crate::folderbox::start_watcher(
                app.main.get(),
                std::path::PathBuf::from(f),
                crate::folderbox::WM_APP_FOLDER_CHANGED,
            );
        }
        crate::mover::start(app.main.get());
        crate::mover::sweep(&app);
        crate::icons::watch_shell_changes(app.main.get());
    }
    if save_now {
        app.dirty.set(true);
        app.save_now();
    }
    if let Some(n) = notice {
        tray::notify(app.main.get(), "GlassGrid", &n);
    }
    if opts.probe_acrylic {
        probe::open()?;
    }
    // SAFETY: out-of-context hook: no DLL injection; callbacks arrive via this thread's message loop.
    let hook = unsafe {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        (
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_hook),
                0,
                0,
                flags,
            ),
            // Win+D minimizes every app; after an Explorer restart it no longer reports the desktop
            // as foreground, so minimize/restore is the signal that always arrives.
            SetWinEventHook(
                EVENT_SYSTEM_MINIMIZESTART,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(foreground_hook),
                0,
                0,
                flags,
            ),
        )
    };
    log::info!(
        "ready: host={:?} blur={:?} containers={}",
        app.host.get(),
        app.blur_kind.get(),
        app.containers.borrow().len()
    );

    let mut msg = MSG::default();
    // SAFETY: standard message loop.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWinEvent(hook.0);
        let _ = UnhookWinEvent(hook.1);
    }
    log::info!("exit");
    Ok(())
}

/// The Recycle Bin (or another live icon) changed: render those icons again, skipping the cache.
fn reload_live_icons(a: &App) {
    let Some(icons) = a.icons.get() else { return };
    let keys = a.icon_state.borrow().live_requests();
    let targets: Vec<(u64, u32, gg_core::ItemTarget)> = {
        let c = a.config.borrow();
        keys.iter()
            .filter_map(|&(id, px)| {
                let item = c
                    .containers
                    .iter()
                    .flat_map(|k| k.items.iter())
                    .find(|i| i.id == id)?;
                Some((id, px, item.target.clone()))
            })
            .collect()
    };
    for (id, px, t) in targets {
        icons.request(id, t, px);
    }
}

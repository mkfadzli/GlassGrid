//! Application state, the hidden owner window, and the message loop.
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gg_core::{BlurKind, Rect};
use windows::core::{w, Result};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::container::{self, ContainerSpec};
use crate::desktop::{self, DesktopWindows, HostKind};
use crate::render::{Gpu, Renderer};
use crate::wallpaper::BlurCache;
use crate::{probe, startup, tray, util};

const MAIN_CLASS: windows::core::PCWSTR = w!("GlassGridMain");
const WM_APP_SECOND_INSTANCE: u32 = WM_APP + 2;
pub const WM_APP_DEVICE_LOST: u32 = WM_APP + 3;
const SPI_SETDESKWALLPAPER_ID: usize = 0x0014;
/// Explorer finishes re-ordering after it reports the desktop as foreground (Win+D), so
/// containers are re-placed again shortly after. One-shot timers: nothing runs while idle.
const RESURFACE_TIMERS: [(usize, u32); 2] = [(1, 80), (2, 300)];

#[derive(Debug, Clone)]
pub struct Options {
    pub host: HostKind,
    pub blur: BlurKind,
    pub containers: u32,
    pub probe_acrylic: bool,
    pub renderer: Renderer,
}

impl Options {
    pub fn parse(args: impl Iterator<Item = String>) -> Self {
        let mut o = Self {
            host: HostKind::Bottom,
            blur: BlurKind::Wallpaper,
            containers: 3,
            probe_acrylic: false,
            renderer: Renderer::Software,
        };
        for a in args {
            match a.split_once('=') {
                Some(("--host", "attached")) => o.host = HostKind::Attached,
                Some(("--host", _)) => o.host = HostKind::Bottom,
                Some(("--blur", "none")) => o.blur = BlurKind::None,
                Some(("--blur", "acrylic")) => {
                    // Phase 1 finding: DWM acrylic is not rendered on never-active windows.
                    log::warn!(
                        "--blur=acrylic is unsupported for containers; using wallpaper blur"
                    );
                    o.blur = BlurKind::Wallpaper;
                }
                Some(("--blur", _)) => o.blur = BlurKind::Wallpaper,
                Some(("--containers", n)) => o.containers = n.parse().unwrap_or(3).clamp(1, 64),
                None if a == "--probe-acrylic" => o.probe_acrylic = true,
                Some(("--renderer", "gpu")) => o.renderer = Renderer::Gpu,
                Some(("--renderer", _)) => o.renderer = Renderer::Software,
                _ => log::warn!("ignoring unknown argument {a:?}"),
            }
        }
        o
    }
}

pub struct App {
    pub opts: Options,
    gpu: RefCell<Rc<Gpu>>,
    pub blur: RefCell<BlurCache>,
    pub blur_kind: Cell<BlurKind>,
    pub host: Cell<HostKind>,
    pub desktop: Cell<Option<DesktopWindows>>,
    pub containers: RefCell<Vec<ContainerSpec>>,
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
                match tray::show_menu(hwnd, startup::is_enabled(), a.host_label()) {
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
        WM_TIMER => {
            // SAFETY: our own one-shot timer.
            let _ = unsafe { KillTimer(Some(hwnd), wp.0) };
            let after = a.replace_bottom();
            log::debug!("resurface pass {}: after={:?}", wp.0, after.0);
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

/// Returns false when another instance already runs (it was notified).
fn claim_single_instance() -> bool {
    // SAFETY: named mutex; handle intentionally kept for process lifetime.
    unsafe {
        let _m = CreateMutexW(None, true, w!("Local\\GlassGrid.SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(MAIN_CLASS, None) {
                let _ = PostMessageW(Some(h), WM_APP_SECOND_INSTANCE, WPARAM(0), LPARAM(0));
            }
            return false;
        }
    }
    true
}

fn default_rects(n: u32) -> Vec<Rect> {
    let areas = util::work_areas();
    let wa = areas
        .first()
        .copied()
        .unwrap_or(Rect::new(0, 0, 1920, 1040));
    // Approximate DIP→px using the primary work area height; containers fix themselves on DPI change.
    let s = (wa.h as f32 / 1040.0).clamp(1.0, 3.0);
    let (w, h) = ((360.0 * s) as i32, (300.0 * s) as i32);
    let gap = (24.0 * s) as i32;
    let per_row = ((wa.w - gap) / (w + gap)).max(1) as u32;
    (0..n)
        .map(|i| {
            let (c, r) = ((i % per_row) as i32, (i / per_row) as i32);
            Rect::new(wa.x + gap + c * (w + gap), wa.y + gap + r * (h + gap), w, h)
        })
        .collect()
}

pub fn run(opts: Options, start: Instant) -> Result<()> {
    if !claim_single_instance() {
        log::info!("another instance is running; exiting");
        return Ok(());
    }
    // SAFETY: COM on the UI thread (STA), required by Shell/WIC objects.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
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
        containers: RefCell::new(Vec::new()),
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
        container::register_class(hinst)?;
    }
    tray::add(app.main.get());
    app.resolve_host();
    app.rebuild_blur();
    for (i, r) in default_rects(opts.containers).into_iter().enumerate() {
        app.containers.borrow_mut().push(ContainerSpec {
            id: i as u32 + 1,
            title: format!("Container {}", i + 1),
            rect: r,
            hwnd: None,
            created_as: None,
        });
    }
    container::recreate_lost(&app);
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
        opts.containers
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

//! A glass container window: hit-testing for move/resize, grid snapping, no activation,
//! z-order pinning (standard host) or desktop parenting (experimental host), and rendering.
use std::cell::{Cell, RefCell};

use gg_core::{
    cell_px, clamp_to_work_areas, icon_for_height_px, labelled_cell, snap_auto_size_px, BlurKind,
    ContainerKind, Rect, ThemeId, APPS_ICON_DIP, AUTO_ROWS, ICON_MIN_DIP,
};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, DeleteObject, EndPaint, MapWindowPoints, SetWindowRgn,
    PAINTSTRUCT,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{app, App};
use crate::desktop::{self, HostKind};
use crate::render::glass::{self, Frame, GlassStyle};
use crate::render::target::WindowTarget;
use crate::util::rect_from;

const CLASS: PCWSTR = w!("GlassGridContainer");

/// Layout metrics in DIPs (scaled by the window's DPI at use).
const MARGIN_DIP: f32 = 10.0; // transparent band for shadow + resize grip
const GRIP_DIP: f32 = 5.0; // resize zone extends this far inside the glass edge
const TITLE_DIP: f32 = 32.0;
/// Icon size (DIP) a new container is made for (5 rows of these).
const NEW_ICON_DIP: u32 = 28;
const PADDING_DIP: f32 = 8.0;

/// Runtime state of a container's window. Title, rect and items live in `App.config`.
#[derive(Debug, Clone)]
pub struct ContainerSpec {
    pub id: u64,
    pub hwnd: Option<HWND>,
    /// Host mode the current window was created for.
    pub created_as: Option<HostKind>,
    /// Vertical scroll offset of the item grid, physical px.
    pub scroll: i32,
}

impl ContainerSpec {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            hwnd: None,
            created_as: None,
            scroll: 0,
        }
    }
}

struct Fonts {
    dpi: u32,
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    /// Names under icons (folder boxes).
    label: IDWriteTextFormat,
}

/// Per-window state stored in GWLP_USERDATA.
struct Win {
    id: u64,
    title: RefCell<String>,
    target: RefCell<Option<WindowTarget>>,
    fonts: RefCell<Option<Fonts>>,
    in_size_move: Cell<bool>,
    /// Size and corner radius (DIP) the clip region was built for (attached mode only).
    region_size: Cell<(i32, i32)>,
    region_radius: Cell<f32>,
    /// Theme shown while the Theme menu highlights it; `None` = the saved theme.
    preview: Cell<Option<ThemeId>>,
    /// Insert index shown while something is dragged over the container.
    marker: Cell<Option<usize>>,
    /// Folder box: fixed icon size (DIP) with names underneath; `None` for group boxes.
    folder_icon: Option<f32>,
}

#[derive(Clone, Copy)]
struct Metrics {
    scale: f32,
    margin: i32,
    grip: i32,
    title: i32,
    /// Fixed icon size (DIP) with labelled cells (folder boxes); `None`: height decides.
    fixed_icon: Option<f32>,
}

impl Metrics {
    fn for_dpi(dpi: u32) -> Self {
        let s = dpi.max(96) as f32 / 96.0;
        let px = |d: f32| (d * s).round() as i32;
        Self {
            scale: s,
            margin: px(MARGIN_DIP),
            grip: px(GRIP_DIP),
            title: px(TITLE_DIP),
            fixed_icon: None,
        }
    }
    /// Metrics of a container window (its DPI and kind).
    fn of(hwnd: HWND) -> Self {
        Self {
            fixed_icon: win_data(hwnd).and_then(|w| w.folder_icon),
            ..Self::for_dpi(dpi_of(hwnd))
        }
    }
    fn px(&self, dip: f32) -> i32 {
        (dip * self.scale).round() as i32
    }
    /// Window pixels around the content area: (horizontal, vertical) totals.
    fn chrome(&self) -> (i32, i32) {
        let pad = self.px(PADDING_DIP);
        (
            2 * self.margin + 2 * pad,
            2 * self.margin + self.title + 2 * pad,
        )
    }
    /// Icon edge (px) for a window of this size: fixed for folder boxes, else 5 rows fit the
    /// content height.
    fn icon_px(&self, size: (i32, i32)) -> u32 {
        match self.fixed_icon {
            Some(d) => self.px(d) as u32,
            None => self.px(icon_for_height_px(size.1 - self.chrome().1, self.scale) as f32) as u32,
        }
    }
    /// Cell (w, h) in px.
    fn cell(&self, size: (i32, i32)) -> (i32, i32) {
        match self.fixed_icon {
            Some(d) => {
                let (w, h) = labelled_cell(d);
                (self.px(w), self.px(h))
            }
            None => {
                let c = cell_px(
                    icon_for_height_px(size.1 - self.chrome().1, self.scale),
                    self.scale,
                );
                (c, c)
            }
        }
    }
    fn item_metrics(&self, size: (i32, i32)) -> crate::items::GridMetrics {
        let (cell_w, cell_h) = self.cell(size);
        crate::items::GridMetrics {
            margin: self.margin,
            title: self.title,
            padding: self.px(PADDING_DIP),
            cell_w,
            cell_h,
        }
    }
    /// Smallest window: one cell (of the smallest icon, for group boxes).
    fn min_window(&self) -> (i32, i32) {
        let (w, h) = match self.fixed_icon {
            Some(_) => self.cell((0, 0)),
            None => (
                cell_px(ICON_MIN_DIP, self.scale),
                cell_px(ICON_MIN_DIP, self.scale),
            ),
        };
        let (cw, ch) = self.chrome();
        (w + cw, h + ch)
    }
}

/// Window size (including the shadow margin) for `cols` columns × 5 rows of new-container icons.
pub fn size_for_cells(dpi: u32, cols: u32) -> (i32, i32) {
    let m = Metrics::for_dpi(dpi);
    let cell = cell_px(NEW_ICON_DIP, m.scale);
    let (cw, ch) = m.chrome();
    (cell * cols as i32 + cw, cell * AUTO_ROWS as i32 + ch)
}

/// Window size for `cols` × `rows` labelled cells of `icon_dip` icons (a new Apps box).
pub fn size_for_labelled(dpi: u32, cols: u32, rows: u32, icon_dip: f32) -> (i32, i32) {
    let m = Metrics {
        fixed_icon: Some(icon_dip),
        ..Metrics::for_dpi(dpi)
    };
    let (w, h) = m.cell((0, 0));
    let (cw, ch) = m.chrome();
    (w * cols as i32 + cw, h * rows as i32 + ch)
}

/// Smallest window size (one cell), for validating saved layouts.
pub fn min_size_px(dpi: u32) -> (i32, i32) {
    Metrics::for_dpi(dpi).min_window()
}

pub fn find_hwnd(a: &App, id: u64) -> Option<HWND> {
    a.containers
        .borrow()
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.hwnd)
}

pub fn id_of(hwnd: HWND) -> Option<u64> {
    win_data(hwnd).map(|w| w.id)
}

/// Whether `hwnd` is a folder box (the Apps box) rather than a group box.
pub fn is_folder(hwnd: HWND) -> bool {
    win_data(hwnd).is_some_and(|w| w.folder_icon.is_some())
}

pub fn item_grid_of(hwnd: HWND) -> gg_core::ItemGrid {
    let r = screen_rect(hwnd);
    let size = (r.w, r.h);
    let n = match (app(), id_of(hwnd)) {
        (Some(a), Some(id)) => crate::items::item_count(&a, id),
        _ => 0,
    };
    laid_out(
        crate::items::grid_for(size, Metrics::of(hwnd).item_metrics(size)),
        is_folder(hwnd),
        n,
    )
}

/// The Apps box arranges its `n` items as the desktop does, down each column first; group
/// boxes keep reading order (their height sets the icon size).
fn laid_out(g: gg_core::ItemGrid, folder: bool, n: usize) -> gg_core::ItemGrid {
    if folder {
        g.flowing_down(n)
    } else {
        g
    }
}

pub fn scroll_of(a: &App, id: u64) -> i32 {
    a.containers
        .borrow()
        .iter()
        .find(|c| c.id == id)
        .map_or(0, |c| c.scroll)
}

/// Where an item dropped at screen point `pt` would go.
pub fn insert_index_at(hwnd: HWND, pt: (i32, i32)) -> usize {
    let (Some(a), Some(id)) = (app(), id_of(hwnd)) else {
        return 0;
    };
    let r = screen_rect(hwnd);
    let n = crate::items::item_count(&a, id);
    item_grid_of(hwnd).insert_index(n, pt.0 - r.x, pt.1 - r.y, scroll_of(&a, id))
}

/// Show (screen point) or hide (`None`) the insertion marker; redraws only when it moves.
pub fn set_drop_marker(hwnd: HWND, pt: Option<(i32, i32)>) {
    let idx = pt.map(|p| insert_index_at(hwnd, p));
    if let Some(wd) = win_data(hwnd) {
        if wd.marker.replace(idx) != idx {
            render(hwnd);
        }
    }
}

pub fn set_scroll(a: &App, id: u64, scroll: i32) {
    if let Some(c) = a.containers.borrow_mut().iter_mut().find(|c| c.id == id) {
        c.scroll = scroll;
    }
}

pub fn render_now(hwnd: HWND) {
    render(hwnd);
}

/// The theme a box is drawn with: the menu preview if one is showing, else its saved theme.
pub fn theme_of(hwnd: HWND) -> ThemeId {
    let Some(wd) = win_data(hwnd) else {
        return ThemeId::default();
    };
    wd.preview.get().unwrap_or_else(|| {
        app()
            .and_then(|a| a.config.borrow().container(wd.id).map(|c| c.theme))
            .unwrap_or_default()
    })
}

/// Show `theme` on this box without saving it (`None` = back to the saved theme).
/// Redraws only when the preview actually changes.
pub fn set_preview(hwnd: HWND, theme: Option<ThemeId>) {
    // SAFETY: plain window query; the menu may outlive a box deleted meanwhile.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    if let Some(wd) = win_data(hwnd) {
        if wd.preview.replace(theme) != theme {
            render(hwnd);
        }
    }
}

/// Thin bar at insert position `i` (window px): vertical between items in reading order,
/// horizontal when items run down the columns.
fn marker_rect(g: &gg_core::ItemGrid, i: usize, n: usize, scroll: i32, scale: f32) -> Rect {
    let w = (2.0 * scale).round().max(2.0) as i32;
    let pad = (8.0 * scale) as i32;
    if g.rows() > 0 {
        let (y, cell) = if i < n || n == 0 {
            let c = g.cell_rect(i.min(n), scroll);
            (c.y, c)
        } else {
            let c = g.cell_rect(n - 1, scroll);
            (c.bottom(), c)
        };
        return Rect::new(cell.x + pad, y - w / 2, cell.w - 2 * pad, w);
    }
    let (x, cell) = if i < n || n == 0 {
        let c = g.cell_rect(i.min(n), scroll);
        (c.x, c)
    } else {
        let c = g.cell_rect(n - 1, scroll);
        (c.right(), c)
    };
    Rect::new(x - w / 2, cell.y + pad, w, cell.h - 2 * pad)
}

pub fn set_title(hwnd: HWND, title: &str) {
    if let Some(wd) = win_data(hwnd) {
        *wd.title.borrow_mut() = title.to_string();
    }
    let w: Vec<u16> = title.encode_utf16().chain([0]).collect();
    // SAFETY: our window; the caption is used by accessibility tools and window lists.
    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(w.as_ptr())) };
    render(hwnd);
}

fn win_data(hwnd: HWND) -> Option<&'static Win> {
    // SAFETY: GWLP_USERDATA holds a Box<Win> pointer set in WM_NCCREATE and cleared in WM_NCDESTROY.
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Win;
    // SAFETY: non-null pointer is a live Box<Win> owned by this window.
    (!p.is_null()).then(|| unsafe { &*p })
}

fn dpi_of(hwnd: HWND) -> u32 {
    // SAFETY: valid window handle.
    unsafe { GetDpiForWindow(hwnd) }.max(96)
}

fn screen_rect(hwnd: HWND) -> Rect {
    let mut r = RECT::default();
    // SAFETY: out-param valid.
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    rect_from(r)
}

pub fn register_class(hinst: HINSTANCE) -> Result<()> {
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        // Double-clicks open items.
        style: CS_DBLCLKS,
        lpfnWndProc: Some(proc_),
        hInstance: hinst,
        // SAFETY: stock cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?,
        lpszClassName: CLASS,
        ..Default::default()
    };
    // SAFETY: class struct fully initialized.
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(())
}

/// Convert a screen rect into the coordinate space used by SetWindowPos for this host.
fn to_host_coords(a: &App, r: Rect) -> Rect {
    match (a.host.get(), a.desktop.get()) {
        (HostKind::Attached, Some(d)) => {
            let mut pts = [POINT { x: r.x, y: r.y }];
            // SAFETY: maps one point from screen to the parent's client space.
            unsafe { MapWindowPoints(None, Some(d.icons_parent), &mut pts) };
            Rect::new(pts[0].x, pts[0].y, r.w, r.h)
        }
        _ => r,
    }
}

fn create(a: &App, cfg: &gg_core::ContainerCfg) -> Result<HWND> {
    let data = Box::into_raw(Box::new(Win {
        id: cfg.id,
        title: RefCell::new(cfg.title.clone()),
        target: RefCell::new(None),
        fonts: RefCell::new(None),
        in_size_move: Cell::new(false),
        region_size: Cell::new((0, 0)),
        region_radius: Cell::new(0.0),
        preview: Cell::new(None),
        marker: Cell::new(None),
        folder_icon: (cfg.kind == ContainerKind::Folder)
            .then(|| cfg.icon_dip.unwrap_or(APPS_ICON_DIP)),
    }));
    let attached = a.host.get() == HostKind::Attached;
    // A folder box takes the keyboard focus (selection, Ctrl+C, Delete, F2), so it can be
    // activated; group boxes never are. Both stay at desktop z-order (WM_WINDOWPOSCHANGING).
    let no_activate = if cfg.kind == ContainerKind::Folder {
        WINDOW_EX_STYLE(0)
    } else {
        WS_EX_NOACTIVATE
    };
    let (style, ex, parent) = match (attached, a.desktop.get()) {
        (true, Some(d)) => (
            WS_CHILD | WS_CLIPSIBLINGS,
            no_activate | WS_EX_NOREDIRECTIONBITMAP,
            Some(d.icons_parent),
        ),
        _ => (
            WS_POPUP,
            WS_EX_TOOLWINDOW | no_activate | WS_EX_NOREDIRECTIONBITMAP,
            None,
        ),
    };
    let r = to_host_coords(a, cfg.rect);
    let title: Vec<u16> = cfg.title.encode_utf16().chain([0]).collect();
    // SAFETY: class registered; `data` ownership passes to the window (freed in WM_NCDESTROY).
    let hwnd = unsafe {
        CreateWindowExW(
            ex,
            CLASS,
            PCWSTR(title.as_ptr()),
            style,
            r.x,
            r.y,
            r.w,
            r.h,
            parent,
            None,
            None,
            Some(data as *const _),
        )
    };
    // On failure the box is intentionally leaked: if WM_NCCREATE ran, WM_NCDESTROY already freed it,
    // and we cannot tell which happened. A few bytes per failed creation is the safe trade.
    let hwnd = hwnd?;
    match a.host.get() {
        HostKind::Bottom => desktop::place_above_desktop(hwnd, a.bottom_insert_after()),
        // SAFETY: top of the parent's children → above the desktop icon view.
        HostKind::Attached => unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        },
    }
    // SAFETY: the window is ours; OLE keeps a reference to the target until RevokeDragDrop.
    if let Err(e) = unsafe {
        windows::Win32::System::Ole::RegisterDragDrop(hwnd, &crate::dnd::DropTarget::create(hwnd))
    } {
        log::error!("drag-and-drop unavailable for container {}: {e}", cfg.id);
    }
    // SAFETY: show without activation.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    render(hwnd);
    Ok(hwnd)
}

/// (Re)create every container whose window is missing (first start, Explorer restart in attached mode).
pub fn recreate_lost(a: &App) {
    let todo: Vec<(usize, ContainerSpec)> = a
        .containers
        .borrow()
        .iter()
        .enumerate()
        .filter(|(_, c)| needs_recreate(a, c))
        .map(|(i, c)| (i, c.clone()))
        .collect();
    for (i, spec) in todo {
        let Some(cfg) = a.config.borrow().container(spec.id).cloned() else {
            log::warn!("container {} has no saved layout entry; skipped", spec.id);
            continue;
        };
        if let Some(old) = spec.hwnd.filter(|h| desktop::is_alive(*h)) {
            log::info!(
                "container {} re-created for host {:?}",
                spec.id,
                a.host.get()
            );
            // SAFETY: our own window; its WM_NCDESTROY clears the spec's hwnd.
            let _ = unsafe { DestroyWindow(old) };
        }
        let created = create(a, &cfg);
        let mut list = a.containers.borrow_mut();
        match created {
            Ok(h) => {
                list[i].hwnd = Some(h);
                list[i].created_as = Some(a.host.get());
            }
            Err(e) => {
                list[i].hwnd = None;
                log::error!("creating container {} failed: {e}", spec.id);
            }
        }
    }
    if !a.first_frame_logged.replace(true) {
        log::info!("startup_ms={}", a.start.elapsed().as_millis());
    }
}

/// A container needs a new window when it has none, the window died with Explorer, it was
/// created for the other host mode, or (attached) it no longer belongs to the desktop window.
fn needs_recreate(a: &App, c: &ContainerSpec) -> bool {
    let Some(h) = c.hwnd.filter(|h| desktop::is_alive(*h)) else {
        return true;
    };
    if c.created_as != Some(a.host.get()) {
        return true;
    }
    match (a.host.get(), a.desktop.get()) {
        // SAFETY: GetParent accepts any live window.
        (HostKind::Attached, Some(d)) => unsafe { GetParent(h) }.ok() != Some(d.icons_parent),
        _ => false,
    }
}

/// Drop GPU-bound state so the next render recreates it on the current device.
pub fn reset_render(hwnd: HWND) {
    if let Some(wd) = win_data(hwnd) {
        *wd.target.borrow_mut() = None;
        *wd.fonts.borrow_mut() = None;
    }
}

fn move_to(a: &App, hwnd: HWND, r: Rect) {
    let hr = to_host_coords(a, r);
    // SAFETY: our window.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            hr.x,
            hr.y,
            hr.w,
            hr.h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

/// Keep a container's title reachable on the current monitors; returns its final screen rect.
fn clamp_one(a: &App, hwnd: HWND) -> Rect {
    let r = screen_rect(hwnd);
    let m = Metrics::of(hwnd);
    let c = clamp_to_work_areas(r, &crate::util::work_areas(), m.margin + m.title);
    if c != r {
        log::info!("container moved back on screen: {r:?} -> {c:?}");
        move_to(a, hwnd, c);
    }
    c
}

pub fn clamp_all(a: &App) {
    for h in a.container_hwnds() {
        let r = clamp_one(a, h);
        remember_rect(a, h, r);
    }
}

pub fn invalidate_all(a: &App) {
    for h in a.container_hwnds() {
        render(h);
    }
}

fn remember_rect(a: &App, hwnd: HWND, r: Rect) {
    let Some(id) = id_of(hwnd) else { return };
    let changed = match a.config.borrow_mut().container_mut(id) {
        Some(c) if c.rect != r => {
            c.rect = r;
            true
        }
        _ => false,
    };
    if changed {
        a.mark_dirty();
    }
}

fn render(hwnd: HWND) {
    let (Some(a), Some(wd)) = (app(), win_data(hwnd)) else {
        return;
    };
    let dpi = dpi_of(hwnd);
    let m = Metrics::of(hwnd);
    let sr = screen_rect(hwnd);
    let theme = theme_of(hwnd).theme();
    // Before any RefCell borrow: SetWindowRgn synchronously sends WM_WINDOWPOS* to this window.
    if a.host.get() == HostKind::Attached
        && (wd.region_size.get() != (sr.w, sr.h) || wd.region_radius.get() != theme.radius_dip)
        && clip_to_glass(hwnd, sr, m, theme.radius_dip)
    {
        wd.region_size.set((sr.w, sr.h));
        wd.region_radius.set(theme.radius_dip);
    }
    let gpu = a.gpu();
    let mut fonts = wd.fonts.borrow_mut();
    if fonts.as_ref().is_none_or(|f| f.dpi != dpi) {
        let made = (|| -> Result<Fonts> {
            Ok(Fonts {
                dpi,
                title: gpu.text_format(13.0 * m.scale, true)?,
                body: gpu.text_format(12.0 * m.scale, false)?,
                hint: gpu.wrapped_format(12.0 * m.scale, true)?,
                label: gpu.wrapped_format(12.0 * m.scale, false)?,
            })
        })();
        match made {
            Ok(f) => *fonts = Some(f),
            Err(e) => {
                log::error!("font creation failed: {e}");
                return;
            }
        }
    }
    let Some(f) = fonts.as_ref() else { return };
    let mut target = wd.target.borrow_mut();
    if target.is_none() {
        match WindowTarget::new(&gpu, hwnd, sr.w as u32, sr.h as u32) {
            Ok(t) => *target = Some(t),
            Err(e) => {
                log::error!(
                    "render target for container {} failed (host={:?}): {e}",
                    wd.id,
                    a.host.get()
                );
                report_if_device_lost(&a, &e);
                return;
            }
        }
    }
    let Some(t) = target.as_mut() else { return };
    if let Err(e) = t.resize(sr.w as u32, sr.h as u32) {
        log::error!("resize failed: {e}");
        report_if_device_lost(&a, &e);
        return;
    }
    let title = wd.title.borrow().clone();
    let grid = laid_out(
        crate::items::grid_for((sr.w, sr.h), m.item_metrics((sr.w, sr.h))),
        is_folder(hwnd),
        crate::items::item_count(&a, wd.id),
    );
    // Any size change (drag, DPI, display, programmatic) lands here: keep the offset valid.
    let scroll = grid.clamp_offset(scroll_of(&a, wd.id), crate::items::item_count(&a, wd.id));
    // try_borrow: render can run while a caller holds the container list; then skip the write.
    if let Ok(mut list) = a.containers.try_borrow_mut() {
        if let Some(c) = list.iter_mut().find(|c| c.id == wd.id) {
            c.scroll = scroll;
        }
    }
    // Labels, icons and state resolved before drawing (no layout borrow is held while presenting).
    let items: Vec<(Rect, String, u64, gg_core::ItemTarget)> = a
        .config
        .try_borrow()
        .ok()
        .and_then(|c| {
            c.container(wd.id).map(|k| {
                k.items
                    .iter()
                    .enumerate()
                    .map(|(i, it)| {
                        let label =
                            crate::items::label_for(&a, it.id, it.label.as_deref(), &it.target);
                        (grid.cell_rect(i, scroll), label, it.id, it.target.clone())
                    })
                    .collect()
            })
        })
        .unwrap_or_default();
    let hovered = crate::interact::hovered(hwnd);
    let icon_px = m.icon_px((sr.w, sr.h));
    let labelled = m.fixed_icon.is_some();
    let labels: Vec<String> = if labelled {
        items.iter().map(|(_, l, _, _)| l.clone()).collect()
    } else {
        Vec::new()
    };
    let request = !wd.in_size_move.get();
    let (icons, missing): (Vec<_>, Vec<bool>) = {
        let mut st = a.icon_state.borrow_mut();
        items
            .iter()
            .map(|(_, _, id, target)| {
                let bmp = st.bitmap(&t.dc, a.icons.get(), *id, target, icon_px, request);
                (bmp, st.is_missing(*id))
            })
            .unzip()
    };
    let views: Vec<crate::render::items::ItemView> = items
        .iter()
        .zip(icons.iter().zip(&missing))
        .enumerate()
        .map(
            |(i, ((cell, _, _, _), (icon, dim)))| crate::render::items::ItemView {
                cell: *cell,
                icon: icon.as_ref(),
                dim: *dim,
                hover: hovered == Some(i),
                selected: labelled && crate::folderui::is_selected(wd.id, i),
            },
        )
        .collect();
    let marker = wd
        .marker
        .get()
        .map(|i| marker_rect(&grid, i, views.len(), scroll, m.scale));
    let items_frame = crate::render::items::ItemsFrame {
        views: &views,
        clip: grid.area,
        marker,
        empty_hint: Some(if labelled {
            "App shortcuts appear here"
        } else {
            "Drag shortcuts, files or folders here"
        }),
        labels: labelled.then_some(labels.as_slice()),
        scale: m.scale,
        icon: icon_px as f32,
        ink: [theme.text[0], theme.text[1], theme.text[2]],
        active: labelled && crate::folderui::is_active(hwnd),
        band: crate::folderui::band(hwnd),
    };
    let body = String::new();
    let frame = Frame {
        size: t.size,
        margin_px: m.margin as f32,
        dpi_scale: m.scale,
        title_h_px: m.title as f32,
        title: &title,
        body: &body,
    };
    let blur_cache = a.blur.borrow();
    // Attached boxes are child windows and cannot show the desktop through them (they would be
    // black), so they keep the wallpaper backdrop even for a no-blur theme.
    let backdrop = theme.blur || a.host.get() == HostKind::Attached;
    let slice = (backdrop && a.blur_kind.get() == BlurKind::Wallpaper)
        .then(|| blur_cache.slice_for(sr))
        .flatten();
    let r = glass::draw(
        &t.dc,
        &frame,
        &GlassStyle::from(theme),
        slice,
        &f.title,
        &f.body,
        &|dc| crate::render::items::draw(dc, &items_frame, &f.hint, &f.label),
    )
    .and_then(|_| t.present());
    if let Err(e) = r {
        log::error!("render of container {} failed: {e}", wd.id);
        report_if_device_lost(&a, &e);
    }
}

/// GPU reset / driver update / TDR: ask the app to rebuild the device (handled on the main window).
fn report_if_device_lost(a: &App, e: &windows::core::Error) {
    use windows::Win32::Foundation::D2DERR_RECREATE_TARGET;
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET};
    let c = e.code();
    if c == DXGI_ERROR_DEVICE_REMOVED || c == DXGI_ERROR_DEVICE_RESET || c == D2DERR_RECREATE_TARGET
    {
        // SAFETY: posting to our own window.
        let _ = unsafe {
            PostMessageW(
                Some(a.main.get()),
                crate::app::WM_APP_DEVICE_LOST,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}

/// Child windows are not alpha-composited over their parent, so the transparent shadow margin
/// would show as black. Clip attached containers to the rounded glass shape instead.
fn clip_to_glass(hwnd: HWND, sr: Rect, m: Metrics, radius_dip: f32) -> bool {
    let d = (radius_dip * 2.0 * m.scale).round() as i32;
    // SAFETY: on success the system owns the region; on failure we delete it.
    unsafe {
        let rgn = CreateRoundRectRgn(
            m.margin,
            m.margin,
            sr.w - m.margin + 1,
            sr.h - m.margin + 1,
            d,
            d,
        );
        if rgn.is_invalid() {
            log::warn!("CreateRoundRectRgn failed for attached container");
            return false;
        }
        if SetWindowRgn(hwnd, Some(rgn), true) == 0 {
            log::warn!("SetWindowRgn failed for attached container");
            let _ = DeleteObject(rgn.into());
            return false;
        }
    }
    true
}

fn hit_test(hwnd: HWND, lp: LPARAM) -> u32 {
    let x = (lp.0 & 0xFFFF) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
    let r = screen_rect(hwnd);
    let m = Metrics::of(hwnd);
    let (lx, ly) = (x - r.x, y - r.y);
    let e = m.margin + m.grip;
    let (left, right) = (lx < e, lx >= r.w - e);
    let (top, bottom) = (ly < e, ly >= r.h - e);
    match (left, right, top, bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, ..) => HTLEFT,
        (_, true, ..) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (.., true) => HTBOTTOM,
        _ if ly < m.margin + m.title => HTCAPTION,
        _ => HTCLIENT,
    }
}

fn on_context_menu(hwnd: HWND, lp: LPARAM) {
    let (Some(a), Some(id)) = (app(), id_of(hwnd)) else {
        return;
    };
    let mut pt = POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    };
    if lp.0 == -1 {
        // Keyboard-invoked: open at the title.
        let r = screen_rect(hwnd);
        pt = POINT {
            x: r.x + r.w / 4,
            y: r.y + r.h / 8,
        };
    }
    let saved = a
        .config
        .borrow()
        .container(id)
        .map(|c| c.theme)
        .unwrap_or_default();
    let folder = is_folder(hwnd).then(crate::shellops::clipboard_has_files);
    match crate::menu::container_menu(a.main.get(), pt, saved, hwnd, folder) {
        Ok(cmd) if crate::menu::theme_for_cmd(cmd).is_some() => {
            if let Some(t) = crate::menu::theme_for_cmd(cmd) {
                a.set_theme(id, t);
            }
            set_preview(hwnd, None);
            crate::menu::restore_foreground();
        }
        Ok(crate::menu::CMD_THEME_ALL) => {
            a.apply_theme_to_all(id);
            crate::menu::restore_foreground();
        }
        Ok(crate::menu::CMD_PASTE) => crate::folderui::paste(hwnd),
        Ok(crate::menu::CMD_OPEN_FOLDER) => {
            let dir = a
                .config
                .borrow()
                .container(id)
                .and_then(|c| c.folder.clone());
            if let Some(d) = dir {
                if let Err(e) = crate::launch::open(&gg_core::ItemTarget::Path(d), false) {
                    log::warn!("cannot open the Apps folder: {e}");
                }
            }
        }
        Ok(crate::menu::CMD_REFRESH) => crate::folderbox::sync(&a, id),
        Ok(crate::menu::CMD_RENAME) => a.rename_container(id),
        Ok(crate::menu::CMD_DELETE) => a.delete_container(id),
        Ok(crate::menu::CMD_NEW) => {
            a.new_container();
        }
        Ok(_) => {}
        Err(e) => log::error!("container menu failed: {e}"),
    }
}

/// Snap the rect being dragged (WM_SIZING) to the grid, keeping the opposite edge fixed.
fn on_sizing(hwnd: HWND, edge: u32, r: &mut RECT) {
    let m = Metrics::of(hwnd);
    // SAFETY: simple key state query.
    // Folder boxes keep a fixed icon size, so they resize freely.
    let free = m.fixed_icon.is_some() || unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    let (cw, ch) = m.chrome();
    let (min_w, min_h) = m.min_window();
    let (w, h) = if free {
        ((r.right - r.left).max(min_w), (r.bottom - r.top).max(min_h))
    } else {
        let (sw, sh) = snap_auto_size_px(r.right - r.left - cw, r.bottom - r.top - ch, m.scale);
        (sw + cw, sh + ch)
    };
    match edge {
        WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT => r.left = r.right - w,
        _ => r.right = r.left + w,
    }
    match edge {
        WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT => r.top = r.bottom - h,
        _ => r.bottom = r.top + h,
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY (whole function): Win32 message handling on the owning thread; pointer params are
    // provided by the system for the documented messages below.
    unsafe {
        if is_folder(hwnd) {
            if let Some(r) = crate::folderui::proc(hwnd, msg, wp, lp) {
                return r;
            }
        }
        match msg {
            WM_NCCREATE => {
                let cs = &*(lp.0 as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DESTROY => {
                crate::tooltip::forget(hwnd);
                let _ = windows::Win32::System::Ole::RevokeDragDrop(hwnd);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let p = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Win;
                if !p.is_null() {
                    drop(Box::from_raw(p));
                }
                if let Some(a) = app() {
                    if let Ok(mut list) = a.containers.try_borrow_mut() {
                        for c in list.iter_mut().filter(|c| c.hwnd == Some(hwnd)) {
                            c.hwnd = None;
                        }
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => LRESULT(hit_test(hwnd, lp) as isize),
            WM_GETMINMAXINFO => {
                let mm = &mut *(lp.0 as *mut MINMAXINFO);
                let m = Metrics::of(hwnd);
                let (w, h) = m.min_window();
                mm.ptMinTrackSize = POINT { x: w, y: h };
                LRESULT(0)
            }
            WM_SIZING => {
                on_sizing(hwnd, wp.0 as u32, &mut *(lp.0 as *mut RECT));
                LRESULT(1)
            }
            WM_ENTERSIZEMOVE => {
                if let Some(wd) = win_data(hwnd) {
                    wd.in_size_move.set(true);
                }
                LRESULT(0)
            }
            WM_EXITSIZEMOVE => {
                if let Some(wd) = win_data(hwnd) {
                    wd.in_size_move.set(false);
                }
                if let Some(a) = app() {
                    let r = clamp_one(&a, hwnd);
                    remember_rect(&a, hwnd, r);
                    // The cell size may have changed: keep the scroll offset reachable.
                    if let Some(id) = id_of(hwnd) {
                        let max = item_grid_of(hwnd).max_scroll(crate::items::item_count(&a, id));
                        set_scroll(&a, id, scroll_of(&a, id).min(max));
                    }
                    render(hwnd);
                    log::info!(
                        "container {} now at {r:?}",
                        win_data(hwnd).map_or(0, |w| w.id)
                    );
                }
                LRESULT(0)
            }
            WM_WINDOWPOSCHANGING => {
                if let Some(a) = app() {
                    let wp_ = &mut *(lp.0 as *mut WINDOWPOS);
                    if a.host.get() == HostKind::Bottom && (wp_.flags & SWP_NOZORDER).0 == 0 {
                        // Pin directly above the desktop, whatever z-order was requested.
                        wp_.hwndInsertAfter = a.bottom_insert_after();
                    }
                }
                LRESULT(0)
            }
            WM_WINDOWPOSCHANGED => {
                let wp_ = &*(lp.0 as *const WINDOWPOS);
                if (wp_.flags & (SWP_NOMOVE | SWP_NOSIZE)) != (SWP_NOMOVE | SWP_NOSIZE) {
                    render(hwnd); // backdrop slice moved or size changed
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                LRESULT(0)
            }
            // Title-bar right-clicks arrive as WM_NCRBUTTONUP (screen coords); content ones as
            // WM_RBUTTONUP (client coords). Handle both directly rather than via WM_CONTEXTMENU.
            WM_NCRBUTTONUP => {
                on_context_menu(hwnd, lp);
                LRESULT(0)
            }
            WM_RBUTTONUP if crate::interact::on_right_up(hwnd, lp) => LRESULT(0),
            WM_RBUTTONUP => {
                let mut pt = [POINT {
                    x: (lp.0 & 0xFFFF) as i16 as i32,
                    y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
                }];
                MapWindowPoints(Some(hwnd), None, &mut pt);
                let packed = ((pt[0].y as u16 as isize) << 16) | (pt[0].x as u16 as isize);
                on_context_menu(hwnd, LPARAM(packed));
                LRESULT(0)
            }
            WM_NCRBUTTONDOWN | WM_RBUTTONDOWN | WM_CONTEXTMENU => LRESULT(0),
            WM_MOUSEMOVE => {
                crate::interact::on_mouse_move(hwnd, wp, lp);
                LRESULT(0)
            }
            windows::Win32::UI::Controls::WM_MOUSELEAVE => {
                crate::interact::on_mouse_leave(hwnd);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                crate::interact::on_left_down(hwnd, lp);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                crate::interact::on_left_up(hwnd, wp, lp);
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                crate::interact::on_double_click(hwnd, lp);
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                crate::drag::cancel();
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                crate::interact::on_wheel(hwnd, wp);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
                render(hwnd);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drop_marker_lies_across_a_column_when_items_flow_down() {
        let g = gg_core::ItemGrid::new(Rect::new(0, 0, 300, 500), 100, 100).flowing_down(7);
        // Before item 6 (second column, second row): a horizontal bar at that cell's top.
        let m = marker_rect(&g, 6, 7, 0, 1.0);
        assert_eq!(
            (m.y, m.w > m.h, m.x >= 100 && m.right() <= 200),
            (100 - 1, true, true)
        );
        // After the last item: under it.
        assert_eq!(marker_rect(&g, 7, 7, 0, 1.0).y, 200 - 1);
        // Reading order keeps the vertical bar.
        let flat = gg_core::ItemGrid::new(Rect::new(0, 0, 300, 500), 100, 100);
        let v = marker_rect(&flat, 1, 7, 0, 1.0);
        assert!(v.h > v.w);
    }
}

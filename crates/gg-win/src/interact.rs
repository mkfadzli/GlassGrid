//! Mouse input on a container's content: open, item menu, hover, drag start, wheel scrolling.
use std::cell::Cell;

use gg_core::{clamp_scroll, ItemTarget};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::MapWindowPoints;
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};

use crate::app::{app, App};
use crate::{container, drag, items, launch, menu, tooltip, tray};

thread_local! {
    /// (window, item index) under the mouse; only one container can be hovered at a time.
    static HOVER: Cell<Option<(isize, usize)>> = const { Cell::new(None) };
}

/// HRESULT_FROM_WIN32(ERROR_CANCELLED): the user declined UAC — not an error worth a balloon.
const E_CANCELLED: i32 = 0x8007_04C7_u32 as i32;

fn client_pt(lp: LPARAM) -> POINT {
    POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    }
}

fn to_screen(hwnd: HWND, p: POINT) -> POINT {
    let mut pts = [p];
    // SAFETY: maps within our own window.
    unsafe { MapWindowPoints(Some(hwnd), None, &mut pts) };
    pts[0]
}

/// Item index under a client point.
fn item_at(hwnd: HWND, p: POINT) -> Option<(u64, usize)> {
    let a = app()?;
    let id = container::id_of(hwnd)?;
    let n = items::item_count(&a, id);
    container::item_grid_of(hwnd)
        .hit(n, p.x, p.y, container::scroll_of(&a, id))
        .map(|i| (id, i))
}

pub fn hovered(hwnd: HWND) -> Option<usize> {
    HOVER
        .with(|h| h.get())
        .filter(|(w, _)| *w == hwnd.0 as isize)
        .map(|(_, i)| i)
}

fn set_hover(hwnd: HWND, idx: Option<usize>) {
    let new = idx.map(|i| (hwnd.0 as isize, i));
    let old = HOVER.with(|h| h.replace(new));
    if old != new {
        if let Some((w, _)) = old.filter(|(w, _)| *w != hwnd.0 as isize) {
            let w = HWND(w as *mut _);
            tooltip::set(w, None);
            container::render_now(w);
        }
        tooltip::set(hwnd, idx.and_then(|i| tip_for(hwnd, i)));
        container::render_now(hwnd);
    }
}

/// Tooltip for item `i`: its cell (client px) and its name, marked when the target is gone.
fn tip_for(hwnd: HWND, i: usize) -> Option<(gg_core::Rect, String)> {
    let a = app()?;
    let id = container::id_of(hwnd)?;
    let (item_id, label) = {
        let cfg = a.config.try_borrow().ok()?;
        let it = cfg.container(id)?.items.get(i)?;
        (
            it.id,
            items::label_for(&a, it.id, it.label.as_deref(), &it.target),
        )
    };
    let missing = a
        .icon_state
        .try_borrow()
        .is_ok_and(|s| s.is_missing(item_id));
    let text = if missing {
        format!("{label} (not found)")
    } else {
        label
    };
    let cell = container::item_grid_of(hwnd).cell_rect(i, container::scroll_of(&a, id));
    Some((cell, text))
}

pub fn on_mouse_move(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let p = client_pt(lp);
    let left_down = wp.0 as u32 & MK_LBUTTON.0 != 0;
    drag::on_move(to_screen(hwnd, p), left_down);
    if drag::is_active() {
        set_hover(hwnd, None);
        return;
    }
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: our window; asks for one WM_MOUSELEAVE.
    let _ = unsafe { TrackMouseEvent(&mut tme) };
    set_hover(hwnd, item_at(hwnd, p).map(|(_, i)| i));
}

pub fn on_mouse_leave(hwnd: HWND) {
    if hovered(hwnd).is_some() {
        set_hover(hwnd, None);
    }
}

pub fn on_left_down(hwnd: HWND, lp: LPARAM) {
    tooltip::pop(hwnd);
    let p = client_pt(lp);
    match item_at(hwnd, p) {
        Some((_, i)) => drag::begin(hwnd, i, to_screen(hwnd, p)),
        None => drag::cancel(),
    }
}

pub fn on_left_up(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let ctrl = wp.0 as u32 & MK_CONTROL.0 != 0;
    drag::finish(to_screen(hwnd, client_pt(lp)), ctrl);
}

pub fn on_double_click(hwnd: HWND, lp: LPARAM) {
    let (Some(a), Some((id, i))) = (app(), item_at(hwnd, client_pt(lp))) else {
        return;
    };
    if let Some(it) = items::item_at(&a, id, i) {
        open_item(&a, &it, false);
    }
}

fn open_item(a: &App, it: &gg_core::ItemRef, runas: bool) {
    let name = items::label_for(a, it.id, it.label.as_deref(), &it.target);
    match launch::open(&it.target, runas) {
        Ok(()) => log::info!("opened item {}", it.id),
        Err(e) if e.code().0 == E_CANCELLED => log::info!("open of item {} cancelled", it.id),
        Err(e) => {
            log::warn!("open of item {} failed: {e}", it.id);
            tray::notify(
                a.main.get(),
                "GlassGrid",
                &format!("Couldn't open '{name}': {}", e.message()),
            );
        }
    }
}

/// Right-click on content: the item menu over an item, otherwise the container menu.
/// Returns false when no item was hit (caller shows the container menu).
pub fn on_right_up(hwnd: HWND, lp: LPARAM) -> bool {
    let p = client_pt(lp);
    let (Some(a), Some((id, i))) = (app(), item_at(hwnd, p)) else {
        return false;
    };
    let Some(it) = items::item_at(&a, id, i) else {
        return false;
    };
    let is_path = matches!(it.target, ItemTarget::Path(_));
    let choice = menu::item_menu(
        a.main.get(),
        to_screen(hwnd, p),
        launch::can_runas(&it.target),
        is_path,
    );
    match choice {
        Ok(menu::CMD_OPEN) => open_item(&a, &it, false),
        Ok(menu::CMD_RUNAS) => open_item(&a, &it, true),
        Ok(menu::CMD_LOCATION) => {
            if let Err(e) = launch::open_location(it.target.value()) {
                log::warn!("open location failed: {e}");
                tray::notify(
                    a.main.get(),
                    "GlassGrid",
                    &format!("Couldn't open the location: {}", e.message()),
                );
            }
        }
        Ok(menu::CMD_PROPERTIES) => {
            if let Err(e) = launch::properties(a.main.get(), it.target.value()) {
                log::warn!("properties failed: {e}");
            }
        }
        Ok(menu::CMD_REMOVE) => {
            items::remove(&a, id, i);
            menu::restore_foreground();
            set_hover(hwnd, None);
            container::render_now(hwnd);
        }
        Ok(_) => {}
        Err(e) => log::error!("item menu failed: {e}"),
    }
    true
}

/// Wheel: one notch scrolls one row.
pub fn on_wheel(hwnd: HWND, wp: WPARAM) {
    let (Some(a), Some(id)) = (app(), container::id_of(hwnd)) else {
        return;
    };
    let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
    let g = container::item_grid_of(hwnd);
    let max = g.max_scroll(items::item_count(&a, id));
    let old = container::scroll_of(&a, id);
    let new = clamp_scroll(old - delta * g.cell_h / 120, max);
    if new != old {
        tooltip::pop(hwnd);
        container::set_scroll(&a, id, new);
        set_hover(hwnd, None);
        container::render_now(hwnd);
    }
}

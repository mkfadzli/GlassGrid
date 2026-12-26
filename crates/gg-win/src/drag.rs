//! In-process drag of an item: reorder within a container or move/copy it to another one.
//! Only references move; the files they point at are never touched.
use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, WindowFromPoint, SM_CXDRAG, SM_CYDRAG,
};

use crate::app::{app, App};
use crate::{container, items};

struct Drag {
    src: HWND,
    index: usize,
    start: POINT,
    /// Past the system drag threshold (mouse captured).
    active: bool,
    /// Container currently showing the insert marker.
    over: Option<HWND>,
}

thread_local! {
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
}

/// The container window under a screen point, if it is one of ours.
fn container_at(a: &App, pt: POINT) -> Option<HWND> {
    // SAFETY: plain query.
    let h = unsafe { WindowFromPoint(pt) };
    (a.is_ours(h) && container::id_of(h).is_some()).then_some(h)
}

/// Left button pressed on item `index` (screen point). Nothing happens until it moves far enough.
/// A drag still pending from an earlier press (its release went elsewhere) is cancelled first.
pub fn begin(hwnd: HWND, index: usize, start: POINT) {
    cancel();
    DRAG.with(|d| {
        *d.borrow_mut() = Some(Drag {
            src: hwnd,
            index,
            start,
            active: false,
            over: None,
        });
    });
}

pub fn is_active() -> bool {
    DRAG.with(|d| d.borrow().as_ref().is_some_and(|g| g.active))
}

fn escape_down() -> bool {
    // SAFETY: plain key-state query (Esc cancels, as in Explorer).
    unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000 != 0 }
}

/// Mouse moved to `pt`; `left_down` is the button state carried by the message (MK_LBUTTON).
pub fn on_move(pt: POINT, left_down: bool) {
    // Button already up (released outside our windows), or Esc: the drag is over.
    if !left_down || (is_active() && escape_down()) {
        cancel();
        return;
    }
    let (src, start_now, old, new) = {
        let mut slot = DRAG.with(|d| d.borrow_mut().take());
        let Some(g) = slot.as_mut() else { return };
        let mut start_now = false;
        if !g.active {
            // SAFETY: plain metric queries.
            let (cx, cy) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
            if (pt.x - g.start.x).abs() <= cx && (pt.y - g.start.y).abs() <= cy {
                DRAG.with(|d| *d.borrow_mut() = slot);
                return;
            }
            g.active = true;
            start_now = true;
        }
        let old = g.over;
        let new = app().and_then(|a| container_at(&a, pt));
        g.over = new;
        let src = g.src;
        DRAG.with(|d| *d.borrow_mut() = slot);
        (src, start_now, old, new)
    };
    // Win32 calls below may send messages back to us: no borrow is held here.
    if start_now {
        // SAFETY: our own window (or none in tests); released in finish/cancel.
        unsafe { SetCapture(src) };
    }
    if old != new {
        if let Some(o) = old {
            container::set_drop_marker(o, None);
        }
    }
    if let Some(n) = new {
        container::set_drop_marker(n, Some((pt.x, pt.y)));
    }
}

/// Button released at `pt`. Returns true if a drag was in progress (so it was not a click).
pub fn finish(pt: POINT, ctrl: bool) -> bool {
    let Some(g) = DRAG.with(|d| d.borrow_mut().take()) else {
        return false;
    };
    if !g.active {
        return false;
    }
    if let Some(o) = g.over {
        container::set_drop_marker(o, None);
    }
    // SAFETY: we hold the capture; state already taken so WM_CAPTURECHANGED is a no-op.
    let _ = unsafe { ReleaseCapture() };
    let Some(a) = app() else { return true };
    let (Some(from), Some(target)) = (container::id_of(g.src), container_at(&a, pt)) else {
        return true; // released outside any container: no change
    };
    let Some(to) = container::id_of(target) else {
        return true;
    };
    if from != to && container::is_folder(target) {
        // The Apps box shows a folder: a group's reference dropped on it changes nothing.
        log::info!("group item dropped on a folder box: ignored");
        return true;
    }
    let at = container::insert_index_at(target, (pt.x, pt.y));
    if from == to {
        items::reorder(&a, from, g.index, at);
    } else {
        items::transfer(&a, from, g.index, to, at, ctrl);
        container::render_now(g.src);
    }
    container::render_now(target);
    true
}

/// Esc, lost capture, or window going away.
pub fn cancel() {
    let Some(g) = DRAG.with(|d| d.borrow_mut().take()) else {
        return;
    };
    if let Some(o) = g.over {
        container::set_drop_marker(o, None);
    }
    if g.active {
        // SAFETY: releasing our own capture.
        let _ = unsafe { ReleaseCapture() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending() -> bool {
        DRAG.with(|d| d.borrow().is_some())
    }

    #[test]
    fn move_with_button_up_drops_a_pending_drag() {
        // The release happened outside our windows (no WM_LBUTTONUP): the next move over a
        // container must not revive the drag.
        begin(HWND::default(), 0, POINT { x: 0, y: 0 });
        on_move(POINT { x: 200, y: 200 }, false);
        assert!(!pending());
    }

    #[test]
    fn new_press_cancels_the_previous_drag() {
        begin(HWND::default(), 3, POINT { x: 0, y: 0 });
        on_move(POINT { x: 200, y: 200 }, true); // becomes active (threshold passed)
        assert!(is_active());
        begin(HWND::default(), 1, POINT { x: 5, y: 5 });
        assert!(
            !is_active(),
            "the old active drag (and its capture) must be cancelled"
        );
        assert_eq!(DRAG.with(|d| d.borrow().as_ref().map(|g| g.index)), Some(1));
        cancel();
        assert!(!pending());
    }
}

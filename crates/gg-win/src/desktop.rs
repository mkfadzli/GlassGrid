//! Desktop hosting. Two modes:
//! - `Bottom` (default, documented APIs only): top-level tool windows kept directly above the
//!   desktop window in z-order. Re-asserted on every foreground change and z-order request, so
//!   Show Desktop (Win+D) leaves them visible and normal apps always cover them.
//! - `Attached` (experimental): containers are child windows of the window that hosts the desktop
//!   icons (`SHELLDLL_DefView`'s parent), so they are literally part of the desktop.
use windows::core::w;
use windows::core::BOOL;
use windows::Win32::Foundation::HWND;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetAncestor, GetParent, GetWindow, GetWindowLongPtrW,
    IsWindow, SetWindowPos, GA_ROOT, GWL_EXSTYLE, GW_HWNDPREV, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, WS_EX_TOPMOST,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    Bottom,
    Attached,
}

/// Resolved desktop windows for the running Explorer instance.
#[derive(Debug, Clone, Copy, Default)]
pub struct DesktopWindows {
    /// `SHELLDLL_DefView` (desktop icons view).
    pub defview: HWND,
    /// Its parent: `Progman` (24H2+ or no wallpaper engine) or a `WorkerW`.
    pub icons_parent: HWND,
    /// Top-level desktop window that contains the icons.
    pub root: HWND,
}

/// Locate the desktop icon host. Does not send any undocumented messages.
pub fn find_desktop() -> Option<DesktopWindows> {
    // SAFETY: window lookups with static class names.
    unsafe {
        let progman = FindWindowW(w!("Progman"), None).ok()?;
        let mut defview =
            FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), None).unwrap_or_default();
        if defview.is_invalid() {
            unsafe extern "system" fn cb(top: HWND, out: LPARAM) -> BOOL {
                // SAFETY: out points at the HWND below for the duration of EnumWindows.
                let dv = unsafe { FindWindowExW(Some(top), None, w!("SHELLDLL_DefView"), None) }
                    .unwrap_or_default();
                if !dv.is_invalid() {
                    unsafe { *(out.0 as *mut HWND) = dv };
                    return false.into();
                }
                true.into()
            }
            let _ = EnumWindows(Some(cb), LPARAM(&mut defview as *mut HWND as isize));
        }
        if defview.is_invalid() {
            return None;
        }
        let icons_parent = GetParent(defview).ok()?;
        let root = GetAncestor(defview, GA_ROOT);
        Some(DesktopWindows {
            defview,
            icons_parent,
            root,
        })
    }
}

/// The window our containers should sit directly *below* (i.e. the first non-GlassGrid window
/// above the desktop root). `None` means "top of the z-order".
pub fn insert_after_for_bottom(
    desk: &DesktopWindows,
    is_ours: impl Fn(HWND) -> bool,
) -> Option<HWND> {
    // SAFETY: GetWindow walks the z-order; stale handles simply end the walk.
    let mut prev = unsafe { GetWindow(desk.root, GW_HWNDPREV) }.ok();
    while let Some(p) = prev {
        // Inserting below a topmost window would make ours topmost too (e.g. taskbar during Win+D).
        if !is_ours(p) && !is_topmost(p) {
            return Some(p);
        }
        prev = unsafe { GetWindow(p, GW_HWNDPREV) }.ok();
    }
    None
}

/// Place `hwnd` directly above the desktop root without activating it.
pub fn is_alive(hwnd: HWND) -> bool {
    // SAFETY: IsWindow accepts any handle value.
    unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

fn is_topmost(hwnd: HWND) -> bool {
    // SAFETY: reading window styles of any window is allowed.
    (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & WS_EX_TOPMOST.0 as isize) != 0
}

pub fn place_above_desktop(hwnd: HWND, after: HWND) {
    // SAFETY: hwnd is our window; flags prevent move/size/activation.
    let r = unsafe {
        SetWindowPos(
            hwnd,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    };
    if let Err(e) = r {
        log::warn!("place_above_desktop failed: {e}");
    }
}

pub fn is_desktop_class(class: &str) -> bool {
    class == "Progman" || class == "WorkerW"
}

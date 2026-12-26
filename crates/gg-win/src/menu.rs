//! Popup menus for containers and items.
use std::cell::Cell;

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetForegroundWindow, IsWindow, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, MENU_ITEM_FLAGS, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

thread_local! {
    static PREVIOUS_FG: Cell<isize> = const { Cell::new(0) };
}

/// Give the foreground back to the window that had it before the last menu (if it still
/// exists). Used when a menu is dismissed or its command opens no window of its own.
pub fn restore_foreground() {
    let prev = HWND(PREVIOUS_FG.with(|p| p.replace(0)) as *mut _);
    // SAFETY: plain window queries; we are the foreground process right now, so this is allowed.
    unsafe {
        if !prev.is_invalid() && IsWindow(Some(prev)).as_bool() {
            let _ = SetForegroundWindow(prev);
        }
    }
}

/// A menu line: `Some((id, text, enabled))`, or `None` for a separator.
pub type Entry<'a> = Option<(u32, &'a str, bool)>;

/// Show a popup menu at `pt` (screen px) owned by `owner`; returns the chosen id, 0 if none.
pub fn popup(owner: HWND, pt: POINT, entries: &[Entry]) -> Result<u32> {
    // SAFETY: the menu is created, shown and destroyed here; strings outlive the AppendMenuW calls.
    unsafe {
        let m = CreatePopupMenu()?;
        let shown = (|| -> Result<u32> {
            for e in entries {
                match e {
                    None => AppendMenuW(m, MF_SEPARATOR, 0, None)?,
                    Some((id, text, enabled)) => {
                        let w: Vec<u16> = text.encode_utf16().chain([0]).collect();
                        let flags: MENU_ITEM_FLAGS = if *enabled {
                            MF_STRING
                        } else {
                            MF_STRING | MF_GRAYED
                        };
                        AppendMenuW(m, flags, *id as usize, PCWSTR(w.as_ptr()))?
                    }
                }
            }
            // Required so the menu closes when the user clicks elsewhere (documented TrackPopupMenu
            // caveat). Remember who had the foreground so it can be handed back.
            PREVIOUS_FG.with(|p| p.set(GetForegroundWindow().0 as isize));
            let _ = SetForegroundWindow(owner);
            let cmd = TrackPopupMenu(
                m,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                None,
                owner,
                None,
            );
            let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
            if cmd.0 == 0 {
                restore_foreground();
            }
            Ok(cmd.0 as u32)
        })();
        let _ = DestroyMenu(m);
        shown
    }
}

pub const CMD_RENAME: u32 = 100;
pub const CMD_DELETE: u32 = 101;
pub const CMD_NEW: u32 = 102;

pub fn container_menu(owner: HWND, pt: POINT) -> Result<u32> {
    popup(
        owner,
        pt,
        &[
            Some((CMD_RENAME, "Rename…", true)),
            Some((CMD_DELETE, "Delete container", true)),
            None,
            Some((CMD_NEW, "New container", true)),
        ],
    )
}

pub const CMD_OPEN: u32 = 110;
pub const CMD_RUNAS: u32 = 111;
pub const CMD_LOCATION: u32 = 112;
pub const CMD_PROPERTIES: u32 = 113;
pub const CMD_REMOVE: u32 = 114;

/// Item menu. "Remove from container" drops only the reference; the file stays where it is.
pub fn item_menu(owner: HWND, pt: POINT, runas: bool, is_path: bool) -> Result<u32> {
    let mut entries: Vec<Entry> = vec![Some((CMD_OPEN, "&Open", true))];
    if runas {
        entries.push(Some((CMD_RUNAS, "Run as &administrator", true)));
    }
    if is_path {
        entries.push(Some((CMD_LOCATION, "Open file &location", true)));
        entries.push(Some((CMD_PROPERTIES, "P&roperties", true)));
    }
    entries.push(None);
    entries.push(Some((CMD_REMOVE, "Re&move from container", true)));
    popup(owner, pt, &entries)
}

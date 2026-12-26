//! Popup menus for containers (and, later, items).
use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, PostMessageW, SetForegroundWindow, TrackPopupMenu,
    MENU_ITEM_FLAGS, MF_GRAYED, MF_SEPARATOR, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_NULL,
};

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
            // Required so the menu closes when the user clicks elsewhere (documented TrackPopupMenu caveat).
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

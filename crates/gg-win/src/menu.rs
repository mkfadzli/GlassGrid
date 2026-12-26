//! Popup menus for containers and items.
use std::cell::Cell;

use gg_core::ThemeId;
use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetForegroundWindow, IsWindow, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, HMENU, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TRACK_POPUP_MENU_FLAGS,
    WM_NULL,
};

thread_local! {
    static PREVIOUS_FG: Cell<isize> = const { Cell::new(0) };
    /// The container previewing themes while its menu is open (0 = none).
    static PREVIEW_TARGET: Cell<isize> = const { Cell::new(0) };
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
    // SAFETY: the menu is created here and destroyed once shown.
    unsafe {
        let m = CreatePopupMenu()?;
        let shown = append(m, entries).and_then(|_| track(owner, pt, m, TPM_NONOTIFY));
        let _ = DestroyMenu(m);
        shown
    }
}

/// Append menu lines; `checked` ticks the line with that id.
fn append(m: HMENU, entries: &[Entry]) -> Result<()> {
    append_checked(m, entries, 0)
}

fn append_checked(m: HMENU, entries: &[Entry], checked: u32) -> Result<()> {
    for e in entries {
        // SAFETY: `m` is a live menu; the string outlives the call (AppendMenuW copies it).
        unsafe {
            match e {
                None => AppendMenuW(m, MF_SEPARATOR, 0, None)?,
                Some((id, text, enabled)) => {
                    let w: Vec<u16> = text.encode_utf16().chain([0]).collect();
                    let mut flags: MENU_ITEM_FLAGS = MF_STRING;
                    if !*enabled {
                        flags |= MF_GRAYED;
                    }
                    if *id == checked {
                        flags |= MF_CHECKED;
                    }
                    AppendMenuW(m, flags, *id as usize, PCWSTR(w.as_ptr()))?
                }
            }
        }
    }
    Ok(())
}

/// Show `m` and return the chosen id (0 if none). `extra` adds TrackPopupMenu flags.
fn track(owner: HWND, pt: POINT, m: HMENU, extra: TRACK_POPUP_MENU_FLAGS) -> Result<u32> {
    // SAFETY: plain window/menu calls on live handles.
    unsafe {
        // Required so the menu closes when the user clicks elsewhere (documented TrackPopupMenu
        // caveat). Remember who had the foreground so it can be handed back.
        PREVIOUS_FG.with(|p| p.set(GetForegroundWindow().0 as isize));
        let _ = SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | extra,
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
    }
}

/// `WM_MENUSELECT` on the menu owner: preview the highlighted theme on the target container.
/// A non-theme line or the menu closing (`HIWORD == 0xFFFF`) clears it. The "Theme" line itself
/// leaves it as is: Windows re-reports that parent line while the pointer is in its submenu.
pub fn on_menu_select(wp: WPARAM) {
    let target = PREVIEW_TARGET.with(Cell::get);
    if target == 0 {
        return;
    }
    let (item, flags) = ((wp.0 & 0xFFFF) as u32, ((wp.0 >> 16) & 0xFFFF) as u32);
    if flags != 0xFFFF && flags & MF_POPUP.0 != 0 {
        return;
    }
    let theme = if flags == 0xFFFF {
        None
    } else {
        theme_for_cmd(item)
    };
    crate::container::set_preview(HWND(target as *mut _), theme);
}

pub const CMD_RENAME: u32 = 100;
pub const CMD_DELETE: u32 = 101;
pub const CMD_NEW: u32 = 102;
pub const CMD_THEME_BASE: u32 = 200;
pub const CMD_THEME_ALL: u32 = 220;

/// The theme a Theme-submenu command stands for (`None` for any other command).
pub fn theme_for_cmd(cmd: u32) -> Option<ThemeId> {
    cmd.checked_sub(CMD_THEME_BASE)
        .and_then(|i| ThemeId::ALL.get(i as usize).copied())
}

/// The container menu with its Theme submenu. While it is open, highlighting a theme previews
/// it on `target`. The preview is cleared before this returns, except when a theme was chosen:
/// then the caller saves it and calls `container::set_preview(target, None)`.
pub const CMD_PASTE: u32 = 103;
pub const CMD_OPEN_FOLDER: u32 = 104;
pub const CMD_REFRESH: u32 = 105;

/// `folder`: for a folder box, `Some(can_paste)` adds Paste, Open folder and Refresh.
pub fn container_menu(
    owner: HWND,
    pt: POINT,
    current: ThemeId,
    target: HWND,
    folder: Option<bool>,
) -> Result<u32> {
    let names: Vec<(u32, &str)> = ThemeId::ALL
        .iter()
        .enumerate()
        .map(|(i, t)| (CMD_THEME_BASE + i as u32, t.name()))
        .collect();
    let mut themes: Vec<Entry> = names.iter().map(|(id, n)| Some((*id, *n, true))).collect();
    themes.push(None);
    themes.push(Some((CMD_THEME_ALL, "Apply to all containers", true)));
    let current_cmd = ThemeId::ALL
        .iter()
        .position(|t| *t == current)
        .map_or(0, |i| CMD_THEME_BASE + i as u32);
    // SAFETY: both menus are created here; DestroyMenu on the parent also destroys the submenu.
    unsafe {
        let m = CreatePopupMenu()?;
        let shown = (|| -> Result<u32> {
            let sub = CreatePopupMenu()?;
            if let Err(e) = append_checked(sub, &themes, current_cmd) {
                let _ = DestroyMenu(sub);
                return Err(e);
            }
            if let Some(can_paste) = folder {
                append(
                    m,
                    &[
                        Some((CMD_PASTE, "Paste", can_paste)),
                        Some((CMD_OPEN_FOLDER, "Open folder", true)),
                        Some((CMD_REFRESH, "Refresh", true)),
                        None,
                    ],
                )?;
            }
            append(m, &[Some((CMD_RENAME, "Rename…", true))])?;
            let label: Vec<u16> = "Theme".encode_utf16().chain([0]).collect();
            if let Err(e) = AppendMenuW(m, MF_POPUP, sub.0 as usize, PCWSTR(label.as_ptr())) {
                let _ = DestroyMenu(sub);
                return Err(e);
            }
            append(
                m,
                &[
                    Some((CMD_DELETE, "Delete container", true)),
                    None,
                    Some((CMD_NEW, "New container", true)),
                ],
            )?;
            PREVIEW_TARGET.with(|t| t.set(target.0 as isize));
            // No TPM_NONOTIFY: the owner needs WM_MENUSELECT for the live preview.
            let r = track(owner, pt, m, TRACK_POPUP_MENU_FLAGS(0));
            PREVIEW_TARGET.with(|t| t.set(0));
            // A chosen theme keeps its preview until the caller has saved it (no flash of the
            // old look); anything else drops the preview now.
            if !matches!(r, Ok(c) if theme_for_cmd(c).is_some()) {
                crate::container::set_preview(target, None);
            }
            r
        })();
        let _ = DestroyMenu(m);
        shown
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_commands_map_back() {
        for (i, id) in ThemeId::ALL.iter().enumerate() {
            assert_eq!(theme_for_cmd(CMD_THEME_BASE + i as u32), Some(*id));
        }
        assert_eq!(theme_for_cmd(CMD_THEME_ALL), None);
        assert_eq!(theme_for_cmd(CMD_RENAME), None);
        assert_eq!(theme_for_cmd(CMD_THEME_BASE + 9), None);
        assert_eq!(theme_for_cmd(0), None);
    }
}

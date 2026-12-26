//! Notification-area icon and its menu.
use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, SetForegroundWindow,
    TrackPopupMenu, IDI_APPLICATION, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
};

pub const WM_APP_TRAY: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

pub const CMD_STARTUP: u32 = 10;
pub const CMD_EXIT: u32 = 11;
pub const CMD_NEW_CONTAINER: u32 = 12;
pub const CMD_AUTO_MOVE: u32 = 13;
pub const CMD_PUT_BACK: u32 = 14;
pub const CMD_UPDATE: u32 = 15;

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        // SAFETY: stock icon.
        hIcon: unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default(),
        ..Default::default()
    };
    for (d, s) in nid.szTip.iter_mut().zip("GlassGrid".encode_utf16()) {
        *d = s;
    }
    nid
}

pub fn add(hwnd: HWND) {
    // SAFETY: nid fully initialized.
    if !unsafe { Shell_NotifyIconW(NIM_ADD, &data(hwnd)) }.as_bool() {
        log::warn!("tray icon add failed (Explorer not ready?)");
    }
}

pub fn remove(hwnd: HWND) {
    // SAFETY: as above.
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data(hwnd)) };
}

/// Show the tray menu at the cursor; returns the chosen command id (0 = none).
pub fn show_menu(hwnd: HWND, startup_on: bool, auto_move: bool, host_label: &str) -> Result<u32> {
    // SAFETY: menu is created, used and destroyed here; hwnd is our hidden owner window.
    unsafe {
        let m = CreatePopupMenu()?;
        let label: Vec<u16> = format!("Host mode: {host_label}")
            .encode_utf16()
            .chain([0])
            .collect();
        AppendMenuW(
            m,
            MF_STRING | MF_GRAYED,
            0,
            windows::core::PCWSTR(label.as_ptr()),
        )?;
        AppendMenuW(m, MF_SEPARATOR, 0, None)?;
        AppendMenuW(
            m,
            MF_STRING,
            CMD_NEW_CONTAINER as usize,
            w!("New container"),
        )?;
        let flags = if startup_on {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        AppendMenuW(m, flags, CMD_STARTUP as usize, w!("Start with Windows"))?;
        AppendMenuW(m, MF_SEPARATOR, 0, None)?;
        let flags = if auto_move {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        AppendMenuW(
            m,
            flags,
            CMD_AUTO_MOVE as usize,
            w!("Move new app shortcuts into Apps"),
        )?;
        AppendMenuW(
            m,
            MF_STRING,
            CMD_PUT_BACK as usize,
            w!("Put app shortcuts back on the desktop"),
        )?;
        AppendMenuW(m, MF_SEPARATOR, 0, None)?;
        let update: Vec<u16> = format!("Update GlassGrid (you have {})", crate::update::VERSION)
            .encode_utf16()
            .chain([0])
            .collect();
        AppendMenuW(
            m,
            MF_STRING,
            CMD_UPDATE as usize,
            windows::core::PCWSTR(update.as_ptr()),
        )?;
        AppendMenuW(m, MF_STRING, CMD_EXIT as usize, w!("Exit"))?;
        let mut pt = POINT::default();
        GetCursorPos(&mut pt)?;
        // Required so the menu closes when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(m);
        Ok(cmd.0 as u32)
    }
}

/// Show a balloon notification from the tray icon.
pub fn notify(hwnd: HWND, title: &str, text: &str) {
    let mut nid = data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    for (d, s) in nid
        .szInfoTitle
        .iter_mut()
        .zip(title.encode_utf16().take(63))
    {
        *d = s;
    }
    for (d, s) in nid.szInfo.iter_mut().zip(text.encode_utf16().take(255)) {
        *d = s;
    }
    // SAFETY: nid fully initialized with the existing icon's id.
    if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) }.as_bool() {
        log::warn!("tray notification failed: {text}");
    }
}

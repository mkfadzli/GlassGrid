//! A small modal text prompt (used for renaming). Containers never take focus, so typing needs
//! a real activated window; this is an ordinary top-level window with standard controls.
use std::cell::{Cell, RefCell};

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::COLOR_BTNFACE;
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, GetMonitorInfoW, MonitorFromPoint, HFONT, HGDIOBJ,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETSEL};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("GlassGridPrompt");
const ID_EDIT: i32 = 1001;
// Button ids are the standard IDOK/IDCANCEL so IsDialogMessage maps Enter/Esc to them.
const ID_OK: i32 = 1;
const ID_CANCEL: i32 = 2;

thread_local! {
    static DONE: Cell<bool> = const { Cell::new(false) };
    static RESULT: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: standard message handling for our own window and its child controls.
    unsafe {
        match msg {
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as i32;
                if id == ID_OK {
                    if let Ok(edit) = GetDlgItem(Some(hwnd), ID_EDIT) {
                        let mut buf = [0u16; 256];
                        let n = GetWindowTextW(edit, &mut buf).max(0) as usize;
                        RESULT
                            .with(|r| *r.borrow_mut() = Some(String::from_utf16_lossy(&buf[..n])));
                    }
                    let _ = DestroyWindow(hwnd);
                } else if id == ID_CANCEL {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                DONE.with(|d| d.set(true));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn message_font() -> Option<HFONT> {
    let mut ncm = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: ncm is sized; CreateFontIndirectW copies the LOGFONT.
    unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            Some(&mut ncm as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
        let f = CreateFontIndirectW(&ncm.lfMessageFont);
        (!f.is_invalid()).then_some(f)
    }
}

/// Ask for a line of text. Returns `None` on Cancel/Esc/close; the text is trimmed by the caller.
pub fn prompt_text(
    caption: &str,
    label: &str,
    initial: &str,
    max_chars: u32,
) -> Result<Option<String>> {
    DONE.with(|d| d.set(false));
    RESULT.with(|r| *r.borrow_mut() = None);
    // SAFETY: window class/creation and a nested message loop on the UI thread; every handle
    // created here is destroyed before returning (the font after its window).
    unsafe {
        let hinst = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                (COLOR_BTNFACE.0 + 1) as isize as _,
            ),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc); // 0 when already registered by an earlier prompt: fine
        let s = GetDpiForSystem().max(96) as f32 / 96.0;
        let px = |d: f32| (d * s).round() as i32;
        let (w, h) = (px(380.0), px(150.0));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY), &mut mi);
        let wa = mi.rcWork;
        let x = (pt.x - w / 2).clamp(wa.left, (wa.right - w).max(wa.left));
        let y = (pt.y - h / 2).clamp(wa.top, (wa.bottom - h).max(wa.top));
        let cap = wide(caption);
        let dlg = CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_TOPMOST,
            CLASS,
            PCWSTR(cap.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )?;
        let font = message_font();
        let child = |class: PCWSTR,
                     text: &str,
                     style: WINDOW_STYLE,
                     ex: WINDOW_EX_STYLE,
                     r: (f32, f32, f32, f32),
                     id: i32| {
            let t = wide(text);
            let c = CreateWindowExW(
                ex,
                class,
                PCWSTR(t.as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                px(r.0),
                px(r.1),
                px(r.2),
                px(r.3),
                Some(dlg),
                Some(HMENU(id as isize as _)),
                Some(hinst),
                None,
            );
            if let (Ok(c), Some(f)) = (&c, font) {
                SendMessageW(*c, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
            }
            c
        };
        child(
            w!("STATIC"),
            label,
            WINDOW_STYLE(0),
            WINDOW_EX_STYLE(0),
            (14.0, 12.0, 340.0, 20.0),
            -1,
        )?;
        let edit = child(
            w!("EDIT"),
            initial,
            WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            (14.0, 36.0, 340.0, 24.0),
            ID_EDIT,
        )?;
        child(
            w!("BUTTON"),
            "OK",
            WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            WINDOW_EX_STYLE(0),
            (184.0, 74.0, 82.0, 26.0),
            ID_OK,
        )?;
        child(
            w!("BUTTON"),
            "Cancel",
            WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            WINDOW_EX_STYLE(0),
            (272.0, 74.0, 82.0, 26.0),
            ID_CANCEL,
        )?;
        SendMessageW(
            edit,
            EM_SETLIMITTEXT,
            Some(WPARAM(max_chars as usize)),
            None,
        );
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let _ = ShowWindow(dlg, SW_SHOW);
        let _ = SetForegroundWindow(dlg);
        let _ = SetFocus(Some(edit));

        let mut msg = MSG::default();
        let mut quit = None;
        while !DONE.with(Cell::get) {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                quit = Some(msg.wParam.0 as i32); // app is exiting: re-post after closing
                let _ = DestroyWindow(dlg);
                break;
            }
            if !IsDialogMessageW(dlg, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if let Some(f) = font {
            let _ = DeleteObject(HGDIOBJ(f.0));
        }
        if let Some(code) = quit {
            PostQuitMessage(code);
            return Ok(None);
        }
    }
    Ok(RESULT.with(|r| r.borrow_mut().take()))
}

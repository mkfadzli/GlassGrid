//! Item names on hover: one standard Windows tooltip per container, created on first use.
//! The tooltip watches the container's mouse messages itself (`TTF_SUBCLASS`) and shows after
//! the system hover delay; we only move its single "tool" rectangle to the hovered cell.
use std::cell::RefCell;
use std::collections::HashMap;

use gg_core::Rect;
use windows::core::PWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, TOOLTIPS_CLASSW, TTF_SUBCLASS,
    TTM_ADDTOOLW, TTM_NEWTOOLRECTW, TTM_POP, TTM_SETMAXTIPWIDTH, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP,
    TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SendMessageW, CW_USEDEFAULT, WINDOW_STYLE, WS_EX_TOPMOST,
    WS_POPUP,
};

const TOOL_ID: usize = 1;
const MAX_WIDTH_PX: isize = 480;

thread_local! {
    /// container window → its tooltip window.
    static TIPS: RefCell<HashMap<isize, isize>> = RefCell::new(HashMap::new());
    static INIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn info(owner: HWND, rect: RECT, text: &mut [u16]) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_SUBCLASS,
        hwnd: owner,
        uId: TOOL_ID,
        rect,
        lpszText: PWSTR(text.as_mut_ptr()),
        ..Default::default()
    }
}

fn create(owner: HWND) -> Option<HWND> {
    // SAFETY: standard comctl32 setup and window creation on the UI thread; the tool info
    // struct and its text buffer outlive the SendMessageW calls that read them.
    unsafe {
        if !INIT.with(|i| i.replace(true)) {
            let icc = INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_WIN95_CLASSES,
            };
            let _ = InitCommonControlsEx(&icc);
        }
        // ALWAYSTIP: containers are never the active window; without it the tip never shows.
        let style = WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX);
        let tip = CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            None,
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            Some(owner),
            None,
            None,
            None,
        )
        .map_err(|e| log::error!("tooltip creation failed: {e}"))
        .ok()?;
        let mut empty = [0u16];
        let ti = info(owner, RECT::default(), &mut empty);
        SendMessageW(
            tip,
            TTM_ADDTOOLW,
            None,
            Some(LPARAM(&ti as *const _ as isize)),
        );
        SendMessageW(tip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(MAX_WIDTH_PX)));
        Some(tip)
    }
}

fn tip_of(owner: HWND, create_if_missing: bool) -> Option<HWND> {
    let key = owner.0 as isize;
    if let Some(t) = TIPS.with(|m| m.borrow().get(&key).copied()) {
        return Some(HWND(t as *mut _));
    }
    if !create_if_missing {
        return None;
    }
    let t = create(owner)?;
    TIPS.with(|m| m.borrow_mut().insert(key, t.0 as isize));
    Some(t)
}

/// Point the tooltip at `cell` (client px) with `text`, or switch it off (`None`).
pub fn set(owner: HWND, cell: Option<(Rect, String)>) {
    let (rect, text) = match cell {
        Some((r, t)) => (
            RECT {
                left: r.x,
                top: r.y,
                right: r.right(),
                bottom: r.bottom(),
            },
            t,
        ),
        None => (RECT::default(), String::new()),
    };
    let Some(tip) = tip_of(owner, !text.is_empty()) else {
        return;
    };
    let mut buf: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let ti = info(owner, rect, &mut buf);
    // SAFETY: our tooltip window; `ti` and `buf` live across these synchronous sends.
    unsafe {
        if text.is_empty() {
            SendMessageW(tip, TTM_POP, None, None);
        }
        let lp = Some(LPARAM(&ti as *const _ as isize));
        SendMessageW(tip, TTM_NEWTOOLRECTW, None, lp);
        SendMessageW(tip, TTM_UPDATETIPTEXTW, None, lp);
    }
}

/// Hide the tooltip now (press, drag, scroll).
pub fn pop(owner: HWND) {
    if let Some(tip) = tip_of(owner, false) {
        // SAFETY: our tooltip window.
        unsafe { SendMessageW(tip, TTM_POP, Some(WPARAM(0)), Some(LPARAM(0))) };
    }
}

/// The container is being destroyed: destroy its tooltip and forget it.
pub fn forget(owner: HWND) {
    if let Some(t) = TIPS.with(|m| m.borrow_mut().remove(&(owner.0 as isize))) {
        // SAFETY: the tooltip we created for this owner.
        let _ = unsafe { DestroyWindow(HWND(t as *mut _)) };
    }
}

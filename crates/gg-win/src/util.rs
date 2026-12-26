//! Small Win32 helpers shared across modules.
use windows::core::BOOL;
use windows::core::PWSTR;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;

use gg_core::Rect;

pub fn rect_from(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: buffer is valid for its full length; GetClassNameW writes at most len chars.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Take ownership of a CoTaskMem-allocated wide string and free it.
pub fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: p is a valid NUL-terminated string allocated by COM; freed exactly once here.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Work areas (screen minus taskbar) of every monitor, in physical pixels.
pub fn work_areas() -> Vec<Rect> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: data is the &mut Vec<Rect> passed below, alive for the enumeration.
        let out = unsafe { &mut *(data.0 as *mut Vec<Rect>) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: mi is initialized with its size.
        if unsafe { GetMonitorInfoW(m, &mut mi) }.as_bool() {
            out.push(rect_from(mi.rcWork));
        }
        true.into()
    }
    let mut v: Vec<Rect> = Vec::new();
    // SAFETY: callback only runs during this call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// System DPI (the primary monitor's), for sizes chosen before a window exists.
pub fn system_dpi() -> u32 {
    // SAFETY: no arguments.
    unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() }.max(96)
}

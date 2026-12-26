//! Phase 1 experiment: does DWM's system acrylic backdrop keep rendering on windows that are
//! inactive or can never be activated (like GlassGrid containers)? Opens two windows:
//! 1. a normal activatable window, 2. a never-activating tool popup — both with acrylic.
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, FillRect, GetStockObject, BLACK_BRUSH, HBRUSH, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("GlassGridAcrylicProbe");

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: standard paint handling on our own window.
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                // Black GDI pixels are transparent over an extended DWM frame → backdrop shows.
                FillRect(dc, &ps.rcPaint, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEACTIVATE
                if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE.0 as isize != 0 =>
            {
                LRESULT(MA_NOACTIVATE as isize)
            }
            WM_NCHITTEST
                if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE.0 as isize != 0 =>
            {
                LRESULT(HTCAPTION as isize)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn apply_acrylic(hwnd: HWND) -> Result<()> {
    // SAFETY: attribute values are correctly sized i32/BOOL values.
    unsafe {
        let dark: i32 = 1;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as _,
            4,
        )?;
        let bd = DWMSBT_TRANSIENTWINDOW;
        DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &bd as *const _ as _, 4)?;
        DwmExtendFrameIntoClientArea(
            hwnd,
            &MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            },
        )?;
    }
    Ok(())
}

pub fn open() -> Result<()> {
    // SAFETY: class registration and window creation on the UI thread.
    unsafe {
        let hinst = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let a = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("Acrylic probe 1 - normal window"),
            WS_OVERLAPPEDWINDOW,
            200,
            500,
            420,
            260,
            None,
            None,
            Some(hinst),
            None,
        )?;
        let b = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("Acrylic probe 2 - never active"),
            WS_POPUP | WS_THICKFRAME,
            660,
            500,
            420,
            260,
            None,
            None,
            Some(hinst),
            None,
        )?;
        for h in [a, b] {
            if let Err(e) = apply_acrylic(h) {
                log::warn!("acrylic attribute failed: {e}");
            }
        }
        let _ = ShowWindow(a, SW_SHOW);
        let _ = ShowWindow(b, SW_SHOWNOACTIVATE);
        log::info!("acrylic probe open: probe1={:?} probe2={:?}", a.0, b.0);
    }
    Ok(())
}

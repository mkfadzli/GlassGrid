//! "Start with Windows": a per-user Run value (no admin required).
use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("GlassGrid");

pub fn is_enabled() -> bool {
    // SAFETY: querying existence only; null buffers are allowed.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    }
    .is_ok()
}

pub fn set_enabled(enable: bool) -> windows::core::Result<()> {
    if !enable {
        // SAFETY: plain registry call with static strings.
        return unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) }.ok();
    }
    let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
    let cmd: Vec<u16> = format!("\"{}\"", exe.display())
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: cmd is a NUL-terminated UTF-16 buffer; size passed in bytes.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            REG_SZ.0,
            Some(cmd.as_ptr() as *const _),
            (cmd.len() * 2) as u32,
        )
    }
    .ok()
}

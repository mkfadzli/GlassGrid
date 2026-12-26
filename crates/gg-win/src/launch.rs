//! Opening items: only ever on an explicit user action (double-click or menu), never on drop.
use gg_core::{runas_eligible, ItemTarget};
use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ILFree, IShellLinkW, SHObjectProperties, SHOpenFolderAndSelectItems, SHParseDisplayName,
    ShellExecuteExW, ShellLink, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW,
    SHOP_FILEPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, SW_SHOWNORMAL};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A shell PIDL freed on drop.
struct Pidl(*mut ITEMIDLIST);

impl Pidl {
    fn parse(name: &str) -> Result<Pidl> {
        let n = wide(name);
        let mut p = std::ptr::null_mut();
        // SAFETY: NUL-terminated name; on success we own the PIDL (freed in Drop).
        unsafe { SHParseDisplayName(PCWSTR(n.as_ptr()), None, &mut p, 0, None)? };
        Ok(Pidl(p))
    }
}

impl Drop for Pidl {
    fn drop(&mut self) {
        // SAFETY: allocated by SHParseDisplayName and not freed elsewhere.
        unsafe { ILFree(Some(self.0)) };
    }
}

/// Open (or run elevated) an item. GlassGrid never activates itself, so it first lets the
/// launched process take the foreground.
pub fn open(t: &ItemTarget, runas: bool) -> Result<()> {
    // SAFETY: plain Win32 call; failure only means the new window may open behind.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let file = wide(t.value());
    let dir = match t {
        ItemTarget::Path(p) => std::path::Path::new(p)
            .parent()
            .map(|d| wide(&d.to_string_lossy())),
        ItemTarget::Shell(_) => None,
    };
    let pidl = match t {
        ItemTarget::Shell(s) => Some(Pidl::parse(s)?),
        ItemTarget::Path(_) => None,
    };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI
            | if pidl.is_some() {
                SEE_MASK_INVOKEIDLIST
            } else {
                0
            },
        lpVerb: if runas { w!("runas") } else { PCWSTR::null() },
        lpFile: if pidl.is_some() {
            PCWSTR::null()
        } else {
            PCWSTR(file.as_ptr())
        },
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        lpIDList: pidl.as_ref().map_or(std::ptr::null_mut(), |p| p.0.cast()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every pointer in `info` outlives the call.
    unsafe { ShellExecuteExW(&mut info) }
}

/// Explorer window on the item's folder with the item selected.
pub fn open_location(path: &str) -> Result<()> {
    // SAFETY: as in `open`.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let pidl = Pidl::parse(path)?;
    // SAFETY: valid absolute PIDL; with no child list the item itself is selected.
    unsafe { SHOpenFolderAndSelectItems(pidl.0, None, 0) }
}

/// The shell's Properties dialog (it runs in our process but on its own thread).
pub fn properties(owner: HWND, path: &str) -> Result<()> {
    let p = wide(path);
    // SAFETY: NUL-terminated path; the dialog copies it.
    let ok = unsafe { SHObjectProperties(Some(owner), SHOP_FILEPATH, PCWSTR(p.as_ptr()), None) };
    if ok.as_bool() {
        Ok(())
    } else {
        Err(windows::core::Error::from_thread())
    }
}

/// Whether "Run as administrator" makes sense: an executable, or a shortcut to one.
pub fn can_runas(t: &ItemTarget) -> bool {
    let ItemTarget::Path(p) = t else {
        return false;
    };
    if runas_eligible(p) {
        return true;
    }
    let is_lnk = std::path::Path::new(p)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    is_lnk && link_target(p).is_some_and(|target| runas_eligible(&target))
}

/// Resolve a shortcut's target path without touching the shortcut (read-only load).
pub fn link_target(lnk: &str) -> Option<String> {
    // SAFETY: in-proc COM object on the UI (STA) thread; buffers sized for MAX_PATH-long paths.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let p = wide(lnk);
        file.Load(PCWSTR(p.as_ptr()), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        (len > 0).then(|| String::from_utf16_lossy(&buf[..len]))
    }
}

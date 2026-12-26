//! Windows' own shell operations for the Apps box: the real context menu, clipboard verbs, drag
//! out, and file moves/copies/deletes through `IFileOperation` (progress, conflicts, Recycle Bin).
//!
//! All calls run on the UI (STA) thread. Menus and file operations pump messages, so callers must
//! not hold an `App.config` borrow across them.
use std::cell::RefCell;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{Interface, Result, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_SFUIObject, BHID_SFViewObject, FileOperation, IContextMenu,
    IContextMenu2, IContextMenu3, IFileOperation, ILFree, IShellItem, IShellItemArray,
    SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
    SHParseDisplayName, CMF_CANRENAME, CMF_EXTENDEDVERBS, CMF_NORMAL, CMIC_MASK_PTINVOKE,
    CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, FILEOPERATION_FLAGS, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, GCS_VERBW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, SetForegroundWindow, TrackPopupMenuEx, SW_SHOWNORMAL,
    TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

const FIRST_CMD: u32 = 1;
const LAST_CMD: u32 = 0x7FFF;

thread_local! {
    /// The shell menu being shown: owner-drawn submenus ("Open with", "Send to") need its
    /// window messages forwarded while it is open.
    static ACTIVE: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// The files as one shell item array (for menus and data objects).
fn item_array(paths: &[String]) -> Result<IShellItemArray> {
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::with_capacity(paths.len());
    let made = (|| -> Result<IShellItemArray> {
        for p in paths {
            let mut pidl = std::ptr::null_mut();
            // SAFETY: NUL-terminated path; the PIDL is freed below.
            unsafe { SHParseDisplayName(PCWSTR(wide(p).as_ptr()), None, &mut pidl, 0, None)? };
            pidls.push(pidl);
        }
        let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
        // SAFETY: valid absolute PIDLs; the array copies them.
        unsafe { SHCreateShellItemArrayFromIDLists(&consts) }
    })();
    for p in pidls {
        // SAFETY: allocated by SHParseDisplayName, freed once.
        unsafe { ILFree(Some(p)) };
    }
    made
}

/// Save a shortcut at `file` to the shell item `parsing` (e.g. `::{645FF040-…}`, the Recycle
/// Bin): what Explorer does when such an item is dropped into a folder. Never overwrites.
pub fn save_shell_link(parsing: &str, file: &Path) -> Result<()> {
    use windows::Win32::System::Com::IPersistFile;
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    if file.exists() {
        return Err(windows::Win32::Foundation::ERROR_FILE_EXISTS
            .to_hresult()
            .into());
    }
    let mut pidl = std::ptr::null_mut();
    // SAFETY: NUL-terminated name; the PIDL is freed below, after the link has copied it.
    unsafe { SHParseDisplayName(PCWSTR(wide(parsing).as_ptr()), None, &mut pidl, 0, None)? };
    // SAFETY: in-proc COM on the UI (STA) thread; `pidl` is valid until ILFree.
    let saved = unsafe {
        (|| -> Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetIDList(pidl)?;
            link.cast::<IPersistFile>()?
                .Save(PCWSTR(wide_path(file).as_ptr()), true)
        })()
    };
    // SAFETY: allocated by SHParseDisplayName, freed once.
    unsafe { ILFree(Some(pidl)) };
    saved
}

/// A shell data object for the files (clipboard and drag-and-drop format Explorer understands).
pub fn data_object(paths: &[String]) -> Result<IDataObject> {
    // SAFETY: plain handler binding on the UI thread.
    unsafe { item_array(paths)?.BindToHandler(None, &BHID_DataObject) }
}

fn folder_item(dir: &Path) -> Result<IShellItem> {
    // SAFETY: NUL-terminated path.
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide_path(dir).as_ptr()), None) }
}

/// Whether two paths are on the same volume (Explorer moves there, copies elsewhere).
pub fn same_volume(a: &str, b: &Path) -> bool {
    let root = |s: &str| {
        let s = s.replace('/', "\\");
        if let Some(rest) = s.strip_prefix("\\\\") {
            // \\server\share\…
            let mut parts = rest.splitn(3, '\\');
            format!(
                "\\\\{}\\{}",
                parts.next().unwrap_or(""),
                parts.next().unwrap_or("")
            )
            .to_lowercase()
        } else {
            s.chars().take(2).collect::<String>().to_lowercase()
        }
    };
    root(a) == root(&b.to_string_lossy())
}

/// Ask the shell to run a verb (`copy`, `cut`, `paste`, …) on a context menu.
fn invoke_verb(cm: &IContextMenu, owner: HWND, verb: &str) -> Result<()> {
    let v: Vec<u8> = verb.bytes().chain([0]).collect();
    // SAFETY: the menu is created and destroyed here; handlers need QueryContextMenu first.
    unsafe {
        let m = CreatePopupMenu()?;
        let r = cm
            .QueryContextMenu(m, 0, FIRST_CMD, LAST_CMD, CMF_NORMAL)
            .ok()
            .and_then(|_| {
                let info = CMINVOKECOMMANDINFO {
                    cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                    hwnd: owner,
                    lpVerb: PCSTR(v.as_ptr()),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                cm.InvokeCommand(&info)
            });
        let _ = DestroyMenu(m);
        r
    }
}

/// Copy (or cut) the files to the clipboard, exactly as Explorer does.
pub fn clipboard_put(owner: HWND, paths: &[String], cut: bool) -> Result<()> {
    // SAFETY: handler binding on the UI thread.
    let cm: IContextMenu = unsafe { item_array(paths)?.BindToHandler(None, &BHID_SFUIObject)? };
    invoke_verb(&cm, owner, if cut { "cut" } else { "copy" })
}

/// Paste the clipboard's files into `dir` (the shell honours cut vs copy and shows progress).
pub fn paste_into(owner: HWND, dir: &Path) -> Result<()> {
    // SAFETY: handler binding on the UI thread.
    let cm: IContextMenu = unsafe { folder_item(dir)?.BindToHandler(None, &BHID_SFViewObject)? };
    invoke_verb(&cm, owner, "paste")
}

/// Whether the clipboard holds files.
pub fn clipboard_has_files() -> bool {
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    const CF_HDROP: u16 = 15;
    // SAFETY: read-only query of the clipboard's data object.
    unsafe {
        windows::Win32::System::Ole::OleGetClipboard().is_ok_and(|d| {
            let f = FORMATETC {
                cfFormat: CF_HDROP,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            d.QueryGetData(&f).is_ok()
        })
    }
}

fn file_op(owner: HWND, flags: FILEOPERATION_FLAGS) -> Result<IFileOperation> {
    // SAFETY: in-proc COM on the UI thread.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        op.SetOwnerWindow(owner)?;
        op.SetOperationFlags(flags)?;
        Ok(op)
    }
}

/// Move or copy dropped files into `dir` with Windows' normal progress and conflict dialogs.
pub fn move_or_copy_into(owner: HWND, data: &IDataObject, dir: &Path, mv: bool) -> Result<()> {
    let op = file_op(owner, FOF_ALLOWUNDO)?;
    let dest = folder_item(dir)?;
    // SAFETY: valid operation, data object and destination.
    unsafe {
        if mv {
            op.MoveItems(data, &dest)?;
        } else {
            op.CopyItems(data, &dest)?;
        }
        op.PerformOperations()
    }
}

/// Send the files to the Recycle Bin. `confirmed`: GlassGrid already asked (no second prompt);
/// otherwise Windows asks as it normally would.
pub fn recycle(owner: HWND, paths: &[String], confirmed: bool) -> Result<bool> {
    let flags = if confirmed {
        FOF_ALLOWUNDO | FOF_NOCONFIRMATION
    } else {
        FOF_ALLOWUNDO
    };
    let op = file_op(owner, flags)?;
    // SAFETY: valid operation and item array.
    unsafe {
        op.DeleteItems(&item_array(paths)?)?;
        op.PerformOperations()?;
        Ok(!op.GetAnyOperationsAborted()?.as_bool())
    }
}

/// Rename a file in place; never overwrites an existing file.
pub fn rename(from: &str, to: &str) -> Result<()> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    // SAFETY: NUL-terminated paths that outlive the call.
    unsafe {
        MoveFileExW(
            PCWSTR(wide(from).as_ptr()),
            PCWSTR(wide(to).as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    }
}

/// Drag the files out with the shell's own drag loop and drag image. Returns the effect the drop
/// target chose (`DROPEFFECT_MOVE` when Explorer moved them).
pub fn drag_out(hwnd: HWND, paths: &[String]) -> Result<DROPEFFECT> {
    let data = data_object(paths)?;
    // SAFETY: modal OLE drag loop on the UI thread; the shell supplies the drop source.
    unsafe {
        SHDoDragDrop(
            Some(hwnd),
            &data,
            None::<&windows::Win32::System::Ole::IDropSource>,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
        )
    }
}

/// What the user chose in the shell menu that GlassGrid handles itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuChoice {
    Nothing,
    /// The shell ran the command (Open, Properties, Cut, Copy, Pin to Start, …).
    Done,
    Rename,
    Delete,
    /// The shell's Cut: the files may be pasted onto the desktop next.
    Cut,
}

/// The real Windows context menu for the files at screen point `pt`, owned by `owner`.
/// Shift (extended) adds the verbs Explorer shows on Shift+right-click.
pub fn context_menu(
    owner: HWND,
    pt: POINT,
    paths: &[String],
    extended: bool,
) -> Result<MenuChoice> {
    // SAFETY: handler binding, menu creation/destruction and the modal menu loop on the UI thread.
    unsafe {
        let cm: IContextMenu = item_array(paths)?.BindToHandler(None, &BHID_SFUIObject)?;
        let m = CreatePopupMenu()?;
        let flags = CMF_NORMAL | CMF_CANRENAME | if extended { CMF_EXTENDEDVERBS } else { 0 };
        let shown = cm
            .QueryContextMenu(m, 0, FIRST_CMD, LAST_CMD, flags)
            .ok()
            .map(|_| {
                ACTIVE.with(|a| *a.borrow_mut() = Some(cm.clone()));
                let _ = SetForegroundWindow(owner);
                let cmd = TrackPopupMenuEx(
                    m,
                    (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                    pt.x,
                    pt.y,
                    owner,
                    None,
                );
                ACTIVE.with(|a| *a.borrow_mut() = None);
                log::debug!("shell menu closed, chose {}", cmd.0);
                cmd.0 as u32
            });
        let _ = DestroyMenu(m);
        let cmd = shown?;
        if cmd < FIRST_CMD {
            return Ok(MenuChoice::Nothing);
        }
        let offset = (cmd - FIRST_CMD) as usize;
        let mut verb = [0u16; 64];
        let got = cm
            .GetCommandString(
                offset,
                GCS_VERBW,
                None,
                PSTR(verb.as_mut_ptr().cast()),
                verb.len() as u32,
            )
            .is_ok();
        let len = verb.iter().position(|&c| c == 0).unwrap_or(0);
        let verb = if got {
            String::from_utf16_lossy(&verb[..len]).to_lowercase()
        } else {
            String::new()
        };
        match verb.as_str() {
            "rename" => return Ok(MenuChoice::Rename),
            "delete" => return Ok(MenuChoice::Delete),
            _ => {}
        }
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: CMIC_MASK_PTINVOKE,
            hwnd: owner,
            // MAKEINTRESOURCE(offset): invoke by command offset.
            lpVerb: PCSTR(offset as *const u8),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: pt,
            ..Default::default()
        };
        cm.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO)?;
        Ok(if verb == "cut" {
            MenuChoice::Cut
        } else {
            MenuChoice::Done
        })
    }
}

/// Forward menu messages to the open shell menu (owner-drawn and lazily filled submenus).
pub fn forward_menu_msg(msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR,
    };
    if !matches!(
        msg,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    ) {
        return None;
    }
    let cm = ACTIVE.with(|a| a.borrow().clone())?;
    // SAFETY: the menu object is alive while shown; parameters come from the system unchanged.
    unsafe {
        if let Ok(c3) = cm.cast::<IContextMenu3>() {
            let mut r = LRESULT(0);
            if c3.HandleMenuMsg2(msg, wp, lp, Some(&mut r)).is_ok() {
                return Some(r);
            }
        }
        if let Ok(c2) = cm.cast::<IContextMenu2>() {
            if c2.HandleMenuMsg(msg, wp, lp).is_ok() {
                return Some(LRESULT(0));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_volume_compares_drive_or_share() {
        assert!(same_volume(
            r"C:\Users\me\Desktop\a.lnk",
            Path::new(r"c:\Apps")
        ));
        assert!(!same_volume(r"D:\a.lnk", Path::new(r"C:\Apps")));
        assert!(same_volume(
            r"\\nas\share\x\a.lnk",
            Path::new(r"\\NAS\Share\y")
        ));
        assert!(!same_volume(
            r"\\nas\other\a.lnk",
            Path::new(r"\\nas\share")
        ));
    }
}

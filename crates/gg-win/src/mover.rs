//! Moves app shortcuts from the desktop into the Apps folder (and copies Public Desktop ones).
//!
//! Event-driven: the desktop watchers post `WM_APP_DESKTOP_CHANGED`; a file is handled once it has
//! been unchanged for 2 s (installers write, then rewrite, their shortcuts). Every action is
//! recorded in `moves.csv`, and nothing is deleted except a superseded same-program duplicate,
//! which goes to the Recycle Bin.
use std::cell::RefCell;
use std::collections::HashMap;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gg_core::{is_app_shortcut, on_clash, Clash, LinkInfo};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Storage::FileSystem::{
    CopyFileW, MoveFileExW, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, MOVEFILE_COPY_ALLOWED,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, FileOperation, IFileOperation, IShellItem,
    IShellLinkW, SHCreateItemFromParsingName, SHGetKnownFolderPath, SHGetNameFromIDList, ShellLink,
    FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    KF_FLAG_DEFAULT, SIGDN_DESKTOPABSOLUTEPARSING,
};
use windows::Win32::UI::WindowsAndMessaging::{SetTimer, WM_APP};

use crate::app::App;
use crate::store::Persist;

/// Posted by the desktop watchers after a change.
pub const WM_APP_DESKTOP_CHANGED: u32 = WM_APP + 7;
/// Re-checks files that were still changing (or locked) at the last sweep.
pub const TIMER_SETTLE: usize = 4;
const SETTLE: Duration = Duration::from_secs(2);
const SETTLE_RETRY_MS: u32 = 2100;
/// A file that keeps failing (locked, access denied) is given up on after this many tries per run.
const MAX_TRIES: u32 = 5;
/// The Apps folder's shell parsing name prefix (`shell:AppsFolder`).
const APPS_FOLDER_CLSID: &str = "::{4234d49b-0245-4df3-b780-3893943456e1}";

thread_local! {
    static TRIES: RefCell<HashMap<String, u32>> = RefCell::new(HashMap::new());
}

/// A file last changed at `changed` has been quiet long enough to move.
pub fn settled(changed: SystemTime, now: SystemTime) -> bool {
    now.duration_since(changed).is_ok_and(|d| d >= SETTLE)
}

/// One step of "Put app shortcuts back on the desktop".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutBack {
    /// Move a file GlassGrid moved in back to where it came from.
    Move { from: String, to: String },
    /// A copy GlassGrid made of a Public Desktop shortcut (the original is still there).
    Recycle(String),
}

/// What "Put back" does for the recorded `moves.csv` lines; files already gone are skipped.
pub fn put_back_plan(
    recs: &[(u64, String, String, String)],
    exists: &dyn Fn(&str) -> bool,
    still_copy: &dyn Fn(&str, &str) -> bool,
) -> Vec<PutBack> {
    let mut out: Vec<PutBack> = Vec::new();
    for (n, (_, action, from, to)) in recs.iter().enumerate() {
        // A copy is ours to recycle only if nothing was put at its path since, and it is unchanged.
        let superseded = || recs[n + 1..].iter().any(|r| r.3.eq_ignore_ascii_case(to));
        let step = match action.as_str() {
            "move" if exists(to) => PutBack::Move {
                from: to.clone(),
                to: from.clone(),
            },
            "copy" if exists(to) && !superseded() && still_copy(from, to) => {
                PutBack::Recycle(to.clone())
            }
            _ => continue,
        };
        if !out.contains(&step) {
            out.push(step);
        }
    }
    out
}

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// (user desktop, Public Desktop). With `GG_DATA_DIR` (tests) only `GG_TEST_DESKTOP` /
/// `GG_TEST_PUBLIC_DESKTOP`, never the real desktops.
pub fn desktops() -> (Option<PathBuf>, Option<PathBuf>) {
    if std::env::var_os("GG_DATA_DIR").is_some() {
        let v = |k| std::env::var_os(k).map(PathBuf::from);
        return (v("GG_TEST_DESKTOP"), v("GG_TEST_PUBLIC_DESKTOP"));
    }
    let known = |id| {
        // SAFETY: known-folder query; the string is freed by take_pwstr.
        unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }
            .ok()
            .map(crate::util::take_pwstr)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    (known(&FOLDERID_Desktop), known(&FOLDERID_PublicDesktop))
}

/// Start watching both desktops.
pub fn start(main: windows::Win32::Foundation::HWND) {
    let (user, public) = desktops();
    for d in [user, public].into_iter().flatten() {
        crate::folderbox::start_watcher(main, d, WM_APP_DESKTOP_CHANGED);
    }
}

/// The program a shortcut opens: `.lnk` target path (or `shell:AppsFolder\…` for Store apps),
/// `.url` URL. Used both to classify and to tell same-name shortcuts apart.
pub(crate) fn link_info(path: &Path) -> Option<LinkInfo> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    match ext.as_str() {
        "lnk" => {
            // SAFETY: in-proc COM on the UI (STA) thread; read-only load.
            let (target, args) = unsafe {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
                link.cast::<IPersistFile>()
                    .ok()?
                    .Load(PCWSTR(wide(path).as_ptr()), STGM_READ)
                    .ok()?;
                let mut abuf = [0u16; 1024];
                let args = link
                    .GetArguments(&mut abuf)
                    .ok()
                    .map(|()| {
                        let n = abuf.iter().position(|&c| c == 0).unwrap_or(0);
                        String::from_utf16_lossy(&abuf[..n])
                    })
                    .filter(|a| !a.is_empty());
                let mut buf = [0u16; 1024];
                let got = link.GetPath(&mut buf, std::ptr::null_mut(), 0).is_ok();
                let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
                let target = if got && len > 0 {
                    Some(String::from_utf16_lossy(&buf[..len]))
                } else {
                    link.GetIDList()
                        .ok()
                        .and_then(|pidl| {
                            let name = SHGetNameFromIDList(pidl, SIGDN_DESKTOPABSOLUTEPARSING)
                                .ok()
                                .map(crate::util::take_pwstr);
                            windows::Win32::System::Com::CoTaskMemFree(Some(pidl as *const _));
                            name
                        })
                        .map(|n| match n.to_lowercase().strip_prefix(APPS_FOLDER_CLSID) {
                            Some(_) => format!("shell:AppsFolder{}", &n[APPS_FOLDER_CLSID.len()..]),
                            None => n,
                        })
                };
                (target, args)
            };
            Some(LinkInfo {
                ext,
                target,
                url: None,
                has_app_id: false,
                args,
            })
        }
        "url" => {
            let ini = std::fs::read_to_string(path).ok()?;
            let url = ini
                .lines()
                .find_map(|l| l.trim().strip_prefix("URL=").map(|u| u.trim().to_string()));
            Some(LinkInfo {
                ext,
                target: None,
                url,
                has_app_id: false,
                args: None,
            })
        }
        _ => Some(LinkInfo {
            ext,
            target: None,
            url: None,
            has_app_id: false,
            args: None,
        }),
    }
}

/// What the shortcut points at, for comparing two shortcuts.
fn identity(i: &LinkInfo) -> String {
    let what = i
        .target
        .clone()
        .or_else(|| i.url.clone())
        .unwrap_or_default();
    match i.args.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) => format!("{what}\u{1}{a}"),
        None => what,
    }
}

/// Its program exists on this PC (shortcuts synced from elsewhere may point at nothing).
fn target_present(i: &LinkInfo) -> bool {
    match i.target.as_deref() {
        Some(t) if !t.to_lowercase().starts_with("shell:") && !t.starts_with("::") => {
            Path::new(t).exists()
        }
        _ => true,
    }
}

/// Send `path` to the Recycle Bin silently (it is a superseded copy GlassGrid replaces).
pub fn recycle(path: &Path) -> windows::core::Result<()> {
    // SAFETY: in-proc COM on the UI thread; the item and operation are released on return.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        op.SetOperationFlags(
            FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide(path).as_ptr()), None)?;
        op.DeleteItem(&item, None)?;
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_ABORT,
            ));
        }
    }
    Ok(())
}

fn move_file(from: &Path, to: &Path) -> windows::core::Result<()> {
    // SAFETY: NUL-terminated paths that outlive the call. No REPLACE_EXISTING: never overwrite.
    unsafe {
        MoveFileExW(
            PCWSTR(wide(from).as_ptr()),
            PCWSTR(wide(to).as_ptr()),
            MOVEFILE_COPY_ALLOWED,
        )
    }
}

fn copy_file(from: &Path, to: &Path) -> windows::core::Result<()> {
    // SAFETY: as above; `true` = fail if the destination exists.
    unsafe { CopyFileW(PCWSTR(wide(from).as_ptr()), PCWSTR(wide(to).as_ptr()), true) }
}

fn modified_secs(m: &std::fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Outcome of handling one desktop file.
enum Step {
    Skip,
    /// Still changing, or failed and worth retrying.
    Later,
    Done {
        copied_key: Option<String>,
    },
}

/// Move (or, from the Public Desktop, copy) every settled app shortcut into the Apps folder.
pub fn sweep(a: &App) {
    if a.persist != Persist::Normal || !a.config.borrow().prefs.auto_move {
        return;
    }
    // Into the folder the Apps box shows; no Apps box (the user deleted it): nothing would show
    // the moved shortcuts, so nothing moves.
    let Some(apps) = gg_core::apps_folder(&a.config.borrow()).map(PathBuf::from) else {
        return;
    };
    if !apps.is_dir() {
        return;
    }
    let (exceptions, copies) = {
        let c = a.config.borrow();
        (c.move_exceptions.clone(), c.public_copies.clone())
    };
    let (user, public) = desktops();
    let mut later = false;
    let mut new_copies = Vec::new();
    for (dir, is_public) in [(user, false), (public, true)] {
        let Some(dir) = dir else { continue };
        for f in crate::folderbox::list(&dir) {
            let path = PathBuf::from(&f);
            match handle(&path, is_public, &apps, &exceptions, &copies) {
                Step::Skip => {}
                Step::Later => later = true,
                Step::Done { copied_key } => new_copies.extend(copied_key),
            }
        }
    }
    if !new_copies.is_empty() {
        a.config.borrow_mut().public_copies.extend(new_copies);
        a.mark_dirty();
    }
    if later {
        // SAFETY: one-shot timer on our own window (re-armed by each sweep that needs it).
        unsafe { SetTimer(Some(a.main.get()), TIMER_SETTLE, SETTLE_RETRY_MS, None) };
    }
}

fn handle(
    path: &Path,
    is_public: bool,
    apps: &Path,
    exceptions: &[String],
    copies: &[String],
) -> Step {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return Step::Skip;
    };
    if exceptions.iter().any(|e| e.eq_ignore_ascii_case(&name)) {
        return Step::Skip;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return Step::Skip;
    };
    // OneDrive cloud-only placeholders: wait until they are local.
    let cloud = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0
        | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
        | FILE_ATTRIBUTE_OFFLINE.0;
    if meta.file_attributes() & cloud != 0 {
        return Step::Skip;
    }
    let changed = [meta.modified().ok(), meta.created().ok()]
        .into_iter()
        .flatten()
        .max();
    if changed.is_some_and(|c| !settled(c, SystemTime::now())) {
        return Step::Later;
    }
    let key = format!("{name}|{}", modified_secs(&meta));
    if is_public && copies.iter().any(|c| c.eq_ignore_ascii_case(&key)) {
        return Step::Skip;
    }
    let Some(info) = link_info(path) else {
        return Step::Skip;
    };
    if !is_app_shortcut(&info) || !target_present(&info) {
        return Step::Skip;
    }
    let dest = apps.join(&name);
    let existing = dest
        .exists()
        .then(|| link_info(&dest).map(|i| identity(&i)).unwrap_or_default());
    let taken = |n: &str| apps.join(n).exists();
    let (dest, replaced) = match on_clash(existing.as_deref(), &identity(&info), &name, &taken) {
        Clash::None => (dest, false),
        Clash::Rename(n) => (apps.join(n), false),
        Clash::Replace => {
            if let Err(e) = recycle(&dest) {
                log::error!("could not recycle the old {}: {e}", dest.display());
                return retry(path);
            }
            (dest, true)
        }
    };
    let r = if is_public {
        copy_file(path, &dest)
    } else {
        move_file(path, &dest)
    };
    let (from, to) = (
        path.to_string_lossy().into_owned(),
        dest.to_string_lossy().into_owned(),
    );
    match r {
        Ok(()) => {
            if replaced {
                crate::moves::append("replace", &from, &to);
            }
            crate::moves::append(if is_public { "copy" } else { "move" }, &from, &to);
            log::info!(
                "{} {from} into the Apps box",
                if is_public { "copied" } else { "moved" }
            );
            Step::Done {
                copied_key: is_public.then_some(key),
            }
        }
        Err(e) => {
            log::warn!("could not move {from} into the Apps box: {e}");
            retry(path)
        }
    }
}

/// Count a failure; retry later until `MAX_TRIES`, then leave the file alone for this run.
fn retry(path: &Path) -> Step {
    let k = path.to_string_lossy().to_lowercase();
    let n = TRIES.with(|t| {
        let mut t = t.borrow_mut();
        let n = t.entry(k).or_insert(0);
        *n += 1;
        *n
    });
    if n < MAX_TRIES {
        Step::Later
    } else {
        Step::Skip
    }
}

/// A copy still has its original's last-write time (CopyFileW keeps it): it is still our copy.
fn same_write_time(original: &str, copy: &str) -> bool {
    let t = |p: &str| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    matches!((t(original), t(copy)), (Some(a), Some(b)) if a == b)
}

/// "Put app shortcuts back on the desktop": undo every recorded move that can be undone, then
/// turn automatic moving off. Returns how many files were put back or removed.
pub fn put_back(a: &App) -> usize {
    a.config.borrow_mut().prefs.auto_move = false;
    a.mark_dirty();
    let plan = put_back_plan(
        &crate::moves::read_all(),
        &|p| Path::new(p).exists(),
        &same_write_time,
    );
    let mut done = 0;
    for step in plan {
        let r = match &step {
            PutBack::Move { from, to } if Path::new(to).exists() => {
                log::warn!("not putting back {from}: {to} exists");
                continue;
            }
            PutBack::Move { from, to } => move_file(Path::new(from), Path::new(to)),
            PutBack::Recycle(p) => recycle(Path::new(p)),
        };
        match r {
            Ok(()) => {
                if let PutBack::Move { from, to } = &step {
                    crate::moves::append("put-back", from, to);
                }
                done += 1;
            }
            Err(e) => log::error!("put back {step:?} failed: {e}"),
        }
    }
    a.config.borrow_mut().public_copies.clear();
    log::info!("put back {done} app shortcuts; automatic moving is off");
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn a_saved_recycle_bin_shortcut_points_at_the_recycle_bin() {
        const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";
        // SAFETY: test thread joins an STA.
        let _ = unsafe {
            windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            )
        };
        let dir = std::env::temp_dir().join(format!("gg-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Recycle Bin.lnk");
        crate::shellops::save_shell_link(RECYCLE_BIN, &file).unwrap();
        let target = link_info(&file).and_then(|i| i.target);
        // Never overwrites.
        assert!(crate::shellops::save_shell_link(RECYCLE_BIN, &file).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            target.as_deref().map(str::to_uppercase),
            Some(RECYCLE_BIN.to_uppercase())
        );
    }

    #[test]
    fn shortcuts_to_one_program_with_different_arguments_are_different() {
        let link = |args: Option<&str>| LinkInfo {
            ext: "lnk".into(),
            target: Some(r"C:\Chrome\chrome.exe".into()),
            url: None,
            has_app_id: false,
            args: args.map(Into::into),
        };
        assert_ne!(
            identity(&link(Some("--profile-directory=\"Profile 2\""))),
            identity(&link(None))
        );
        assert_eq!(identity(&link(None)), identity(&link(Some(""))));
    }

    #[test]
    fn settled_only_after_two_quiet_seconds() {
        let now = SystemTime::now();
        assert!(!settled(now - Duration::from_millis(1500), now));
        assert!(settled(now - Duration::from_millis(2000), now));
        assert!(settled(now - Duration::from_secs(3600), now));
        // A clock step backwards (file "from the future") counts as just changed.
        assert!(!settled(now + Duration::from_secs(5), now));
    }

    fn rec(a: &str, f: &str, t: &str) -> (u64, String, String, String) {
        (1, a.into(), f.into(), t.into())
    }

    #[test]
    fn put_back_never_recycles_a_file_that_replaced_the_copy() {
        // A Public copy, later superseded by the user's own same-target desktop shortcut.
        let recs = [
            rec("copy", r"C:\Public\Zoom.lnk", r"C:\Apps\Zoom.lnk"),
            rec("replace", r"C:\Desk\Zoom.lnk", r"C:\Apps\zoom.lnk"),
            rec("move", r"C:\Desk\Zoom.lnk", r"C:\Apps\zoom.lnk"),
        ];
        let plan = put_back_plan(&recs, &|_| true, &|_, _| true);
        assert_eq!(
            plan,
            vec![PutBack::Move {
                from: r"C:\Apps\zoom.lnk".into(),
                to: r"C:\Desk\Zoom.lnk".into()
            }]
        );
        // The copy was deleted and the user dropped a different Zoom.lnk in: not ours any more.
        let recs = [rec("copy", r"C:\Public\Zoom.lnk", r"C:\Apps\Zoom.lnk")];
        assert!(put_back_plan(&recs, &|_| true, &|_, _| false).is_empty());
    }

    #[test]
    fn put_back_moves_back_moves_and_recycles_copies() {
        let recs = [
            rec("migrate", r"C:\Old\x.lnk", r"C:\Apps\x.lnk"),
            rec("move", r"C:\Desk\Jan.lnk", r"C:\Apps\Jan.lnk"),
            rec("move", r"C:\Desk\Gone.lnk", r"C:\Apps\Gone.lnk"),
            rec("copy", r"C:\Public\Zoom.lnk", r"C:\Apps\Zoom.lnk"),
            rec("replace", r"C:\Desk\Jan.lnk", r"C:\Apps\Jan.lnk"),
        ];
        let exists = |p: &str| !p.contains("Gone");
        let plan = put_back_plan(&recs, &exists, &|_, _| true);
        assert_eq!(
            plan,
            vec![
                PutBack::Move {
                    from: r"C:\Apps\Jan.lnk".into(),
                    to: r"C:\Desk\Jan.lnk".into()
                },
                PutBack::Recycle(r"C:\Apps\Zoom.lnk".into()),
            ]
        );
    }
}

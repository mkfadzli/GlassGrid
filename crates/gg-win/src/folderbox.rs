//! The Apps box: a container that shows the files of one folder, kept in step by a watcher.
//!
//! Its items stay in the layout (the user's order); `sync` reconciles them with the folder
//! whenever the watcher reports a change. Never holds a layout borrow across Win32 calls.
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use gg_core::{Config, ContainerCfg, ContainerKind, ItemTarget, Rect, APPS_ICON_DIP};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    MoveFileExW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, MOVEFILE_COPY_ALLOWED,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::app::App;
use crate::container::{self, ContainerSpec};

/// Posted by the watcher thread when the folder changed (after a quiet 250 ms).
pub const WM_APP_FOLDER_CHANGED: u32 = WM_APP + 6;
const QUIET_MS: u32 = 250;
const RETRY_MS: u64 = 3000;
/// How often a quiet watch checks that its folder is still there: renaming or recycling the
/// folder itself changes nothing inside it, so no notification would ever come.
const STILL_THERE_MS: u32 = 2000;
const NEW_COLS: u32 = 8;
const NEW_ROWS: u32 = 5;
const GAP_DIP: i32 = 12;
pub const APPS_FOLDER_NAME: &str = "Apps Shortcuts";

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// The Apps box's folder: `OneDrive\Apps Shortcuts`, else `%APPDATA%\GlassGrid\Shortcuts`.
/// With `GG_DATA_DIR` (tests) it never touches the real OneDrive: `GG_TEST_APPS_DIR`, else a
/// folder inside the scratch data folder.
pub fn apps_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("GG_DATA_DIR") {
        return std::env::var_os("GG_TEST_APPS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(d).join(APPS_FOLDER_NAME));
    }
    match onedrive_root() {
        Some(od) => od.join(APPS_FOLDER_NAME),
        None => old_shortcuts_dir(),
    }
}

/// Where GlassGrid kept shortcuts before the Apps box (`<data>\Shortcuts`).
pub fn old_shortcuts_dir() -> PathBuf {
    let cfg = crate::store::paths().config;
    cfg.parent()
        .map_or_else(|| PathBuf::from("Shortcuts"), |d| d.join("Shortcuts"))
}

fn onedrive_root() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: static strings; buffer and length describe `buf`.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\OneDrive\\Accounts\\Personal"),
            windows::core::w!("UserFolder"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    }
    .is_ok();
    let from_reg = ok
        .then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    from_reg
        .or_else(|| std::env::var_os("OneDriveConsumer").map(PathBuf::from))
        .or_else(|| std::env::var_os("OneDrive").map(PathBuf::from))
        .filter(|p| p.is_dir())
}

/// Files directly in `dir` (full paths, name order): no folders, hidden/system files or desktop.ini.
pub fn list(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter(|e| {
            e.metadata().is_ok_and(|m| {
                m.is_file()
                    && m.file_attributes() & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)
                        == 0
            }) && !e.file_name().eq_ignore_ascii_case("desktop.ini")
        })
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    out.sort_by_key(|p| p.to_lowercase());
    out
}

/// Point every item whose path is an `old` of `moved` at its `new` (case-insensitive).
/// Returns how many items changed.
pub fn rewrite_targets(cfg: &mut Config, moved: &[(String, String)]) -> usize {
    let mut n = 0;
    for it in cfg.containers.iter_mut().flat_map(|c| c.items.iter_mut()) {
        let ItemTarget::Path(p) = &it.target else {
            continue;
        };
        if let Some((_, new)) = moved.iter().find(|(old, _)| old.eq_ignore_ascii_case(p)) {
            it.target = ItemTarget::Path(new.clone());
            n += 1;
        }
    }
    n
}

/// Where a new Apps box of `size` goes: just left of the left-most group box, top-aligned with
/// it; else (no room or no groups) at the work area's left edge.
pub fn apps_box_rect(wa: Rect, groups: &[Rect], size: (i32, i32), gap: i32) -> Rect {
    let (w, h) = size;
    let left = groups.iter().map(|g| g.x).min();
    let top = groups.iter().map(|g| g.y).min().unwrap_or(wa.y + gap);
    match left {
        Some(l) if l - gap - w >= wa.x + gap => Rect::new(l - gap - w, top, w, h),
        Some(_) => {
            let below = groups.iter().map(|g| g.bottom()).max().unwrap_or(wa.y) + gap;
            let right = groups.iter().map(|g| g.right()).max().unwrap_or(wa.x) + gap;
            if below + h <= wa.bottom() || right + w > wa.right() {
                // Below the groups (or, with no room anywhere, at the left edge anyway).
                Rect::new(wa.x + gap, below.min(wa.bottom() - h).max(wa.y), w, h)
            } else {
                // Groups fill the height (a column down the left): beside them, not over them.
                Rect::new(right, top.max(wa.y), w, h)
            }
        }
        None => Rect::new(wa.x + gap, wa.y + gap, w, h),
    }
}

/// Bring a folder box's items in step with its folder; redraws and saves only on change.
/// A missing folder leaves the items alone (they show dimmed) so the order survives.
pub fn sync(a: &App, id: u64) {
    let Some(dir) = a
        .config
        .borrow()
        .container(id)
        .and_then(|c| c.folder.clone())
    else {
        return;
    };
    let dir = PathBuf::from(dir);
    refresh_links(a, &dir);
    if !dir.is_dir() {
        return;
    }
    let listing = list(&dir);
    let changed = {
        let mut c = a.config.borrow_mut();
        let mut next = c.next_id;
        let Some(items) = c.container(id).map(|k| k.items.clone()) else {
            return;
        };
        let new = gg_core::folder::reconcile(&items, &listing, &mut || {
            next += 1;
            next - 1
        });
        let changed = new != items;
        if changed {
            crate::folderui::items_changed(id, &items, &new);
            c.next_id = next;
            if let Some(k) = c.container_mut(id) {
                k.items = new;
            }
        }
        changed
    };
    if changed {
        a.mark_dirty();
        if let Some(h) = container::find_hwnd(a, id) {
            container::render_now(h);
        }
    }
}

/// Group links to files in `dir` dim as soon as the file goes (deleted, renamed in Explorer, the
/// folder itself gone) and brighten when it is back, without waiting for an icon reload.
fn refresh_links(a: &App, dir: &Path) {
    let links = gg_core::links_into(&a.config.borrow(), &dir.to_string_lossy());
    let changed = {
        let mut st = a.icon_state.borrow_mut();
        links
            .iter()
            .filter(|(id, p)| st.set_missing(*id, !Path::new(p).exists()))
            .count()
    };
    if changed > 0 {
        container::invalidate_all(a);
    }
}

/// Every folder box, re-synced (the watcher's message).
pub fn sync_all(a: &App) {
    let ids: Vec<u64> = a
        .config
        .borrow()
        .containers
        .iter()
        .filter(|c| c.kind == ContainerKind::Folder)
        .map(|c| c.id)
        .collect();
    for id in ids {
        sync(a, id);
    }
}

/// Create the Apps box on first run of this version (none exists yet), then fill it.
pub fn ensure_apps_box(a: &App) {
    let (exists, made) = {
        let c = a.config.borrow();
        (
            c.containers.iter().any(|c| c.kind == ContainerKind::Folder),
            c.apps_box_made,
        )
    };
    if exists && !made {
        a.config.borrow_mut().apps_box_made = true;
        a.mark_dirty();
    }
    // Created once: if the user deleted it, it stays deleted.
    if exists || made {
        return;
    }
    let dir = apps_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::error!("cannot create the Apps folder {}: {e}", dir.display());
        return;
    }
    let dpi = crate::util::system_dpi();
    let wa = crate::util::work_areas()
        .first()
        .copied()
        .unwrap_or(Rect::new(0, 0, 1920, 1040));
    let size = container::size_for_labelled(dpi, NEW_COLS, NEW_ROWS, APPS_ICON_DIP);
    let gap = GAP_DIP * dpi as i32 / 96;
    let groups: Vec<Rect> = a
        .config
        .borrow()
        .containers
        .iter()
        .map(|c| c.rect)
        .collect();
    let rect = apps_box_rect(wa, &groups, size, gap);
    let id = {
        let mut c = a.config.borrow_mut();
        let id = c.alloc_id();
        c.apps_box_made = true;
        c.containers.push(ContainerCfg {
            id,
            title: "Apps".into(),
            rect,
            items: Vec::new(),
            theme: Default::default(),
            kind: ContainerKind::Folder,
            folder: Some(dir.to_string_lossy().into_owned()),
            icon_dip: Some(APPS_ICON_DIP),
        });
        id
    };
    a.containers.borrow_mut().push(ContainerSpec::new(id));
    container::recreate_lost(a);
    a.mark_dirty();
    log::info!("Apps box {id} created at {rect:?} for {}", dir.display());
    sync(a, id);
}

/// One-time move of the shortcuts GlassGrid kept in `<data>\Shortcuts` into the Apps folder,
/// repointing every group item in the same step. A name already in the Apps folder is skipped.
/// Saves at once so the layout never points at the old place after a crash.
pub fn migrate_old_shortcuts(a: &App) {
    // Into the folder an existing Apps box shows, else where the Apps box will be created.
    let target = gg_core::apps_folder(&a.config.borrow()).map(PathBuf::from);
    let (old, new) = (old_shortcuts_dir(), target.unwrap_or_else(apps_dir));
    if !old.is_dir()
        || old
            .to_string_lossy()
            .eq_ignore_ascii_case(&new.to_string_lossy())
    {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&new) {
        log::error!("cannot create the Apps folder {}: {e}", new.display());
        return;
    }
    let mut moved = Vec::new();
    for from in list(&old) {
        let name = Path::new(&from)
            .file_name()
            .map(|n| n.to_owned())
            .unwrap_or_default();
        let to = new.join(&name);
        if to.exists() {
            log::warn!("not moving {from}: {} already exists", to.display());
            continue;
        }
        // SAFETY: NUL-terminated paths that outlive the call.
        let r = unsafe {
            MoveFileExW(
                PCWSTR(wide(Path::new(&from)).as_ptr()),
                PCWSTR(wide(&to).as_ptr()),
                MOVEFILE_COPY_ALLOWED,
            )
        };
        match r {
            Ok(()) => {
                let to = to.to_string_lossy().into_owned();
                crate::moves::append("migrate", &from, &to);
                moved.push((from, to));
            }
            Err(e) => log::error!("moving {from} into the Apps folder failed: {e}"),
        }
    }
    if moved.is_empty() {
        return;
    }
    let n = rewrite_targets(&mut a.config.borrow_mut(), &moved);
    log::info!(
        "moved {} shortcuts into {}; {n} group items repointed",
        moved.len(),
        new.display()
    );
    a.mark_dirty();
    a.save_now();
}

/// Watch `dir` on a worker thread and post `msg` to `main` after each burst of changes.
/// Change notifications only (no polling), except a slow retry while the folder is missing.
pub fn start_watcher(main: HWND, dir: PathBuf, msg: u32) {
    let main = main.0 as isize;
    let spawned = std::thread::Builder::new()
        .name("folder-watch".into())
        .spawn(move || loop {
            watch_until_gone(main, &dir, msg);
            std::thread::sleep(std::time::Duration::from_millis(RETRY_MS));
        });
    if let Err(e) = spawned {
        log::error!("folder watcher could not start: {e}");
    }
}

fn post(main: isize, msg: u32) {
    // SAFETY: posting to our main window by value; harmless if it is gone.
    let _ = unsafe { PostMessageW(Some(HWND(main as *mut _)), msg, WPARAM(0), LPARAM(0)) };
}

fn watch_until_gone(main: isize, dir: &Path, msg: u32) {
    let w = wide(dir);
    // SAFETY: NUL-terminated path; the handle is closed below.
    let Ok(h) = (unsafe {
        FindFirstChangeNotificationW(
            PCWSTR(w.as_ptr()),
            false,
            FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE,
        )
    }) else {
        return;
    };
    post(main, msg); // the folder may have changed while unwatched
                     // SAFETY: `h` is a valid change-notification handle until FindCloseChangeNotification.
    unsafe {
        loop {
            match WaitForSingleObject(h, STILL_THERE_MS) {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT if dir.is_dir() => continue,
                WAIT_TIMEOUT => {
                    post(main, msg); // gone: the box dims its items; the caller re-watches
                    break;
                }
                _ => break,
            }
            // Coalesce a burst: wait until the folder has been quiet for QUIET_MS.
            loop {
                if FindNextChangeNotification(h).is_err() {
                    let _ = FindCloseChangeNotification(h);
                    post(main, msg);
                    return;
                }
                if WaitForSingleObject(h, QUIET_MS) != WAIT_OBJECT_0 {
                    break;
                }
            }
            post(main, msg);
            if !dir.is_dir() {
                break;
            }
        }
        let _ = FindCloseChangeNotification(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gg_core::ItemRef;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gg-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn list_skips_hidden_folders_and_desktop_ini() {
        let d = scratch("list");
        std::fs::write(d.join("a.lnk"), b"x").unwrap();
        std::fs::write(d.join("desktop.ini"), b"x").unwrap();
        std::fs::write(d.join("hidden.lnk"), b"x").unwrap();
        std::fs::create_dir(d.join("sub")).unwrap();
        let hidden: Vec<u16> = d
            .join("hidden.lnk")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: valid NUL-terminated path.
        unsafe {
            windows::Win32::Storage::FileSystem::SetFileAttributesW(
                windows::core::PCWSTR(hidden.as_ptr()),
                windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN,
            )
            .unwrap();
        }
        let got = list(&d);
        assert_eq!(got, vec![d.join("a.lnk").to_string_lossy().to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn boxed(items: &[&str]) -> ContainerCfg {
        ContainerCfg {
            id: 1,
            title: "G".into(),
            rect: Rect::new(0, 0, 100, 100),
            items: items
                .iter()
                .enumerate()
                .map(|(i, p)| ItemRef {
                    id: 10 + i as u64,
                    target: ItemTarget::Path(p.to_string()),
                    label: None,
                })
                .collect(),
            theme: Default::default(),
            kind: Default::default(),
            folder: None,
            icon_dip: None,
        }
    }

    #[test]
    fn migrate_rewrites_group_targets() {
        let mut cfg = Config::default();
        cfg.containers.push(boxed(&[
            r"C:\Old\Jan.lnk",
            r"C:\Else\x.lnk",
            r"c:\old\GIT.lnk",
        ]));
        let n = rewrite_targets(
            &mut cfg,
            &[
                (r"C:\Old\Jan.lnk".into(), r"D:\New\Jan.lnk".into()),
                (r"C:\Old\Git.lnk".into(), r"D:\New\Git.lnk".into()),
            ],
        );
        let got: Vec<&str> = cfg.containers[0]
            .items
            .iter()
            .map(|i| i.target.value())
            .collect();
        assert_eq!(
            got,
            vec![r"D:\New\Jan.lnk", r"C:\Else\x.lnk", r"D:\New\Git.lnk"]
        );
        assert_eq!(n, 2);
    }

    #[test]
    fn the_watcher_notices_its_folder_renamed_away() {
        // Renaming (or recycling) the folder changes nothing inside it: no notification comes.
        let base = std::env::temp_dir().join(format!("gg-watch-{}", std::process::id()));
        let (dir, moved) = (base.join("Apps"), base.join("Apps-renamed"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let watched = dir.clone();
        std::thread::spawn(move || {
            watch_until_gone(0, &watched, 0);
            let _ = tx.send(());
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::rename(&dir, &moved).unwrap();
        let back = rx.recv_timeout(std::time::Duration::from_secs(10));
        let _ = std::fs::remove_dir_all(&base);
        assert!(
            back.is_ok(),
            "the watcher kept waiting on a folder that is gone"
        );
    }

    #[test]
    fn apps_box_goes_left_of_the_groups() {
        let wa = Rect::new(0, 0, 2560, 1380);
        let groups = [Rect::new(1100, 40, 340, 380), Rect::new(1460, 40, 340, 380)];
        let r = apps_box_rect(wa, &groups, (640, 400), 12);
        assert_eq!((r.right() <= 1100 - 12, r.y), (true, 40));
        assert!(r.x >= wa.x);
        // No groups: top-left of the work area.
        let r = apps_box_rect(wa, &[], (640, 400), 12);
        assert_eq!((r.x, r.y), (12, 12));
        // No room on the left: left edge of the work area anyway.
        let r = apps_box_rect(wa, &[Rect::new(100, 40, 340, 380)], (640, 400), 12);
        assert_eq!(r.x, 12);
    }

    #[test]
    fn apps_box_goes_right_of_a_full_height_column_instead_of_over_it() {
        // The real layout: one box down the left edge, full height (no room left of or below it).
        let wa = Rect::new(0, 0, 2560, 1390);
        let column = Rect::new(-9, 0, 462, 1126);
        let r = apps_box_rect(wa, &[column], (806, 546), 15);
        assert!(r.intersect(&column).is_none(), "{r:?} overlaps {column:?}");
        assert_eq!((r.x, r.y), (column.right() + 15, 0));
        assert!(r.right() <= wa.right() && r.bottom() <= wa.bottom());
    }
}

//! Desktop-style input for folder boxes (the Apps box): selection with click, Ctrl, Shift and a
//! drag rectangle; keyboard (arrows, Enter, Delete, F2, Ctrl+A/C/X/V); the real shell context
//! menu; and dragging files out with the shell's own drag loop. Group boxes never come here.
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gg_core::{Arrow, ItemTarget, Rect, Selection};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::MapWindowPoints;
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_SHIFT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_A, VK_C, VK_CONTROL, VK_DELETE,
    VK_DOWN, VK_ESCAPE, VK_F2, VK_F5, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP, VK_V, VK_X,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{app, App};
use crate::shellops::{self, MenuChoice};
use crate::{container, items, tray};

/// A left-button press that may become a click, a drag of the selection, or a rectangle.
struct Press {
    hwnd: HWND,
    start: POINT,
    /// Item under the press, if any.
    item: Option<usize>,
    ctrl: bool,
    shift: bool,
    /// Selection when the rectangle started (Ctrl adds to it).
    base: Selection,
    /// Current rectangle (client px) once the mouse moved past the drag threshold.
    band: Option<Rect>,
}

thread_local! {
    static SEL: RefCell<HashMap<u64, Selection>> = RefCell::new(HashMap::new());
    static PRESS: RefCell<Option<Press>> = const { RefCell::new(None) };
    /// The folder box files are being dragged out of (its own drop target reorders instead).
    static DRAGGING_FROM: RefCell<Option<(u64, Vec<usize>)>> = const { RefCell::new(None) };
}

fn client_pt(lp: LPARAM) -> POINT {
    POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    }
}

fn to_screen(hwnd: HWND, p: POINT) -> POINT {
    let mut pts = [p];
    // SAFETY: maps within our own window.
    unsafe { MapWindowPoints(Some(hwnd), None, &mut pts) };
    pts[0]
}

fn key_down(vk: u16) -> bool {
    // SAFETY: plain key-state query.
    unsafe { GetKeyState(vk as i32) < 0 }
}

pub fn is_selected(id: u64, i: usize) -> bool {
    SEL.with(|s| s.borrow().get(&id).is_some_and(|x| x.contains(i)))
}

/// The selection rectangle being drawn in `hwnd` (client px).
pub fn band(hwnd: HWND) -> Option<Rect> {
    PRESS.with(|p| {
        p.borrow()
            .as_ref()
            .filter(|p| p.hwnd == hwnd)
            .and_then(|p| p.band)
    })
}

/// Whether the box has keyboard focus (selection drawn brighter, like the active desktop).
pub fn is_active(hwnd: HWND) -> bool {
    // SAFETY: plain query.
    unsafe { GetFocus() == hwnd }
}

/// The folder box whose files are being dragged out, and which items.
pub fn dragging_from() -> Option<(u64, Vec<usize>)> {
    DRAGGING_FROM.with(|d| d.borrow().clone())
}

/// The box's items changed (folder sync, reorder): the selection follows its items.
pub fn items_changed(id: u64, old: &[gg_core::ItemRef], new: &[gg_core::ItemRef]) {
    let ids = |v: &[gg_core::ItemRef]| v.iter().map(|i| i.id).collect::<Vec<u64>>();
    let (old, new) = (ids(old), ids(new));
    with_sel(id, |s| *s = s.remap(&old, &new));
}

fn with_sel<R>(id: u64, f: impl FnOnce(&mut Selection) -> R) -> R {
    SEL.with(|s| f(s.borrow_mut().entry(id).or_default()))
}

fn item_paths(a: &App, id: u64, indices: &[usize]) -> Vec<String> {
    let cfg = a.config.borrow();
    let Some(c) = cfg.container(id) else {
        return Vec::new();
    };
    indices
        .iter()
        .filter_map(|&i| match &c.items.get(i)?.target {
            ItemTarget::Path(p) => Some(p.clone()),
            ItemTarget::Shell(_) => None,
        })
        .collect()
}

fn selected_paths(a: &App, id: u64) -> Vec<String> {
    let sel = with_sel(id, |s| {
        s.retain_len(items::item_count(a, id));
        s.items()
    });
    item_paths(a, id, &sel)
}

fn folder_of(a: &App, id: u64) -> Option<PathBuf> {
    a.config
        .borrow()
        .container(id)
        .and_then(|c| c.folder.clone())
        .map(PathBuf::from)
}

fn hit(hwnd: HWND, p: POINT) -> Option<usize> {
    let (a, id) = (app()?, container::id_of(hwnd)?);
    let n = items::item_count(&a, id);
    container::item_grid_of(hwnd).hit(n, p.x, p.y, container::scroll_of(&a, id))
}

fn notify_failure(a: &App, what: &str, e: &windows::core::Error) {
    log::warn!("{what} failed: {e}");
    tray::notify(
        a.main.get(),
        "GlassGrid",
        &format!("Couldn't {what}: {}", e.message()),
    );
}

/// Message handling for folder boxes; `None` lets the container's normal handling run.
pub fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if let Some(r) = shellops::forward_menu_msg(msg, wp, lp) {
        return Some(r);
    }
    match msg {
        WM_MOUSEACTIVATE => Some(LRESULT(MA_ACTIVATE as isize)),
        WM_SETFOCUS | WM_KILLFOCUS => {
            container::render_now(hwnd);
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN => {
            on_left_down(hwnd, wp, lp);
            Some(LRESULT(0))
        }
        WM_MOUSEMOVE if PRESS.with(|p| p.borrow().is_some()) => {
            on_move(hwnd, lp);
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            on_left_up(hwnd);
            Some(LRESULT(0))
        }
        WM_LBUTTONDBLCLK => {
            open_selected(hwnd);
            Some(LRESULT(0))
        }
        WM_CAPTURECHANGED => {
            if PRESS.with(|p| p.borrow_mut().take()).is_some() {
                container::render_now(hwnd);
            }
            None
        }
        WM_RBUTTONUP => on_right_up(hwnd, lp).then_some(LRESULT(0)),
        WM_KEYDOWN => on_key(hwnd, wp.0 as u16).then_some(LRESULT(0)),
        _ => None,
    }
}

fn on_left_down(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let Some(id) = container::id_of(hwnd) else {
        return;
    };
    crate::tooltip::pop(hwnd);
    // SAFETY: our own window takes the keyboard focus and the mouse capture.
    unsafe {
        let _ = SetFocus(Some(hwnd));
        SetCapture(hwnd);
    }
    let p = client_pt(lp);
    let (ctrl, shift) = (
        wp.0 as u32 & MK_CONTROL.0 != 0,
        wp.0 as u32 & MK_SHIFT.0 != 0,
    );
    let item = hit(hwnd, p);
    with_sel(id, |s| match item {
        Some(i) if ctrl => s.ctrl_click(i),
        Some(i) if shift => s.shift_click(i),
        // Pressing on a selected item keeps the selection (it may be dragged as a group).
        Some(i) if !s.contains(i) => s.click(i),
        Some(_) => {}
        None if !ctrl => s.clear(),
        None => {}
    });
    let base = with_sel(id, |s| s.clone());
    PRESS.with(|pr| {
        *pr.borrow_mut() = Some(Press {
            hwnd,
            start: p,
            item,
            ctrl,
            shift,
            base,
            band: None,
        })
    });
    container::render_now(hwnd);
}

fn past_threshold(a: POINT, b: POINT) -> bool {
    // SAFETY: plain metric queries.
    let (cx, cy) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
    (a.x - b.x).abs() > cx || (a.y - b.y).abs() > cy
}

fn on_move(hwnd: HWND, lp: LPARAM) {
    let p = client_pt(lp);
    let Some((start, item, ctrl, base, banding)) = PRESS.with(|pr| {
        pr.borrow()
            .as_ref()
            .map(|x| (x.start, x.item, x.ctrl, x.base.clone(), x.band.is_some()))
    }) else {
        return;
    };
    if !banding && !past_threshold(start, p) {
        return;
    }
    match item {
        Some(_) => drag_selection_out(hwnd),
        None => {
            let band = Rect::new(
                start.x.min(p.x),
                start.y.min(p.y),
                (start.x - p.x).abs(),
                (start.y - p.y).abs(),
            );
            PRESS.with(|pr| {
                if let Some(x) = pr.borrow_mut().as_mut() {
                    x.band = Some(band);
                }
            });
            let (Some(a), Some(id)) = (app(), container::id_of(hwnd)) else {
                return;
            };
            let g = container::item_grid_of(hwnd);
            let scroll = container::scroll_of(&a, id);
            let inside: Vec<usize> = (0..items::item_count(&a, id))
                .filter(|&i| intersects(g.cell_rect(i, scroll), band))
                .collect();
            with_sel(id, |s| {
                *s = base;
                s.rect(&inside, ctrl);
            });
            container::render_now(hwnd);
        }
    }
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

fn on_left_up(hwnd: HWND) {
    let Some(pr) = PRESS.with(|p| p.borrow_mut().take()) else {
        return;
    };
    // SAFETY: releasing our own capture (state already taken: WM_CAPTURECHANGED is a no-op).
    let _ = unsafe { ReleaseCapture() };
    if let (Some(i), false, false, None) = (pr.item, pr.ctrl, pr.shift, pr.band) {
        if let Some(id) = container::id_of(hwnd) {
            with_sel(id, |s| s.click(i));
        }
    }
    container::render_now(hwnd);
}

/// Drag the selected files out (to the desktop, Explorer, a group box, or within this box).
fn drag_selection_out(hwnd: HWND) {
    PRESS.with(|p| p.borrow_mut().take());
    // SAFETY: releasing our own capture before the OLE drag loop takes the mouse.
    let _ = unsafe { ReleaseCapture() };
    let (Some(a), Some(id)) = (app(), container::id_of(hwnd)) else {
        return;
    };
    let indices = with_sel(id, |s| s.items());
    let paths = item_paths(&a, id, &indices);
    if paths.is_empty() {
        return;
    }
    DRAGGING_FROM.with(|d| *d.borrow_mut() = Some((id, indices)));
    let r = shellops::drag_out(hwnd, &paths);
    DRAGGING_FROM.with(|d| *d.borrow_mut() = None);
    // Whatever effect the target reports (Explorer's same-drive move may say NONE): the files
    // themselves tell whether they left the box and landed on a desktop.
    match r {
        Ok(_) => remember_dragged_to_desktop(&a, &paths),
        Err(e) => log::warn!("drag out of the Apps box failed: {e}"),
    }
    crate::folderbox::sync(&a, id);
}

/// Files the user moved out of the Apps box onto the desktop stay there: never moved back in.
/// Names of the dragged files that left the Apps folder and now sit in one of `desktops`.
fn moved_onto(paths: &[String], desktops: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter(|p| !Path::new(p).exists())
        .filter_map(|p| {
            Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .filter(|n| desktops.iter().any(|d| d.join(n).exists()))
        .collect()
}

pub fn remember_dragged_to_desktop(a: &App, paths: &[String]) {
    let (user, public) = crate::mover::desktops();
    let desktops: Vec<PathBuf> = [user, public].into_iter().flatten().collect();
    let names = moved_onto(paths, &desktops);
    add_exceptions(a, &names);
}

/// Cut files may be pasted onto the desktop: the mover must not take them straight back. If
/// they go elsewhere, the names stay exceptions until a file of that name is put back in the box.
fn keep_cut_files_off_the_mover(a: &App, paths: &[String]) {
    let names: Vec<String> = paths
        .iter()
        .filter_map(|p| Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    add_exceptions(a, &names);
}

fn add_exceptions(a: &App, names: &[String]) {
    if names.is_empty() {
        return;
    }
    {
        let mut c = a.config.borrow_mut();
        c.move_exceptions = gg_core::with_exceptions(&c.move_exceptions, names);
    }
    log::info!("kept on the desktop by the user: {names:?}");
    a.mark_dirty();
}

/// Files the user put into the Apps box by hand are no longer exceptions.
pub fn forget_exceptions(a: &App, names: &[String]) {
    let changed = {
        let mut c = a.config.borrow_mut();
        let before = c.move_exceptions.len();
        c.move_exceptions
            .retain(|e| !names.iter().any(|n| n.eq_ignore_ascii_case(e)));
        before != c.move_exceptions.len()
    };
    if changed {
        a.mark_dirty();
    }
}

/// Give the keyboard focus back to the box after a shell operation or dialog took it, as the
/// desktop keeps it after paste or delete.
fn refocus(hwnd: HWND) {
    // SAFETY: our own window; we were the foreground process when the operation started.
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
}

fn open_selected(hwnd: HWND) {
    let (Some(a), Some(id)) = (app(), container::id_of(hwnd)) else {
        return;
    };
    for p in selected_paths(&a, id) {
        match crate::launch::open(&ItemTarget::Path(p.clone()), false) {
            Ok(()) => log::info!("opened {p}"),
            Err(e) => notify_failure(&a, &format!("open '{p}'"), &e),
        }
    }
}

/// Right-click on an item: the real Windows menu for the selection. `false` = not on an item
/// (the caller shows the box menu, with Paste).
fn on_right_up(hwnd: HWND, lp: LPARAM) -> bool {
    let p = client_pt(lp);
    let (Some(a), Some(id), Some(i)) = (app(), container::id_of(hwnd), hit(hwnd, p)) else {
        return false;
    };
    with_sel(id, |s| {
        if !s.contains(i) {
            s.click(i);
        }
    });
    container::render_now(hwnd);
    let paths = selected_paths(&a, id);
    match shellops::context_menu(hwnd, to_screen(hwnd, p), &paths, key_down(VK_SHIFT.0)) {
        Ok(MenuChoice::Rename) => rename_focused(hwnd),
        Ok(MenuChoice::Delete) => delete_selected(hwnd),
        Ok(MenuChoice::Cut) => keep_cut_files_off_the_mover(&a, &paths),
        Ok(MenuChoice::Done | MenuChoice::Nothing) => {}
        Err(e) => log::error!("shell menu failed: {e}"),
    }
    true
}

fn on_key(hwnd: HWND, vk: u16) -> bool {
    let (Some(a), Some(id)) = (app(), container::id_of(hwnd)) else {
        return false;
    };
    let ctrl = key_down(VK_CONTROL.0);
    let n = items::item_count(&a, id);
    let arrow = match vk {
        v if v == VK_LEFT.0 => Some(Arrow::Left),
        v if v == VK_RIGHT.0 => Some(Arrow::Right),
        v if v == VK_UP.0 => Some(Arrow::Up),
        v if v == VK_DOWN.0 => Some(Arrow::Down),
        _ => None,
    };
    if let Some(dir) = arrow {
        let g = container::item_grid_of(hwnd);
        let focus = with_sel(id, |s| {
            // Items run down the columns: arrows move along the column, then across.
            let (dir, along) = match g.rows() {
                0 => (dir, g.cols),
                rows => (dir.transposed(), rows),
            };
            s.arrow(dir, along, n, key_down(VK_SHIFT.0));
            s.focus()
        });
        if let Some(f) = focus {
            scroll_into_view(&a, hwnd, id, f);
        }
        container::render_now(hwnd);
        return true;
    }
    match vk {
        v if v == VK_RETURN.0 => open_selected(hwnd),
        v if v == VK_DELETE.0 => delete_selected(hwnd),
        v if v == VK_F2.0 => rename_focused(hwnd),
        v if v == VK_F5.0 => crate::folderbox::sync(&a, id),
        v if v == VK_ESCAPE.0 => {
            with_sel(id, |s| s.clear());
            container::render_now(hwnd);
        }
        v if ctrl && v == VK_A.0 => {
            with_sel(id, |s| s.select_all(n));
            container::render_now(hwnd);
        }
        v if ctrl && (v == VK_C.0 || v == VK_X.0) => {
            let paths = selected_paths(&a, id);
            if !paths.is_empty() {
                match shellops::clipboard_put(hwnd, &paths, v == VK_X.0) {
                    Ok(()) if v == VK_X.0 => keep_cut_files_off_the_mover(&a, &paths),
                    Ok(()) => {}
                    Err(e) => notify_failure(&a, "copy to the clipboard", &e),
                }
            }
        }
        v if ctrl && v == VK_V.0 => paste(hwnd),
        _ => return false,
    }
    true
}

fn scroll_into_view(a: &App, hwnd: HWND, id: u64, i: usize) {
    let g = container::item_grid_of(hwnd);
    let scroll = container::scroll_of(a, id);
    let c = g.cell_rect(i, scroll);
    let delta = if c.y < g.area.y {
        c.y - g.area.y
    } else if c.bottom() > g.area.bottom() {
        c.bottom() - g.area.bottom()
    } else {
        0
    };
    if delta != 0 {
        let max = g.max_scroll(items::item_count(a, id));
        container::set_scroll(a, id, gg_core::clamp_scroll(scroll + delta, max));
    }
}

/// Paste files from the clipboard into the box's folder (Explorer's own paste).
pub fn paste(hwnd: HWND) {
    let (Some(a), Some(id)) = (app(), container::id_of(hwnd)) else {
        return;
    };
    let Some(dir) = folder_of(&a, id) else { return };
    let names: Vec<String> = clipboard_names();
    match shellops::paste_into(hwnd, &dir) {
        Ok(()) => forget_exceptions(&a, &names),
        Err(e) => notify_failure(&a, "paste", &e),
    }
    refocus(hwnd);
    crate::folderbox::sync(&a, id);
}

fn clipboard_names() -> Vec<String> {
    // SAFETY: read-only access to the clipboard's data object.
    unsafe { windows::Win32::System::Ole::OleGetClipboard() }
        .map(|d| file_names(&items::targets_from_data_object(&d)))
        .unwrap_or_default()
}

/// File names of dropped/pasted targets.
pub fn file_names(t: &[(ItemTarget, Option<String>)]) -> Vec<String> {
    t.iter()
        .filter_map(|(t, _)| {
            Path::new(t.value())
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .collect()
}

/// Delete the selected files to the Recycle Bin. When group boxes also show one of them, the
/// confirmation names those groups (their icons then show dimmed).
fn delete_selected(hwnd: HWND) {
    let (Some(a), Some(id)) = (app(), container::id_of(hwnd)) else {
        return;
    };
    let paths = selected_paths(&a, id);
    if paths.is_empty() {
        return;
    }
    let mut groups: Vec<String> = {
        let cfg = a.config.borrow();
        paths
            .iter()
            .flat_map(|p| gg_core::groups_showing(&cfg, p))
            .collect()
    };
    groups.sort();
    groups.dedup();
    let confirmed = !groups.is_empty();
    if confirmed && !confirm_shared_delete(hwnd, paths.len(), &groups) {
        return;
    }
    match shellops::recycle(hwnd, &paths, confirmed) {
        Ok(true) => {
            log::info!(
                "{} file(s) sent to the Recycle Bin from the Apps box",
                paths.len()
            );
            with_sel(id, |s| s.clear());
        }
        Ok(false) => {}
        Err(e) => notify_failure(&a, "delete", &e),
    }
    refocus(hwnd);
    crate::folderbox::sync(&a, id);
}

fn confirm_shared_delete(owner: HWND, n: usize, groups: &[String]) -> bool {
    let what = if n == 1 {
        "this shortcut".to_string()
    } else {
        format!("these {n} shortcuts")
    };
    let text: Vec<u16> = format!(
        "Move {what} to the Recycle Bin?\n\nAlso shown in: {}. Those icons will show dimmed.",
        groups.join(", ")
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: NUL-terminated strings that outlive the call.
    let r = unsafe {
        MessageBoxW(
            Some(owner),
            windows::core::PCWSTR(text.as_ptr()),
            windows::core::w!("GlassGrid"),
            MB_YESNO | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
    r == IDYES
}

/// Rename the focused (or first selected) file; group boxes showing it follow the new name.
fn rename_focused(hwnd: HWND) {
    let (Some(a), Some(id)) = (app(), container::id_of(hwnd)) else {
        return;
    };
    let Some(i) = with_sel(id, |s| {
        s.focus()
            .filter(|f| s.contains(*f))
            .or(s.items().first().copied())
    }) else {
        return;
    };
    let Some(old) = item_paths(&a, id, &[i]).pop() else {
        return;
    };
    let stem = Path::new(&old)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Ok(Some(input)) = crate::dialog::prompt_text("Rename", "New name:", &stem, 200) else {
        return;
    };
    let Some(new) = gg_core::renamed_path(&old, &input) else {
        tray::notify(
            a.main.get(),
            "GlassGrid",
            "That name can't be used for a file.",
        );
        return;
    };
    if new == old {
        return;
    }
    if let Err(e) = shellops::rename(&old, &new) {
        notify_failure(&a, "rename", &e);
        return;
    }
    let ids: Vec<u64> = {
        let mut cfg = a.config.borrow_mut();
        crate::folderbox::rewrite_targets(&mut cfg, &[(old.clone(), new.clone())]);
        cfg.containers
            .iter()
            .flat_map(|c| c.items.iter())
            .filter(|it| it.target.value().eq_ignore_ascii_case(&new))
            .map(|it| it.id)
            .collect()
    };
    {
        let mut names = a.names.borrow_mut();
        for item_id in ids {
            names.remove(&item_id);
        }
    }
    a.mark_dirty();
    log::info!("renamed {old} to {new}");
    container::invalidate_all(&a);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_that_left_and_landed_on_a_desktop_are_kept() {
        let base = std::env::temp_dir().join(format!("gg-test-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (apps, desk) = (base.join("apps"), base.join("desk"));
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&desk).unwrap();
        std::fs::write(desk.join("Moved.lnk"), b"x").unwrap(); // moved out to the desktop
        std::fs::write(apps.join("Stayed.lnk"), b"x").unwrap(); // copied out: still here
        std::fs::write(desk.join("Stayed.lnk"), b"x").unwrap();
        let paths: Vec<String> = ["Moved.lnk", "Stayed.lnk", "Elsewhere.lnk"]
            .iter()
            .map(|n| apps.join(n).to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            moved_onto(&paths, std::slice::from_ref(&desk)),
            vec!["Moved.lnk".to_string()]
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

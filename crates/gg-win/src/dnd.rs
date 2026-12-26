//! OLE drop target for a container. A group box answers LINK (else COPY), never MOVE: with an
//! unoptimized move, Explorer deletes the source after the drop, and a group only stores
//! references. A folder box (the Apps box) is a real folder: files dropped there are moved or
//! copied into it by Windows itself, with Explorer's rules (same drive moves, Ctrl copies, Shift
//! moves); its own items dragged within it are reordered.
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use gg_core::{choose_drop_effect, DropChoice};
use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE,
    DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDropTargetHelper};

use crate::app::app;
use crate::{container, items};

/// Holds a COM pointer that is only ever used on the UI (STA) thread.
struct StaOnly<T>(T);
// SAFETY: OLE calls a registered drop target only on the thread that called RegisterDragDrop
// (our single STA UI thread), so the wrapped pointer is never touched from another thread.
unsafe impl<T> Send for StaOnly<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for StaOnly<T> {}

#[implement(IDropTarget)]
pub struct DropTarget {
    hwnd: isize,
    accepts: AtomicBool,
    /// What a drop on a folder box would do (decided on drag enter).
    mode: StaOnly<RefCell<Mode>>,
    /// Draws Explorer's drag image over our window (optional nicety).
    helper: StaOnly<Option<IDropTargetHelper>>,
}

impl DropTarget {
    pub fn create(hwnd: HWND) -> IDropTarget {
        // SAFETY: standard in-proc COM object creation on the STA UI thread.
        let helper =
            unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
        DropTarget {
            hwnd: hwnd.0 as isize,
            accepts: AtomicBool::new(false),
            mode: StaOnly(RefCell::new(Mode::Refs)),
            helper: StaOnly(helper),
        }
        .into()
    }
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }
}

fn effect_for(allowed: DROPEFFECT) -> DROPEFFECT {
    match choose_drop_effect(
        (allowed & DROPEFFECT_LINK) == DROPEFFECT_LINK,
        (allowed & DROPEFFECT_COPY) == DROPEFFECT_COPY,
    ) {
        DropChoice::Link => DROPEFFECT_LINK,
        DropChoice::Copy => DROPEFFECT_COPY,
        DropChoice::None => DROPEFFECT_NONE,
    }
}

#[derive(Clone)]
enum Mode {
    /// A group box: references only.
    Refs,
    /// The box's own items, dragged within it.
    Reorder(Vec<usize>),
    /// Files from elsewhere, dropped into the box's folder.
    Files { dir: PathBuf, first: String },
    /// Non-file shell items (Recycle Bin, This PC, …): a shortcut to each is saved in the
    /// folder, as Explorer does. (parsing name, display name)
    Links {
        dir: PathBuf,
        items: Vec<(String, String)>,
    },
    /// Not accepted (folders, files already in the folder, a mix of files and shell items).
    Refuse,
}

const MK_SHIFT: u32 = 0x4;
const MK_CONTROL: u32 = 0x8;

/// Decide what dragging `data` over folder box `id` does.
fn folder_mode(id: u64, data: &IDataObject) -> Mode {
    if let Some((from, picked)) = crate::folderui::dragging_from() {
        if from == id {
            return Mode::Reorder(picked);
        }
    }
    let Some(dir) = app().and_then(|a| a.config.borrow().container(id)?.folder.clone()) else {
        return Mode::Refuse;
    };
    let dir = PathBuf::from(dir);
    let targets = items::targets_from_data_object(data);
    let shell: Vec<(String, String)> = targets
        .iter()
        .filter_map(|(t, name)| match t {
            gg_core::ItemTarget::Shell(s) => Some((s.clone(), name.clone().unwrap_or_default())),
            gg_core::ItemTarget::Path(_) => None,
        })
        .collect();
    if !shell.is_empty() && shell.len() == targets.len() {
        return Mode::Links { dir, items: shell };
    }
    let paths: Vec<String> = targets
        .into_iter()
        .filter_map(|(t, _)| match t {
            gg_core::ItemTarget::Path(p) => Some(p),
            gg_core::ItemTarget::Shell(_) => None,
        })
        .collect();
    let all_files = !paths.is_empty() && paths.iter().all(|p| std::path::Path::new(p).is_file());
    let all_here = paths
        .iter()
        .all(|p| std::path::Path::new(p).parent().is_some_and(|d| d == dir));
    match (all_files && !all_here, paths.first()) {
        (true, Some(first)) => Mode::Files {
            first: first.clone(),
            dir,
        },
        _ => Mode::Refuse,
    }
}

/// A shortcut in `dir` for each dropped shell item, named after it (never overwriting).
fn save_links(dir: &std::path::Path, items: &[(String, String)]) {
    for (parsing, display) in items {
        let taken: Vec<String> = std::fs::read_dir(dir)
            .map(|r| {
                r.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        let file = dir.join(gg_core::shortcut_name(display, &taken));
        match crate::shellops::save_shell_link(parsing, &file) {
            Ok(()) => log::info!("shortcut to {display} saved as {}", file.display()),
            Err(e) => log::warn!("cannot save a shortcut to {display}: {e}"),
        }
    }
}

fn folder_effect(mode: &Mode, keys: u32, allowed: DROPEFFECT) -> DROPEFFECT {
    let can = |e: DROPEFFECT| (allowed & e) == e;
    match mode {
        Mode::Reorder(_) if can(DROPEFFECT_MOVE) => DROPEFFECT_MOVE,
        Mode::Links { .. } if can(DROPEFFECT_LINK) => DROPEFFECT_LINK,
        Mode::Files { dir, first } => match gg_core::file_drop_effect(
            crate::shellops::same_volume(first, dir),
            keys & MK_CONTROL != 0,
            keys & MK_SHIFT != 0,
            can(DROPEFFECT_MOVE),
            can(DROPEFFECT_COPY),
        ) {
            gg_core::FileDrop::Move => DROPEFFECT_MOVE,
            gg_core::FileDrop::Copy => DROPEFFECT_COPY,
            gg_core::FileDrop::None => DROPEFFECT_NONE,
        },
        _ => DROPEFFECT_NONE,
    }
}

impl DropTarget {
    /// The effect to show; group boxes keep the link-first rule.
    fn effect(&self, keys: MODIFIERKEYS_FLAGS, pdweffect: *mut DROPEFFECT) -> DROPEFFECT {
        let mode = self.mode.0.borrow().clone();
        if matches!(mode, Mode::Refs) {
            return answer(self.accepts.load(Ordering::Relaxed), pdweffect);
        }
        if pdweffect.is_null() {
            return DROPEFFECT_NONE;
        }
        // SAFETY: OLE passes a valid in/out pointer for the duration of the call.
        unsafe {
            let e = folder_effect(&mode, keys.0, *pdweffect);
            *pdweffect = e;
            e
        }
    }

    /// Complete a drop on a folder box. Returns the effect reported back to the source.
    fn drop_on_folder(&self, data: &IDataObject, e: DROPEFFECT, at: usize) -> DROPEFFECT {
        let (Some(a), Some(id)) = (app(), container::id_of(self.hwnd())) else {
            return DROPEFFECT_NONE;
        };
        let mode = self.mode.0.borrow().clone();
        match mode {
            Mode::Reorder(picked) => {
                let changed = {
                    let mut cfg = a.config.borrow_mut();
                    cfg.container_mut(id).is_some_and(|c| {
                        let next = gg_core::move_many(&c.items, &picked, at);
                        let changed = next.iter().map(|i| i.id).ne(c.items.iter().map(|i| i.id));
                        crate::folderui::items_changed(id, &c.items, &next);
                        c.items = next;
                        changed
                    })
                };
                if changed {
                    a.mark_dirty();
                }
                e
            }
            Mode::Links { dir, items } if e != DROPEFFECT_NONE => {
                save_links(&dir, &items);
                crate::folderbox::sync(&a, id);
                e
            }
            Mode::Files { dir, .. } if e != DROPEFFECT_NONE => {
                let mv = e == DROPEFFECT_MOVE;
                let names = crate::folderui::file_names(&items::targets_from_data_object(data));
                match crate::shellops::move_or_copy_into(self.hwnd(), data, &dir, mv) {
                    Ok(()) => {
                        log::info!(
                            "{} file(s) {} into the Apps box",
                            names.len(),
                            if mv { "moved" } else { "copied" }
                        );
                        crate::folderui::forget_exceptions(&a, &names);
                    }
                    Err(e) => log::warn!("drop into the Apps box failed: {e}"),
                }
                crate::folderbox::sync(&a, id);
                // The move is already done: the source must not delete anything itself.
                if mv {
                    DROPEFFECT_NONE
                } else {
                    e
                }
            }
            _ => DROPEFFECT_NONE,
        }
    }
}

/// Write the answer; `pdweffect` carries the source's allowed effects in and ours out.
fn answer(accepts: bool, pdweffect: *mut DROPEFFECT) -> DROPEFFECT {
    if pdweffect.is_null() {
        return DROPEFFECT_NONE;
    }
    // SAFETY: OLE passes a valid in/out pointer for the duration of the call.
    unsafe {
        let e = if accepts {
            effect_for(*pdweffect)
        } else {
            DROPEFFECT_NONE
        };
        *pdweffect = e;
        e
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let mode = match (
            container::is_folder(self.hwnd()),
            container::id_of(self.hwnd()),
            data.as_ref(),
        ) {
            (true, Some(id), Some(d)) => folder_mode(id, d),
            (true, ..) => Mode::Refuse,
            _ => Mode::Refs,
        };
        let ok = match &mode {
            Mode::Refs => data.as_ref().is_some_and(items::accepts),
            Mode::Refuse => false,
            _ => true,
        };
        *self.mode.0.borrow_mut() = mode;
        self.accepts.store(ok, Ordering::Relaxed);
        let e = self.effect(keys, pdweffect);
        container::set_drop_marker(self.hwnd(), ok.then_some((pt.x, pt.y)));
        if let (Some(h), Some(d)) = (&self.helper.0, data.as_ref()) {
            // SAFETY: helper and data valid for the call.
            let _ = unsafe { h.DragEnter(self.hwnd(), d, &POINT { x: pt.x, y: pt.y }, e) };
        }
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let ok = self.accepts.load(Ordering::Relaxed);
        let e = self.effect(keys, pdweffect);
        container::set_drop_marker(self.hwnd(), ok.then_some((pt.x, pt.y)));
        if let Some(h) = &self.helper.0 {
            // SAFETY: as above.
            let _ = unsafe { h.DragOver(&POINT { x: pt.x, y: pt.y }, e) };
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        container::set_drop_marker(self.hwnd(), None);
        if let Some(h) = &self.helper.0 {
            // SAFETY: as above.
            let _ = unsafe { h.DragLeave() };
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let e = self.effect(keys, pdweffect);
        let at = container::insert_index_at(self.hwnd(), (pt.x, pt.y));
        container::set_drop_marker(self.hwnd(), None);
        if let (Some(h), Some(d)) = (&self.helper.0, data.as_ref()) {
            // SAFETY: as above.
            let _ = unsafe { h.Drop(d, &POINT { x: pt.x, y: pt.y }, e) };
        }
        let (Some(a), Some(d), Some(id)) = (app(), data.as_ref(), container::id_of(self.hwnd()))
        else {
            return Ok(());
        };
        if e == DROPEFFECT_NONE {
            return Ok(());
        }
        if container::is_folder(self.hwnd()) {
            let reported = self.drop_on_folder(d, e, at);
            if !pdweffect.is_null() {
                // SAFETY: valid in/out pointer for the duration of the call.
                unsafe { *pdweffect = reported };
            }
            container::render_now(self.hwnd());
            return Ok(());
        }
        // Nothing dropped is ever opened or executed: only references are recorded.
        let dropped = items::targets_from_data_object(d);
        log::info!(
            "drop on container {id}: {} item(s), effect={:?}",
            dropped.len(),
            e.0
        );
        items::add_dropped(&a, id, dropped, at);
        container::render_now(self.hwnd());
        Ok(())
    }
}

//! OLE drop target for a container. Answers LINK (else COPY), never MOVE: with an unoptimized
//! move, Explorer deletes the source after the drop, and GlassGrid only stores references.
use std::sync::atomic::{AtomicBool, Ordering};

use gg_core::{choose_drop_effect, DropChoice};
use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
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
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let ok = data.as_ref().is_some_and(items::accepts);
        self.accepts.store(ok, Ordering::Relaxed);
        let e = answer(ok, pdweffect);
        container::set_drop_marker(self.hwnd(), ok.then_some((pt.x, pt.y)));
        if let (Some(h), Some(d)) = (&self.helper.0, data.as_ref()) {
            // SAFETY: helper and data valid for the call.
            let _ = unsafe { h.DragEnter(self.hwnd(), d, &POINT { x: pt.x, y: pt.y }, e) };
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let ok = self.accepts.load(Ordering::Relaxed);
        let e = answer(ok, pdweffect);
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
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let ok = self.accepts.load(Ordering::Relaxed);
        let e = answer(ok, pdweffect);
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

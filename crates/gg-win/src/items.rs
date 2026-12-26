//! Items in containers: turning dropped data into references, display names, adding.
//! Everything here reads the shell only; no referenced file is ever modified.
use gg_core::{add_targets, ItemGrid, ItemTarget};
use windows::core::Result;
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{ReleaseStgMedium, CF_HDROP};
use windows::Win32::UI::Shell::{
    DragQueryFileW, IShellItem, IShellItemArray, SHCreateItemFromParsingName,
    SHCreateShellItemArrayFromDataObject, HDROP, SIGDN, SIGDN_DESKTOPABSOLUTEPARSING,
    SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
};

use crate::app::App;
use crate::util::take_pwstr;

fn name_of(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: valid shell item; the returned string is CoTaskMem-owned and freed by take_pwstr.
    unsafe { item.GetDisplayName(kind) }
        .ok()
        .map(take_pwstr)
        .filter(|s| !s.is_empty())
}

fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// File paths from a plain `CF_HDROP` (offered by most non-Explorer drag sources).
fn paths_from_hdrop(data: &IDataObject) -> Vec<String> {
    let fmt = hdrop_format();
    // SAFETY: we own the returned medium and release it below; the HDROP is only read.
    unsafe {
        let Ok(mut medium) = data.GetData(&fmt) else {
            return Vec::new();
        };
        let hdrop = HDROP(medium.u.hGlobal.0);
        let n = DragQueryFileW(hdrop, u32::MAX, None);
        let paths = (0..n)
            .filter_map(|i| {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
                (got > 0).then(|| String::from_utf16_lossy(&buf[..got]))
            })
            .collect();
        ReleaseStgMedium(&mut medium);
        paths
    }
}

/// What was dropped, as references plus their shell display names.
/// Shell items first (Explorer, virtual items such as Store apps), then a plain file list.
pub fn targets_from_data_object(data: &IDataObject) -> Vec<(ItemTarget, Option<String>)> {
    // SAFETY: data object comes from the drag source; the array is only read.
    let Ok(arr) = (unsafe { SHCreateShellItemArrayFromDataObject::<_, IShellItemArray>(data) })
    else {
        return paths_from_hdrop(data)
            .into_iter()
            .map(|p| (ItemTarget::Path(p), None))
            .collect();
    };
    // SAFETY: as above.
    let n = unsafe { arr.GetCount() }.unwrap_or(0);
    (0..n)
        // SAFETY: index < count.
        .filter_map(|i| unsafe { arr.GetItemAt(i) }.ok())
        .filter_map(|it| {
            let display = name_of(&it, SIGDN_NORMALDISPLAY);
            let target = match name_of(&it, SIGDN_FILESYSPATH) {
                Some(p) => ItemTarget::Path(p),
                None => ItemTarget::Shell(name_of(&it, SIGDN_DESKTOPABSOLUTEPARSING)?),
            };
            Some((target, display))
        })
        .collect()
}

/// Can this data object be dropped? (Cheap check used on drag enter.)
pub fn accepts(data: &IDataObject) -> bool {
    // SAFETY: read-only queries of the drag source's data.
    let shell = unsafe { SHCreateShellItemArrayFromDataObject::<_, IShellItemArray>(data) }
        .and_then(|a| unsafe { a.GetCount() })
        .is_ok_and(|n| n > 0);
    shell || unsafe { data.QueryGetData(&hdrop_format()) }.is_ok()
}

/// Label shown without asking the shell: `.lnk`/`.url` without extension, otherwise the file name.
pub fn fallback_name(t: &ItemTarget) -> String {
    let v = t.value();
    match t {
        ItemTarget::Path(p) => {
            let path = std::path::Path::new(p);
            let is_link = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"));
            let part = if is_link {
                path.file_stem()
            } else {
                path.file_name()
            };
            part.and_then(|s| s.to_str()).unwrap_or(v).to_string()
        }
        ItemTarget::Shell(s) => s.rsplit(['\\', '!']).next().unwrap_or(s).to_string(),
    }
}

/// The shell's display name for a target (honours the user's "hide extensions" setting).
#[allow(dead_code)] // used by the background worker (Phase 2 Task 5)
pub fn display_name(t: &ItemTarget) -> Option<String> {
    let w: Vec<u16> = t.value().encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated path; read-only shell query.
    let item: Result<IShellItem> =
        unsafe { SHCreateItemFromParsingName(windows::core::PCWSTR(w.as_ptr()), None) };
    item.ok().and_then(|i| name_of(&i, SIGDN_NORMALDISPLAY))
}

/// Label to draw for an item: user override, then cached shell name, then the fallback.
pub fn label_for(a: &App, id: u64, label: Option<&str>, t: &ItemTarget) -> String {
    if let Some(l) = label {
        return l.to_string();
    }
    a.names
        .borrow()
        .get(&id)
        .cloned()
        .unwrap_or_else(|| fallback_name(t))
}

/// Insert dropped targets into container `id` at `at`. Returns how many were new.
pub fn add_dropped(
    a: &App,
    id: u64,
    dropped: Vec<(ItemTarget, Option<String>)>,
    at: usize,
) -> usize {
    let (added, new_names) = {
        let mut cfg = a.config.borrow_mut();
        let mut next = cfg.next_id;
        let Some(c) = cfg.container_mut(id) else {
            return 0;
        };
        let targets: Vec<ItemTarget> = dropped.iter().map(|(t, _)| t.clone()).collect();
        let (items, added) = add_targets(&c.items, targets, at, || {
            next += 1;
            next - 1
        });
        let names: Vec<(u64, String)> = items
            .iter()
            .filter_map(|it| {
                dropped
                    .iter()
                    .find(|(t, _)| t.same_as(&it.target))
                    .and_then(|(_, n)| n.clone())
                    .map(|n| (it.id, n))
            })
            .collect();
        c.items = items;
        cfg.next_id = next;
        (added, names)
    };
    a.names.borrow_mut().extend(new_names);
    if added > 0 {
        a.mark_dirty();
    }
    log::info!("container {id}: {added} item(s) added (references only)");
    added
}

/// Move item `from` to insert position `to` inside container `id`.
pub fn reorder(a: &App, id: u64, from: usize, to: usize) {
    let changed = {
        let mut cfg = a.config.borrow_mut();
        let Some(c) = cfg.container_mut(id) else {
            return;
        };
        let moved = gg_core::move_within(&c.items, from, to);
        let changed = moved.iter().map(|i| i.id).ne(c.items.iter().map(|i| i.id));
        c.items = moved;
        changed
    };
    if changed {
        a.mark_dirty();
    }
}

/// Move (or with `copy`, duplicate) item `index` of container `from` into container `to` at
/// `at`. A reference already present in `to` is not added twice; a move still removes it from
/// `from`. A moved item keeps its id (and so its label and cached icon).
pub fn transfer(a: &App, from: u64, index: usize, to: u64, at: usize, copy: bool) {
    let changed = {
        let mut cfg = a.config.borrow_mut();
        let Some(item) = cfg
            .container(from)
            .and_then(|c| c.items.get(index))
            .cloned()
        else {
            return;
        };
        let mut next = cfg.next_id;
        let Some(dst) = cfg.container_mut(to) else {
            return;
        };
        let (mut list, added) = add_targets(&dst.items, vec![item.target.clone()], at, || {
            next += 1;
            next - 1
        });
        if added == 1 {
            if let Some(new) = list.iter_mut().find(|i| i.target.same_as(&item.target)) {
                // A copy gets a fresh id but the same label; a move keeps the original item.
                *new = if copy {
                    gg_core::ItemRef {
                        id: new.id,
                        ..item.clone()
                    }
                } else {
                    item.clone()
                };
            }
        }
        dst.items = list;
        if copy {
            cfg.next_id = next;
        } else if let Some(src) = cfg.container_mut(from) {
            src.items.remove(index);
        }
        added == 1 || !copy
    };
    if changed {
        a.mark_dirty();
    }
}

/// Take item `index` out of container `id` (the reference only).
pub fn remove(a: &App, id: u64, index: usize) {
    let removed = {
        let mut cfg = a.config.borrow_mut();
        let Some(c) = cfg.container_mut(id) else {
            return;
        };
        (index < c.items.len()).then(|| c.items.remove(index))
    };
    if let Some(it) = removed {
        log::info!("container {id}: item {} removed (reference only)", it.id);
        a.mark_dirty();
    }
}

/// The item at `index` of container `id`, cloned (no borrow escapes).
pub fn item_at(a: &App, id: u64, index: usize) -> Option<gg_core::ItemRef> {
    a.config.borrow().container(id)?.items.get(index).cloned()
}

pub fn item_count(a: &App, id: u64) -> usize {
    a.config.borrow().container(id).map_or(0, |c| c.items.len())
}

/// Item grid for a window of `size` at `dpi` (container-relative px).
pub fn grid_for(size: (i32, i32), m: GridMetrics) -> ItemGrid {
    let x = m.margin + m.padding;
    let y = m.margin + m.title + m.padding;
    ItemGrid::new(
        gg_core::Rect::new(x, y, size.0 - 2 * x, size.1 - y - m.margin - m.padding),
        m.cell_w,
        m.cell_h,
    )
}

/// Pixel metrics `grid_for` needs (from the container's DPI metrics).
#[derive(Debug, Clone, Copy)]
pub struct GridMetrics {
    pub margin: i32,
    pub title: i32,
    pub padding: i32,
    pub cell_w: i32,
    pub cell_h: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

    #[test]
    fn a_dropped_recycle_bin_is_read_as_a_shell_item() {
        // SAFETY: test thread joins an STA; balanced below.
        let _ = unsafe {
            windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            )
        };
        // The same kind of data object Explorer hands over when the Recycle Bin is dragged.
        let data = crate::shellops::data_object(&[RECYCLE_BIN.to_string()]).unwrap();
        let got = targets_from_data_object(&data);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, ItemTarget::Shell(RECYCLE_BIN.to_string()));
        assert!(got[0].1.as_deref().is_some_and(|n| !n.is_empty()));
    }

    #[test]
    fn fallback_hides_link_extensions_only() {
        assert_eq!(
            fallback_name(&ItemTarget::Path(r"C:\d\Word.lnk".into())),
            "Word"
        );
        assert_eq!(
            fallback_name(&ItemTarget::Path(r"C:\d\Site.URL".into())),
            "Site"
        );
        assert_eq!(
            fallback_name(&ItemTarget::Path(r"C:\d\report.pdf".into())),
            "report.pdf"
        );
        assert_eq!(
            fallback_name(&ItemTarget::Path(r"C:\d\Folder".into())),
            "Folder"
        );
        assert_eq!(
            fallback_name(&ItemTarget::Shell(r"::{4234}\Microsoft.Calc_8w!App".into())),
            "App"
        );
    }
}

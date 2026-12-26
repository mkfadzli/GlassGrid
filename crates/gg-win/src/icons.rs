//! Shell icons, rendered on one background thread and cached on disk (`cache\icons\*.ggi`).
//! The worker only reads the shell; it never opens or changes the referenced items.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use gg_core::icon_cache::{cache_key, decode, encode, MAX_ICON_PX};
use gg_core::ItemTarget;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY,
    SIIGBF_BIGGERSIZEOK, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::util::take_pwstr;

/// Posted to the main window when results are waiting in `Icons::take_ready`.
pub const WM_APP_ICONS_READY: u32 = WM_APP + 4;

struct Request {
    item_id: u64,
    target: ItemTarget,
    px: u32,
}

/// One finished icon. `bgra` is premultiplied, top-down, `w * h * 4` bytes (empty when missing).
pub struct IconResult {
    pub item_id: u64,
    pub px: u32,
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
    /// The target no longer exists (deleted file, unplugged drive).
    pub missing: bool,
    /// The shell's display name, when it could be read.
    pub name: Option<String>,
    /// Its icon changes on its own (a shortcut to the Recycle Bin): never served from the disk
    /// cache, and asked for again when the shell reports a change.
    pub live: bool,
}

pub struct Icons {
    tx: Sender<Request>,
    ready: Arc<Mutex<Vec<IconResult>>>,
}

impl Icons {
    pub fn start(main: HWND, cache_dir: PathBuf) -> Icons {
        let (tx, rx) = channel();
        let ready = Arc::new(Mutex::new(Vec::new()));
        let out = Arc::clone(&ready);
        let main = main.0 as isize;
        let spawned = std::thread::Builder::new()
            .name("icons".into())
            .spawn(move || worker(rx, out, main, cache_dir));
        if let Err(e) = spawned {
            log::error!("icon worker could not start (placeholders will be shown): {e}");
        }
        Icons { tx, ready }
    }

    pub fn request(&self, item_id: u64, target: ItemTarget, px: u32) {
        // A closed channel means the worker is gone; placeholders stay, which is fine.
        let _ = self.tx.send(Request {
            item_id,
            target,
            px,
        });
    }

    pub fn take_ready(&self) -> Vec<IconResult> {
        self.ready
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }
}

/// UI-thread view of icons: GPU bitmaps by (item, px), pixels not yet uploaded, what was
/// already requested, and which items are missing. Bitmaps are created lazily while drawing.
/// The available size closest to `want`; on a tie the larger (it scales down more cleanly).
fn nearest_px(available: &[u32], want: u32) -> Option<u32> {
    available
        .iter()
        .copied()
        .min_by_key(|&p| (p.abs_diff(want), std::cmp::Reverse(p)))
}

#[derive(Default)]
pub struct IconState {
    bitmaps: HashMap<(u64, u32), ID2D1Bitmap1>,
    pixels: HashMap<(u64, u32), (u32, u32, Vec<u8>)>,
    requested: HashSet<(u64, u32)>,
    missing: HashSet<u64>,
    live: HashSet<u64>,
}

impl IconState {
    pub fn absorb(&mut self, results: Vec<IconResult>, names: &mut HashMap<u64, String>) {
        for r in results {
            if let Some(n) = r.name {
                names.insert(r.item_id, n);
            }
            if r.missing {
                self.missing.insert(r.item_id);
            } else {
                self.missing.remove(&r.item_id);
            }
            if r.live {
                self.live.insert(r.item_id);
            } else {
                self.live.remove(&r.item_id);
            }
            if !r.bgra.is_empty() {
                self.bitmaps.remove(&(r.item_id, r.px));
                self.pixels.insert((r.item_id, r.px), (r.w, r.h, r.bgra));
            }
        }
    }

    /// Every (item, size) already asked for whose icon is live: to ask again after the shell
    /// reports a change.
    pub fn live_requests(&self) -> Vec<(u64, u32)> {
        self.requested
            .iter()
            .filter(|(id, _)| self.live.contains(id))
            .copied()
            .collect()
    }

    /// Mark an item missing or present; returns whether that changed.
    pub fn set_missing(&mut self, item_id: u64, missing: bool) -> bool {
        if missing {
            return self.missing.insert(item_id);
        }
        let back = self.missing.remove(&item_id);
        if back {
            // Its icon was never loaded (or was a placeholder): ask again.
            self.requested.retain(|(i, _)| *i != item_id);
            self.bitmaps.retain(|(i, _), _| *i != item_id);
        }
        back
    }

    pub fn is_missing(&self, item_id: u64) -> bool {
        self.missing.contains(&item_id)
    }

    /// The bitmap for an item, uploading pending pixels on `dc`'s device. `None` (placeholder)
    /// when not ready; the first call for a key asks the worker.
    pub fn bitmap(
        &mut self,
        dc: &ID2D1DeviceContext,
        icons: Option<&Icons>,
        item_id: u64,
        target: &ItemTarget,
        px: u32,
        request: bool,
    ) -> Option<ID2D1Bitmap1> {
        let key = (item_id, px);
        if let Some(b) = self.bitmaps.get(&key) {
            return Some(b.clone());
        }
        if let Some((w, h, bgra)) = self.pixels.remove(&key) {
            match upload(dc, w, h, &bgra) {
                Ok(b) => {
                    self.keep_only_size(item_id, px);
                    self.bitmaps.insert(key, b.clone());
                    return Some(b);
                }
                Err(e) => log::error!("icon upload failed for item {item_id}: {e}"),
            }
        }
        // During a live resize the size changes every few pixels: ask only once it settles.
        if request && self.requested.insert(key) {
            if let Some(i) = icons {
                i.request(item_id, target.clone(), px);
            }
        }
        // Meanwhile draw the closest size we already have (scaled) instead of a placeholder.
        let sizes: Vec<u32> = self
            .bitmaps
            .keys()
            .filter(|k| k.0 == item_id)
            .map(|k| k.1)
            .collect();
        nearest_px(&sizes, px).and_then(|p| self.bitmaps.get(&(item_id, p)).cloned())
    }

    /// The exact size arrived: older sizes of this item are no longer needed.
    fn keep_only_size(&mut self, item_id: u64, px: u32) {
        let other = |k: &(u64, u32)| k.0 == item_id && k.1 != px;
        self.bitmaps.retain(|k, _| !other(k));
        self.pixels.retain(|k, _| !other(k));
        self.requested.retain(|k| !other(k));
    }

    /// After a GPU device loss: bitmaps are invalid; re-request them (served from disk).
    pub fn forget_bitmaps(&mut self) {
        self.bitmaps.clear();
        self.pixels.clear();
        self.requested.clear();
    }
}

fn upload(
    dc: &ID2D1DeviceContext,
    w: u32,
    h: u32,
    bgra: &[u8],
) -> windows::core::Result<ID2D1Bitmap1> {
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    // SAFETY: `bgra` holds w*h*4 bytes (checked by decode / copy_bits); copied by D2D.
    unsafe {
        dc.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            Some(bgra.as_ptr().cast()),
            w * 4,
            &props,
        )
    }
}

fn worker(rx: Receiver<Request>, out: Arc<Mutex<Vec<IconResult>>>, main: isize, cache: PathBuf) {
    // SAFETY: per-thread COM init for shell objects; balanced by CoUninitialize below.
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
        log::error!("icon worker: COM unavailable");
        return;
    }
    let _ = std::fs::create_dir_all(&cache);
    let (mut hits, mut rendered) = (0u32, 0u32);
    // Blocks while idle: no polling, no CPU.
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        batch.extend(rx.try_iter());
        for req in batch {
            let (res, from_cache) = produce(&req, &cache);
            if from_cache {
                hits += 1;
            } else if !res.missing {
                rendered += 1;
            }
            if let Ok(mut v) = out.lock() {
                v.push(res);
            }
        }
        log::info!("icons: {hits} from cache, {rendered} rendered so far");
        // SAFETY: posting to our own main window; a closed window just drops the message.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(main as *mut _)),
                WM_APP_ICONS_READY,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
    // SAFETY: matches CoInitializeEx above.
    unsafe { CoUninitialize() };
}

/// Missing: the path is gone, or it is a shortcut whose (file-system) target is gone.
/// Shortcuts with no file-system target (e.g. to a Control Panel item) are never "missing".
fn target_missing(
    t: &ItemTarget,
    exists: &dyn Fn(&str) -> bool,
    link_target: &dyn Fn(&str) -> Option<String>,
) -> bool {
    let ItemTarget::Path(p) = t else {
        return false;
    };
    if !exists(p) {
        return true;
    }
    let is_lnk = std::path::Path::new(p)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    is_lnk && link_target(p).is_some_and(|tg| !tg.is_empty() && !exists(&tg))
}

/// (mtime secs, size) for a path, or `None` if it is gone.
fn stat(t: &ItemTarget) -> Option<(u64, u64)> {
    match t {
        ItemTarget::Path(p) => {
            let m = std::fs::metadata(p).ok()?;
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            Some((mtime, m.len()))
        }
        ItemTarget::Shell(_) => Some((0, 0)),
    }
}

fn produce(req: &Request, cache: &std::path::Path) -> (IconResult, bool) {
    let px = req.px.clamp(16, MAX_ICON_PX);
    let mut res = IconResult {
        item_id: req.item_id,
        px: req.px,
        w: 0,
        h: 0,
        bgra: Vec::new(),
        missing: false,
        name: None,
        live: false,
    };
    let Some((mtime, size)) = stat(&req.target) else {
        res.missing = true;
        return (res, false);
    };
    // The shortcut file exists, but what it points at may not: still show its icon, dimmed.
    res.missing = target_missing(
        &req.target,
        &|p| std::path::Path::new(p).exists(),
        &crate::launch::link_target,
    );
    let item = shell_item(req.target.value());
    res.name = item.as_ref().and_then(display_name);
    res.live = has_live_icon(&req.target);
    let file = cache.join(format!(
        "{:016x}.ggi",
        cache_key(req.target.value(), mtime, size, px)
    ));
    let cached = (!res.live)
        .then(|| std::fs::read(&file).ok())
        .flatten()
        .as_deref()
        .and_then(decode);
    if let Some((w, h, bgra)) = cached {
        (res.w, res.h, res.bgra) = (w, h, bgra);
        return (res, true);
    }
    let Some(item) = item else {
        // A shell target that no longer resolves (uninstalled app) counts as missing.
        res.missing |= matches!(req.target, ItemTarget::Shell(_));
        return (res, false);
    };
    match render_icon(&item, px) {
        Some((w, h, bgra)) => {
            // Cache write failures only cost a re-render next time. Live icons are never cached.
            if !res.live {
                let _ = std::fs::write(&file, encode(w, h, &bgra));
            }
            (res.w, res.h, res.bgra) = (w, h, bgra);
        }
        None => log::warn!("no icon for item {}", req.item_id),
    }
    (res, false)
}

/// The item's icon changes on its own: a special shell folder, or a shortcut to one.
fn has_live_icon(t: &ItemTarget) -> bool {
    match t {
        ItemTarget::Shell(s) => gg_core::has_live_icon(s),
        ItemTarget::Path(p) if p.to_lowercase().ends_with(".lnk") => {
            crate::mover::link_info(std::path::Path::new(p))
                .and_then(|i| i.target)
                .is_some_and(|t| gg_core::has_live_icon(&t))
        }
        ItemTarget::Path(_) => false,
    }
}

/// Posted to the main window when the shell reports a change to the Recycle Bin (or an icon).
pub const WM_APP_SHELL_CHANGED: u32 = WM_APP + 8;
/// One-shot timer: a burst of shell notifications becomes one reload of the live icons.
pub const TIMER_LIVE_ICONS: usize = 5;
pub const LIVE_ICONS_DELAY_MS: u32 = 500;
const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

/// Ask the shell to tell `main` when the Recycle Bin's contents or any shell icon change.
pub fn watch_shell_changes(main: HWND) {
    use windows::Win32::UI::Shell::{
        SHCNRF_ShellLevel, SHChangeNotifyEntry, SHChangeNotifyRegister, SHCloneSpecialIDList,
        SHParseDisplayName, SHCNE_CREATE, SHCNE_DELETE, SHCNE_RENAMEITEM, SHCNE_UPDATEDIR,
        SHCNE_UPDATEIMAGE, SHCNE_UPDATEITEM,
    };
    let w: Vec<u16> = RECYCLE_BIN.encode_utf16().chain([0]).collect();
    let mut bin = std::ptr::null_mut();
    // SAFETY: NUL-terminated name. The PIDLs live for the whole process (the registrations
    // last as long), so they are deliberately never freed.
    let parsed = unsafe { SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut bin, 0, None) };
    // SAFETY: CSIDL_DESKTOP (0): the root of the shell namespace.
    let root = unsafe { SHCloneSpecialIDList(None, 0, false) };
    let register = |pidl, recursive: bool, events: i32| {
        let entry = SHChangeNotifyEntry {
            pidl,
            fRecursive: recursive.into(),
        };
        // SAFETY: one valid entry; the shell copies what it needs.
        unsafe {
            SHChangeNotifyRegister(
                main,
                SHCNRF_ShellLevel,
                events,
                WM_APP_SHELL_CHANGED,
                1,
                &entry,
            )
        }
    };
    let bin_events = SHCNE_UPDATEDIR.0
        | SHCNE_UPDATEITEM.0
        | SHCNE_CREATE.0
        | SHCNE_DELETE.0
        | SHCNE_RENAMEITEM.0;
    let a = if parsed.is_ok() {
        register(bin, false, bin_events as i32)
    } else {
        0
    };
    let b = if root.is_null() {
        0
    } else {
        register(root, true, SHCNE_UPDATEIMAGE.0 as i32)
    };
    if a == 0 || b == 0 {
        log::warn!("shell change notifications partly unavailable (bin={a}, icons={b})");
    }
}

fn shell_item(parsing_name: &str) -> Option<IShellItem> {
    let w: Vec<u16> = parsing_name.encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated string valid for the call.
    unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }.ok()
}

fn display_name(item: &IShellItem) -> Option<String> {
    // SAFETY: valid item; the string is CoTaskMem-owned and freed by take_pwstr.
    unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }
        .ok()
        .map(take_pwstr)
        .filter(|s| !s.is_empty())
}

fn render_icon(item: &IShellItem, px: u32) -> Option<(u32, u32, Vec<u8>)> {
    let factory: IShellItemImageFactory = windows::core::Interface::cast(item).ok()?;
    let size = SIZE {
        cx: px as i32,
        cy: px as i32,
    };
    // SAFETY: we own the returned HBITMAP and delete it after copying its bits.
    let hbm = unsafe { factory.GetImage(size, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK) }.ok()?;
    let bits = copy_bits(hbm);
    // SAFETY: the bitmap is ours and no longer selected anywhere.
    let _ = unsafe { DeleteObject(HGDIOBJ(hbm.0)) };
    bits
}

/// Copy an HBITMAP as 32-bit top-down BGRA, premultiplied (fully transparent → opaque).
fn copy_bits(hbm: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    // SAFETY: screen DC released below; GetDIBits writes into buffers we size first.
    unsafe {
        let dc = GetDC(None);
        let ok = GetDIBits(dc, hbm, 0, 0, None, &mut bmi, DIB_RGB_COLORS) != 0;
        let (w, h) = (bmi.bmiHeader.biWidth, bmi.bmiHeader.biHeight.abs());
        let valid =
            ok && (1..=MAX_ICON_PX as i32).contains(&w) && (1..=MAX_ICON_PX as i32).contains(&h);
        let mut px = vec![0u8; if valid { (w * h * 4) as usize } else { 0 }];
        let copied = valid && {
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB.0;
            bmi.bmiHeader.biHeight = -h; // top-down
            GetDIBits(
                dc,
                hbm,
                0,
                h as u32,
                Some(px.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            ) == h
        };
        ReleaseDC(None, dc);
        copied.then(|| {
            fix_alpha(&mut px);
            (w as u32, h as u32, px)
        })
    }
}

/// Bitmaps without an alpha channel arrive with alpha 0 everywhere: make them opaque.
/// Otherwise keep colour ≤ alpha so the data is valid premultiplied BGRA.
fn fix_alpha(px: &mut [u8]) {
    if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        px.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p[3] = 255);
        return;
    }
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3];
        p[..3].iter_mut().for_each(|c| *c = (*c).min(a));
    }
}

#[cfg(test)]
mod tests {
    use super::{fix_alpha, nearest_px, target_missing, IconResult, IconState};

    fn result(item_id: u64, px: u32, live: bool) -> IconResult {
        IconResult {
            item_id,
            px,
            w: 1,
            h: 1,
            bgra: vec![0; 4],
            missing: false,
            name: None,
            live,
        }
    }

    #[test]
    fn only_live_icons_are_asked_for_again() {
        let mut st = IconState::default();
        st.requested.extend([(1, 48), (2, 48), (1, 64)]);
        st.absorb(
            vec![result(1, 48, true), result(2, 48, false)],
            &mut Default::default(),
        );
        let mut again = st.live_requests();
        again.sort();
        assert_eq!(again, vec![(1, 48), (1, 64)]);
        // A shortcut that stops being live (retargeted) is dropped.
        st.absorb(vec![result(1, 48, false)], &mut Default::default());
        assert!(st.live_requests().is_empty());
    }

    #[test]
    fn nearest_px_picks_closest() {
        assert_eq!(nearest_px(&[35, 60], 45), Some(35));
    }
    #[test]
    fn nearest_px_tie_prefers_larger() {
        assert_eq!(nearest_px(&[40, 50], 45), Some(50));
    }
    #[test]
    fn nearest_px_none_when_empty() {
        assert_eq!(nearest_px(&[], 45), None);
    }
    use gg_core::ItemTarget;

    fn path(p: &str) -> ItemTarget {
        ItemTarget::Path(p.into())
    }

    #[test]
    fn missing_file_and_dead_shortcut_targets_are_missing() {
        let exists = |p: &str| {
            matches!(
                p,
                r"C:\d\app.lnk" | r"C:\d\ok.lnk" | r"C:\d\cp.lnk" | r"C:\bin\ok.exe"
            )
        };
        let link = |p: &str| match p {
            r"C:\d\app.lnk" => Some(r"C:\gone\app.exe".to_string()),
            r"C:\d\ok.lnk" => Some(r"C:\bin\ok.exe".to_string()),
            r"C:\d\cp.lnk" => Some(String::new()), // no file-system target
            _ => None,
        };
        assert!(target_missing(&path(r"C:\d\deleted.txt"), &exists, &link));
        assert!(target_missing(&path(r"C:\d\app.lnk"), &exists, &link));
        assert!(!target_missing(&path(r"C:\d\ok.lnk"), &exists, &link));
        assert!(!target_missing(&path(r"C:\d\cp.lnk"), &exists, &link));
        assert!(!target_missing(
            &ItemTarget::Shell("shell:AppsFolder\\X!App".into()),
            &exists,
            &link
        ));
    }

    #[test]
    fn opaque_when_no_alpha_and_clamped_otherwise() {
        let mut none = vec![10, 20, 30, 0, 40, 50, 60, 0];
        fix_alpha(&mut none);
        assert_eq!(none, vec![10, 20, 30, 255, 40, 50, 60, 255]);
        let mut some = vec![200, 20, 30, 100, 0, 0, 0, 0];
        fix_alpha(&mut some);
        assert_eq!(some, vec![100, 20, 30, 100, 0, 0, 0, 0]);
    }
}

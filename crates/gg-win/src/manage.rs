//! Container lifecycle (new, rename, delete) and debounced saving of the layout.
//!
//! Rule for this module: never hold a borrow of `App.config` or `App.containers` while calling a
//! Win32 function that can send messages back to our windows (create/destroy/move/show, dialogs).
use gg_core::{ContainerCfg, Rect, ThemeId};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, KillTimer, MessageBoxW, SetTimer, IDYES, MB_ICONWARNING, MB_SETFOREGROUND,
    MB_TOPMOST, MB_YESNO,
};

use crate::app::App;
use crate::container::{self, ContainerSpec};
use crate::store::{self, Persist};
use crate::{dialog, util};

pub const TIMER_SAVE: usize = 3;
const SAVE_DELAY_MS: u32 = 500;
const CASCADE_DIP: i32 = 32;
const NEW_COLS: u32 = 8;
const MAX_TITLE: u32 = 64;

impl App {
    /// Schedule a save (coalesces bursts of changes into one write).
    pub fn mark_dirty(&self) {
        if self.persist != Persist::Normal {
            return;
        }
        self.dirty.set(true);
        // SAFETY: one-shot timer on our own window; re-arming replaces it.
        unsafe { SetTimer(Some(self.main.get()), TIMER_SAVE, SAVE_DELAY_MS, None) };
    }

    /// Write the layout now if it changed.
    pub fn save_now(&self) {
        // SAFETY: our own timer; harmless if it isn't set.
        let _ = unsafe { KillTimer(Some(self.main.get()), TIMER_SAVE) };
        if self.persist != Persist::Normal || !self.dirty.replace(false) {
            return;
        }
        let snapshot = self.config.borrow().clone();
        match store::save(&self.paths, &snapshot) {
            Ok(()) => log::info!("layout saved ({} containers)", snapshot.containers.len()),
            Err(e) => {
                self.dirty.set(true);
                log::error!(
                    "saving layout to {} failed: {e}",
                    self.paths.config.display()
                );
            }
        }
    }

    /// Add an empty container (4×2 cells), cascaded from the primary work area's top-left.
    pub fn new_container(&self) -> u64 {
        let rect = self.next_container_rect();
        let id = {
            let mut c = self.config.borrow_mut();
            let id = c.alloc_id();
            c.containers.push(ContainerCfg {
                id,
                title: "New container".into(),
                rect,
                items: Vec::new(),
                theme: Default::default(),
                kind: Default::default(),
                folder: None,
                icon_dip: None,
            });
            id
        };
        self.containers.borrow_mut().push(ContainerSpec::new(id));
        container::recreate_lost(self);
        self.mark_dirty();
        log::info!("container {id} created at {rect:?}");
        id
    }

    fn next_container_rect(&self) -> Rect {
        let wa = util::work_areas()
            .first()
            .copied()
            .unwrap_or(Rect::new(0, 0, 1920, 1040));
        let dpi = util::system_dpi();
        let (w, h) = container::size_for_cells(dpi, NEW_COLS);
        let step = CASCADE_DIP * dpi as i32 / 96;
        let n = self.config.borrow().containers.len() as i32;
        let span_x = (wa.w - w).max(step);
        let span_y = (wa.h - h).max(step);
        Rect::new(
            wa.x + step + (n * step) % span_x,
            wa.y + step + (n * step) % span_y,
            w,
            h,
        )
    }

    pub fn rename_container(&self, id: u64) {
        let Some(current) = self.config.borrow().container(id).map(|c| c.title.clone()) else {
            return;
        };
        let answer =
            dialog::prompt_text("Rename container", "Container name:", &current, MAX_TITLE);
        let title = match answer {
            Ok(Some(t)) if !t.trim().is_empty() => t.trim().to_string(),
            Ok(_) => return,
            Err(e) => {
                log::error!("rename dialog failed: {e}");
                return;
            }
        };
        if let Some(c) = self.config.borrow_mut().container_mut(id) {
            c.title = title.clone();
        }
        if let Some(h) = container::find_hwnd(self, id) {
            container::set_title(h, &title);
        }
        self.mark_dirty();
    }

    /// Save `theme` for one box and redraw it.
    pub fn set_theme(&self, id: u64, theme: ThemeId) {
        let changed = match self.config.borrow_mut().container_mut(id) {
            Some(c) if c.theme != theme => {
                c.theme = theme;
                true
            }
            _ => false,
        };
        if changed {
            if let Some(h) = container::find_hwnd(self, id) {
                container::render_now(h);
            }
            self.mark_dirty();
        }
    }

    /// Give every box the theme of box `id` (its saved theme).
    pub fn apply_theme_to_all(&self, id: u64) {
        let Some(theme) = self.config.borrow().container(id).map(|c| c.theme) else {
            return;
        };
        let ids: Vec<u64> = self
            .config
            .borrow()
            .containers
            .iter()
            .map(|c| c.id)
            .collect();
        for other in ids {
            self.set_theme(other, theme);
        }
    }

    /// Remove a container. Its items are references, so nothing on disk changes; still confirmed.
    pub fn delete_container(&self, id: u64) {
        let Some((title, n)) = self
            .config
            .borrow()
            .container(id)
            .map(|c| (c.title.clone(), c.items.len()))
        else {
            return;
        };
        if n > 0 && !confirm_delete(&title, n) {
            return;
        }
        self.config.borrow_mut().containers.retain(|c| c.id != id);
        let hwnd = container::find_hwnd(self, id);
        if let Some(h) = hwnd {
            // SAFETY: our own window; no app borrows are held here.
            let _ = unsafe { DestroyWindow(h) };
        }
        self.containers.borrow_mut().retain(|c| c.id != id);
        self.mark_dirty();
        log::info!("container {id} deleted ({n} item references removed; no files touched)");
    }
}

fn confirm_delete(title: &str, n: usize) -> bool {
    let noun = if n == 1 { "item" } else { "items" };
    let text: Vec<u16> = format!(
        "Delete the container \"{title}\"?\n\nThe {n} {noun} in it stay where they are on your PC; only the container is removed."
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: strings are NUL-terminated and outlive the call.
    let r = unsafe {
        MessageBoxW(
            None::<HWND>,
            PCWSTR(text.as_ptr()),
            windows::core::w!("GlassGrid"),
            MB_YESNO | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
    r == IDYES
}

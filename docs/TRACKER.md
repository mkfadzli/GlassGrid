# GlassGrid — Implementation Tracker

Last updated: 2026-12-26 · Branch: `phase1-poc` (Phase 2 work continues on the same branch)

## Phase status

| Phase | Status |
|---|---|
| 1 — Technical proof of concept | **Done** — all checks and targets met; see `docs/benchmarks.md` |
| 2 — Core functionality (multiple containers model, grid engine, drag-and-drop, launching, icons, persistence) | **Done** (pending final review) — see `docs/benchmarks.md` § Phase 2 |
| 3 — Visual design (themes, customization panel, presets, animations) | **In progress**: icon-only containers with size set by box height, name tooltips; 9 preset themes per box from the right-click menu with live preview; the Apps box (done). Custom themes, customization panel, save/export/import, animations pending |
| 4 — Advanced desktop integration (multi-monitor, DPI, layouts, context menus, full tray, snapping, hotkeys) | Pending |
| 5 — Reliability and optimization (crash recovery, backup, safety, accessibility, tests) | Pending |
| 6 — Production release (installer, upgrade/uninstall tests, docs, artifacts) | Pending |

## Completed (Phase 3 — Apps box)
- Folder boxes: a box that shows a real folder (`%OneDrive%\Apps Shortcuts`), 42 px icons with two-line names, free resize; synced on every change (watcher, 250 ms coalescing), order kept.
- Mover: app shortcuts on the user desktop are moved in once settled (2 s), Public Desktop ones copied; same-target clash replaces (old to the Recycle Bin), different target becomes "Name (2)"; cloud placeholders and locked files retried; every action in `moves.csv`; tray toggle and "Put back" undo.
- One-time migration of the old `%APPDATA%\GlassGrid\Shortcuts` into the Apps folder, group links repointed in the same step.
- Desktop-style interaction in the Apps box: selection (click, Ctrl, Shift, rectangle), keyboard, Windows' own context menu, clipboard, rename, Recycle-Bin delete, drag out (shell drag loop), Explorer drop rules, reorder.
- Group links into the Apps folder follow renames made in GlassGrid and dim live when a file goes.
- Tests: `cargo test --workspace`: 126 passed (gg-core 108, gg-win 18).

## Completed (Phase 2)
- Saved layout: versioned `config.json` (lenient load, atomic save, debounced 500 ms), backups (10 newest + 1/day for 7 days), damaged-file recovery, newer-version files left untouched (read-only run). Portable mode via `portable.flag`.
- Containers: create (tray or menu), rename, delete (confirmation when not empty; files never touched), positions restored.
- Drag-and-drop from Explorer and other apps: references only (Link, else Copy, never Move), deduplicated, insert marker.
- Items: shell icons on a background thread with a disk cache, two-line labels, dimmed when the target is missing.
- Double-click opens (the launched app comes to the front); item menu: Open, Run as administrator, Open file location, Properties, Remove from container.
- Drag items to reorder, or to another container (move; Ctrl = copy); wheel scrolling.
- Tests: `cargo test --workspace`: 72 passed (gg-core 67, gg-win 5).

## Deferred from Phase 2 (planned for later phases)
- Undo; managed storage; dragging items out of a group box to Explorer; the native shell menu and keyboard navigation in group boxes (both done for the Apps box); per-item custom icons and labels in the UI; multi-monitor/DPI re-layout.

## Completed (Phase 1)
- Cargo workspace: `gg-core` (geometry, grid snap, work-area clamp, wallpaper fit math, blur-source choice; 14 unit tests) and `gg-win`.
- Single-instance process with an embedded manifest (Per-Monitor-V2 DPI, asInvoker), file log in `%LOCALAPPDATA%\GlassGrid\logs`.
- Tray icon: "Start with Windows" toggle (HKCU Run key) and Exit; re-added on `TaskbarCreated`.
- Glass containers: Direct2D → composition swap chain → DirectComposition; rounded, tinted, bordered, shadowed; title + live grid size.
- Move by title, resize from edges with grid snap (Shift = freeform), minimum size, kept on-screen after move.
- Wallpaper blur per monitor (all Windows fit modes, ¼-resolution cache, rebuilt on wallpaper/display change).
- Standard host (documented APIs) with Win+D support; experimental attached host with automatic fallback.
- Acrylic probe, benchmark script, measurements.

## Pending in Phase 1
- None. Explorer restart verified in both host modes.

## Known issues
- Apps box: rename is a small dialog (not in-place editing as on the desktop). Opening the shell menu loads the user's shell extensions into GlassGrid (private memory ≈ 35 MB afterwards).
- Working set with 200 icons is 57–64 MB (shared shell DLL pages); private memory 24–27 MB, within the 50 MB target.
- No visible scroll indicator in long containers (wheel only). Wheel scrolling needs Windows' default "Scroll inactive windows when I hover over them" setting (GlassGrid never takes focus).
- A layout rect written with fractional numbers (e.g. `380.0`) is treated as invalid and the container is dropped (a backup is kept).
- With `--renderer=gpu`, private memory is ≈ 62 MB (GPU driver baseline). Default software renderer: 11.8 MB.
- Win+D in standard mode: containers reappear ≈ 95 ms after the keypress (brief flicker).
- Attached mode: no drop shadow (child windows can't be alpha-composited over the desktop; clipped to the rounded shape).
- Attached mode startup is slower (≈ 0.7 s) due to cross-process work with Explorer's desktop window.
- Containers spanning two monitors take their blur from the monitor containing their centre.
- Tray icon uses the stock application icon (GlassGrid icon comes with Phase 3).

## Test results
- `cargo test --workspace`: 126 passed (Apps box). Phase 3 slice 2: 94. Slice 1: 84. Phase 2: 72. Phase 1: 14.
- `cargo clippy --workspace --release -- -D warnings`: clean.
- Behaviour checks: see `docs/benchmarks.md` § Phase 1 behaviour checks.

## Outstanding technical risks
| Risk | Status |
|---|---|
| Attached host relies on the undocumented desktop window hierarchy | Mitigated: off by default, detection + fallback; verified on build 26300 |
| Cross-process parent/child (attached) joins input queues with Explorer, so a hung Explorer can stall GlassGrid input | Open; standard host avoids it |
| Memory target | Met with the default software renderer (11.8 MB) |
| Accessibility of custom-drawn UI (AccessKit) | Phase 5 |

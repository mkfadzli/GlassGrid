# GlassGrid — Implementation Tracker

Last updated: 2026-12-26 · Branch: `phase1-poc`

## Phase status

| Phase | Status |
|---|---|
| 1 — Technical proof of concept | **Done except Explorer-restart check**: see `docs/benchmarks.md` |
| 2 — Core functionality (multiple containers model, grid engine, drag-and-drop, launching, icons, persistence) | Pending (plan to be written after Phase 1 sign-off) |
| 3 — Visual design (themes, customization panel, presets, animations) | Pending |
| 4 — Advanced desktop integration (multi-monitor, DPI, layouts, context menus, full tray, snapping, hotkeys) | Pending |
| 5 — Reliability and optimization (crash recovery, backup, safety, accessibility, tests) | Pending |
| 6 — Production release (installer, upgrade/uninstall tests, docs, artifacts) | Pending |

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
- [ ] Explorer restart test in both host modes (needs the user's OK: it closes open File Explorer windows).

## Known issues
- Private memory ≈ 62 MB with the hardware GPU device (target < 50 MB). Software rendering (WARP) measures 12.5 MB. Decision pending.
- Win+D in standard mode: containers reappear ≈ 95 ms after the keypress (brief flicker).
- Attached mode: no drop shadow (child windows can't be alpha-composited over the desktop; clipped to the rounded shape).
- Attached mode startup is slower (≈ 0.7 s) due to cross-process work with Explorer's desktop window.
- Containers spanning two monitors take their blur from the monitor containing their centre.
- Tray icon uses the stock application icon (GlassGrid icon comes with Phase 3).

## Test results
- `cargo test -p gg-core`: 14 passed.
- `cargo clippy --workspace --release -- -D warnings`: clean.
- Behaviour checks: see `docs/benchmarks.md` § Phase 1 behaviour checks.

## Outstanding technical risks
| Risk | Status |
|---|---|
| Attached host relies on the undocumented desktop window hierarchy | Mitigated: off by default, detection + fallback; verified on build 26300 |
| Cross-process parent/child (attached) joins input queues with Explorer, so a hung Explorer can stall GlassGrid input | Open; standard host avoids it |
| Memory target on GPU path | Open (see Known issues) |
| Accessibility of custom-drawn UI (AccessKit) | Phase 5 |

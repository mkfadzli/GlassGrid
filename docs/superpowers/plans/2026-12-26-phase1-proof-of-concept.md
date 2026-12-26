# GlassGrid Phase 1 — Proof of Concept Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A tray-resident GlassGrid process that shows movable/resizable glass containers on the desktop, in both hosting modes, and records the Phase 1 go/no-go measurements.

**Architecture:** Cargo workspace: `gg-core` (pure Rust geometry, unit-tested on any OS) and `gg-win` (Windows binary). One UI thread runs a Win32 message loop; each container is a `WS_POPUP` tool window rendered by Direct2D into a DXGI composition swap chain bound with DirectComposition. Hosting is a `DesktopHost` trait with a bottom-most default and an experimental WorkerW-attached mode.

**Tech Stack:** Rust 1.99 stable (x86_64-pc-windows-msvc), `windows` 0.101, `serde`/`serde_json` (later phases), PowerShell for benchmark scripts.

**Spec:** `docs/superpowers/specs/2026-12-26-glassgrid-design.md` (+ master prompt). Phase 1 gate = design §6.

## Global Constraints

- No web runtime; dependencies limited to `windows`, `windows-core`, `log` in Phase 1.
- Runs unelevated; no network calls anywhere.
- Container windows: `WS_POPUP` + `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP`; never activate (`WM_MOUSEACTIVATE` → `MA_NOACTIVATE`).
- Per-Monitor-V2 DPI awareness via embedded manifest; all geometry in `gg-core` is in physical pixels with an explicit `scale: f32`.
- Idle = zero timers; redraw only on invalidation.
- Undocumented technique (WorkerW) only in `AttachedHost`, selected by `--host=attached`; failure → automatic fallback to `BottomMostHost` with a log line.
- Blur labels are honest: `wallpaper` (default), `acrylic` (probe only in Phase 1), `none`.
- Startup toggle writes only `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\GlassGrid`.

## Review Focus

1. Container dragged/resized partly off-screen or onto a monitor that is then unplugged → must stay reachable (title area on a work area). Test: `clamp_to_work_areas_*` in Task 1.
2. Resize below a usable size → clamped to a minimum (one cell + padding), never zero/negative. Test: `snap_size_never_below_min` in Task 1.
3. Wallpaper missing / unreadable / solid-color desktop → falls back to tint, never crashes. Test: `blur_source_falls_back_when_no_wallpaper` (manual check in Task 4, logic in `choose_blur_source` unit test).
4. Explorer killed and restarted → tray icon returns, containers re-hosted. Manual check in Task 5.
5. Second launch while running → no duplicate windows; first instance stays. Manual check in Task 2.

---

### Task 1: Workspace + gg-core geometry

**Files:**
- Create: `Cargo.toml` (workspace), `crates/gg-core/Cargo.toml`, `crates/gg-core/src/lib.rs`, `crates/gg-core/src/geom.rs`, `crates/gg-core/src/fit.rs`, `.gitignore`
- Test: unit tests inside `geom.rs`, `fit.rs`

**Interfaces — Produces:**
- `pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }` (+ `right()`, `bottom()`, `intersect(&Rect) -> Option<Rect>`)
- `pub struct GridSpec { pub cell_w: i32, pub cell_h: i32, pub padding: i32, pub title_h: i32 }` with `fn min_size(&self) -> (i32, i32)`
- `pub fn snap_size(w: i32, h: i32, spec: &GridSpec, snap: bool) -> (i32, i32)` — snap rounds the content area to whole cells (nearest), always ≥ `min_size`
- `pub fn grid_dims(w: i32, h: i32, spec: &GridSpec) -> (u32, u32)` — (cols, rows) fitting the content area, ≥ 1
- `pub fn clamp_to_work_areas(r: Rect, areas: &[Rect], grab_h: i32) -> Rect` — if the top `grab_h` strip doesn't intersect any area by ≥ `grab_h` px in width, move it fully into the nearest area
- `pub enum WallpaperFit { Fill, Fit, Stretch, Tile, Center, Span }`, `pub fn wallpaper_dest(img_w: u32, img_h: u32, mon: Rect, fit: WallpaperFit) -> Rect` (dest rect in monitor coords; Tile/Center/Span: Tile → origin-sized rect at mon origin, Center → centered native size, Span treated as Fill against `mon` which callers pass as the virtual screen)

- [ ] Step 1: `git init`, workspace files, write tests: `snap_size_rounds_to_cells` (spec cell 80×90, padding 8, title 28: `snap_size(250, 300, s, true) == (16+80*3, 28+16+90*3)`), `snap_size_never_below_min` (`snap_size(1,1,s,true) == s.min_size()` and same with `snap=false`), `freeform_keeps_size` (`snap_size(333,444,s,false)==(333,444)`), `grid_dims_basic` (`grid_dims(16+80*4+10, 28+16+90*2, s) == (4,2)`), `clamp_to_work_areas_offscreen_moves_back` (rect at x=5000 with one area 0,0,1920,1040 → result inside area), `clamp_to_work_areas_visible_untouched`, `fill_covers_monitor` (1000×500 image into 1920×1080 → dest h=1080, w=2160, x=-120), `fit_letterboxes` (→ w=1920, h=960, y=60), `center_native` (→ 1000×500 at 460,290).
- [ ] Step 2: `cargo test -p gg-core` → FAIL (unresolved items).
- [ ] Step 3: Implement.
- [ ] Step 4: `cargo test -p gg-core` → all pass.
- [ ] Step 5: Commit `feat(core): geometry, grid snap, work-area clamp, wallpaper fit`.

### Task 2: gg-win app shell — single instance, manifest, message loop, tray, startup toggle

**Files:**
- Create: `crates/gg-win/Cargo.toml`, `crates/gg-win/build.rs` (embed manifest via `/MANIFEST:EMBED` + `/MANIFESTINPUT` link args), `crates/gg-win/glassgrid.manifest`, `src/main.rs`, `src/app.rs`, `src/tray.rs`, `src/startup.rs`, `src/log.rs`

**Interfaces — Produces:**
- `app::App` (owns containers, host, renderer), `app::run(opts: Options) -> windows::core::Result<()>`
- `struct Options { host: HostKind, blur: BlurKind, containers: u32, probe_acrylic: bool }` parsed from `--host=bottom|attached`, `--blur=wallpaper|none|acrylic`, `--containers=N` (default 3), `--probe-acrylic`
- `const WM_APP_TRAY: u32 = WM_APP + 1;` tray callback; message-only hidden window `GlassGridMain` owns tray + hooks
- `startup::is_enabled() -> bool`, `startup::set_enabled(bool) -> Result<()>` (HKCU Run value = quoted exe path)
- `log::init()` → `%LOCALAPPDATA%\GlassGrid\logs\glassgrid.log`; `log::info!`-style via `log` crate
- Startup timestamp: log line `startup_ms=<n>` when the first container frame is presented

- [ ] Step 1: Named mutex `Local\GlassGrid.SingleInstance`; if exists → `FindWindowW("GlassGridMain")` + post `WM_APP+2` and exit 0.
- [ ] Step 2: Tray icon (`Shell_NotifyIconW`, tooltip "GlassGrid"); right-click menu: "Start with Windows" (checked state from `is_enabled`), "Exit". Re-add on registered `TaskbarCreated`.
- [ ] Step 3: `cargo build -p gg-win` → builds; run → tray icon appears; second launch exits immediately; toggle writes/removes Run value (`reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v GlassGrid`).
- [ ] Step 4: Commit `feat(win): app shell, single instance, tray, startup toggle`.

### Task 3: Renderer + glass container window (move/resize, no activation)

**Files:**
- Create: `src/render/mod.rs` (`Gpu`: D3D11 BGRA device, D2D factory/device, DXGI factory, DComp device), `src/render/target.rs` (`WindowTarget`: composition swap chain + D2D bitmap target + DComp target/visual; `resize(w,h)`, `begin()->&ID2D1DeviceContext`, `present()`), `src/render/glass.rs` (`draw_glass(dc, size, style, blur_slice: Option<&ID2D1Bitmap1>, title)`), `src/container.rs`

**Interfaces:**
- Consumes: `gg_core::{Rect, GridSpec, snap_size, clamp_to_work_areas}`
- Produces: `container::Container::create(app: &AppRef, id: u32, rect: Rect) -> Result<Container>`, `Container::hwnd()`, `Container::invalidate()`; `GlassStyle { tint: [f32;4], border: [f32;4], radius: f32, shadow: f32 }` with `GlassStyle::frosted_dark()`
- Window behavior: `WM_NCHITTEST` → `HTCAPTION` on title strip, `HTLEFT/HTRIGHT/...` on 6-px (DPI-scaled) edges, `HTCLIENT` inside; `WM_SIZING` applies `snap_size(…, snap = !shift_held)`; `WM_EXITSIZEMOVE` applies `clamp_to_work_areas`; `WM_MOUSEACTIVATE` → `MA_NOACTIVATE`; `WM_PAINT` validates and renders; `WM_DPICHANGED` uses suggested rect.
- Glass drawing: rounded rect (radius 12 DIP) filled with blur slice (if any) then tint (default rgba 0.10,0.10,0.12,0.45), 1-px border rgba(1,1,1,0.18), 1-px inner top highlight, title text (Segoe UI Variable 12pt, 0.92 white), soft shadow drawn in a 12-DIP transparent margin.

- [ ] Step 1: Implement Gpu + WindowTarget; container with `--blur=none`.
- [ ] Step 2: Run `gg-win --containers=3 --blur=none` → 3 rounded translucent containers; drag title moves, edges resize with grid snap (Shift = free); clicking does not take focus from the current app (verify typing in Notepad continues); no taskbar/Alt+Tab entry.
- [ ] Step 3: Commit `feat(win): D2D/DComp glass container with move/resize`.

### Task 4: Wallpaper blur

**Files:**
- Create: `src/wallpaper.rs`
- Modify: `src/render/glass.rs` (sample slice), `src/app.rs` (handle `WM_SETTINGCHANGE` with `SPI_SETDESKWALLPAPER`, `WM_DISPLAYCHANGE`)

**Interfaces:**
- Produces: `wallpaper::BlurCache::rebuild(gpu: &Gpu, radius_dip: f32) -> Result<()>` — per monitor: `IDesktopWallpaper::GetMonitorDevicePathAt/GetWallpaper/GetPosition/GetBackgroundColor`; WIC decode; draw into a monitor-sized D2D bitmap using `wallpaper_dest`; apply `CLSID_D2D1GaussianBlur` (std-dev 30 DIP, `D2D1_BORDER_MODE_HARD`); store `ID2D1Bitmap1` + monitor rect. `BlurCache::slice_for(screen_rect: Rect) -> Option<(&ID2D1Bitmap1, D2D_RECT_F)>`.
- `fn choose_blur_source(requested: BlurKind, wallpaper_available: bool) -> BlurKind` in `gg-core` (`Wallpaper` + unavailable → `None`); unit tests `blur_source_falls_back_when_no_wallpaper`, `blur_source_keeps_wallpaper`.
- Containers redraw on move (slice changes) — redraw only on `WM_WINDOWPOSCHANGED` with a position change.

- [ ] Step 1: Add `choose_blur_source` + tests in gg-core; `cargo test -p gg-core` pass.
- [ ] Step 2: Implement BlurCache; run default → glass shows blurred wallpaper aligned under each container; change wallpaper in Settings → containers update; solid-color background → tinted, no crash.
- [ ] Step 3: Commit `feat(win): per-monitor wallpaper blur cache`.

### Task 5: Desktop hosting (bottom-most + Show-Desktop resurface, attached experimental, Explorer restart)

**Files:**
- Create: `src/desktop/mod.rs` (`trait DesktopHost { fn attach(&mut self, hwnd: HWND); fn on_foreground(&mut self, fg: HWND); fn on_explorer_restart(&mut self, all: &[HWND]); fn name(&self) -> &'static str; }`), `src/desktop/bottom.rs`, `src/desktop/attached.rs`
- Modify: `src/app.rs`

**Interfaces:**
- `BottomMostHost`: `attach` → `SetWindowPos(HWND_BOTTOM, NOACTIVATE|NOMOVE|NOSIZE)`; container handles `WM_WINDOWPOSCHANGING` → force `hwndInsertAfter = HWND_BOTTOM` unless `host.raised`. `SetWinEventHook(EVENT_SYSTEM_FOREGROUND, …, WINEVENT_OUTOFCONTEXT)`; if fg class is `Progman` or `WorkerW` → `raised = true`, `SetWindowPos(HWND_TOP, NOACTIVATE)` each container; next non-desktop, non-own fg → `raised = false`, back to bottom. Log `resurface` with timing.
- `AttachedHost::new() -> Option<Self>`: `FindWindowW("Progman")`, `SendMessageTimeoutW(progman, 0x052C, 0xD, 0x1, SMTO_NORMAL, 1000)`; locate host: (24H2+) `WorkerW` child of Progman → parent = Progman, insert containers above `SHELLDLL_DefView`'s z-order sibling below; (legacy) top-level `WorkerW` following the one that contains `SHELLDLL_DefView` → parent = that WorkerW. `None` if neither found → app logs `attached host unavailable, falling back` and uses BottomMostHost. Attached containers: `SetParent`, style `WS_CHILD` swap, coordinates converted with `MapWindowPoints`.
- Explorer restart: `TaskbarCreated` → re-add tray, `host.on_explorer_restart(all)` (attached: rediscover and re-parent; if containers were destroyed with the old parent, recreate them from app state).

- [ ] Step 1: Implement BottomMostHost; verify: open apps cover containers; Win+D → containers visible; click an app → containers go under it.
- [ ] Step 2: Implement AttachedHost; run `--host=attached`; verify same + record behavior on build 26300; force failure (env `GG_FORCE_ATTACH_FAIL=1`) → log shows fallback, bottom mode works.
- [ ] Step 3: `taskkill /f /im explorer.exe; start explorer` in both modes → tray returns, containers visible.
- [ ] Step 4: Commit `feat(win): desktop hosting modes with fallback and explorer restart`.

### Task 6: Acrylic probe + benchmarks + tracker

**Files:**
- Create: `src/probe.rs` (`--probe-acrylic`: a normal top-level window with `DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW)`, `DWMWA_USE_IMMERSIVE_DARK_MODE`, extended frame into client; logs instructions), `benchmarks/measure.ps1`, `docs/benchmarks.md`, `docs/TRACKER.md`, `README.md`

**Interfaces:**
- `measure.ps1 -Exe <path> [-Seconds 60] [-HostMode bottom|attached]`: kills existing instance, starts exe, waits for `startup_ms=` in log (reports it), samples `Get-Process` CPU time delta over N seconds → idle CPU % normalized by logical cores, reports WorkingSet64 and PrivateMemorySize64, and confirms zero TCP/UDP endpoints owned by the PID (`Get-NetTCPConnection/Get-NetUDPEndpoint -OwningProcess`).

- [ ] Step 1: Implement probe; run, click another window, observe whether acrylic persists while inactive; record result in `docs/benchmarks.md` (decides design §5.5 option 1).
- [ ] Step 2: `cargo build --release`; run `measure.ps1` for both hosts with `--containers=8`; record actual numbers + machine info in `docs/benchmarks.md`.
- [ ] Step 3: Write TRACKER.md (Phase 1 gate checklist with results, pending phases, known issues, risks) and README (build/run).
- [ ] Step 4: Commit `docs: phase 1 measurements, tracker, readme`.

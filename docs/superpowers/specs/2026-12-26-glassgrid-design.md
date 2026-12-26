# GlassGrid — Design Document

Date: 2026-12-26
Source requirements: `MASTER DEVELOPMENT PROMPT - GlassGrid for Windows 11.txt` (the "spec"). This document does not repeat every
feature listed there; it records the decisions that shape *how* GlassGrid is built, and refers to spec sections by number.

Marked **[call]** = a decision made by the designer (not the user) that the user may override.

---

## 1. Intent and why

A daily-driver desktop organizer for Windows 11: translucent glass containers that live on the desktop and hold shortcuts,
files and folders. The user wants something they will run every day from startup, so it must feel like *part of the desktop*,
look premium (macOS-glass inspired, original design), and be nearly invisible in resource usage.

Decided by the user:
- Containers are desktop-integrated "widgets" in the Fences sense — **not** Windows 11 Widgets-board cards.
- **On Win+D (Show Desktop), containers must stay visible, like part of the desktop.**
- Desktop hosting uses the **hybrid approach**: a documented-API default mode plus an experimental desktop-attached mode behind a setting.

## 2. Goals, non-goals, anti-goals

**Goals:** everything in spec §4–§13 and §16–§19, delivered in the phase order of spec §20, meeting the performance targets of
spec §15 (idle CPU < 0.5 %, idle RAM < 50 MB, startup < 1 s, 60 FPS drag/resize), measured — never assumed.

**Non-goals:**
- Windows 10 support (Win11 x64 is the target; ARM64 only if it builds without extra work).
- Windows Widgets board integration (Win+W) — it cannot host icons or drag-and-drop.
- Cloud sync, accounts, online themes, auto-update over the network.
- Replacing Explorer's own desktop icon rendering.

**Anti-goals (a failure even if it "works"):**
- Any user file deleted, overwritten or relocated without an explicit user action.
- Noticeable idle resource usage, background polling timers, or any network traffic.
- Claiming blur that isn't real (a tint presented as "blur").
- A Windows update breaking the app with no automatic fallback.
- Injecting into or patching Explorer.

## 3. Constraints

- Rust only; no Electron/Chromium/web runtime (spec §2).
- Runs as standard user; elevation only on explicit "Run as administrator" (spec §17).
- Fully offline; no telemetry.
- Undocumented shell techniques only behind a feature flag with a documented-API fallback (spec §10).
- Build environment verified: Rust 1.99 stable (x86_64-pc-windows-msvc), VS 2022 C++ build tools. No installer toolchain yet.

## 4. Approaches considered (desktop hosting)

| | A. Bottom-most top-level windows + Show-Desktop re-surface | B. Attach to desktop (Progman/WorkerW parenting) | **C. Hybrid (chosen)** |
|---|---|---|---|
| APIs | Documented only | Undocumented window hierarchy | A default, B opt-in |
| Win+D | Re-surfaced via foreground event; possible brief flicker | Naturally stays | Both |
| DWM acrylic | Available (if it stays on while inactive) | Not available to child windows | Wallpaper blur covers both |
| Fragility | Low | High (24H2 already changed the hierarchy) | Low by default |

**Chosen: C**, picked by the user. B alone is too fragile across Windows updates; A alone may flicker on Win+D. C keeps a stable
default and gives the "truly part of the desktop" mode to users whose systems support it, with automatic fallback to A.

## 5. Architecture

### 5.1 Process and threading
- **One process**, single-instance (named mutex; a second launch signals the first to show Settings).
- **UI thread**: one Win32 message loop owning every window (containers, settings, tray, popups). Fully event-driven —
  `GetMessageW`, no timers while idle. Animations use a timer only while an animation is running.
- **Worker pool**: 2 threads (icon extraction, file metadata, journal I/O). Results posted back to UI thread via a custom
  window message. COM initialized STA on UI thread, MTA on workers.
- **Persistence writer**: debounced (500 ms) on a worker; UI thread never blocks on disk.

### 5.2 Crates **[call]**
- `windows` (windows-rs) — Win32, Shell, COM, DWM, Direct2D, DirectWrite, DirectComposition, WIC, OLE drag-and-drop.
- `serde` + `serde_json` — config format.
- `accesskit` + `accesskit_windows` — UI Automation for custom-drawn UI (accessibility, spec §18).
- `log` + a small file logger — local rotating logs for Diagnostics.
- Nothing else without justification; each dependency is checked for binary size and idle cost.

### 5.3 Module layout (adapts spec §14)
```
glassgrid/
  Cargo.toml                 (workspace)
  crates/
    gg-core/                 platform-independent, fully unit-tested
      grid/                  layout engine, snapping, reflow
      model/                 Container, Item, Theme, Layout, Settings types
      persistence/           schema, versions, migrations, validation
      search/                in-memory index
      organize/              sort/group/duplicate/broken detection logic
    gg-win/                  Windows-only binary
      app/                   startup, single instance, message loop, command dispatch
      desktop/               DesktopHost trait + BottomMostHost (A) + AttachedHost (B)
      containers/            container window, hit-testing, move/resize, collapse
      rendering/             D2D/DComp device, glass renderer, text, wallpaper blur
      ui/                    small custom widget toolkit (sidebar, slider, toggle, color picker, list) + AccessKit
      settings/              settings window built on ui/
      shortcuts/             .lnk/.url parsing, launch, verbs, native context menu
      drag_drop/             IDropTarget / IDropSource
      icons/                 extraction + memory LRU + disk cache
      safety/                managed storage, operation journal, undo
      tray/                  notify icon + menu
      monitors/              monitor identity, DPI, position restore
      hotkeys/
      diagnostics/           logs, perf counters page
  assets/  installer/  benchmarks/  docs/  README.md
```
Splitting `gg-core` out keeps the grid engine, persistence and migrations testable on any machine without windows.

### 5.4 Windows and rendering
- Container window: `WS_POPUP`, ex-styles `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP`
  → no taskbar button, no Alt+Tab, never steals focus (keyboard focus only when the user explicitly clicks/tabs into one).
- Per-Monitor-V2 DPI awareness via manifest.
- Rendering: one shared D3D11 device → D2D device context → per-window composition swap chain
  (`CreateSwapChainForComposition`, premultiplied alpha) attached to a DirectComposition visual. True per-pixel alpha,
  GPU-composited by DWM. Redraw only on invalidation (content change, hover, resize, theme change).
- Text: DirectWrite (Segoe UI Variable by default **[call]**). Icons: D2D bitmaps from WIC.
- Reduced motion / performance mode disables animations and blur (spec §15).

### 5.5 Glass and blur (spec §8)
Three honest blur sources, shown with these exact names in Settings:
1. **System acrylic** — DWM `DWMWA_SYSTEMBACKDROP_TYPE` (transient/acrylic), mode A only. Used *only if* the Phase 1 test
   proves it stays rendered while the window is inactive; otherwise the option is hidden.
2. **Wallpaper blur** (default) — read each monitor's wallpaper via `IDesktopWallpaper` (documented COM), load with WIC,
   reproduce the fit mode (fill/fit/stretch/tile/center/span), blur once with the D2D Gaussian blur effect, cache one blurred
   bitmap per monitor; each container draws the slice under it. Refreshed on `WM_SETTINGCHANGE` (wallpaper change/slideshow)
   and display changes. Works identically in modes A and B. Limitation stated in UI: desktop icons behind a container are not blurred.
3. **No blur (tint only)** — labeled as such.

Layered on top: tint color + opacity, border, inner highlight, soft drop shadow (drawn in the window's margin), corner radius.
All 10 presets of spec §8 are data files in the same theme format users export/import.

### 5.6 Desktop hosting (`DesktopHost` trait)
- **BottomMostHost (default):** windows placed `HWND_BOTTOM`; `WM_WINDOWPOSCHANGING` keeps them there.
  `SetWinEventHook(EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT)` (no injection) detects when the desktop
  (`Progman`/`WorkerW` class) becomes foreground — i.e. Win+D or clicking the desktop — and raises containers above it
  without activation; the next foreground change to any other window returns them to bottom.
- **AttachedHost (experimental flag):** locate `Progman`, send the documented-by-convention `0x052C` message, find the
  correct `WorkerW` for the running Windows build (pre-24H2 and 24H2+ layouts both handled), `SetParent` containers into it.
  Uses wallpaper blur only. If the hierarchy isn't recognized, log it and fall back to BottomMostHost automatically.
- **Explorer restart:** listen for the `TaskbarCreated` registered message → re-add tray icon, re-host containers.
- **Never inaccessible:** on every display change, any container whose title area is not on a visible work area is moved back.

### 5.7 Grid engine (gg-core, spec §5)
- Cell size = icon size + label height (or 0 in icon-only) + spacing; container content area = rect − padding − title bar.
- Columns/rows computed from content area; items reflow in reading order; overflow → scrolling (vertical or horizontal per container).
- **Freeform:** any size ≥ one cell. **Grid snap:** size rounds to whole cells (configurable grid, e.g. 6×4 "fixed dims" mode
  sets the rect from the requested cols×rows). Auto-fit mode sizes the container to its contents.
- Snapping: to work-area edges and other containers' edges within a DPI-scaled threshold, with alignment guides drawn during drag.
- Overlap prevention by default (move/resize clamps against neighbours); optional overlap per setting.
- Pure functions over plain structs → exhaustive unit tests.

### 5.8 Items, shortcuts and drag-and-drop (spec §6)
- An item is a **reference**: absolute path (or shell parsing name for Store apps / `shell:AppsFolder` items, from the
  dropped `CFSTR_SHELLIDLIST`), plus optional overrides (label, custom icon, run-as-admin preference). Shortcut metadata
  (target, args, working dir, icon location) is read from the .lnk via `IShellLinkW` for display/validation but never rewritten.
- Launch: `ShellExecuteExW` (`open`; `runas` only on explicit action). Open location: `SHOpenFolderAndSelectItems`.
  Properties: `properties` verb. Native shell context menu: `IContextMenu` from `IShellFolder::GetUIObjectOf`, shown on
  Shift+right-click **[call]**; plain right-click shows GlassGrid's menu (which includes "More options…" → native menu).
- Drag-and-drop: OLE `IDropTarget` on every container (accepts HDROP + shell ID lists); `IDropSource` for dragging items between
  containers (move by default, copy with Ctrl) and out to Explorer. Dropping onto a container never executes anything.

### 5.9 Data safety (spec §6, §16)
- Default: references only — GlassGrid never touches the original file.
- Explicit **"Move to GlassGrid storage"** action (per item or bulk "tidy desktop"): moves the desktop shortcut into
  `%LOCALAPPDATA%\GlassGrid\Managed\`, with collision detection and confirmation. **"Restore to desktop"** moves it back.
  Only shortcut types (.lnk/.url) are eligible by default; moving regular files/folders requires a second confirmation **[call]**.
- Every file move is written to an **operation journal** (append-only, fsync'd) *before* executing; on startup, incomplete
  entries are rolled forward or back. Undo stack (in-session) covers item add/remove/move, container delete, file moves.
- Uninstall never deletes managed shortcuts: the uninstaller offers to restore them to the desktop.

### 5.10 Persistence (spec §16)
- `%APPDATA%\GlassGrid\config.json` (portable edition: `.\data\` next to the exe when `portable.flag` exists).
- JSON with top-level `schema_version`; ordered migration functions in gg-core; validation clamps/repairs bad values and
  drops invalid entries with a log line rather than refusing to start.
- Atomic write: write temp → flush → `ReplaceFileW`/`MoveFileExW(REPLACE_EXISTING|WRITE_THROUGH)`.
- Backups: copy on each launch + rolling last 10 + one per day for 7 days in `backups\`. Corrupt config → load newest valid backup, notify user.
- Layout profiles (spec §11) are named snapshots of containers + contents + themes inside the same file.
- Icon cache: `%LOCALAPPDATA%\GlassGrid\cache\icons\` keyed by (path, mtime, size, dpi) — disposable.

### 5.11 Monitors and DPI (spec §10)
- Container position stored as (monitor device path, position relative to that monitor's work area in DIPs, also last absolute
  rect). On reconnect, the monitor is matched by device path; if absent, the container is placed on the primary monitor and its
  original assignment kept so it returns when the monitor does.
- `WM_DPICHANGED` / `WM_DISPLAYCHANGE` → relayout with suggested rects; all sizes in DIPs internally.

### 5.12 Tray, settings, hotkeys, search
- Tray: `Shell_NotifyIconW`, native `TrackPopupMenuEx` menu with all spec §12 entries **[call: native menus for tray and
  context menus — instant, accessible, already rounded on Win11; a custom glass menu can come later]**.
- Settings: a single window built with the in-house `ui/` toolkit on the same renderer, sidebar with the 12 sections of
  spec §13, live preview (edits apply to real containers immediately; Cancel reverts). Created on demand, destroyed on close to free memory.
- Hotkeys via `RegisterHotKey`: Quick hide `Ctrl+Alt+H`, Search `Ctrl+Alt+Space`, all rebindable; conflicts reported **[call]**.
- Search: a glass popup over an in-memory index of item labels, targets and container names; Enter launches, Ctrl+Enter opens location.

### 5.13 Startup and distribution (spec §19)
- Launch at startup: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value, toggled in Settings/installer. No admin.
- Installer: **Inno Setup**, per-user install to `%LOCALAPPDATA%\Programs\GlassGrid` (no UAC) **[call]**; upgrade-in-place keeps
  config; uninstall offers "keep my settings" and restores managed shortcuts.
- Portable zip; SHA-256 checksums file; binaries documented as **unsigned** unless the user supplies a certificate.

### 5.14 Accessibility (spec §18)
- AccessKit tree for every container and settings control (names, roles, focus). Tab/arrow navigation inside a container,
  Enter launches, Menu key/Shift+F10 opens context menu, F2 renames. High-contrast mode detected → solid system colors, no blur.

## 6. Phasing and acceptance

Follows spec §20. **Phase 1 is a go/no-go gate**: before Phase 2 begins, the proof of concept must demonstrate and record, on
the user's machine:
1. A transparent glass container on the desktop that can be moved and resized smoothly.
2. Mode A: stays visible after Win+D (record whether a flicker occurs), stays under normal app windows, no taskbar/Alt+Tab entry, never takes focus.
3. Mode B: same checks; behaviour on this Windows build (26300) recorded; fallback to A verified by forcing detection failure.
4. Whether DWM system acrylic stays rendered on an inactive window (decides §5.5 option 1).
5. Wallpaper blur renders correctly for the current wallpaper and updates on wallpaper change.
6. Survives `taskkill /f /im explorer.exe` + restart.
7. Measured: startup time, idle CPU over 60 s, working set / private bytes — with the method and numbers written to
   `docs/benchmarks.md`.

Final acceptance = the checklist in spec §21, tracked in `docs/TRACKER.md` (completed, pending, known issues, test results,
risks), kept current at every phase.

Testing: unit tests in gg-core (grid, migrations, validation, path safety, organize logic) aiming ≥ 80 % coverage of gg-core;
Windows integration tests for .lnk/.url parsing, journal recovery, atomic writes; scripted perf harness in `benchmarks/`;
manual acceptance steps documented for what can't be automated (Win+D, Explorer restart, multi-monitor, DPI).

## 7. Risks

| Risk | Mitigation |
|---|---|
| DWM acrylic turns off on inactive windows | Wallpaper blur is the default anyway |
| Win+D flicker in mode A | Measure in Phase 1; mode B available; tune re-surface timing |
| 24H2+ desktop hierarchy changes break mode B | Detection + automatic fallback; flag off by default |
| Custom-drawn UI accessibility | AccessKit; keyboard paths for every action |
| Wallpaper blur mismatch (span/multi-monitor fit modes) | Unit-test fit math; visual check per mode |
| Large icon sets hurt startup | Lazy extraction on workers + disk cache; render placeholders first |
| Scope size | Phase gates; tracker; each phase shippable |

## 8. Left to the builder
Exact visual tokens (spacing scale, shadow parameters, color values of presets), internal message IDs, the widget toolkit's
internal API, journal file format details, log rotation sizes, and benchmark tooling choice — within the constraints above.

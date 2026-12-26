# GlassGrid — Measurements

All numbers below were measured, not estimated. Method: `benchmarks/measure.ps1` (startup from the app's own
`startup_ms` log line and wall-clock from `Start-Process`; idle CPU = process CPU time over a 60 s idle window after
3 s settle; memory from `Get-Process`; network = TCP/UDP endpoints owned by the PID).

## Reference system (Phase 1)

| | |
|---|---|
| OS | Windows 11 Pro, build 26300 |
| CPU | 12th Gen Intel Core i7-1270P, 16 logical processors |
| GPU | Intel Iris Xe Graphics (driver 32.0.101.7088) + a virtual display driver |
| Display | 1 monitor, 2560×1440, 125 % scaling |
| Build | `cargo build --release` (LTO, codegen-units=1, panic=abort, stripped), Rust 1.99.1 |

## Phase 3 — Apps box, 2026-12-26
Fixture: `phase2-8x25` plus an Apps box (folder box, 42 px icons with names) over a folder of 40 shortcuts to
System32 programs (`benchmarks/make-apps-fixture.ps1`). Software renderer, 60 s idle, `-DataDir`. No desktops are
watched under `GG_DATA_DIR`, so the runs never touch the real desktop.

| Run | Startup in-process / wall | Idle CPU (60 s) | Private | Working set | TCP / UDP |
|---|---|---|---|---|---|
| Cold (240 icons rendered) | 184 / 315 ms | 0 ms | 27.5 MB | 68.7 MB | 0 / 0 |
| Warm 1 (240 from cache) | 150 / 214 ms | 46.9 ms (0.005 % of all cores) | 23.3 MB | 62.1 MB | 0 / 0 |
| Warm 2 | 153 / 213 ms | 0 ms | 23.2 MB | 61.6 MB | 0 / 0 |

Findings while measuring (both fixed before these runs):
- Item names were drawn with `D2D1_DRAW_TEXT_OPTIONS_CLIP`. With the software rasterizer that cost about 18 MB of
  private memory for 40 names (38–49 MB, swinging between repaints). Isolated by switching one thing at a time
  (no names 19 MB; grayscale text unchanged; no shadow pass 29–32 MB; no clip option 22 MB). Names now use an
  axis-aligned clip: 22 MB, flat over 300 forced repaints.
- The folder watcher and the first sync followed the default Apps location instead of the box's own folder.

Opening Windows' context menu on an Apps-box item loads the user's shell extensions into GlassGrid (antivirus,
archivers, editors): private memory measured 35 MB afterwards in a scratch run, 24 MB before.

Behaviour checks (scratch folders, synthetic input only with the desktop or the scratch GlassGrid in front):
click / Ctrl / Shift / rectangle selection; arrows, Ctrl+A, Esc; F2 and the shell menu's Rename (group link follows
the new name); Delete names the groups that also show the file, then the Recycle Bin, no second prompt; the full
Windows menu (36 entries including shell extensions); reorder by drag; drag onto a group box adds a link and keeps the
file; files dropped from another program are moved (same drive) or copied (copy-only source), folders refused;
Ctrl+C / Ctrl+V makes "Files - Copy"; a rename outside GlassGrid shows as remove + add and dims the group link, which
brightens with its icon when the file returns; group boxes never take focus; the focused Apps box stays directly
above the desktop in z-order; idle CPU 0 ms.

## Phase 3 (second slice) — theme presets, 2026-12-26
Same method and fixture as the first slice (`phase2-8x25`, software renderer, 60 s idle, `-DataDir`).
All boxes use the default Obsidian Glass theme. Two warm runs (icons from cache):

| Run | Startup in-process / wall | Idle CPU (60 s) | Private | Working set | TCP / UDP |
|---|---|---|---|---|---|
| Warm 1 | 163 / 275 ms | 0 ms | 18.7 MB | 53.1 MB | 0 / 0 |
| Warm 2 | 140 / 205 ms | 0 ms | 19.0 MB | 53.7 MB | 0 / 0 |

Behaviour checks (scratch instance, synthetic input only with the desktop or GlassGrid in front):
- Nine boxes, one per theme, all distinct; Obsidian Glass identical to the pre-theme look; Minimal
  Transparent draws no wallpaper blur in the standard host.
- Theme submenu: the box previews each highlighted theme (pixel-checked in two full passes); Escape
  restores the saved theme; clicking saves it (in `config.json` after the 500 ms debounce); Apply to all
  sets every box; themes persist across a restart; the foreground returns to the desktop afterwards.
- Attached host: clip corners follow each theme's radius. A no-blur theme keeps the wallpaper backdrop
  there (child windows can't show the desktop through them).

## Phase 3 (first slice) — icon size follows box height, icon-only, tooltips, 2026-12-26
Same machine and method as Phase 2. `phase2-8x25` fixture (8 containers × 25 items), software renderer,
60 s idle window, `benchmarks/measure.ps1 -DataDir …`. The demo-mode run was skipped: it needs the plain
single-instance lock, and the user's own GlassGrid was running.

| Run | Startup in-process | Startup wall | Idle CPU (60 s) | Private | Working set | TCP / UDP |
|---|---|---|---|---|---|---|
| Cold cache, run 1 (200 rendered) | 160 ms | 279 ms | 531 ms CPU (0.055 % of all cores) | 18.8 MB | 57.9 MB | 0 / 0 |
| Cold cache, run 2 (200 rendered, done at 750 ms) | 165 ms | 301 ms | 0 ms | 18.5 MB | 57.6 MB | 0 / 0 |
| Warm cache (200 from cache) | 137 ms | 188 ms | 0 ms | 17.7 MB | 53.1 MB | 0 / 0 |

Cold run 1's idle CPU is unexplained: its log was overwritten by the next run, and run 2 under the same
conditions measured 0 ms. Private memory is lower than in Phase 2 (24–27 MB) because icons are now 28–36 DIP, not 48.

### Behaviour checks (scratch data, synthetic mouse)
| Check | Result |
|---|---|
| 446×312 box (the user's size) | 28-DIP icons, no labels; box not resized at startup |
| Drag the bottom edge down / up | icons grow / shrink; box snaps to whole 5-row × N-column pixel cells (e.g. content 413×295 = 7×5 × 59 px) |
| Icon requests during a live resize | none; one batch after release (served from the disk cache) |
| Tooltip | full name after the hover delay while another window is active; "A & B.txt" shown literally; "will-delete.txt (not found)"; hidden on press |

## Phase 2 — saved layouts, items and icons (software renderer), 2026-12-26

Same reference system and method. "Demo" uses `--containers=8` (no layout read or written). "Fixture" loads
`benchmarks/fixtures/phase2-8x25.json` (8 containers × 25 items pointing at `C:\Windows\System32\*.msc` / `*.exe`)
from a throwaway data folder via `GG_DATA_DIR`; the first run starts with an empty icon cache, the second reuses it.
Idle sampling begins 3 s after the first frame, by which time all 200 icons have loaded.

| Metric | Target | Demo, 8 empty containers | Fixture, cold icon cache | Fixture, warm icon cache |
|---|---|---|---|---|
| Startup (in-process, to first frame) | < 1 s | **164 ms** ✅ | **135 ms** ✅ | **161 ms** ✅ |
| Startup (wall, launch → first frame) | < 1 s | **260 ms** ✅ | **222 ms** ✅ | **210 ms** ✅ |
| Icons | — | — | 200 rendered | 200 from cache, 0 rendered |
| Idle CPU over 60 s | < 0.5 % | **0 ms CPU** ✅ | **0 ms CPU** ✅ | **0 ms CPU** ✅ |
| Private memory | < 50 MB | **14.3 MB** ✅ | **26.8 MB** ✅ | **24.0 MB** ✅ |
| Working set | — | 46.6 MB | 64.3 MB | 57.4 MB |
| Threads | — | 17 | 19 | 19 |
| Network endpoints | none | **0 TCP / 0 UDP** ✅ | **0 TCP / 0 UDP** ✅ | **0 TCP / 0 UDP** ✅ |

Notes:
- Icons arrive after the first frame (placeholders first), so startup does not grow with the number of items.
  With 200 items in one container: `startup_ms=116`, icons complete ≈ 1.1 s later (cold cache).
- Private memory with 200 icons is ≈ 10–13 MB above the demo run: decoded icon bitmaps plus the shell's
  icon/thumbnail code. The working set exceeds 50 MB in the fixture runs; most of it is shared shell DLL
  pages loaded by `IShellItemImageFactory`. The target is measured, as in Phase 1, as private memory.
- Phase 1 demo numbers for comparison: 105 ms in-process, 211 ms wall, 0 ms idle CPU, 11.8 MB private.
  The demo run now also starts the icon worker thread, OLE drag-and-drop and the shell, which explains the
  extra ≈ 2.5 MB private memory and ≈ 50 ms startup.

## Phase 2 behaviour checks

| Check | Result | How verified |
|---|---|---|
| Dropping files/shortcuts adds references; the source files stay in place | ✅ drop effect **Link**; a source offering only Move is refused; originals listed unchanged | real OLE drag (scratch files) + directory listing |
| Duplicate drop | ✅ 0 added | log + saved layout |
| Real shell icons (.lnk, .url, .exe, folder, .pdf, Store app) | ✅ | screenshot |
| Icon disk cache | ✅ second launch: 200 from cache, 0 rendered | log |
| Missing target (file deleted) | ✅ drawn dimmed; Open shows "cannot find the file" balloon; no crash | screenshot + log |
| Double-click opens; launched app comes to the front | ✅ Notepad foreground; GlassGrid never activated | `GetForegroundWindow` |
| Item menu | ✅ Run as administrator only for .exe and shortcuts to one; Store app: Open/Remove only | menu enumeration |
| Open file location / Properties | ✅ Explorer opens with the file selected; Properties dialog opens | Shell window list, `FindWindow` |
| Reorder, move to another container, release outside | ✅ order saved; moved item keeps its id/icon; outside → no change | saved layout + screenshot |
| Wheel scrolling with 200 items | ✅ reaches the last row | screenshot |
| Layout persistence: create, rename, delete, relaunch | ✅ | saved layout + relaunch |
| Damaged layout | ✅ kept as `config.corrupt-<t>.json`, newest backup used and saved again at once | file listing + log |
| Layout from a newer version | ✅ app runs read-only; file hash unchanged | `Get-FileHash` before/after |
| Run as administrator (UAC prompt, elevated launch); Ctrl+drag copy | ✅ | verified by hand by the user |
| Shortcut whose target was deleted | ✅ drawn dimmed (the shortcut's own icon, faded) | screenshot |
| Press on an item, release outside our windows, hover back | ✅ no phantom drag; layout unchanged | synthetic mouse + saved layout |
| Dismissing a menu | ✅ foreground returns to the previous window | `GetForegroundWindow` |
| Layout file present but unreadable (locked) | ✅ not renamed or replaced; read-only run with a notice | unit test `load_unreadable_is_not_treated_as_damaged` |

## Phase 1 final — default configuration (software renderer), 2026-12-26

| Metric | Target | Standard host, 8 containers |
|---|---|---|
| Startup (in-process, to first frame) | < 1 s | **105 ms** ✅ |
| Startup (wall, launch → first frame) | < 1 s | **211 ms** ✅ |
| Idle CPU over 60 s | < 0.5 % | **0 ms CPU** ✅ |
| Private memory | < 50 MB | **11.8 MB** ✅ |
| Working set | — | 45.6 MB (mostly shared system DLLs) |
| Network endpoints | none | **0 TCP / 0 UDP** ✅ |

Decision (user, 2026-12-26): software rendering (WARP) is the default; `--renderer=gpu` selects the hardware GPU.

## Phase 1 initial results — hardware GPU renderer, 2026-12-26

| Metric | Target | Standard host, 8 containers | Attached host, 8 containers |
|---|---|---|---|
| Startup (in-process, to first frame) | < 1 s | **242 ms** | **693 ms** |
| Startup (wall, launch → first frame) | < 1 s | **371 ms** | **844 ms** |
| Idle CPU over 60 s | < 0.5 % | **0 ms CPU (0.000 %)** | **0 ms CPU (0.000 %)** |
| Private memory | < 50 MB | 62.5 MB ❌ | 61.4 MB ❌ |
| Working set | — | 66.7 MB | 67.5 MB |
| Threads | — | 6 | 6 |
| Network endpoints | none | **0 TCP / 0 UDP** | **0 TCP / 0 UDP** |

### Memory breakdown (hardware GPU device)

| Configuration | Private MB |
|---|---|
| 1 container, blur off | 56.4 |
| 8 containers, blur off | 57.0 (≈ 0.1 MB per container) |
| 1 container, wallpaper blur | 63.6 |

Conclusion: ~55 MB is the fixed cost of creating a hardware Direct3D 11 device on this Intel driver; GlassGrid's own
allocations are small. The blur cache (stored at ¼ resolution) adds ~7 MB, mostly decode/effect intermediates.

### Hardware GPU vs software rasterizer (WARP), 3 containers

| | Hardware (Intel Iris Xe) | WARP (`GG_FORCE_WARP=1`) |
|---|---|---|
| Private memory, 8 containers | 64.7 MB | **12.5 MB** |
| CPU during a 3 s continuous drag (~63 moves/s) | 469 ms (14 % of one core) | 1,594 ms (48 % of one core ≈ 3 % of total CPU) |
| Idle CPU | 0 | 0 |

Both kept up with every mouse move in the drag test. Because GlassGrid renders only on change, the software path meets
the memory target at the cost of more CPU *only while dragging/resizing*. **Decided: software is the default.**

## Phase 1 behaviour checks

| Check | Result | How verified |
|---|---|---|
| Glass container on desktop, rounded, translucent, shadow | ✅ | screenshots |
| Wallpaper blur aligned under each container, follows moves | ✅ | screenshots after synthetic drag |
| Move by title, grid-snapped resize (Shift = free) | ✅ snapped to exactly 6×4 cells (100×113 px at 125 %) | synthetic drag + `GetWindowRect` |
| No focus stealing | ✅ foreground unchanged during drags | `GetForegroundWindow` |
| No taskbar button / Alt+Tab entry | ✅ by construction (`WS_EX_TOOLWINDOW`); visually confirmed on taskbar | screenshots |
| Normal apps stay above containers | ✅ | z-order dump: containers directly above `Progman`, below all apps |
| **Win+D (standard host)** | ✅ containers stay visible; reappear ≈ 95 ms after the keypress (brief flicker) | z-order dump + screenshot |
| Win+D restore (standard host) | ✅ apps return above containers | z-order dump |
| **Win+D (attached host)** | ✅ containers never disappear | screenshot |
| Attached host on build 26300 | ✅ icons parent = `Progman` (24H2+ layout); DirectComposition works in child windows; transparent margin renders black → clipped to rounded region (no shadow in this mode) | screenshots |
| Attached host forced failure → fallback | ✅ `GG_FORCE_ATTACH_FAIL=1` logs fallback, runs standard host | log |
| DWM system acrylic on never-active windows | ❌ renders flat grey (no blur); works only on an active normal window | `--probe-acrylic` screenshot |
| Explorer restart, standard host | ✅ survives; tray re-added; blur rebuilt; containers re-pinned above the new desktop; Win+D still works | z-order dump + log |
| Explorer restart, attached host | ✅ containers re-created inside the new `Progman` | screenshot + log |

### Findings that changed the design
1. `HWND_BOTTOM` puts windows *under* the desktop (`Progman`), making them invisible. Containers must sit
   **directly above the desktop window**, not at the bottom.
2. Explorer reorders the desktop window *after* reporting it as foreground, in both directions of Win+D. Containers are
   re-settled by one-shot timers 80 ms and 300 ms after every foreground change (no timers while idle).
3. System acrylic is unusable for containers → **wallpaper blur is the only blur**; the acrylic option is removed.
4. After an Explorer restart, Win+D no longer makes the desktop the foreground window. Minimize/restore events
   (which Win+D always produces) are now also hooked, so re-settling no longer depends on the foreground signal.
5. The hardware GPU device costs ~50 MB on this driver; WARP meets the memory target (see above).

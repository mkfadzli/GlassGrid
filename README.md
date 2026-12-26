# GlassGrid

Glass desktop containers for Windows 11, written in Rust. Native Win32 + Direct2D + DirectComposition; no web runtime,
no telemetry, no network access.

> **Status: Phase 2 (core functionality).** Saved containers you can create, rename and delete; drop shortcuts,
> files and folders in; open them by double-click. Themes and settings come in later phases (see `docs/TRACKER.md`).

## Build

Requirements: Windows 11 x64, Rust (stable, MSVC toolchain), Visual Studio 2022 Build Tools (C++).

```powershell
cargo build --release
cargo test --workspace
```

The executable is `target\release\glassgrid.exe` (unsigned).

## Run

```powershell
.\target\release\glassgrid.exe                    # your saved layout (first run: one "Apps" container)
.\target\release\glassgrid.exe --containers=6     # demo: 6 empty containers, nothing read or saved
.\target\release\glassgrid.exe --host=attached    # experimental: attach to the desktop window
.\target\release\glassgrid.exe --blur=none        # tint only, no blur
.\target\release\glassgrid.exe --renderer=gpu     # hardware GPU instead of the default software renderer
.\target\release\glassgrid.exe --probe-acrylic    # Phase 1 experiment windows
```

- Drag a container by its title to move it; drag an edge or corner to resize (snaps to the icon grid; hold **Shift** for free size).
- Containers show icons only; hover an icon to see its name. The box height sets the icon size (5 rows fit;
  24–128 DIP); a wider box shows more columns.
- Drop shortcuts, files or folders from Explorer onto a container. GlassGrid stores **references only**: the
  originals are never moved, copied or deleted, and nothing dropped is opened automatically.
- Double-click an item to open it; right-click for Open, Run as administrator, Open file location, Properties and
  Remove from container. Drag items to reorder them or into another container (hold **Ctrl** to copy).
- Right-click a container's title or empty space to rename or delete it, or to create a new one.
- Right-click a container and choose **Theme** for one of 9 preset looks (Obsidian Glass, Frosted Clear, Amber
  Glass, Midnight Blue, Graphite, Arctic White, Smoky Glass, Crimson Glass, Minimal Transparent). The box
  previews each theme as you move through the list; Escape keeps the old one. **Apply to all containers**
  gives every box the clicked box's theme.
- Right-click the tray icon for **New container**, **Start with Windows** and **Exit**.
- Layout: `%APPDATA%\GlassGrid\config.json` (backups in `backups\`); icon cache: `%LOCALAPPDATA%\GlassGrid\cache\icons`.
  Put an empty `portable.flag` next to the exe to keep everything in `.\data` instead.
- Log file: `%LOCALAPPDATA%\GlassGrid\logs\glassgrid.log`.
- Diagnostics environment variable: `GG_FORCE_ATTACH_FAIL=1` (test the attached-mode fallback).
- `GG_DATA_DIR=<folder>` keeps the layout, backups and icon cache in that folder (used by tests and benchmarks).

## Measure

```powershell
.\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -Seconds 60 -HostMode bottom -Containers 8
.\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -ConfigFixture .\benchmarks\fixtures\phase2-8x25.json -DataDir $env:TEMP\gg-bench
```

Results and method: `docs/benchmarks.md`. Design: `docs/superpowers/specs/`. Plans: `docs/superpowers/plans/`.

- `GG_SIMULATE_NO_WALLPAPER=1` behaves as a solid-colour background (tests the no-wallpaper path).

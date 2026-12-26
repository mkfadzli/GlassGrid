# GlassGrid

Glass desktop containers for Windows 11, written in Rust. Native Win32 + Direct2D + DirectComposition; no web runtime,
no telemetry. GlassGrid never touches the network on its own: only **Update GlassGrid** in the tray menu does,
and only when you click it.

> **Version 1.0.** Saved containers with preset themes, and an **Apps box** that keeps every app shortcut off the
> desktop. Settings and custom themes come later (see `docs/TRACKER.md`).

## Install

1. Download `glassgrid.exe` from the [latest release](https://github.com/mkfadzli/GlassGrid/releases/latest).
2. Put it in `%LOCALAPPDATA%\Programs\GlassGrid\` (any folder you can write to works) and run it. No admin
   rights are needed.
3. Right-click the tray icon and tick **Start with Windows**.

Windows SmartScreen may warn the first time, because the exe is not code-signed: choose **More info › Run anyway**.

## Update

Right-click the tray icon and choose **Update GlassGrid**. GlassGrid asks GitHub for the newest release's
`latest.json`. If that release is newer, GlassGrid asks you first, then:
- downloads its `glassgrid.exe` over HTTPS and refuses it unless its SHA-256 matches `latest.json`;
- puts it in place, keeping the old exe as `glassgrid.prev.exe`, and restarts.

Your layout and shortcuts are not touched. To go back, exit GlassGrid and rename `glassgrid.prev.exe` to
`glassgrid.exe`.

### Publishing a release (maintainers)

Bump `version` in `Cargo.toml`, commit, then run `.\scripts\release.ps1`. The script:
- runs the tests and builds;
- writes `latest.json`;
- tags `vX.Y.Z`, pushes the tag, and publishes the GitHub release with both files (requires the `gh` CLI).

Every installed copy finds that release the next time someone clicks **Update GlassGrid**.

## Build

Requirements: Windows 11 x64, Rust (stable, MSVC toolchain), Visual Studio 2022 Build Tools (C++).

```powershell
cargo build --release
cargo test --workspace
```

The executable is `target\release\glassgrid.exe` (unsigned).

## Run

```powershell
.\target\release\glassgrid.exe                    # your saved layout (first run: the Apps box)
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
- Right-click the tray icon for **New container**, **Start with Windows**, **Move new app shortcuts into Apps**,
  **Put app shortcuts back on the desktop**, **Update GlassGrid** and **Exit**.
- Layout: `%APPDATA%\GlassGrid\config.json` (backups in `backups\`); icon cache: `%LOCALAPPDATA%\GlassGrid\cache\icons`.
  Put an empty `portable.flag` next to the exe to keep everything in `.\data` instead.
- Log file: `%LOCALAPPDATA%\GlassGrid\logs\glassgrid.log`.
- Diagnostics environment variable: `GG_FORCE_ATTACH_FAIL=1` (test the attached-mode fallback).
- `GG_DATA_DIR=<folder>` keeps the layout, backups and icon cache in that folder (used by tests and benchmarks).

## Apps box

One larger, resizable box that holds every app shortcut, so files and folders can stay on the desktop. It shows a
real folder: `%OneDrive%\Apps Shortcuts` (or `%APPDATA%\GlassGrid\Shortcuts` without OneDrive).

- **What moves in:** app shortcuts on your desktop (`.lnk` to a program, Store app links, `.url` game/app links such as
  `steam://`, ClickOnce `.appref-ms`), including ones new installers create, about 2 s after they appear. Shortcuts to
  documents, folders and web pages, and every other file, stay on the desktop. Shortcuts on the Public Desktop (shared
  by all users) are copied in, never removed, so no admin rights are needed.
- **Name clash:** a shortcut to the same program replaces the old one (which goes to the Recycle Bin); a different
  one is kept as "Name (2)". Nothing is ever overwritten.
- **Works like the desktop:** icons are 42 px with names underneath. Click, Ctrl+click, Shift+click or drag a
  rectangle to select; arrows, Enter, Delete (Recycle Bin), F2 (rename), Ctrl+A/C/X/V, Esc. Right-click an item for
  Windows' own menu (Open with, Send to, Pin to Start, Properties…); right-click empty space for Paste, Open folder
  and Refresh. Drag icons to reorder them, out to the desktop or Explorer, or onto a group box (adds a link; the file
  stays). Dropping files in follows Explorer's rules: same drive moves, another drive copies, Ctrl copies, Shift moves.
- **Group boxes still work:** their items now point into the Apps folder; renaming in the Apps box updates them, and
  they show dimmed if the file is deleted or renamed elsewhere.
- **Keep one on the desktop:** drag it out of the Apps box onto the desktop; it is not moved in again.
- **Undo:** every move and copy is logged in `%LOCALAPPDATA%\GlassGrid\logs\moves.csv`. Tray ▸ **Put app shortcuts
  back on the desktop** moves them all back, sends the Public Desktop copies to the Recycle Bin and turns moving off.
  Tray ▸ **Move new app shortcuts into Apps** turns it back on. Deleted shortcuts are in the Recycle Bin.
- Deleting the Apps box keeps its folder and files, pauses moving, and it is not created again.

## Measure

```powershell
.\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -Seconds 60 -HostMode bottom -Containers 8
.\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -ConfigFixture .\benchmarks\fixtures\phase2-8x25.json -DataDir $env:TEMP\gg-bench
.\benchmarks\make-apps-fixture.ps1 -OutDir $env:TEMP\gg-apps40   # adds an Apps box over 40 shortcuts
.\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -ConfigFixture $env:TEMP\gg-apps40\apps-40.json -DataDir $env:TEMP\gg-apps40\data
```

Results and method: `docs/benchmarks.md`. Design: `docs/superpowers/specs/`. Plans: `docs/superpowers/plans/`.

- `GG_SIMULATE_NO_WALLPAPER=1` behaves as a solid-colour background (tests the no-wallpaper path).

# GlassGrid

Glass desktop containers for Windows 11, written in Rust. Native Win32 + Direct2D + DirectComposition; no web runtime,
no telemetry, no network access.

> **Status: Phase 1 proof of concept.** Containers can be moved and resized and show a blurred-wallpaper glass look.
> Shortcuts, drag-and-drop, themes and settings come in later phases (see `docs/TRACKER.md`).

## Build

Requirements: Windows 11 x64, Rust (stable, MSVC toolchain), Visual Studio 2022 Build Tools (C++).

```powershell
cargo build --release
cargo test -p gg-core
```

The executable is `target\release\glassgrid.exe` (unsigned).

## Run

```powershell
.\target\release\glassgrid.exe                    # standard desktop host, 3 containers
.\target\release\glassgrid.exe --containers=6
.\target\release\glassgrid.exe --host=attached    # experimental: attach to the desktop window
.\target\release\glassgrid.exe --blur=none        # tint only, no blur
.\target\release\glassgrid.exe --renderer=gpu     # hardware GPU instead of the default software renderer
.\target\release\glassgrid.exe --probe-acrylic    # Phase 1 experiment windows
```

- Drag a container by its title to move it; drag an edge or corner to resize (snaps to the icon grid; hold **Shift** for free size).
- Right-click the tray icon for **Start with Windows** and **Exit**.
- Log file: `%LOCALAPPDATA%\GlassGrid\logs\glassgrid.log`.
- Diagnostics environment variable: `GG_FORCE_ATTACH_FAIL=1` (test the attached-mode fallback).

## Measure

```powershell
.\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -Seconds 60 -HostMode bottom -Containers 8
```

Results and method: `docs/benchmarks.md`. Design: `docs/superpowers/specs/`. Plans: `docs/superpowers/plans/`.

- `GG_SIMULATE_NO_WALLPAPER=1` behaves as a solid-colour background (tests the no-wallpaper path).

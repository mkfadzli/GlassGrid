# Icon size and icon-only containers — design (short)

First slice of Phase 3 (visual design). Status: approved design pending user review.

## Intent
The user wants more icons visible at once in their existing containers. In today's 446×312 px box
(125 % scaling) only 4×2 = 8 items show, because each cell holds a 48-DIP icon plus a two-line label.
They want to resize the icons, so that today's box shows at least 4 rows.

## Decided by the user
- **Icons only; names on hover.** Labels are not drawn. The full name shows in a tooltip.
- **Icons keep their size when a box is resized.** A bigger box shows more icons, a smaller one scrolls.
- **Fill the width:** as many columns as fit, evenly spaced. Today's box therefore shows **7×4 = 28**.
- **Tooltip = the standard Windows tooltip control** (comctl32 v6, already in the manifest), not a custom glass one.

## My calls (the user can correct them)
- **One icon size for all containers** (`prefs.icon_size`, DIP). Per-container sizes come with the
  Phase 3 per-container appearance work.
- **Default 36 DIP** (today's box then fits exactly 4 rows). Range **24–128**.
- **Cell = icon + gap, square**, with `gap = round(icon / 4)` (36 → 45-DIP cells). Columns =
  `floor(usable width / cell)`, at least 1; the grid is left-aligned with the existing padding.
- **Changing the size:** right-click a container → **Icon size** → Small 28 · Medium 36 · Large 48 ·
  Extra large 64 (the current size is checked; none is checked for a custom size). **Ctrl + mouse wheel**
  over a container steps ±4 DIP, clamped to the range. Every container re-lays out at once. The change
  is saved through the existing 500 ms debounced save.
- **Tooltip behaviour:** it appears after the system hover delay over an item and shows the item's
  display name (the same text the label showed). It hides on leave, on a press or drag start, and on
  scroll. Missing items show the name followed by " (not found)".
- **Icons are rendered at the new pixel size** by the existing worker (the cache key already includes px),
  so they stay sharp, not scaled. Sizes already in the cache load from disk.
- **Old layouts:** a missing `icon_size` loads as 36. An out-of-range value is clamped, with a layout warning. No
  schema bump (prefs are parsed field by field).

## Unchanged
Hover highlight, dimming of missing items, insert marker while dragging, empty-container hint,
open/menus/drag behaviour, wheel scrolling (plain wheel scrolls; Ctrl+wheel resizes).

## Approaches considered
- **Standard Windows tooltip (chosen):** native look, light/dark aware, near-zero cost.
- **Custom glass tooltip:** matches the containers but needs its own popup window, drawing and fade, which is about 3×
  the work. It belongs with the Phase 3 theme engine.
- **Name shown in the title bar on hover:** cheap, but the title keeps changing as you move the mouse. Dropped.

## Non-goals
Custom PNG/ICO icons, per-container sizes, label modes (icon with label, wrapping, colour), settings window.

## Done when
- Unit tests: cell size and column/row count for a given icon size (36 DIP in a 320.8×181.6 DIP
  body → 7 columns, 4 rows visible); clamp and step logic; prefs default and clamping.
- Manual: today's box shows 7×4; tooltip shows the full name; menu and Ctrl+wheel change every container;
  the size survives a restart; idle CPU still 0; no new network endpoints.
- The installed startup copy (`%LOCALAPPDATA%\Programs\GlassGrid`) is updated with the new build.

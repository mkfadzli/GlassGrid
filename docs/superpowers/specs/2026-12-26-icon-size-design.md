# Icon size and icon-only containers — design (short)

First slice of Phase 3 (visual design). Status: approved design pending user review.

## Intent
The user wants more icons visible at once in their existing containers. In today's 446×312 px box
(125 % scaling) only 4×2 = 8 items show, because each cell holds a 48-DIP icon plus a two-line label.
They want to resize the icons, so that today's box shows at least 4 rows.

## Decided by the user
- **Icons only; names on hover.** Labels are not drawn. The full name shows in a tooltip.
- **The box decides the icon size, with 5 rows fixed.** The box's height sets the icon size so that 5 rows fit:
  a taller box gives bigger icons, a shorter box smaller ones. Today's box starts at about **28**.
- **Fill the width:** as many columns as fit. Today's box therefore shows **8×5 = 40**.
- **Adding items never changes the size;** extra items scroll.
- **Tooltip = the standard Windows tooltip control** (comctl32 v6, already in the manifest), not a custom glass one.

## My calls (the user can correct them)
- **Sizing rule:** usable body height `H` (glass minus title minus 2 × padding, DIP) → cell `H / 5`;
  cell = icon + gap with `gap = 0.3 × icon`, so `icon = cell / 1.3`. The result is **rounded to a multiple of 4 DIP**,
  then clamped to **24–128**. Today's 181.6-DIP body → cell 36.3 → icon 27.9 → **28**. Rounding keeps the number
  of distinct icon renders (and cache files) small.
- **Below 24** (very short box): icons stay at 24 and fewer than 5 rows show, so it scrolls. **Above 128:** icons stay at
  128 with extra space.
- **Columns** = `floor(usable width / cell)`, at least 1, left-aligned with the existing padding.
- **Each container sizes independently** (it follows from the rule). Nothing new is saved: the size is computed
  from the box, so the layout file format does not change.
- **No Icon size menu or Ctrl+wheel:** resizing the box is the control.
- **While a resize is in progress** the existing bitmaps are scaled to the new size. When the resize ends
  (`WM_EXITSIZEMOVE`), icons at the new pixel size are requested from the existing worker (the cache key already
  includes px), so they end sharp, never stretched.
- **Tooltip behaviour:** it appears after the system hover delay over an item and shows the item's
  display name (the same text the label showed). It hides on leave, on a press or drag start, and on
  scroll. Missing items show the name followed by " (not found)".

## Unchanged
Hover highlight, dimming of missing items, insert marker while dragging, empty-container hint,
open/menus/drag behaviour, wheel scrolling.

## Approaches considered
- **Standard Windows tooltip (chosen):** native look, light/dark aware, near-zero cost.
- **Custom glass tooltip:** matches the containers but needs its own popup window, drawing and fade, which is about 3×
  the work. It belongs with the Phase 3 theme engine.
- **Name shown in the title bar on hover:** cheap, but the title keeps changing as you move the mouse. Dropped.

## Non-goals
Custom PNG/ICO icons, a manual icon-size setting, label modes (icon with label, wrapping, colour), settings window.

## Done when
- Unit tests: icon size from body height (181.6 DIP → 28; rounding to multiples of 4; clamping at 24 and 128);
  columns for a width (320.8 DIP at icon 28 → cell 36.4 → 8 columns); at least 1 column.
- Manual: today's box shows 5 rows of 28-DIP icons; a taller box gives bigger icons and stays sharp after
  the resize ends; the tooltip shows the full name; idle CPU still 0; no new network endpoints.
- The installed startup copy (`%LOCALAPPDATA%\Programs\GlassGrid`) is updated with the new build.

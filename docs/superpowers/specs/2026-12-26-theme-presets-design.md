# Theme presets from the right-click menu — design

Phase 3, slice 2. Approved by the user on 2026-12-26 ("go ahead").

## Intent
The user wants to change how each box looks without a settings window. Today every box is drawn
with one hard-coded dark style (`GlassStyle::frosted_dark`). This slice adds the master prompt's
preset themes, chosen per box from the right-click menu.

## Approaches (the user picked A)
- **A. Presets from the right-click menu.** Fast to deliver, shows results on the desktop at once,
  and adds the per-box theme field that later slices build on. *Picked.*
- B. Settings window with sliders and live preview first. Most flexible, slowest, and shows nothing
  new on the desktop until it's done.
- C. Animations first. Doesn't change how the boxes look.

## What gets built
- Container menu: `Rename…`, `Theme ▸`, `Delete container`, separator, `New container`.
- The `Theme ▸` submenu lists 9 presets in this order: Obsidian Glass, Frosted Clear, Amber Glass,
  Midnight Blue, Graphite, Arctic White, Smoky Glass, Crimson Glass, Minimal Transparent. The box's
  current theme is ticked. After a separator: `Apply to all containers`, which gives every box the
  theme of the box that was right-clicked.
- **Live preview:** while the pointer or keyboard highlight is on a theme, the right-clicked box is
  drawn with that theme. Escape or clicking away restores it; clicking a theme keeps it and saves.
- Each theme sets tint, border, highlight, title-text colour, corner radius, shadow strength and
  whether the wallpaper blur is drawn. Minimal Transparent has no blur and only a faint tint.
  Light themes (Arctic White, Frosted Clear) use dark title text.
- **Obsidian Glass** is exactly today's look (`frosted_dark` values). It's the default for
  existing boxes, new boxes, and any box whose saved theme is missing or unknown.
- The layout file gains `"theme": "<kebab-case id>"` per container. Old files load unchanged.
  An unknown id loads as Obsidian Glass with a warning, never dropping the box.

## Non-goals (later slices)
- "Custom" theme, the settings window, per-property sliders.
- Saving, renaming, exporting or importing user themes.
- Animations.

## Constraints
- Blur stays honest (master prompt §8): a theme with blur off draws no wallpaper image; no theme
  claims blur when the wallpaper blur is unavailable.
- Performance targets unchanged: no extra idle work; preview redraws only on highlight changes.
- No borrow of `App.config` held across Win32 calls.

## Left to the builder
- Exact colour values of the 8 new presets (Claude's call: designed from their names, shown to the
  user as screenshots afterwards).
- How the highlight reaches the renderer (Claude's call: `WM_MENUSELECT` on the menu owner, which
  needs `TPM_NONOTIFY` dropped for this menu).

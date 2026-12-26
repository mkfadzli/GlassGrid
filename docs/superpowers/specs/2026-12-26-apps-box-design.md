# Apps box: every app shortcut in one desktop-like box — design

Phase 3/4 feature, requested by the user on 2026-12-26. Status: for the user's approval (builder check done; answers folded in).

## Intent
The user wants a dedicated home for application shortcuts. All app shortcuts on the desktop, now and
whenever a new program is installed, end up inside one large, resizable box. Files and folders stay
loose on the desktop. The box should look and behave like the native Windows desktop: icons with names
underneath, 42 px icons, and the usual drag, drop, copy and paste. The user's 7 existing group boxes
stay as they are.

Why GlassGrid has to move files: Windows has no supported way to hide single desktop icons, and the
desktop's sort and auto-arrange would move icons out from under an overlay. The only reliable way to
keep a shortcut off the desktop is to move the `.lnk` file into a folder the box shows. The user
confirmed this ("yes, move them into the Apps box").

## Decisions the user made
- App shortcuts are **moved** off the desktop into the Apps box's folder, at startup and whenever a new
  one appears.
- **Names under icons**, like the desktop. The 7 group boxes stay icons-only with name tooltips.
- Shortcuts on the shared Public Desktop are **copied** into the Apps box, not moved: other accounts on
  this PC (`i7-Claude`, `rdptest`, sandbox accounts) keep them, and no permission change or admin step
  is needed. The originals stay on the desktop too. (The user first chose a one-time permission grant,
  then chose copying once the other accounts came up.)
- The Apps folder lives **inside OneDrive** so the shortcuts stay backed up. The user doesn't use this
  OneDrive desktop on another PC.
- **Draw the box ourselves** in GlassGrid's glass style (not an embedded Explorer view).
- Icon size **42 px**.
- Existing containers are kept.

## Approaches (the user picked A)
- **A. Custom-drawn folder box.** GlassGrid draws the folder's contents and implements selection, drag
  and drop, clipboard and rename with Windows' own file-operation and shell APIs. Matches the other
  boxes, stays light (current private memory ≈ 19 MB). More code. *Picked.*
- B. Embed an Explorer view (IExplorerBrowser). Native behaviour for free, but opaque background (no
  glass, doesn't match the boxes) and roughly 30–60 MB more memory, breaking the 50 MB target.
- Overlay over real desktop icons: rejected, the desktop's arrange/sort moves icons out from under it.

## What gets built

### The Apps box
- One special container of kind **folder**, titled "Apps", backed by `%OneDrive%\Apps Shortcuts`
  (`C:\Users\mkfad\OneDrive\Apps Shortcuts`; user chose "inside OneDrive", folder name is Claude's call).
  If OneDrive isn't set up, fall back to `%APPDATA%\GlassGrid\Shortcuts`.
- **One-time migration:** the 28 shortcuts in `%APPDATA%\GlassGrid\Shortcuts` (used by the group boxes)
  are moved into the Apps folder and every group item pointing to them is updated in the same step, so
  the Apps box shows all of them from the start and no group link breaks. Logged in `moves.csv`.
- Only one Apps box. It can be moved and resized like any box. "Delete container" on it removes the box
  only; the folder and its files are never deleted.
- Created automatically on first run of this version, placed where it fits the work area (Claude's
  call: left of the user's group boxes), sized for about 8 × 5 icons.

### What counts as an app shortcut (moved automatically)
- A `.lnk` whose target is a program: `.exe`, `.com`, `.bat`, `.cmd`, `.msc`, `.cpl`; or a `.lnk` with no
  file target that launches a packaged/Store app (has an AppUserModelID or a `shell:AppsFolder` target).
- A `.url` whose URL scheme is not `http`, `https`, `file` or `ftp` (game launchers: `steam://`,
  `com.epicgames.launcher://`, …).
- `.appref-ms` (ClickOnce).
- **Not moved:** shortcuts to folders, documents and web pages; real files and folders; anything else.
- Unreadable shortcut → not moved, logged once.

### Moving
- Sources: the user's desktop folder (`FOLDERID_Desktop`, currently `C:\Users\mkfad\OneDrive\Desktop`)
  and the Public Desktop (`FOLDERID_PublicDesktop`).
- When: one sweep at startup, then event-driven (directory change notifications on a worker thread; no
  polling, no idle CPU). A new file is moved once it has been unchanged for 2 s (installers write and
  then modify shortcuts).
- How: `IFileOperation` move, same as Explorer. From the **Public Desktop: copy** instead of move; a
  copied file is remembered (name + source) so it isn't copied again.
- **Same name already in the Apps folder** (apps recreate their shortcut on every update): if it opens
  the same program, the new file replaces the old one in place (same position, group links keep
  working) and the old copy goes to the Recycle Bin. If it opens a different program, it's kept as
  Windows' standard "Name (2).lnk". (Claude's call, told to the user.)
- **OneDrive:** cloud-only placeholder files are skipped until they're local; a shortcut is only moved
  if its program exists on this PC.
- **Exceptions:** a shortcut the user drags or cuts *out of* the Apps box to the desktop is remembered
  (by file name, in the layout) and never moved back. Dragging it into the Apps box again removes the
  exception.
- **Record and undo:** every automatic move is appended to `%LOCALAPPDATA%\GlassGrid\logs\moves.csv`
  (time, from, to). Tray menu **"Put app shortcuts back on the desktop"** moves every file listed there
  that is still in the folder back to where it came from and turns automatic moving off. Tray toggle
  **"Move new app shortcuts into Apps"** (on by default).
- "Put back" never touches the Public Desktop originals; copies made from it are moved to the Recycle
  Bin instead.

### Look (native desktop feel)
- Icon **42 px on screen at the user's 125 % scaling**, stored as 33.6 DIP so it scales with DPI like the
  desktop (34 px at 100 %, 50 px at 150 %). Fixed: box height does not change it.
- Cell like the desktop's: about 76 × 70 DIP at this size (Claude's call; tuned against screenshots of
  the real desktop). Name below the icon, centred, up to 2 lines, ellipsis after; the full name in the
  tooltip. Selected item shows its full name.
- Text uses the box theme's text colour with the desktop's soft shadow under light text.
- Hover: faint highlight; selected: the desktop's translucent blue highlight, dimmer when the box isn't
  active.
- Order: the user's own order, saved in the layout (dragging within the box reorders). New items are
  added at the end. Files that appear in the folder by other means are appended; removed files drop out.
- Vertical scrolling when the items don't fit (mouse wheel, as today).
- The box takes the user's theme like any other box (default Obsidian Glass).

### Behaviour (native)
- Click selects; Ctrl+click toggles; Shift+click selects a range; dragging on empty space draws a
  selection rectangle. Click on empty space clears the selection.
- Double-click or Enter opens (shell default verb). Never opens anything on drop.
- Right-click an item → the **real Windows context menu** for the selection (`IContextMenu`: Open, Run
  as administrator, Open file location, Pin to Start, Cut, Copy, Delete, Rename, Properties, …).
  Right-click empty space → GlassGrid's container menu (Rename, Theme, New container, …) plus Paste.
- Keyboard (box must be active): Ctrl+C / Ctrl+X / Ctrl+V, Delete (to Recycle Bin, with Windows'
  confirmation), F2 rename in place, Ctrl+A, arrow keys move the selection, Enter opens.
- Drag out of the box: standard shell data object; dropping on the desktop moves the file there (and
  adds an exception, see above); dropping on Explorer follows Explorer's rules (same drive = move,
  Ctrl = copy, Shift = move).
- Drop into the box from Explorer or the desktop: same drive = move, other drive = copy, modifiers as in
  Explorer. Any file type may be dropped (it's a folder); only app shortcuts are moved automatically.
- Drop from the Apps box onto a group box: adds a link (as today), never moves the file.
- Clicking the Apps box activates it (keyboard focus) while it stays at desktop level (z-order bottom),
  like the desktop itself. The group boxes stay non-activating.

### Keeping group boxes working
- Rename/move done by GlassGrid on a file in the folder updates every group item pointing to it.
- Delete through GlassGrid: the confirmation names the groups that also show it; those items then show
  dimmed (as for any missing target).

## Non-goals
- More than one folder box, or choosing its folder (later).
- Sort-by menus, view modes, grouping inside the Apps box.
- Moving non-app files or folders automatically.
- Syncing group links when files are renamed outside GlassGrid (they go dim, as today).

## Constraints
- No admin rights at all; no permission changes.
- Never delete user files automatically; every automatic move is logged and reversible.
- Idle CPU stays ≈ 0 (change notifications only); private memory < 50 MB.
- Never hold an `App.config` borrow across Win32/shell calls (shell menus and file operations pump
  messages).
- Old layouts load unchanged; the new container kind and fields are optional.
- Tests use scratch folders (`GG_DATA_DIR` and fake desktop folders), never the user's desktop.

## Suggested slicing (left to the builder to refine)
1. Folder container: show the folder with names under 42 px icons, order, scroll, open, tooltip.
2. Automatic moving: classifier, sweep + watcher, Public Desktop copies, same-name replace, exceptions,
   moves log, put-back, tray toggle, one-time migration of the 28 shortcuts.
3. Native interaction: selection, shell context menu, keyboard, clipboard, drag out/in, rename, delete,
   group link updates.

## Left to the builder
- Exact cell metrics and highlight colours (match the real desktop by screenshot).
- Watcher implementation details (thread, debounce structure).
- How the Apps box is identified in the layout (a `kind` field is the obvious choice).

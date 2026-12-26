# GlassGrid Phase 2 — Core Functionality Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Containers become real and persistent. You can create, rename and delete them. You drag shortcuts, files and folders into them from the desktop or File Explorer. Items show their real icons, open on double-click, and the whole layout survives restarts.

**Architecture:** Pure logic goes in `gg-core`, unit-tested: item grid layout, config schema with lenient validation, atomic save, backups, and the icon-cache file format. `gg-win` keeps one UI thread. It gains an OLE drop target per container, one background icon worker thread (a COM STA that blocks when idle), item drawing in Direct2D, and an in-process drag for moving items between containers. `App` holds a `gg_core::Config` as the single source of truth. Each change triggers a one-shot debounced save.

**Tech Stack:** Rust 1.99 stable (MSVC), `windows`/`windows-core`/`windows-numerics` 0.101 (`#[implement]` comes from windows-core's default `proc-macros` feature), `log`, `serde` (derive) and `serde_json` in gg-core.

**Spec:** `docs/superpowers/specs/2026-12-26-glassgrid-design.md` §5.7–5.10 (+ master prompt §5, §6, §16). Phase 1 results: `docs/benchmarks.md`.

## Global Constraints

- Dependencies: `windows`, `windows-core`, `windows-numerics`, `log`, `serde` (with `derive`), `serde_json`. Nothing else.
- **GlassGrid never writes, moves, renames or deletes a user's file in Phase 2.** Items are references only. Managed storage, "tidy desktop" and the operation journal come in Phase 5. GlassGrid writes only to these places:
  - `%APPDATA%\GlassGrid\` (config, backups)
  - `%LOCALAPPDATA%\GlassGrid\` (logs, icon cache)
  - `HKCU\…\Run\GlassGrid`
  - portable mode: `.\data\` next to the exe when `portable.flag` exists there.
- Drag-and-drop never answers `DROPEFFECT_MOVE`; it answers LINK, else COPY, else NONE. Dropping never launches anything.
- Items launch only on an explicit action: double-click, or the menu's Open / Run as administrator. `runas` is used only from its menu item.
- Idle means no periodic timers. One-shot timers (save debounce 500 ms, the existing resurface timers) are fine. The worker thread blocks on a channel.
- Config `schema_version` = 1. A file with a newer version is never overwritten: run in memory with saving disabled, and tell the user.
- CLI flags (`--host`, `--blur`, `--renderer`) override saved prefs for that session only. `--containers=N` is **demo mode**: N empty containers, no config read or write (keeps `benchmarks/measure.ps1` reproducible).
- Every `unsafe` has a `// SAFETY:` comment. Source files stay under 800 lines (split `container.rs` as the tasks say). `cargo fmt`; `cargo clippy --workspace --release -- -D warnings` clean.
- Item cell: 80×90 DIP, icon 48 DIP, label up to 2 lines with ellipsis. All gg-core geometry is in physical pixels.

## Review Focus

1. **A desktop icon dragged onto a container stays exactly where it was:** not moved, not deleted. Explorer deletes the source after an "unoptimized move", so answering MOVE would lose the file. Test: `drop_effect_*` in Task 1, plus the manual check in Task 4.
2. **Config truncated, garbage, or from a newer version:** the app still starts. A bad file is kept as `config.corrupt-<t>.json`, the newest valid backup is used, and a newer-version file is left untouched. Tests: `load_*` in Task 2.
3. **Shortcut target deleted or drive unplugged:** the item shows dimmed, Open shows a readable error, and nothing crashes. Manual check in Task 6 (the `missing` flag comes from the icon worker in Task 5).
4. **200 items in one container:** scrolling reaches every item, startup stays under 1 s (icons arrive after the first frame, placeholders before). Tests: `content_height_*`, `max_scroll_*` in Task 1; benchmark in Task 7.
5. **The launched app comes to the front** even though GlassGrid never activates: call `AllowSetForegroundWindow(ASFW_ANY)` before `ShellExecuteExW`. Manual check in Task 6.

Non-goals (later phases): undo, managed storage, drag from a container out to Explorer, the Shift+right-click native shell menu, keyboard navigation, per-item custom icons and labels in the UI, multi-monitor/DPI re-layout.

---

### Task 1: gg-core — item model, grid layout, drop choice

**Files:**
- Create: `crates/gg-core/src/items.rs`, `crates/gg-core/src/layout.rs`
- Modify: `crates/gg-core/src/lib.rs`, `crates/gg-core/Cargo.toml` (serde, serde_json), `crates/gg-core/src/geom.rs` (`Rect`: `Serialize, Deserialize`), `crates/gg-core/src/blur.rs` (`BlurKind`: serde, `rename_all = "lowercase"`)

**Interfaces — Produces:**
- `#[serde(tag = "kind", content = "value", rename_all = "lowercase")] pub enum ItemTarget { Path(String), Shell(String) }`. `Shell` is a shell parsing name, e.g. `shell:AppsFolder\<AUMID>`.
- `pub struct ItemRef { pub id: u64, pub target: ItemTarget, pub label: Option<String> }` (serde, Clone, PartialEq, Debug)
- `pub enum DropChoice { Link, Copy, None }`; `pub fn choose_drop_effect(allows_link: bool, allows_copy: bool) -> DropChoice`
- `pub fn add_targets(existing: &[ItemRef], new: Vec<ItemTarget>, at: usize, alloc: impl FnMut() -> u64) -> (Vec<ItemRef>, usize)`:
  - returns the new list plus the number added
  - skips targets already present (Path compared case-insensitively, Shell exactly)
  - keeps drop order; `at` is clamped to `len`
- `pub fn runas_eligible(resolved_target: &str) -> bool`: extension in {exe, bat, cmd, msc}, case-insensitive
- `pub fn fnv1a64(bytes: &[u8]) -> u64`
- `pub struct ItemGrid { pub area: Rect, pub cell_w: i32, pub cell_h: i32, pub cols: u32 }` with:
  - `new(area, cell_w, cell_h)`: `cols = max(1, area.w / cell_w)`
  - `cell_rect(&self, index: usize, scroll: i32) -> Rect`: reading order, top-left of `area`, `y -= scroll`
  - `content_height(&self, n: usize) -> i32`: `ceil(n/cols) * cell_h`
  - `max_scroll(&self, n) -> i32`: `max(0, content_height - area.h)`
  - `hit(&self, n, x, y, scroll) -> Option<usize>`: `None` outside `area` or at index ≥ n
  - `insert_index(&self, n, x, y, scroll) -> usize`: left half of cell i → i, right half → i+1; past the last item → n; result ≤ n
- `pub fn move_within<T: Clone>(items: &[T], from: usize, to: usize) -> Vec<T>`: `to` is an insert index in the original numbering (as `insert_index` gives it)

- [ ] **Step 1: Write the failing tests** (in each module's `#[cfg(test)]`):
  - `drop_effect_prefers_link` (`(true,true) → Link`)
  - `drop_effect_copy_when_no_link` (`(false,true) → Copy`)
  - `drop_effect_never_move` (`(false,false) → None`)
  - `add_targets_dedupes_paths_case_insensitively` (existing `C:\A.lnk`, new `[c:\a.LNK, C:\B.lnk]` → added 1)
  - `add_targets_inserts_at_index_in_order` (existing [x,y], new [a,b] at 1 → [x,a,b,y])
  - `add_targets_clamps_index`
  - `runas_eligible_exe_only` (`C:\x\app.EXE` true, `doc.pdf` false, `noext` false)
  - `fnv_vectors` (`fnv1a64(b"") == 0xcbf29ce484222325`, `fnv1a64(b"a") == 0xaf63dc4c8601ec8c`)
  - `grid_cols_from_width` (area w 330, cell 80 → 4; w 50 → 1)
  - `cell_rect_reading_order_and_scroll` (area at (10,40); cols 4; index 5 → x 10+80, y 40+90; scroll 30 → y 40+90−30)
  - `content_height_rounds_up_rows` (n 0 → 0; n 5, cols 4 → 180)
  - `max_scroll_zero_when_fits`, `max_scroll_200_items` (area h 360, cols 4 → 50 rows·90 − 360 = 4140)
  - `hit_outside_or_past_end_is_none`
  - `insert_index_halves` (left half of cell 2 → 2, right half → 3, below last row → n)
  - `move_within_forward` ([a,b,c,d], 0→3 → [b,c,a,d])
  - `move_within_backward` (3→0 → [d,a,b,c])
  - `move_within_noop` (1→1 and 1→2 unchanged)
  - `item_target_json_shape` (`Path("C:\\a")` serializes to `{"kind":"path","value":"C:\\a"}`)
- [ ] **Step 2:** `cargo test -p gg-core` → FAIL (unresolved items).
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p gg-core` → all pass (14 old + new).
- [ ] **Step 5:** Commit `feat(core): item model, grid layout, drop-effect choice`.

### Task 2: gg-core — config schema, lenient validation, atomic save, backups

**Files:**
- Create: `crates/gg-core/src/config.rs`, `crates/gg-core/src/store.rs`
- Modify: `crates/gg-core/src/lib.rs`

**Interfaces — Consumes:** `Rect`, `BlurKind`, `ItemRef` (Task 1). **Produces:**
- `pub const SCHEMA_VERSION: u32 = 1;`
- `pub enum HostMode { Standard, Attached }`, `pub enum RendererMode { Software, Gpu }` (serde lowercase)
- `pub struct Prefs { pub host: HostMode, pub blur: BlurKind, pub renderer: RendererMode }`: Default = Standard / Wallpaper / Software
- `pub struct ContainerCfg { pub id: u64, pub title: String, pub rect: Rect, pub items: Vec<ItemRef> }`
- `pub struct Config { pub schema_version: u32, pub next_id: u64, pub prefs: Prefs, pub containers: Vec<ContainerCfg> }` with:
  - `alloc_id(&mut self) -> u64`
  - `container(&self, id) -> Option<&ContainerCfg>`
  - `container_mut(&mut self, id) -> Option<&mut ContainerCfg>`
- `pub enum ConfigError { Parse(String), FutureVersion(u32) }`
- `pub fn parse_config(text: &str, min_size: (i32, i32)) -> Result<(Config, Vec<String>), ConfigError>`: parse to `serde_json::Value` first, then read field by field:
  - a malformed container or item is dropped with a warning; the rest loads
  - an unknown pref value → default plus a warning
  - `rect.w`/`h` are raised to `min_size`
  - an empty title → `"Untitled"`; titles are cut to 64 chars on a char boundary
  - items with an empty `value` are dropped
  - duplicate container or item ids are re-assigned
  - `next_id` > every id
  - missing `schema_version` → treated as 1 with a warning
  - `schema_version > SCHEMA_VERSION` → `FutureVersion`
- `pub fn to_json(c: &Config) -> String` (pretty)
- `pub fn backups_to_keep(stamps: &[u64], now: u64) -> Vec<u64>`: unix seconds; keep the 10 newest, plus the newest of each UTC day (`t / 86400`) for days within 7 days of `now`
- `pub fn save_atomic(path: &Path, bytes: &[u8]) -> io::Result<()>`: write `<name>.tmp` beside it, `sync_all`, then `std::fs::rename` over the target
- `pub fn backup_now(config: &Path, dir: &Path, now: u64) -> io::Result<Option<PathBuf>>`:
  - copies to `dir/config-<now>.json` when `config` exists
  - then deletes only files named `config-<digits>.json` that are not in `backups_to_keep`
- `pub enum Loaded { Fresh, Ok(Config, Vec<String>), Recovered { config: Config, from: PathBuf, warnings: Vec<String> }, FutureVersion(u32) }`
- `pub fn load(config: &Path, backups: &Path, min_size: (i32, i32), now: u64) -> Loaded`:
  - missing file → `Fresh`
  - parse error → rename the file to `config.corrupt-<now>.json` (never delete), then try backups newest-first → `Recovered`, or `Fresh` if none parse
  - newer version → `FutureVersion`, file untouched

- [ ] **Step 1: Write the failing tests.** Store tests use a unique dir `std::env::temp_dir().join(format!("gg-{name}-{}", std::process::id()))`, removed at the end.
  - `roundtrip_preserves_everything`
  - `future_version_is_rejected` (`schema_version: 2` → `FutureVersion(2)`)
  - `garbage_is_parse_error`
  - `bad_item_dropped_rest_kept` (kind "zzz" plus one valid → 1 item, 1 warning)
  - `bad_container_dropped` (no rect)
  - `small_rect_raised_to_min`
  - `duplicate_ids_reassigned` (two containers with id 1 → unique ids, `next_id` > all)
  - `empty_title_becomes_untitled`
  - `long_title_truncated_to_64_chars` (multibyte input, result is valid UTF-8 of 64 chars)
  - `empty_item_value_dropped`
  - `missing_schema_version_is_v1_with_warning`
  - `unknown_pref_uses_default_with_warning`
  - `keeps_ten_newest`
  - `keeps_one_per_day_for_week`
  - `drops_old_beyond_policy`
  - `save_atomic_replaces_and_leaves_no_tmp`
  - `backup_prunes_to_policy`
  - `backup_ignores_foreign_files`
  - `load_missing_is_fresh`
  - `load_corrupt_renames_and_recovers_from_backup`
  - `load_corrupt_without_backup_is_fresh_and_keeps_copy`
  - `load_future_version_leaves_file_untouched` (bytes identical after)
- [ ] **Step 2:** `cargo test -p gg-core` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p gg-core` → all pass.
- [ ] **Step 5:** Commit `feat(core): versioned config with lenient validation, atomic save, backups`.

### Task 3: gg-win — persistence and multiple containers

**Files:**
- Create: `crates/gg-win/src/store.rs` (paths, portable mode, load/save glue, debounce), `crates/gg-win/src/menu.rs` (container menu), `crates/gg-win/src/dialog.rs` (rename dialog)
- Modify: `app.rs` (`App.config: RefCell<Config>`, `read_only: Cell<bool>`, `demo: bool`; `default_rects` used only in demo mode), `container.rs` (`ContainerSpec` keeps runtime state only: `id`, `hwnd`, `created_as`, `scroll`; title and rect come from config), `tray.rs` (add "New container"; `notify(hwnd, title, text)` balloon via `NIF_INFO`)

**Interfaces — Consumes:** Task 2 `load`, `backup_now`, `save_atomic`, `to_json`, `Config`. **Produces:**
- `store::paths() -> Paths { config: PathBuf, backups: PathBuf, icon_cache: PathBuf }`
- `App::mark_dirty(&self)`: one-shot `SetTimer(main, TIMER_SAVE, 500)`; on fire, save unless `read_only` or `demo`; also saves on exit
- `App::new_container(&self) -> Option<u64>`: 4×2 cells, cascaded 32 px per existing container from the primary work-area top-left
- `App::delete_container(&self, id: u64)`
- `App::rename_container(&self, id: u64, title: String)`
- `container::find_hwnd(a, id)`, `container::id_of(hwnd)`

Behaviour:
- **Startup:** `backup_now`, then `load`.
  - `Fresh` → one container titled "Apps".
  - `Recovered` → balloon "Your layout file was damaged; restored the backup from <date>."
  - `FutureVersion` → defaults in memory, `read_only`, balloon "This layout was saved by a newer GlassGrid; changes won't be saved."
- **Moving or resizing:** updates `ContainerCfg.rect` (in `remember_rect`), then `mark_dirty`.
- **Right-click** on the title or empty content opens a menu: Rename…, Delete container, separator, New container.
- **Rename…** opens a small activated top-level dialog (EDIT + OK/Cancel; Enter = OK, Esc = Cancel; max 64 chars).
- **Delete:** if it has items, confirm with `MessageBoxW` "Delete '<title>'? The N items stay where they are; only the container is removed."
- The tray menu gets "New container".

- [ ] **Step 1:** Implement. Log the outcome of `load`.
- [ ] **Step 2:** `cargo build -p gg-win --release` and clippy → clean.
- [ ] **Step 3, manual checks** (expected results in brackets):
  - Launch with no config [one "Apps" container; `config.json` written within 1 s].
  - Create 2 containers, rename one, move/resize, kill the process with `Stop-Process -Force` 1 s after the last change, relaunch [same titles and rects].
  - Delete a container, relaunch [it stays gone].
  - Write garbage into `config.json`, relaunch [balloon; layout from backup; `config.corrupt-*.json` exists].
  - Set `schema_version` to 9, change a rect, quit [file byte-identical].
  - `--containers=3` [no config files touched (timestamps)].
- [ ] **Step 4:** Commit `feat(win): persistent multiple containers with create, rename, delete`.

### Task 4: gg-win — drop target and item display

**Files:**
- Create: `crates/gg-win/src/dnd.rs` (`#[implement(IDropTarget)]` struct holding only the container `HWND` as `isize`; the App is looked up through the thread-local `app()`), `crates/gg-win/src/items.rs` (display names, add, remove), `crates/gg-win/src/render/items.rs` (item cells)
- Modify: `app.rs` (`OleInitialize` instead of `CoInitializeEx` on the UI thread), `container.rs` (`RegisterDragDrop` after create, `RevokeDragDrop` in `WM_DESTROY`; `CS_DBLCLKS`; content area hit-tests `HTCLIENT`), `render/glass.rs` (stop drawing the Phase 1 hint text when items exist), `crates/gg-win/Cargo.toml` (add `Win32_System_Ole`, `Win32_System_SystemServices`, `Win32_System_Memory`, `Win32_UI_Shell_Common`, `Win32_Storage_FileSystem` as needed)

**Interfaces — Consumes:** `choose_drop_effect`, `add_targets`, `ItemGrid` (Task 1); `mark_dirty` (Task 3). **Produces:**
- `items::targets_from_data_object(&IDataObject) -> Vec<ItemTarget>`: HDROP paths → `Path`; else `CFSTR_SHELLIDLIST` items → `Shell(parsing name)` via `SHCreateItemFromIDList` + `GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)`
- `items::display_name(&ItemTarget) -> String`: `IShellItem::GetDisplayName(SIGDN_NORMALDISPLAY)`, cached in a `RefCell<HashMap<u64, String>>` by item id; falls back to the file stem
- `items::item_grid(hwnd) -> ItemGrid`: content area = glass rect minus title and padding, cell 80×90 DIP scaled
- `render::items::draw(dc, grid, items, scroll, state: &DrawState)`, where `DrawState { hover: Option<usize>, insert_marker: Option<usize>, icons: &dyn Fn(u64) -> Option<ID2D1Bitmap1>, missing: &dyn Fn(u64) -> bool }`:
  - icons are placeholder rounded squares until Task 5
  - labels use DirectWrite word wrap, 2 lines, `DWRITE_TRIMMING_GRANULARITY_CHARACTER` with an ellipsis sign
  - missing items draw at 45% opacity

Behaviour:
- `DragEnter`/`DragOver` set `*pdweffect` from `choose_drop_effect` and show the insertion marker at `insert_index`.
- `Drop` adds through `add_targets` at the marker index, then `mark_dirty`. It never opens anything.
- `DragLeave` clears the marker.

- [ ] **Step 1:** Implement.
- [ ] **Step 2:** Build and clippy → clean.
- [ ] **Step 3, manual checks.** Use a scratch folder of test files opened in File Explorer, not the user's desktop items:
  - Drag 3 files and a folder into a container [4 items in drop order; originals still in the folder; log shows effect=Link].
  - Drag the same file again [not duplicated].
  - Drag an app from Start ▸ All apps [Shell item appears with its name].
  - Relaunch [items persist].
- [ ] **Step 4:** Commit `feat(win): drag-and-drop items into containers (references only)`.

### Task 5: Icons — worker thread, memory and disk cache

**Files:**
- Create: `crates/gg-core/src/icon_cache.rs`, `crates/gg-win/src/icons.rs`
- Modify: `crates/gg-core/src/lib.rs`, `container.rs`/`render/items.rs` (use real bitmaps), `app.rs` (`WM_APP_ICONS_READY`; drop GPU bitmaps on device loss and re-request)

**Interfaces — Produces (gg-core):**
- `pub fn cache_key(target: &str, mtime: u64, size: u64, px: u32) -> u64` (fnv1a64 over `target|mtime|size|px`)
- `pub fn encode(w: u32, h: u32, bgra: &[u8]) -> Vec<u8>` (magic `GGI1`, LE u32 w, h, then premultiplied BGRA)
- `pub fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)>`: rejects bad magic, w or h of 0 or > 512, length ≠ 12 + w·h·4

**Interfaces — Produces (gg-win):**
- `icons::Icons::start(main: HWND, cache_dir: PathBuf) -> Icons`: one `std::thread` with `CoInitializeEx(APARTMENTTHREADED)`, fed by a `std::sync::mpsc` channel
- `Icons::request(&self, item_id: u64, target: ItemTarget, px: u32)`
- `Icons::take_ready(&self) -> Vec<IconResult { item_id, px, w, h, bgra: Vec<u8>, missing: bool }>`, drained on `WM_APP_ICONS_READY`

Worker steps:
1. `Path` targets: if the path doesn't exist → `missing = true`; otherwise stat for mtime and size.
2. Try the disk cache `cache_dir/<key:016x>.ggi`.
3. If not cached: `SHCreateItemFromParsingName` → `IShellItemImageFactory::GetImage(px, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK)`, then copy the HBITMAP bits (`GetDIBits` 32-bit top-down, premultiply if needed) and write the cache file, ignoring write errors.
4. Post the result.

The UI thread creates an `ID2D1Bitmap1` per (item, px) in `HashMap<(u64, u32), ID2D1Bitmap1>` and invalidates the owning container. Requests go out when an item is first drawn, or when the DPI changes.

- [ ] **Step 1: Write the failing tests:** `icon_roundtrip`, `decode_rejects_bad_magic`, `decode_rejects_truncated`, `decode_rejects_oversize`, `cache_key_changes_with_mtime_and_px`.
- [ ] **Step 2:** `cargo test -p gg-core` → FAIL.
- [ ] **Step 3:** Implement the core module, then the worker and drawing.
- [ ] **Step 4:** `cargo test -p gg-core` → pass; build and clippy → clean.
- [ ] **Step 5, manual checks:**
  - Real icons for .lnk, .url, .exe, folder, .pdf, Store app.
  - Second launch reads from `cache\icons` (log: hits count).
  - Delete a test file while running, then relaunch [item dimmed].
  - Idle 60 s after icons load [`CpuMsDuringIdle` 0].
- [ ] **Step 6:** Commit `feat: shell icons via background worker with disk cache`.

### Task 6: Item interaction — open, menu, reorder and move, scroll

**Files:**
- Create: `crates/gg-win/src/launch.rs` (open, runas, open location, properties), `crates/gg-win/src/drag.rs` (in-process item drag)
- Modify: `container.rs` (route mouse messages to `items`/`drag`; hover via `TrackMouseEvent(TME_LEAVE)`; `WM_MOUSEWHEEL` → scroll with `clamp_scroll`), `menu.rs` (item menu)

**Interfaces — Consumes:** `ItemGrid::hit`, `insert_index`, `max_scroll`, `move_within`, `runas_eligible` (Task 1); `Icons` missing flags (Task 5). **Produces:**
- `launch::open(&ItemTarget, runas: bool) -> windows::core::Result<()>`: `AllowSetForegroundWindow(ASFW_ANY)`, then `ShellExecuteExW` (verb null or `runas`, `SEE_MASK_INVOKEIDLIST` for Shell targets)
- `launch::open_location(path)` via `SHParseDisplayName` + `SHOpenFolderAndSelectItems`
- `launch::properties(path)` via `SHObjectProperties(SHOP_FILEPATH)`
- `drag::begin(hwnd, item_index, start_pt)`, `drag::on_move(pt)`, `drag::finish(pt, ctrl: bool)`, `drag::cancel()`

Behaviour:
- **Double-click on an item:** open. On failure, a balloon "Couldn't open '<name>': <message>".
- **Item right-click menu:**
  - Open
  - Run as administrator (only when `runas_eligible` of the path, or of the .lnk target resolved via `IShellLinkW::GetPath`)
  - Open file location (Path only)
  - Properties (Path only)
  - separator, then Remove from container (reference only, no confirmation)
- **Left-drag on an item beyond `SM_CXDRAG`/`SM_CYDRAG`:** `SetCapture`. The container under the cursor (`WindowFromPoint`, class `GlassGridContainer`) shows the insert marker.
- **Release:** same container → `move_within`; another container → move the reference (Ctrl: copy the reference, deduped via `add_targets`); outside any container → no change.
- **Cancel the drag:** Esc (polled with `GetAsyncKeyState` during moves) or `WM_CAPTURECHANGED`.
- Every model change → `mark_dirty`.

- [ ] **Step 1:** Implement.
- [ ] **Step 2:** Build and clippy → clean.
- [ ] **Step 3, manual checks:**
  - Double-click a .lnk [app opens in front; GlassGrid still never takes focus].
  - Open a dimmed item [balloon, no crash].
  - Run as administrator on an .exe [UAC prompt]. On a .pdf [item absent from the menu].
  - Open file location [Explorer opens with the file selected].
  - Properties [the dialog opens].
  - Reorder within a container. Move an item to another container; Ctrl-move [copied]. Drop on the desktop [no change]. Relaunch [order persists].
  - 200 items (drop 200 scratch files) [wheel reaches the last row].
- [ ] **Step 4:** Commit `feat(win): open items, item menu, reorder/move between containers, scrolling`.

### Task 7: Measurements and docs

**Files:**
- Modify: `benchmarks/measure.ps1` (`-ConfigFixture <path>`: copy the fixture to a temp `%APPDATA%` override via `GG_DATA_DIR` before launch; `store::paths` honours `GG_DATA_DIR`), `docs/benchmarks.md`, `docs/TRACKER.md`, `README.md`
- Create: `benchmarks/fixtures/phase2-8x25.json` (8 containers × 25 items pointing at `C:\Windows\System32\*.exe` and `*.msc`)

- [ ] **Step 1:** Run `measure.ps1` in demo mode (compare to Phase 1: 211 ms / 0 ms / 11.8 MB) and with the fixture: first run (cold icon cache) and second run (warm).
  Expected: startup < 1 s to first frame, idle CPU 0 ms over 60 s once icons have loaded, private memory < 50 MB, 0 network endpoints.
- [ ] **Step 2:** Write the numbers and method into `docs/benchmarks.md`. Update `TRACKER.md`: Phase 2 status, known issues, and the deferred items from the Non-goals list.
- [ ] **Step 3:** Commit `docs: phase 2 measurements and tracker`.

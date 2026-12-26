# Theme Presets Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each container has one of 9 preset themes, chosen (with live preview) from its right-click menu.

**Architecture:** `gg-core::theme` holds the theme ids and their colour data (pure, tested). `ContainerCfg` gains a
`theme` field. `gg-win` draws each box from its theme (or a preview override) and adds a `Theme ▸` submenu whose
highlight changes arrive as `WM_MENUSELECT` on the menu owner.

**Tech Stack:** Rust 1.99, `windows` 0.101 (Win32 menus, Direct2D), serde.

**Spec:** `docs/superpowers/specs/2026-12-26-theme-presets-design.md`

## Global Constraints
- Obsidian Glass = today's `GlassStyle::frosted_dark()` values exactly; default for missing/unknown/new.
- Saved as `"theme": "<kebab-case id>"`; unknown id → Obsidian Glass + warning; box never dropped.
- Blur off draws no wallpaper image; no idle work added; preview redraws only on highlight change.
- Never hold an `App.config` borrow across a Win32 call.
- Build test copies with `--target-dir target/work`; tests use `GG_DATA_DIR` scratch data, never the user's layout.
- Synthetic input only with Progman/WorkerW/GlassGrid in the foreground (check before every input).

## Review Focus
1. Menu dismissed (Escape, click elsewhere, Alt-Tab) after hovering themes → box returns to its saved theme.
2. Highlight moves from a theme to a non-theme item (separator, Apply to all, Rename) → preview cleared.
3. Box deleted or app shutting down while a preview is set → no stale preview, no panic.
4. Hand-edited layout with `"theme": 5` or `"theme": "Neon"` → loads, box kept, Obsidian Glass, one warning.
5. Attached host: corner region follows the theme radius (Minimal Transparent / Graphite radii differ).

Tests for 1–4 are in Tasks 1 and 3; 5 is a manual check in Task 3.

---

### Task 1: Theme data and the saved field (gg-core)

**Files:**
- Create: `crates/gg-core/src/theme.rs`
- Modify: `crates/gg-core/src/config.rs` (`ContainerCfg`, `parse_container`), `crates/gg-core/src/lib.rs`

**Interfaces:**
- Produces:
  - `pub enum ThemeId { ObsidianGlass (default), FrostedClear, AmberGlass, MidnightBlue, Graphite, ArcticWhite, SmokyGlass, CrimsonGlass, MinimalTransparent }`
    with `#[serde(rename_all = "kebab-case")]`, `Copy, Eq, Hash, Default`.
  - `impl ThemeId { pub const ALL: [ThemeId; 9]; pub fn name(self) -> &'static str; pub fn theme(self) -> Theme }`
    (`ALL` in menu order, `name` = the spec's display names).
  - `pub struct Theme { pub tint: [f32;4], pub border: [f32;4], pub highlight: [f32;4], pub text: [f32;4], pub radius_dip: f32, pub shadow_alpha: f32, pub blur: bool }` (`Copy, PartialEq`).
  - `pub fn luminance(rgb: [f32; 4]) -> f32` (Rec. 709 weights on the given channels).
  - `ContainerCfg.theme: ThemeId` with `#[serde(default)]`.

- [ ] **Step 1: Write the failing tests** (in `theme.rs` and `config.rs` test modules)

```rust
#[test] fn obsidian_is_todays_look() {
    let t = ThemeId::ObsidianGlass.theme();
    assert_eq!(t.tint, [0.08, 0.08, 0.10, 0.42]); assert_eq!(t.border, [1.0, 1.0, 1.0, 0.16]);
    assert_eq!(t.highlight, [1.0, 1.0, 1.0, 0.10]); assert_eq!(t.text, [1.0, 1.0, 1.0, 0.92]);
    assert_eq!(t.radius_dip, 12.0); assert_eq!(t.shadow_alpha, 0.05); assert!(t.blur);
    assert_eq!(ThemeId::default(), ThemeId::ObsidianGlass);
}
#[test] fn all_nine_distinct_named_and_round_trip() {
    assert_eq!(ThemeId::ALL.len(), 9);
    for id in ThemeId::ALL {
        let s = serde_json::to_string(&id).unwrap();
        assert_eq!(serde_json::from_str::<ThemeId>(&s).unwrap(), id);
    }
    assert_eq!(serde_json::to_string(&ThemeId::MinimalTransparent).unwrap(), "\"minimal-transparent\"");
    assert_eq!(ThemeId::ArcticWhite.name(), "Arctic White");
}
#[test] fn light_tints_get_dark_text() {
    for id in ThemeId::ALL { let t = id.theme();
        if luminance(t.tint) > 0.5 && t.tint[3] >= 0.3 { assert!(luminance(t.text) < 0.25, "{:?}", id); } }
    assert!(luminance(ThemeId::ArcticWhite.theme().text) < 0.25);
    assert!(luminance(ThemeId::FrostedClear.theme().text) < 0.25);
}
#[test] fn minimal_transparent_has_no_blur_and_faint_tint() {
    let t = ThemeId::MinimalTransparent.theme(); assert!(!t.blur); assert!(t.tint[3] <= 0.15);
}
// config.rs
#[test] fn theme_missing_defaults_and_known_loads() { /* no "theme" → ObsidianGlass; "amber-glass" → AmberGlass */ }
#[test] fn theme_unknown_keeps_box_with_warning() {
    // containers: [{.., "theme":"Neon"}, {.., "theme":5}] → 2 boxes, both ObsidianGlass, 2 warnings mentioning "theme"
}
#[test] fn theme_saved_as_kebab_case() { /* to_json of a box with CrimsonGlass contains "\"theme\":\"crimson-glass\"" */ }
```

- [ ] **Step 2: Run** `cargo test -p gg-core` — Expected: FAIL (theme module missing).
- [ ] **Step 3: Implement** `theme.rs` and the field. `parse_container` reads `theme` with the existing
  `field::<ThemeId>` helper; when the key is present but doesn't parse, push
  `format!("container #{i} has an unknown theme; using Obsidian Glass")`.
- [ ] **Step 4: Run** `cargo test -p gg-core` — Expected: all pass.
- [ ] **Step 5: Commit** `feat: theme presets data and per-container theme field`

### Task 2: Draw each box from its theme (gg-win)

**Files:** Modify `crates/gg-win/src/render/glass.rs`, `crates/gg-win/src/container.rs`

**Interfaces:**
- Consumes: `ThemeId`, `Theme` (Task 1).
- Produces:
  - `impl From<Theme> for GlassStyle` (`frosted_dark` removed; `GlassStyle` gains nothing else — blur is decided by the caller).
  - `pub fn theme_of(hwnd: HWND) -> ThemeId` in `container.rs`: the preview override if set, else the saved theme.
  - `pub fn set_preview(hwnd: HWND, theme: Option<ThemeId>)`: stores the override in the window's data and re-renders only when it changed.
  - `pub fn set_theme(id: u64, theme: ThemeId)` on `App` (in `container.rs` or `manage.rs`, next to `rename_container`): updates config, schedules the save, re-renders that box.

- [ ] **Step 1: Write the failing test** — gg-win has no render tests; the gate is the build plus Step 4. Add
  a unit test in `render/glass.rs`: `style_from_obsidian_matches_old_default` asserting
  `GlassStyle::from(ThemeId::ObsidianGlass.theme())` field-by-field equals the old constants.
- [ ] **Step 2: Run** `cargo test -p gg-win` — Expected: FAIL (no `From<Theme>`).
- [ ] **Step 3: Implement.** Render uses `theme_of(hwnd)`: style from it; the wallpaper slice only when
  `theme.blur` and blur kind is Wallpaper; `clip_to_glass` uses the theme's radius and is re-applied when the
  theme (or preview) changes the radius. Read the theme from config in a short borrow before drawing.
- [ ] **Step 4: Run** `cargo test --workspace`, clippy `-D warnings`, build to `target/work`; start with a scratch
  `GG_DATA_DIR` whose layout has one box per theme (hand-written JSON). Expected: 9 boxes, visibly different,
  Minimal Transparent shows no wallpaper blur, Obsidian identical to before (compare with an old screenshot).
- [ ] **Step 5: Commit** `feat: draw containers with their theme`

### Task 3: Theme submenu with live preview

**Files:** Modify `crates/gg-win/src/menu.rs`, `crates/gg-win/src/container.rs`, `crates/gg-win/src/app.rs` (main window proc)

**Interfaces:**
- Consumes: `set_preview`, `set_theme`, `theme_of` (Task 2); `ThemeId::ALL`, `name` (Task 1).
- Produces: `pub const CMD_THEME_BASE: u32 = 200;` (theme `i` = `200 + i`), `pub const CMD_THEME_ALL: u32 = 220;`
  `pub fn theme_for_cmd(cmd: u32) -> Option<ThemeId>`;
  `pub fn container_menu(owner: HWND, pt: POINT, current: ThemeId, target: HWND) -> Result<u32>`.

- [ ] **Step 1: Write the failing test** in `menu.rs`:
```rust
#[test] fn theme_commands_map_back() {
    for (i, id) in ThemeId::ALL.iter().enumerate() { assert_eq!(theme_for_cmd(CMD_THEME_BASE + i as u32), Some(*id)); }
    assert_eq!(theme_for_cmd(CMD_THEME_ALL), None); assert_eq!(theme_for_cmd(CMD_RENAME), None);
    assert_eq!(theme_for_cmd(CMD_THEME_BASE + 9), None);
}
```
- [ ] **Step 2: Run** `cargo test -p gg-win` — Expected: FAIL.
- [ ] **Step 3: Implement.** Build the submenu with `CreatePopupMenu` + `AppendMenuW(MF_POPUP)`; tick the current
  theme with `MF_CHECKED`. Show it with `TPM_RETURNCMD | TPM_RIGHTBUTTON` (no `TPM_NONOTIFY`, so the owner gets
  `WM_MENUSELECT`). A thread-local `PREVIEW_TARGET: Cell<isize>` holds `target` while the menu is open. The main
  window proc handles `WM_MENUSELECT`: if a target is set, `set_preview(target, theme_for_cmd(LOWORD(wParam)))`
  (a submenu item or a close notification — `HIWORD == 0xFFFF` — gives `None`). When `TrackPopupMenu` returns,
  always clear the target and `set_preview(target, None)` before acting on the result. A theme command →
  `set_theme`; `CMD_THEME_ALL` → set every box to the clicked box's *saved* theme. Guard `set_preview` against a
  window that no longer exists (`IsWindow`).
- [ ] **Step 4: Run** tests/clippy/build; manual checks in a scratch instance (foreground-guarded input):
  hover each theme → box changes; Escape → original; click Amber → kept and present in the saved JSON after the
  500 ms save; Apply to all → every box Amber; restart → themes persist; `--host=attached` → corners match the
  theme radius (Review Focus 5). Expected: all as described; log has no errors.
- [ ] **Step 5: Commit** `feat: Theme submenu with live preview and apply-to-all`

### Task 4: Docs, screenshots, measurements

**Files:** Modify `README.md`, `docs/TRACKER.md`, `docs/benchmarks.md`

- [ ] **Step 1:** Screenshot all 9 themes (scratch instance) and show them to the user.
- [ ] **Step 2:** `benchmarks/measure.ps1` with the 8×25 fixture and `-DataDir`: idle CPU and private memory
  within the Phase 3 slice 1 numbers (±2 MB, idle ≈ 0 ms). Record in `benchmarks.md`.
- [ ] **Step 3:** README: right-click → Theme. TRACKER: themes done, test count. Commit `docs: theme presets`.
- [ ] **Step 4:** Copy the build to the installed path only if the user's copy isn't running; otherwise ask.

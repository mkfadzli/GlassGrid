//! The saved layout: versioned, validated leniently so one bad entry never loses the rest.

use crate::{BlurKind, ItemRef, Rect, ThemeId};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Current layout file format. Bump only with a migration in `parse_config`.
pub const SCHEMA_VERSION: u32 = 1;
const MAX_TITLE_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostMode {
    #[default]
    Standard,
    Attached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RendererMode {
    #[default]
    Software,
    Gpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    pub host: HostMode,
    pub blur: BlurKind,
    pub renderer: RendererMode,
    /// Move new app shortcuts from the desktop into the Apps box.
    pub auto_move: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            host: HostMode::Standard,
            blur: BlurKind::Wallpaper,
            renderer: RendererMode::Software,
            auto_move: true,
        }
    }
}

/// What a container shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContainerKind {
    /// Links the user collected (the group boxes).
    #[default]
    Refs,
    /// The files of one folder (the Apps box).
    Folder,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContainerCfg {
    pub id: u64,
    pub title: String,
    pub rect: Rect,
    pub items: Vec<ItemRef>,
    /// Missing in older layouts: Obsidian Glass.
    #[serde(default)]
    pub theme: ThemeId,
    #[serde(default)]
    pub kind: ContainerKind,
    /// The folder a `Folder` box shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Fixed icon size (DIP); `None` lets the box height decide (refs boxes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_dip: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub schema_version: u32,
    pub next_id: u64,
    pub prefs: Prefs,
    pub containers: Vec<ContainerCfg>,
    /// File names the user took back out of the Apps box: never moved in again automatically.
    #[serde(default)]
    pub move_exceptions: Vec<String>,
    /// Public Desktop shortcuts already copied in (`name|modified-secs`), so each is copied once.
    #[serde(default)]
    pub public_copies: Vec<String>,
    /// The Apps box was created once; if the user deletes it, it is not created again.
    #[serde(default)]
    pub apps_box_made: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            next_id: 1,
            prefs: Prefs::default(),
            containers: Vec::new(),
            move_exceptions: Vec::new(),
            public_copies: Vec::new(),
            apps_box_made: false,
        }
    }
}

impl Config {
    /// A new id, unique across containers and items.
    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
    pub fn container(&self, id: u64) -> Option<&ContainerCfg> {
        self.containers.iter().find(|c| c.id == id)
    }
    pub fn container_mut(&mut self, id: u64) -> Option<&mut ContainerCfg> {
        self.containers.iter_mut().find(|c| c.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// Not JSON, or not an object at the top level.
    Parse(String),
    /// Written by a newer GlassGrid: must not be overwritten.
    FutureVersion(u32),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Parse(e) => write!(f, "layout file is not valid: {e}"),
            ConfigError::FutureVersion(v) => {
                write!(f, "layout file version {v} is newer than this GlassGrid")
            }
        }
    }
}

pub fn to_json(c: &Config) -> String {
    // Serializing plain structs/enums with string keys cannot fail.
    serde_json::to_string_pretty(c).unwrap_or_default()
}

/// Parse leniently: drop what is broken (with a warning), repair what can be repaired.
pub fn parse_config(
    text: &str,
    min_size: (i32, i32),
) -> Result<(Config, Vec<String>), ConfigError> {
    let v: Value = serde_json::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
    let obj = v
        .as_object()
        .ok_or_else(|| ConfigError::Parse("top level is not an object".into()))?;
    let mut warn = Vec::new();
    match obj.get("schema_version").map(Value::as_u64) {
        None => warn.push("schema_version missing; assuming 1".into()),
        Some(None) => return Err(ConfigError::Parse("schema_version is not a number".into())),
        Some(Some(v)) if v > SCHEMA_VERSION as u64 => {
            return Err(ConfigError::FutureVersion(v as u32))
        }
        Some(Some(_)) => {} // v1: no migrations yet
    }
    let prefs = parse_prefs(obj.get("prefs"), &mut warn);
    let containers = obj
        .get("containers")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .enumerate()
                .filter_map(|(i, c)| parse_container(i, c, min_size, &mut warn))
                .collect()
        })
        .unwrap_or_default();
    let next_id = obj.get("next_id").and_then(Value::as_u64).unwrap_or(1);
    let cfg = Config {
        schema_version: SCHEMA_VERSION,
        next_id,
        prefs,
        containers,
        move_exceptions: field(obj, "move_exceptions").unwrap_or_default(),
        public_copies: field(obj, "public_copies").unwrap_or_default(),
        apps_box_made: field(obj, "apps_box_made").unwrap_or_default(),
    };
    Ok((fix_ids(cfg, &mut warn), warn))
}

fn field<T: serde::de::DeserializeOwned>(o: &Map<String, Value>, k: &str) -> Option<T> {
    o.get(k)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

fn parse_prefs(v: Option<&Value>, warn: &mut Vec<String>) -> Prefs {
    let d = Prefs::default();
    let Some(o) = v.and_then(Value::as_object) else {
        return d;
    };
    Prefs {
        host: pref(o, "host", d.host, warn),
        blur: pref(o, "blur", d.blur, warn),
        renderer: pref(o, "renderer", d.renderer, warn),
        auto_move: pref(o, "auto_move", d.auto_move, warn),
    }
}

/// One pref: absent → default silently; present but unknown → default with a warning.
fn pref<T: serde::de::DeserializeOwned>(
    o: &Map<String, Value>,
    k: &str,
    d: T,
    warn: &mut Vec<String>,
) -> T {
    match o.get(k) {
        None => d,
        Some(_) => field(o, k).unwrap_or_else(|| {
            warn.push(format!("prefs.{k} has an unknown value; using the default"));
            d
        }),
    }
}

fn parse_container(
    i: usize,
    v: &Value,
    min: (i32, i32),
    warn: &mut Vec<String>,
) -> Option<ContainerCfg> {
    let Some(o) = v.as_object() else {
        warn.push(format!("container #{i} is not an object; dropped"));
        return None;
    };
    let Some(mut rect) = field::<Rect>(o, "rect") else {
        warn.push(format!("container #{i} has no valid rect; dropped"));
        return None;
    };
    rect.w = rect.w.max(min.0);
    rect.h = rect.h.max(min.1);
    let title: String = field::<String>(o, "title")
        .unwrap_or_default()
        .trim()
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect();
    let items = o
        .get("items")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .enumerate()
                .filter_map(
                    |(j, it)| match serde_json::from_value::<ItemRef>(it.clone()) {
                        Ok(r) if !r.target.value().trim().is_empty() => Some(r),
                        Ok(_) => {
                            warn.push(format!(
                                "container #{i} item #{j} has an empty target; dropped"
                            ));
                            None
                        }
                        Err(e) => {
                            warn.push(format!(
                                "container #{i} item #{j} is invalid ({e}); dropped"
                            ));
                            None
                        }
                    },
                )
                .collect()
        })
        .unwrap_or_default();
    let folder = field::<String>(o, "folder").filter(|f| !f.trim().is_empty());
    let kind = match o.get("kind") {
        None => ContainerKind::Refs,
        Some(_) => field(o, "kind").unwrap_or_else(|| {
            warn.push(format!(
                "container #{i} has an unknown kind; showing it as a group"
            ));
            ContainerKind::Refs
        }),
    };
    let kind = if kind == ContainerKind::Folder && folder.is_none() {
        warn.push(format!(
            "container #{i} is a folder box without a folder; showing it as a group"
        ));
        ContainerKind::Refs
    } else {
        kind
    };
    let icon_dip =
        field::<f32>(o, "icon_dip").filter(|d| d.is_finite() && (8.0..=256.0).contains(d));
    Some(ContainerCfg {
        id: field(o, "id").unwrap_or(0),
        title: if title.is_empty() {
            "Untitled".into()
        } else {
            title
        },
        rect,
        items,
        theme: match o.get("theme") {
            None => ThemeId::default(),
            Some(_) => field(o, "theme").unwrap_or_else(|| {
                warn.push(format!(
                    "container #{i} has an unknown theme; using Obsidian Glass"
                ));
                ThemeId::default()
            }),
        },
        kind,
        folder,
        icon_dip,
    })
}

/// Make every container and item id unique and keep `next_id` above all of them.
fn fix_ids(mut c: Config, warn: &mut Vec<String>) -> Config {
    let max = c
        .containers
        .iter()
        .flat_map(|k| std::iter::once(k.id).chain(k.items.iter().map(|i| i.id)))
        .max()
        .unwrap_or(0);
    c.next_id = c.next_id.max(max + 1);
    let mut seen = std::collections::HashSet::new();
    let mut next = c.next_id;
    let mut fix = |id: &mut u64| {
        if *id == 0 || !seen.insert(*id) {
            *id = next;
            seen.insert(next);
            next += 1;
            true
        } else {
            false
        }
    };
    let mut changed = 0;
    for k in &mut c.containers {
        changed += usize::from(fix(&mut k.id));
        for it in &mut k.items {
            changed += usize::from(fix(&mut it.id));
        }
    }
    if changed > 0 {
        warn.push(format!("{changed} duplicate or missing ids re-assigned"));
    }
    c.next_id = next;
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlurKind, ItemRef, ItemTarget, Rect};

    const MIN: (i32, i32) = (100, 120);

    fn sample() -> Config {
        Config {
            schema_version: SCHEMA_VERSION,
            next_id: 4,
            prefs: Prefs {
                host: HostMode::Attached,
                blur: BlurKind::None,
                renderer: RendererMode::Gpu,
                auto_move: true,
            },
            move_exceptions: Vec::new(),
            public_copies: Vec::new(),
            apps_box_made: false,
            containers: vec![ContainerCfg {
                id: 1,
                title: "Apps".into(),
                rect: Rect::new(10, 20, 400, 300),
                items: vec![
                    ItemRef {
                        id: 2,
                        target: ItemTarget::Path(r"C:\a.lnk".into()),
                        label: None,
                    },
                    ItemRef {
                        id: 3,
                        target: ItemTarget::Shell("shell:AppsFolder\\x".into()),
                        label: Some("X".into()),
                    },
                ],
                theme: ThemeId::CrimsonGlass,
                kind: Default::default(),
                folder: None,
                icon_dip: None,
            }],
        }
    }

    const BOX: &str = r#"{"id":1,"title":"A","rect":{"x":0,"y":0,"w":400,"h":300}"#;
    const BOX2: &str = r#"{"id":2,"title":"B","rect":{"x":0,"y":0,"w":400,"h":300}"#;

    #[test]
    fn theme_missing_defaults_and_known_loads() {
        let (c, w) = parse(&format!(
            r#"{{"schema_version":1,"containers":[{BOX}}},{BOX2},"theme":"amber-glass"}}]}}"#
        ));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.containers[0].theme, ThemeId::ObsidianGlass);
        assert_eq!(c.containers[1].theme, ThemeId::AmberGlass);
    }

    #[test]
    fn theme_unknown_keeps_box_with_warning() {
        let (c, w) = parse(&format!(
            r#"{{"schema_version":1,"containers":[{BOX},"theme":"Neon"}},{BOX2},"theme":5}}]}}"#
        ));
        assert_eq!(c.containers.len(), 2);
        assert!(c
            .containers
            .iter()
            .all(|b| b.theme == ThemeId::ObsidianGlass));
        assert_eq!(w.iter().filter(|m| m.contains("theme")).count(), 2, "{w:?}");
    }

    #[test]
    fn theme_saved_as_kebab_case() {
        let j = to_json(&sample()).replace(": ", ":");
        assert!(j.contains(r#""theme":"crimson-glass""#), "{j}");
    }

    #[test]
    fn folder_kind_round_trips_and_old_layout_is_refs() {
        let (c, w) = parse(&format!(
            r#"{{"schema_version":1,"containers":[{BOX},"kind":"folder","folder":"C:\\X","icon_dip":33.6}},{BOX2}}}]}}"#
        ));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.containers[0].kind, ContainerKind::Folder);
        assert_eq!(c.containers[0].folder.as_deref(), Some(r"C:\X"));
        assert_eq!(c.containers[0].icon_dip, Some(33.6));
        assert_eq!(c.containers[1].kind, ContainerKind::Refs);
        let (again, _) = parse(&to_json(&c));
        assert_eq!(again, c);
    }

    #[test]
    fn folder_without_path_is_refs_with_warning() {
        let (c, w) = parse(&format!(
            r#"{{"schema_version":1,"containers":[{BOX},"kind":"folder"}}]}}"#
        ));
        assert_eq!(c.containers[0].kind, ContainerKind::Refs);
        assert_eq!(
            w.iter().filter(|m| m.contains("folder")).count(),
            1,
            "{w:?}"
        );
    }

    #[test]
    fn auto_move_defaults_on_and_lists_round_trip() {
        let (c, w) = parse(r#"{"schema_version":1,"containers":[]}"#);
        assert!(w.is_empty(), "{w:?}");
        assert!(c.prefs.auto_move);
        assert!(c.move_exceptions.is_empty() && c.public_copies.is_empty());
        let mut c2 = c.clone();
        c2.prefs.auto_move = false;
        c2.move_exceptions = vec!["Steam.lnk".into()];
        c2.public_copies = vec!["Zoom.lnk|123".into()];
        let (back, _) = parse(&to_json(&c2));
        assert_eq!(back, c2);
    }

    fn parse(j: &str) -> (Config, Vec<String>) {
        parse_config(j, MIN).expect("parses")
    }

    #[test]
    fn roundtrip_preserves_everything() {
        let (c, w) = parse(&to_json(&sample()));
        assert_eq!(c, sample());
        assert!(w.is_empty(), "{w:?}");
    }
    #[test]
    fn future_version_is_rejected() {
        assert_eq!(
            parse_config(r#"{"schema_version":2}"#, MIN),
            Err(ConfigError::FutureVersion(2))
        );
    }
    #[test]
    fn garbage_is_parse_error() {
        assert!(matches!(
            parse_config("{not json", MIN),
            Err(ConfigError::Parse(_))
        ));
        assert!(matches!(
            parse_config("[1,2]", MIN),
            Err(ConfigError::Parse(_))
        ));
    }
    #[test]
    fn bad_item_dropped_rest_kept() {
        let (c, w) = parse(
            r#"{"schema_version":1,"next_id":9,"containers":[{"id":1,"title":"A","rect":{"x":0,"y":0,"w":400,"h":300},
            "items":[{"id":2,"target":{"kind":"zzz","value":"q"}},{"id":3,"target":{"kind":"path","value":"C:\\b"}}]}]}"#,
        );
        assert_eq!(c.containers[0].items.len(), 1);
        assert_eq!(c.containers[0].items[0].id, 3);
        assert_eq!(w.len(), 1);
    }
    #[test]
    fn bad_container_dropped() {
        let (c, w) = parse(
            r#"{"schema_version":1,"containers":[{"id":1,"title":"no rect"},{"id":2,"title":"ok","rect":{"x":0,"y":0,"w":400,"h":300}}]}"#,
        );
        assert_eq!(c.containers.len(), 1);
        assert_eq!(c.containers[0].title, "ok");
        assert_eq!(w.len(), 1);
    }
    #[test]
    fn small_rect_raised_to_min() {
        let (c, _) = parse(
            r#"{"schema_version":1,"containers":[{"id":1,"title":"a","rect":{"x":5,"y":6,"w":1,"h":-3}}]}"#,
        );
        assert_eq!(c.containers[0].rect, Rect::new(5, 6, MIN.0, MIN.1));
    }
    #[test]
    fn duplicate_ids_reassigned() {
        let (c, w) = parse(
            r#"{"schema_version":1,"next_id":2,"containers":[
              {"id":1,"title":"a","rect":{"x":0,"y":0,"w":400,"h":300},"items":[{"id":1,"target":{"kind":"path","value":"C:\\a"}}]},
              {"id":1,"title":"b","rect":{"x":0,"y":0,"w":400,"h":300}}]}"#,
        );
        let mut ids = vec![
            c.containers[0].id,
            c.containers[0].items[0].id,
            c.containers[1].id,
        ];
        assert!(ids.iter().all(|&i| i < c.next_id));
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3);
        assert!(!w.is_empty());
    }
    #[test]
    fn empty_title_becomes_untitled() {
        let (c, _) = parse(
            r#"{"schema_version":1,"containers":[{"id":1,"title":"  ","rect":{"x":0,"y":0,"w":400,"h":300}}]}"#,
        );
        assert_eq!(c.containers[0].title, "Untitled");
    }
    #[test]
    fn long_title_truncated_to_64_chars() {
        let long = "é".repeat(100);
        let j = format!(
            r#"{{"schema_version":1,"containers":[{{"id":1,"title":"{long}","rect":{{"x":0,"y":0,"w":400,"h":300}}}}]}}"#
        );
        let (c, _) = parse(&j);
        assert_eq!(c.containers[0].title.chars().count(), 64);
    }
    #[test]
    fn empty_item_value_dropped() {
        let (c, w) = parse(
            r#"{"schema_version":1,"containers":[{"id":1,"title":"a","rect":{"x":0,"y":0,"w":400,"h":300},
            "items":[{"id":2,"target":{"kind":"path","value":""}}]}]}"#,
        );
        assert!(c.containers[0].items.is_empty());
        assert_eq!(w.len(), 1);
    }
    #[test]
    fn missing_schema_version_is_v1_with_warning() {
        let (c, w) = parse(r#"{"containers":[]}"#);
        assert_eq!(c.schema_version, SCHEMA_VERSION);
        assert_eq!(w.len(), 1);
    }
    #[test]
    fn unknown_pref_uses_default_with_warning() {
        let (c, w) = parse(r#"{"schema_version":1,"prefs":{"host":"sideways","blur":"none"}}"#);
        assert_eq!(c.prefs.host, HostMode::Standard);
        assert_eq!(c.prefs.blur, BlurKind::None);
        assert_eq!(w.len(), 1);
    }
    #[test]
    fn alloc_id_increments() {
        let mut c = Config::default();
        let a = c.alloc_id();
        assert_eq!(c.alloc_id(), a + 1);
    }
}

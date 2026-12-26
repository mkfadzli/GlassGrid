//! Container items: references to files, folders, shortcuts and shell items.
//! GlassGrid never owns or modifies the referenced files.

use serde::{Deserialize, Serialize};

/// What an item points at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum ItemTarget {
    /// A file-system path: shortcut (.lnk/.url), executable, document or folder.
    Path(String),
    /// A shell parsing name with no file behind it, e.g. `shell:AppsFolder\<AUMID>` (Store apps).
    Shell(String),
}

impl ItemTarget {
    pub fn value(&self) -> &str {
        match self {
            ItemTarget::Path(s) | ItemTarget::Shell(s) => s,
        }
    }

    /// Same item? Paths compare case-insensitively (NTFS semantics), shell names exactly.
    pub fn same_as(&self, o: &ItemTarget) -> bool {
        match (self, o) {
            (ItemTarget::Path(a), ItemTarget::Path(b)) => a.to_lowercase() == b.to_lowercase(),
            (ItemTarget::Shell(a), ItemTarget::Shell(b)) => a == b,
            _ => false,
        }
    }
}

/// One entry in a container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRef {
    pub id: u64,
    pub target: ItemTarget,
    /// User label override; `None` shows the shell display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// What to answer a drag source. Never "move": Explorer deletes the source after an unoptimized move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropChoice {
    Link,
    Copy,
    None,
}

pub fn choose_drop_effect(allows_link: bool, allows_copy: bool) -> DropChoice {
    if allows_link {
        DropChoice::Link
    } else if allows_copy {
        DropChoice::Copy
    } else {
        DropChoice::None
    }
}

/// Insert `new` targets at `at` (clamped), skipping any already present (in `existing` or earlier in `new`).
/// Returns the new list and how many were added.
pub fn add_targets(
    existing: &[ItemRef],
    new: Vec<ItemTarget>,
    at: usize,
    mut alloc: impl FnMut() -> u64,
) -> (Vec<ItemRef>, usize) {
    let mut fresh: Vec<ItemRef> = Vec::new();
    for t in new {
        let dup = existing.iter().any(|i| i.target.same_as(&t))
            || fresh.iter().any(|i| i.target.same_as(&t));
        if !dup {
            fresh.push(ItemRef {
                id: alloc(),
                target: t,
                label: None,
            });
        }
    }
    let at = at.min(existing.len());
    let added = fresh.len();
    let out = existing[..at]
        .iter()
        .cloned()
        .chain(fresh)
        .chain(existing[at..].iter().cloned())
        .collect();
    (out, added)
}

/// "Run as administrator" makes sense for programs and scripts only.
pub fn runas_eligible(resolved_target: &str) -> bool {
    const EXT: [&str; 4] = ["exe", "bat", "cmd", "msc"];
    std::path::Path::new(resolved_target)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXT.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// FNV-1a 64-bit: a stable hash for cache file names (std's hasher is not stable across releases).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> ItemTarget {
        ItemTarget::Path(s.into())
    }
    fn r(id: u64, s: &str) -> ItemRef {
        ItemRef {
            id,
            target: p(s),
            label: None,
        }
    }

    #[test]
    fn drop_effect_prefers_link() {
        assert_eq!(choose_drop_effect(true, true), DropChoice::Link);
    }
    #[test]
    fn drop_effect_copy_when_no_link() {
        assert_eq!(choose_drop_effect(false, true), DropChoice::Copy);
    }
    #[test]
    fn drop_effect_never_move() {
        assert_eq!(choose_drop_effect(false, false), DropChoice::None);
    }
    #[test]
    fn add_targets_dedupes_paths_case_insensitively() {
        let mut n = 10;
        let (out, added) = add_targets(
            &[r(1, r"C:\A.lnk")],
            vec![p(r"c:\a.LNK"), p(r"C:\B.lnk")],
            1,
            || {
                n += 1;
                n
            },
        );
        assert_eq!(added, 1);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].target, p(r"C:\B.lnk"));
        assert_eq!(out[1].id, 11);
    }
    #[test]
    fn add_targets_inserts_at_index_in_order() {
        let mut n = 0;
        let (out, _) = add_targets(&[r(1, "x"), r(2, "y")], vec![p("a"), p("b")], 1, || {
            n += 1;
            100 + n
        });
        let names: Vec<_> = out.iter().map(|i| i.target.value().to_string()).collect();
        assert_eq!(names, ["x", "a", "b", "y"]);
    }
    #[test]
    fn add_targets_clamps_index() {
        let (out, added) = add_targets(&[r(1, "x")], vec![p("a")], 99, || 5);
        assert_eq!(added, 1);
        assert_eq!(out[1].target, p("a"));
    }
    #[test]
    fn add_targets_dedupes_within_drop() {
        let mut n = 0;
        let (out, added) = add_targets(
            &[],
            vec![p("a"), p("A"), ItemTarget::Shell("s".into())],
            0,
            || {
                n += 1;
                n
            },
        );
        assert_eq!((out.len(), added), (2, 2));
    }
    #[test]
    fn runas_eligible_exe_only() {
        assert!(runas_eligible(r"C:\x\app.EXE"));
        assert!(runas_eligible(r"C:\x\setup.cmd"));
        assert!(!runas_eligible(r"C:\x\doc.pdf"));
        assert!(!runas_eligible(r"C:\x\noext"));
    }
    #[test]
    fn fnv_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
    }
    #[test]
    fn item_target_json_shape() {
        let j = serde_json::to_string(&p(r"C:\a")).unwrap();
        assert_eq!(j, r#"{"kind":"path","value":"C:\\a"}"#);
    }
}

//! Rules for file operations in a folder box: drop effects, rename, and shared links.
use crate::{Config, ContainerKind};

/// What a drop of files into a folder box does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileDrop {
    Move,
    Copy,
    None,
}

/// Explorer's rule: Ctrl copies, Shift moves, otherwise same drive moves and another drive
/// copies; when the source doesn't offer that, the other one; else nothing.
pub fn file_drop_effect(
    same_volume: bool,
    ctrl: bool,
    shift: bool,
    can_move: bool,
    can_copy: bool,
) -> FileDrop {
    let want_move = if ctrl {
        false
    } else if shift {
        true
    } else {
        same_volume
    };
    match (want_move, can_move, can_copy) {
        (true, true, _) | (false, true, false) => FileDrop::Move,
        (false, _, true) | (true, false, true) => FileDrop::Copy,
        _ => FileDrop::None,
    }
}

/// Titles of the group boxes that also show `path`.
pub fn groups_showing(cfg: &Config, path: &str) -> Vec<String> {
    cfg.containers
        .iter()
        .filter(|c| c.kind == ContainerKind::Refs)
        .filter(|c| {
            c.items
                .iter()
                .any(|i| i.target.value().eq_ignore_ascii_case(path))
        })
        .map(|c| c.title.clone())
        .collect()
}

/// Items of every box (id, path) whose file sits directly in `dir`: they dim when it goes away.
pub fn links_into(cfg: &Config, dir: &str) -> Vec<(u64, String)> {
    let dir = dir.trim_end_matches(['\\', '/']);
    cfg.containers
        .iter()
        .flat_map(|c| c.items.iter())
        .filter_map(|i| match &i.target {
            crate::ItemTarget::Path(p) => {
                let parent = p.rsplit_once(['\\', '/']).map_or("", |(d, _)| d);
                parent.eq_ignore_ascii_case(dir).then(|| (i.id, p.clone()))
            }
            crate::ItemTarget::Shell(_) => None,
        })
        .collect()
}

/// `existing` plus each of `names` it lacks, compared case-insensitively (a new list).
pub fn with_exceptions(existing: &[String], names: &[String]) -> Vec<String> {
    names.iter().fold(existing.to_vec(), |mut out, n| {
        if !out.iter().any(|e| e.eq_ignore_ascii_case(n)) {
            out.push(n.clone());
        }
        out
    })
}

/// The file name for a new shortcut to `display`: unsafe characters become `_`, and a name
/// already in `taken` (case-insensitive) gets " (2)", " (3)", … as Explorer does.
pub fn shortcut_name(display: &str, taken: &[String]) -> String {
    let safe: String = display
        .chars()
        .map(|c| {
            if BAD_CHARS.contains(&c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let stem = match safe.trim().trim_end_matches(['.', ' ']) {
        "" => "Shortcut",
        s => s,
    };
    let free = |n: &String| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    std::iter::once(format!("{stem}.lnk"))
        .chain((2..).map(|i| format!("{stem} ({i}).lnk")))
        .find(free)
        .unwrap_or_default()
}

/// A shortcut target whose icon changes on its own (the Recycle Bin empty or full, …): a
/// special shell folder, named by its class id.
pub fn has_live_icon(target: &str) -> bool {
    target.starts_with("::{")
}

/// The folders shown by folder boxes, in layout order, each once (case-insensitive).
pub fn box_folders(cfg: &Config) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in cfg
        .containers
        .iter()
        .filter(|c| c.kind == ContainerKind::Folder)
        .filter_map(|c| c.folder.clone())
    {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(&f)) {
            out.push(f);
        }
    }
    out
}

/// Where new app shortcuts go: the first folder box's folder (`None`: no Apps box).
pub fn apps_folder(cfg: &Config) -> Option<String> {
    box_folders(cfg).into_iter().next()
}

const BAD_CHARS: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// The new full path when `old` is renamed to `new_stem` (the name shown, without extension):
/// the old extension is kept. `None` for a name Windows wouldn't accept.
pub fn renamed_path(old: &str, new_stem: &str) -> Option<String> {
    let stem = new_stem.trim();
    if stem.is_empty()
        || stem.contains(BAD_CHARS)
        || stem.ends_with('.')
        || stem.chars().any(char::is_control)
    {
        return None;
    }
    let (dir, name) = old.rsplit_once(['\\', '/']).unwrap_or(("", old));
    let ext = name
        .rsplit_once('.')
        .filter(|(s, _)| !s.is_empty())
        .map(|(_, e)| e);
    let file = match ext {
        Some(e) => format!("{stem}.{e}"),
        None => stem.to_string(),
    };
    Some(if dir.is_empty() {
        file
    } else {
        format!("{dir}\\{file}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, ContainerCfg, ContainerKind, ItemRef, ItemTarget, Rect};

    #[test]
    fn drop_effect_follows_explorer() {
        use FileDrop::*;
        assert_eq!(
            file_drop_effect(true, false, false, true, true),
            Move,
            "same drive moves"
        );
        assert_eq!(
            file_drop_effect(false, false, false, true, true),
            Copy,
            "other drive copies"
        );
        assert_eq!(
            file_drop_effect(true, true, false, true, true),
            Copy,
            "Ctrl copies"
        );
        assert_eq!(
            file_drop_effect(false, false, true, true, true),
            Move,
            "Shift moves"
        );
        assert_eq!(
            file_drop_effect(true, false, false, false, true),
            Copy,
            "move not offered"
        );
        assert_eq!(
            file_drop_effect(false, false, false, true, false),
            Move,
            "copy not offered"
        );
        assert_eq!(file_drop_effect(true, true, false, false, false), None);
    }

    fn group(title: &str, kind: ContainerKind, paths: &[&str]) -> ContainerCfg {
        ContainerCfg {
            id: 1,
            title: title.into(),
            rect: Rect::new(0, 0, 10, 10),
            items: paths
                .iter()
                .map(|p| ItemRef {
                    id: 2,
                    target: ItemTarget::Path(p.to_string()),
                    label: None,
                })
                .collect(),
            theme: Default::default(),
            kind,
            folder: None,
            icon_dip: None,
        }
    }

    #[test]
    fn links_into_lists_every_item_inside_the_folder() {
        let mut cfg = Config::default();
        cfg.containers
            .push(group("Apps", ContainerKind::Folder, &[r"C:\A\Jan.lnk"]));
        cfg.containers.push(group(
            "AI",
            ContainerKind::Refs,
            &[r"c:\a\JAN.lnk", r"C:\A\sub\x.lnk", r"C:\B\y.lnk"],
        ));
        let got: Vec<String> = links_into(&cfg, r"C:\A")
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        // The folder box's own items too: they dim when the folder is renamed or deleted.
        assert_eq!(
            got,
            vec![r"C:\A\Jan.lnk".to_string(), r"c:\a\JAN.lnk".to_string()]
        );
    }

    #[test]
    fn exceptions_gain_new_names_once_case_insensitive() {
        let had = vec!["Zoom.lnk".to_string()];
        let names = [
            "zoom.lnk".to_string(),
            "Jan.lnk".to_string(),
            "jan.LNK".to_string(),
        ];
        assert_eq!(
            with_exceptions(&had, &names),
            vec!["Zoom.lnk".to_string(), "Jan.lnk".to_string()]
        );
    }

    #[test]
    fn shortcut_names_are_safe_and_never_taken() {
        let taken = ["Recycle Bin.lnk".to_string(), "this pc (2).lnk".to_string()];
        assert_eq!(shortcut_name("Recycle Bin", &taken), "Recycle Bin (2).lnk");
        assert_eq!(
            shortcut_name("This PC", &["This PC.lnk".into(), "This PC (2).LNK".into()]),
            "This PC (3).lnk"
        );
        assert_eq!(shortcut_name("Control Panel", &taken), "Control Panel.lnk");
        assert_eq!(shortcut_name("a:b/c?.", &[]), "a_b_c_.lnk");
        assert_eq!(shortcut_name("  ", &[]), "Shortcut.lnk");
    }

    #[test]
    fn special_folders_have_live_icons_files_do_not() {
        assert!(has_live_icon("::{645FF040-5081-101B-9F08-00AA002F954E}"));
        assert!(has_live_icon("::{20d04fe0-3aea-1069-a2d8-08002b30309d}"));
        assert!(!has_live_icon(r"C:\Program Files\App\app.exe"));
        assert!(!has_live_icon(
            "shell:AppsFolder\\Microsoft.Paint_8wekyb3d8bbwe!App"
        ));
        assert!(!has_live_icon(""));
    }

    #[test]
    fn box_folders_come_from_the_folder_boxes_deduplicated() {
        let mut cfg = Config::default();
        assert_eq!(apps_folder(&cfg), None);
        let mut a = group("Apps", ContainerKind::Folder, &[]);
        a.folder = Some(r"D:\OneDrive\Apps Shortcuts".into());
        let mut b = group("More", ContainerKind::Folder, &[]);
        b.folder = Some(r"d:\onedrive\apps shortcuts".into());
        let mut c = group("Tools", ContainerKind::Folder, &[]);
        c.folder = Some(r"C:\Tools".into());
        cfg.containers.push(group("AI", ContainerKind::Refs, &[]));
        cfg.containers.extend([a, b, c]);
        assert_eq!(
            box_folders(&cfg),
            vec![
                r"D:\OneDrive\Apps Shortcuts".to_string(),
                r"C:\Tools".to_string()
            ]
        );
        assert_eq!(
            apps_folder(&cfg),
            Some(r"D:\OneDrive\Apps Shortcuts".to_string())
        );
    }

    #[test]
    fn groups_showing_lists_refs_boxes_only() {
        let mut cfg = Config::default();
        cfg.containers
            .push(group("Apps", ContainerKind::Folder, &[r"C:\A\Jan.lnk"]));
        cfg.containers
            .push(group("AI Tools", ContainerKind::Refs, &[r"c:\a\jan.lnk"]));
        cfg.containers
            .push(group("Games", ContainerKind::Refs, &[r"C:\A\Other.lnk"]));
        assert_eq!(
            groups_showing(&cfg, r"C:\A\Jan.lnk"),
            vec!["AI Tools".to_string()]
        );
    }

    #[test]
    fn rename_keeps_the_extension_and_rejects_bad_names() {
        assert_eq!(
            renamed_path(r"C:\A\Jan.lnk", "Jan AI"),
            Some(r"C:\A\Jan AI.lnk".into())
        );
        assert_eq!(
            renamed_path(r"C:\A\Dota.url", "  Dota 2 "),
            Some(r"C:\A\Dota 2.url".into())
        );
        assert_eq!(renamed_path(r"C:\A\noext", "x"), Some(r"C:\A\x".into()));
        for bad in ["", "   ", "a/b", "a:b", "what?", "dot.", "..", "a|b", "<x>"] {
            assert_eq!(renamed_path(r"C:\A\Jan.lnk", bad), None, "{bad:?}");
        }
    }

    #[test]
    fn apps_box_made_flag_round_trips_and_defaults_off() {
        let (c, _) =
            crate::parse_config(r#"{"schema_version":1,"containers":[]}"#, (10, 10)).unwrap();
        assert!(!c.apps_box_made);
        let mut c2 = c.clone();
        c2.apps_box_made = true;
        let (back, _) = crate::parse_config(&crate::to_json(&c2), (10, 10)).unwrap();
        assert!(back.apps_box_made);
    }
}

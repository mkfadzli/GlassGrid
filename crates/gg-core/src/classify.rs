//! Which desktop files are app shortcuts (moved into the Apps box), and name-clash rules.

/// What a shortcut file says about itself (read by the platform layer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInfo {
    /// The shortcut file's own extension, without the dot (`lnk`, `url`, `appref-ms`, …).
    pub ext: String,
    /// `.lnk`: the target path or shell name, if any.
    pub target: Option<String>,
    /// `.url`: the URL.
    pub url: Option<String>,
    /// `.lnk`: carries an AppUserModelID (packaged/Store app).
    pub has_app_id: bool,
    /// `.lnk`: the command-line arguments (two shortcuts to one program can differ here).
    pub args: Option<String>,
}

const PROGRAM_EXTS: [&str; 6] = ["exe", "com", "bat", "cmd", "msc", "cpl"];
const WEB_SCHEMES: [&str; 4] = ["http", "https", "file", "ftp"];

fn ext_of(p: &str) -> &str {
    let name = p.rsplit(['\\', '/']).next().unwrap_or(p);
    name.rsplit_once('.').map_or("", |(_, e)| e)
}

/// A program shortcut: `.lnk` to a program or Store app, a launcher `.url` (`steam://`, …),
/// or a ClickOnce `.appref-ms`. Folders, documents and web pages are not.
pub fn is_app_shortcut(i: &LinkInfo) -> bool {
    match i.ext.to_ascii_lowercase().as_str() {
        "lnk" => match i.target.as_deref() {
            Some(t) if t.to_ascii_lowercase().starts_with("shell:appsfolder") => true,
            Some(t) => {
                let e = ext_of(t).to_ascii_lowercase();
                PROGRAM_EXTS.contains(&e.as_str())
            }
            None => i.has_app_id,
        },
        "url" => i
            .url
            .as_deref()
            .and_then(|u| u.split_once(':'))
            .is_some_and(|(scheme, _)| {
                let s = scheme.to_ascii_lowercase();
                s.len() > 1
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                    && !WEB_SCHEMES.contains(&s.as_str())
            }),
        "appref-ms" => true,
        _ => false,
    }
}

/// What to do when `name` already exists in the Apps folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clash {
    /// Nothing there: move it in as is.
    None,
    /// The same program (an app recreated its shortcut): replace the old file in place.
    Replace,
    /// A different program with the same name: use this free name instead.
    Rename(String),
}

/// `existing`: target of the file already called `name` (or `None` if the name is free);
/// `incoming`: target of the new file; `taken`: whether a name is already used.
pub fn on_clash(
    existing: Option<&str>,
    incoming: &str,
    name: &str,
    taken: &dyn Fn(&str) -> bool,
) -> Clash {
    let Some(old) = existing else {
        return Clash::None;
    };
    if old.eq_ignore_ascii_case(incoming) {
        return Clash::Replace;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (2..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|c| !taken(c))
        .map_or(Clash::None, Clash::Rename)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lnk(target: Option<&str>, app_id: bool) -> LinkInfo {
        LinkInfo {
            ext: "lnk".into(),
            target: target.map(Into::into),
            url: None,
            has_app_id: app_id,
            args: None,
        }
    }
    fn url(u: &str) -> LinkInfo {
        LinkInfo {
            ext: "url".into(),
            target: None,
            url: Some(u.into()),
            has_app_id: false,
            args: None,
        }
    }

    #[test]
    fn program_links_are_apps() {
        for t in [
            r"C:\P\a.exe",
            r"C:\P\A.EXE",
            r"C:\w\x.bat",
            r"C:\w\x.cmd",
            r"C:\w\x.com",
            r"C:\W\gpedit.msc",
            r"C:\W\x.cpl",
        ] {
            assert!(is_app_shortcut(&lnk(Some(t), false)), "{t}");
        }
        let upper = LinkInfo {
            ext: "LNK".into(),
            ..lnk(Some(r"C:\P\a.exe"), false)
        };
        assert!(is_app_shortcut(&upper));
    }

    #[test]
    fn store_app_links_are_apps() {
        assert!(is_app_shortcut(&lnk(None, true)));
        assert!(is_app_shortcut(&lnk(
            Some(r"shell:AppsFolder\Microsoft.Calc!App"),
            false
        )));
    }

    #[test]
    fn folder_document_and_web_links_are_not() {
        assert!(!is_app_shortcut(&lnk(Some(r"C:\Users\me\Projects"), false)));
        assert!(!is_app_shortcut(&lnk(Some(r"C:\d\report.xlsx"), false)));
        assert!(!is_app_shortcut(&lnk(None, false)));
        assert!(!is_app_shortcut(&url("https://example.com")));
        assert!(!is_app_shortcut(&url("HTTP://example.com")));
        assert!(!is_app_shortcut(&url("file:///C:/x")));
        assert!(!is_app_shortcut(&url("ftp://x")));
    }

    #[test]
    fn launcher_urls_and_clickonce_are_apps() {
        assert!(is_app_shortcut(&url("steam://rungameid/570")));
        assert!(is_app_shortcut(&url("com.epicgames.launcher://apps/x")));
        assert!(!is_app_shortcut(&url("no scheme here")));
        assert!(
            !is_app_shortcut(&url(r"C:\Games\x.exe")),
            "a drive letter is not a scheme"
        );
        let co = LinkInfo {
            ext: "appref-ms".into(),
            target: None,
            url: None,
            has_app_id: false,
            args: None,
        };
        assert!(is_app_shortcut(&co));
        let txt = LinkInfo {
            ext: "txt".into(),
            target: Some(r"C:\a.exe".into()),
            url: None,
            has_app_id: false,
            args: None,
        };
        assert!(!is_app_shortcut(&txt));
    }

    #[test]
    fn clash_rules() {
        let free = |_: &str| false;
        assert_eq!(
            on_clash(None, r"C:\a.exe", "Chrome.lnk", &free),
            Clash::None
        );
        assert_eq!(
            on_clash(Some(r"C:\A.EXE"), r"c:\a.exe", "Chrome.lnk", &free),
            Clash::Replace
        );
        assert_eq!(
            on_clash(Some(r"C:\b.exe"), r"C:\a.exe", "Chrome.lnk", &free),
            Clash::Rename("Chrome (2).lnk".into())
        );
        let two_taken = |n: &str| n.eq_ignore_ascii_case("Chrome (2).lnk");
        assert_eq!(
            on_clash(Some(r"C:\b.exe"), r"C:\a.exe", "Chrome.lnk", &two_taken),
            Clash::Rename("Chrome (3).lnk".into())
        );
        assert_eq!(
            on_clash(Some("x"), "y", "noext", &free),
            Clash::Rename("noext (2)".into())
        );
    }
}

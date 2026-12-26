//! Saving and loading the layout file: atomic replace, rolling backups, recovery.

use crate::config::{parse_config, Config, ConfigError};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const KEEP_NEWEST: usize = 10;
const KEEP_DAYS: u64 = 7;
const DAY: u64 = 86_400;

/// Which backup timestamps to keep: the 10 newest, plus the newest of each of the last 7 days.
/// Returned newest first.
pub fn backups_to_keep(stamps: &[u64], now: u64) -> Vec<u64> {
    let mut s = stamps.to_vec();
    s.sort_unstable_by(|a, b| b.cmp(a));
    s.dedup();
    let today = now / DAY;
    let mut keep: Vec<u64> = s.iter().copied().take(KEEP_NEWEST).collect();
    let mut days_seen = std::collections::HashSet::new();
    for &t in &s {
        let d = t / DAY;
        if d <= today && today - d < KEEP_DAYS && days_seen.insert(d) && !keep.contains(&t) {
            keep.push(t);
        }
    }
    keep.sort_unstable_by(|a, b| b.cmp(a));
    keep
}

/// Write to a temp file beside `path`, flush it to disk, then replace `path` in one step.
pub fn save_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

fn backup_stamp(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("config-")?.strip_suffix(".json")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())?
}

fn list_backups(dir: &Path) -> Vec<(u64, PathBuf)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<_> = rd
        .filter_map(Result::ok)
        .filter_map(|e| backup_stamp(e.file_name().to_str()?).map(|t| (t, e.path())))
        .collect();
    v.sort_unstable_by_key(|b| std::cmp::Reverse(b.0));
    v
}

/// Copy the current layout into `dir` and prune old copies. Only `config-<digits>.json` files are ever deleted.
pub fn backup_now(config: &Path, dir: &Path, now: u64) -> io::Result<Option<PathBuf>> {
    if !config.exists() {
        return Ok(None);
    }
    fs::create_dir_all(dir)?;
    let dest = dir.join(format!("config-{now}.json"));
    fs::copy(config, &dest)?;
    let all = list_backups(dir);
    let keep = backups_to_keep(&all.iter().map(|b| b.0).collect::<Vec<_>>(), now);
    for (t, p) in all {
        if !keep.contains(&t) {
            fs::remove_file(p)?;
        }
    }
    Ok(Some(dest))
}

#[derive(Debug)]
pub enum Loaded {
    /// No layout yet (or nothing recoverable).
    Fresh,
    Ok(Config, Vec<String>),
    /// The layout file was damaged (kept as `config.corrupt-<t>.json`); a backup was loaded.
    Recovered {
        config: Config,
        from: PathBuf,
        warnings: Vec<String>,
    },
    /// Written by a newer version; left untouched.
    FutureVersion(u32),
    /// The file exists but could not be read, or a damaged file could not be set aside. It is
    /// not damaged as far as we know: callers must not overwrite it (run read-only).
    Unreadable(String),
}

pub fn load(config: &Path, backups: &Path, min_size: (i32, i32), now: u64) -> Loaded {
    let text = match fs::read_to_string(config) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Loaded::Fresh,
        // Not UTF-8: the content is damaged.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => String::new(),
        // Locked, permissions, I/O: says nothing about the content. Never replace it.
        Err(e) => return Loaded::Unreadable(e.to_string()),
    };
    match parse_config(&text, min_size) {
        Ok((c, w)) => return Loaded::Ok(c, w),
        Err(ConfigError::FutureVersion(v)) => return Loaded::FutureVersion(v),
        Err(ConfigError::Parse(_)) => {}
    }
    let kept = config.with_file_name(format!("config.corrupt-{now}.json"));
    // A damaged file that cannot be set aside would be overwritten by the next save: refuse.
    if let Err(e) = fs::rename(config, &kept) {
        return Loaded::Unreadable(format!("damaged, and could not be set aside: {e}"));
    }
    for (_, p) in list_backups(backups) {
        if let Ok(t) = fs::read_to_string(&p) {
            if let Ok((c, w)) = parse_config(&t, min_size) {
                return Loaded::Recovered {
                    config: c,
                    from: p,
                    warnings: w,
                };
            }
        }
    }
    Loaded::Fresh
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{to_json, Config};
    use std::fs;

    const DAY: u64 = 86_400;
    const NOW: u64 = 1_800_000_000;
    const MIN: (i32, i32) = (100, 120);

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("gg-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(p.join("backups")).unwrap();
            Tmp(p)
        }
        fn cfg(&self) -> PathBuf {
            self.0.join("config.json")
        }
        fn bk(&self) -> PathBuf {
            self.0.join("backups")
        }
        fn names(&self, dir: &Path) -> Vec<String> {
            let mut v: Vec<_> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn keeps_ten_newest() {
        let s: Vec<u64> = (0..15).map(|i| NOW - i * 60).collect();
        assert_eq!(backups_to_keep(&s, NOW), s[..10].to_vec());
    }
    #[test]
    fn keeps_one_per_day_for_week() {
        let s: Vec<u64> = (0..10)
            .flat_map(|d| [NOW - d * DAY - 10, NOW - d * DAY - 20])
            .collect();
        let k = backups_to_keep(&s, NOW);
        assert_eq!(k.len(), 12, "{k:?}"); // 10 newest (days 0-4) + newest of days 5 and 6
        assert!(k.contains(&(NOW - 6 * DAY - 10)));
        assert!(!k.contains(&(NOW - 6 * DAY - 20)));
        assert!(!k.contains(&(NOW - 7 * DAY - 10)));
    }
    #[test]
    fn drops_old_beyond_policy() {
        let mut s: Vec<u64> = (0..10).map(|i| NOW - i).collect();
        s.push(NOW - 30 * DAY);
        assert!(!backups_to_keep(&s, NOW).contains(&(NOW - 30 * DAY)));
    }
    #[test]
    fn save_atomic_replaces_and_leaves_no_tmp() {
        let t = Tmp::new("save");
        save_atomic(&t.cfg(), b"one").unwrap();
        save_atomic(&t.cfg(), b"two").unwrap();
        assert_eq!(fs::read(t.cfg()).unwrap(), b"two");
        assert_eq!(t.names(&t.0), ["backups", "config.json"]);
    }
    #[test]
    fn backup_prunes_to_policy() {
        let t = Tmp::new("prune");
        fs::write(t.cfg(), "{}").unwrap();
        for i in 1..=12u64 {
            fs::write(
                t.bk().join(format!("config-{}.json", NOW - 40 * DAY - i)),
                "{}",
            )
            .unwrap();
        }
        let made = backup_now(&t.cfg(), &t.bk(), NOW).unwrap().unwrap();
        assert!(made.ends_with(format!("config-{NOW}.json")));
        assert_eq!(t.names(&t.bk()).len(), 10);
        assert!(t.names(&t.bk()).contains(&format!("config-{NOW}.json")));
    }
    #[test]
    fn backup_ignores_foreign_files() {
        let t = Tmp::new("foreign");
        fs::write(t.cfg(), "{}").unwrap();
        fs::write(t.bk().join("notes.txt"), "x").unwrap();
        fs::write(t.bk().join("config-old.json"), "x").unwrap();
        for i in 1..=12u64 {
            fs::write(
                t.bk().join(format!("config-{}.json", NOW - 40 * DAY - i)),
                "{}",
            )
            .unwrap();
        }
        backup_now(&t.cfg(), &t.bk(), NOW).unwrap();
        let n = t.names(&t.bk());
        assert!(n.contains(&"notes.txt".to_string()) && n.contains(&"config-old.json".to_string()));
    }
    #[test]
    fn backup_without_config_is_none() {
        let t = Tmp::new("nocfg");
        assert!(backup_now(&t.cfg(), &t.bk(), NOW).unwrap().is_none());
    }
    #[test]
    fn load_missing_is_fresh() {
        let t = Tmp::new("fresh");
        assert!(matches!(load(&t.cfg(), &t.bk(), MIN, NOW), Loaded::Fresh));
    }
    #[test]
    fn load_valid_is_ok() {
        let t = Tmp::new("ok");
        fs::write(t.cfg(), to_json(&Config::default())).unwrap();
        assert!(matches!(load(&t.cfg(), &t.bk(), MIN, NOW), Loaded::Ok(..)));
    }
    #[test]
    fn load_corrupt_renames_and_recovers_from_backup() {
        let t = Tmp::new("recover");
        let good = Config {
            next_id: 77,
            ..Config::default()
        };
        fs::write(
            t.bk().join(format!("config-{}.json", NOW - 100)),
            to_json(&good),
        )
        .unwrap();
        fs::write(t.bk().join(format!("config-{}.json", NOW - 50)), "garbage").unwrap();
        fs::write(t.cfg(), "{truncated").unwrap();
        match load(&t.cfg(), &t.bk(), MIN, NOW) {
            Loaded::Recovered { config, from, .. } => {
                assert_eq!(config.next_id, 77);
                assert!(from.ends_with(format!("config-{}.json", NOW - 100)));
            }
            _ => panic!("expected Recovered"),
        }
        assert!(!t.cfg().exists());
        assert_eq!(
            fs::read(t.0.join(format!("config.corrupt-{NOW}.json"))).unwrap(),
            b"{truncated"
        );
    }
    #[test]
    fn load_corrupt_without_backup_is_fresh_and_keeps_copy() {
        let t = Tmp::new("corrupt");
        fs::write(t.cfg(), "x").unwrap();
        assert!(matches!(load(&t.cfg(), &t.bk(), MIN, NOW), Loaded::Fresh));
        assert!(t.0.join(format!("config.corrupt-{NOW}.json")).exists());
    }
    #[test]
    fn load_unreadable_is_not_treated_as_damaged() {
        // A read error that is not corruption (locked by a scanner, permissions): the file must
        // not be renamed or replaced by an older backup.
        let t = Tmp::new("unreadable");
        fs::write(
            t.bk().join(format!("config-{}.json", NOW - 100)),
            to_json(&Config::default()),
        )
        .unwrap();
        fs::create_dir(t.cfg()).unwrap(); // reading a directory fails with an I/O error
        assert!(matches!(
            load(&t.cfg(), &t.bk(), MIN, NOW),
            Loaded::Unreadable(_)
        ));
        assert!(t.cfg().is_dir());
        assert!(!t.0.join(format!("config.corrupt-{NOW}.json")).exists());
    }
    #[test]
    fn load_non_utf8_is_damaged() {
        let t = Tmp::new("nonutf8");
        fs::write(t.cfg(), [0xff, 0xfe, 0x00, 0x7b]).unwrap();
        assert!(matches!(load(&t.cfg(), &t.bk(), MIN, NOW), Loaded::Fresh));
        assert!(t.0.join(format!("config.corrupt-{NOW}.json")).exists());
    }
    #[test]
    fn load_future_version_leaves_file_untouched() {
        let t = Tmp::new("future");
        let bytes = br#"{"schema_version":9,"whatever":true}"#;
        fs::write(t.cfg(), bytes).unwrap();
        assert!(matches!(
            load(&t.cfg(), &t.bk(), MIN, NOW),
            Loaded::FutureVersion(9)
        ));
        assert_eq!(fs::read(t.cfg()).unwrap(), bytes);
    }
}

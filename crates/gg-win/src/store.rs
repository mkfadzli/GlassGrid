//! Where GlassGrid keeps its files, and loading/saving the layout at startup and after changes.
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gg_core::{Config, Loaded};

/// Files GlassGrid owns. Nothing outside these (plus the HKCU Run value) is ever written.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub backups: PathBuf,
    pub icon_cache: PathBuf,
}

/// Layout storage mode for this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Persist {
    /// Normal: load at start, save after changes.
    Normal,
    /// The file was written by a newer GlassGrid: never overwrite it.
    ReadOnly,
    /// `--containers=N`: benchmark/demo layout, nothing read or written.
    Demo,
}

/// `GG_DATA_DIR` (tests) > portable (`portable.flag` next to the exe → `.\data\`) > per-user folders.
pub fn paths() -> Paths {
    if let Some(d) = std::env::var_os("GG_DATA_DIR") {
        return under(PathBuf::from(d));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.to_path_buf()))
        .filter(|d| d.join("portable.flag").exists())
    {
        return under(dir.join("data"));
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let roaming = env("APPDATA")
        .unwrap_or_else(std::env::temp_dir)
        .join("GlassGrid");
    let local = env("LOCALAPPDATA")
        .unwrap_or_else(std::env::temp_dir)
        .join("GlassGrid");
    Paths {
        config: roaming.join("config.json"),
        backups: roaming.join("backups"),
        icon_cache: local.join("cache").join("icons"),
    }
}

fn under(d: PathBuf) -> Paths {
    Paths {
        config: d.join("config.json"),
        backups: d.join("backups"),
        icon_cache: d.join("cache").join("icons"),
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Result of loading at startup. `config` is `None` when a fresh default layout should be made.
pub struct Startup {
    pub config: Option<Config>,
    pub persist: Persist,
    /// Message for the user (tray balloon), if something needed attention.
    pub notice: Option<String>,
    /// Write the layout right away (it was recovered from a backup: `config.json` no longer exists).
    pub save_now: bool,
}

const UNREADABLE_RETRIES: u32 = 3;
const UNREADABLE_RETRY_MS: u64 = 250;

pub fn load_startup(p: &Paths, min_size: (i32, i32)) -> Startup {
    let now = now_secs();
    if let Some(dir) = p.config.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            log::error!("cannot create {}: {e}", dir.display());
        }
    }
    match gg_core::backup_now(&p.config, &p.backups, now) {
        Ok(Some(b)) => log::info!("layout backed up to {}", b.display()),
        Ok(None) => {}
        Err(e) => log::warn!("layout backup failed: {e}"),
    }
    // A file briefly locked at logon (antivirus, sync tools) is retried before giving up.
    let mut loaded = gg_core::load(&p.config, &p.backups, min_size, now);
    for _ in 0..UNREADABLE_RETRIES {
        if !matches!(loaded, Loaded::Unreadable(_)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(UNREADABLE_RETRY_MS));
        loaded = gg_core::load(&p.config, &p.backups, min_size, now);
    }
    let log_warnings = |w: &[String]| w.iter().for_each(|x| log::warn!("layout: {x}"));
    match loaded {
        Loaded::Fresh => {
            log::info!("no saved layout; starting fresh");
            Startup {
                config: None,
                persist: Persist::Normal,
                notice: None,
                save_now: false,
            }
        }
        Loaded::Ok(c, w) => {
            log_warnings(&w);
            log::info!("layout loaded: {} containers", c.containers.len());
            let notice = (!w.is_empty()).then(|| {
                format!(
                    "{} damaged entries in your layout were skipped. Details are in the log.",
                    w.len()
                )
            });
            Startup {
                config: Some(c),
                persist: Persist::Normal,
                notice,
                save_now: false,
            }
        }
        Loaded::Recovered {
            config,
            from,
            warnings,
        } => {
            log_warnings(&warnings);
            log::warn!("layout file damaged; restored {}", from.display());
            Startup {
                config: Some(config),
                persist: Persist::Normal,
                notice: Some(
                    "Your saved layout was damaged, so the most recent good backup was restored. \
                     The damaged file was kept next to it."
                        .into(),
                ),
                save_now: true,
            }
        }
        Loaded::Unreadable(e) => {
            log::error!(
                "layout {} unreadable ({e}); running read-only",
                p.config.display()
            );
            Startup {
                config: None,
                persist: Persist::ReadOnly,
                notice: Some(
                    "Your saved layout couldn't be read right now. It is left untouched; restart \
                     GlassGrid to try again. Changes made now won't be saved."
                        .into(),
                ),
                save_now: false,
            }
        }
        Loaded::FutureVersion(v) => {
            log::warn!("layout schema {v} is newer than this build; running read-only");
            Startup {
                config: None,
                persist: Persist::ReadOnly,
                notice: Some(
                    "This layout was saved by a newer GlassGrid. It is left untouched and changes made now won't be saved."
                        .into(),
                ),
                save_now: false,
            }
        }
    }
}

pub fn save(p: &Paths, c: &Config) -> std::io::Result<()> {
    if let Some(dir) = p.config.parent() {
        std::fs::create_dir_all(dir)?;
    }
    gg_core::save_atomic(&p.config, gg_core::to_json(c).as_bytes())
}

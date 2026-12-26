//! Update rules: which release is newer, and what a release's `latest.json` must say.
//!
//! Each GitHub release carries `glassgrid.exe` and `latest.json`:
//! `{"version": "1.0.1", "sha256": "<64 hex digits of glassgrid.exe>"}`.

use serde::Deserialize;

/// The repository releases are published to.
pub const REPO: &str = "mkfadzli/GlassGrid";

/// A release as `latest.json` describes it, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: (u32, u32, u32),
    /// Lowercase hex SHA-256 of `glassgrid.exe`.
    pub sha256: String,
}

#[derive(Deserialize)]
struct Raw {
    version: String,
    sha256: String,
}

/// `"1.2.3"` or `"v1.2.3"` → (1, 2, 3). Tuples compare number by number, so 1.10 > 1.9.
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim();
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut parts = s.split('.').map(|p| {
        // Digits only: rejects "-1", "+1" and pre-release tags, which u32::parse would partly take.
        (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    });
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// Read and check `latest.json`.
pub fn parse_release(json: &str) -> Result<Release, String> {
    let raw: Raw =
        serde_json::from_str(json).map_err(|e| format!("unreadable latest.json: {e}"))?;
    let version =
        parse_version(&raw.version).ok_or_else(|| format!("bad version {:?}", raw.version))?;
    let sha256 = raw.sha256.trim().to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("bad sha256 in latest.json".into());
    }
    Ok(Release { version, sha256 })
}

/// Where the newest release's `latest.json` is.
pub fn manifest_url() -> String {
    format!("https://github.com/{REPO}/releases/latest/download/latest.json")
}

/// Where a release's exe is.
pub fn exe_url(r: &Release) -> String {
    let (a, b, c) = r.version;
    format!("https://github.com/{REPO}/releases/download/v{a}.{b}.{c}/glassgrid.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn versions_parse_with_or_without_a_v() {
        assert_eq!(parse_version("1.0.0"), Some((1, 0, 0)));
        assert_eq!(parse_version("v1.10.2"), Some((1, 10, 2)));
        assert_eq!(parse_version(" 2.0.0 "), Some((2, 0, 0)));
        for bad in ["", "1.0", "1.0.0.0", "1.x.0", "v", "-1.0.0", "1.0.0-beta"] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn newer_compares_numbers_not_text() {
        assert!(parse_version("1.10.0") > parse_version("1.9.9"));
        assert!(parse_version("1.0.1") > parse_version("1.0.0"));
    }

    #[test]
    fn a_release_needs_a_version_and_a_full_sha256() {
        let ok = format!(
            r#"{{"version":"v1.0.1","sha256":"{}"}}"#,
            SHA.to_uppercase()
        );
        assert_eq!(
            parse_release(&ok),
            Ok(Release {
                version: (1, 0, 1),
                sha256: SHA.into()
            })
        );
        for bad in [
            r#"{"version":"1.0.1"}"#.to_string(),
            format!(r#"{{"version":"soon","sha256":"{SHA}"}}"#),
            format!(r#"{{"version":"1.0.1","sha256":"{}"}}"#, &SHA[..63]),
            format!(r#"{{"version":"1.0.1","sha256":"{}g"}}"#, &SHA[..63]),
            "not json".to_string(),
        ] {
            assert!(parse_release(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_exe_comes_from_that_versions_release() {
        let r = Release {
            version: (1, 2, 3),
            sha256: SHA.into(),
        };
        assert_eq!(
            exe_url(&r),
            "https://github.com/mkfadzli/GlassGrid/releases/download/v1.2.3/glassgrid.exe"
        );
    }
}

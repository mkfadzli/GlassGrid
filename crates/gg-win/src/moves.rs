//! The record of every automatic move: `moves.csv` (time,action,from,to), used by "Put back".
use std::io::Write;
use std::path::PathBuf;

/// `%LOCALAPPDATA%\\GlassGrid\\logs\\moves.csv`; inside the scratch folder with `GG_DATA_DIR`.
pub fn path() -> PathBuf {
    let base = std::env::var_os("GG_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(crate::logger::data_dir);
    base.join("logs").join("moves.csv")
}

fn field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// One CSV line (no newline).
pub fn line(time: u64, action: &str, from: &str, to: &str) -> String {
    [time.to_string(), field(action), field(from), field(to)].join(",")
}

#[allow(dead_code)] // read back by "Put back" (next task)
/// Parse a line written by `line`; `None` for anything else.
pub fn parse(l: &str) -> Option<(u64, String, String, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = l.chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                chars.next();
                cur.push('"');
            }
            ('"', _) => quoted = !quoted,
            (',', false) => out.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    let [t, a, f, to]: [String; 4] = out.try_into().ok()?;
    Some((t.parse().ok()?, a, f, to))
}

/// Append one record; failures are logged, never fatal.
pub fn append(action: &str, from: &str, to: &str) {
    let p = path();
    let r = (|| -> std::io::Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)?;
        writeln!(f, "{}", line(crate::store::now_secs(), action, from, to))
    })();
    if let Err(e) = r {
        log::error!("cannot record move in {}: {e}", p.display());
    }
}

#[allow(dead_code)] // read back by "Put back" (next task)
/// Every record, oldest first (unreadable lines skipped).
pub fn read_all() -> Vec<(u64, String, String, String)> {
    std::fs::read_to_string(path())
        .unwrap_or_default()
        .lines()
        .filter_map(parse)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_round_trips_with_commas_and_quotes() {
        let l = line(7, "move", r#"C:\D\a, "b".lnk"#, r"C:\A\x.lnk");
        assert_eq!(
            parse(&l),
            Some((
                7,
                "move".into(),
                r#"C:\D\a, "b".lnk"#.into(),
                r"C:\A\x.lnk".into()
            ))
        );
        assert_eq!(parse("garbage"), None);
    }
}

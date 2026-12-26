//! Icon disk-cache format and keys. Pure logic; the Win32 worker lives in gg-win.

const MAGIC: &[u8; 4] = b"GGI1";
const HEADER: usize = 12;
/// Largest icon edge we ever store (and accept back from disk).
pub const MAX_ICON_PX: u32 = 512;

/// Cache key for an icon of `target` at `px`, invalidated when the file changes.
pub fn cache_key(target: &str, mtime: u64, size: u64, px: u32) -> u64 {
    crate::fnv1a64(format!("{target}|{mtime}|{size}|{px}").as_bytes())
}

/// Serialise a premultiplied BGRA icon: `GGI1`, LE u32 width, LE u32 height, pixels.
pub fn encode(w: u32, h: u32, bgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + bgra.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(bgra);
    out
}

/// Parse a cache file. `None` for anything malformed (the caller re-renders the icon).
pub fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let header = bytes.get(..HEADER)?;
    if &header[..4] != MAGIC {
        return None;
    }
    let w = u32::from_le_bytes(header[4..8].try_into().ok()?);
    let h = u32::from_le_bytes(header[8..12].try_into().ok()?);
    let valid = |d: u32| (1..=MAX_ICON_PX).contains(&d);
    if !valid(w) || !valid(h) || bytes.len() != HEADER + (w * h * 4) as usize {
        return None;
    }
    Some((w, h, bytes[HEADER..].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(w: u32, h: u32) -> Vec<u8> {
        (0..w * h * 4).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn icon_roundtrip() {
        let px = pixels(3, 2);
        let bytes = encode(3, 2, &px);
        assert_eq!(&bytes[..4], b"GGI1");
        assert_eq!(bytes.len(), HEADER + px.len());
        assert_eq!(decode(&bytes), Some((3, 2, px)));
    }

    #[test]
    fn decode_rejects_bad_magic() {
        let mut bytes = encode(1, 1, &[1, 2, 3, 4]);
        bytes[0] = b'X';
        assert_eq!(decode(&bytes), None);
        assert_eq!(decode(b"GG"), None);
    }

    #[test]
    fn decode_rejects_truncated() {
        let bytes = encode(4, 4, &pixels(4, 4));
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(decode(&longer), None);
    }

    #[test]
    fn decode_rejects_oversize() {
        let mut header = Vec::from(*MAGIC);
        header.extend_from_slice(&(MAX_ICON_PX + 1).to_le_bytes());
        header.extend_from_slice(&1u32.to_le_bytes());
        assert_eq!(decode(&header), None);
        let zero = encode(0, 0, &[]);
        assert_eq!(decode(&zero), None);
    }

    #[test]
    fn cache_key_changes_with_mtime_and_px() {
        let base = cache_key(r"C:\a.lnk", 100, 10, 48);
        assert_eq!(base, cache_key(r"C:\a.lnk", 100, 10, 48));
        assert_ne!(base, cache_key(r"C:\a.lnk", 101, 10, 48));
        assert_ne!(base, cache_key(r"C:\a.lnk", 100, 10, 60));
        assert_ne!(base, cache_key(r"C:\a.lnk", 100, 11, 48));
        assert_ne!(base, cache_key(r"C:\b.lnk", 100, 10, 48));
    }
}

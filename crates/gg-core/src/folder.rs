//! Folder boxes: keep a box's items in step with the files in its folder.
use crate::{ItemRef, ItemTarget};

/// The box's items after the folder now holds `listing` (full paths): items still there keep
/// their order and ids, new files are appended sorted by name with new ids, gone files drop out.
/// Paths compare case-insensitively, like the file system.
pub fn reconcile(
    items: &[ItemRef],
    listing: &[String],
    alloc: &mut dyn FnMut() -> u64,
) -> Vec<ItemRef> {
    let key = |s: &str| s.to_lowercase();
    let present: std::collections::HashSet<String> = listing.iter().map(|p| key(p)).collect();
    let mut out: Vec<ItemRef> = items
        .iter()
        .filter(|i| present.contains(&key(i.target.value())))
        .cloned()
        .collect();
    let mut seen: std::collections::HashSet<String> =
        out.iter().map(|i| key(i.target.value())).collect();
    let mut new: Vec<&String> = listing.iter().filter(|p| seen.insert(key(p))).collect();
    new.sort_by_key(|p| key(file_name(p)));
    for p in new {
        out.push(ItemRef {
            id: alloc(),
            target: ItemTarget::Path(p.clone()),
            label: None,
        });
    }
    out
}

fn file_name(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ItemRef, ItemTarget};

    fn item(id: u64, p: &str) -> ItemRef {
        ItemRef {
            id,
            target: ItemTarget::Path(p.into()),
            label: None,
        }
    }
    fn ids(v: &[ItemRef]) -> Vec<(u64, String)> {
        v.iter()
            .map(|i| (i.id, i.target.value().to_string()))
            .collect()
    }

    #[test]
    fn reconcile_keeps_order_appends_new_drops_gone() {
        let items = [item(1, r"C:\F\C.lnk"), item(2, r"C:\F\A.lnk")];
        let listing = [
            r"c:\f\a.lnk".to_string(),
            r"C:\F\D.lnk".into(),
            r"C:\F\b.lnk".into(),
        ];
        let mut next = 10;
        let out = reconcile(&items, &listing, &mut || {
            next += 1;
            next
        });
        assert_eq!(
            ids(&out),
            vec![
                (2, r"C:\F\A.lnk".into()),
                (11, r"C:\F\b.lnk".into()),
                (12, r"C:\F\D.lnk".into())
            ]
        );
    }

    #[test]
    fn reconcile_is_idempotent() {
        let listing = [r"C:\F\x.lnk".to_string(), r"C:\F\y.lnk".into()];
        let mut n = 0;
        let once = reconcile(&[], &listing, &mut || {
            n += 1;
            n
        });
        let twice = reconcile(&once, &listing, &mut || panic!("no new ids"));
        assert_eq!(once, twice);
    }
}

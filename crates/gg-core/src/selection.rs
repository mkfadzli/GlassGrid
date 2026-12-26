//! Desktop-style selection of items in a box: click, Ctrl, Shift, rectangle, arrows.
use std::collections::BTreeSet;

/// Arrow-key direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

impl Arrow {
    /// The arrow for a grid whose items run down the columns: `arrow` with the column length in
    /// place of `cols` then moves Down to the next item and Right one column over.
    pub fn transposed(self) -> Arrow {
        match self {
            Arrow::Left => Arrow::Up,
            Arrow::Up => Arrow::Left,
            Arrow::Right => Arrow::Down,
            Arrow::Down => Arrow::Right,
        }
    }
}

/// Selected item indices, plus the anchor (Shift ranges start here) and the focus (the item the
/// keyboard is on).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    set: BTreeSet<usize>,
    anchor: Option<usize>,
    focus: Option<usize>,
}

impl Selection {
    pub fn click(&mut self, i: usize) {
        self.set = BTreeSet::from([i]);
        self.anchor = Some(i);
        self.focus = Some(i);
    }

    pub fn ctrl_click(&mut self, i: usize) {
        if !self.set.remove(&i) {
            self.set.insert(i);
        }
        self.anchor = Some(i);
        self.focus = Some(i);
    }

    /// Select from the anchor to `i` inclusive (the anchor stays).
    pub fn shift_click(&mut self, i: usize) {
        let a = *self.anchor.get_or_insert(i);
        self.set = (a.min(i)..=a.max(i)).collect();
        self.focus = Some(i);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn select_all(&mut self, n: usize) {
        self.set = (0..n).collect();
    }

    /// Items inside a drag rectangle; `additive` (Ctrl) keeps what was selected.
    pub fn rect(&mut self, indices: &[usize], additive: bool) {
        if !additive {
            self.set.clear();
        }
        self.set.extend(indices.iter().copied());
        if let Some(&first) = indices.first() {
            self.anchor = Some(first);
            self.focus = Some(first);
        }
    }

    /// Move the focus one step on a grid of `cols` columns and `n` items; Shift extends from the
    /// anchor. With nothing focused, the first item is selected.
    pub fn arrow(&mut self, dir: Arrow, cols: u32, n: usize, shift: bool) {
        if n == 0 {
            return;
        }
        let cols = cols.max(1) as usize;
        let target = match self.focus.filter(|&f| f < n) {
            None => 0,
            Some(cur) => match dir {
                Arrow::Left => cur.saturating_sub(1),
                Arrow::Right => (cur + 1).min(n - 1),
                Arrow::Up => cur.checked_sub(cols).unwrap_or(cur),
                Arrow::Down if cur + cols < n => cur + cols,
                // No cell straight below, but a shorter last row exists: go to its last item.
                Arrow::Down if cur / cols < (n - 1) / cols => n - 1,
                Arrow::Down => cur,
            },
        };
        if shift {
            self.shift_click(target);
        } else {
            self.click(target);
        }
    }

    /// Forget indices at or past `n` (files vanished from the folder).
    pub fn retain_len(&mut self, n: usize) {
        self.set.retain(|&i| i < n);
        self.anchor = self.anchor.filter(|&a| a < n);
        self.focus = self.focus.filter(|&f| f < n);
    }

    /// Selected indices, ascending.
    pub fn items(&self) -> Vec<usize> {
        self.set.iter().copied().collect()
    }

    pub fn contains(&self, i: usize) -> bool {
        self.set.contains(&i)
    }

    /// The same items after the list changed from `old` to `new` (item ids by position): the
    /// selection, anchor and focus follow their items; items that are gone drop out.
    pub fn remap(&self, old: &[u64], new: &[u64]) -> Selection {
        let at = |i: usize| old.get(i).and_then(|id| new.iter().position(|n| n == id));
        Selection {
            set: self.set.iter().filter_map(|&i| at(i)).collect(),
            anchor: self.anchor.and_then(at),
            focus: self.focus.and_then(at),
        }
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transposed_arrows_swap_the_axes() {
        assert_eq!(Arrow::Up.transposed(), Arrow::Left);
        assert_eq!(Arrow::Left.transposed(), Arrow::Up);
        assert_eq!(Arrow::Down.transposed(), Arrow::Right);
        assert_eq!(Arrow::Right.transposed(), Arrow::Down);
        // Items flowing down 5 rows: Down is the next item, Right the item 5 further.
        let mut s = Selection::default();
        s.click(1);
        s.arrow(Arrow::Down.transposed(), 5, 12, false);
        assert_eq!(s.items(), vec![2]);
        s.arrow(Arrow::Right.transposed(), 5, 12, false);
        assert_eq!(s.items(), vec![7]);
    }

    #[test]
    fn remap_follows_items_when_the_list_changes() {
        let mut s = Selection::default();
        s.click(1);
        s.ctrl_click(3); // b, d selected; focus d
        let old = [10, 11, 12, 13];
        let new = [12, 11, 14, 13]; // a gone, c moved first, e added
        let r = s.remap(&old, &new);
        assert_eq!(r.items(), vec![1, 3]);
        assert_eq!(r.focus(), Some(3));
        let gone = s.remap(&old, &[10, 12]);
        assert_eq!(gone.items(), Vec::<usize>::new());
        assert_eq!(gone.focus(), None);
    }

    fn sel(s: &Selection) -> Vec<usize> {
        s.items()
    }

    #[test]
    fn click_replaces_and_ctrl_toggles() {
        let mut s = Selection::default();
        s.click(3);
        s.click(5);
        assert_eq!(sel(&s), vec![5]);
        s.ctrl_click(2);
        assert_eq!(sel(&s), vec![2, 5]);
        s.ctrl_click(5);
        assert_eq!(sel(&s), vec![2]);
        assert!(s.contains(2) && !s.contains(5));
    }

    #[test]
    fn shift_selects_from_anchor_both_ways() {
        let mut s = Selection::default();
        s.click(4);
        s.shift_click(7);
        assert_eq!(sel(&s), vec![4, 5, 6, 7]);
        s.shift_click(2);
        assert_eq!(sel(&s), vec![2, 3, 4], "anchor stays at 4");
        s.ctrl_click(9); // ctrl moves the anchor
        s.shift_click(8);
        assert_eq!(sel(&s), vec![8, 9]);
    }

    #[test]
    fn clear_select_all_and_rect() {
        let mut s = Selection::default();
        s.select_all(4);
        assert_eq!(sel(&s), vec![0, 1, 2, 3]);
        s.clear();
        assert!(sel(&s).is_empty());
        s.click(1);
        s.rect(&[5, 6], false);
        assert_eq!(sel(&s), vec![5, 6]);
        s.click(1);
        s.rect(&[5, 6], true);
        assert_eq!(sel(&s), vec![1, 5, 6]);
    }

    #[test]
    fn arrows_move_within_bounds() {
        let mut s = Selection::default();
        // 8 columns, 20 items: rows 0..=2, last row holds 16..=19.
        s.arrow(Arrow::Right, 8, 20, false);
        assert_eq!(sel(&s), vec![0], "nothing focused: first item");
        s.click(15);
        s.arrow(Arrow::Down, 8, 20, false);
        assert_eq!(
            sel(&s),
            vec![19],
            "no cell below 15: clamps to the last item"
        );
        s.click(7);
        s.arrow(Arrow::Right, 8, 20, false);
        assert_eq!(sel(&s), vec![8], "right wraps to the next row");
        s.arrow(Arrow::Up, 8, 20, false);
        assert_eq!(sel(&s), vec![0]);
        s.arrow(Arrow::Up, 8, 20, false);
        assert_eq!(sel(&s), vec![0], "stays at the top");
        s.arrow(Arrow::Left, 8, 20, false);
        assert_eq!(sel(&s), vec![0]);
        s.arrow(Arrow::Right, 8, 20, true);
        s.arrow(Arrow::Right, 8, 20, true);
        assert_eq!(sel(&s), vec![0, 1, 2], "shift extends from the anchor");
        assert_eq!(s.focus(), Some(2));
    }

    #[test]
    fn retain_len_drops_vanished_items() {
        let mut s = Selection::default();
        s.select_all(6);
        s.retain_len(3);
        assert_eq!(sel(&s), vec![0, 1, 2]);
        assert!(s.focus().is_none_or(|f| f < 3));
        s.retain_len(0);
        assert!(sel(&s).is_empty() && s.focus().is_none());
    }
}

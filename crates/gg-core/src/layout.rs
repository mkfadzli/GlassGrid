//! Item grid inside a container: cell positions, scrolling, hit testing, reordering.
//! All values are physical pixels, relative to the container window.

use crate::Rect;

/// Item cells laid out in reading order inside `area` (container-relative, physical px).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemGrid {
    pub area: Rect,
    pub cell_w: i32,
    pub cell_h: i32,
    pub cols: u32,
    /// Rows per column when items run down the columns first; 0 = reading order.
    down_rows: u32,
}

impl ItemGrid {
    pub fn new(area: Rect, cell_w: i32, cell_h: i32) -> Self {
        let cell_w = cell_w.max(1);
        let cols = (area.w / cell_w).max(1) as u32;
        Self {
            area,
            cell_w,
            cell_h: cell_h.max(1),
            cols,
            down_rows: 0,
        }
    }

    /// The same cells for `n` items, filled top to bottom and then left to right, as the desktop
    /// arranges icons. Columns use the box's full height; when every column is full they grow
    /// longer and the box scrolls.
    pub fn flowing_down(self, n: usize) -> Self {
        let fit = (self.area.h / self.cell_h).max(1) as u32;
        let need = n.div_ceil(self.cols as usize) as u32;
        Self {
            down_rows: fit.max(need),
            ..self
        }
    }

    /// Rows per column when flowing down (0 in reading order).
    pub fn rows(&self) -> u32 {
        self.down_rows
    }

    /// (row, col) of an item.
    fn place(&self, index: usize) -> (i32, i32) {
        match self.down_rows as usize {
            0 => {
                let cols = self.cols as usize;
                ((index / cols) as i32, (index % cols) as i32)
            }
            rows => ((index % rows) as i32, (index / rows) as i32),
        }
    }

    /// The item index at (row, col), if that cell can hold one.
    fn index_at(&self, row: usize, col: usize) -> Option<usize> {
        match self.down_rows as usize {
            0 => Some(row * self.cols as usize + col),
            rows => (row < rows).then_some(col * rows + row),
        }
    }

    pub fn cell_rect(&self, index: usize, scroll: i32) -> Rect {
        let (row, col) = self.place(index);
        Rect::new(
            self.area.x + col * self.cell_w,
            self.area.y + row * self.cell_h - scroll,
            self.cell_w,
            self.cell_h,
        )
    }

    pub fn content_height(&self, n: usize) -> i32 {
        match self.down_rows {
            0 => n.div_ceil(self.cols as usize) as i32 * self.cell_h,
            rows => rows as i32 * self.cell_h,
        }
    }

    /// A stored scroll offset made valid for this grid (the box or cell size may have changed).
    pub fn clamp_offset(&self, scroll: i32, n: usize) -> i32 {
        clamp_scroll(scroll, self.max_scroll(n))
    }

    pub fn max_scroll(&self, n: usize) -> i32 {
        (self.content_height(n) - self.area.h).max(0)
    }

    /// (row, col, x offset, y offset inside the cell) for a point, in scrolled content space.
    fn locate(&self, x: i32, y: i32, scroll: i32) -> (usize, usize, i32, i32) {
        let cx = x - self.area.x;
        let cy = (y - self.area.y + scroll).max(0);
        let col = (cx.max(0) / self.cell_w).min(self.cols as i32 - 1);
        (
            (cy / self.cell_h) as usize,
            col as usize,
            cx - col * self.cell_w,
            cy % self.cell_h,
        )
    }

    /// Item under a point, if any.
    pub fn hit(&self, n: usize, x: i32, y: i32, scroll: i32) -> Option<usize> {
        let a = self.area;
        if x < a.x || y < a.y || x >= a.right() || y >= a.bottom() {
            return None;
        }
        let (row, col, _, _) = self.locate(x, y, scroll);
        let i = self.index_at(row, col)?;
        (i < n && x < a.x + self.cols as i32 * self.cell_w).then_some(i)
    }

    /// Where a dragged item would be inserted (0..=n).
    pub fn insert_index(&self, n: usize, x: i32, y: i32, scroll: i32) -> usize {
        let (row, col, off_x, off_y) = self.locate(x, y, scroll);
        let i = match self.down_rows as usize {
            0 => row * self.cols as usize + col + usize::from(off_x >= self.cell_w / 2),
            // Down a column: before or after the cell by the point's height in it.
            rows if row >= rows => (col + 1) * rows,
            rows => col * rows + row + usize::from(off_y >= self.cell_h / 2),
        };
        i.min(n)
    }
}

pub fn clamp_scroll(scroll: i32, max: i32) -> i32 {
    scroll.clamp(0, max.max(0))
}

/// Move `items[from]` to insert position `to` (numbered in the original list). Returns a new list.
pub fn move_within<T: Clone>(items: &[T], from: usize, to: usize) -> Vec<T> {
    let mut v = items.to_vec();
    if from >= v.len() || to == from || to == from + 1 {
        return v;
    }
    let it = v.remove(from);
    let to = if to > from { to - 1 } else { to };
    v.insert(to.min(v.len()), it);
    v
}

/// Move the items at `picked` (any order; out-of-range ignored) to insertion point `to`
/// (an index into the original list), keeping their list order.
pub fn move_many<T: Clone>(items: &[T], picked: &[usize], to: usize) -> Vec<T> {
    let is_picked = |i: usize| picked.contains(&i);
    let moved: Vec<T> = (0..items.len())
        .filter(|&i| is_picked(i))
        .map(|i| items[i].clone())
        .collect();
    let mut rest: Vec<T> = (0..items.len())
        .filter(|&i| !is_picked(i))
        .map(|i| items[i].clone())
        .collect();
    let at = (0..to.min(items.len())).filter(|&i| !is_picked(i)).count();
    rest.splice(at..at, moved);
    rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rect;

    #[test]
    fn flowing_down_fills_each_column_top_to_bottom() {
        // 3 columns × 5 rows fit; 7 items: 5 down the first column, 2 in the second.
        let g = ItemGrid::new(Rect::new(0, 0, 300, 500), 100, 100).flowing_down(7);
        assert_eq!((g.cols, g.rows()), (3, 5));
        assert_eq!(g.cell_rect(4, 0), Rect::new(0, 400, 100, 100));
        assert_eq!(g.cell_rect(5, 0), Rect::new(100, 0, 100, 100));
        assert_eq!(g.content_height(7), 500);
        assert_eq!(g.hit(7, 150, 150, 0), Some(6));
        assert_eq!(g.hit(7, 150, 250, 0), None);
        assert_eq!(g.insert_index(7, 150, 20, 0), 5);
        assert_eq!(g.insert_index(7, 150, 80, 0), 6);
    }

    #[test]
    fn flowing_down_grows_the_columns_when_the_box_is_full() {
        let g = ItemGrid::new(Rect::new(0, 0, 300, 500), 100, 100).flowing_down(20);
        assert_eq!(g.rows(), 7);
        assert_eq!(g.cell_rect(7, 0), Rect::new(100, 0, 100, 100));
        assert_eq!(g.max_scroll(20), 200);
    }

    #[test]
    fn reading_order_is_unchanged() {
        let g = ItemGrid::new(Rect::new(0, 0, 300, 500), 100, 100);
        assert_eq!(g.cell_rect(4, 0), Rect::new(100, 100, 100, 100));
        assert_eq!(g.content_height(7), 300);
    }

    #[test]
    fn move_many_keeps_selected_order_at_insert_point() {
        let v = ['a', 'b', 'c', 'd', 'e'];
        assert_eq!(move_many(&v, &[1, 3], 0), vec!['b', 'd', 'a', 'c', 'e']);
        assert_eq!(move_many(&v, &[1, 3], 5), vec!['a', 'c', 'e', 'b', 'd']);
        assert_eq!(move_many(&v, &[3, 1], 2), vec!['a', 'b', 'd', 'c', 'e']);
        assert_eq!(move_many(&v, &[9], 0), v.to_vec(), "out of range ignored");
    }

    #[test]
    fn clamp_offset_drops_stale_scroll_after_growing() {
        // 8 items fit a 4-column grid with no scrolling: a stale offset of 200 must become 0.
        assert_eq!(g4().clamp_offset(200, 8), 0);
        assert_eq!(g4().clamp_offset(30, 200), 30);
        assert_eq!(g4().clamp_offset(-5, 200), 0);
    }
    fn g4() -> ItemGrid {
        ItemGrid::new(Rect::new(10, 40, 330, 360), 80, 90)
    }

    #[test]
    fn grid_cols_from_width() {
        assert_eq!(g4().cols, 4);
        assert_eq!(ItemGrid::new(Rect::new(0, 0, 50, 90), 80, 90).cols, 1);
    }
    #[test]
    fn cell_rect_reading_order_and_scroll() {
        let g = g4();
        assert_eq!(g.cell_rect(5, 0), Rect::new(90, 130, 80, 90));
        assert_eq!(g.cell_rect(5, 30), Rect::new(90, 100, 80, 90));
    }
    #[test]
    fn content_height_rounds_up_rows() {
        assert_eq!(g4().content_height(0), 0);
        assert_eq!(g4().content_height(5), 180);
    }
    #[test]
    fn max_scroll_zero_when_fits() {
        assert_eq!(g4().max_scroll(8), 0);
    }
    #[test]
    fn max_scroll_200_items() {
        assert_eq!(g4().max_scroll(200), 50 * 90 - 360);
    }
    #[test]
    fn clamp_scroll_bounds() {
        assert_eq!(clamp_scroll(-5, 100), 0);
        assert_eq!(clamp_scroll(500, 100), 100);
        assert_eq!(clamp_scroll(40, 100), 40);
    }
    #[test]
    fn hit_outside_or_past_end_is_none() {
        let g = g4();
        assert_eq!(g.hit(5, 0, 0, 0), None);
        assert_eq!(g.hit(5, 20, 50, 0), Some(0));
        assert_eq!(g.hit(5, 20 + 80 * 2, 50 + 90, 0), None); // index 6 ≥ n
        assert_eq!(g.hit(6, 20 + 80, 50 + 90, 0), Some(5));
        assert_eq!(g.hit(6, 20 + 80, 50 + 90 - 60, 60), Some(5)); // scrolled
    }
    #[test]
    fn insert_index_halves() {
        let g = g4();
        assert_eq!(g.insert_index(6, 10 + 160 + 10, 50, 0), 2);
        assert_eq!(g.insert_index(6, 10 + 160 + 70, 50, 0), 3);
        assert_eq!(g.insert_index(6, 20, 40 + 90 * 3, 0), 6);
        assert_eq!(g.insert_index(6, 10 + 80 * 3 + 70, 140, 0), 6); // right of last item
        assert_eq!(g.insert_index(0, 20, 50, 0), 0);
    }
    #[test]
    fn move_within_forward() {
        assert_eq!(
            move_within(&['a', 'b', 'c', 'd'], 0, 3),
            ['b', 'c', 'a', 'd']
        );
    }
    #[test]
    fn move_within_backward() {
        assert_eq!(
            move_within(&['a', 'b', 'c', 'd'], 3, 0),
            ['d', 'a', 'b', 'c']
        );
    }
    #[test]
    fn move_within_noop() {
        let v = ['a', 'b', 'c'];
        assert_eq!(move_within(&v, 1, 1), v);
        assert_eq!(move_within(&v, 1, 2), v);
        assert_eq!(move_within(&v, 5, 0), v); // out-of-range source ignored
    }
}

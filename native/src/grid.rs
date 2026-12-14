pub const SLOT_COUNT: usize = 6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    One,
    Two,
    Four,
    Six,
}

impl Layout {
    pub const ALL: [Self; 4] = [Self::One, Self::Two, Self::Four, Self::Six];

    fn dimensions(self) -> (i32, i32) {
        match self {
            Self::One => (1, 1),
            Self::Two => (2, 1),
            Self::Four => (2, 2),
            Self::Six => (3, 2),
        }
    }

    pub fn count(self) -> usize {
        let (columns, rows) = self.dimensions();
        (columns * rows) as usize
    }

    pub fn containing(slot: usize) -> Self {
        Self::ALL
            .into_iter()
            .find(|layout| slot < layout.count())
            .expect("slot must be in the grid")
    }

    pub fn tiles(self, width: i32, height: i32) -> impl Iterator<Item = Rect> {
        let (columns, rows) = self.dimensions();
        (0..rows).flat_map(move |row| {
            (0..columns).map(move |column| {
                let x = width * column / columns;
                let y = height * row / rows;
                Rect {
                    x,
                    y,
                    width: width * (column + 1) / columns - x,
                    height: height * (row + 1) / rows - y,
                }
            })
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub fn open_slot(current: usize, occupied: [bool; SLOT_COUNT]) -> Option<usize> {
    if !occupied[current] {
        Some(current)
    } else {
        occupied.into_iter().position(|used| !used)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_layouts_cover_odd_sized_grid_exactly_once() {
        for layout in Layout::ALL {
            let tiles: Vec<_> = layout.tiles(17, 11).collect();
            assert_eq!(tiles.len(), layout.count());
            for x in 0..17 {
                for y in 0..11 {
                    assert_eq!(
                        tiles
                            .iter()
                            .filter(|r| (r.x..r.x + r.width).contains(&x)
                                && (r.y..r.y + r.height).contains(&y))
                            .count(),
                        1
                    );
                }
            }
        }
    }

    #[test]
    fn six_uses_three_columns_and_two_rows_in_slot_order() {
        let origins: Vec<_> = Layout::Six.tiles(900, 600).map(|r| (r.x, r.y)).collect();
        assert_eq!(
            origins,
            [(0, 0), (300, 0), (600, 0), (0, 300), (300, 300), (600, 300)]
        );
    }

    #[test]
    fn add_prefers_active_empty_slot_and_expands_only_when_needed() {
        let occupied = [true, false, true, true, false, false];
        assert_eq!(open_slot(4, occupied), Some(4));
        assert_eq!(open_slot(0, occupied), Some(1));
        assert_eq!(open_slot(0, [true; SLOT_COUNT]), None);
        assert_eq!(Layout::containing(0), Layout::One);
        assert_eq!(Layout::containing(1), Layout::Two);
        assert_eq!(Layout::containing(3), Layout::Four);
        assert_eq!(Layout::containing(4), Layout::Six);
    }
}

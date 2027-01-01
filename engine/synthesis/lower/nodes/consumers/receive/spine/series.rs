//! Axes of the production columns. Opposite banks share a central seam.
//! Positions in the rotated bank are measured from the far end of the row.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Series<'a> {
    pub centers: &'a [i32],
    pub pitch: i32,
    pub count: usize,
    pub axis: Option<i32>,
}

impl Series<'_> {
    pub fn first_half(self) -> usize {
        if self.axis.is_some() {
            self.count / 2
        } else {
            self.count
        }
    }

    pub fn x(self, i: usize, relative: i32) -> i32 {
        if let Some(end) = self.axis {
            if i >= self.first_half() {
                return end - (self.count - 1 - i) as i32 * self.pitch - relative;
            }
        }
        self.centers
            .get(i)
            .copied()
            .unwrap_or(i as i32 * self.pitch)
            + relative
    }

    /// A rotated copy must not cover any reserved hand contact. The right
    /// contour of row y faces the right contour of row -y in the other half.
    pub fn close(
        &mut self,
        block: &mut Block,
        rows: &mut [Vec<P>; 2],
        minimum: i32,
        receiver: &str,
    ) -> Option<()> {
        let b = &block.cell.board;
        let mut right = BTreeMap::new();
        for &P(x, y) in b.occ.keys().chain(&b.reserved) {
            right
                .entry(y)
                .and_modify(|v: &mut i32| *v = (*v).max(x))
                .or_insert(x);
        }
        let axis = right
            .iter()
            .filter_map(|(&y, x)| Some(*x + right.get(&(-y))? + 1))
            .max()?
            .max(minimum);
        let mut second = turned(block)?;
        for e in &mut second.cell.board.entities {
            if e.name == receiver {
                e.d = N;
            }
        }
        append(block, second, P(axis + 1, 1))?;
        let [a, b] = rows.clone();
        for (row, source) in rows.iter_mut().zip([b, a]) {
            row.extend(source.iter().rev().map(|&P(x, y)| P(axis - x, -y)));
        }
        self.axis = Some(axis);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_reach_their_own_pickups() {
        let row = Series {
            centers: &[],
            pitch: 11,
            count: 6,
            axis: Some(63),
        };
        let east = (0..6).map(|i| row.x(i, 3)).collect::<Vec<_>>();
        assert_eq!(east, [3, 14, 25, 38, 49, 60]);
        for i in 0..3 {
            assert_eq!(row.x(i, -2) + row.x(5 - i, -2), 63);
        }
    }
}

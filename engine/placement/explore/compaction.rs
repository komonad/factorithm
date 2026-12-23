//! Contract the delivery face and the intake face on different cuts.
//! Each production row keeps its pins. Junctions and routes are rebuilt.
use super::*;
use crate::board::P;

pub(in crate::placement) const STEPS: usize = 12;

#[derive(Clone, Copy)]
struct Row {
    id: usize,
    a: P,
    z: P,
    shift: P,
}
impl Row {
    fn width(&self) -> i32 {
        self.z.0 - self.a.0
    }
    fn overlaps(&self, b: &Self) -> bool {
        self.a.0 + self.shift.0 < b.z.0 + b.shift.0 && b.a.0 + b.shift.0 < self.z.0 + self.shift.0
    }
}

fn center(rows: &mut [Row], left: i32, right: i32, gentle: bool) {
    let mut openings = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let (mut l, mut r) = (left, right);
        for other in rows.iter() {
            if other.z.1 <= row.a.1 || other.a.1 >= row.z.1 {
                continue;
            }
            if other.z.0 <= row.a.0 {
                l = l.max(other.z.0);
            }
            if other.a.0 >= row.z.0 {
                r = r.min(other.a.0);
            }
        }
        if l == left || r == right {
            continue;
        }
        let gap = (r - row.z.0) - (row.a.0 - l);
        if gap.abs() >= 5 {
            openings.push((gap, i));
        }
    }
    // Spend the large translation on the most asymmetric gap. Limit other
    // displacements to preserve entry tracks on either side of the row.
    openings.sort_by_key(|(d, i)| (std::cmp::Reverse(d.abs()), rows[*i].id));
    let Some(&(_, first)) = openings.first() else {
        return;
    };
    for (gap, i) in openings {
        let half = (gap.abs() + 1) / 2;
        let amount = if gentle {
            if gap.signum() != rows[first].shift.0.signum() && i != first {
                continue;
            }
            half.min(rows[i].width() / 2)
        } else if i == first {
            half
        } else {
            2
        };
        rows[i].shift.0 = gap.signum() * amount;
    }
}

fn contract(rows: &mut [Row], variant: usize) -> Option<P> {
    let left = rows.iter().map(|r| r.a.0).min()?;
    let right = rows.iter().map(|r| r.z.0).max()?;
    let top = rows.iter().map(|r| r.a.1).min()?;
    let bottom = rows.iter().map(|r| r.z.1).max()?;
    rows.sort_unstable_by_key(|r| (r.a.1, r.id));
    let exits = rows
        .iter()
        .filter(|r| r.z.0 >= right - 1)
        .collect::<Vec<_>>();
    let mut cuts = exits
        .windows(2)
        .filter_map(|p| (p[0].z.1 < p[1].a.1).then_some(p[1].a.1))
        .collect::<Vec<_>>();
    if cuts.len() > 1 {
        cuts.pop();
    }
    let stage = variant / 2;
    let count = cuts.len().min(4).saturating_sub(usize::from(stage >= 4));
    if count == 0 {
        return None;
    }
    let cuts = &cuts[cuts.len() - count..];
    let depth = count as i32;
    let gentle = matches!(stage, 0 | 1 | 3 | 5);
    center(rows, left, right, gentle);
    for i in 0..rows.len() {
        let row = rows[i];
        let mut shift = if row.a.0 < (left + right) / 2 {
            depth.min(row.a.1 - top)
        } else {
            cuts.partition_point(|&p| p < row.z.1) as i32
        };
        // Small islands can float between the two packing fronts.
        if row.width() * 7 <= right - left {
            shift = shift.min(((row.z.1 - top) * depth + bottom - top - 1) / (bottom - top));
        }
        for other in &rows[..i] {
            if !row.overlaps(other) {
                continue;
            }
            let gap = row.a.1 - other.z.1;
            if gap < 0 {
                return None;
            }
            let mut reserve = i32::from(gap >= 2);
            if gentle && stage >= 2 && row.a.0 <= left + 2 && gap >= 2 {
                reserve = if other.a.1 == top { 2 } else { 0 };
            }
            shift = shift.min(-other.shift.1 + gap - reserve);
        }
        rows[i].shift.1 = -shift;
    }
    // Rebuild the exits on a narrower face. Nearby intermediate rows can
    // follow their consumers, or retain their channels on the intake side.
    let across = stage < 2;
    if across {
        for row in rows {
            if row.z.0 >= right - 1 || (stage == 0 && row.a.0 + row.shift.0 >= (left + right) / 2) {
                row.shift.0 -= 1;
            }
        }
    }
    Some(P(i32::from(across), depth))
}

pub(in crate::placement) fn apply(
    g: &Graph,
    order: &[usize],
    offsets: &mut [P],
    size: &mut P,
    variant: usize,
) -> Answer<()> {
    let mut rows = order
        .iter()
        .filter_map(|&id| {
            let b = &g.blocks[id].cell.board;
            if !b.entities.iter().any(|e| !e.recipe.is_empty()) {
                return None;
            }
            let (a, z) = b.production_bounds()?;
            Some(Row {
                id,
                a: a + offsets[id],
                z: z + offsets[id],
                shift: P::default(),
            })
        })
        .collect::<Vec<_>>();
    let delta = contract(&mut rows, variant).ok_or("末端生产排之间没有可压缩的通道")?;
    for row in rows {
        offsets[row.id] = offsets[row.id] + row.shift;
    }
    *size = *size - delta;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: usize, x: i32, y: i32, w: i32, h: i32) -> Row {
        Row {
            id,
            a: P(x, y),
            z: P(x + w, y + h),
            shift: P::default(),
        }
    }

    #[test]
    fn both_edges_contract_without_reordering_the_terminals() {
        let mut r = [
            row(0, 1, 2, 15, 5),
            row(1, 1, 11, 14, 6),
            row(2, 31, 2, 10, 4),
            row(3, 31, 7, 10, 5),
            row(4, 28, 14, 13, 4),
            row(5, 29, 20, 12, 6),
            row(6, 24, 7, 5, 5),
        ];
        let mut reversed = r;
        reversed.reverse();
        assert_eq!(contract(&mut r, 0), Some(P(1, 2)));
        assert_eq!(contract(&mut reversed, 0), Some(P(1, 2)));
        for i in 0..r.len() {
            assert_eq!(r[i].id, reversed[i].id);
            assert_eq!(r[i].shift, reversed[i].shift);
            let a = r[i];
            for z in &r[..i] {
                assert!(!a.overlaps(z) || z.z.1 + z.shift.1 <= a.a.1 + a.shift.1);
            }
        }
        let movement = |id| r.iter().find(|s| s.id == id).unwrap().shift;
        assert_eq!(movement(0), P(0, 0));
        assert_eq!(movement(5), P(-1, -2));
        assert!(movement(6).0 < 0);
    }
    #[test]
    fn a_touching_delivery_bank_has_no_removable_aisle() {
        let mut rows = [row(0, 5, 2, 4, 5), row(1, 5, 7, 4, 5)];
        assert_eq!(contract(&mut rows, 0), None);
    }
}

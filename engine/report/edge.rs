//! A peripheral route can enclose an empty strip along another run even
//! when both routes are inside the existing equipment bounds.
use super::*;

pub(super) fn measure(b: &Board, lo: P, hi: P) -> (usize, usize, [usize; 4]) {
    let size = hi - lo;
    let (w, h) = (size.0.max(0) as usize, size.1.max(0) as usize);
    if w == 0 || h == 0 {
        return (0, 0, [0; 4]);
    }
    let mut mask = vec![0u8; w * h];
    let mut marked = vec![false; mask.len()];
    for e in &b.entities {
        if e.external() || e.is_pole() || e.name == "lightning-rod" || e.name == POWER {
            continue;
        }
        let route = e.name.ends_with("belt")
            || e.name.ends_with("splitter")
            || matches!(
                e.name.as_str(),
                "pipe" | "pipe-to-ground" | "overflow-valve" | "pump"
            );
        for p in e.tiles().map(|q| q - lo).filter(|q| q.inside(size)) {
            mask[p.index(size.0)] = if route { 1 } else { 2 };
        }
    }
    let mut longest = 0;
    let mut sides = [0; 4];
    for (d, area) in sides.iter_mut().enumerate() {
        let (across, depth) = if d % 2 == 0 { (w, h) } else { (h, w) };
        let point = |i: usize, t: usize| match d {
            0 => t * w + i,
            1 => i * w + w - 1 - t,
            2 => (h - 1 - t) * w + i,
            _ => i * w + t,
        };
        let mut runs = Vec::with_capacity(across);
        for i in 0..across {
            let at = |t| mask[point(i, t)];
            let run = (|| {
                let start = (0..depth).find(|&t| at(t) > 0)?;
                if at(start) != 1 {
                    return None;
                }
                let gap = (start + 1..depth).find(|&t| at(t) != 1)?;
                if at(gap) != 0 {
                    return None;
                }
                let end = (gap + 1..depth).find(|&t| at(t) > 0)?;
                Some((gap, end))
            })();
            runs.push(run);
        }
        let mut begin = 0;
        for group in runs.chunk_by(|a, b| a.map(|q| q.0) == b.map(|q| q.0)) {
            if group.len() > 1 && group[0].is_some() {
                longest = longest.max(group.len());
                for (i, &(a, z)) in group.iter().flatten().enumerate() {
                    *area += z - a;
                    for t in a..z {
                        marked[point(i + begin, t)] = true;
                    }
                }
            }
            begin += group.len();
        }
    }
    (marked.iter().filter(|&&b| b).count(), longest, sides)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opposite_edges_count_the_same_gap_once() {
        for rows in 0..4 {
            let mut b = Board::default();
            for x in 0..12 {
                b.pipe(P(x, 0), "water").unwrap();
                b.belt(P(x, rows + 1), E).unwrap();
            }
            for _ in 0..4 {
                let (a, z) = b.bounds();
                let (n, span, _) = measure(&b, a, z);
                assert_eq!(n, 12 * rows as usize);
                assert_eq!(span, if rows > 0 { 12 } else { 0 });
                b.rotate_cw();
            }
        }
    }
}

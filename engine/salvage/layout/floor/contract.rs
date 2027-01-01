//! Compact the assembled floor before belt negotiation. Each production cell
//! translates as one object. A shared beacon is another object, constrained
//! by the reach rectangles of every machine that it currently supplies.
use super::*;
use crate::solver::shift::Cut;

struct Strip {
    rows: Vec<Vec<(i32, usize)>>,
    range: Vec<Option<(i32, i32)>>,
    fixed: usize,
    pads: usize,
}

impl Strip {
    fn new(height: usize, cells: usize, pads: usize) -> Self {
        Self {
            rows: vec![Vec::new(); height],
            range: vec![None; cells + pads + 1],
            fixed: cells + pads,
            pads: cells,
        }
    }
    fn mark(&mut self, id: usize, p: P) -> Option<()> {
        self.rows
            .get_mut(usize::try_from(p.1).ok()?)?
            .push((p.0, id));
        let ext = self.range[id].get_or_insert((p.0, p.0));
        ext.0 = ext.0.min(p.0);
        ext.1 = ext.1.max(p.0);
        Some(())
    }
    fn limits(&mut self, cut: &mut Cut, clearance: i32, radius: i32) -> Option<()> {
        let end = self.fixed + 1;
        let extent = self.range.iter().flatten().map(|r| r.1).max()?;
        cut.restrict(self.fixed, 0, 0);
        cut.restrict(end, -radius, 0);
        cut.price(end, 8 * self.rows.len() as i64);
        for (id, &span) in self.range.iter().enumerate() {
            let Some((first, last)) = span else {
                continue;
            };
            if id != self.fixed {
                cut.restrict(id, (1 - first).min(0), radius);
                cut.net(&[(Some(id), 0), (None, 0)], 1);
            }
            cut.separate(id, end, extent - last);
        }
        let mut slack = BTreeMap::<(usize, usize), i32>::new();
        for row in &mut self.rows {
            row.sort_unstable();
            for pair in row.windows(2) {
                let [(left, i), (right, j)] = *pair else {
                    unreachable!()
                };
                if i == j {
                    continue;
                }
                if left == right {
                    // A one-tile through transfer has the same approach at
                    // both ends. Keeping that coincidence preserves its pin.
                    slack.insert((j, i), 0);
                }
                let free = if i >= self.pads && i < self.fixed && j >= self.pads && j < self.fixed {
                    0
                } else {
                    clearance
                };
                let gap = (right - left - 1 - free).max(0);
                if gap < 2 * radius {
                    let entry = slack.entry((i, j)).or_insert(gap);
                    *entry = (*entry).min(gap);
                }
            }
        }
        for ((i, j), s) in slack {
            cut.separate(i, j, s);
        }
        Some(())
    }
}

fn retain(cut: &mut Cut, id: usize, q: P, owner: usize, lo: P, hi: P) {
    if id == owner || q.0 < lo.0 || q.0 > hi.0 || q.1 < lo.1 || q.1 > hi.1 {
        return;
    }
    cut.separate(id, owner, hi.0 - q.0);
    cut.separate(owner, id, q.0 - lo.0);
}

fn pin_coverage(cut: &mut Cut, sites: &[(usize, P)], units: &[(&Board, P)], fixed: usize) {
    let reach = data().beacon.reach + 1;
    for (i, &(board, by)) in units.iter().enumerate() {
        let owner = if i == units.len() - 1 { fixed } else { i };
        for e in &board.entities {
            if !e.production_site() || e.name == BEACON {
                continue;
            }
            let corner = e.pos + by - P(e.size.0 / 2, e.size.1 / 2);
            let lo = corner - P(reach, reach);
            let hi = corner + e.size + P(reach - 1, reach - 1);
            for &(site, at) in sites {
                retain(cut, site, at, owner, lo, hi);
            }
        }
    }
}

fn pack(
    strip: &mut Strip,
    units: &[(&Board, P)],
    pads: &[P],
    nets: &[Vec<Net>],
    clearance: i32,
) -> Option<Vec<i32>> {
    let radius = units
        .iter()
        .map(|(b, _)| b.bounds().1 .0 - b.bounds().0 .0)
        .max()?
        .clamp(3, 16);
    let mut cut = Cut::new(strip.fixed + 2, radius);
    let mut sites = pads
        .iter()
        .enumerate()
        .map(|(i, &p)| (i + strip.pads, p))
        .collect::<Vec<_>>();
    for (i, &(b, by)) in units.iter().enumerate() {
        let owner = if i == units.len() - 1 { strip.fixed } else { i };
        sites.extend(
            b.entities
                .iter()
                .filter(|e| e.name == BEACON)
                .map(|e| (owner, e.pos + by)),
        );
    }
    for &(i, q) in &sites {
        if i >= strip.pads && i < strip.fixed {
            for p in square(q, 3) {
                strip.mark(i, p)?;
            }
        }
    }
    strip.limits(&mut cut, clearance, radius)?;
    pin_coverage(&mut cut, &sites, units, strip.fixed);
    // Preserve the cadence of touching towers even if the whole strip
    // moves. A broken contact costs less than another column of factory.
    let map = sites
        .iter()
        .map(|&(id, p)| (p, id))
        .collect::<BTreeMap<_, _>>();
    for &(id, p) in &sites {
        for d in [E, S] {
            if let Some(&next) = map.get(&p.step(d, 3)) {
                if next != id {
                    cut.net(&[(Some(id), 0), (Some(next), 0)], 4);
                }
            }
        }
    }
    for (i, links) in nets.iter().enumerate() {
        for l in links {
            let x = (l.origin + units[i].1).0;
            let y = (l.target + l.other.map_or(P::default(), |j| units[j].1)).0;
            cut.net(&[(Some(i), x), (l.other, y)], 3);
        }
    }
    cut.solve()
}

pub(super) fn tighten(
    job: &Job,
    plan: &Plan,
    trial: usize,
    graph: &Graph,
    base: &Board,
    p: &Placement,
    ends: &[(usize, usize)],
    shapes: &[Shape],
    grid: &[Slot],
    size: P,
    offsets: &mut [P],
    nets: &[Vec<Net>],
    clearance: i32,
) -> Option<P> {
    let mut strip = Strip::new(size.1 as usize, shapes.len(), 0);
    let mut mask = grid.to_vec();
    let mut board = base.clone();
    let mut units = Vec::with_capacity(shapes.len() + 1);
    for (i, (shape, &at)) in shapes.iter().zip(offsets.iter()).enumerate() {
        let b = &graph.blocks[i].cell.board;
        crate::placement::append(&mut board, b, at).ok()?;
        units.push((b, at));
        shape.write(&mut mask, size, at, -1);
        for &q in shape.solid.iter().chain(&shape.clear) {
            strip.mark(i, q + at)?;
        }
    }
    units.push((base, P::default()));
    let mut links = p.links.clone();
    for (l, &(i, j)) in links.iter_mut().zip(ends) {
        l.from = l.from.shift(offsets[i] - p.offsets[i]);
        l.to = l.to.shift(offsets[j] - p.offsets[j]);
    }
    let view = Placement {
        b: board,
        size,
        links,
        offsets: offsets.to_vec(),
        rebalanced: p.rebalanced,
    };
    let pads = crate::towers::coverage(job, plan, trial, graph, &view).pads;
    strip.fixed += pads.len();
    strip.range.resize(strip.fixed + 1, None);
    for (idx, s) in mask.iter().enumerate() {
        if s.solid > 0 || s.clear > 0 {
            strip.mark(strip.fixed, P(idx as i32 % size.0, idx as i32 / size.0))?;
        }
    }
    let shifts = pack(&mut strip, &units, &pads, nets, clearance)?;
    if shifts[..shapes.len()].iter().all(|&x| x == 0) {
        return None;
    }
    for (i, s) in shapes.iter().enumerate() {
        let at = offsets[i] + P(shifts[i], 0);
        for &(q, d, id) in &s.sockets {
            let t = (q + at).step(d, 1);
            if !t.inside(size) {
                continue;
            }
            let other = mask[t.index(size.0)].liquid[(d ^ 2) as usize];
            if other != 0 && other != id {
                return None;
            }
        }
        s.write(&mut mask, size, at, 1);
    }
    let mut limit = P::default();
    for (j, &q) in pads.iter().enumerate() {
        let center = q + P(shifts[shapes.len() + j], 0);
        limit.0 = limit.0.max(center.0 + 2);
        limit.1 = limit.1.max(center.1 + 2);
    }
    for (at, dx) in offsets.iter_mut().zip(&shifts) {
        at.0 += dx;
    }
    Some(limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_shared_pad_can_move_without_pulling_both_rows() {
        let mut strip = Strip::new(5, 2, 1);
        for p in square(P(5, 2), 3) {
            strip.mark(2, p).unwrap();
        }
        strip.mark(0, P(2, 0)).unwrap();
        strip.mark(1, P(10, 4)).unwrap();
        strip.mark(strip.fixed, P(0, 0)).unwrap();
        let mut cut = Cut::new(5, 9);
        strip.limits(&mut cut, 0, 9).unwrap();
        cut.restrict(0, 0, 0);
        retain(&mut cut, 2, P(5, 2), 0, P(1, 0), P(5, 4));
        retain(&mut cut, 2, P(5, 2), 1, P(5, 0), P(10, 4));
        let delta = cut.solve().unwrap();
        assert_eq!(delta[0], 0);
        assert!(delta[1] < delta[2] && delta[2] < 0);
        assert!(delta[2] >= delta[1] && delta[2] <= delta[1] + 5);
    }
    #[test]
    fn a_critical_row_can_push_an_entire_bank() {
        let mut strip = Strip::new(2, 3, 0);
        for (i, x) in [5, 7, 9, 0].into_iter().enumerate() {
            strip.mark(i, P(x, 0)).unwrap();
        }
        let mut cut = Cut::new(5, 9);
        strip.limits(&mut cut, 1, 9).unwrap();
        let delta = cut.solve().unwrap();
        assert_eq!(&delta[..4], &[-3, -3, -3, 0]);
    }
}

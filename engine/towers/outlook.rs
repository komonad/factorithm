//! A bound on service before competing rows share the available pads.
//! In a strip at most three tiles high, anchors fewer than three columns
//! apart exclude one another. A partition into strips gives an upper
//! bound even though anchors on opposite sides can still collide.
use super::*;

fn strips(points: &[P]) -> usize {
    let mut rows = points.to_vec();
    rows.sort_unstable_by_key(|&P(x, y)| (y, x));
    let mut bounds = vec![0];
    let mut columns = Vec::new();
    let mut end = 0;
    while end < rows.len() {
        let y = rows[end].1;
        while end < rows.len() && rows[end].1 == y {
            end += 1;
        }
        columns.clear();
        let mut first = end;
        let mut best = usize::MAX;
        while first > 0 && rows[first - 1].1 + 3 > y {
            let bottom = rows[first - 1].1;
            while first > 0 && rows[first - 1].1 == bottom {
                first -= 1;
                columns.push(rows[first].0);
            }
            columns.sort_unstable();
            let mut value = bounds[first];
            let mut next = i32::MIN;
            for &x in &columns {
                if x >= next {
                    value += 1;
                    next = x + 3;
                }
            }
            best = best.min(value);
        }
        bounds.resize(end + 1, best);
    }
    bounds[rows.len()]
}

fn bound(points: &[P]) -> usize {
    let vertical = points.iter().map(|p| P(p.1, p.0)).collect::<Vec<_>>();
    strips(points).min(strips(&vertical))
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct Outlook {
    worst: u32,
    deficit: u32,
    tight: usize,
}

pub(crate) fn outlook(board: &Board, size: P, plan: &Plan, cell: &Cell, offset: P) -> Outlook {
    let m = Model::new(
        board,
        size,
        &[],
        plan,
        std::slice::from_ref(cell),
        &[offset],
    );
    let mut sites = vec![vec![]; m.clients.len()];
    for s in &m.sites {
        for &id in &s.ids {
            sites[id].push(s.pos);
        }
    }
    let mut supply = vec![0.; m.groups.len()];
    let mut spare = supply.clone();
    for (i, client) in m.clients.iter().enumerate() {
        let extra = bound(&sites[i]);
        let n = m.fixed[i] + extra;
        supply[client.group] += client.rate(&m.speeds, n);
        spare[client.group] += client.rate(&m.speeds, n - usize::from(extra > 0));
    }
    let mut result = Outlook {
        worst: 0,
        deficit: 0,
        tight: 0,
    };
    for (i, &demand) in m.demand.iter().enumerate() {
        let short = ((1. - supply[i] / demand.max(EPS)).max(0.) * 10000.).round() as u32;
        result.worst = result.worst.max(short);
        result.deficit = result.deficit.saturating_add(short);
        result.tight += usize::from(spare[i] + EPS < demand);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_bound_allows_offset_rows_and_does_not_undercount() {
        let sites = [
            P(-3, -1),
            P(-2, -1),
            P(0, 0),
            P(-1, 1),
            P(2, 1),
            P(4, 1),
            P(-2, 3),
            P(2, 4),
        ];
        let mut maximum = vec![0usize; 1 << sites.len()];
        for mask in 0..maximum.len() {
            let subset = sites
                .iter()
                .enumerate()
                .filter_map(|(i, &p)| (mask & (1 << i) != 0).then_some(p))
                .collect::<Vec<_>>();
            let mut result = 0;
            for (i, &p) in sites.iter().enumerate() {
                if mask & (1 << i) == 0 {
                    continue;
                }
                let mut rest = mask;
                for (j, &q) in sites.iter().enumerate() {
                    if (p.0 - q.0).abs().max((p.1 - q.1).abs()) < 3 {
                        rest &= !(1 << j);
                    }
                }
                result = result.max(1 + maximum[rest]);
            }
            maximum[mask] = result;
            assert!(bound(&subset) >= result);
        }
        assert_eq!(bound(&[P(0, 0), P(1, 2), P(2, 2)]), 1);
        assert_eq!(bound(&[P(0, 0), P(3, 2), P(6, 0)]), 3);
    }
}

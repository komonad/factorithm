//! Search equivalent field positions along repeated station axes while
//! the service corridors are still open. Each assignment is atomic, so a
//! destination may use space released by another tower on the same row.
use super::*;
use crate::regularity::periods;
use std::cmp::Reverse;

struct Line {
    sites: Vec<P>,
    owners: Vec<Vec<usize>>,
}

fn lines(vars: &[Beacon]) -> Vec<Line> {
    let mut sites = BTreeMap::<P, Vec<usize>>::new();
    let mut rhythms = BTreeSet::new();
    for (i, v) in vars.iter().enumerate() {
        for &p in &v.options {
            sites.entry(p).or_default().push(i);
        }
    }
    for axis in [false, true] {
        let mut rows = BTreeMap::<i32, Vec<i32>>::new();
        for v in vars {
            let P(x, y) = v.old;
            let (a, b) = if axis { (y, x) } else { (x, y) };
            rows.entry(b).or_default().push(a);
        }
        for series in rows.values_mut() {
            series.sort_unstable();
            for stride in [1, 2] {
                for pair in series.windows(stride + 1) {
                    let d = pair[stride] - pair[0];
                    rhythms.insert(if axis { P(0, d) } else { P(d, 0) });
                }
            }
        }
    }
    let mut result = vec![];
    for step in rhythms {
        for &start in sites.keys() {
            if sites.contains_key(&(start - step)) {
                continue;
            }
            let mut p = start;
            let mut line = Line {
                sites: vec![],
                owners: vec![],
            };
            let mut active = 0;
            while let Some(ids) = sites.get(&p) {
                let mut ids = ids.clone();
                ids.sort_by_key(|&i| vars[i].old.distance(p));
                active += usize::from(p == vars[ids[0]].old);
                line.owners.push(ids);
                line.sites.push(p);
                p = p + step;
            }
            let n = line.sites.len();
            if n >= 3 && active != n && active >= 2 {
                result.push(line);
            }
        }
    }
    result.sort_by_key(|l| Reverse(l.sites.len()));
    result
}

fn placements(line: &Line, vars: &[Beacon], old: &BTreeSet<P>) -> Vec<Vec<(usize, P)>> {
    let mut wave = vec![(0, Vec::<(usize, P)>::new())];
    for (&p, options) in line.sites.iter().zip(&line.owners) {
        let mut next = vec![];
        for (cost, moves) in wave {
            for &i in options {
                if moves.iter().any(|(id, _)| *id == i) {
                    continue;
                }
                let mut steps = moves.clone();
                steps.push((i, p));
                next.push((cost + vars[i].old.distance(p), steps));
            }
        }
        next.sort_unstable();
        next.truncate(12);
        wave = next;
        if wave.is_empty() {
            break;
        }
    }
    let mut candidates = vec![];
    for (_, mut allocation) in wave {
        allocation.retain(|&(i, p)| vars[i].old != p);
        let released = allocation
            .iter()
            .map(|&(i, _)| vars[i].old)
            .collect::<BTreeSet<_>>();
        if allocation
            .iter()
            .all(|&(_, p)| square(p, 5).all(|q| !old.contains(&q) || released.contains(&q)))
        {
            candidates.push(allocation);
        }
    }
    candidates
}

pub(crate) fn complete(b: &mut Board, protect: &BTreeSet<P>) -> Vec<[i32; 4]> {
    let mut vars = choices(b, data().beacon.reach + 1, true);
    let mut occupied = BTreeSet::new();
    for v in &mut vars {
        occupied.insert(v.old);
        v.options.retain(|&p| {
            p == v.old || square(p, 3).all(|q| !protect.contains(&q) && !b.reserved.contains(&q))
        });
    }
    let fixed = spans(b);
    let mut changes = vec![];
    let mut best = periods(&occupied);
    for line in lines(&vars) {
        let mut selected = None;
        for moves in placements(&line, &vars, &occupied) {
            let mut trial = occupied.clone();
            for &(i, _) in &moves {
                trial.remove(&vars[i].old);
            }
            for &(_, p) in &moves {
                trial.insert(p);
            }
            if fixed.iter().any(|s| s.is_disjoint(&trial)) {
                continue;
            }
            let score = periods(&trial);
            if (score.links, score.sites) > (best.links, best.sites)
                && score.longest >= best.longest
            {
                best = score;
                selected = Some((moves, trial));
            }
        }
        if let Some((moves, trial)) = selected {
            occupied = trial;
            for (i, p) in moves {
                vars[i].old = p;
            }
        }
    }
    let mut moves = Vec::new();
    for v in vars {
        let a = b.entities[v.id].pos;
        if a != v.old {
            moves.push((v.id, v.old));
            changes.push([a.0, a.1, v.old.0, v.old.1]);
        }
    }
    apply_moves(b, &moves);
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completing_a_row_preserves_receivers_and_reserved_contacts() {
        let mut b = Board::default();
        for x in [4, 10, 16, 22] {
            b.add("assembling-machine-3", P(x, 8), N, serde_json::json!({}))
                .unwrap();
            b.beacon(P(x, if x == 16 { 3 } else { 4 })).unwrap();
        }
        let before = |board: &Board| {
            [4, 10, 16, 22].map(|x| crate::towers::coverage_on(board, P(x, 8), P(3, 3)))
        };
        let counts = before(&b);
        let mut protected = b.clone();
        let changes = complete(&mut b, &BTreeSet::new());
        assert_eq!(changes, vec![[16, 3, 16, 4]]);
        assert_eq!(before(&b), counts);
        complete(&mut protected, &BTreeSet::from([P(16, 5)]));
        assert!(protected.get(P(16, 5)).is_none());
        assert_eq!(before(&protected), counts);
    }
}

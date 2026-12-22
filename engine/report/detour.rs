//! Lower bound on belt travel through required contacts.
//! Each unbranched run starts and ends at a material boundary or a merge.
//! A closed circulation without such a boundary has no preferred direction.
use super::*;

pub(super) fn measure(b: &Board) -> (i64, i32) {
    let (mut total, mut worst) = (0i64, 0i32);
    runs(b, |_, _, extra| {
        total += i64::from(extra);
        worst = worst.max(extra);
    });
    (total, worst)
}

pub(crate) fn runs(b: &Board, mut visit: impl FnMut(P, P, i32)) {
    let n = b.entities.len();
    let mut contacts = vec![false; n];
    let mut next = vec![n; n];
    let mut degree = vec![0u8; n];
    for (i, e) in b.entities.iter().enumerate() {
        if e.name.ends_with("inserter") {
            let reach = if e.name == "long-handed-inserter" {
                2
            } else {
                1
            };
            for r in [-reach, reach] {
                if let Some(&j) = b.occ.get(&e.pos.step(e.d, r)) {
                    contacts[j] = true;
                }
            }
        }
        if !e.name.ends_with("belt") || e.attrs["type"] == "input" {
            continue;
        }
        if let Some(&j) = b.occ.get(&e.pos.step(e.d, 1)) {
            if b.entities[j].name.ends_with("belt") {
                next[i] = j;
            }
        }
    }
    for tunnel in &b.tunnels {
        if tunnel.layer == 3 {
            continue;
        }
        if let (Some(&a), Some(&z)) = (b.occ.get(&tunnel.a), b.occ.get(&tunnel.b)) {
            next[a] = z;
        }
    }
    for &j in &next {
        if j < n {
            degree[j] += 1;
        }
    }
    for i in 0..n {
        if next[i] == n || degree[i] == 1 {
            continue;
        }
        let first = b.entities[i].pos;
        let (mut lo, mut hi) = (first, first);
        let mut p = first;
        let mut length = 0;
        let mut k = i;
        while next[k] != n {
            k = next[k];
            let q = b.entities[k].pos;
            length += p.distance(q);
            p = q;
            if contacts[k] || degree[k] != 1 || next[k] == n {
                lo = P(lo.0.min(p.0), lo.1.min(p.1));
                hi = P(hi.0.max(p.0), hi.1.max(p.1));
            }
            if degree[k] != 1 {
                break;
            }
        }
        // On each axis the shortest walk visiting both extremes traverses
        // the full interval twice, less the distance between its endpoints.
        let baseline = 2 * lo.distance(hi) - first.distance(p);
        let extra = length - baseline;
        visit(first, p, extra);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run() -> Board {
        let mut b = Board::default();
        b.belt(P(0, 0), E).unwrap();
        b.underground(P(1, 0), P(5, 0), E, 1).unwrap();
        b.belt(P(6, 0), S).unwrap();
        b.belt(P(6, 1), S).unwrap();
        for x in 1..=6 {
            b.belt(P(x, 2), W).unwrap();
        }
        b
    }
    #[test]
    fn tunnels_count_by_span_and_long_hands_define_required_visits() {
        let mut b = run();
        assert_eq!(measure(&b), (10, 10));
        b.add("long-handed-inserter", P(8, 0), W, json!({}))
            .unwrap();
        assert_eq!(measure(&b), (0, 0));
    }
    #[test]
    fn merging_sources_end_at_the_same_contact() {
        let mut b = run();
        b.belt(P(6, -1), S).unwrap();
        assert_eq!(measure(&b), (0, 0));
    }
    #[test]
    fn isolated_loops_are_excluded() {
        let mut b = Board::default();
        for (p, d) in [(P(0, 0), E), (P(1, 0), S), (P(1, 1), W), (P(0, 1), N)] {
            b.belt(p, d).unwrap();
        }
        assert_eq!(measure(&b), (0, 0));
    }
}

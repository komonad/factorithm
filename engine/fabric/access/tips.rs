//! Trim unserved ends after the final inserter positions are known.
//! Incoming side loads depend on the presence of a straight backstop.
use super::{feeds, BTreeSet, Board, DIRS, LOAD, P};
use std::collections::VecDeque;

fn occupied_contacts(b: &Board) -> BTreeSet<P> {
    let mut protected = BTreeSet::new();
    for e in &b.entities {
        if e.name == "recycler" {
            protected.insert(crate::recovery::ejection(e.pos, e.d));
        }
        if e.name.ends_with("inserter") {
            let reach = if e.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            protected.extend([e.pos.step(e.d, reach), e.pos.step(e.d, -reach)]);
        }
    }
    for t in &b.tails {
        protected.extend(t.channel());
        protected.extend((-2..=0).map(|d| t.drop.step(t.forward, d)));
    }
    for e in b.entities.iter().filter(|e| e.name == LOAD) {
        protected.insert(
            e.pos
                .step(e.d, if e.attrs["type"] == "output" { 1 } else { -1 }),
        );
    }
    protected
}
fn belt(name: &str) -> bool {
    name.ends_with("belt") || name.ends_with("splitter") || name == LOAD
}

pub(crate) fn trim(b: &mut Board) -> usize {
    // An observed belt can have its contents counted along the entire line.
    if b.entities
        .iter()
        .any(|e| belt(&e.name) && e.attrs.get("control_behavior").is_some())
        || b.wires
            .iter()
            .any(|&[a, _, z, _]| [a, z].iter().any(|&id| belt(&b.entities[id - 1].name)))
    {
        return 0;
    }
    let fixed = occupied_contacts(b);
    let mut removed = BTreeSet::new();
    let mut work = b
        .entities
        .iter()
        .filter(|e| e.name.ends_with("transport-belt") && !fixed.contains(&e.pos))
        .map(|e| e.pos)
        .collect::<VecDeque<_>>();
    let incoming = |p: P, absent: &BTreeSet<P>| {
        let mut n = 0;
        for d in DIRS {
            let prev = p.step(d, -1);
            if !absent.contains(&prev) && feeds(b, prev, d) {
                n += 1;
            }
        }
        n
    };
    while let Some(p) = work.pop_front() {
        if removed.contains(&p) || fixed.contains(&p) {
            continue;
        }
        let Some(e) = b.get(p).filter(|e| e.name.ends_with("transport-belt")) else {
            continue;
        };
        let q = p.step(e.d, 1);
        let n = incoming(p, &removed);
        let idle = removed.contains(&q) || b.get(q).is_none_or(|z| !belt(&z.name));
        let lead = n == 0
            && b.get(q)
                .is_some_and(|t| t.d == e.d && t.name.ends_with("transport-belt"))
            && incoming(q, &removed) == 1;
        if n > 1 || !(idle || lead) {
            continue;
        }
        removed.insert(p);
        work.extend(p.neighbors());
    }
    if removed.is_empty() {
        return 0;
    }
    let exposes = |removed: &BTreeSet<P>| {
        b.tunnels.iter().filter(|t| t.layer != 3).any(|t| {
            t.inside()
                .all(|p| removed.contains(&p) || b.get(p).is_none())
        })
    };
    if exposes(&removed) {
        let mut test = b.clone();
        test.remove_unwired(&removed);
        if test.open_spans().is_ok() && test.check_belt_spans().is_ok() {
            *b = test;
            return removed.len();
        }
        // Retain complete stubs around an obstruction if lifting its
        // crossing would introduce another side feed.
        let mut keep = Vec::new();
        for t in b.tunnels.iter().filter(|t| t.layer != 3) {
            if t.inside()
                .all(|p| removed.contains(&p) || b.get(p).is_none())
            {
                keep.extend(t.inside().filter(|p| removed.contains(p)));
            }
        }
        while let Some(p) = keep.pop() {
            if removed.remove(&p) {
                keep.extend(p.neighbors())
            }
        }
    }
    b.remove_unwired(&removed);
    removed.len()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N, S};
    use serde_json::json;
    #[test]
    fn both_ends_stop_exactly_at_the_service_tiles() {
        let mut b = Board::default();
        for x in 1..=11 {
            b.belt(P(x, 3), E).unwrap();
        }
        b.add("inserter", P(3, 2), N, json!({})).unwrap();
        b.add(crate::inserters::LONG, P(8, 5), N, json!({}))
            .unwrap();
        assert_eq!(trim(&mut b), 5);
        for x in 1..=11 {
            assert_eq!(b.get(P(x, 3)).is_some(), (3..=8).contains(&x));
        }
        assert_eq!(trim(&mut b), 0);
    }
    #[test]
    fn side_feed_keeps_one_rear_tile_and_wired_lines_do_not_move() {
        let mut b = Board::default();
        for x in 1..=11 {
            b.belt(P(x, 3), E).unwrap();
        }
        b.belt(P(5, 2), S).unwrap();
        b.add("inserter", P(5, 1), N, json!({})).unwrap();
        b.add("inserter", P(9, 4), N, json!({})).unwrap();
        assert_eq!(trim(&mut b), 5);
        assert!(b.get(P(4, 3)).is_some());
        let id = b.belt(P(10, 3), E).unwrap();
        b.entities[id].attrs["control_behavior"] = json!({"circuit_read_hand_contents":true});
        assert_eq!(trim(&mut b), 0);
    }
    #[test]
    fn a_tunnel_that_loses_its_last_obstruction_opens() {
        let mut b = Board::default();
        for x in 1..=6 {
            b.belt(P(x, 3), E).unwrap();
        }
        b.add("inserter", P(3, 4), N, json!({})).unwrap();
        b.underground(P(5, 1), P(5, 5), S, 1).unwrap();
        assert_eq!(trim(&mut b), 5);
        assert!(b.tunnels.is_empty());
        assert!(b.get(P(5, 3)).is_some_and(|e| e.d == S));
    }
}

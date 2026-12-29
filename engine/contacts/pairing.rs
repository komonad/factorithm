//! Adjacent outlets form disjoint pairs along a straight belt. A flip
//! may move an automatic drop one tile without changing its lane. Existing
//! coincident drops move together, preserving order on both lanes.
use super::Lane;
use crate::board::{Board, Entity, P};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
struct Port {
    id: usize,
    face: u8,
    lane: Lane,
    automatic: bool,
    alternative: Option<i32>,
}

type Row = BTreeMap<i32, Vec<Port>>;
type Rows = BTreeMap<(u8, i32), Row>;

fn clear(b: &Board, e: &Entity, locked: &BTreeSet<P>) -> bool {
    e.name.ends_with("transport-belt")
        && !locked.contains(&e.pos)
        && e.attrs.get("control_behavior").is_none()
        && [(e.d + 1) % 4, (e.d + 3) % 4]
            .into_iter()
            .all(|d| !b.feeds_belt(e.pos.step(d, -1), d))
}

fn rows(b: &Board) -> Rows {
    let mut rows = Rows::new();
    if !b.entities.iter().any(|e| e.ejection().is_some()) {
        return rows;
    }
    let mut locked = b.reserved.clone();
    for &[a, _, z, _] in &b.wires {
        for id in [a, z] {
            locked.extend(b.entities[id - 1].tiles());
        }
    }
    for t in &b.tails {
        locked.insert(t.drop);
        locked.extend(t.channel());
    }
    for e in &b.entities {
        if let Some(s) = e.stroke() {
            locked.insert(s.pickup.tile);
        }
    }
    for (id, e) in b.entities.iter().enumerate() {
        let (point, face, automatic) = if let Some(point) = e.ejection() {
            (point, e.d, true)
        } else if let Some(s) = e.stroke() {
            (s.drop, e.d ^ 2, false)
        } else {
            continue;
        };
        let p = point.tile;
        let Some(belt) = b.get(p) else { continue };
        let Some(lane) = point.landing(b, belt) else { continue };
        let along = |p: P| if belt.d.is_multiple_of(2) { p.1 } else { p.0 };
        let cross = if belt.d.is_multiple_of(2) { p.0 } else { p.1 };
        let alternative = || {
            if !automatic || !clear(b, belt, &locked) || e.attrs.get("control_behavior").is_some() {
                return None;
            }
            let mut other = e.clone();
            other.set_mirror(e.attrs["mirror"] != true);
            let next = other.ejection()?;
            let q = next.tile;
            let peer = b.get(q)?;
            if p.distance(q) != 1 || along(p) == along(q)
                || !clear(b, peer, &locked) || peer.d != belt.d || peer.name != belt.name
                || next.landing(b, peer)? != lane
            {
                return None;
            }
            Some(along(q))
        };
        rows.entry((belt.d, cross)).or_default()
            .entry(along(p)).or_default()
            .push(Port { id, face, lane, automatic, alternative: alternative() });
    }
    rows
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Tail {
    at: i32,
    face: u8,
    free: bool,
    automatic: bool,
}

#[derive(Default, Clone)]
struct Choice {
    pairs: usize,
    paired_chutes: usize,
    opposed: usize,
    flips: Vec<usize>,
}

impl Choice {
    fn score(&self) -> (usize, usize, usize, Reverse<usize>) {
        (self.pairs, self.paired_chutes, self.opposed, Reverse(self.flips.len()))
    }
}

fn solve(row: &Row, movable: bool) -> Option<Choice> {
    let mut states = BTreeMap::from([([None::<Tail>; 2], Choice::default())]);
    for (&origin, ports) in row {
        let shift = ports.first()?.alternative.filter(|&v|
            movable && ports.iter().all(|p| p.alternative == Some(v)));
        let mut next = BTreeMap::new();
        for (tails, value) in states {
            for at in std::iter::once(origin).chain(shift) {
                let mut ends = tails;
                let mut candidate = value.clone();
                let fits = ports.iter().all(|port| {
                    let index = port.lane as usize;
                    if ends[index].is_some_and(|last| last.at >= at) {
                        return false;
                    }
                    let pair = ends[index].filter(|last| {
                        last.at + 1 == at && last.face == port.face && last.free
                    });
                    if let Some(last) = pair {
                        candidate.pairs += 1;
                        candidate.paired_chutes += usize::from(last.automatic)
                            + usize::from(port.automatic);
                    }
                    if ends[1 - index].is_some_and(|last| {
                        last.at == at && last.face == port.face ^ 2
                    }) {
                        candidate.opposed += 1;
                    }
                    ends[index] = Some(Tail { at, face: port.face, free: pair.is_none(),
                        automatic: port.automatic });
                    if at != origin {
                        candidate.flips.push(port.id);
                    }
                    true
                });
                if fits && next.get(&ends).is_none_or(|prev: &Choice| prev.score() < candidate.score()) {
                    next.insert(ends, candidate);
                }
            }
        }
        states = next;
    }
    states.into_values().max_by_key(Choice::score)
}

pub(crate) fn arrange(b: &mut Board) {
    for row in rows(b).values() {
        if !row.values().flatten().any(|p| p.alternative.is_some()) {
            continue;
        }
        let Some(best) = solve(row, true) else { continue };
        for id in best.flips {
            let e = &mut b.entities[id];
            e.set_mirror(e.attrs["mirror"] != true);
        }
    }
}

pub(crate) fn measure(b: &Board) -> (usize, usize, usize) {
    let (mut count, mut paired, mut opposed) = (0, 0, 0);
    for row in rows(b).values() {
        let n = row.values().flatten().filter(|p| p.automatic).count();
        if n == 0 { continue; }
        count += n;
        if let Some(value) = solve(row, false) {
            paired += value.paired_chutes;
            opposed += value.opposed;
        }
    }
    (count, paired, opposed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, E, N, S, W};
    use serde_json::json;

    fn bank() -> Board {
        let mut b = Board::default();
        for x in 0..4 {
            b.belt(P(x, 0), E).unwrap();
        }
        for x in [1, 3] {
            b.add("recycler", P(x, 3), N, json!({})).unwrap();
            b.add("recycler", P(x, -2), S, json!({"mirror":true})).unwrap();
        }
        b
    }

    #[test]
    fn matching_flips_coincident_outlets_together_on_both_lanes() {
        for turns in 0..4 {
            let mut b = bank();
            for _ in 0..turns { b.clockwise(); }
            assert_eq!(measure(&b), (4, 0, 2));
            let signature = |b: &Board| b.entities.iter().filter_map(|e| {
                let p = e.ejection()?;
                Some((e.pos, e.d, p.landing(b, b.get(p.tile)?)?))
            }).collect::<Vec<_>>();
            let before = signature(&b);
            arrange(&mut b);
            assert_eq!(measure(&b), (4, 4, 2));
            assert_eq!(signature(&b), before);
            let once = b.entities.clone();
            arrange(&mut b);
            assert_eq!(b.entities, once);
        }
    }

    #[test]
    fn pickups_and_circuit_boundaries_separate_adjacent_contacts() {
        let mut b = bank();
        b.reserved.insert(P(1, 0));
        let before = b.entities.clone();
        arrange(&mut b);
        assert_eq!(b.entities, before);
        let mut b = bank();
        b.wire(0, 1, 1);
        let before = b.entities.clone();
        arrange(&mut b);
        assert_eq!(b.entities, before);
    }

    #[test]
    fn a_mirror_cannot_move_an_outlet_to_another_receiver_or_lane() {
        let mut b = Board::default();
        let id = b.add("recycler", P(0, 0), E, json!({})).unwrap();
        b.belt(P(2, -1), E).unwrap();
        b.belt(P(2, 0), E).unwrap();
        b.add("recycler", P(0, 2), E, json!({})).unwrap();
        b.belt(P(2, 1), W).unwrap();
        b.add(BULK, P(2, 2), S, json!({})).unwrap();
        let before = b.entities[id].clone();
        arrange(&mut b);
        assert_eq!(b.entities[id], before);
    }
}

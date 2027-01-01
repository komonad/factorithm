//! Exchange equivalent output hands on an inventory face after placing
//! the distribution junctions. A pickup retains its item, wire identity
//! and original landing direction when it changes slots.
use crate::{board::*, fabric::Link, solver::assignment::assign};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
struct Draw {
    arm: usize,
    belt: usize,
    route: usize,
    slot: P,
    goal: P,
}

fn match_slots(draws: &[Draw]) -> Option<Vec<usize>> {
    if draws.len() < 2 {
        return None;
    }
    let mut order = (0..draws.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| (draws[i].goal.1, draws[i].slot.1));
    let mut ranks = vec![0; order.len()];
    for (rank, id) in order.into_iter().enumerate() {
        ranks[id] = rank;
    }
    let costs = draws
        .iter()
        .enumerate()
        .map(|(i, d)| {
            draws
                .iter()
                .enumerate()
                .map(|(j, s)| {
                    let next = s.slot.step(E, 1);
                    let dy = (d.goal.1 - next.1).abs();
                    let dx = d.goal.0 - next.0;
                    let turn = if dy == 0 && dx < 0 { 2 } else { 0 };
                    let straight = i64::from(dy == 0 && dx >= 0);
                    i64::from(dx.abs() + dy + turn) * 16 - straight * 6
                        + 4 * ranks[i].abs_diff(j) as i64
                        + i64::from(i != j)
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assign(&costs).filter(|v| v.iter().enumerate().any(|(i, &j)| i != j))
}

pub(super) fn reorder(b: &mut Board, links: &mut [Link]) -> usize {
    let mut seen = BTreeSet::new();
    let mut exclude = b.reserved.clone();
    for l in links.iter() {
        if !seen.insert(l.from.p) {
            exclude.insert(l.from.p);
        }
        exclude.insert(l.to.p);
    }
    for (a, z) in &b.hands {
        exclude.extend(a);
        exclude.extend(z);
    }
    let mut nets = BTreeMap::<usize, Vec<usize>>::new();
    for &[a, _, z, _] in &b.wires {
        nets.entry(a - 1).or_default().push(z - 1);
        nets.entry(z - 1).or_default().push(a - 1);
    }
    let mut arms = BTreeMap::new();
    for (i, e) in b.entities.iter().enumerate() {
        let Some(s) = e.stroke() else {
            continue;
        };
        let drop = s.drop.tile;
        if arms.insert(drop, (i, s.pickup.tile)).is_some() {
            exclude.insert(drop);
        }
        exclude.insert(s.pickup.tile);
    }
    let mut groups = BTreeMap::<(usize, i32), Vec<Draw>>::new();
    for (route, l) in links.iter().enumerate() {
        let slot = l.from.p;
        if l.from.d != E
            || l.from.arrivals != 0
            || exclude.contains(&slot)
            || l.item.contains('|')
            || l.to.p == l.from.next()
        {
            continue;
        }
        let Some((&belt, &(arm, pick))) = b.occ.get(&slot).zip(arms.get(&slot)) else {
            continue;
        };
        let Some(&stock) = b.occ.get(&pick) else {
            continue;
        };
        let hand = &b.entities[arm];
        let out = &b.entities[belt];
        if !b.entities[stock].storage_silo()
            || hand.name != STACK
            || hand.d != W
            || hand.pos != slot.step(W, 1)
            || exclude.contains(&hand.pos)
            || hand.attrs["filters"]
                .as_array()
                .is_none_or(|a| a.len() != 1 || a[0]["name"] != l.item)
            || nets
                .get(&arm)
                .is_some_and(|ends| ends.iter().any(|&i| i != stock))
            || nets.contains_key(&belt)
            || !out.name.ends_with("transport-belt")
            || out.d != E
            || out.attrs.get("control_behavior").is_some()
            || [N, E, S, W]
                .into_iter()
                .any(|d| b.feeds_belt(slot.step(d, -1), d))
        {
            continue;
        }
        groups.entry((stock, slot.0)).or_default().push(Draw {
            arm,
            belt,
            route,
            slot,
            goal: l.to.before(),
        });
    }
    let mut edits = 0;
    for mut draws in groups.into_values() {
        draws.sort_by_key(|d| d.slot.1);
        let Some(order) = match_slots(&draws) else {
            continue;
        };
        for (d, j) in draws.iter().zip(order) {
            let slot = draws[j].slot;
            if d.slot == slot {
                continue;
            }
            let p = slot.step(W, 1);
            b.entities[d.arm].pos = p;
            b.entities[d.belt].pos = slot;
            b.occ.insert(p, d.arm);
            b.occ.insert(slot, d.belt);
            links[d.route].from.p = slot;
            edits += 1;
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn face() -> (Board, Vec<Link>) {
        let mut b = Board::default();
        let hub = b.insert(crate::contacts::warehouse::silo(P(5, 6))).unwrap();
        let mut links = vec![];
        for (y, k) in [(4, "stone"), (8, "ice")] {
            let p = P(10, y);
            let i = b
                .add(
                    STACK,
                    p,
                    W,
                    json!({"use_filters":true,"filters":[{"index":1,"name":k}]}),
                )
                .unwrap();
            if y == 4 {
                b.wire(hub, i, 1);
            }
            let pos = p.step(E, 1);
            b.belt(pos, E).unwrap();
            for x in [pos, p] {
                b.tag(x, k);
            }
            links.push(Link {
                item: k.into(),
                rate: 1.,
                from: Pin::new(pos, E),
                to: Pin::new(P(19, 12 - y), E),
            });
        }
        (b, links)
    }
    #[test]
    fn a_controlled_pickup_keeps_its_filter_and_wire() {
        let (mut b, mut links) = face();
        let wire = b.wires.clone();
        assert_eq!(reorder(&mut b, &mut links), 2);
        assert_eq!(wire, b.wires);
        for l in &links {
            assert_eq!(l.from.p.1, l.to.p.1);
            let arm = b.get(l.from.p.step(W, 1)).unwrap();
            assert_eq!(arm.attrs["filters"][0]["name"], l.item);
            assert_eq!(b.get(l.from.p).unwrap().cargo[0], l.item);
            assert!(b
                .get(arm.stroke().unwrap().pickup.tile)
                .unwrap()
                .storage_silo());
        }
        assert_eq!(reorder(&mut b, &mut links), 0);
    }
    #[test]
    fn a_reserved_drop_is_not_exchangeable() {
        let (mut b, mut links) = face();
        b.reserved.insert(links[0].from.p);
        assert_eq!(reorder(&mut b, &mut links), 0);
    }
}

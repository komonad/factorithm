//! Shared admission for a fan of full belts and an array of receivers.
//! A receiver's approach can occupy part of an empty shoulder of the
//! preceding manifold. Only a straight, unobserved prefix can be released.
use super::*;
use std::collections::BTreeSet;

pub(in crate::salvage) fn trim(
    board: &Board,
    item: &str,
    leads: impl IntoIterator<Item = (P, i32)>,
) -> Option<Board> {
    let mut drop = BTreeSet::new();
    for (a, n) in leads {
        for k in 0..n {
            let p = a.step(E, k);
            let e = board.get(p)?;
            if e.d != E
                || !e.name.ends_with("transport-belt")
                || e.cargo.iter().any(|v| v != item)
                || e.attrs.get("control_behavior").is_some()
                || board.reserved.contains(&p)
                || [N, S]
                    .into_iter()
                    .any(|d| board.feeds_belt(p.step(d, -1), d))
            {
                return None;
            }
            drop.insert(p);
        }
    }
    if !drop.is_empty() {
        for e in &board.entities {
            if e.stroke()
                .is_some_and(|s| drop.contains(&s.pickup.tile) || drop.contains(&s.drop.tile))
                || e.ejection().is_some_and(|s| drop.contains(&s.tile))
            {
                return None;
            }
        }
        if board.wires.iter().any(|&[i, _, j, _]| {
            [i, j]
                .into_iter()
                .any(|k| drop.contains(&board.entities[k - 1].pos))
        }) {
            return None;
        }
    }
    let mut b = board.clone();
    b.remove_unwired(&drop);
    Some(b)
}

pub(in crate::salvage) fn nest(
    feeder: &Board,
    body: &Board,
    ports: &[i32],
    item: &str,
    x: i32,
    y: i32,
) -> Option<(Board, i32)> {
    let lo = body.bounds().0 .0;
    for shift in 1..x {
        // Each channel in the manifold already reaches column x-2.
        let overlay = ports
            .iter()
            .copied()
            .map(|row| (P(lo, row), x - 1 - shift - lo));
        let Some(b) = trim(body, item, overlay) else {
            continue;
        };
        let by = P(shift, y);
        if b.occ.keys().any(|&p| {
            (p + by).0 <= 0
                || feeder.occ.contains_key(&(p + by))
                || feeder.reserved.contains(&(p + by))
        }) || b
            .reserved
            .iter()
            .any(|&p| feeder.occ.contains_key(&(p + by)))
        {
            continue;
        }
        if !ports.iter().all(|&row| {
            feeder.feeds_belt(P(x - 2, row + y), E)
                && b.get(P(x - 1 - shift, row))
                    .is_some_and(|e| e.name.ends_with("transport-belt") && e.d == E)
        }) {
            continue;
        }
        let mut next = feeder.clone();
        next.append(&b, by).ok()?;
        return Some((next, shift));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_end_of_one_fan_is_the_start_of_the_next() -> Answer<()> {
        let mut lead = Board::default();
        east(&mut lead, 3, 1, 5, "stone")?;
        let mut receiver = Board::default();
        east(&mut receiver, 0, -1, 7, "stone")?;
        receiver.add("steel-chest", P(0, 1), N, json!({}))?;
        let (joint, shift) = nest(&lead, &receiver, &[0], "stone", 6, 3).unwrap();
        assert_eq!(shift, 1);
        assert!((1..8).all(|x| joint.feeds_belt(P(x, 3), E)));
        assert_eq!(joint.get(P(1, 4)).unwrap().name, "steel-chest");
        Ok(())
    }
    #[test]
    fn a_feed_meter_stays_on_its_original_belt() -> Answer<()> {
        let mut b = Board::default();
        east(&mut b, 1, 1, 6, "stone")?;
        let id = b.occ[&P(2, 1)];
        b.entities[id].attrs["control_behavior"] = json!({"circuit_read_hand_contents":true});
        assert!(trim(&b, "stone", [(P(1, 1), 2)]).is_none());
        assert!(trim(&b, "stone", [(P(1, 1), 1)]).is_some());
        Ok(())
    }
}

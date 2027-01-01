//! A recycler can receive fresh feed from a direct transfer while a
//! separate pickup handles its own returns. Candidate poses are anchored
//! to the existing drop tile and include both chute orientations.
use super::*;
use crate::board::{tiles, Entity};
use crate::inserters;
use std::collections::BTreeSet;

struct Loop {
    recycler: pairs::Machine,
    arm: (P, u8),
    road: Vec<(P, u8)>,
}

fn route(start: P, end: P, face: u8, vertical: bool) -> Option<Vec<(P, u8)>> {
    let delta = end - start;
    let mut axes = [
        (if delta.0 >= 0 { E } else { W }, delta.0.abs()),
        (if delta.1 >= 0 { S } else { N }, delta.1.abs()),
    ];
    if vertical {
        axes.reverse();
    }
    let mut at = start;
    let mut out = Vec::new();
    for (d, n) in axes {
        for _ in 0..n {
            out.push((at, d));
            at = at.step(d, 1);
        }
    }
    if out.last().is_some_and(|&(_, d)| d == face) {
        return None;
    }
    out.push((end, face ^ 2));
    Some(out)
}

pub(crate) fn attach(b: &Board, pin: Pin, item: &str, rate: f64, job: &Job) -> Option<Board> {
    let (slots, returns) = return_load(item, rate, job)?;
    let input = b.get(pin.before())?;
    if input.stroke()?.drop.tile != pin.p || !inserters::accepts(input, item) {
        return None;
    }
    let capacity = inserters::hand_capacity(&input.name);
    let load = input.attrs["override_stack_size"]
        .as_u64()
        .unwrap_or(capacity as u64) as usize;
    let direct = inserters::throughput(&input.name, "direct")
        * load.min(capacity).min(data().stack(item)) as f64
        / capacity as f64;
    if rate > direct || !job.inserters.contains(BULK) {
        return None;
    }
    let batch = data().stack(item).min(inserters::hand_capacity(BULK));
    if returns > inserters::belt_service_at(BULK, false, true, batch) * 0.9 {
        return None;
    }
    let arm = &data().inserters[BULK];
    let (lo, hi) = b.bounds();
    let ports = b
        .faces
        .iter()
        .map(|(p, d, _)| p.step(*d, 1))
        .collect::<BTreeSet<_>>();
    let clear = |p: P| b.get(p).is_none() && !b.reserved.contains(&p) && !ports.contains(&p);
    let mut best = None;
    for d in [N, E, S, W] {
        let size = dimensions(RECYCLER, d);
        for tile in tiles(P::default(), size) {
            let center = pin.p - tile;
            let host = Entity::new(RECYCLER, center, d, json!({}));
            if !host.tiles().all(clear) {
                continue;
            }
            let picks = arm.access(&host, false);
            for pose in pairs::Machine::outlets(center, d) {
                let outlet = pose.drop_tile();
                if !clear(outlet) {
                    continue;
                }
                for (&(face, _), sites) in &picks {
                    for s in sites {
                        if !clear(s.pivot) || !clear(s.end) || s.pivot == outlet {
                            continue;
                        }
                        for vertical in [false, true] {
                            let Some(road) = route(outlet, s.end, face, vertical) else {
                                continue;
                            };
                            let empty = |&(x, _): &(P, u8)| {
                                clear(x)
                                    && x != s.pivot
                                    && !pose.footprint().any(|q| q == x)
                                    && (0..4)
                                        .all(|heading| !b.feeds_belt(x.step(heading, -1), heading))
                            };
                            if !road.iter().all(empty) {
                                continue;
                            }
                            let mut a = lo;
                            let mut z = hi;
                            for p in pose
                                .footprint()
                                .chain(road.iter().map(|x| x.0))
                                .chain([s.pivot])
                            {
                                a = P(a.0.min(p.0), a.1.min(p.1));
                                z = P(z.0.max(p.0 + 1), z.1.max(p.1 + 1));
                            }
                            let side = if pin.d % 2 == 0 { z.0 - a.0 } else { z.1 - a.1 };
                            let width = if pin.d % 2 == 0 {
                                hi.0 - lo.0
                            } else {
                                hi.1 - lo.1
                            };
                            if side > width {
                                continue;
                            }
                            let key = ((z - a).area(), road.len(), center.distance(pin.p), pose);
                            if best.as_ref().is_none_or(|(score, _)| key < *score) {
                                best = Some((
                                    key,
                                    Loop {
                                        recycler: pose,
                                        arm: (s.pivot, face),
                                        road,
                                    },
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    let layout = best?.1;
    let mut next = b.clone();
    layout.recycler.install(&mut next, slots).ok()?;
    next.tag(layout.recycler.pos, item);
    next.add(BULK, layout.arm.0, layout.arm.1, json!({})).ok()?;
    next.tag(layout.arm.0, item);
    for (p, d) in layout.road {
        next.belt(p, d).ok()?;
        next.tag(p, item);
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_feed_and_recovered_flow_use_distinct_contacts() {
        let job = Job::parse("{}").unwrap();
        let mut b = Board::default();
        b.add("assembling-machine-3", P(0, 0), N, json!({}))
            .unwrap();
        b.add(BULK, P(0, -2), S, json!({})).unwrap();
        for x in [-5, 5] {
            b.add("foundry", P(x, 0), N, json!({})).unwrap();
        }
        let mut pin = Pin::new(P(0, -3), N);
        for _ in 0..4 {
            let next = attach(&b, pin, "landfill", 4., &job).unwrap();
            let sink = next.get(pin.p).unwrap();
            assert_eq!(sink.name, RECYCLER);
            let mut p = sink.recycler_drop();
            let mut length = 0;
            while let Some(belt) = next.get(p).filter(|e| e.name.ends_with("transport-belt")) {
                length += 1;
                assert!(length <= next.entities.len());
                p = p.step(belt.d, 1);
            }
            let pickup = next.get(p).unwrap().stroke().unwrap();
            assert_eq!(next.get(pickup.drop.tile).unwrap().pos, sink.pos);
            assert_ne!(pin.before(), p);
            assert_eq!(
                length,
                next.entities
                    .iter()
                    .filter(|e| e.name.ends_with("belt"))
                    .count()
            );
            assert!(attach(&b, pin, "landfill", 10000., &job).is_none());
            b.rotate_cw();
            pin = pin.rotate_cw();
        }
    }
}

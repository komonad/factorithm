//! Trade a powered beacon footprint for a station pad and a retimed belt.
//! The electrical tree and the production groups keep their existing service.
use super::*;
use crate::{
    plan::Job,
    power::{clearance::Clearance, Mobility},
};

fn preserves_service(
    b: &Board,
    plan: &Plan,
    owners: &BTreeMap<P, usize>,
    groups: &[Group],
    from: &Effects,
    to: &Effects,
) -> bool {
    let mut delta = BTreeMap::<usize, f64>::new();
    for &id in from.machines.iter().chain(&to.machines) {
        let change = i32::from(to.machines.contains(&id)) - i32::from(from.machines.contains(&id));
        if change == 0 {
            continue;
        }
        let e = &b.entities[id];
        let Some(&g) = owners.get(&e.pos) else {
            return false;
        };
        let [(index, _)] = groups[g].rates.as_slice() else {
            return false;
        };
        let op = &plan.processes[*index];
        let limit = transfer::limit(b, e.pos, op, true);
        let rate = |hits| op.capacity(hits).min(limit);
        let n = coverage_at(b, e.pos, e.size.0);
        *delta.entry(g).or_default() += rate((n as i32 + change) as usize) - rate(n);
    }
    delta.values().all(|v| *v >= -EPS)
}

fn place(b: &mut Board, old: P, dest: P) -> Option<()> {
    let id = *b.occ.get(&old)?;
    let e = &mut b.entities[id];
    for p in e.tiles() {
        b.occ.remove(&p);
    }
    e.pos = dest;
    for p in e.tiles() {
        if b.occ.insert(p, id).is_some() {
            return None;
        }
    }
    Some(())
}

fn search(
    b: &Board,
    job: &Job,
    plan: &Plan,
    loads: &[Group],
    owners: &BTreeMap<P, usize>,
) -> Option<Board> {
    let stations = Mobility::new(b, job)?;
    let (lo, hi) = b.bounds();
    let effects = fields(b);
    let mut candidates = vec![];
    let wired = b
        .wires
        .iter()
        .flat_map(|w| [w[0] - 1, w[2] - 1])
        .collect::<BTreeSet<_>>();
    for pole in stations.poles() {
        let id = b.occ[&pole];
        let e = &b.entities[id];
        let top = pole - P(e.size.0 / 2, e.size.1 / 2);
        for pad in rect(top - P(1, 1), top + e.size + P(1, 1)) {
            let Some(to) = effects.get(&pad) else {
                continue;
            };
            if pad.0 < lo.0 + 2
                || pad.0 >= hi.0 - 2
                || pad.1 < lo.1 + 1
                || pad.1 >= hi.1 - 1
                || to.machines.is_empty()
                || !to.heat.is_empty()
                || square(pad, 3).any(|q| b.occ.get(&q).is_some_and(|i| *i != id))
            {
                continue;
            }
            let targets = to
                .machines
                .iter()
                .filter_map(|&i| owners.get(&b.entities[i].pos))
                .collect::<BTreeSet<_>>();
            for (i, source) in b.entities.iter().enumerate() {
                if source.name != BEACON || wired.contains(&i) {
                    continue;
                }
                let old = source.pos;
                let Some(from) = effects.get(&old) else {
                    continue;
                };
                if !from.heat.is_empty()
                    || !from.machines.iter().any(|&k| {
                        owners
                            .get(&b.entities[k].pos)
                            .is_some_and(|g| targets.contains(g))
                    })
                {
                    continue;
                }
                let present = BTreeSet::from([old]);
                let border = Border::new(b, &effects, &present);
                let before = border.score(&present);
                let moved = BTreeSet::from([pad]);
                let after = border.score(&moved);
                if after.key() <= before.key()
                    || after.links.joins < before.links.joins
                    || after.links.stagger > before.links.stagger
                    || !preserves_service(b, plan, owners, loads, from, to)
                    || !border.fits(&moved)
                {
                    continue;
                }
                let gain = (
                    after.key().0 - before.key().0,
                    after.mirrors - before.mirrors,
                    after.links.joins - before.links.joins,
                );
                candidates.push((Reverse(gain), old.distance(pad), old, pad, pole));
            }
        }
    }
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_unstable();
    let paths = Clearance::routing(b, &[]);
    for (_, _, old, pad, pole) in candidates {
        let Some(q) = stations.release(b, pole, pad, old, &paths) else {
            continue;
        };
        let cuts = square(q, b.get(pole)?.size.0).collect();
        let mut next = b.clone();
        if paths.apply(&mut next, &cuts).is_ok()
            && place(&mut next, pole, q).is_some()
            && place(&mut next, old, pad).is_some()
            && next.check_belt_spans().is_ok()
        {
            return Some(next);
        }
    }
    None
}

pub(super) fn improve(b: &mut Board, job: &Job, plan: &Plan, loads: &[Group]) {
    let owners = loads
        .iter()
        .enumerate()
        .flat_map(|(i, g)| g.positions.iter().map(move |&p| (p, i)))
        .collect::<BTreeMap<_, _>>();
    // Every exchange strictly increases the beacon pattern score, which is
    // bounded by the number of neighboring sites within the fixed outline.
    while let Some(next) = search(b, job, plan, loads, &owners) {
        *b = next;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn factory() -> (Board, Job, Plan, Vec<Group>) {
        let job =
            Job::parse(r#"{"per_min":{"iron-gear-wheel":1800},"raw":["iron-plate"]}"#).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let op = &plan.processes[0];
        let mut b = Board::default();
        let c = P(7, 5);
        b.machine(op, c, N).unwrap();
        for &p in &[P(4, 10), P(10, 10), P(12, 5)] {
            b.beacon(p).unwrap();
        }
        b.add(STACK, P(8, 7), N, json!({})).unwrap();
        for x in 2..=12 {
            b.belt(P(x, 8), E).unwrap();
        }
        let a = b.add(POLE, P(7, 10), N, json!({})).unwrap();
        let z = b.add(POLE, P(2, 3), N, json!({})).unwrap();
        b.wire(a, z, 5);
        b.reserved.extend(rect(P(0, 0), P(15, 13)).filter(|&p| {
            !square(P(7, 8), 2).any(|q| q == p) && !square(P(7, 10), 3).any(|q| q == p)
        }));
        let loads = vec![Group {
            node:None,
            positions: vec![c],
            rates: vec![(0, op.runs_s)],
        }];
        (b, job, plan, loads)
    }

    #[test]
    fn a_station_and_belt_can_release_a_powered_beacon_site_together() {
        let (mut b, job, plan, loads) = factory();
        improve(&mut b, &job, &plan, &loads);
        for x in [4, 7, 10] {
            assert_eq!(b.get(P(x, 10)).unwrap().name, BEACON);
        }
        assert_eq!(b.get(P(7, 8)).unwrap().name, POLE);
        assert_eq!(b.get(P(8, 8)).unwrap().attrs["type"], "output");
        assert_eq!(b.tunnels.len(), 1);
        b.check_belt_spans().unwrap();
        assert_eq!(b.wires, [[b.occ[&P(7, 8)] + 1, 5, b.occ[&P(2, 3)] + 1, 5]]);
        let after = b.occ.clone();
        improve(&mut b, &job, &plan, &loads);
        assert_eq!(after, b.occ);
    }

    #[test]
    fn locked_lattice_and_wired_belt_preserve_the_existing_station() {
        let (b, mut job, plan, loads) = factory();
        let mut observed = b.clone();
        let a = b.occ[&P(7, 8)];
        observed.wire(a, b.occ[&P(8, 7)], 1);
        improve(&mut observed, &job, &plan, &loads);
        assert_eq!(b.occ, observed.occ);
        let mut strict = b.clone();
        job.power.insert("alignment".into(), json!("strict"));
        improve(&mut strict, &job, &plan, &loads);
        assert_eq!(b.occ, strict.occ);
    }
}

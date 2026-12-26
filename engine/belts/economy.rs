//! Select a surface speed from the machine contacts reachable along
//! each branch. A splitter carries every compatible downstream demand.
use super::*;
use crate::board::{Entity, P};
use crate::inserters::LONG;
use std::collections::{BTreeMap, BTreeSet};

fn conveyor(e: &Entity) -> bool {
    e.name == LOAD || BeltTier::component(&e.name).is_some()
}

pub(crate) fn tracks(b: &Board) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
    let mut out = vec![Vec::new(); b.entities.len()];
    let mut incoming = out.clone();
    let pairs = b
        .tunnels
        .iter()
        .filter(|t| t.layer != 3)
        .map(|t| (t.a, t.b))
        .collect::<BTreeMap<_, _>>();
    for (i, e) in b.entities.iter().enumerate() {
        if !conveyor(e) {
            continue;
        }
        for p in e.tiles() {
            let end = pairs.get(&p).copied().unwrap_or_else(|| p.step(e.d, 1));
            if let Some(&j) = b.occ.get(&end) {
                if conveyor(&b.entities[j]) && !out[i].contains(&j) {
                    out[i].push(j);
                    incoming[j].push(i);
                }
            }
        }
    }
    (out, incoming)
}

// Each machine contributes once along a path, including across split
// and rejoin points. Both directions use full-speed work per machine.
fn bounds(b: &Board, plan: &Plan, graph: &[Vec<usize>], upstream: bool) -> Vec<f64> {
    let mut starts = BTreeMap::<usize, Vec<usize>>::new();
    let mut total = vec![0.; b.entities.len()];
    for arm in &b.entities {
        if !arm.name.ends_with("inserter") {
            continue;
        }
        let reach = if arm.name == LONG { 2 } else { 1 };
        let sign = if upstream { 1 } else { -1 };
        let source = arm.pos.step(arm.d, reach * sign);
        let destination = arm.pos.step(arm.d, -reach * sign);
        if let (Some(&i), Some(&j)) = (b.occ.get(&source), b.occ.get(&destination)) {
            if conveyor(&b.entities[i]) {
                starts.entry(j).or_default().push(i);
            }
        }
    }
    for (i, e) in b.entities.iter().enumerate() {
        if e.name == LOAD && (e.attrs["type"] == "input") == upstream {
            starts.insert(i, vec![i]);
        }
    }
    let mut seen = vec![usize::MAX; total.len()];
    for (i, mut queue) in starts {
        let machine = &b.entities[i];
        let mut rates = vec![];
        if let Some(op) = plan.processes.iter().find(|o| o.recipe == machine.recipe) {
            let loads = if upstream { &op.inputs } else { &op.outputs };
            for (name, &amount) in loads {
                if !crate::catalog::data().is_fluid(name) {
                    rates.push((name.as_str(), amount * op.capacity(0)));
                }
            }
        } else if machine.name == LOAD && upstream {
            if let Some((_, k, _)) = b.ports.iter().find(|p| p.0 == machine.pos) {
                if let Some(&q) = plan.outputs_s.get(k) {
                    rates.push((k.as_str(), q * 1.15));
                }
            }
        }
        while let Some(j) = queue.pop() {
            if seen[j] == i {
                continue;
            }
            seen[j] = i;
            let names = &b.entities[j].cargo;
            let q: f64 = rates
                .iter()
                .filter(|(item, _)| {
                    names.is_empty() || names.iter().any(|s| s.split('|').any(|part| part == *item))
                })
                .map(|t| t.1)
                .sum();
            total[j] += if rates.is_empty() { f64::INFINITY } else { q };
            queue.extend(&graph[j]);
        }
    }
    total
}

// Slow segments can queue both lanes behind intermittent pickups. A full
// incoming lane cannot recover the lost slots upstream of the last tap.
fn keep_mixed_runs(
    b: &Board,
    out: &[Vec<usize>],
    back: &[Vec<usize>],
    demand: &[f64],
    lane: f64,
    change: &mut [bool],
) {
    let mut protected = BTreeSet::new();
    for (i, e) in b.entities.iter().enumerate() {
        if demand[i] + EPS < lane
            || change[i]
            || !conveyor(e)
            || (e.cargo.len() < 2 && !e.cargo.iter().any(|s| s.contains('|')))
        {
            continue;
        }
        let mut prev = i;
        while let [j] = out[prev][..] {
            let next = &b.entities[j];
            if back[j].len() != 1
                || next.cargo != e.cargo
                || next.name.ends_with("splitter")
                || !protected.insert(j)
            {
                break;
            }
            change[j] = false;
            prev = j;
        }
    }
}

pub(super) fn size(b: &mut Board, plan: &Plan) {
    let Some(slow) = plan.belts.allowed.secondary() else {
        return;
    };
    let fast = plan.belts.allowed.primary();
    if plan.belts.input.tier != slow.key
        || plan.belts.output.tier != slow.key
        || plan.inserter_capacity_level.is_none()
        || plan.processes.iter().any(|p| p.beacons)
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
    {
        return;
    }
    let (out, back) = tracks(b);
    let incoming = bounds(b, plan, &out, false);
    let demand = bounds(b, plan, &back, true);
    let lane = crate::catalog::data().belts[slow.key].speed * 240.;
    let mut change = incoming
        .iter()
        .zip(&demand)
        .map(|(&a, &z)| {
            let rate = if a > 0. && z > 0. { a.min(z) } else { a.max(z) };
            rate > 0. && rate <= lane * 0.95 + EPS
        })
        .collect::<Vec<_>>();
    // A continuous single-source approach can carry both lanes up to
    // the first junction. Its peak is bounded by the external interface.
    for &(p, _, output) in &b.ports {
        if output {
            continue;
        }
        let Some(&origin) = b.occ.get(&p) else {
            continue;
        };
        if b.entities[origin].name != LOAD {
            continue;
        }
        let mut prev = origin;
        let mut seen = BTreeSet::new();
        while let [i] = out[prev][..] {
            if !seen.insert(i) || back[i].len() != 1 || b.entities[i].name.ends_with("splitter") {
                break;
            }
            change[i] = true;
            prev = i;
        }
    }
    let peak = crate::catalog::data().belts[fast.key].speed * 240.;
    keep_mixed_runs(b, &out, &back, &demand, peak, &mut change);
    for (i, e) in b.entities.iter_mut().enumerate() {
        if !change[i] || e.attrs.get("control_behavior").is_some() {
            continue;
        }
        if e.name == fast.ground {
            e.name = slow.ground.into();
        }
        if e.name == fast.splitter {
            e.name = slow.splitter.into();
        }
    }
    // Parallel underground mouths of equal grade block pairing, even
    // when their travel directions are opposite.
    let mut occupied = BTreeSet::<(P, u8)>::new();
    for t in b.tunnels.iter().filter(|t| t.layer == slow.layer) {
        let axis = t.d % 2;
        occupied.extend((0..=t.a.distance(t.b)).map(|n| (t.a.step(t.d, n), axis)));
    }
    for t in &mut b.tunnels {
        if t.layer != fast.layer || t.a.distance(t.b) > slow.reach() {
            continue;
        }
        let ids = [b.occ[&t.a], b.occ[&t.b]];
        if !ids
            .iter()
            .all(|&i| change[i] && b.entities[i].attrs.get("control_behavior").is_none())
        {
            continue;
        }
        let slots = (0..=t.a.distance(t.b)).map(|n| (t.a.step(t.d, n), t.d % 2));
        if slots.clone().any(|k| occupied.contains(&k)) {
            continue;
        }
        occupied.extend(slots);
        t.layer = slow.layer;
        for i in ids {
            b.entities[i].name = slow.underground.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::E;

    #[test]
    fn full_mixed_feed_holds_its_speed_until_the_lane_assignment_changes() -> Answer<()> {
        let mut b = Board::default();
        for x in 0..5 {
            let p = P(x, 0);
            b.belt(p, E)?;
            b.tag(p, "iron-plate");
            if x < 4 {
                b.tag(p, "copper-plate");
            }
        }
        let (out, back) = tracks(&b);
        let size = |head| {
            let mut change = vec![false, false, true, true, true];
            keep_mixed_runs(&b, &out, &back, &[head, 8., 6., 2., 1.], 15., &mut change);
            change
        };
        assert_eq!(size(15.), [false, false, false, false, true]);
        assert_eq!(size(14.), [false, false, true, true, true]);
        Ok(())
    }
}

//! Recompute each discharge after beacon placement. Machines in one row
//! can have unequal speeds even when they share a common service target.
use super::{discharge, extract_capacity, LONG};
use crate::{
    board::{BeltTier, Board, P, STACK},
    catalog::data,
    plan::{Plan, EPS},
    towers,
};
use serde_json::json;
use std::collections::BTreeMap;

pub(crate) fn fit(b: &mut Board, plan: &Plan) {
    let mut drops = BTreeMap::<usize, Vec<usize>>::new();
    for (i, arm) in b.entities.iter().enumerate() {
        if arm.name != STACK || arm.attrs.get("control_behavior").is_some() {
            continue;
        }
        let from = arm.pos.step(arm.d, 1);
        let to = arm.pos.step(arm.d, -1);
        if !b.get(to).is_some_and(|e| {
            e.name.ends_with("transport-belt") || e.name.ends_with("underground-belt")
        }) {
            continue;
        }
        let Some(&id) = b.occ.get(&from) else {
            continue;
        };
        if !b.entities[id].recipe.is_empty() {
            drops.entry(id).or_default().push(i);
        }
    }
    for (id, hands) in drops {
        let machine = &b.entities[id];
        let Some(op) = plan.processes.iter().find(|p| p.recipe == machine.recipe) else {
            continue;
        };
        if op.outputs.len() != 1 {
            continue;
        }
        let Some((item, qty)) = op.solid_output() else {
            continue;
        };
        let coverage = towers::coverage_at(b, machine.pos, machine.size.0);
        let rate = op.capacity(coverage) * qty / hands.len() as f64;
        let limit = data().stack(item).min(super::hand_capacity(STACK));
        let (needed, _) = discharge(rate, limit);
        for i in hands {
            let arm = &mut b.entities[i];
            let Some(batch) = arm.attrs["override_stack_size"]
                .as_u64()
                .map(|n| n as usize)
            else {
                continue;
            };
            if batch >= needed || extract_capacity(batch) + EPS >= rate {
                continue;
            }
            if needed >= limit {
                if let Some(a) = arm.attrs.as_object_mut() {
                    a.remove("override_stack_size");
                }
            } else {
                arm.attrs["override_stack_size"] = json!(needed);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Drop {
    arm: usize,
    process: usize,
    direction: u8,
    batch: usize,
    peak: f64,
}

/// A straight lane includes both ends of a tunnel. An adjacent mouth
/// facing away from the current tile belongs to a different segment.
fn next_belt(b: &Board, p: P, d: u8, reverse: bool) -> Option<P> {
    let belt = b.get(p)?;
    let tier = BeltTier::by_name(&belt.name)?;
    let entering = if reverse { "output" } else { "input" };
    if belt.name == tier.underground && belt.attrs["type"] == entering {
        return b.tunnels.iter().find_map(|u| {
            let (a, z) = if reverse { (u.b, u.a) } else { (u.a, u.b) };
            (a == p && u.layer == tier.layer && u.d == d).then_some(z)
        });
    }
    let q = p.step(d, if reverse { -1 } else { 1 });
    let next = b.get(q)?;
    let kind = BeltTier::by_name(&next.name)?;
    (next.d == d && (next.name == kind.ground || next.attrs["type"] == entering)).then_some(q)
}

/// A slow producer at the head of a shared lane can set the release
/// cadence of the whole row. A smaller full-stack batch leaves more
/// frequent gaps for downstream hands without capping the head's peak.
pub(crate) fn stagger(b: &mut Board, plan: &Plan) -> usize {
    if super::allowed::stack_height() != 4 {
        return 0;
    }
    let mut machines = BTreeMap::<usize, Vec<usize>>::new();
    for (i, arm) in b.entities.iter().enumerate() {
        if !arm.name.ends_with("inserter") {
            continue;
        }
        let reach = if arm.name == LONG { 2 } else { 1 };
        if let Some(&src) = b.occ.get(&arm.pos.step(arm.d, reach)) {
            if !b.entities[src].recipe.is_empty() {
                machines.entry(src).or_default().push(i);
            }
        }
    }
    let mut drops = BTreeMap::new();
    for (id, arms) in machines {
        let [i] = arms.as_slice() else { continue };
        let arm = &b.entities[*i];
        if arm.name != STACK || arm.attrs.get("control_behavior").is_some() {
            continue;
        }
        let tile = arm.pos.step(arm.d, -1);
        let Some(belt) = b
            .get(tile)
            .filter(|e| BeltTier::by_name(&e.name).is_some() && e.d % 2 != arm.d % 2)
        else {
            continue;
        };
        let machine = &b.entities[id];
        let Some((process, op)) = plan
            .processes
            .iter()
            .enumerate()
            .find(|(_, op)| op.recipe == machine.recipe)
        else {
            continue;
        };
        let Some((item, qty)) = op.solid_output().filter(|_| op.outputs.len() == 1) else {
            continue;
        };
        let batch = (arm.attrs["override_stack_size"].as_u64().unwrap_or(16) as usize)
            .min(data().stack(item));
        let peak = op.capacity(towers::coverage_at(b, machine.pos, machine.size.0)) * qty;
        drops.insert(
            (tile, arm.d),
            Drop {
                arm: *i,
                process,
                direction: belt.d,
                batch,
                peak,
            },
        );
    }
    let mut edits = Vec::new();
    for (&(p, side), &head) in &drops {
        if !matches!(head.batch, 8 | 12 | 16) || head.peak > extract_capacity(head.batch - 4) + EPS
        {
            continue;
        }
        let board = &*b;
        let neighbors = |reverse| {
            std::iter::successors(Some(p), move |&q| next_belt(board, q, head.direction, reverse))
                .skip(1)
                .filter_map(|q| drops.get(&(q, side)))
        };
        if neighbors(true).next().is_some() {
            continue;
        }
        let mut faster = false;
        let aligned = neighbors(false).all(|peer| {
            faster |= peer.peak > extract_capacity(head.batch - 4) + EPS;
            peer.process == head.process && peer.batch == head.batch && peer.peak + EPS >= head.peak
        });
        if aligned && faster {
            edits.push((head.arm, head.batch - 4));
        }
    }
    for &(i, n) in &edits {
        b.entities[i].attrs["override_stack_size"] = json!(n);
    }
    edits.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N};
    use crate::plan::{self, Job};
    #[test]
    fn a_collector_crosses_only_its_own_tunnel() {
        let mut board = Board::default();
        board.underground(P(0, 0), P(5, 0), E, 7).unwrap();
        board.belt(P(3, 0), E).unwrap();
        board.belt(P(4, 0), E).unwrap();
        board.belt(P(6, 0), E).unwrap();
        assert_eq!(next_belt(&board, P(0, 0), E, false), Some(P(5, 0)));
        assert_eq!(next_belt(&board, P(5, 0), E, true), Some(P(0, 0)));
        assert_eq!(next_belt(&board, P(5, 0), E, false), Some(P(6, 0)));
        assert_eq!(next_belt(&board, P(4, 0), E, false), None);
    }

    #[test]
    fn only_the_slow_head_of_a_shared_lane_can_reduce_its_batch() {
        let job = Job::parse(&json!({
            "per_min":{"electronic-circuit":4200},"raw":["iron-plate","copper-cable"],
            "buildings":{"electronic-circuit":"electromagnetic-plant"},
            "quality":{"machines":"normal","modules":"normal","inserters":"normal","beacons":"normal"}
        }).to_string()).unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let op = &plan.processes[0];
        let mut b = Board::default();
        let mut arms = Vec::new();
        for x in [0, 4, 8] {
            b.machine(op, P(x, 0), N).unwrap();
            arms.push(b.add(STACK, P(x, 2), N, json!({})).unwrap());
        }
        for x in [-5, -2, 1, 4, 7] {
            b.beacon(P(x, -4)).unwrap();
            if x != -2 {
                b.beacon(P(x, 5)).unwrap();
            }
        }
        let belt = (0..=8)
            .map(|x| b.belt(P(x, 3), E).unwrap())
            .collect::<Vec<_>>();
        job.quality.build(job.modules, || {
            assert_eq!(stagger(&mut b, &plan), 0);
            for &id in &belt {
                b.entities[id].d = crate::board::W;
            }
            let head = arms[2];
            b.entities[head].attrs["control_behavior"] = json!({});
            assert_eq!(stagger(&mut b, &plan), 0);
            b.entities[head].attrs = json!({});
            assert_eq!(stagger(&mut b, &plan), 1);
            assert_eq!(b.entities[head].attrs["override_stack_size"], 12);
            assert!(arms[..2]
                .iter()
                .all(|&i| b.entities[i].attrs["override_stack_size"].is_null()));
            assert_eq!(stagger(&mut b, &plan), 0);
        });
    }
    #[test]
    fn each_machine_uses_its_own_coverage() {
        let job=Job::parse(&json!({
            "per_min":{"inserter":5400},"raw":["iron-plate","iron-gear-wheel","electronic-circuit"],
            "buildings":{"inserter":"assembling-machine-3"}
        }).to_string()).unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let op = &plan.processes[0];
        let mut b = Board::default();
        let mut ids = Vec::new();
        for x in [0, 3] {
            b.machine(op, P(x, 0), N).unwrap();
            ids.push(
                b.add(STACK, P(x, 2), N, json!({"override_stack_size":8}))
                    .unwrap(),
            );
            b.belt(P(x, 3), E).unwrap();
        }
        b.beacon(P(6, 0)).unwrap();
        assert_eq!(towers::coverage_at(&b, P(0, 0), 3), 0);
        assert_eq!(towers::coverage_at(&b, P(3, 0), 3), 1);
        fit(&mut b, &plan);
        let grip = |i: usize| {
            b.entities[ids[i]].attrs["override_stack_size"]
                .as_u64()
                .unwrap_or(16)
        };
        assert_eq!(grip(0), 8);
        assert_eq!(grip(1), 16);
    }
}

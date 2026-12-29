//! Size interchangeable short arms after the physical lane, module set
//! and beacon coverage are known. Material rate alone cannot price a swing.
use super::{allowed, hand_capacity, permits, throughput};
use crate::board::{BeltTier, Board, Entity, BULK};
use crate::catalog::{data, Map};
use crate::plan::{Job, Plan, EPS};
use crate::report;
use std::collections::BTreeSet;

const FAST: &str = "fast-inserter";
const BASIC: &str = "inserter";

fn profile<'a>(
    machine: &Entity,
    b: &Board,
    plan: &'a Plan,
    output: bool,
) -> Option<(&'a crate::catalog::Rates, f64)> {
    if machine.name == "recycler" || machine.attrs.get("control_behavior").is_some() {
        return None;
    }
    let op = plan
        .processes
        .iter()
        .find(|c| c.machine == machine.name && c.recipe == machine.recipe)?;
    let beacons = if op.beacons {
        crate::towers::coverage_on(b, machine.pos, machine.size)
    } else {
        0
    };
    let rates = if output { &op.outputs } else { &op.inputs };
    Some((rates, op.capacity(beacons)))
}

fn suitable(b: &Board, arm: &Entity, plan: &Plan, name: &str) -> bool {
    let db = data();
    let Some(stroke) = arm.stroke() else {
        return false;
    };
    let Some(proto) = db.inserters.get(name) else {
        return false;
    };
    let mirror = arm.attrs["mirror"] == true;
    if mirror && !proto.use_mirroring {
        return false;
    }
    let reach = proto.oriented_stroke(arm.pos, arm.d, mirror);
    if reach.pickup.tile != stroke.pickup.tile || reach.drop.tile != stroke.drop.tile {
        return false;
    }
    let Some(source) = b.get(stroke.pickup.tile) else {
        return false;
    };
    let Some(target) = b.get(stroke.drop.tile) else {
        return false;
    };
    let from = BeltTier::by_name(&source.name).is_some();
    let to = BeltTier::by_name(&target.name).is_some();
    if from && to || to && reach.drop.landing(b, target) != stroke.drop.landing(b, target) {
        return false;
    }
    let supply = (!from).then(|| profile(source, b, plan, true)).flatten();
    let demand = (!to).then(|| profile(target, b, plan, false)).flatten();
    if !from && supply.is_none() || !to && demand.is_none() {
        return false;
    }
    let items = arm
        .cargo
        .iter()
        .flat_map(|s| s.split('|'))
        .collect::<BTreeSet<_>>();
    if items.is_empty() || items.len() > 2 {
        return false;
    }
    let hand = hand_capacity(name);
    let mut effort = 0.;
    for &item in &items {
        if !permits(arm, item) || db.spoil_ticks.contains_key(item) || db.is_fluid(item) {
            return false;
        }
        let mut rate = f64::INFINITY;
        for (m, q) in [supply, demand].into_iter().flatten() {
            let Some(&v) = m.get(item) else {
                return false;
            };
            rate = rate.min(q * v);
        }
        // A transfer must remain valid if the other arms in the row idle.
        // Only the producing and consuming inventories can cap its peak.
        effort += rate * hand as f64 / hand.min(db.stack(item)) as f64;
    }
    let mut speed = if from {
        throughput(name, "feed-running-single")
    } else if to {
        throughput(name, "extract").min(throughput(name, "extract-express"))
    } else {
        throughput(name, "direct")
    };
    if items.len() > 1 {
        speed *= 0.70;
    }
    effort > 0. && effort <= speed * 0.80 + EPS
}

pub(crate) fn size_short(b: &mut Board, job: &Job, plan: &Plan) -> usize {
    if plan.belt_stack_size != Some(1)
        || plan.belts.input.stacked
        || plan.belts.output.stacked
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
        || data().heating.contains(&plan.surface)
    {
        return 0;
    }
    let tier = job.quality.inserters.name();
    let cost = |name: &str| {
        let mut bill = Map::new();
        bill.insert(format!("{name}@{tier}"), 1);
        report::cost(&bill, &job.build_prices).0
    };
    let mut choices = [BASIC, FAST, BULK].map(|k| (k, cost(k)));
    choices.sort_by(|a, b| a.1.total_cmp(&b.1));
    let locked = b
        .wires
        .iter()
        .flat_map(|w| [w[0] - 1, w[2] - 1])
        .collect::<BTreeSet<_>>();
    let mut changes = Vec::new();
    for (id, arm) in b.entities.iter().enumerate() {
        if !matches!(arm.name.as_str(), FAST | BULK)
            || locked.contains(&id)
            || arm
                .attrs
                .as_object()
                .is_none_or(|attrs| attrs.keys().any(|k| k != "quality"))
        {
            continue;
        }
        let price = choices.iter().find(|v| v.0 == arm.name).unwrap().1;
        for &(name, charge) in &choices {
            if charge + EPS >= price {
                break;
            }
            if name == BULK || !allowed(name) || !data().allowed(name, &plan.surface) {
                continue;
            }
            if suitable(b, arm, plan, name) {
                changes.push((id, name));
                break;
            }
        }
    }
    for &(id, name) in &changes {
        b.entities[id].name = name.into();
    }
    changes.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N, P, S};
    use serde_json::json;

    #[test]
    fn arm_grade_keeps_the_same_pickup_and_respects_prices() {
        let job=Job::parse(r#"{"per_min":{"advanced-circuit":10},"raw":["electronic-circuit","plastic-bar","copper-cable"],"buildings":{"advanced-circuit":"assembling-machine-2"},"machine_modules":false,"beacons":false,"inserter_capacity_level":2,"belt_stack_size":1,"belts":{"allowed":["basic","fast"]},"quality":{"machines":"normal","inserters":"normal"}}"#).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                let mut b = Board::default();
                let m = b
                    .add("assembling-machine-2", P(3, 4), N, json!({}))
                    .unwrap();
                b.entities[m].recipe = "advanced-circuit".into();
                b.belt(P(3, 1), E).unwrap();
                let i = b.add(FAST, P(3, 2), N, json!({})).unwrap();
                b.tag(P(3, 2), "copper-cable");
                let mut controlled = b.clone();
                controlled.wire(m, i, 1);
                assert_eq!(size_short(&mut controlled, &job, &plan), 0);
                let mut wrongly_facing = b.clone();
                wrongly_facing.entities[i].d = S;
                assert_eq!(size_short(&mut wrongly_facing, &job, &plan), 0);
                assert_eq!(size_short(&mut b, &job, &plan), 1);
                assert_eq!(b.entities[i].name, BASIC);
                assert_eq!(b.entities[i].stroke().unwrap().pickup.tile, P(3, 1));
                b.entities[i].name = FAST.into();
                let mut adjusted = job.clone();
                adjusted.build_prices.insert(BASIC.into(), 20.);
                assert_eq!(size_short(&mut b, &adjusted, &plan), 0);
            })
        });
    }
}

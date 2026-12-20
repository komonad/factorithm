//! Reserve a mixed belt for machines with independent downstream obligations.
//! The downstream minimum comes from a full-target material balance. The
//! upstream maximum follows the physical order of the pickups on the belt.
use super::{Machine, Model};
use crate::board::{BeltTier, Board, Entity, BULK};
use crate::catalog::data;
use crate::inserters;
use crate::plan::{Plan, EPS};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(serde::Serialize)]
pub(crate) struct Meter {
    pickup: [i32; 2],
    recipe: String,
    batch: usize,
    belt_crafts_s: f64,
    downstream_min_s: f64,
    upstream_peak_s: f64,
}

fn pair(e: &Entity) -> Option<[&str; 2]> {
    BeltTier::by_name(&e.name)?;
    let mut items = e.cargo.iter().flat_map(|k| k.split('|'));
    let a = items.next()?;
    let b = items.find(|&k| k != a)?;
    items
        .all(|k| k == a || k == b)
        .then_some([a.min(b), a.max(b)])
}

#[derive(Clone, Copy)]
struct Pickup {
    machine: usize,
    hand: usize,
}

fn outlet(machine: &Machine) -> Option<usize> {
    let mut it = machine
        .signature
        .iter()
        .filter(|(_, q)| f64::from_bits(*q) < 0.);
    let first = it.next()?.0;
    it.next().is_none().then_some(first)
}

impl Model {
    // All columns producing on this network belong to the trailing group.
    fn minimum_rate(&self, net: usize, yield_per_craft: f64) -> Option<(Vec<f64>, f64)> {
        let cost = self.limits[net]
            .0
            .iter()
            .map(|q| (-q / yield_per_craft).max(0.))
            .collect::<Vec<_>>();
        let mut limits = self.limits.clone();
        let mut require = vec![0.; self.width];
        require[0] = -1.;
        limits.push((require, -1.));
        let x = crate::linear::minimum(&cost, limits).ok()?;
        let rate = x.iter().zip(&cost).map(|(a, b)| a * b).sum::<f64>();
        Some((cost, rate))
    }
}

fn balance(
    b: &Board,
    plan: &Plan,
    model: &mut Model,
    taps: &[Pickup],
    items: [&str; 2],
    speed: f64,
) -> Option<(usize, Meter)> {
    let machine = |p: &Pickup| &model.machines[p.machine];
    let first = machine(taps.first()?);
    let op = &plan.processes[first.op];
    if taps.len() < 2 || op.outputs.len() != 1 || taps.iter().any(|t| machine(t).op != first.op) {
        return None;
    }
    let (_, yield_per_craft) = op.solid_output()?;
    let mut budget = f64::INFINITY;
    let mut units = 0.;
    for item in items {
        let q = *op.inputs.get(item)?;
        if q <= EPS {
            return None;
        }
        let layers = inserters::belt(item).layers(data(), item);
        budget = budget.min(speed * layers as f64 / (2. * q));
        units += q;
    }
    let leading_net = outlet(first)?;
    let split = taps
        .iter()
        .position(|tap| outlet(machine(tap)) != Some(leading_net))?;
    let (leading, trailing) = taps.split_at(split);
    let trailing_net = outlet(machine(&trailing[0]))?;
    if trailing
        .iter()
        .any(|t| outlet(machine(t)) != Some(trailing_net))
    {
        return None;
    }
    let mut relief = false;
    for (i, m) in model.machines.iter().enumerate() {
        if taps.iter().any(|tap| tap.machine == i) {
            continue;
        }
        for &(net, q) in &m.signature {
            if f64::from_bits(q) >= 0. {
                continue;
            }
            if net == trailing_net {
                return None;
            }
            relief |= net == leading_net;
        }
    }
    if !relief {
        return None;
    }
    let peak = leading.iter().map(|t| machine(t).capacity).sum::<f64>();
    if peak + trailing.iter().map(|t| machine(t).capacity).sum::<f64>() <= budget + EPS {
        return None;
    }
    let (tail, minimum) = model.minimum_rate(trailing_net, yield_per_craft)?;
    let excess = peak + minimum - budget;
    if minimum <= EPS || excess <= EPS {
        return None;
    }
    let max = inserters::hand_capacity(BULK);
    // An unobstructed swing bounds consumption from above. Use the
    // calibrated belt pickup rate when crediting production capacity.
    let step = inserters::throughput(BULK, "direct") / max as f64 / units;
    if step <= EPS {
        return None;
    }
    let mut choices = Vec::new();
    for tap in leading {
        let m = machine(tap);
        let hand = &b.entities[tap.hand];
        if hand.name != BULK
            || !items
                .iter()
                .all(|item| hand.cargo.iter().any(|k| k == item))
            || m.contacts
                .feed
                .iter()
                .filter(|&&id| id != tap.hand)
                .any(|&id| {
                    let other = &b.entities[id];
                    other.cargo.is_empty()
                        || other.cargo.iter().any(|k| items.contains(&k.as_str()))
                })
            || hand
                .attrs
                .as_object()
                .is_none_or(|fields| fields.keys().any(|k| k != "quality"))
        {
            continue;
        }
        let batch = ((m.capacity - excess + EPS) / step).floor() as usize;
        if batch == 0 || batch >= max {
            continue;
        }
        let loss = m.capacity - step * batch as f64;
        choices.push((tap, m.column, batch, loss));
    }
    // Prefer the smallest reduction that leaves room for the downstream
    // minimum, and verify that the remaining machines can serve both nets.
    choices.sort_by(|a, b| a.3.total_cmp(&b.3));
    for (tap, col, batch, loss) in choices {
        let upstream_peak_s = peak - loss;
        let cap = model.first_cap + col;
        let service = items
            .iter()
            .map(|item| inserters::belt_service(BULK, item, true, batch) / units)
            .fold(step * batch as f64, f64::min);
        let before = model.limits[cap].1;
        model.limits[cap].1 -= model.machines[tap.machine].capacity - service;
        model
            .limits
            .push((tail.clone(), (budget - upstream_peak_s).max(0.)));
        if model.fraction().is_some_and(|t| t >= 1. - EPS) {
            let p = b.entities[tap.hand].pos;
            model.machines[tap.machine].capacity = service;
            return Some((
                tap.hand,
                Meter {
                    pickup: [p.0, p.1],
                    recipe: op.recipe.clone(),
                    batch,
                    belt_crafts_s: budget,
                    downstream_min_s: minimum,
                    upstream_peak_s,
                },
            ));
        }
        model.limits.pop();
        model.limits[cap].1 = before;
    }
    None
}

fn proposals(b: &Board, plan: &Plan, model: &mut Model) -> Vec<(usize, Meter)> {
    let mut mixed = BTreeMap::new();
    let mut portals = BTreeMap::new();
    for t in &b.tunnels {
        if t.layer != 3 {
            portals.insert(t.a, t.b);
        }
    }
    for (i, e) in b.entities.iter().enumerate() {
        if let Some(items) = pair(e) {
            mixed.insert(i, items);
        }
    }
    if mixed.is_empty() {
        return vec![];
    }
    let mut next = BTreeMap::new();
    let mut indegree = BTreeMap::new();
    let mut incoming = BTreeSet::new();
    for (i, e) in b.entities.iter().enumerate() {
        if BeltTier::component(&e.name).is_none() {
            continue;
        }
        for at in e.tiles() {
            let dest = portals.get(&at).copied().unwrap_or_else(|| at.step(e.d, 1));
            if let Some(&j) = b.occ.get(&dest).filter(|k| mixed.contains_key(*k)) {
                if b.entities[j].d == e.d ^ 2 {
                    continue;
                }
                *indegree.entry(j).or_insert(0usize) += 1;
                if mixed.get(&i) == mixed.get(&j) {
                    next.insert(i, j);
                    incoming.insert(j);
                }
            }
        }
    }
    let mut pickups = BTreeMap::<usize, Vec<Pickup>>::new();
    for (machine, m) in model.machines.iter().enumerate() {
        for &hand in &m.contacts.feed {
            let arm = &b.entities[hand];
            let reach = if arm.name == inserters::LONG { 2 } else { 1 };
            let Some(&tile) = b.occ.get(&arm.pos.step(arm.d, reach)) else {
                continue;
            };
            if mixed.contains_key(&tile) {
                pickups
                    .entry(tile)
                    .or_default()
                    .push(Pickup { machine, hand });
            }
        }
    }
    let mut edits = Vec::new();
    for (&start, &items) in &mixed {
        if incoming.contains(&start) {
            continue;
        }
        let mut taps = Vec::new();
        let mut speed = f64::INFINITY;
        let mut seen = BTreeSet::new();
        let mut i = start;
        let mut valid = true;
        loop {
            let tile = &b.entities[i];
            let tier = BeltTier::by_name(&tile.name).unwrap();
            let rate = 480. * data().belts[tier.key].speed;
            if (i != start && indegree[&i] != 1)
                || (!taps.is_empty() && rate < speed)
                || tile.attrs.get("control_behavior").is_some()
            {
                valid = false;
                break;
            }
            speed = speed.min(rate);
            if let Some(hands) = pickups.get(&i) {
                let [tap] = hands.as_slice() else {
                    valid = false;
                    break;
                };
                if !seen.insert(tap.machine) {
                    valid = false;
                    break;
                }
                taps.push(*tap);
            }
            let Some(&j) = next.get(&i) else { break };
            i = j;
        }
        if valid {
            if let Some(edit) = balance(b, plan, model, &taps, items, speed) {
                edits.push(edit)
            }
        }
    }
    edits
}

pub(super) fn reserve(
    b: &mut Board,
    plan: &Plan,
    model: &mut Model,
    loads: &mut Value,
) -> Vec<Meter> {
    let edits = proposals(b, plan, model);
    if edits.is_empty() {
        return vec![];
    }
    for (id, edit) in &edits {
        b.entities[*id].attrs["override_stack_size"] = json!(edit.batch);
    }
    let mut updated = loads.clone();
    if revise_loads(b, plan, &edits, &mut updated).is_none() {
        for (id, _) in edits {
            if let Some(attrs) = b.entities[id].attrs.as_object_mut() {
                attrs.remove("override_stack_size");
            }
        }
        return vec![];
    }
    *loads = updated;
    edits.into_iter().map(|(_, edit)| edit).collect()
}

fn revise_loads(b: &Board, plan: &Plan, edits: &[(usize, Meter)], loads: &mut Value) -> Option<()> {
    let changed = edits
        .iter()
        .map(|(_, e)| e.recipe.as_str())
        .collect::<BTreeSet<_>>();
    for recipe in changed {
        let op = plan.processes.iter().find(|op| op.recipe == recipe)?;
        let row = loads
            .as_array_mut()?
            .iter_mut()
            .find(|row| row["recipe"] == recipe)?;
        let cap = b
            .entities
            .iter()
            .filter(|e| e.recipe == recipe && e.name == op.machine)
            .map(|e| crate::towers::commissioned_capacity(b, op, e.pos))
            .sum::<f64>();
        let rate = row["runs_s"].as_f64()?;
        if cap <= EPS || cap + EPS < rate {
            return None;
        }
        row["capacity_s"] = json!(cap);
        row["fraction"] = json!(rate / cap);
    }
    Some(())
}

#[cfg(test)]
mod tests;

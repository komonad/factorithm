//! Steady-state relaxation of a routed factory. A machine shares its
//! crafting time across its inputs and outputs. Within each connected
//! transport component items may move without loss, delay or contention.
use crate::board::{BeltTier, Board, Entity, LOAD};
use crate::catalog::data;
use crate::plan::Plan;
use std::collections::BTreeMap;
mod priority;
pub(crate) use priority::Meter;

#[derive(Clone)]
struct Components(Vec<usize>);

impl Components {
    fn new(n: usize) -> Self {
        Self((0..n).collect())
    }

    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let x = self.root(a);
        let y = self.root(b);
        self.0[x] = y;
    }

    fn merge(&mut self, members: &[usize]) {
        if let Some((&head, tail)) = members.split_first() {
            for &i in tail {
                self.join(i, head);
            }
        }
    }
}

#[derive(Default)]
struct Contacts {
    feed: Vec<usize>,
    drop: Vec<usize>,
}

fn carrier(e: &Entity) -> bool {
    e.name == LOAD || e.name.ends_with("-chest") || BeltTier::component(&e.name).is_some()
}

fn contacts(b: &Board) -> Option<(Components, BTreeMap<usize, Contacts>)> {
    let mut lines = Components::new(b.entities.len());
    let mut machines = BTreeMap::<usize, Contacts>::new();
    for bore in b.tunnels.iter().filter(|t| t.layer != 3) {
        lines.join(*b.occ.get(&bore.a)?, *b.occ.get(&bore.b)?);
    }
    for (id, e) in b.entities.iter().enumerate() {
        if e.attrs["control_behavior"]["set_recipe"] == true {
            return None;
        }
        if e.name == "recycler" {
            if !e.recipe.is_empty() {
                let dest = *b.occ.get(&crate::recovery::ejection(e.pos, e.d))?;
                if !carrier(&b.entities[dest]) {
                    return None;
                }
                machines.entry(id).or_default().drop.push(dest);
            }
            continue;
        }
        if e.name.ends_with("inserter") {
            let n = if e.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            for sign in [1, -1] {
                let endpoint = *b.occ.get(&e.pos.step(e.d, n * sign))?;
                let host = &b.entities[endpoint];
                if carrier(host) {
                    lines.join(id, endpoint);
                } else if !host.recipe.is_empty() {
                    let c = machines.entry(endpoint).or_default();
                    if sign == 1 {
                        c.drop.push(id);
                    } else {
                        c.feed.push(id);
                    }
                } else if host.name != "recycler" {
                    return None;
                }
            }
        } else if e.name == LOAD || BeltTier::component(&e.name).is_some() {
            if e.attrs["type"] == "input" {
                continue;
            }
            for at in e.tiles() {
                if let Some(&j) = b.occ.get(&at.step(e.d, 1)) {
                    let dest = &b.entities[j];
                    if dest.name == LOAD
                        || (BeltTier::component(&dest.name).is_some() && dest.d != e.d ^ 2)
                    {
                        lines.join(id, j);
                    }
                }
            }
        }
    }
    Some((lines, machines))
}

// The signature pairs each solid role with its local balance equation.
// Identical signatures can share one variable bounded by total craft speed.
#[derive(Default)]
struct Material {
    raw: Vec<usize>,
    sinks: Vec<usize>,
    feed: Vec<(usize, Vec<usize>)>,
    drop: Vec<(usize, Vec<usize>)>,
}

// A direct hand gets its material set from both recipes. An unfiltered
// feed from a shared carrier can also have a narrower set on the belt.
fn eligible(b: &Board, plan: &Plan, hands: &[usize], item: &str, output: bool) -> Vec<usize> {
    hands
        .iter()
        .copied()
        .filter(|&id| {
            let arm = &b.entities[id];
            if output && carrier(arm) {
                return true;
            }
            if !crate::inserters::accepts(arm, item) {
                return false;
            }
            let reach = if arm.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            let p = arm.pos.step(arm.d, if output { -reach } else { reach });
            let Some(peer) = b.get(p) else {
                return false;
            };
            if carrier(peer) {
                return peer.cargo.is_empty()
                    || peer
                        .cargo
                        .iter()
                        .flat_map(|k| k.split('|'))
                        .any(|k| k == item);
            }
            plan.processes.iter().any(|op| {
                op.recipe == peer.recipe
                    && op.machine == peer.name
                    && if output {
                        op.inputs.contains_key(item)
                    } else {
                        op.outputs.contains_key(item)
                    }
            })
        })
        .collect()
}

type Signature = Vec<(usize, u64)>;

struct Machine {
    op: usize,
    capacity: f64,
    contacts: Contacts,
    signature: Signature,
    column: usize,
}

struct Model {
    machines: Vec<Machine>,
    limits: Vec<(Vec<f64>, f64)>,
    width: usize,
    first_cap: usize,
}

/// Unknown hardware and oversized models stay unscored. Finite buffers
/// may supply an individual short window even with a steady-state deficit.
fn model(b: &Board, plan: &Plan) -> Option<Model> {
    if plan.processes.len() < 2 || plan.outputs_s.keys().any(|k| data().is_fluid(k)) {
        return None;
    }
    let (lines, mut links) = contacts(b)?;
    let mut commodities = BTreeMap::<&str, Material>::new();
    for (p, name, out) in &b.ports {
        if !data().is_fluid(name) {
            let entry = commodities.entry(name).or_default();
            let role = if *out {
                &mut entry.sinks
            } else {
                &mut entry.raw
            };
            role.push(*b.occ.get(p)?);
        }
    }
    let mut machines = Vec::new();
    let mut demand = Vec::<(f64, f64)>::new();
    let mut fluids = BTreeMap::new();
    for (id, e) in b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.recipe.is_empty())
    {
        let Some(index) = plan
            .processes
            .iter()
            .position(|op| op.recipe == e.recipe && op.machine == e.name)
        else {
            // Disposal capacity is separate from required production. Its
            // material may remain unused in this upper bound.
            if e.recovery.is_some() || e.name == "recycler" {
                continue;
            }
            return None;
        };
        let op = &plan.processes[index];
        let contacts = links.remove(&id).unwrap_or_default();
        let mut solid = false;
        for name in op.inputs.keys().filter(|k| !data().is_fluid(k)) {
            commodities.entry(name).or_default().feed.push((
                machines.len(),
                eligible(b, plan, &contacts.feed, name, false),
            ));
            solid = true;
        }
        for name in op.outputs.keys().filter(|k| !data().is_fluid(k)) {
            commodities.entry(name).or_default().drop.push((
                machines.len(),
                eligible(b, plan, &contacts.drop, name, true),
            ));
            solid = true;
        }
        let mut signature = Vec::new();
        for (items, sign) in [(&op.inputs, 1.), (&op.outputs, -1.)] {
            for (item, q) in items
                .iter()
                .filter(|(k, _)| data().is_fluid(k) && !plan.inputs_s.contains_key(*k))
            {
                let row = *fluids.entry(item.as_str()).or_insert_with(|| {
                    demand.push((0., 0.));
                    demand.len() - 1
                });
                signature.push((row, (sign * q).to_bits()));
            }
        }
        if solid || !signature.is_empty() {
            machines.push(Machine {
                op: index,
                capacity: crate::towers::commissioned_capacity(b, op, e.pos),
                contacts,
                signature,
                column: 0,
            });
        }
    }
    if machines.is_empty()
        || plan.outputs_s.keys().any(|k| {
            commodities
                .get(k.as_str())
                .is_none_or(|c| c.sinks.is_empty())
        })
    {
        return None;
    }
    for (item, ports) in commodities {
        let mut c = lines.clone();
        for (_, hands) in ports.feed.iter().chain(&ports.drop) {
            c.merge(hands);
        }
        let mut raw = BTreeMap::new();
        for &id in &ports.raw {
            *raw.entry(c.root(id)).or_insert(0.) += plan.belts.input.rate(data(), item);
        }
        let mut rows = BTreeMap::new();
        let mut row = |root| {
            *rows.entry(root).or_insert_with(|| {
                demand.push((0., raw.get(&root).copied().unwrap_or_default()));
                demand.len() - 1
            })
        };
        for (ids, output) in [(&ports.feed, false), (&ports.drop, true)] {
            for (i, hands) in ids {
                let m = &mut machines[*i];
                let op = &plan.processes[m.op];
                let amount = if output {
                    -op.outputs[item]
                } else {
                    op.inputs[item]
                };
                // A missing role has an isolated balance with no supply.
                let net = hands
                    .first()
                    .map_or(b.entities.len() + 2 * i + usize::from(output), |&id| {
                        c.root(id)
                    });
                m.signature.push((row(net), amount.to_bits()));
            }
        }
        // Equal withdrawals are imposed at each outlet. A disconnected
        // outlet cannot borrow capacity from a faster parallel belt.
        let terminal = ports
            .sinks
            .iter()
            .map(|&id| c.root(id))
            .map(row)
            .collect::<Vec<_>>();
        for eq in terminal {
            demand[eq].0 += plan.outputs_s.get(item)? / ports.sinks.len() as f64;
        }
    }
    compress(machines, demand)
}

fn compress(mut machines: Vec<Machine>, demand: Vec<(f64, f64)>) -> Option<Model> {
    let mut groups = BTreeMap::new();
    for (id, machine) in machines.iter().enumerate() {
        groups
            .entry((machine.op, machine.signature.clone()))
            .or_insert_with(Vec::new)
            .push(id);
    }
    if groups.len() > 256 || demand.len() > 512 {
        return None;
    }
    let width = groups.len() + 1;
    let mut limits = vec![(vec![0.; width], 0.); demand.len()];
    for ((row, rhs), (need, available)) in limits.iter_mut().zip(demand) {
        row[0] = need;
        *rhs = available;
    }
    let first_cap = limits.len();
    let unit = |i| {
        let mut row = vec![0.; width];
        row[i] = 1.;
        row
    };
    limits.push((unit(0), 1.));
    for (i, ((_, signature), ids)) in groups.into_iter().enumerate() {
        let column = i + 1;
        for (eq, amount) in signature {
            limits[eq].0[column] += f64::from_bits(amount);
        }
        let mut rate = 0.;
        for id in ids {
            machines[id].column = column;
            rate += machines[id].capacity;
        }
        limits.push((unit(column), rate));
    }
    Some(Model {
        machines,
        limits,
        width,
        first_cap,
    })
}

impl Model {
    fn fraction(&self) -> Option<f64> {
        let mut objective = vec![0.; self.width];
        objective[0] = -1.;
        crate::linear::minimum(&objective, self.limits.clone())
            .ok()
            .map(|x| x[0].clamp(0., 1.))
    }
}

pub(crate) fn coverage(b: &Board, plan: &Plan) -> Option<f64> {
    model(b, plan)?.fraction()
}

pub(crate) fn assess(
    b: &mut Board,
    plan: &Plan,
    loads: &mut serde_json::Value,
) -> Option<(f64, Vec<Meter>)> {
    let mut balance = model(b, plan)?;
    let fraction = balance.fraction()?;
    let mut changes = Vec::new();
    if fraction >= 1. - crate::plan::EPS {
        changes = priority::reserve(b, plan, &mut balance, loads);
    }
    Some((fraction, changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N, P, S, W};
    use crate::plan::{self, Job};
    use serde_json::json;

    fn fraction(b: &Board, plan: &Plan) -> Option<f64> {
        model(b, plan)?.fraction()
    }

    #[test]
    fn a_stranded_producer_changes_the_bound_without_changing_capacity() {
        let job = Job::parse(&json!({
            "per_min":{"electronic-circuit":120},
            "raw":["iron-plate","copper-plate"],
            "quality":{"machines":"normal"},
            "buildings":{"electronic-circuit":"assembling-machine-2","copper-cable":"assembling-machine-2"},
            "beacons":false,"machine_modules":false
        }).to_string()).unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let op = |k: &str| plan.processes.iter().find(|op| op.recipe == k).unwrap();
        let mut b = Board::default();
        for y in [2, 8] {
            b.machine(op("copper-cable"), P(3, y), N).unwrap();
            b.machine(op("electronic-circuit"), P(7, y), N).unwrap();
            b.port(P(0, y), "copper-plate", false).unwrap();
            b.add("inserter", P(1, y), W, json!({})).unwrap();
            let d = if y == 2 { S } else { N };
            b.add("inserter", P(7, y).step(d, 2), d, json!({})).unwrap();
            b.add("inserter", P(9, y), W, json!({})).unwrap();
        }
        b.port(P(6, 5), "iron-plate", false).unwrap();
        b.belt(P(7, 5), E).unwrap();
        b.tag(P(7, 5), "iron-plate");
        for y in 2..=8 {
            b.belt(P(10, y), if y == 8 { E } else { S }).unwrap();
        }
        b.port(P(11, 8), "electronic-circuit", true).unwrap();
        b.add("inserter", P(5, 2), W, json!({})).unwrap();
        b.add("inserter", P(3, 10), N, json!({})).unwrap();
        b.belt(P(3, 11), E).unwrap();
        assert!((fraction(&b, &plan).unwrap() - 0.5).abs() < 1e-7);
        b.add("inserter", P(5, 8), W, json!({})).unwrap();
        assert_eq!(fraction(&b, &plan), Some(1.));
        let transfer = b.occ[&P(5, 8)];
        let original = b.entities[transfer].attrs.clone();
        b.entities[transfer].attrs = json!({"use_filters":true, "filters":[{"name":"iron-plate"}]});
        assert!((fraction(&b, &plan).unwrap() - 0.5).abs() < 1e-7);
        b.entities[transfer].attrs = original;
        b.port(P(15, 10), "electronic-circuit", true).unwrap();
        assert_eq!(fraction(&b, &plan), Some(0.));
        b.entities[0].attrs["control_behavior"] = json!({"set_recipe":true});
        assert_eq!(fraction(&b, &plan), None);
    }
}

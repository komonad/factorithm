//! Steady-state relaxation of a routed factory. A machine shares its
//! crafting time across its inputs and outputs. Balances group producers
//! with their reachable consumers. Contention and delay remain relaxed.
use crate::board::{BeltTier, Board, Entity, LOAD};
use crate::catalog::{data, Rates};
use crate::plan::Plan;
use std::collections::BTreeMap;
mod priority;
mod capacity;
pub(crate) use priority::Meter;

use crate::contacts::paths::Paths;
use crate::solver::Components;

#[derive(Default)]
struct Contacts {
    feed: Vec<usize>,
    drop: Vec<usize>,
}

fn carrier(e: &Entity) -> bool {
    e.name == LOAD || e.transfer_inventory() || BeltTier::component(&e.name).is_some()
}

fn contacts(b: &Board) -> Option<BTreeMap<usize, Contacts>> {
    let mut machines = BTreeMap::<usize, Contacts>::new();
    for (id, e) in b.entities.iter().enumerate() {
        if e.open_slots()==Some(0) || e.attrs["control_behavior"]["set_recipe"] == true {
            return None;
        }
        if e.name == "recycler" {
            if !e.recipe.is_empty() {
                let dest = *b.occ.get(&e.recycler_drop())?;
                if carrier(&b.entities[dest]) {
                    machines.entry(id).or_default().drop.push(id);
                } else if crate::contacts::recycling::fixed_contact(b, e, &b.entities[dest]) {
                    if !b.entities[dest].recipe.is_empty() {
                        machines.entry(id).or_default().drop.push(id);
                        machines.entry(dest).or_default().feed.push(id);
                    }
                } else {
                    return None;
                }
            }
            continue;
        }
        if e.name.ends_with("inserter") {
            let stroke=e.stroke()?;
            for (sign,tile) in [(1,stroke.pickup.tile),(-1,stroke.drop.tile)] {
                let endpoint=*b.occ.get(&tile)?;
                let host=&b.entities[endpoint];
                if carrier(host) {
                    continue;
                } else if !host.recipe.is_empty() || host.attrs["tags"]["factorithm_node"].is_string() {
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
        }
    }
    Some(machines)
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

impl Material {
    fn balances(&self, paths:&mut Paths<'_>, count:usize, item:&str) -> Components {
        let mut groups=Components::new(count);
        let mut demand=vec![false;count];
        for &id in self.sinks.iter().chain(self.feed.iter().flat_map(|(_,v)|v)) {
            demand[id]=true;
        }
        for (_, hands) in self.feed.iter().chain(&self.drop) {
            groups.merge(hands);
        }
        // Only endpoints share a balance. An intersection at an intermediate
        // tile does not imply that an upstream machine can be supplied.
        for hands in self.raw.iter().map(std::slice::from_ref)
            .chain(self.drop.iter().map(|(_,v)|v.as_slice())) {
            if let Some(&head)=hands.first() {
                paths.walk(item,hands,|id,_| {
                    if demand[id] {groups.join(head,id);}
                });
            }
        }
        groups
    }
}

// Direct contacts must satisfy both recipes. The carrier graph determines
// which products reach a pickup on a shared belt.
fn eligible(b: &Board, plan: &Plan, paths: &Paths, hands: &[usize], item: &str, output: bool) -> Vec<usize> {
    hands
        .iter()
        .copied()
        .filter(|&id| {
            let arm = &b.entities[id];
            if let Some(point)=arm.ejection() {
                let Some(dest)=b.get(point.tile) else{return false};
                if carrier(dest) {return output;}
                return data().recipes.get(&arm.recipe).zip(data().recipes.get(&dest.recipe))
                    .is_some_and(|(a,z)|crate::contacts::accepted_products(a,z).any(|k|k==item));
            }
            if !paths.permits(id,item) {
                return false;
            }
            let Some(stroke)=arm.stroke() else {return false};
            let p=if output {stroke.drop.tile}else{stroke.pickup.tile};
            let Some(peer) = b.get(p) else {
                return false;
            };
            if carrier(peer) {
                return true;
            }
            if let Some(n) = plan.nodes.iter().find(|n| peer.attrs["tags"]["factorithm_node"] == n.id) {
                return if output { n.inputs_s.contains_key(item) } else { n.outputs_s.contains_key(item) };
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

impl Machine {
    // Process variables count crafts/s. Device variables are shares of the
    // aggregate service, so one scalar ties freight to every part input.
    fn material<'a>(&self, plan: &'a Plan) -> (&'a Rates, &'a Rates, f64) {
        if let Some(op) = plan.processes.get(self.op) {
            (&op.inputs, &op.outputs, op.runs_s)
        } else {
            let n = &plan.nodes[self.op - plan.processes.len()];
            (&n.inputs_s, &n.outputs_s, 1.)
        }
    }
}

struct Model {
    machines: Vec<Machine>,
    limits: Vec<(Vec<f64>, f64)>,
    width: usize,
    first_cap: usize,
    transfers: Vec<capacity::Transfer>,
}

/// Unknown hardware and oversized models stay unscored. Finite buffers
/// may supply an individual short window even with a steady-state deficit.
fn model(b: &Board, plan: &Plan) -> Option<Model> {
    build(b,plan,None)
}

#[cfg(not(target_arch="wasm32"))]
pub(crate) fn transport(b:&Board,plan:&Plan)->serde_json::Value {
    let mut report=Vec::new();
    let model=build(b,plan,Some(&mut report));
    let fraction=model.and_then(|m|m.fraction());
    let switched=b.entities.iter().filter(|e|e.attrs["control_behavior"]["set_recipe"]==true).count();
    serde_json::json!({"connected_supply":fraction,"flows":report,"switched":switched})
}

fn build(b:&Board,plan:&Plan,mut diagnosis:Option<&mut Vec<capacity::Bound>>)->Option<Model>{
    if (diagnosis.is_none() && plan.processes.len() < 2 && plan.nodes.is_empty())
        || plan.outputs_s.keys().any(|k| data().is_fluid(k))
        || plan.nodes.iter().any(|n| n.role != "sink" || !n.outputs_s.is_empty()
            || n.inputs_s.is_empty() || n.rate_s <= 0. || n.inputs_s.keys().any(|k| data().is_fluid(k))) {
        return None;
    }
    let mut links = contacts(b)?;
    let mut lines=Paths::new(b);
    let mut commodities = BTreeMap::<&str, Material>::new();
    for (p, name, out) in &b.ports {
        if !data().is_fluid(name) {
            if !*out {
                let id = *b.occ.get(p)?;
                if let Some([a, z]) = b.entities[id].lane_items() {
                    commodities.entry(a).or_default().raw.push(id);
                    if a != z { commodities.entry(z).or_default().raw.push(id); }
                    continue;
                }
            }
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
                eligible(b, plan, &lines, &contacts.feed, name, false),
            ));
            solid = true;
        }
        for name in op.outputs.keys().filter(|k| !data().is_fluid(k)) {
            commodities.entry(name).or_default().drop.push((
                machines.len(),
                eligible(b, plan, &lines, &contacts.drop, name, true),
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
    for (index, n) in plan.nodes.iter().enumerate() {
        let service = demand.len();
        demand.push((1., 0.));
        let mut installed = 0;
        for (id, e) in b.entities.iter().enumerate().filter(|(_,e)| e.attrs["tags"]["factorithm_node"] == n.id) {
            if e.name != n.entity { return None; }
            let contacts = links.remove(&id).unwrap_or_default();
            for name in n.inputs_s.keys() {
                commodities.entry(name).or_default().feed.push((
                    machines.len(),
                    eligible(b, plan, &lines, &contacts.feed, name, false),
                ));
            }
            let rate = if let Some(profile) = &n.profile {
                let count = crate::towers::coverage_on(b, e.pos, e.size);
                profile.capacity[count.min(profile.capacity.len() - 1)]
            } else { n.capacity_s };
            machines.push(Machine {
                op: plan.processes.len() + index,
                capacity: rate / n.rate_s,
                contacts,
                signature: vec![(service, (-1_f64).to_bits())],
                column: 0,
            });
            installed += 1;
        }
        if installed != n.count { return None; }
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
    let mut outlet_fraction=1f64;
    let mut transfers=Vec::new();
    for (item, ports) in commodities {
        let limit=if diagnosis.is_some(){1.25}else{1.};
        if let Some((bound,transfer))=capacity::estimate(b,plan,&lines,item,&ports,&machines,limit){
            if let Some(t)=transfer {transfers.push(t);}
            outlet_fraction=outlet_fraction.min(bound.fraction);
            if let Some(ref mut list)=diagnosis {list.push(bound);}
        }
        let mut c = ports.balances(&mut lines, b.entities.len(), item);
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
                let (inputs, outputs, _) = m.material(plan);
                let amount = if output { -outputs[item] } else { inputs[item] };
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
    compress(machines, demand,outlet_fraction,transfers)
}

fn compress(mut machines: Vec<Machine>, demand: Vec<(f64, f64)>,outlet_fraction:f64, transfers:Vec<capacity::Transfer>) -> Option<Model> {
    let mut groups = BTreeMap::new();
    for (id, machine) in machines.iter().enumerate() {
        groups
            .entry((machine.op, machine.signature.clone(), (!transfers.is_empty()).then_some(id)))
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
    limits.push((unit(0), outlet_fraction));
    for (i, ((_, signature, _), ids)) in groups.into_iter().enumerate() {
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
        transfers,
    })
}

impl Model {
    fn fraction(&self) -> Option<f64> {
        let mut objective = vec![0.; self.width];
        objective[0] = -1.;
        let mut limits=self.limits.clone();
        for _ in 0..=self.width {
            let x=crate::linear::minimum(&objective, limits.clone()).ok()?;
            let previous=limits.len();
            for route in &self.transfers {
                if let Some(inequality)=route.separate(&self.machines,&x) {
                    #[cfg(not(target_arch="wasm32"))]
                    if std::env::var_os("FBG_TRACE_SUPPLY").is_some() {
                        eprintln!("{} cut at {:.6}, limit {:.6}",route.item,x[0],inequality.1);
                    }
                    limits.push(inequality);
                }
            }
            if limits.len()==previous {return Some(x[0].clamp(0.,1.))}
        }
        None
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
    if plan.nodes.is_empty() && fraction >= 1. - crate::plan::EPS {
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

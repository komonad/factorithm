//! Alternate capacity bounds for parallel chains shipping one cargo.
//! A load transfer preserves both its upstream feed set and the shipment
//! request. Every dedicated hand, producer and launch window remains local.
use super::{allocation::Row, Cell, Model, Plan, EPS, P};
use crate::board::{Board, Entity};
use crate::inserters;
use std::collections::{BTreeMap, BTreeSet};

fn owner(b: &Board, mut at: P, source: P, rail: &mut BTreeMap<P, P>) {
    while let Some(e) = b.get(at).filter(|e| e.name.ends_with("belt")) {
        if rail.contains_key(&at) {
            break;
        }
        rail.insert(at, source);
        at = if e.attrs["type"] == "input" {
            let Some(t) = b.tunnels.iter().find(|t| t.a == at) else {
                break;
            };
            t.b
        } else {
            at.step(e.d, 1)
        };
    }
}

fn speed(arm: &Entity, item: &str) -> f64 {
    if !inserters::accepts(arm, item) || arm.attrs.get("control_behavior").is_some() {
        return 0.;
    }
    let n = inserters::hand_capacity(&arm.name);
    let batch = arm.attrs["override_stack_size"]
        .as_u64()
        .unwrap_or(n as u64) as usize;
    inserters::throughput(&arm.name, "direct")
        * batch.min(n).min(crate::catalog::data().stack(item)) as f64
        / n as f64
}

struct Line {
    stages: Vec<usize>,
    outlet: Option<usize>,
    ceiling: f64,
}

type Key = (String, Vec<usize>, BTreeSet<P>);

fn chains(cell: &Cell, delta: P, model: &Model, plan: &Plan) -> BTreeMap<Key, Vec<Line>> {
    let mut out = BTreeMap::new();
    let b = &cell.board;
    let Some(op) = plan.processes.get(cell.step) else {
        return out;
    };
    let Some((item, yield_each)) = op.solid_output() else {
        return out;
    };
    if op.outputs.len() != 1
        || !plan
            .nodes
            .iter()
            .any(|n| n.details["cargo"].get(item).is_some())
    {
        return out;
    }
    let mut production = BTreeMap::new();
    let mut devices = BTreeMap::new();
    for (i, g) in model.groups.iter().enumerate() {
        let [site] = g.positions.as_slice() else {
            continue;
        };
        if g.node.is_some() {
            devices.insert(*site - delta, i);
        } else if g.rates.len() == 1 {
            production.insert(*site - delta, i);
        }
    }
    let mut rail = BTreeMap::new();
    for f in &cell.inputs {
        owner(b, f.pin.p, f.pin.p, &mut rail);
    }
    let mut incoming = BTreeMap::<P, Vec<(P, &Entity)>>::new();
    let mut outgoing = BTreeMap::<P, Vec<(P, &Entity)>>::new();
    for e in &b.entities {
        let Some(s) = e.stroke() else { continue };
        let (Some(a), Some(z)) = (b.get(s.pickup.tile), b.get(s.drop.tile)) else {
            continue;
        };
        if !a.recipe.is_empty() && z.name.ends_with("belt") {
            owner(b, z.pos, a.pos, &mut rail);
        }
        incoming.entry(z.pos).or_default().push((a.pos, e));
        outgoing.entry(a.pos).or_default().push((z.pos, e));
    }
    let mut assigned = BTreeSet::new();
    'chain: for (&site, &root) in &production {
        if model.groups[root].rates[0].0 != cell.step || b.get(site).is_none() {
            continue;
        }
        let Some(dest) = outgoing.get(&site) else {
            continue;
        };
        let mut ends = BTreeSet::new();
        let mut rate = 0.;
        for &(storage, arm) in dest {
            if b.get(storage).is_none_or(|e| e.name != "steel-chest")
                || incoming[&storage].len() != 1
            {
                continue;
            }
            let Some(&[(pos, take)]) = outgoing.get(&storage).map(Vec::as_slice) else {
                continue;
            };
            ends.insert(pos);
            rate += speed(arm, item).min(speed(take, item));
        }
        if ends.len() != 1 || rate <= EPS {
            continue;
        }
        let end = *ends.first().unwrap();
        let Some(id) = b
            .get(end)
            .and_then(|e| e.attrs["tags"]["factorithm_node"].as_str())
        else {
            continue;
        };
        let Some(n) = plan.nodes.iter().find(|n| n.id == id) else {
            continue;
        };
        let Some(batch) = n.details["cargo"][item].as_f64() else {
            continue;
        };
        if batch <= EPS || n.details["cargo"].as_object().is_none_or(|v| v.len() != 1) {
            continue;
        }
        let demand = model.demand[root] * yield_each;
        if (demand - batch * n.rate_s / f64::from(n.count)).abs() > EPS {
            continue;
        }
        let closed = n.details["cargo_closed_ticks"].as_f64().unwrap_or(0.) / 60.;
        let ceiling = (batch / (closed + batch / rate)).min(n.capacity_s * batch) / demand;
        if ceiling + EPS < 1. {
            continue;
        }
        let mut feed = BTreeSet::new();
        let mut stages = vec![root];
        for &(src, _) in incoming.get(&site).into_iter().flatten() {
            if let Some(&up) = production.get(&src) {
                // An upstream branch feeding two receivers cannot transfer
                // its work independently of the sibling branch.
                if outgoing[&src].iter().any(|(p, _)| *p != site) {
                    continue 'chain;
                }
                stages.push(up);
                for &(origin, _) in incoming.get(&src).into_iter().flatten() {
                    feed.insert(*rail.get(&origin).unwrap_or(&origin));
                }
            } else {
                if b.get(src).is_some_and(|e| !e.recipe.is_empty()) {
                    continue 'chain;
                }
                feed.insert(*rail.get(&src).unwrap_or(&src));
            }
        }
        stages[1..].sort_unstable();
        stages.dedup();
        if stages.len() < 2 || feed.is_empty() || stages.iter().any(|k| assigned.contains(k)) {
            continue;
        }
        assigned.extend(stages.iter().copied());
        let steps = stages.iter().map(|&k| model.groups[k].rates[0].0).collect();
        let key = (id.to_owned(), steps, feed);
        out.entry(key).or_insert_with(Vec::new).push(Line {
            stages,
            outlet: devices.get(&end).copied(),
            ceiling,
        });
    }
    out
}

pub(super) fn pool(rows: &mut Vec<Row>, model: &Model, cells: &[Cell], offsets: &[P], plan: &Plan) {
    if !plan.nodes.iter().any(|n| n.details["cargo"].is_object()) {
        return;
    }
    let mut free = rows
        .iter()
        .filter(|r| r.branch.is_none() && r.lines.len() == 1 && r.lines[0].len() == 1)
        .map(|r| r.lines[0][0])
        .collect::<BTreeSet<_>>();
    let mut combined = Vec::new();
    for (cell, &offset) in cells.iter().zip(offsets) {
        if !cell.outputs.is_empty() {
            continue;
        }
        for cohort in chains(cell, offset, model, plan).into_values() {
            if cohort.len() < 2
                || cohort
                    .iter()
                    .any(|l| l.stages.iter().any(|k| !free.contains(k)))
            {
                continue;
            }
            let mut row = Row {
                lines: Vec::new(),
                branch: None,
                ceilings: Vec::new(),
            };
            for mut line in cohort {
                for k in &line.stages {
                    free.remove(k);
                }
                // The silo also keeps its independent service constraint.
                line.stages.extend(line.outlet);
                row.lines.push(line.stages);
                row.ceilings.push(line.ceiling);
            }
            combined.push(row);
        }
    }
    if combined.is_empty() {
        return;
    }
    rows.retain(|r| {
        r.branch.is_some()
            || r.lines.len() != 1
            || r.lines[0].len() != 1
            || free.contains(&r.lines[0][0])
    });
    let index = rows.partition_point(|r| r.branch.is_none());
    rows.splice(index..index, combined);
}

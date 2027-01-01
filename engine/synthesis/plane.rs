//! Direct insertion on an arbitrary contact graph. Machine positions are
//! independent of the cardinal directions chosen for the external belts.
use super::*;
use crate::inserters::LONG;
use std::cmp::Reverse;
use upstream::Allocation;

pub(super) mod derive;
pub(super) mod banks;
mod ports;
pub(super) use ports::terminals;
mod pose;
mod route;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug)]
pub(super) struct Probe {
    step: usize,
    sweep: usize,
    depth: usize,
    budget: usize,
}

impl Probe {
    pub(super) fn applies(self, policy: &Policy, step: usize) -> bool {
        self.step == step && policy.direct && policy.shared && policy.side_ports
    }
    pub(super) fn select(self, plan: &Plan, policy: &Policy, item: &str, q: f64) -> Option<Block> {
        // Advance rotations between sweeps even when the set of producers
        // is a multiple of the rotation period.
        let mut local = policy.clone();
        local.variant = local.variant.wrapping_add(self.sweep);
        search(plan, &local, self.step, item, q, self.depth, self.budget)
    }
}

/// One in four geometry trials visits a producer, ordered by replaceable
/// belt load. Completing a sweep gives every producer a turn at each depth.
pub(super) fn probe(plan: &Plan, trial: usize) -> Option<Probe> {
    if trial == 0 || !trial.is_multiple_of(4) {
        return None;
    }
    let mut roots = Vec::new();
    for (i, op) in plan.processes.iter().enumerate() {
        let mut outputs = op.outputs.keys();
        let Some(item) = outputs.next() else { continue };
        if outputs.next().is_some() || data().is_fluid(item) || provider(plan, item) != Some(i) {
            continue;
        }
        let local = op
            .inputs
            .iter()
            .filter(|(k, _)| !data().is_fluid(k) && provider(plan, k).is_some())
            .map(|(k, q)| op.runs_s * q / data().belt_rate(k))
            .sum::<f64>();
        if local > EPS {
            roots.push((i, local));
        }
    }
    if roots.is_empty() {
        return None;
    }
    roots.sort_by(|a, b| b.1.total_cmp(&a.1));
    let turn = trial / 4 - 1;
    let visits = 1 + turn / roots.len();
    let level = 1 + visits.ilog2() as usize;
    Some(Probe {
        step: roots[turn % roots.len()].0,
        sweep: visits - 1,
        depth: level.min(plan.processes.len().saturating_sub(1)),
        budget: 16 * level,
    })
}

fn machines(plan: &Plan, policy: &Policy, a: &Allocation, p: &pose::Pose) -> Option<Block> {
    let mut b = Block::new("plane", a.units[0].step);
    for (u, &center) in a.units.iter().zip(&p.centers) {
        b.machine(plan, u.step, center, N, u.work).ok()?;
    }
    let board = &mut b.cell.board;
    for t in &p.transfers {
        let e = &a.edges[t.edge];
        let name = &a.units[e.src].item;
        if t.long {
            let n = pose::needed(name, e.rate, policy, true)?;
            for &site in t.pads.get(..n)? {
                board
                    .add(LONG, site, (t.direction + 2) % 4, json!({}))
                    .ok()?;
                board.tag(site, name);
            }
        } else {
            hands::transfer(board, &t.pads, t.direction, name, e.rate, policy, None)?;
        }
    }
    Some(b)
}

/// A receiver owns the terminal contacts. Only the remaining ingredients
/// participate in the belt assignment.
pub(super) fn receiving(
    plan:&Plan, policy:&Policy, allocation:&Allocation, centers:&[P],
    finish:impl FnOnce(&mut Block)->Option<()>
)->Option<Block>{
    let pose=pose::fixed(plan,allocation,policy,centers)?;
    let mut b=machines(plan,policy,allocation,&pose)?;
    b.kind="node";
    finish(&mut b)?;
    Some(b)
}

pub(super) fn ingress(
    mut b:Block,plan:&Plan,policy:&Policy,allocation:&Allocation,centers:&[P],phase:usize,
)->Option<Block>{
    let pose=pose::Pose{centers:centers.to_vec(),transfers:vec![]};
    ports::fluids(&mut b.cell.board,plan,allocation,&pose,phase)?;
    let mut work=allocation.clone();
    work.outputs=0;
    let runs=ports::place(&mut b,plan,policy,&work,&pose,phase)?;
    route::connect(b,plan,runs,phase,2.*policy.lane).map(|pair|pair.0)
}

fn construct(
    plan: &Plan,
    policy: &Policy,
    a: &Allocation,
    p: &pose::Pose,
    variant: usize,
) -> Option<Block> {
    let mut b = machines(plan, policy, a, p)?;
    ports::fluids(&mut b.cell.board, plan, a, p, variant)?;
    let runs = ports::place(&mut b, plan, policy, a, p, variant)?;
    // Keep the same belt allowance while comparing placements of a cell.
    let limit = match (policy.grouped, policy.variant / 4 % 3) {
        (true, 0) => 2. * policy.lane,
        (true, 1) => policy.lane,
        _ => 0.,
    };
    let (mut result, towers) = route::connect(b, plan, runs, variant, limit)?;
    let terminal = &a.units[0];
    result.details = json!({
        "recipe":plan.processes[terminal.step].recipe, "item":terminal.item,
        "count":a.outputs, "rate":result.cell.outputs[0].rate, "towers":towers,
        "depth":depth(a),
        "direct":a.edges.len(),
        "long":p.transfers.iter().filter(|t|t.long).count(),
        "shared":shared(a),
    });
    Some(result)
}

fn depth(a: &Allocation) -> usize {
    let mut levels = vec![0; a.units.len()];
    for e in &a.edges {
        levels[e.src] = levels[e.src].max(1 + levels[e.dst]);
    }
    levels.into_iter().max().unwrap_or(0)
}

fn shared(a: &Allocation) -> bool {
    a.edges.len() > a.units.len() - a.outputs
}

/// Prefer internalizing additional stages, then compare the requested metric
/// among cells of the same depth. The outer search compares complete layouts.
fn score(
    b: &Block,
    policy: &Policy,
    a: &Allocation,
) -> (Reverse<u64>, bool, usize, usize, usize, usize) {
    let c = &b.cell;
    let area = c.size.area() as usize;
    let arms = c
        .board
        .entities
        .iter()
        .filter(|e| e.name.ends_with("inserter"))
        .count();
    let towers = b.details["towers"].as_u64().unwrap_or(0) as usize;
    if policy.objective == "ups" {
        return (Reverse(b.details["depth"].as_u64().unwrap_or(0)), false,
            crate::report::update_work(&c.board), c.inputs.len(), arms, area);
    }
    if policy.island_depth>0 {
        let (lo,hi)=c.board.bounds();
        let hull=crate::report::hull::area(&c.board,lo,hi) as usize;
        let access=c.inputs.len()+c.board.terminals.len();
        let span=c.size.0.max(c.size.1) as usize;
        let work=a.units.len()+towers;
        // Every residual feed needs a launch corridor. Price the projection
        // of a complete repeated cell, including its service burden.
        return (Reverse(0), false, hull + 9*towers + access*span/2,work,arms,area);
    }
    let primary = match policy.objective.as_str() {
        "arms" => arms,
        "inputs" => c.inputs.len(),
        "cost" => c.count + towers,
        // Each independent input approaches from outside the local hull.
        _ => area + c.inputs.len() * (c.size.0.max(c.size.1) as usize / 2),
    };
    // An isolated terminal may need another upstream production row.
    let isolated = (0..a.outputs).any(|j| !a.edges.iter().any(|e| e.dst == j));
    (
        Reverse(b.details["depth"].as_u64().unwrap_or(0)),
        isolated,
        primary,
        c.inputs.len(),
        area,
        c.board.entities.len(),
    )
}

/// q is the total item rate at the single output of this block. The budget
/// counts physical placements tried, independently of the allocation count.
pub(super) fn search(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    q: f64,
    depth_limit: usize,
    budget: usize,
) -> Option<Block> {
    if !policy.direct
        || budget == 0
        || depth_limit == 0
        || !q.is_finite()
        || q <= EPS
        || q > data().belt_rate(item) + EPS
    {
        return None;
    }
    let mut graphs = upstream::candidates(plan, policy, step, item, q, depth_limit);
    graphs.sort_by_cached_key(|a| {
        let partial = a
            .edges
            .iter()
            .filter(|e| a.units[e.dst].feed.contains_key(&a.units[e.src].item))
            .count();
        let inlets = a.units.iter().map(|u| u.feed.len()).sum::<usize>();
        (
            Reverse(depth(a)),
            partial,
            inlets,
            a.units.len(),
            Reverse(a.edges.len()),
        )
    });
    let mut queue = Vec::new();
    let mut remaining = budget;
    let mut best = None;
    for a in &graphs {
        let positions = pose::candidates(plan, a, policy, budget.clamp(4, 12));
        if !positions.is_empty() {
            queue.push((a, positions));
            if queue.len() >= budget.div_ceil(2) {
                break;
            }
        }
    }
    for pass in 0..budget {
        let mut attempted = false;
        for (a, poses) in &queue {
            let Some(p) = poses.get(pass) else {
                continue;
            };
            remaining -= 1;
            attempted = true;
            if let Some(b) = construct(plan, policy, a, p, policy.variant.wrapping_add(pass)) {
                let key = score(&b, policy, a);
                if best.as_ref().is_none_or(|(old, _)| key < *old) {
                    best = Some((key, b));
                }
            }
            if remaining == 0 {
                break;
            }
        }
        if !attempted || remaining == 0 {
            break;
        }
    }
    best.map(|(_, b)| b)
}

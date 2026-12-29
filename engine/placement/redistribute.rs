//! Reassign complete consumer demands to existing outlets. The slot count of
//! each splitter tree is fixed, while its carried rate is the sum of its leaves.

use super::{ports, topology::junction, Answer, Endpoint, Graph, Job, Pin, Plan, P};
use crate::catalog::data;
use crate::inserters::{extract_capacity, throughput};
use crate::plan::EPS;
use crate::synthesis::Block;
use serde_json::json;
use std::collections::BTreeMap;

const BLOCKED: i64 = 1 << 50;

struct Bound {
    slots: Vec<usize>,
    min: f64,
    max: f64,
}

impl Bound {
    fn violation(&self, rates: &[f64], order: &[usize]) -> Option<bool> {
        let load = self.slots.iter().map(|&i| rates[order[i]]).sum::<f64>();
        if load > self.max + EPS {
            Some(true)
        } else if load < self.min - EPS {
            Some(false)
        } else {
            None
        }
    }
}

/// The Hungarian relaxation assigns one sink per slot. If a group exceeds its
/// capacity, split on whether a sink belongs to the group, keeping symmetric
/// slot permutations in the same branch. The original assignment is feasible.
fn assign(cost: &[Vec<i64>], rates: &[f64], limits: &[Bound]) -> Option<Vec<usize>> {
    let n = cost.len();
    let mut best: i64 = (0..n).map(|i| cost[i][i]).sum();
    let mut answer = None;
    let mut candidates = vec![Vec::<(usize, usize, bool)>::new()];
    // A relaxation takes O(n³) work. A deterministic budget keeps native and
    // browser searches reproducible even when many outlets are exchangeable.
    let budget = (4_000_000 / n.saturating_pow(3).max(1)).clamp(1, 1024);
    let mut matrix = cost.to_vec();
    for _ in 0..budget {
        let Some(fixed) = candidates.pop() else { break };
        matrix.clone_from_slice(cost);
        for &(index, sink, member) in &fixed {
            for (i, row) in matrix.iter_mut().enumerate() {
                if limits[index].slots.contains(&i) != member {
                    row[sink] = BLOCKED;
                }
            }
        }
        let Some(order) = ports::assign(&matrix) else {
            continue;
        };
        if order
            .iter()
            .enumerate()
            .any(|(i, &j)| matrix[i][j] == BLOCKED)
        {
            continue;
        }
        let score = order
            .iter()
            .enumerate()
            .map(|(i, &j)| matrix[i][j])
            .sum::<i64>();
        if score >= best {
            continue;
        }
        let Some((index, overload)) = limits
            .iter()
            .enumerate()
            .find_map(|(i, v)| v.violation(rates, &order).map(|over| (i, over)))
        else {
            best = score;
            answer = Some(order);
            continue;
        };
        let slots = &limits[index].slots;
        let available = slots.iter().map(|&i| order[i]).filter(|&j| {
            matrix
                .iter()
                .enumerate()
                .any(|(i, row)| row[j] != BLOCKED && !slots.contains(&i))
        });
        let Some(sink) = available.max_by(|&i, &j| {
            let cmp = rates[i].total_cmp(&rates[j]);
            if overload {
                cmp
            } else {
                cmp.reverse()
            }
        }) else {
            continue;
        };
        for member in [true, false] {
            let mut child = fixed.clone();
            child.push((index, sink, member));
            candidates.push(child);
        }
    }
    answer
}

struct Policy {
    towers: usize,
    reserve: f64,
    hand_use: f64,
    lane: f64,
    allowance: f64,
}

impl Policy {
    fn new(job: &Job, allowance: f64) -> Self {
        let num = |key: &str, otherwise: f64| {
            job.design
                .get(key)
                .and_then(|v| v.as_f64())
                .unwrap_or(otherwise)
        };
        Self {
            towers: (num("towers", job.towers as f64) as usize).min(job.towers),
            reserve: num("reserve", 0.06),
            hand_use: num("hand_use", 0.93),
            lane: num("lane", 104.),
            allowance,
        }
    }

    /// Increasing a rate must fit every stage of the cell, including the
    /// inserters that deliver an intermediate directly to the next machine.
    fn growth(&self, plan: &Plan, block: &Block) -> f64 {
        let c = &block.cell;
        if !c.inputs.is_empty() || c.services.is_empty() {
            return 1.;
        }
        let mut upper = 1. + self.allowance;
        for service in &c.services {
            let speed =
                plan.processes[service.step].capacity(self.towers) * service.centers.len() as f64;
            upper = upper.min(speed / (service.required * (1. + self.reserve)));
        }
        let Some(chain) = block.details["chain"].as_array().filter(|v| !v.is_empty()) else {
            return upper.max(1.);
        };
        let mut hands = BTreeMap::<&str, f64>::new();
        for e in &c.board.entities {
            let Some(stroke) = e.stroke() else {
                continue;
            };
            let Some(src) = c.board.get(stroke.pickup.tile) else {
                continue;
            };
            let Some(dst) = c.board.get(stroke.drop.tile) else {
                continue;
            };
            if !src.recipe.is_empty() && !dst.recipe.is_empty() {
                *hands.entry(&src.recipe).or_default() +=
                    throughput(&e.name, "direct") * self.hand_use;
            }
        }
        let main = &plan.processes[c.step];
        for part in chain.iter().filter_map(|k| k.as_str()) {
            let Some(&input) = main.inputs.get(part) else {
                return 1.;
            };
            let Some(source) = c
                .services
                .iter()
                .map(|s| &plan.processes[s.step])
                .find(|p| p.outputs.contains_key(part))
            else {
                return 1.;
            };
            let speed = hands.get(source.recipe.as_str()).copied().unwrap_or(0.);
            upper = upper.min(speed / (input * c.required));
        }
        upper.max(1.)
    }

    fn capacity(&self, item: &str, rate: f64) -> f64 {
        let speed = self.hand_use * extract_capacity(data().stack(item).min(16));
        let count = (rate / speed - 1e-12).ceil().max(1.);
        let lane = self.lane.min(data().belt_rate(item) * 0.5);
        rate.max(lane.min(count * speed))
    }
}

fn leaves(g: &Graph, next: &[Vec<usize>], index: usize, out: &mut Vec<Endpoint>) {
    let target = g.edges[index].1;
    if g.blocks[target.owner].kind == "fork" {
        for &i in &next[target.owner] {
            leaves(g, next, i, out);
        }
    } else {
        out.push(target);
    }
}

fn goals(g: &Graph, next: &[Vec<usize>], offsets: &[P], target: Endpoint, out: &mut Vec<Pin>) {
    if junction(g.blocks[target.owner].kind) {
        for &i in &next[target.owner] {
            goals(g, next, offsets, g.edges[i].1, out);
        }
    } else {
        out.push(g.sink(target).pin.shift(offsets[target.owner]));
    }
}

fn attach(
    g: &mut Graph,
    next: &[Vec<usize>],
    index: usize,
    taps: &mut impl Iterator<Item = Endpoint>,
) -> f64 {
    let (src, dst) = g.edges[index];
    let value = if g.blocks[dst.owner].kind == "fork" {
        let rate = next[dst.owner]
            .iter()
            .map(|&i| attach(g, next, i, taps))
            .sum();
        g.blocks[dst.owner].cell.inputs[dst.port].rate = rate;
        rate
    } else {
        let target = taps
            .next()
            .expect("each splitter leaf occupies one assignment slot");
        g.edges[index].1 = target;
        g.sink(target).rate
    };
    g.blocks[src.owner].cell.outputs[src.port].rate = value;
    value
}

fn redistribute(
    g: &mut Graph,
    next: &[Vec<usize>],
    offsets: &[P],
    plan: &Plan,
    policy: &Policy,
    roots: &[usize],
) -> bool {
    let mut taps = Vec::new();
    let mut branches = Vec::new();
    let mut groups = BTreeMap::<usize, Vec<usize>>::new();
    for &i in roots {
        let start = taps.len();
        leaves(g, next, i, &mut taps);
        let slots = start..taps.len();
        groups
            .entry(g.edges[i].0.owner)
            .or_default()
            .extend(slots.clone());
        branches.push((i, slots));
    }
    if groups.len() == 1 && taps.len() == roots.len() {
        return false;
    }
    let rates = taps.iter().map(|&dst| g.sink(dst).rate).collect::<Vec<_>>();
    let destinations = taps
        .iter()
        .map(|&dst| {
            let mut ends = Vec::new();
            goals(g, next, offsets, dst, &mut ends);
            ends
        })
        .collect::<Vec<_>>();
    let mut matrix = Vec::with_capacity(taps.len());
    let mut limits = Vec::new();
    let min_rate = rates.iter().copied().fold(f64::INFINITY, f64::min);
    for (i, slots) in &branches {
        let a = g.edges[*i].0;
        let f = g.source(a);
        let from = f.pin.shift(offsets[a.owner]);
        let cap = policy.capacity(&f.name, f.rate);
        let other = min_rate * slots.len().saturating_sub(1) as f64;
        let row = destinations
            .iter()
            .zip(&rates)
            .map(|(goals, &q)| {
                if goals.is_empty() || q + other > cap + EPS {
                    return BLOCKED;
                }
                let sum = goals
                    .iter()
                    .map(|&to| i64::from(ports::estimate(from, to)))
                    .sum::<i64>();
                sum * 1_000_000 / (goals.len() * slots.len()) as i64
            })
            .collect::<Vec<_>>();
        matrix.extend(slots.clone().map(|_| row.clone()));
        if slots.len() > 1 {
            limits.push(Bound {
                slots: slots.clone().collect(),
                min: 0.,
                max: cap,
            });
        }
    }
    for (&owner, slots) in &groups {
        let initial = slots.iter().map(|&i| rates[i]).sum::<f64>();
        if initial <= EPS {
            return false;
        }
        let b = &g.blocks[owner];
        // External belt inputs are already assigned. Their producer keeps its
        // exact load while rows drawing only from fluids may trade capacity.
        let lower = if b.cell.inputs.is_empty() {
            1. - policy.allowance
        } else {
            1.
        };
        limits.push(Bound {
            slots: slots.clone(),
            min: initial * lower,
            max: initial * policy.growth(plan, b),
        });
    }
    let Some(mut order) = assign(&matrix, &rates, &limits) else {
        return false;
    };
    for (i, slots) in &branches {
        let selection = &mut order[slots.clone()];
        selection.sort_unstable();
        attach(g, next, *i, &mut selection.iter().map(|&j| taps[j]));
    }
    for (owner, slots) in groups {
        let original = slots.iter().map(|&i| rates[i]).sum::<f64>();
        let updated = slots.iter().map(|&i| rates[order[i]]).sum::<f64>();
        let b = &mut g.blocks[owner];
        let ratio = updated / original;
        if (updated - original).abs() > EPS {
            b.cell.required *= ratio;
            for service in &mut b.cell.services {
                service.required *= ratio;
            }
        }
        b.details["rate"] = json!(updated);
        b.details["branches"] = json!(b.cell.outputs.iter().map(|f| f.rate).collect::<Vec<_>>());
    }
    true
}

pub(super) fn reassign(
    g: &mut Graph,
    offsets: &[P],
    plan: &Plan,
    job: &Job,
    allowance: f64,
) -> Answer<bool> {
    let mut by_item = BTreeMap::<String, Vec<usize>>::new();
    let mut next = vec![Vec::new(); g.blocks.len()];
    for (i, &(src, _)) in g.edges.iter().enumerate() {
        next[src.owner].push(i);
        let b = &g.blocks[src.owner];
        let item = &g.source(src).name;
        if b.kind == "row"
            && b.details["branches"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
            && b.details["switch"].is_null()
            && b.cell.outputs.iter().all(|f| f.name == *item)
            && !item.contains('|')
        {
            by_item.entry(item.clone()).or_default().push(i);
        }
    }
    let policy = Policy::new(job, allowance);
    let mut changed = false;
    for (item, roots) in by_item {
        if roots.len() >= 2
            && !plan.inputs_s.contains_key(&item)
            && plan
                .processes
                .iter()
                .filter(|p| p.outputs.contains_key(&item))
                .count()
                == 1
        {
            changed |= redistribute(g, &next, offsets, plan, &policy, &roots);
        }
    }

    g.audit(plan)?;
    Ok(changed)
}

#[cfg(test)]
mod tests;

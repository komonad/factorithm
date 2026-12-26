//! Follow the routed material rather than geometric proximity. A branch can
//! supply several pickup points on the same machine, counted only once.

use super::P;
use crate::board::Board;
use crate::plan::Answer;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Priority {
    pub(super) splitter: [i32; 2],
    pub(super) item: String,
    pub(super) output_priority: String,
    pub(super) shortage_ticks: [u64; 2],
}

impl Priority {
    pub(super) fn apply(&self, b: &mut Board) -> Answer<()> {
        let [x, y] = self.splitter;
        let index = *b.occ.get(&P(x, y)).ok_or("缺少分流器")?;
        let fork = &mut b.entities[index];
        if fork.pos != P(x, y)
            || !fork.name.ends_with("splitter")
            || !fork.cargo.contains(&self.item)
            || !matches!(self.output_priority.as_str(), "left" | "right")
            || !fork.attrs["output_priority"].is_null()
        {
            return Err("分流器与测量记录不一致".into());
        }
        fork.attrs["output_priority"] = json!(self.output_priority);
        Ok(())
    }
}

type Pressure = BTreeMap<String, BTreeMap<P, u64>>;

// A free output buffer on one branch gives no evidence about the
// producers serving a different outlet of the same material.
struct Supply<'a> {
    b: &'a Board,
    upstream: Vec<Vec<usize>>,
}

impl<'a> Supply<'a> {
    fn new(b: &'a Board) -> Self {
        let (_, mut upstream) = crate::belts::tracks(b);
        for (i, arm) in b
            .entities
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.ends_with("inserter"))
        {
            let n = if arm.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            if let Some(&src) = b.occ.get(&arm.pos.step(arm.d, n)) {
                upstream[i].push(src);
            }
            if let Some(&dst) = b.occ.get(&arm.pos.step(arm.d, -n)) {
                upstream[dst].push(i);
            }
        }
        Self { b, upstream }
    }

    fn producers(&self, item: &str, start: usize) -> BTreeSet<P> {
        let mut found = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut open = self.upstream[start].clone();
        while let Some(i) = open.pop() {
            if !visited.insert(i) {
                continue;
            }
            let e = &self.b.entities[i];
            if !e.recipe.is_empty() {
                if e.cargo.iter().any(|k| k == item) {
                    found.insert(e.pos);
                }
                continue;
            }
            if !e.cargo.is_empty() && !e.cargo.iter().flat_map(|v| v.split('|')).any(|k| k == item)
            {
                continue;
            }
            if e.name.ends_with("inserter") && !crate::inserters::accepts(e, item) {
                continue;
            }
            open.extend(&self.upstream[i]);
        }
        found
    }
}

fn starving(b: &Board, case: &Value, failed: &BTreeSet<String>) -> Pressure {
    let records = case["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let pos = &row["position"];
            let p = P(
                pos["x"].as_f64()?.floor() as i32,
                pos["y"].as_f64()?.floor() as i32,
            );
            Some((p, row))
        })
        .collect::<BTreeMap<_, _>>();
    let supply = Supply::new(b);
    let mut pending = VecDeque::new();
    for item in failed {
        let mut bound = false;
        for out in case["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| o["name"] == *item && o["passed"] == false)
        {
            let (Some(x), Some(y)) = (out["position"]["x"].as_f64(), out["position"]["y"].as_f64())
            else {
                continue;
            };
            let p = P(x.floor() as i32, y.floor() as i32);
            if let Some(&id) = b.occ.get(&p) {
                pending.push_back((item.clone(), Some(id)));
                bound = true;
            }
        }
        if !bound {
            pending.push_back((item.clone(), None));
        }
    }
    let mut seen = BTreeSet::new();
    let mut demand = Pressure::new();
    while let Some((product, origin)) = pending.pop_front() {
        if !seen.insert((product.clone(), origin)) {
            continue;
        }
        let incident = origin.map(|id| supply.producers(&product, id));
        let group = records.iter().filter(|(p, _)| {
            incident.as_ref().is_none_or(|set| set.contains(*p))
                && b.get(**p)
                    .is_some_and(|e| !e.recipe.is_empty() && e.cargo.contains(&product))
        });
        let blocked = |name: &str| {
            group
                .clone()
                .map(|(_, r)| r["states"][name].as_u64().unwrap_or(0))
                .sum::<u64>()
        };
        if blocked("item_ingredient_shortage") <= blocked("full_output") {
            continue;
        }
        for (&p, r) in group {
            for (item, count) in r["lacking"].as_object().into_iter().flatten() {
                let Some(n) = count.as_u64().filter(|n| *n > 0) else {
                    continue;
                };
                demand.entry(item.clone()).or_default().insert(p, n);
                pending.push_back((item.clone(), b.occ.get(&p).copied()));
            }
        }
    }
    demand
}

fn consumers(
    b: &Board,
    item: &str,
    start: P,
    portals: &BTreeMap<P, P>,
    pickups: &BTreeMap<P, BTreeSet<P>>,
) -> BTreeSet<P> {
    let mut reached = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut open = vec![start];
    while let Some(p) = open.pop() {
        if !visited.insert(p) {
            continue;
        }
        let Some(tile) = b.get(p) else { continue };
        if !tile.cargo.is_empty()
            && !tile
                .cargo
                .iter()
                .flat_map(|s| s.split('|'))
                .any(|k| k == item)
        {
            continue;
        }
        if let Some(machines) = pickups.get(&p) {
            reached.extend(machines);
        }
        if tile.name.ends_with("splitter") {
            open.extend(tile.tiles().map(|t| t.step(tile.d, 1)));
        } else if tile.name.ends_with("belt") {
            if tile.attrs["type"] == "input" {
                if let Some(&to) = portals.get(&p) {
                    open.push(to);
                }
            } else {
                open.push(p.step(tile.d, 1));
            }
        }
    }
    reached
}

pub(super) fn choose(b: &Board, case: &Value, failed: &BTreeSet<String>) -> Option<Priority> {
    let pressure = starving(b, case, failed);
    if pressure.is_empty() {
        return None;
    }
    let mut pickups: BTreeMap<P, BTreeSet<P>> = BTreeMap::new();
    for arm in b.entities.iter().filter(|e| e.name.ends_with("inserter")) {
        let reach = if arm.name == "long-handed-inserter" {
            2
        } else {
            1
        };
        let Some(dst) = b
            .get(arm.pos.step(arm.d, -reach))
            .filter(|e| !e.recipe.is_empty())
        else {
            continue;
        };
        pickups
            .entry(arm.pos.step(arm.d, reach))
            .or_default()
            .insert(dst.pos);
    }
    let portals = b.tunnels.iter().map(|u| (u.a, u.b)).collect();
    let mut best = None;
    let mut gain = 0;
    for fork in b.entities.iter().filter(|e| {
        e.name.ends_with("splitter")
            && e.attrs["output_priority"].is_null()
            && e.attrs["filter"].is_null()
            && e.attrs["control_behavior"].is_null()
    }) {
        let [item] = fork.cargo.as_slice() else {
            continue;
        };
        let Some(ticks) = pressure.get(item) else {
            continue;
        };
        let right = (fork.d + 1) % 4;
        let Some(left) = fork
            .tiles()
            .find(|p| b.get(p.step(right, 1)).is_some_and(|e| e.pos == fork.pos))
        else {
            continue;
        };
        let mut sides = [left, left.step(right, 1)]
            .map(|p| consumers(b, item, p.step(fork.d, 1), &portals, &pickups));
        if sides.iter().any(|s| s.is_empty()) {
            continue;
        }
        // A consumer reached from both outputs cannot distinguish the priority.
        let shared = sides[0]
            .intersection(&sides[1])
            .copied()
            .collect::<BTreeSet<_>>();
        for branch in &mut sides {
            branch.retain(|p| !shared.contains(p));
        }
        let shortage_ticks =
            sides.map(|side| side.iter().filter_map(|p| ticks.get(p)).sum::<u64>());
        let delta = shortage_ticks[0].abs_diff(shortage_ticks[1]);
        if delta > gain {
            gain = delta;
            best = Some(Priority {
                splitter: [fork.pos.0, fork.pos.1],
                item: item.clone(),
                shortage_ticks,
                output_priority: if shortage_ticks[0] > shortage_ticks[1] {
                    "left"
                } else {
                    "right"
                }
                .into(),
            });
        }
    }
    best
}

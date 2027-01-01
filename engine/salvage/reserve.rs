//! A finite recovery run can exhaust a rare ingredient while the expected
//! material balance holds. Only charge an additional beacon to the feed if
//! every new recipient processes that feed and has useful throughput left.
mod shared;
use super::production::Network;
use crate::board::{square, Board, BEACON, P};
use crate::plan::{Answer, Job, Plan, EPS};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn boost(job: &Job, plan: &Plan, b: &mut Board) -> Answer<usize> {
    let Some(headroom) = job.floor.get("recovery_reserve").and_then(|v| v.as_f64()) else {
        return Ok(0);
    };
    if headroom <= 0. || !job.beacons || !job.recycle_overflow {
        return Ok(0);
    }
    let network = Network::new(plan)?;
    let fields = crate::normalize::fields(b);
    let mut count = BTreeMap::<usize, usize>::new();
    let mut unavailable = BTreeSet::new();
    let mut existing = BTreeSet::new();
    for (i, e) in b.entities.iter().enumerate() {
        if e.recipe == network.root.recipe {
            count.insert(i, 0);
        }
        if e.name == BEACON {
            existing.insert(e.pos);
        }
        if e.name.ends_with("inserter") {
            let n = if e.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            unavailable.extend([e.pos.step(e.d, n), e.pos.step(e.d, -n)]);
        }
    }
    for p in &existing {
        if let Some(field) = fields.get(p) {
            for id in &field.machines {
                if let Some(n) = count.get_mut(id) {
                    *n += 1;
                }
            }
        }
    }
    let (lo, hi) = b.bounds();
    let spans = crate::report::hull::spans(b, lo, hi);
    let available = |p: P| {
        let Some(&(l, r)) = spans.get((p.1 - lo.1) as usize) else {
            return false;
        };
        l <= p.0 && p.0 < r && !unavailable.contains(&p)
    };
    let sites = fields
        .iter()
        .filter(|(p, area)| {
            !area.machines.is_empty()
                && !area.grids.is_empty()
                && area.heat.is_empty()
                && area.machines.iter().all(|id| count.contains_key(id))
                && square(**p, 3).all(available)
        })
        .collect::<Vec<_>>();
    let rate = |n| network.machine_rate(n) * 0.5;
    let supply = b
        .ports
        .iter()
        .filter(|(_, k, out)| !out && k == network.feed)
        .count() as f64
        * job.rules().belt_rate(network.feed);
    let desired = (network.root.runs_s * (1. + headroom)).min(supply);
    let mut installed = 0;
    while count.values().map(|&n| rate(n)).sum::<f64>() + EPS < desired {
        let mut best = None;
        for &(p, area) in &sites {
            if square(*p, 3).any(|q| b.occ.contains_key(&q)) {
                continue;
            }
            let gain = area
                .machines
                .iter()
                .map(|id| {
                    let n = count[id];
                    rate(n + 1) - rate(n)
                })
                .sum::<f64>();
            if gain <= EPS {
                continue;
            }
            let score = (
                (gain * 1e8).round() as i64,
                crate::regularity::join_gain(&existing, *p),
            );
            if best.is_none_or(|(prior, _, _)| score > prior) {
                best = Some((score, *p, area));
            }
        }
        let Some((_, p, area)) = best else { break };
        b.beacon(p)?;
        existing.insert(p);
        for i in &area.machines {
            *count.get_mut(i).unwrap() += 1;
        }
        installed += 1;
    }
    Ok(installed)
}

/// At balance, fluctuations in a recovered item leave temporary gaps in a
/// consumer's input. The consumer needs spare crafting speed to catch up
/// once the next batch arrives. Other inputs retain their original rates.
pub(crate) fn catch_up(
    job: &Job,
    plan: &Plan,
    result: &mut crate::report::Candidate,
) -> Answer<usize> {
    let margin = job
        .floor
        .get("recovery_reserve")
        .and_then(|v| v.as_f64())
        .unwrap_or_else(|| crate::towers::margin(job));
    if margin <= 0. || !job.beacons || !job.expected || !job.recycle_overflow {
        return Ok(0);
    }
    if job.floor.get("recovery_pack").is_some_and(|v|v==true) && !plan.nodes.is_empty() {
        return shared::share(job,plan,result);
    }
    let net = Network::new(plan)?;
    let ops = net
        .factory
        .processes
        .iter()
        .filter(|op| {
            op.beacons
                && op.inputs.keys().any(|k| {
                    net.root.outputs.get(k).is_some_and(|&amount| {
                        let expected = amount * net.root.runs_s;
                        expected > EPS
                            && expected <= net.factory.inputs_s.get(k).copied().unwrap_or(0.) + EPS
                            && super::risk::Yield::per_craft(net.root, k).variance > EPS
                    })
                })
        })
        .collect::<Vec<_>>();
    let mut count = 0;
    for op in ops {
        let b = &result.b;
        let machines = b
            .entities
            .iter()
            .filter(|e| e.recipe == op.recipe)
            .collect::<Vec<_>>();
        let capacity = |layout: &Board| {
            machines
                .iter()
                .map(|e| crate::towers::commissioned_capacity(layout, op, e.pos))
                .sum::<f64>()
        };
        let speed = capacity(b);
        let goal = op.runs_s * (1. + margin);
        if machines.is_empty() || speed + EPS >= goal {
            continue;
        }
        let served = crate::power::supplied_tiles(b, job)?;
        let (lo, hi) = b.bounds();
        let keep = b
            .entities
            .iter()
            .filter_map(|e| e.stroke())
            .flat_map(|s| [s.pickup.tile, s.drop.tile])
            .collect::<BTreeSet<_>>();
        let mut sites = BTreeSet::new();
        for e in &machines {
            for p in square(e.pos, e.size.0 + 8) {
                if p.0 <= lo.0 + 1
                    || p.0 >= hi.0 - 2
                    || !square(p, 3).any(|q| served.contains(&q))
                    || square(p, 3).any(|q| b.occ.contains_key(&q) || keep.contains(&q))
                {
                    continue;
                }
                let height = hi.1.max(p.1 + 2) - lo.1.min(p.1 - 1);
                if job.max_interface.is_some_and(|n| height > n) {
                    continue;
                }
                let mut hits = 0;
                let mut unrelated = false;
                for host in &b.entities {
                    if host.recipe.is_empty() {
                        continue;
                    }
                    let left = host.pos - P(host.size.0 / 2 + 4, host.size.1 / 2 + 4);
                    if (p - left).inside(host.size + P(8, 8)) {
                        if host.recipe != op.recipe {
                            unrelated = true;
                            break;
                        }
                        hits += 1usize;
                    }
                }
                if !unrelated && hits > 0 {
                    sites.insert((height, std::cmp::Reverse(hits), p));
                }
            }
        }
        for (_, _, p) in sites {
            let mut next = b.clone();
            next.beacon(p)?;
            let added = capacity(&next);
            if added <= speed + EPS {
                continue;
            }
            let (a, z) = next.bounds();
            if a != P(0, 0) {
                let mut shifted = Board::default();
                shifted.append(&next, P(0, 0) - a)?;
                next = shifted;
            }
            if crate::power::extend_lightning(&mut next, z - a, job, &plan.surface).is_err() {
                continue;
            }
            let mut physical = crate::report::estimate(&next, job, plan, &result.heating);
            let mut trial = crate::report::Candidate {
                b: next,
                ..result.clone()
            };
            trial
                .metrics
                .as_object_mut()
                .unwrap()
                .append(physical.as_object_mut().unwrap());
            if trial.check(job, plan).is_err() {
                continue;
            }
            if let Some(load) = trial
                .loads
                .as_array_mut()
                .and_then(|v| v.iter_mut().find(|s| s["recipe"] == op.recipe))
            {
                load["capacity_s"] = serde_json::json!(added);
                load["fraction"] = serde_json::json!(op.runs_s / added);
            }
            *result = trial;
            count += 1;
            break;
        }
    }
    Ok(count)
}

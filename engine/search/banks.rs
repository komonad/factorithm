//! A steady demand admits multiple integer populations. Price each
//! population after the production graph and its supply edges are built.
use super::*;
use crate::placement::{adaptive, regions};
use std::collections::BTreeSet;
mod chains;
mod payload;
mod spacing;
pub(super) use spacing::{aisles, refine};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Bank {
    devices: u32,
    panels: u32,
    columns: u32,
}

fn shapes(job: &Job, plan: &Plan, step: usize) -> Vec<Bank> {
    let n = &plan.nodes[0];
    let fixed = job.sinks[0].count.is_some()
        || job.design.contains_key("sink_population")
        || (job.sinks[0].per_min.is_none() && job.sinks[0].cargo_per_min.is_empty());
    let max_belts = plan
        .inputs_s
        .iter()
        .filter(|(k, _)| !data().is_fluid(k))
        .map(|(k, q)| (q / plan.belts.input.rate(data(), k) - plan::EPS).ceil() as u32)
        .max()
        .unwrap_or(1)
        .max(1);
    let op = &plan.processes[step];
    let work = (op.runs_s / op.capacity(job.towers) - plan::EPS).ceil() as u32;
    let minimum = n.count;
    let target =
        ((n.rate_s / (n.capacity_s * job.utilization) - plan::EPS).ceil() as u32).max(minimum);
    let mut limits = BTreeSet::from([minimum]);
    if !fixed {
        limits.insert(target);
        if work >= minimum && work <= target.saturating_mul(2) {
            limits.insert(work);
        }
    }
    let mut shapes = BTreeSet::new();
    let high = target.min(256);
    for panels in (1..=high).filter(|p| *p <= 4 || max_belts % p == 0 || *p == max_belts) {
        for &total in &limits {
            let group = total.div_ceil(panels);
            for each in [group, group.div_ceil(2) * 2] {
                let devices = panels.saturating_mul(each);
                if devices < minimum
                    || (fixed && devices != minimum)
                    || devices > target.saturating_mul(2)
                {
                    continue;
                }
                if panels == 1 && devices > 8 && high > 1 {
                    continue;
                }
                if panels > 1 && each == 1 && minimum <= 2 {
                    continue;
                }
                let columns = if panels % 2 == 0 { 2 } else { 1 };
                shapes.insert(Bank {
                    devices,
                    panels,
                    columns,
                });
            }
        }
    }
    let mut shapes = shapes.into_iter().collect::<Vec<_>>();
    shapes.sort_by_key(|s| {
        let rows = s.panels / s.columns;
        let group = s.devices / s.panels;
        let receivers = group.div_ceil(2);
        // Width scales with the number of parallel production faces.
        // Depth follows the number of pairs that share a supply track.
        let ratio = (2 * s.columns).abs_diff(receivers * rows);
        let extra = s.panels * max_belts.div_ceil(s.panels) - max_belts;
        (
            u32::from(group % 2 == 1) + u32::from(s.panels > 1 && group == 1),
            ratio + extra + s.devices.abs_diff(target),
            s.panels,
            s.devices,
        )
    });
    shapes
}

fn receiver_feed(plan: &Plan) -> Option<(&str, usize)> {
    plan.nodes.first()?
        .inputs_s
        .iter()
        .filter(|(k, _)| !data().is_fluid(k))
        .filter_map(|(k, &rate)| {
            plan.processes
                .iter()
                .position(|p| p.outputs.contains_key(k))
                .map(|s| ((k.as_str(), s), rate))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|v| v.0)
}

/// A routed fallback can have independent rows even though a shared receiver
/// was feasible in the placement model. Reopen the contact search before
/// committing to the spacing of that fallback.
fn rematch(job: &Job, plan: &Plan, trial: usize, steps: usize) -> Vec<Job> {
    let Some((item, step)) = receiver_feed(plan) else {
        return vec![];
    };
    job.inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(job, plan, || {
                    Ok(payload::offers(job, plan, item, step, trial, steps))
                })
            })
        })
        .unwrap_or_default()
}

fn jobs(job: &Job, plan: &Plan, trial: usize, steps: usize) -> Answer<Vec<Job>> {
    if steps == 0
        || !job.floor.is_empty()
        || job.platform()
        || !regions::repeatable(plan)
        || (!plan.recycle_s.is_empty() && !crate::synthesis::stone_loop(plan))
        || !plan.fluid_void_s.is_empty()
        || data().heating.contains(&plan.surface)
        || plan.nodes.len() != 1
        || job.sinks.len() != 1
        || !job.beacons && plan.processes.is_empty()
        || !job.layout_search.is_empty()
    {
        return Ok(vec![]);
    }
    let n = &plan.nodes[0];
    if n.count < 2 || n.count > 256 || job.utilization <= 0. {
        return Ok(vec![]);
    }
    let Some((item, step)) = receiver_feed(plan) else {
        return Ok(vec![]);
    };
    let shapes = shapes(job, plan, step);
    let mut output = chains::offers(job, plan, item, step, trial, steps);
    if job.first_route.is_some() {
        let mut paired = payload::offers(job, plan, item, step, trial, steps);
        paired.append(&mut output);
        return Ok(paired);
    }
    if steps > 1 {
        let mut shapes = BTreeSet::new();
        let alternatives = output
            .iter()
            .filter(|j| {
                j.design.get("infill") != Some(&json!(true)) && !j.floor.contains_key("regions")
            })
            .filter(|j| {
                shapes.insert(
                    json!([j.design.get("choices"), j.design.get("sink_population")]).to_string(),
                )
            })
            .take(steps)
            .filter_map(|cfg| {
                let revised;
                let plan = if cfg.design.contains_key("sink_population") {
                    revised = plan::for_layout(cfg).ok()?;
                    &revised
                } else {
                    plan
                };
                adaptive::support_row(cfg, plan, trial)
            })
            .collect::<Vec<_>>();
        output.extend(alternatives);
    }
    // Each topology retains its own placement budget.
    output.extend(payload::offers(job, plan, item, step, trial, steps));
    if shapes.is_empty() || !output.is_empty() && !trial.is_multiple_of(steps.saturating_add(1)) {
        return Ok(output);
    }
    for i in 0..steps.min(3) {
        let bank = if i == 0 {
            shapes[0]
        } else {
            shapes[(trial + i) % shapes.len().min(8)]
        };
        let phase = trial + i * shapes.len();
        let mut cfg = job.clone();
        if n.count != bank.devices {
            cfg.design
                .insert("sink_population".into(), json!(bank.devices));
        }
        for (k, v) in [
            ("sink_contacts", true),
            ("shared_bank", true),
            ("individual", false),
        ] {
            cfg.design.entry(k.into()).or_insert(json!(v));
        }
        let lane = plan.belts.input.rate(data(), item) / 2.;
        if lane > 0. {
            cfg.design.entry("lane".into()).or_insert(json!(lane));
        }
        if phase % 3 != 0 && cfg.design.get("direct").is_none_or(|v| v == true) {
            cfg.design
                .entry("choices".into())
                .or_insert_with(|| json!([[item, "island_depth", 1]]));
        }
        if n.loading_fraction(item) < 1. {
            cfg.design.entry("buffers".into()).or_insert(json!(true));
        }
        let actual = if bank.devices == n.count {
            plan.clone()
        } else {
            plan::for_layout(&cfg)?
        };
        let panel = regions::divide(&actual, bank.panels as i32);
        let place = if bank.panels > 1 || phase % 3 == 0 {
            crate::inserters::dispatch(&cfg, &panel, || {
                adaptive::linked(&cfg, &panel, phase, steps.min(2))
            })
            .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut choices = vec![cfg];
        if !place.is_empty() {
            let picked = match phase % 3 {
                0 => place.iter().find(|v| v.floor.contains_key("assignment")),
                _ => place.iter().find(|v| v.floor.contains_key("sequence")),
            };
            choices.push(picked.unwrap_or(&place[phase % place.len()]).clone());
        }
        for mut j in choices {
            j.floor.entry("variant".into()).or_insert(json!(phase));
            if bank.panels > 1 {
                let inlets = panel
                    .inputs_s
                    .iter()
                    .filter(|(k, _)| !data().is_fluid(k))
                    .map(|(k, q)| {
                        (
                            k,
                            (q / plan.belts.input.rate(data(), k) - plan::EPS).ceil() as u32,
                        )
                    })
                    .collect::<BTreeMap<_, _>>();
                j.floor.insert("inlets".into(), json!(inlets));
                j.floor.insert("regions".into(),json!({"count":bank.panels,"columns":bank.columns,
                    "span":crate::pipeline::LIMIT,"aisle":1,"trial":0,"utilization":job.utilization,"transverse":false}));
            }
            output.push(j);
        }
    }
    Ok(output)
}

pub(super) fn offers(job: &Job, plan: &Plan, trial: usize, steps: usize) -> Vec<Job> {
    job.inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(job, plan, || jobs(job, plan, trial, steps))
            })
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod branch_tests {
    use super::*;
    use crate::plan::for_layout;

    #[test]
    fn two_receivers_share_a_middle_producer_without_losing_the_detached_floor() {
        let mut source: Value = serde_json::from_str(include_str!(
            "../../examples/facilities/orbital-metallurgy.json"
        ))
        .unwrap();
        source["sinks"][0]["cargo_per_min"]["metallurgic-science-pack"] = json!(7680);
        let base = Job::parse(&source.to_string()).unwrap();
        let plan = for_layout(&base).unwrap();
        let entries = offers(&base, &plan, 0, 2);
        let mut joined = entries
            .iter()
            .filter(|v| v.design.get("shared_branches") == Some(&json!(true)));
        let plain = joined.clone().any(|v| !v.floor.contains_key("sequence"));
        let ordered = joined.find(|v| v.floor.contains_key("sequence")).unwrap();
        assert!(plain);
        let plan = for_layout(ordered).unwrap();
        let graph = ordered
            .inserters
            .scope(|| {
                ordered.quality.build(ordered.modules, || {
                    crate::inserters::dispatch(ordered, &plan, || {
                        crate::synthesis::lower(ordered, &plan, 0)
                    })
                })
            })
            .unwrap();
        let bank = &graph
            .blocks
            .iter()
            .find(|u| u.kind == "node")
            .unwrap()
            .cell
            .board;
        let mut links = BTreeMap::<_, BTreeSet<_>>::new();
        for hand in &bank.entities {
            let Some(path) = hand.stroke() else { continue };
            let (Some(from), Some(to)) = (bank.get(path.pickup.tile), bank.get(path.drop.tile))
            else {
                continue;
            };
            if from.recipe == "tungsten-carbide" && to.recipe == "metallurgic-science-pack" {
                links.entry(from.pos).or_default().insert(to.pos);
            }
        }
        assert_eq!(links.len(), 2);
        assert!(links.values().all(|v| v.len() == 2));
        assert_eq!(links.values().flatten().collect::<BTreeSet<_>>().len(), 4);
    }
}

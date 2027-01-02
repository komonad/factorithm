//! Feasibility search with a short negotiation before route and service refinement.
use super::{attempt, limits, selection, Candidate, Job, Plan};
use serde_json::json;

use crate::plan::RouteBounds;
use std::borrow::Cow;

pub(super) fn placement(job: &Job) -> Cow<'_, Job> {
    let keep = match job.first_route.filter(|_| job.best_effort) {
        Some(RouteBounds::Interface) => Some("max_interface_width"),
        Some(RouteBounds::Depth) => Some("max_depth"),
        Some(RouteBounds::Free) => None,
        _ => return Cow::Borrowed(job),
    };
    Cow::Owned(limits::relaxed(job, keep))
}

fn route(cfg: &Job, job: &Job, plan: &Plan, round: usize) -> super::Answer<Candidate> {
    let mut v = attempt(cfg, plan, round)?;
    if v.dispatch.is_none() {
        let mut service = job.clone();
        service.first_route = cfg.first_route;
        super::services(&mut v, &service, plan);
    }
    crate::contacts::warehouse::align(&mut v.b)?;
    v.admit(job, plan)?;
    #[cfg(target_arch = "wasm32")]
    {
        let key = super::telemetry::fingerprint(&v.b);
        crate::progress::candidate(&super::telemetry::row(job, &v, key));
    }
    Ok(v)
}

fn route_bounds(job: &Job, plan: &Plan) -> Vec<RouteBounds> {
    use RouteBounds::*;
    let width_miss = job.max_interface.is_some_and(|h| {
        plan.lower_bound["minimum_interface"]
            .as_i64()
            .is_some_and(|w| w > i64::from(h))
    });
    let area_miss = job.max_interface.zip(job.max_depth).is_some_and(|(h, w)| {
        plan.lower_bound["area"]
            .as_f64()
            .is_some_and(|a| a > f64::from(h) * f64::from(w))
    });
    let mut choices = vec![Requested];
    if limits::active(job) {
        if width_miss || area_miss {
            choices.clear();
        } else if !job.recycle_overflow && job.max_interface.is_some() && job.max_depth.is_some() {
            choices.extend([Interface, Depth]);
        }
        if !choices.is_empty() && !job.recycle_overflow && choices.len() == 1 {
            choices.resize(3, Requested);
        }
        choices.push(Free);
    }
    if !job.recycle_overflow {
        choices.resize(4, *choices.last().unwrap());
        if choices.iter().filter(|&&b| b == Free).count() == 1 {
            choices.push(Free);
        }
    }
    choices
}

/// Multiple output bands compete for the same frontage. Compare the two
/// shelf orders on their mounted port envelopes before negotiating wires.
fn outlet_order(job: &Job, plan: &Plan, trial: usize) -> usize {
    if !job.beacons
        || job.objective != "area"
        || !plan.nodes.is_empty()
        || plan.outputs_s.len() < 2
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
        || job.recycle_overflow
        || !super::default_shared(plan)
        || crate::placement::explore::large(job, plan)
        || crate::catalog::data().heating.contains(&plan.surface)
    {
        return trial;
    }
    let start = trial & !1;
    let rank = |index| -> super::Answer<_> {
        let demand = super::design_plan(job, plan);
        let mut g = crate::synthesis::lower(job, &demand, index)?;
        crate::discharge::stage(&mut g, job, &demand)?;
        crate::placement::adaptive::apply(job, &mut g)?;
        let frame = crate::placement::Outline::prepare(job, &demand, &mut g, index)?;
        let cuts = frame.margins(job, &demand, &g, index)?;
        let mut cfg = job.clone();
        cfg.floor.insert(
            "crop".into(),
            json!(cuts.first().copied().unwrap_or_default()),
        );
        let p = crate::placement::mount(&cfg, &demand, &mut g, index, &frame)?;
        let overflow = (p.size.0 - 2 - job.max_depth.unwrap_or(i32::MAX)).max(0)
            + (p.size.1 - job.max_interface.unwrap_or(i32::MAX)).max(0);
        Ok((overflow, p.size.area()))
    };
    let scores = job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::inserters::dispatch(job, plan, || Ok([rank(start).ok(), rank(start + 1).ok()]))
        })
    });
    match scores {
        Ok([left, Some(right)]) if left.is_none_or(|value| right < value) => trial ^ 1,
        _ => trial,
    }
}

pub(super) fn solve(job: &Job, plan: &Plan, round: usize) -> Option<Candidate> {
    if !job.floor.is_empty()
        || !job.design.is_empty()
        || !job.layout_search.is_empty()
        || !job.allocation.is_empty()
        || job.joint_search_steps == Some(0)
        || plan.processes.len() <= 1 && plan.nodes.is_empty() && !job.recycle_overflow
    {
        return None;
    }
    let bounds = route_bounds(job, plan);
    let mut cfg = job.clone();
    cfg.first_route = Some(bounds[0]);
    let cfg = placement(&cfg);
    let count = plan
        .processes
        .iter()
        .map(|op| {
            (op.runs_s / op.capacity(job.towers) / job.utilization - crate::plan::EPS).ceil() as u64
        })
        .sum::<u64>();
    let large =
        count > 256 || job.recycle_overflow && plan.nodes.iter().any(|node| node.count >= 4);
    if cfg.recycle_overflow && plan.nodes.is_empty() {
        let (columns, _) = crate::salvage::opposed(&cfg, plan, round);
        for (i, candidate) in columns.iter().enumerate() {
            crate::progress::batch("校核对向回收列", i + 1, columns.len());
            if let Ok(v) = route(candidate, job, plan, 0) {
                if !selection::supply_deficit(&v.metrics) {
                    return Some(v);
                }
            }
        }
    }
    let mut near = None;
    if !cfg.recycle_overflow {
        if !plan.nodes.is_empty() {
            if let Some(v) = receiver_rows(&cfg, job, plan, round) {
                if limits::penalty(job, &v.metrics).0 == 0. {
                    return Some(v);
                }
                near = Some(v);
            }
        } else if let Some(v) = parallel_rows(&cfg, job, plan, round) {
            return Some(v);
        } else if let Some(v) = aligned_rows(&cfg, job, plan, round) {
            return Some(v);
        }
    }
    if large {
        if let Some(v) = panels(job, plan, round) {
            return preferred(job, near.into_iter().chain([v]).collect());
        }
    }
    if !large
        && !cfg.beacons
        && !cfg.recycle_overflow
        && plan.nodes.is_empty()
        && plan.outputs_s.len() > 1
        && plan.recycle_s.is_empty()
    {
        if let Some(draft) = crate::placement::explore::front(&cfg, plan, round) {
            crate::progress::stage("匹配成品排与共用供料面");
            if let Ok(v) = route(&draft, job, plan, 0) {
                if !selection::supply_deficit(&v.metrics) {
                    return Some(v);
                }
            }
        }
    }
    for (i, &bound) in bounds.iter().enumerate() {
        crate::progress::batch("寻找可供料布局", i + 1, bounds.len());
        let mut local = job.clone();
        local.first_route = Some(bound);
        let local = placement(&local);
        // Trying a different envelope cannot consume the first seed of a
        // family. Repeated drafts within the same envelope vary their seeds.
        let repeat = bounds[..i].iter().filter(|&&v| v == bound).count();
        let index = round * bounds.iter().filter(|&&v| v == bound).count() + repeat;
        if local.recycle_overflow {
            let options = crate::salvage::candidates(&local, plan, index, None, true).0;
            if let Some(screened) = options.first() {
                if let Ok(v) = route(screened, job, plan, 0) {
                    if !selection::supply_deficit(&v.metrics) {
                        return Some(v);
                    }
                }
            }
            if i + 1 < bounds.len() {
                continue;
            }
            if !large && !plan.nodes.is_empty() {
                if let Some(v) = panels(job, plan, round) {
                    return Some(v);
                }
            }
            if let Some(v) = expanded_banks(job, plan, round) {
                return Some(v);
            }
        }
        let index = outlet_order(&local, plan, index);
        match route(&local, job, plan, index) {
            Ok(v) if !selection::supply_deficit(&v.metrics) => {
                if !selection::heat_ready(&v.metrics) {
                    near = preferred(job, near.into_iter().chain([v]).collect());
                    continue;
                }
                let mut options = near.into_iter().collect::<Vec<_>>();
                if let Some(peer) = crate::heat::self_fueled::startup_alternative(&v, plan, index) {
                    crate::progress::stage("比较启动库存和供热路径");
                    if let Ok(other) = route(&local, job, plan, peer) {
                        if !selection::supply_deficit(&other.metrics) {
                            let area = |c: &Candidate| c.metrics["area"].as_u64();
                            let time = |c: &Candidate| crate::heat::self_fueled::warmup(&c.metrics);
                            // Give a distinctly slower, denser family another
                            // placement at its own feeder density.
                            let slower = |a: &Candidate, b: &Candidate| {
                                area(a).zip(area(b)).is_some_and(|(x, y)| x < y)
                                    && time(a).zip(time(b)).is_some_and(|((x, _), (_, y))| x > y)
                            };
                            let parent = if slower(&v, &other) {
                                Some(index)
                            } else if slower(&other, &v) {
                                Some(peer)
                            } else {
                                None
                            };
                            if let Some(n) =
                                parent.and_then(crate::heat::self_fueled::next_feed_layout)
                            {
                                crate::progress::stage("比较同等供热能力下的占地");
                                if let Ok(next) = route(&local, job, plan, n) {
                                    if !selection::supply_deficit(&next.metrics) {
                                        options.push(next);
                                    }
                                }
                            }
                            options.push(other);
                        }
                    }
                }
                options.push(v);
                let best = preferred(job, options)?;
                if crate::heat::self_fueled::exceeds_warmup(job, &best.metrics) {
                    near = Some(best);
                    continue;
                }
                return Some(best);
            }
            Err(e) => crate::progress::stage(&e),
            _ => {}
        }
    }
    if near.is_some() {
        return near;
    }
    if !large && plan.outputs_s.len() > 1 {
        return panels(job, plan, round);
    }
    None
}

fn preferred(job: &Job, mut candidates: Vec<Candidate>) -> Option<Candidate> {
    if candidates.len() <= 1 {
        return candidates.pop();
    }
    let metrics = candidates.iter().map(|v| &v.metrics).collect::<Vec<_>>();
    let best = selection::select_metrics(job, &metrics).ok()??;
    Some(candidates.swap_remove(best))
}

/// Keep feasible misses while testing whether the production rows can
/// slide toward the receiver bank without losing a contact.
fn receiver_rows(cfg: &Job, job: &Job, plan: &Plan, round: usize) -> Option<Candidate> {
    let banks = super::banks::offers(cfg, plan, round, 1);
    let mut near = Vec::new();
    let steps = job.joint_search_steps.unwrap_or(2).min(2);
    for (i, bank) in banks.iter().take(2).enumerate() {
        crate::progress::batch("试排共用装货行", i + 1, banks.len().min(2));
        let Ok(v) = route(bank, job, plan, 0) else {
            continue;
        };
        if selection::supply_deficit(&v.metrics) {
            continue;
        }
        if limits::penalty(job, &v.metrics).0 == 0. {
            return Some(v);
        }
        if v.replay["floor"]["flow_rows"] == true {
            for draft in super::banks::refine(cfg, plan, &v.replay, round, steps, None) {
                let Ok(next) = route(&draft, job, plan, 0) else {
                    continue;
                };
                if selection::supply_deficit(&next.metrics) {
                    continue;
                }
                if limits::penalty(job, &next.metrics).0 == 0. {
                    return Some(next);
                }
                near.push(next);
            }
        }
        near.push(v);
    }
    preferred(job, near)
}

/// A regular beacon pitch leaves few free pickup tiles. Resolve the hand
/// contacts together with the belt paths before discarding a row order.
fn aligned_rows(cfg: &Job, job: &Job, plan: &Plan, round: usize) -> Option<Candidate> {
    let phases = cfg.joint_search_steps.unwrap_or(3).min(4);
    let mut remaining = phases * 2;
    for phase in 0..phases {
        let cycle = round.wrapping_mul(phases).wrapping_add(phase);
        let Some((layouts, _)) = super::lines::bands::offers(cfg, plan, cycle) else {
            continue;
        };
        let count = remaining.min(layouts.len());
        for (i, mut layout) in layouts.into_iter().take(count).enumerate() {
            crate::progress::batch("对齐多排生产面", i + 1, count);
            layout
                .allocation
                .insert("inventory_contacts".into(), json!(true));
            if let Ok(v) = route(&layout, job, plan, 0) {
                if !selection::supply_deficit(&v.metrics) {
                    return Some(v);
                }
            }
        }
        remaining -= count;
        if remaining == 0 {
            break;
        }
    }
    None
}

fn parallel_rows(cfg: &Job, job: &Job, plan: &Plan, round: usize) -> Option<Candidate> {
    let shapes = crate::synthesis::parallel::opening(cfg, plan, round);
    let total = shapes.len();
    for (i, (_, mut shape)) in shapes.into_iter().enumerate() {
        crate::progress::batch("试排并行生产线", i + 1, total);
        let mut fraction = 1.;
        for pass in 0..=2 {
            let v = match route(&shape, job, plan, 0) {
                Ok(value) => value,
                Err(reason) => {
                    crate::progress::stage(&reason);
                    break;
                }
            };
            if !selection::supply_deficit(&v.metrics) {
                return Some(v);
            }
            if cfg.beacons || pass == 2 {
                break;
            }
            // A fixed number of rows can strand capacity on one side of a split.
            // Resize using the measured service fraction and audit the new branches.
            let Some(bound) = v.metrics["connected_supply"]
                .as_f64()
                .filter(|&q| q >= 0.5 && q < 1. - crate::plan::EPS)
            else {
                break;
            };
            crate::progress::stage("按供料缺口调整生产排");
            let reserve = ((fraction / bound - 1.) * 100.).ceil() as u8;
            shape.floor.get_mut("parallel_rows").unwrap()["capacity_reserve_percent"] =
                json!(reserve);
            fraction = 1. + f64::from(reserve) / 100.;
        }
    }
    None
}

/// A rate target can have a prime minimum number of receivers. Give each
/// bank the same integer capacity and replan the same total cargo flow.
fn expanded_banks(job: &Job, plan: &Plan, round: usize) -> Option<Candidate> {
    let [sink] = job.sinks.as_slice() else {
        return None;
    };
    let [node] = plan.nodes.as_slice() else {
        return None;
    };
    if !job.best_effort
        || sink.count.is_some()
        || sink.cargo_per_min.is_empty()
        || node.count < 3
        || node.count.is_multiple_of(2)
    {
        return None;
    }
    let mut free = limits::relaxed(job, None);
    free.first_route = Some(RouteBounds::Free);
    let mut capacity = free.clone();
    let count = node.count.checked_add(1)?;
    capacity
        .design
        .insert("sink_population".into(), json!(count));
    let revised = crate::plan::for_layout(&capacity).ok()?;
    let mut panels = crate::placement::regions::initial_panels(&free, &revised, round);
    // The common service strip occupies part of the two beacon faces.
    // Size production rows for the remaining pads, then audit actual coverage.
    for panel in &mut panels {
        let groups = panel.floor["regions"]["count"].as_u64()? as u32;
        let towers =
            crate::salvage::shared_face_budget(&free, &revised, (count / groups).is_multiple_of(2));
        panel.design.insert("sink_population".into(), json!(count));
        panel.design.insert("towers".into(), json!(towers));
    }
    try_panels(job, plan, &panels)
}

/// A failed whole-floor negotiation can still have routable fractional
/// demands. Validate the joined plant against the original job.
fn panels(job: &Job, plan: &Plan, round: usize) -> Option<Candidate> {
    if !job.best_effort {
        return None;
    }
    let mut free = limits::relaxed(job, None);
    free.first_route = Some(RouteBounds::Free);
    let panels = crate::placement::regions::initial_panels(&free, plan, round);
    try_panels(job, plan, &panels)
}

fn try_panels(job: &Job, plan: &Plan, panels: &[Job]) -> Option<Candidate> {
    for (i, panel) in panels.iter().enumerate() {
        crate::progress::batch("分区布线与成品汇合", i + 1, panels.len());
        if let Ok(v) = route(panel, job, plan, 0) {
            if !selection::supply_deficit(&v.metrics) {
                return Some(v);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{plan::Effort, search::Search};
    use serde_json::Value;

    #[test]
    fn first_stops_at_an_admitted_layout_even_with_geometric_excess() {
        let mut source = json!({
            "per_min":{"iron-gear-wheel":120}, "raw":["iron-plate"],
            "constraints":{"max_arms":0}, "effort":"first"
        });
        let mut search = Search::new(&source.to_string()).unwrap();
        search.step();
        assert_eq!(search.summary()["stop_reason"], "first");
        let result: Value = serde_json::from_str(&search.finish().unwrap()).unwrap();
        assert_eq!(result["outputs_s"]["iron-gear-wheel"], 2.);
        assert_eq!(result["search"]["violations"][0]["key"], "max_arms");
        assert!(search.retain_display(&result["metrics"]).unwrap());
        let board = search.cached.as_ref().unwrap();
        let row = crate::search::telemetry::row(&search.job, board, 123);
        assert_eq!(row["metrics"]["depth"], result["metrics"]["depth"]);
        assert_eq!(row["relaxed"], true);
        assert_eq!(row["violations"], result["search"]["violations"]);
        assert!(row.get("blueprint").is_none());
        let mut worse = result["metrics"].clone();
        worse["arms"] = json!(worse["arms"].as_u64().unwrap() + 1);
        assert!(!search.retain_display(&worse).unwrap());
        search.resume(Effort::Balanced);
        assert!(search.summary()["stop_reason"].is_null());
        source["best_effort"] = json!(false);
        source["attempts"] = json!(1);
        assert!(crate::generate(&source.to_string()).is_err());
    }

    #[test]
    fn repeated_bands_resolve_pickups_and_inlets_in_the_same_negotiation() {
        let mut input: Value =
            serde_json::from_str(include_str!("../../examples/metallurgy.json")).unwrap();
        input["effort"] = json!("first");
        input["attempts"] = json!(1);
        let result: Value =
            serde_json::from_str(&crate::generate(&input.to_string()).unwrap()).unwrap();
        let settings = &result["search"]["replay"];
        assert!(settings["floor"]["assignment"]["pads"].is_array());
        assert_eq!(settings["allocation"]["movable_inputs"], true);
        assert_eq!(settings["allocation"]["inventory_contacts"], true);
        assert!(!selection::supply_deficit(&result["metrics"]));
    }

    #[test]
    fn mounted_outlet_orders_keep_both_variants_and_lead_with_the_smaller_floor() {
        let mut source: Value =
            serde_json::from_str(include_str!("../../examples/circuits-normal.json")).unwrap();
        source["effort"] = json!("first");
        source["attempts"] = json!(1);
        let job = Job::parse(&source.to_string()).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let mut cfg = job.clone();
        cfg.first_route = Some(RouteBounds::Requested);
        let order = [0, 1].map(|trial| outlet_order(&cfg, &plan, trial));
        assert_ne!(order[0], order[1]);
        let areas = order.map(|trial| {
            let routed = route(&cfg, &job, &plan, trial).unwrap();
            routed.metrics["area"].as_u64().unwrap()
        });
        assert!(areas[0] < areas[1]);
    }

    #[test]
    fn limited_local_fuel_compares_heat_feeds_before_accepting_the_first_route() {
        let mut source: Value =
            serde_json::from_str(include_str!("../../examples/ice-platform.json")).unwrap();
        source["effort"] = json!("first");
        source["attempts"] = json!(1);
        let job = Job::parse(&source.to_string()).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let mut cfg = job.clone();
        cfg.first_route = Some(RouteBounds::Requested);
        let mut initial = route(&cfg, &job, &plan, 1).unwrap();
        let other = crate::heat::self_fueled::startup_alternative(&initial, &plan, 1).unwrap();
        assert_ne!(
            crate::heat::self_fueled::distributed(&job, 1),
            crate::heat::self_fueled::distributed(&job, other)
        );
        let start = |v: &Candidate| v.heating["estimated_startup_s"].as_u64().unwrap();
        let area = |v: &Candidate| v.metrics["area"].as_u64().unwrap();
        let compact = solve(&job, &plan, 0).unwrap();
        assert!(selection::heat_ready(&compact.metrics));
        assert!(start(&compact) <= job.warmup.as_u64().unwrap());
        assert!(area(&compact) <= area(&initial));

        let peer = route(&cfg, &job, &plan, other).unwrap();
        assert!(selection::heat_ready(&peer.metrics));
        assert!(start(&peer) < start(&compact));
        assert!(area(&compact) < area(&peer));
        assert!(peer.metrics["grid_charge_s"].as_u64().unwrap() > start(&compact));
        assert!(
            compact.metrics["fuel_power_watts"].as_f64().unwrap()
                < compact.heating["capacity_watts"].as_f64().unwrap()
        );
        let mut early = job.clone();
        early.warmup = json!(start(&compact) - 1);
        let retained = solve(&early, &plan, 0).unwrap();
        assert_eq!(area(&retained), area(&compact));
        initial.heating["seed"] = json!(10000);
        assert!(crate::heat::self_fueled::startup_alternative(&initial, &plan, 1).is_none());
    }

    #[test]
    fn first_does_not_lower_raw_material_requirements() {
        let cfg = json!({
            "per_min":{"automation-science-pack":90},
            "raw":["iron-plate","copper-plate"], "input_limits_s":{"iron-plate":0.02},
            "constraints":{"max_interface_width":1},"effort":"first","attempts":1
        });
        assert!(crate::generate(&cfg.to_string()).is_err());
    }

    #[test]
    fn source_dispatch_replays_with_original_targets_after_size_relaxation() {
        let mut cfg: Value = serde_json::from_str(include_str!(
            "../../examples/facilities/direct-smelting.json"
        ))
        .unwrap();
        cfg["effort"] = json!("first");
        cfg["constraints"] = json!({"max_interface_width":1,"max_depth":1,"max_arms":0});
        cfg["attempts"] = json!(1);
        let mut search = Search::new(&cfg.to_string()).unwrap();
        search.step();
        let value: Value = serde_json::from_str(&search.finish().unwrap()).unwrap();
        assert_eq!(value["outputs_s"]["iron-plate"], 1.);
        assert_eq!(value["search"]["violations"].as_array().unwrap().len(), 3);
        assert_eq!(search.summary()["stop_reason"], "first");
        search.cached = None;
        let replayed: Value = serde_json::from_str(&search.finish().unwrap()).unwrap();
        assert_eq!(replayed["blueprint"], value["blueprint"]);
        cfg["best_effort"] = json!(false);
        assert!(crate::generate(&cfg.to_string()).is_err());
    }

    #[test]
    fn rapid_layout_rebuilds_after_the_worker_cache_is_evicted() {
        let cfg = json!({
            "per_min":{"automation-science-pack": 120}, "raw":["copper-plate","iron-plate"],
            "constraints":{"max_area":10}, "effort":"first","attempts":1
        });
        let mut search = Search::new(&cfg.to_string()).unwrap();
        search.step();
        let output: Value = serde_json::from_str(&search.finish().unwrap()).unwrap();
        assert!(output["search"]["replay"]["first_route"].is_string());
        let mut resumed = search.job.clone();
        resumed.effort = Some(Effort::Balanced);
        let branch = super::super::resolve(&resumed, &output["search"]["replay"]).unwrap();
        assert_eq!(branch.first_route, None);
        assert_eq!(branch.constraints, resumed.constraints);
        search.cached = None;
        let replay: Value = serde_json::from_str(&search.finish().unwrap()).unwrap();
        assert_eq!(replay["blueprint"], output["blueprint"]);
        assert_eq!(
            output["search"]["violations"],
            replay["search"]["violations"]
        );
    }
}

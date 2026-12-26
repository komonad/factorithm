//! Incremental search. Trial indices identify complete deterministic layouts.

use crate::catalog::data;
use crate::placement::explore::Refinement;
use crate::plan::{Answer, Job, Plan};
use crate::report::Candidate;
use crate::{cell, fabric, floor, heat, plan, power, report};
use serde_json::{json, Value};
use std::collections::BTreeMap;

mod effort;
mod limits;
mod lines;
mod parallel;
mod schedule;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod study;
pub(crate) use schedule::branch_index;
mod telemetry;
#[cfg(not(target_arch = "wasm32"))]
mod verification;
#[cfg(target_arch = "wasm32")]
pub(crate) use parallel::Queue;

fn attempt(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    job.inserters
        .scope(|| job.quality.build(job.modules, || build(job, plan, trial)))
}

fn adaptive(
    job: &Job,
    plan: &Plan,
    trial: usize,
    standard: Option<&Candidate>,
    mut validate: impl FnMut(Candidate) -> Answer<Candidate>,
    spare: &mut Option<Candidate>,
) -> Answer<Candidate> {
    if let Some(v) = standard.filter(|v| {
        v.replay["design"]["shared"] == true
            && v.replay["floor"]["crop"].is_array()
            && v.metrics["machines"].as_u64().is_some_and(|n| n > 100)
    }) {
        let mut proposal = resolve(job, &v.replay)?;
        let beacons = v.compaction_sites.clone().unwrap_or_else(|| {
            v.b.entities
                .iter()
                .filter(|e| e.name == crate::board::BEACON)
                .map(|e| [e.pos.0, e.pos.1])
                .collect::<Vec<_>>()
        });
        proposal.floor.insert(
            "compaction".into(),
            json!({
                "radius":if trial.is_multiple_of(2){2}else{4},
                "friction":if trial%4<2{4}else{8},
                "vertical":trial%4<2, "shrink":trial%8>=4,"beacons":beacons
            }),
        );
        return validate(attempt(&proposal, plan, 0)?);
    }
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            let base = job.for_surface(&plan.surface);
            if plan.processes.len() == 1 {
                let core = crate::inserters::supply(plan, || {
                    crate::pack::tracks::folded_pair(&base, plan, trial)
                        .ok_or_else(|| "双排转向无法接回外部接口".into())
                })?;
                return validate(finalize(&base, plan, core)?);
            }
            let proposal = crate::inserters::supply(plan, || {
                crate::placement::adaptive::proposal(&base, &design_plan(&base, plan), trial)
            })
            .and_then(|proposal| build(&proposal, plan, trial))
            .and_then(&mut validate);
            if standard.is_some()
                || proposal.is_ok()
                || (base.max_depth.is_none() && base.max_interface.is_none())
            {
                return proposal;
            }
            if base.max_depth.is_some() && base.max_interface.is_some() {
                let demand = design_plan(&base, plan);
                if !crate::placement::explore::large(&base, &demand) {
                    return proposal;
                }
                let v = crate::inserters::supply(plan, || {
                    let (cfg, graph, placed) =
                        crate::placement::explore::projected(&base, &demand, trial)?;
                    complete(&cfg, plan, trial, graph, placed, true)
                })?;
                return validate(finalize(&base, plan, v)?);
            }
            // Sample a fresh initial floor along the free axis. A trial-zero
            // floor changes both topology and boundary assignment with its seed.
            let mut strip = base.into_owned();
            strip.seed = trial as u32;
            if strip.max_depth.is_some() {
                strip.floor.insert("transverse".into(), json!(true));
            }
            let mut v = validate(build_variants(&strip, plan, 0, spare)?)?;
            if v.replay.is_null() {
                v.replay =
                    json!({"floor":strip.floor,"design":{},"allocation":{},"attempts":1,"keep":1});
            }
            v.replay["seed"] = json!(strip.seed);
            if let Some(v) = spare {
                v.replay["seed"] = json!(strip.seed);
            }
            Ok(v)
        })
    })
}

fn build(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    build_variants(job, plan, trial, &mut None)
}

fn build_variants(
    job: &Job,
    plan: &Plan,
    trial: usize,
    spare: &mut Option<Candidate>,
) -> Answer<Candidate> {
    let job = &*job.for_surface(&plan.surface);
    check_grid_bound(std::slice::from_ref(plan))?;
    if job.floor.get("transverse").is_some_and(|v| v != false) {
        let variants = crate::inserters::supply(plan, || {
            let mut local = job.clone();
            let cap = local.max_depth.take().ok_or("横向布置需要进深上限")?;
            local.constraints.remove("max_depth");
            local.floor.remove("transverse");
            local.max_interface = Some(cap);
            local
                .constraints
                .insert("max_interface_width".into(), json!(cap));
            let core = assemble(&local, plan, trial)?;
            crate::placement::regions::transverse(job, plan, core)
        })?;
        let mut offers = variants.into_iter().map(|v| finalize(job, plan, v));
        let first = offers.next().ok_or("缺少横向布置结果")?;
        return match offers.next() {
            Some(second) => compete(job, plan, first, second, spare),
            None => first,
        };
    }
    let result = crate::inserters::supply(plan, || {
        if matches!(plan.processes.as_slice(), [op] if op.recipe==crate::catalyst::RECIPE) {
            return crate::catalyst::build(job, plan, variant(job, trial)?);
        }
        if !job.layout_search.is_empty() && !job.floor.contains_key("variant") {
            if job.recycle_overflow
                || (!plan.recycle_s.is_empty() && !crate::synthesis::stone_loop(plan))
            {
                return Err("回流网络独立布置生产排，请清空分排搜索参数".into());
            }
            let demand = design_plan(job, plan);
            let trial = variant(job, trial)?;
            let (settings, graph, placement) =
                crate::placement::explore::guided(job, &demand, trial)?;
            let joint = !data().heating.contains(&plan.surface);
            complete(&settings, plan, trial, graph, placement, joint)
        } else if job.recycle_overflow {
            crate::salvage::synthesize(job, plan, variant(job, trial)?)
        } else if crate::placement::regions::use_regions(job, plan, trial) {
            crate::placement::regions::build(job, plan, trial, assemble)
        } else {
            assemble(job, plan, trial)
        }
    })?;
    finalize(job, plan, result)
}

fn align_rows(job: &Job, plan: &Plan, result: &mut Candidate) {
    if result.metrics["beacon_stagger"].as_u64().unwrap_or(0) > 0 {
        // Routing and trimming can release sites that were blocked during placement.
        let mut aligned = result.b.clone();
        if !crate::normalize::align(&mut aligned, 2, job.platform()).is_empty() {
            let metrics = report::estimate(&aligned, job, plan, &result.heating);
            let before = &result.metrics;
            if metrics["beacon_stagger"].as_u64() < before["beacon_stagger"].as_u64()
                && metrics["beacon_run_score"].as_u64() >= before["beacon_run_score"].as_u64()
                && metrics["beacon_irregularity"].as_i64() <= before["beacon_irregularity"].as_i64()
                && metrics["beacon_joins"].as_u64() >= before["beacon_joins"].as_u64()
                && metrics["across_rows"].as_u64() >= before["across_rows"].as_u64()
            {
                result.b = aligned;
                result.metrics = metrics;
            }
        }
    }
}
fn finalize(job: &Job, plan: &Plan, mut result: Candidate) -> Answer<Candidate> {
    align_rows(job, plan, &mut result);
    if !job.beacon_passes.is_empty() {
        for &radius in &job.beacon_passes {
            crate::normalize::align(&mut result.b, radius, job.platform());
        }
        result.metrics = report::estimate(&result.b, job, plan, &result.heating);
        if result.replay.is_object() {
            result.replay["beacon_passes"] = json!(job.beacon_passes);
        }
    }
    if plan.belts != Default::default() {
        plan.belts.install(&mut result.b, plan)?;
        result.metrics = report::estimate(&result.b, job, plan, &result.heating);
    }
    if job.placement == plan::PlacementMode::Adaptive
        && job.discharge == "adaptive"
        && job.layout_search.is_empty()
        && !job.recycle_overflow
        && plan.recycle_s.is_empty()
        && plan.fluid_void_s.is_empty()
        && !data().heating.contains(&plan.surface)
        && !data().lightning.contains_key(&plan.surface)
        && !job.platform()
    {
        let count = crate::inserters::stagger(&mut result.b, plan);
        if count != 0 {
            result.metrics["staggered_discharges"] = json!(count);
        }
        if let Some((fraction, changes)) = crate::inserters::supply(plan, || {
            Ok(crate::placement::adaptive::supply::assess(
                &mut result.b,
                plan,
                &mut result.loads,
            ))
        })? {
            result.metrics["connected_supply"] = json!(fraction);
            if !changes.is_empty() {
                result.metrics["metered_pickups"] = json!(changes);
            }
        }
    }
    if !data().heating.contains(&plan.surface) && fabric::access::trim_tips(&mut result.b) > 0 {
        let mut physical = report::estimate(&result.b, job, plan, &result.heating);
        // Preserve fields supplied by specialized builders and the connected
        // supply audit when refreshing the physical measurements.
        if let (Some(row), Some(values)) =
            (result.metrics.as_object_mut(), physical.as_object_mut())
        {
            row.append(values);
        }
    }
    result.b.check_belt_spans()?;
    crate::pipeline::check(&result.b, crate::pipeline::LIMIT)?;
    Ok(result)
}

fn variant(job: &Job, trial: usize) -> Answer<usize> {
    trial
        .checked_add(
            job.floor
                .get("variant")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
        )
        .ok_or_else(|| "布局序号超出范围".into())
}

fn assemble(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    let trial = variant(job, trial)?;
    let standard = assemble_rows(job, plan, trial);
    if let Some(other) = crate::pack::tracks::streams::propose(job, plan, trial) {
        choose(job, plan, standard, Ok(other))
    } else {
        standard
    }
}

fn assemble_rows(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    if job.floor.get("contacts").is_some_and(|v| v == true) {
        return crate::pack::tracks::contacts::solve(job, plan, trial);
    }
    if !plan.fluid_void_s.is_empty() || crate::synthesis::stone_loop(plan) {
        return compact(job, plan, trial);
    }
    if !plan.recycle_s.is_empty() {
        return crate::circulation::synthesize(job, plan, trial);
    }
    if crate::pack::tracks::contacts::enabled(job, plan) {
        let contacts = crate::pack::tracks::contacts::solve(job, plan, trial);
        // Prune only against a feasible incumbent under a strict area-first
        // objective. Belt adapters may still expand the interface later.
        let primary = plan.belts.allowed.primary().key;
        let area = if job.max_depth.is_some()
            && plan.belts.input.tier == primary
            && plan.belts.output.tier == primary
            && ranking(job)?.first() == Some(&("area", 0.))
        {
            contacts
                .as_ref()
                .ok()
                .filter(|c| c.check(job, plan).is_ok())
                .and_then(|c| c.metrics["area"].as_u64())
        } else {
            None
        };
        return choose(job, plan, independent(job, plan, trial, area), contacts);
    }
    let shared = job.design.get("shared").and_then(Value::as_bool);
    if shared.is_none() && crate::synthesis::can_contact(job, plan, trial) {
        let cells = independent(job, plan, trial, None);
        let contact = compact(job, plan, trial);
        return choose(job, plan, cells, contact);
    }
    let modular = shared
        .unwrap_or_else(|| plan.processes.len() >= 3 && !data().heating.contains(&plan.surface));
    if modular {
        let result = compact(job, plan, trial);
        if shared.is_some() || crate::placement::explore::large(job, plan) {
            return result;
        }
        if result.as_ref().is_ok_and(|v| v.check(job, plan).is_ok()) {
            return result;
        }
    }
    independent(job, plan, trial, None)
}

pub(crate) fn choose(
    job: &Job,
    plan: &Plan,
    a: Answer<Candidate>,
    b: Answer<Candidate>,
) -> Answer<Candidate> {
    compete(job, plan, a, b, &mut None)
}

fn compete(
    job: &Job,
    plan: &Plan,
    a: Answer<Candidate>,
    b: Answer<Candidate>,
    spare: &mut Option<Candidate>,
) -> Answer<Candidate> {
    match (a, b) {
        (Ok(x), Ok(y)) => {
            let eligible = (x.check(job, plan).is_ok(), y.check(job, plan).is_ok());
            let take_y = if eligible.0 != eligible.1 {
                eligible.1
            } else {
                select_metrics(job, &[&x.metrics, &y.metrics])? == Some(1)
            };
            let (winner, other) = if take_y { (y, x) } else { (x, y) };
            if eligible == (true, true) && other.replay.is_object() {
                *spare = Some(other);
            }
            Ok(winner)
        }
        (Err(_), Ok(y)) => Ok(y),
        (original, _) => original,
    }
}

fn independent(job: &Job, plan: &Plan, trial: usize, area_limit: Option<u64>) -> Answer<Candidate> {
    let mut cells = cell::build(job, plan, trial)?;
    crate::switching::coalesce(job, plan, &mut cells, trial)?;
    let fused = crate::pack::tracks::explore(job, plan, &cells, trial, area_limit);
    if job.floor.contains_key("row_counts") {
        return fused.ok_or_else(|| "指定的生产排未能接通带道和电网".to_owned());
    }
    let alternatives = if !data().heating.contains(&plan.surface)
        && !job.platform()
        && !job.design.contains_key("return_lanes")
    {
        crate::synthesis::returns::filters(job)
            .filter_map(|f| crate::synthesis::returns::independent(&cells, plan, f))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let solve = |rows: Vec<cell::Cell>| {
        let draft = floor::place(job, plan, &rows, trial)?;
        finish(job, plan, trial, rows, draft, false)
    };
    let mut ordinary = solve(cells);
    for rows in alternatives {
        ordinary = choose(job, plan, ordinary, solve(rows));
    }
    if let Some(candidate) = fused {
        choose(job, plan, ordinary, Ok(candidate))
    } else {
        ordinary
    }
}

/// A row may have spare craft capacity while its input lane or its supplier
/// is saturated. Size the connected component at one common design rate.
pub(crate) fn design_plan(job: &Job, plan: &Plan) -> Plan {
    let mut factor = 1. / job.utilization;
    let mut bound = |k: &str, q: f64| {
        if !data().is_fluid(k) && q > plan::EPS {
            let belts = q / data().belt_rate(k);
            factor = factor.min((belts - plan::EPS).ceil().max(1.) / belts);
        }
    };
    for (k, &q) in &plan.outputs_s {
        bound(k, q);
    }
    if job
        .constraints
        .get("minimum_input_belts")
        .is_some_and(|v| v == true)
    {
        for (k, &q) in &plan.inputs_s {
            bound(k, q);
        }
    }
    for (k, &limit) in &job.input_limits_s {
        if let Some(&q) = plan.inputs_s.get(k) {
            if q > plan::EPS {
                factor = factor.min(limit / q);
            }
        }
    }
    let mut result = plan.clone();
    let scale = factor.max(1.);
    for op in &mut result.processes {
        op.runs_s *= scale;
    }
    for q in result
        .inputs_s
        .values_mut()
        .chain(result.outputs_s.values_mut())
        .chain(result.fluid_void_s.values_mut())
        .chain(result.recycle_s.values_mut())
    {
        *q *= scale;
    }
    result
}

fn compact(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    let demand = design_plan(job, plan);
    let joint = !data().heating.contains(&plan.surface);
    if crate::placement::explore::large(job, &demand) {
        let (settings, g, p) = crate::placement::explore::draft(job, &demand, trial)?;
        let belt_first = ranking(job)?
            .first()
            .is_some_and(|s| matches!(s.0, "belts" | "belt_tiles"));
        let alternative = if belt_first {
            crate::placement::explore::transport::propose(&settings, &demand, trial, &g, &p)
        } else {
            None
        };
        let solve = |cfg: &Job, g, p| {
            let guard = if belt_first && joint && job.beacons {
                crate::placement::contention::Exposure::capture(&g, &p)
            } else {
                None
            };
            let candidate = complete(cfg, plan, trial, g, p, joint)?;
            if let Some(test) = guard.filter(|e| e.tight(&candidate.b, plan).is_some_and(|n| n > 0))
            {
                let mut revised = resolve(job, &candidate.replay)?;
                revised
                    .allocation
                    .insert("branch_reserve".into(), json!(true));
                // Resolved design and floor settings bypass topology sampling.
                if let Ok(other) = compact(&revised, plan, trial) {
                    if other.check(job, plan).is_ok() && test.tight(&other.b, plan) == Some(0) {
                        return Ok(other);
                    }
                }
            }
            Ok(candidate)
        };
        let rows = crate::placement::explore::clearance::Rows::capture(&settings, &g, &p);
        let sources = rows.as_ref().map(|_| p.links.clone());
        let mut result = solve(&settings, g, p);
        if let Some((cfg, graph, placed)) = alternative {
            return choose(job, plan, result, solve(&cfg, graph, placed));
        }
        if let (Some(rows), Ok(base)) = (rows, &result) {
            let local = sources.and_then(|links| {
                crate::placement::explore::local_supply(&settings, &demand, &base.b, &links)
            });
            for proposal in rows
                .proposals(&settings, &base.b)
                .unwrap_or_default()
                .into_iter()
                .chain(local)
            {
                let other = compact(&proposal, plan, trial);
                result = choose(job, plan, result, other);
            }
        }
        return result;
    }
    let mut graph = crate::synthesis::lower(job, &demand, trial)?;
    if !joint {
        let p = crate::placement::place(job, &demand, &graph, trial)?;
        return complete(job, plan, trial, graph, p, joint);
    }
    crate::discharge::stage(&mut graph, job, &demand)?;
    crate::placement::adaptive::apply(job, &mut graph)?;
    if job.floor.contains_key("crop") {
        let p = crate::placement::layout(job, &demand, &mut graph, trial)?;
        return complete(job, plan, trial, graph, p, joint);
    }
    let frame = crate::placement::Outline::prepare(job, &demand, &mut graph, trial)?;
    let options = frame.margins(job, &demand, &graph, trial)?;
    let solve = |crop, mut g| {
        let mut proposal = job.clone();
        proposal.floor.insert("crop".into(), json!(crop));
        let p = crate::placement::mount(&proposal, &demand, &mut g, trial, &frame)?;
        complete(&proposal, plan, trial, g, p, joint)
    };
    let mut viable = Vec::new();
    for crop in options {
        if let Ok(candidate) = solve(crop, graph.clone()) {
            if candidate.check(job, plan).is_ok() {
                viable.push(candidate);
                break;
            }
        }
    }
    let base = solve([0; 4], graph);
    if let Some(candidate) = viable.pop() {
        return choose(job, plan, base, Ok(candidate));
    }
    base
}

fn complete(
    job: &Job,
    plan: &Plan,
    trial: usize,
    graph: crate::synthesis::Graph,
    p: crate::placement::Placement,
    joint: bool,
) -> Answer<Candidate> {
    let cells = graph.blocks.into_iter().map(|block| block.cell).collect();
    let draft = floor::Draft {
        b: p.b,
        size: p.size,
        links: p.links,
        offsets: p.offsets,
    };
    let mut candidate = match finish(job, plan, trial, cells, draft, joint) {
        Ok(result) => result,
        Err(first) if p.rebalanced => {
            // A shorter outlet assignment can consume a critical beacon pad.
            // Zeroing the allowance retries the same floor with its original
            // loads exactly once and records the resolved choice in the replay.
            let mut original = job.clone();
            original.floor.insert("rebalance".into(), json!(0));
            return compact(&original, plan, trial).map_err(|_| first);
        }
        Err(e) => return Err(e),
    };
    // A replay starts from the resolved topology and floor proposal. Keeping the
    // geometry variant separate lets it run without the other search trials.
    candidate.replay = replay_settings(job, plan, trial, true)?;
    Ok(candidate)
}

pub(crate) fn replay_settings(job: &Job, plan: &Plan, trial: usize, shared: bool) -> Answer<Value> {
    let mut replay = json!({"design":job.design,"floor":job.floor,"allocation":job.allocation,"attempts":1,"keep":1});
    replay["floor"]["variant"] = json!(trial);
    replay["design"]["shared"] = json!(shared);
    if !job.equipment.is_empty() {
        let mut equipment = serde_json::to_value(&job.equipment).map_err(|e| e.to_string())?;
        for op in &plan.processes {
            if job.equipment.contains_key(&op.recipe) {
                equipment[&op.recipe] = json!({(op.machine.clone()):[op.prod]});
            }
        }
        replay["equipment"] = equipment;
    }
    Ok(replay)
}

pub(crate) fn finish(
    job: &Job,
    plan: &Plan,
    trial: usize,
    cells: Vec<cell::Cell>,
    draft: floor::Draft,
    joint: bool,
) -> Answer<Candidate> {
    // Rerouting an entire beacon field can require a fresh coverage solve.
    // Compare both lane orders on the opening layout, then reuse the
    // cheaper collector pass for every additional placement.
    let try_lanes = joint
        && plan.recycle_s.is_empty()
        && (fabric::lanes::flexible_feeds(job)
            || trial == 0
                && job.beacons
                && crate::inserters::allowed(crate::board::STACK)
                && !job.floor.contains_key("refit")
                && !job.platform()
                && !data().heating.contains(&plan.surface)
                && !data().lightning.contains_key(&plan.surface))
        && !job.allocation.contains_key("swap_lanes")
        && fabric::lanes::can_swap(&draft);
    if try_lanes {
        let mut cfg = job.clone();
        cfg.allocation.insert("swap_lanes".into(), json!(true));
        let fixed = route_set(job, plan, trial, &cells, draft.clone(), joint);
        let swapped = route_set(&cfg, plan, trial, &cells, draft, joint);
        if let (Ok(a), Ok(b)) = (&fixed, &swapped) {
            if a.check(job, plan).is_ok() && b.check(job, plan).is_ok() {
                if cheaper_routing(job, &a.metrics, &b.metrics) {
                    return fixed;
                }
                if cheaper_routing(job, &b.metrics, &a.metrics) {
                    return swapped;
                }
            }
        }
        return choose(job, plan, fixed, swapped);
    }
    route_set(job, plan, trial, &cells, draft, joint)
}

// A lane permutation may change the beacon field. At equal area, use
// default alignment to break trade-offs only after comparing the actual
// transport bill, turns and unpaired discharges on this same placement.
fn cheaper_routing(job: &Job, a: &Value, b: &Value) -> bool {
    if job.objective != "area"
        || !job.optimize.is_empty()
        || a["area"] != b["area"]
        || supply_deficit(a)
    {
        return false;
    }
    let mut better = false;
    for key in [
        "cost_index",
        "belt_tiles",
        "pipe_tiles",
        "belt_turns",
        "unpaired_output_arms",
    ] {
        let (Some(x), Some(y)) = (a[key].as_f64(), b[key].as_f64()) else {
            return false;
        };
        if x > y {
            return false;
        }
        better |= x < y;
    }
    better
}

fn route_set(
    job: &Job,
    plan: &Plan,
    trial: usize,
    cells: &[cell::Cell],
    draft: floor::Draft,
    joint: bool,
) -> Answer<Candidate> {
    let alternatives = if data().heating.contains(&plan.surface) {
        vec![]
    } else {
        fabric::lanes::alternatives(&draft, trial)
    };
    let route = |settings: &Job, draft| {
        let candidate = routed(settings, plan, trial, cells, draft, joint)?;
        candidate.b.check_belt_spans()?;
        crate::pipeline::check(&candidate.b, crate::pipeline::LIMIT)?;
        Ok(candidate)
    };
    let prefer_runs = job.objective == "alignment"
        || job.optimize.iter().any(|v| {
            v.as_str()
                .or_else(|| v.as_object()?.keys().next().map(String::as_str))
                .is_some_and(|k| matches!(k, "beacon_run_score" | "row_score" | "alignment"))
        })
        || (job.objective == "balanced" && job.optimize.is_empty() && trial % 3 == 1);
    let extra = if prefer_runs
        && joint
        && job.beacons
        && !job.allocation.get("regular").is_some_and(|v| v == true)
        && !data().heating.contains(&plan.surface)
    {
        let mut settings = job.clone();
        settings.allocation.insert("regular".into(), json!(true));
        Some(route(&settings, draft.clone()))
    } else {
        None
    };
    let allow = joint && plan.recycle_s.is_empty() && fabric::lanes::flexible_feeds(job);
    let mut draft = draft;
    if allow {
        fabric::lanes::prepare(&mut draft);
    }
    let backup = allow.then(|| draft.clone());
    let mut result = route(job, draft);
    if let Some(proposal) = extra {
        result = choose(job, plan, result, proposal);
    }
    for alternative in alternatives {
        let other = route(job, alternative);
        result = choose(job, plan, result, other);
    }
    let blocked = result.as_ref().is_ok_and(|v| {
        v.metrics["longest_belt_backtrack"]
            .as_u64()
            .unwrap_or_default()
            >= 24
    });
    if let Some(base) = backup.filter(|_| blocked) {
        if let Ok(v) = &result {
            if let Some(patch) = fabric::lanes::reconsider(&base, &v.b) {
                result = choose(job, plan, result, route(job, patch));
            }
        }
        for patch in fabric::lanes::rewire(&base) {
            result = choose(job, plan, result, route(job, patch));
        }
    }
    result
}

fn routed(
    job: &Job,
    plan: &Plan,
    trial: usize,
    cells: &[cell::Cell],
    mut draft: floor::Draft,
    joint: bool,
) -> Answer<Candidate> {
    let mut size = draft.size;
    let mut offset = crate::board::P::default();
    let b = &mut draft.b;
    let cold = data().heating.contains(&plan.surface);
    let (rounds, heating) = if cold {
        let rounds = heat::route(b, size, &draft.links, job, trial)?;
        if job.constraints.contains_key("heat_network") {
            heat::connect(b, job)?;
        }
        (rounds, heat::finish(b)?)
    } else {
        let rounds = if joint {
            crate::towers::route(
                b,
                size,
                &draft.links,
                job,
                plan,
                cells,
                &draft.offsets,
                trial,
            )?
        } else {
            fabric::route(b, size, &draft.links, job.seed.wrapping_add(trial as u32))?
        };
        if size.0.max(size.1) > crate::pipeline::LIMIT {
            let (updated, shift) = crate::pipeline::stage(b, size, plan, job)?;
            size = updated;
            offset = shift;
            for pos in &mut draft.offsets {
                *pos = *pos + shift;
            }
        }
        b.open_spans()?;
        power::construction(b, size, job)?;
        (rounds, Value::Null)
    };
    if !cold {
        fabric::access::align(b);
    }
    power::install(b, size, job, &plan.surface)?;
    if joint && !data().lightning.contains_key(&plan.surface) {
        crate::towers::reserve(b, size, job, plan, cells, &draft.offsets)?;
    }
    crate::inserters::fit(b, plan);
    if !cold {
        crate::inserters::space(b, job.platform());
        if !data().lightning.contains_key(&plan.surface) {
            crate::towers::balance(b, cells, &draft.offsets, plan, job);
        }
        fabric::access::shorten(b, size, &job.build_prices);
    }
    let capacities = |b: &crate::board::Board| -> Answer<(Value, crate::catalog::Map<usize>)> {
        let (capacity, machines) = crate::towers::capacity(b, plan, cells, &draft.offsets)?;
        if let Some(op) = plan.processes.iter().find(|op| {
            capacity.get(&op.recipe).copied().unwrap_or_default() + plan::EPS < op.runs_s
        }) {
            return Err(format!("{} 的实际塔覆盖不足", op.recipe));
        }
        let loads: Vec<Value> = plan
            .processes
            .iter()
            .map(|op| {
                let limit = capacity[&op.recipe];
                json!({
                    "recipe": op.recipe, "machines": machines[&op.recipe],
                    "capacity_s": limit, "runs_s": op.runs_s, "fraction": op.runs_s / limit
                })
            })
            .collect();
        Ok((Value::Array(loads), machines))
    };
    let (loads, machines) = capacities(b)?;
    cell::limit_routed_inventory(b, plan, &machines);
    for e in &b.entities {
        if !data().allowed(&e.name, &plan.surface) {
            return Err(format!(
                "当前地表无法放置 {}",
                crate::catalog::label(&e.name)
            ));
        }
    }
    if !cold {
        crate::normalize::pipes::compact(b, job);
        heat::compact_with_inlets(b, plan.belts.input.tier != plan.belts.allowed.primary().key)?;
        if fabric::lanes::flexible_feeds(job) {
            let extra = ranking(job)?.first().is_some_and(|(key, _)| {
                matches!(
                    *key,
                    "area" | "compact" | "belts" | "belt_backtrack" | "belt_turns"
                )
            });
            fabric::access::trim_tips(b);
            fabric::access::forward(b, size, &draft.links);
            fabric::access::straighten(b, extra);
        }
        power::extend_lightning(b, size, job, &plan.surface)?;
    }
    // Moving a whole interface can save more space than replacing its
    // last pickups with long inserters. Compare both after trimming.
    let alternative = crate::inserters::shorten(b, plan, job);
    let finalize = |mut b: crate::board::Board| {
        if !cold {
            fabric::access::trim_edges(&mut b);
            if joint && plan.recycle_s.is_empty() && !job.platform() {
                fabric::access::collect(&mut b, size, &draft.links, offset);
            }
        }
        Candidate {
            compaction_sites: None,
            metrics: report::estimate(&b, job, plan, &heating),
            b,
            trial,
            rounds,
            heating: heating.clone(),
            loads: loads.clone(),
            replay: Value::Null,
        }
    };
    let mut result = finalize(draft.b);
    if let Some(long) = alternative {
        let long = finalize(long);
        if long.metrics["cost_index"].as_f64() <= result.metrics["cost_index"].as_f64() {
            result = choose(job, plan, Ok(result), Ok(long))?;
        }
    }
    if job.beacons
        && !cold
        && !data().lightning.contains_key(&plan.surface)
        && result.metrics["beacons"].as_u64().unwrap_or(0) >= 2
    {
        align_rows(job, plan, &mut result);
        let compaction_sites = (job.placement == plan::PlacementMode::Adaptive
            && result.metrics["machines"].as_u64().is_some_and(|n| n > 100))
        .then(|| {
            result
                .b
                .entities
                .iter()
                .filter(|e| e.name == crate::board::BEACON)
                .map(|e| [e.pos.0, e.pos.1])
                .collect()
        });
        let mut aligned = result.b.clone();
        if crate::towers::straighten(&mut aligned, cells, &draft.offsets, plan, job) != 0 {
            if let Ok((loads, _)) = capacities(&aligned) {
                let proposal = Candidate {
                    compaction_sites: None,
                    metrics: report::estimate(&aligned, job, plan, &heating),
                    b: aligned,
                    loads,
                    trial,
                    rounds,
                    heating,
                    replay: Value::Null,
                };
                result = choose(job, plan, Ok(proposal), Ok(result))?;
            }
        }
        result.compaction_sites = compaction_sites;
    }
    Ok(result)
}

// Keep scalar scores for selection under relative tolerances. A later trial
// can move the admissible boundary, so discarding past non-winners is unsafe.
#[derive(serde::Serialize, serde::Deserialize)]
struct Score {
    #[cfg(any(target_arch = "wasm32", test))]
    #[serde(skip)]
    task_id: Option<u64>,
    trial: usize,
    metrics: Value,
    fingerprint: u64,
    replay: Value,
}

// A physical layout can exceed a geometric limit and still yield a feasible
// neighbor. Keep this frontier separate from layouts eligible for selection.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Pending {
    replay: Value,
    movement: Refinement,
    area: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refit: Option<Value>,
}

fn resolve(base: &Job, replay: &Value) -> Answer<Job> {
    let mut job = base.clone();
    if let Some(seed) = replay.get("seed") {
        job.seed = serde_json::from_value(seed.clone()).map_err(|e| e.to_string())?;
    }
    job.design = serde_json::from_value(replay["design"].clone()).map_err(|e| e.to_string())?;
    job.floor = serde_json::from_value(replay["floor"].clone()).map_err(|e| e.to_string())?;
    job.allocation =
        serde_json::from_value(replay["allocation"].clone()).map_err(|e| e.to_string())?;
    Ok(job)
}

fn reproduce(job: &Job, plan: &Plan, trial: usize, replay: &Value) -> Answer<Candidate> {
    if replay.get("unrestricted_trial").is_some() {
        limits::unrestricted(job, plan, trial)
    } else if replay.is_object() {
        attempt(&resolve(job, replay)?, plan, 0)
    } else {
        attempt(job, plan, trial)
    }
}

fn check_grid_bound(plans: &[Plan]) -> Answer<()> {
    let area = plans
        .iter()
        .map(|p| p.lower_bound["area"].as_u64().unwrap_or(0))
        .min()
        .unwrap_or(0);
    if area > fabric::GRID_TILES as u64 {
        return Err(format!(
            "按当前设备和配方，厂内面积至少需要 {area} 格，超过单区布线预算 {} 格。可降低目标产率、提高设备品质或拆分生产任务。",
            fabric::GRID_TILES
        ));
    }
    Ok(())
}

fn check_limits(job: &Job, plans: &[Plan], budget: usize) -> Answer<()> {
    // An enumerated prefix cannot rule out an untried machine combination.
    if !job.equipment.is_empty() && plans.len() == budget {
        return Ok(());
    }
    for (key, limit, label) in [
        ("minimum_depth", job.max_depth.map(i64::from), "工厂进深"),
        (
            "minimum_interface",
            job.max_interface.map(i64::from),
            "接口宽度",
        ),
        (
            "area",
            job.constraints.get("max_area").and_then(Value::as_i64),
            "厂内面积",
        ),
    ] {
        let Some(maximum) = limit else { continue };
        let bound = plans
            .iter()
            .map(|p| {
                let bound = p.lower_bound[key].as_i64().unwrap_or(0);
                if key == "area" {
                    return bound;
                }
                // A rectangular machine may present either face to the interface.
                p.processes
                    .iter()
                    .filter(|op| op.runs_s > plan::EPS)
                    .map(|op| {
                        let size = crate::board::dimensions(&op.machine, 0);
                        i64::from(size.0.min(size.1))
                    })
                    .fold(bound, i64::max)
            })
            .min()
            .unwrap_or(0);
        if bound > maximum {
            return Err(format!(
                "按当前用料和设备，{label}至少需要 {bound} 格，超过设定上限 {maximum} 格。"
            ));
        }
    }
    check_grid_bound(plans)
}

pub struct Search {
    job: Job,
    plans: Vec<Plan>,
    pub n: usize,
    pub steps: usize,
    passes: Vec<Score>,
    #[cfg(not(target_arch = "wasm32"))]
    alternatives: BTreeMap<usize, Score>,
    #[cfg(not(target_arch = "wasm32"))]
    tested: BTreeMap<verification::Family, std::collections::BTreeSet<u64>>,
    pending: BTreeMap<usize, Pending>,
    dependent: Vec<bool>,
    cached: Option<Candidate>,
    solved: usize,
    errors: Vec<(usize, String)>,
    last_error: Option<String>,
    telemetry: telemetry::Telemetry,
    convergence: effort::Convergence,
}

impl Search {
    pub fn new(config: &str) -> Answer<Self> {
        let job = Job::parse(config)?;
        let mut steps = job.attempts.unwrap_or(5);
        let mut plans = plan::layout_candidates(&job, steps)?;
        if job.attempts.is_none() && data().heating.contains(&plans[0].surface) {
            steps = 16;
            if plans.len() == 5 {
                plans = plan::layout_candidates(&job, steps)?;
            }
        }
        if job.best_effort {
            check_grid_bound(&plans)?;
        } else {
            check_limits(&job, &plans, steps)?;
        }
        let dependent = plans.iter().map(|p| Refinement::enabled(&job, p)).collect();
        Ok(Self {
            job,
            plans,
            n: 0,
            steps,
            passes: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            alternatives: BTreeMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            tested: BTreeMap::new(),
            pending: BTreeMap::new(),
            dependent,
            cached: None,
            solved: 0,
            errors: Vec::new(),
            last_error: None,
            telemetry: telemetry::Telemetry::default(),
            convergence: effort::Convergence::default(),
        })
    }
    pub fn extend(&mut self, more: usize) -> Answer<()> {
        if more == 0 {
            return Err("追加轮数应为正整数".into());
        }
        let steps = self.steps.checked_add(more).ok_or("累计轮数超出整数范围")?;
        // A full plan list is a prefix of the next enumeration. Once all
        // equipment combinations have been exhausted, only geometry varies.
        if !self.job.equipment.is_empty() && self.plans.len() == self.steps {
            self.plans = plan::layout_candidates(&self.job, steps)?;
            self.dependent = self
                .plans
                .iter()
                .map(|p| Refinement::enabled(&self.job, p))
                .collect();
        }
        self.steps = steps;
        Ok(())
    }

    fn score(&self, trial: usize) -> Option<&Score> {
        self.passes
            .binary_search_by_key(&trial, |s| s.trial)
            .ok()
            .map(|i| &self.passes[i])
    }

    fn candidate(&self, trial: usize) -> Answer<Candidate> {
        let count = self.plans.len();
        let plan = &self.plans[trial % count];
        let round = trial / count;
        let saved = self.score(trial).ok_or("缺少已录取候选的回放参数")?;
        let mut result = reproduce(&self.job, plan, round, &saved.replay)?;
        result.trial = trial;
        Ok(result)
    }

    pub fn step(&mut self) {
        if self.n < self.steps && self.convergence.reason().is_none() {
            let parent = self.predecessor(self.n).and_then(|p| self.pending.get(&p));
            let (outcome, candidate) = parallel::evaluate(&self.job, &self.plans, self.n, parent);
            self.accept(self.n, outcome, candidate);
        }
    }

    fn accept(&mut self, trial: usize, outcome: parallel::Outcome, candidate: Option<Candidate>) {
        let refined = self
            .predecessor(trial)
            .and_then(|p| self.pending.remove(&p))
            .is_some();
        let sample = self.telemetry.record(refined, &outcome.result);
        self.telemetry.adaptive = outcome.adaptive;
        if let Some(miss) = outcome.near_miss {
            miss.retain(&mut self.telemetry.near_miss);
        }
        if let Some(parent) = outcome.next {
            self.pending.insert(trial, parent);
        }
        self.last_error = outcome.result.as_ref().err().cloned();
        match outcome.result {
            Ok(score) => {
                debug_assert_eq!(score.trial, trial);
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(alt) = outcome
                    .alternative
                    .filter(|c| c.fingerprint != score.fingerprint)
                {
                    self.alternatives.insert(trial, alt);
                }
                self.solved += 1;
                let i = self.passes.partition_point(|v| v.trial < trial);
                self.passes.insert(i, score);
                if let Ok(Some(winner)) = self.best_index() {
                    self.update_winner(winner);
                    if self.passes[winner].trial == trial && candidate.is_some() {
                        self.cached = candidate;
                    }
                }
            }
            Err(e) => {
                // Report the first occurrence of each failure in trial order.
                if let Some((first, _)) = self.errors.iter_mut().find(|(_, msg)| *msg == e) {
                    *first = (*first).min(trial);
                } else {
                    self.errors.push((trial, e));
                }
                self.errors.sort_unstable_by_key(|(n, _)| *n);
                self.errors.truncate(3);
            }
        }
        self.n += 1;
        self.observe(sample);
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn progress(&mut self) -> Answer<Value> {
        let winner = self.best_index()?;
        // A strict, lexicographic ranking has a stable winner over every prefix.
        // Tolerances and Pareto filtering can make earlier alternatives relevant.
        if let Some(ix) = winner {
            let strict = |key: &str| !matches!(key, "occupancy" | "used_fraction");
            if self.passes.len() > 1
                && strict(&self.job.objective)
                && self
                    .job
                    .optimize
                    .iter()
                    .all(|k| k.as_str().is_some_and(strict))
            {
                let best = self.passes.swap_remove(ix);
                self.passes.clear();
                self.passes.push(best);
            }
        }
        Ok(self.summary())
    }

    fn check_termination(&self, can_stop: bool) -> Answer<()> {
        if self.job.effort == Some(plan::Effort::Continuous)
            && self.job.attempts.is_none()
            && !can_stop
        {
            return Err("持续搜索需要可中断的会话、停止信号或 attempts 上限".into());
        }
        Ok(())
    }

    pub(crate) fn run_serial(&mut self) -> Answer<()> {
        self.check_termination(false)?;
        loop {
            while self.n < self.steps && self.convergence.reason().is_none() {
                self.step();
            }
            if !self.advance_batch()? {
                return Ok(());
            }
        }
    }

    pub fn finish(&mut self) -> Answer<String> {
        if let Some(ix) = self.best_index()? {
            let layout = self.layout(ix)?;
            return Ok(layout.to_string());
        }
        {
            let errors = self
                .errors
                .iter()
                .map(|(_, text)| text.as_str())
                .collect::<Vec<_>>()
                .join("；");
            let detail = self.telemetry.near_miss.map_or_else(String::new, |m| {
                let axis = if self.job.max_depth.is_some() {
                    "进深"
                } else {
                    "接口宽度"
                };
                format!(
                    "已布线候选中，{}×{} 最接近上限，{axis}超出 {} 格。",
                    m.depth, m.interface_width, m.excess
                )
            });
            Err(format!(
                "已搜索 {} 轮，暂未找到满足约束的布局。{detail}{errors}",
                self.n
            ))
        }
    }
    fn layout(&mut self, ix: usize) -> Answer<Value> {
        let trial = self.passes[ix].trial;
        if self.cached.as_ref().is_none_or(|v| v.trial != trial) {
            let candidate = self.candidate(trial)?;
            candidate.check(&self.job, &self.plans[trial % self.plans.len()])?;
            self.cached = Some(candidate);
        }
        Ok(self.present(self.cached.as_ref().unwrap(), self.n, self.solved))
    }

    fn present(&self, candidate: &Candidate, attempts: usize, solved: usize) -> Value {
        let count = self.plans.len();
        let trial = candidate.trial;
        let selected = trial % count;
        let mut result = candidate.report(&self.plans[selected], attempts, solved);
        limits::annotate(&self.job, &mut result);
        if !self.job.equipment.is_empty() {
            result["search"]["plan_count"] = json!(count);
            result["search"]["plan_index"] = json!(selected);
            result["search"]["layout_trial"] = json!(trial / count);
        }
        result
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn take_best(&mut self) -> Answer<Option<Value>> {
        let Some(ix) = self.verification_index()? else {
            return Ok(None);
        };
        let layout = self.layout(ix)?;
        let trial = self.passes[ix].trial;
        if self.job.placement == plan::PlacementMode::Adaptive {
            let key = self.verification_family(ix);
            self.tested
                .entry(key)
                .or_default()
                .insert(self.passes[ix].fingerprint);
        }
        // An alternate has the same trial number but its own resolved
        // geometry. Replace the score only when verification consumes the head.
        if let Some(other) = self.alternatives.remove(&trial) {
            self.passes[ix] = other;
            self.cached = None;
        } else {
            self.passes.remove(ix);
        }
        Ok(Some(layout))
    }

    fn best_index(&self) -> Answer<Option<usize>> {
        select_metrics(
            &self.job,
            &self.passes.iter().map(|s| &s.metrics).collect::<Vec<_>>(),
        )
    }
}

fn ranking(job: &Job) -> Answer<Vec<(&str, f64)>> {
    let mut keys = Vec::new();
    for spec in &job.optimize {
        let (k, tolerance) = if let Some(k) = spec.as_str() {
            (k, 0.)
        } else if let Some(x) = spec.as_object().filter(|v| v.len() == 1) {
            let (k, v) = x.iter().next().unwrap();
            (
                k.as_str(),
                v.as_f64()
                    .filter(|t| *t >= 0.)
                    .ok_or("优化容差应为非负数")?,
            )
        } else {
            return Err("优化顺序需要指标名或带相对容差的指标".into());
        };
        // The benchmark ranker adds tick_us after all replicas have run.
        if k != "tick_us" {
            keys.push((k, tolerance));
        }
    }
    if keys.is_empty() {
        keys.push((job.objective.as_str(), 0.));
        if matches!(job.objective.as_str(), "balanced" | "area" | "compact") {
            keys.push(("alignment", 0.));
        }
        if job.objective == "area" {
            keys.push(("unpaired_output_arms", 0.));
        } else if job.objective == "compact" {
            keys.extend([("cost", 0.), ("splitters", 0.), ("belt_turns", 0.)]);
        }
    }
    keys.extend([
        ("area", 0.),
        ("wiring", 0.),
        ("belt_entities", 0.),
        ("pipe_entities", 0.),
        ("interface_width", 0.),
        ("arms", 0.),
        ("cost", 0.),
        ("underground", 0.),
        ("unpaired_arms", 0.),
        ("beacon_irregularity", 0.),
    ]);
    Ok(keys)
}

fn supply_deficit(m: &Value) -> bool {
    m["connected_supply"]
        .as_f64()
        .is_some_and(|n| n < 1. - plan::EPS)
}

// Apply the same tolerances and Pareto filter to alternatives within a trial.
fn select_metrics(job: &Job, metrics: &[&Value]) -> Answer<Option<usize>> {
    if metrics.is_empty() {
        return Ok(None);
    }
    let mut eligible: Vec<usize> = (0..metrics.len()).collect();
    // A disconnected surplus cannot serve another lane. Keep a deficient
    // candidate available for finite-window validation if no stronger
    // candidate survives or the stronger one misses in the game.
    if job.placement == plan::PlacementMode::Adaptive && metrics.iter().any(|m| !supply_deficit(m))
    {
        eligible.retain(|&i| !supply_deficit(metrics[i]));
    }
    if limits::active(job) {
        let costs = metrics
            .iter()
            .map(|m| limits::penalty(job, m))
            .collect::<Vec<_>>();
        let best = eligible
            .iter()
            .map(|&i| costs[i])
            .reduce(|a, b| if a < b { a } else { b })
            .unwrap();
        eligible.retain(|&i| costs[i] == best);
    }
    let keys = ranking(job)?;
    for (name, tol) in keys {
        if name == "occupancy" || name == "used_fraction" {
            // Extra hardware alone can raise the occupied fraction on the same floor.
            let resources = eligible
                .iter()
                .map(|&i| {
                    let v = metrics[i];
                    [
                        "area",
                        "arms",
                        "machines",
                        "beacons",
                        "belt_entities",
                        "pipe_entities",
                        "cost_index",
                    ]
                    .map(|k| v[k].as_f64().unwrap())
                })
                .collect::<Vec<_>>();
            let mut idx = 0;
            eligible.retain(|_| {
                let current = resources[idx];
                idx += 1;
                !resources.iter().any(|other| {
                    *other != current && other.iter().zip(current).all(|(u, v)| *u <= v)
                })
            });
        }
        let best = eligible
            .iter()
            .map(|&i| report::score(metrics[i], name))
            .try_fold(f64::INFINITY, |x, y| y.map(|y| x.min(y)))?;
        let limit = best + best.abs() * tol + 1e-9;
        eligible.retain(|&i| report::score(metrics[i], name).is_ok_and(|x| x <= limit));
    }
    let &winner = eligible.first().ok_or("没有候选满足全部优化条件")?;
    Ok(Some(winner))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn repair(config: &str, layout: &Value, feedback: &Value) -> Answer<Option<Value>> {
    let job = Job::parse(config)?;
    if job.discharge == "straight" || feedback["passed"] == true {
        return Ok(None);
    }
    let trial = layout["search"]["trial"].as_u64().ok_or("缺少候选编号")? as usize;
    let index = layout["search"]["plan_index"].as_u64().unwrap_or(0) as usize;
    let layout_trial = layout["search"]["layout_trial"]
        .as_u64()
        .unwrap_or(trial as u64) as usize;
    let count = index.checked_add(1).ok_or("无效的生产方案序号")?;
    let plan = plan::layout_candidates(&job, count)?
        .into_iter()
        .nth(index)
        .ok_or("无法复现所选生产方案")?;
    let replay = layout["search"]
        .get("base_replay")
        .unwrap_or(&layout["search"]["replay"]);
    let mut candidate = if layout["search"].get("unrestricted_trial").is_some() {
        limits::unrestricted(&job, &plan, layout_trial)?
    } else {
        reproduce(&job, &plan, layout_trial, replay)?
    };
    candidate.trial = trial;
    let previous = &layout["search"]["repair"];
    let Some(changes) = job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::discharge::repair(&mut candidate.b, previous, feedback)
        })
    })?
    else {
        return Ok(None);
    };
    candidate.replay = Value::Null;
    candidate.metrics = report::estimate(&candidate.b, &job, &plan, &candidate.heating);
    candidate.check(&job, &plan)?;
    let mut result = candidate.report(
        &plan,
        layout["search"]["attempts"].as_u64().unwrap_or(1) as usize,
        layout["search"]["solved"].as_u64().unwrap_or(1) as usize,
    );
    limits::annotate(&job, &mut result);
    for key in [
        "plan_index",
        "plan_count",
        "layout_trial",
        "unrestricted_trial",
    ] {
        if let Some(v) = layout["search"].get(key) {
            result["search"][key] = v.clone();
        }
    }
    if replay.is_object() {
        result["search"]["base_replay"] = replay.clone();
    }
    result["search"]["repair"] = changes;
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_area_lane_choice_respects_explicit_alignment_and_discharge_pairing() {
        let mut job = Job::parse(
            r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"objective":"area"}"#,
        )
        .unwrap();
        let mut a = attempt(&job, &plan::for_layout(&job).unwrap(), 0)
            .unwrap()
            .metrics;
        a["alignment"] = json!(8.);
        let mut b = a.clone();
        b["alignment"] = json!(9.);
        b["belt_tiles"] = json!(a["belt_tiles"].as_i64().unwrap() + 1);
        assert!(cheaper_routing(&job, &a, &b));
        assert!(!cheaper_routing(&job, &b, &a));
        job.optimize = vec![json!("area"), json!("alignment")];
        assert!(!cheaper_routing(&job, &a, &b));
        assert_eq!(select_metrics(&job, &[&b, &a]).unwrap(), Some(0));
        job.optimize.clear();
        a["unpaired_output_arms"] = json!(b["unpaired_output_arms"].as_i64().unwrap() + 2);
        assert!(!cheaper_routing(&job, &a, &b));
    }

    #[test]
    fn connected_capacity_preserves_the_winner_of_a_streaming_search() {
        let mut job = Job::parse(
            r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"objective":"area"}"#,
        )
        .unwrap();
        let base = attempt(&job, &plan::for_layout(&job).unwrap(), 0).unwrap();
        let metric = |area, supply: Option<f64>| {
            let mut values = base.metrics.clone();
            values["area"] = json!(area);
            if let Some(fraction) = supply {
                values["connected_supply"] = json!(fraction);
            }
            values
        };
        let small = metric(12, Some(0.9));
        let unknown = metric(15, None);
        let full = metric(20, Some(1. - plan::EPS / 2.));
        let deficient = metric(13, Some(0.95));
        let candidates = [&small, &unknown, &full];
        assert_eq!(select_metrics(&job, &candidates).unwrap(), Some(0));
        job.placement = plan::PlacementMode::Adaptive;
        assert_eq!(select_metrics(&job, &candidates).unwrap(), Some(1));
        assert_eq!(select_metrics(&job, &candidates[..2]).unwrap(), Some(1));
        assert_eq!(select_metrics(&job, &[&small, &full]).unwrap(), Some(1));
        assert_eq!(
            select_metrics(&job, &[&small, &deficient]).unwrap(),
            Some(0)
        );
    }

    #[test]
    fn balanced_prices_alignment_and_preserves_explicit_priorities() {
        let mut job =
            Job::parse(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"]}"#).unwrap();
        let base = attempt(&job, &plan::for_layout(&job).unwrap(), 0).unwrap();
        let mut a = base.metrics.clone();
        a["area"] = json!(1000);
        a["alignment"] = json!(3);
        let mut b = a.clone();
        b["area"] = json!(1010);
        b["alignment"] = json!(7);
        let mut c = b.clone();
        c["area"] = json!(2000);
        c["alignment"] = json!(150);
        assert_eq!(select_metrics(&job, &[&a, &b, &c]).unwrap(), Some(1));
        job.objective = "area".into();
        assert_eq!(select_metrics(&job, &[&a, &b, &c]).unwrap(), Some(0));
        job.optimize = vec![json!("alignment"), json!("area")];
        assert_eq!(select_metrics(&job, &[&a, &b, &c]).unwrap(), Some(2));
    }

    #[test]
    fn compact_balances_land_with_complete_transport_and_breaks_ties_by_cost() {
        let mut job = Job::parse(
            r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"objective":"compact"}"#,
        )
        .unwrap();
        let base = attempt(&job, &plan::for_layout(&job).unwrap(), 0).unwrap();
        let example = |land: i32, length: i32, cost: i32| {
            let mut v = base.metrics.clone();
            v["compact"] = json!(land + length);
            v["area"] = json!(land);
            v["logistics_tiles"] = json!(length);
            v["cost_index"] = json!(cost);
            v
        };
        let a = example(100, 95, 20);
        let b = example(105, 65, 40);
        let c = example(105, 65, 38);
        let d = example(150, 30, 20);
        let variants = [&a, &b, &c, &d];
        assert_eq!(select_metrics(&job, &variants).unwrap(), Some(2));
        job.optimize = vec![json!("logistics_tiles"), json!("area")];
        assert_eq!(select_metrics(&job, &variants).unwrap(), Some(3));
    }
    #[test]
    fn length_objectives_rank_complete_paths_including_buried_segments() {
        for (objective, focus, winner) in [
            ("belts", [true, false], 0),
            ("pipes", [false, true], 1),
            ("wiring", [true, true], 2),
            ("area", [false, false], 2),
        ] {
            let job = json!({"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"objective":objective});
            let mut run = Search::new(&job.to_string()).unwrap();
            assert_eq!(run.job.route_targets(), focus);
            for (trial, (belts, pipes)) in [(3, 12), (18, 2), (5, 4)].into_iter().enumerate() {
                run.passes.push(Score {
                    trial,
                    task_id: None,
                    fingerprint: trial as u64,
                    metrics: json!({"area": 24, "belt_tiles":belts, "pipe_tiles": pipes,
                        "routing_tiles":belts + pipes, "belt_entities":3, "pipe_entities":2, "interface_width":4, "arms":1,"cost_index":42,"underground_pairs":1,"unpaired_arms":1,"unpaired_output_arms":1,"beacon_irregularity":0}),
                    replay: Value::Null,
                });
            }
            assert_eq!(run.best_index().unwrap(), Some(winner));
            run.job.optimize = vec![json!({"pipe_tiles":0.02}), json!("area")];
            assert_eq!(run.job.route_targets(), [false, true]);
            assert_eq!(run.best_index().unwrap(), Some(1));
        }
    }

    #[test]
    fn routed_intermediate_reopens_machine_contacts_and_replays() {
        let config = include_str!("../examples/green-circuits.json");
        let run = |feedback: bool| {
            let mut search = Search::new(config).unwrap();
            if !feedback {
                search.dependent.fill(false);
            }
            for _ in 0..search.steps {
                search.step();
            }
            serde_json::from_str::<Value>(&search.finish().unwrap()).unwrap()
        };
        let independent = run(false);
        let best = run(true);
        let m = &best["metrics"];
        for (key, limit) in [("area", 500), ("belt_tiles", 130), ("turns", 6)] {
            let measured = m[key].as_u64().unwrap();
            assert!(measured <= limit, "{key} = {measured}");
            assert!(measured <= independent["metrics"][key].as_u64().unwrap());
        }
        assert_eq!(m["input_belts"], 2);
        assert!(m["direct"].as_u64().unwrap() > 0);
        assert!(m["arms"].as_u64().unwrap() <= 46);
        let replay = &best["search"]["replay"];
        assert!(replay["design"]["choices"]
            .as_array()
            .unwrap()
            .contains(&json!(["electronic-circuit", "contact", "copper-cable"])));
        let mut config = serde_json::from_str::<Value>(config).unwrap();
        config
            .as_object_mut()
            .unwrap()
            .extend(replay.as_object().unwrap().clone());
        let mut single = Search::new(&config.to_string()).unwrap();
        assert_eq!(single.steps, 1);
        single.step();
        let copy = serde_json::from_str::<Value>(&single.finish().unwrap()).unwrap();
        assert!(best["blueprint"] == copy["blueprint"]);
    }

    #[test]
    fn resolved_proposals_replay_without_the_search_prefix() {
        let job = json!({"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"design":{"shared":true},"attempts":3});
        let mut run = Search::new(&job.to_string()).unwrap();
        for _ in 0..run.steps {
            run.step();
        }
        let ix = run
            .passes
            .iter()
            .position(|p| p.trial > 0)
            .expect("later feasible trial");
        let result = run.layout(ix).unwrap();
        let replay = &result["search"]["replay"];
        assert_eq!(replay["floor"]["variant"], result["search"]["trial"]);
        let mut reduced = job;
        reduced
            .as_object_mut()
            .unwrap()
            .extend(replay.as_object().unwrap().clone());
        let mut single = Search::new(&reduced.to_string()).unwrap();
        single.step();
        let duplicate: Value = serde_json::from_str(&single.finish().unwrap()).unwrap();
        assert_eq!(
            duplicate["blueprint"].as_str().map(str::len),
            result["blueprint"].as_str().map(str::len)
        );
        assert!(duplicate["blueprint"] == result["blueprint"]);
        assert_eq!(duplicate["metrics"], result["metrics"]);
        assert_eq!(duplicate["search"]["replay"], *replay);
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "Full-size routing runs in the release suite"
    )]
    fn width_constrained_search_preserves_and_replays_a_feasible_descendant() {
        let mut run = Search::new(include_str!("../examples/science-narrow.json")).unwrap();
        let limit = run.job.max_interface.unwrap() as u64;
        while run.n < run.steps {
            run.step();
            assert!(run
                .passes
                .iter()
                .all(|s| s.metrics["height"].as_u64().unwrap() <= limit));
        }
        let winner = run.best_index().unwrap().unwrap();
        let result = run.layout(winner).unwrap();
        // Seed 24 with one trial is the published 249 x 69 science-narrow baseline.
        assert!(result["metrics"]["area"].as_u64().unwrap() <= 17_181);
        assert_eq!(result["metrics"]["construction_missing"], 0);
        assert_eq!(result["metrics"]["input_belts"], 12);
        run.passes
            .retain(|s| s.trial == result["search"]["trial"].as_u64().unwrap() as usize);
        run.cached = None;
        let replayed = run.layout(0).unwrap();
        assert!(replayed["blueprint"] == result["blueprint"]);
        assert_eq!(replayed["metrics"], result["metrics"]);
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "Full-size routing runs in the release suite"
    )]
    fn tight_interface_repartitions_the_initial_production_graph() {
        let config = include_str!("../examples/science-61.json");
        let order: Value = serde_json::from_str(config).unwrap();
        let result: Value = serde_json::from_str(&crate::generate(config).unwrap()).unwrap();
        let metrics = &result["metrics"];
        let width = order["constraints"]["max_interface_width"]
            .as_u64()
            .unwrap();
        assert!(metrics["interface_width"].as_u64().unwrap() <= width);
        assert!(metrics["area"].as_u64().unwrap() <= 17_202);
        assert_eq!(metrics["construction_missing"], 0);
        assert_eq!(metrics["input_belts"], 12);
        let mut replay = order;
        replay
            .as_object_mut()
            .unwrap()
            .extend(result["search"]["replay"].as_object().unwrap().clone());
        let copy: Value =
            serde_json::from_str(&crate::generate(&replay.to_string()).unwrap()).unwrap();
        assert!(copy["blueprint"] == result["blueprint"]);
        assert_eq!(copy["metrics"], *metrics);
    }

    #[test]
    fn depth_constrained_early_smelting_splits_the_belt_group() {
        // One belt group of stone furnaces is a single 54-wide row; the cap
        // must make the tick exploration try the two-tile split instead.
        let config = r#"{"surface":"nauvis","per_min":{"iron-plate":450},"raw":["iron-ore","coal"],"quality":{"machines":"normal","beacons":"normal","modules":"normal","inserters":"normal"},"buildings":{"iron-plate":"stone-furnace"},"beacons":false,"machine_modules":false,"inserters":["inserter"],"power":{"pole":"small-electric-pole"},"belts":{"allowed":["basic"],"input":{"stacked":false},"output":{"stacked":false}},"levels":{"steel-plate":0,"low-density-structure":0,"processing-unit":0,"plastic-bar":0},"constraints":{"minimum_input_belts":true,"max_depth":40},"objective":"underground","seed":12,"keep":1,"attempts":8}"#;
        let result: Value = serde_json::from_str(&crate::generate(config).unwrap()).unwrap();
        let metrics = &result["metrics"];
        assert!(metrics["width"].as_u64().unwrap() <= 40);
        assert_eq!(metrics["machines"], 26);
        let replay = &result["search"]["replay"];
        assert!(replay["floor"]["row_counts"].is_array());
        let mut copy: Value = serde_json::from_str(config).unwrap();
        copy.as_object_mut()
            .unwrap()
            .extend(replay.as_object().unwrap().clone());
        let again: Value =
            serde_json::from_str(&crate::generate(&copy.to_string()).unwrap()).unwrap();
        assert!(again["blueprint"] == result["blueprint"]);
    }

    #[test]
    fn depth_constrained_early_smelting_uses_two_half_rows() {
        // At max_depth 30 the two-tile split is still 33 wide; two full-rate
        // half rows keep 26 furnaces and come out 28 wide.
        let config = r#"{"surface":"nauvis","per_min":{"iron-plate":450},"raw":["iron-ore","coal"],"quality":{"machines":"normal","beacons":"normal","modules":"normal","inserters":"normal"},"buildings":{"iron-plate":"stone-furnace"},"beacons":false,"machine_modules":false,"inserters":["inserter"],"power":{"pole":"small-electric-pole"},"belts":{"allowed":["basic"],"input":{"stacked":false},"output":{"stacked":false}},"levels":{"steel-plate":0,"low-density-structure":0,"processing-unit":0,"plastic-bar":0},"constraints":{"minimum_input_belts":true,"max_depth":30},"objective":"underground","seed":12,"keep":1,"attempts":8}"#;
        let result: Value = serde_json::from_str(&crate::generate(config).unwrap()).unwrap();
        let metrics = &result["metrics"];
        assert!(metrics["width"].as_u64().unwrap() <= 30);
        assert_eq!(metrics["machines"], 26);
        let replay = &result["search"]["replay"];
        assert_eq!(replay["floor"]["row_counts"], json!([13, 13]));
        let mut copy: Value = serde_json::from_str(config).unwrap();
        copy.as_object_mut()
            .unwrap()
            .extend(replay.as_object().unwrap().clone());
        let again: Value =
            serde_json::from_str(&crate::generate(&copy.to_string()).unwrap()).unwrap();
        assert!(again["blueprint"] == result["blueprint"]);
    }

    #[test]
    fn depth_constrained_early_smelting_uses_four_rows() {
        // max_depth 20: the four-row split (7 furnaces each, three outlet rows
        // merged by one collector) fits at 19 wide with 28 furnaces.
        let config = r#"{"surface":"nauvis","per_min":{"iron-plate":450},"raw":["iron-ore","coal"],"quality":{"machines":"normal","beacons":"normal","modules":"normal","inserters":"normal"},"buildings":{"iron-plate":"stone-furnace"},"beacons":false,"machine_modules":false,"inserters":["inserter"],"power":{"pole":"small-electric-pole"},"belts":{"allowed":["basic"],"input":{"stacked":false},"output":{"stacked":false}},"levels":{"steel-plate":0,"low-density-structure":0,"processing-unit":0,"plastic-bar":0},"constraints":{"minimum_input_belts":true,"max_depth":20},"objective":"underground","seed":12,"keep":1,"attempts":8}"#;
        let result: Value = serde_json::from_str(&crate::generate(config).unwrap()).unwrap();
        let metrics = &result["metrics"];
        assert!(metrics["width"].as_u64().unwrap() <= 20);
        assert_eq!(metrics["machines"], 28);
        let replay = &result["search"]["replay"];
        assert_eq!(replay["floor"]["row_counts"], json!([7, 7, 7, 7]));
        let mut copy: Value = serde_json::from_str(config).unwrap();
        copy.as_object_mut()
            .unwrap()
            .extend(replay.as_object().unwrap().clone());
        let again: Value =
            serde_json::from_str(&crate::generate(&copy.to_string()).unwrap()).unwrap();
        assert!(again["blueprint"] == result["blueprint"]);
    }

    fn alternatives(n: usize) -> String {
        json!({
          "per_min":{"electronic-circuit":3600},"raw":["iron-plate","copper-cable"],
          "equipment":{"electronic-circuit":{"electromagnetic-plant":[0,3,5],"assembling-machine-3":[0,4]}},
          "objective":"inputs","attempts":n
        }).to_string()
    }

    #[test]
    fn search_compares_formulas_on_the_same_geometry_trial() {
        let mut run = Search::new(&alternatives(2)).unwrap();
        assert_eq!(run.plans.len(), 2);
        let t = run
            .plans
            .iter()
            .map(|p| p.processes[0].machine.clone())
            .collect::<Vec<_>>();
        assert_ne!(t[0], t[1]);
        run.step();
        run.step();
        assert_eq!(run.solved, 2, "{:?}", run.errors);
        let v: Value = serde_json::from_str(&run.finish().unwrap()).unwrap();
        assert_eq!(v["search"]["plan_index"], 0);
        assert_eq!(v["search"]["plan_count"], 2);
        assert_eq!(v["processes"][0]["machine"], "electromagnetic-plant");
        assert_eq!(v["processes"][0]["prod"], 5);
        let first = run.candidate(0).unwrap();
        assert_eq!(v["metrics"], first.metrics);
        let other = run.layout(1).unwrap();
        assert_eq!(other["processes"][0]["machine"], "assembling-machine-3");
        assert_eq!(other["search"]["layout_trial"], 0);
        assert!(other["inputs_s"]["iron-plate"].as_f64() > v["inputs_s"]["iron-plate"].as_f64());
    }

    #[test]
    fn adding_equipment_options_does_not_relabel_a_cached_layout() {
        let mut small = Search::new(&alternatives(1)).unwrap();
        small.step();
        small.extend(5).unwrap();
        let mut full = Search::new(&alternatives(6)).unwrap();
        while small.n < small.steps {
            small.step();
        }
        while full.n < full.steps {
            full.step();
        }
        assert_eq!(small.plans.len(), 5);
        assert_eq!(small.finish().unwrap(), full.finish().unwrap());
    }
    #[test]
    fn incremental_progress_keeps_the_same_best_layout_as_batch_search() {
        let mut stream = Search::new(&alternatives(1)).unwrap();
        let mut batch = Search::new(&alternatives(7)).unwrap();
        assert_eq!(stream.progress().unwrap()["best_trial"], Value::Null);
        for n in 1..=7 {
            if n > 1 {
                stream.extend(1).unwrap();
            }
            stream.step();
            batch.step();
            let status = stream.progress().unwrap();
            assert_eq!(status["step"], n);
            assert!(stream.passes.len() <= 1);
            assert_eq!(status["solved"], batch.solved);
            assert_eq!(
                status["best_trial"],
                batch.passes[batch.best_index().unwrap().unwrap()].trial
            );
        }
        assert_eq!(stream.finish().unwrap(), batch.finish().unwrap());
    }

    #[test]
    fn infeasible_area_limit_is_detected_before_placement() {
        let error = Search::new(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"constraints":{"max_area":1}}"#).err().unwrap();
        assert!(error.contains("厂内面积至少需要"), "{error}");
    }

    #[test]
    fn machine_span_precedes_a_bounded_search() {
        let mut task: Value =
            serde_json::from_str(include_str!("../examples/green-circuits.json")).unwrap();
        task["constraints"]["max_depth"] = json!(2);
        let cause = Search::new(&task.to_string()).err().unwrap();
        assert!(cause.contains("工厂进深至少需要 3 格"), "{cause}");
    }

    #[test]
    fn a_routed_miss_is_diagnostic_only() {
        let mut task: Value =
            serde_json::from_str(include_str!("../examples/green-circuits.json")).unwrap();
        task["constraints"]["max_depth"] = json!(8);
        task["attempts"] = json!(4);
        task["placement"] = json!("adaptive");
        let mut search = Search::new(&task.to_string()).unwrap();
        search.run_serial().unwrap();
        let status = search.summary();
        let near = &status["near_miss"];
        let width = near["depth"].as_u64().unwrap();
        assert!(width > 8);
        assert_eq!(near["excess"], width - 8);
        assert_eq!(status["solved"], 0);
        assert!(status["best_metrics"].is_null());
        let error = search.finish().unwrap_err();
        assert!(error.contains("进深超出"));
        assert!(!error.contains("至少需要"));
        task["constraints"]["max_entities"] = json!(1);
        let mut search = Search::new(&task.to_string()).unwrap();
        search.run_serial().unwrap();
        assert!(search.summary()["near_miss"].is_null());
    }

    #[test]
    fn routing_budget_uses_the_smallest_proven_area_across_equipment_plans() {
        let error = Search::new(
            r#"{"per_min":{"chemical-science-pack":6000000},"raw":["engine-unit","advanced-circuit","sulfur"]}"#,
        ).err().unwrap();
        assert!(error.contains("单区布线预算"), "{error}");
        let mut plans = Search::new(&alternatives(2)).unwrap().plans;
        assert_eq!(plans.len(), 2);
        plans[0].lower_bound = json!({"area": fabric::GRID_TILES + 1});
        plans[1].lower_bound = Value::Null;
        check_grid_bound(&plans).unwrap();
    }

    #[test]
    fn extension_resumes_at_the_next_trial() {
        let mut search =
            Search::new(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"attempts":1}"#)
                .unwrap();
        search.step();
        assert_eq!(search.n, 1);
        assert!(search.extend(0).is_err());
        assert!(search.extend(usize::MAX).is_err());
        assert_eq!(search.steps, 1);
        search.extend(1).unwrap();
        search.step();
        assert_eq!(search.n, 2);
        let layout: Value = serde_json::from_str(&search.finish().unwrap()).unwrap();
        assert_eq!(layout["search"]["attempts"], 2);
    }
}

//! A completed power network exposes the residual transport problem.
//! Move only runs between fixed contacts, leaving live poles and meters in place.
use super::*;

/// Resolve the last pipe branches after service placement has settled.
/// Receiver capacity, lane access and coverage belong to the final surface.
pub(super) fn finish_pipes(job: &Job, plan: &Plan, result: &mut Candidate) {
    if result.b.pipes.is_empty() {
        return;
    }
    let Some((mut b, count)) = crate::normalize::pipes::resolved(&result.b) else { return; };
    if data().lightning.contains_key(&plan.surface) {
        let size = b.bounds().1;
        if power::extend_lightning(&mut b, size, job, &plan.surface).is_err() {
            return;
        }
    }
    // Removing a consumer changes both heat demand and burner thresholds.
    // Reopening a buried crossing may also add new heated tiles.
    let heating = if data().heating.contains(&plan.surface) {
        let audited = if result.heating["self_fueled"] == true {
            heat::self_fueled::finish(&mut b)
        } else {
            heat::finish(&mut b)
        };
        let Ok(heating) = audited else { return };
        heating
    } else {
        result.heating.clone()
    };
    let mut next = Candidate { b, heating, ..result.clone() };
    let mut physical = report::estimate(&next.b, job, plan, &next.heating);
    let (Some(row), Some(values)) = (next.metrics.as_object_mut(), physical.as_object_mut()) else { return; };
    row.append(values);
    if next.metrics.get("connected_supply").is_some() {
        let Some(bound) = crate::placement::adaptive::supply::coverage(&next.b, plan) else { return; };
        if bound + crate::plan::EPS < result.metrics["connected_supply"].as_f64().unwrap_or(0.).min(1.) {
            return;
        }
        next.metrics["connected_supply"] = json!(bound);
    }
    if next.metrics["construction_missing"].as_i64() > result.metrics["construction_missing"].as_i64()
        || next.metrics["routing_tiles"].as_i64() > result.metrics["routing_tiles"].as_i64()
        || next.check_step(result, job, plan).is_err()
    {
        return;
    }
    if next.metrics["post_optimization"].is_object() {
        let final_size = crate::placement::envelope::summary(&next.metrics);
        let post = &mut next.metrics["post_optimization"];
        if let Some(steps) = post["steps"].as_array_mut() {
            steps.push(json!({"trimmed_pipes": count, "size":final_size}));
        }
        post["after"] = final_size;
    }
    *result = next;
}

fn eligible(before: &Value, after: &Value) -> bool {
    [
        "area",
        "manhattan_hull",
        "belt_backtrack",
        "construction_missing",
    ]
    .into_iter()
    .all(|k| after[k].as_i64() <= before[k].as_i64())
        && after["routing_tiles"].as_i64() < before["routing_tiles"].as_i64()
}

fn offer(job: &Job, plan: &Plan, result: &Candidate) -> Option<Candidate> {
    let mut change = crate::belts::retap(&result.b, job, plan);
    if result.metrics["underground_pairs"].as_u64().unwrap_or(0) > 1 {
        let mut crossing = change.as_ref().unwrap_or(&result.b).clone();
        if fabric::access::transpose(&mut crossing, &job.build_prices) > 0 {
            change = Some(crossing);
        }
    }
    let tapped = change.is_some();
    if result.metrics["belt_backtrack"]
        .as_u64()
        .is_some_and(|v| v > 0)
    {
        if let Some(belts) = fabric::access::exchange(change.as_ref().unwrap_or(&result.b), 6) {
            change = Some(belts);
        }
    }
    if !result.metrics["pipe_tiles"].as_u64().is_some_and(|v| v > 0) {
        return evaluate(job, plan, result, change?, tapped);
    }
    let base = change.as_ref().unwrap_or(&result.b);
    let probe = |replacement: Option<crate::board::Board>| {
        let routed = replacement.is_some() || change.is_some();
        let mut b = replacement.unwrap_or_else(|| base.clone());
        let trimmed = crate::normalize::pipes::trim_leads(&mut b);
        if crate::normalize::pipes::expose(&mut b, job) > 0 || trimmed || routed {
            evaluate(job, plan, result, b, tapped)
        } else {
            None
        }
    };
    let direct = probe(crate::pipeline::shorten(base, 4));
    // A shorter pipe path can need more buried mouths. Retain the belt
    // changes even when the price of that separate pipe edit is too high.
    let priced = ranking(job)
        .ok()?
        .iter()
        .find(|(k, _)| {
            matches!(
                *k,
                "cost"
                    | "cost_index"
                    | "route_shape"
                    | "wiring"
                    | "routing_tiles"
                    | "balanced"
                    | "compact"
            )
        })
        .is_some_and(|(k, _)| matches!(*k, "cost" | "cost_index"));
    if !priced {
        return direct;
    }
    let mut proposals = Vec::new();
    proposals.extend(direct);
    proposals.extend(probe(crate::pipeline::economical(base, 4, job)));
    if change.is_some() {
        proposals.extend(probe(None));
    }
    let scores = proposals.iter().map(|c| &c.metrics).collect::<Vec<_>>();
    let i = select_metrics(job, &scores).ok()??;
    Some(proposals.swap_remove(i))
}

fn evaluate(
    job: &Job,
    plan: &Plan,
    result: &Candidate,
    mut b: crate::board::Board,
    tapped: bool,
) -> Option<Candidate> {
    if data().lightning.contains_key(&plan.surface) {
        let size = b.bounds().1;
        power::extend_lightning(&mut b, size, job, &plan.surface).ok()?;
    }
    b.check_belt_spans().ok()?;
    crate::pipeline::check(&b, crate::pipeline::LIMIT).ok()?;
    let mut metrics = report::estimate(&b, job, plan, &result.heating);
    let parallel = tapped
        && metrics["area"].as_i64() <= result.metrics["area"].as_i64()
        && metrics["underground_pairs"].as_i64() < result.metrics["underground_pairs"].as_i64();
    let surface = metrics["pipe_tiles"] == result.metrics["pipe_tiles"]
        && metrics["routing_tiles"].as_u64() <= result.metrics["routing_tiles"].as_u64()
        && metrics["cost_index"].as_f64() <= result.metrics["cost_index"].as_f64()
        && metrics["area"].as_u64() <= result.metrics["area"].as_u64()
        && metrics["counts"]["pipe-to-ground"].as_u64().unwrap_or(0)
            < result.metrics["counts"]["pipe-to-ground"]
                .as_u64()
                .unwrap_or(0);
    let straight = metrics["routing_tiles"] == result.metrics["routing_tiles"]
        && metrics["pipe_turns"].as_u64() < result.metrics["pipe_turns"].as_u64()
        && metrics["cost_index"].as_f64() <= result.metrics["cost_index"].as_f64()
        && [
            "area",
            "manhattan_hull",
            "construction_missing",
            "belt_backtrack",
        ]
        .into_iter()
        .all(|k| metrics[k].as_i64() <= result.metrics[k].as_i64());
    if !parallel && !surface && !straight && !eligible(&result.metrics, &metrics) {
        return None;
    }
    let mut next = Candidate {
        b,
        ..result.clone()
    };
    next.metrics
        .as_object_mut()?
        .append(metrics.as_object_mut()?);
    if (!job.optimize.is_empty()
        || !matches!(job.objective.as_str(), "area" | "compact" | "balanced"))
        && select_metrics(job, &[&result.metrics, &next.metrics]).ok()?? != 1
    {
        return None;
    }
    next.check_step(result, job, plan).ok()?;
    Some(next)
}

pub(super) fn delay_merges(result: &mut Candidate, job: &Job, plan: &Plan) {
    if job.platform()
        || job.joint_compaction == Some(false)
        || data().heating.contains(&plan.surface)
    {
        return;
    }
    if let Some(b) = crate::belts::delay(&result.b) {
        let mut next = Candidate {
            b,
            ..result.clone()
        };
        let mut physical = report::estimate(&next.b, job, plan, &next.heating);
        if let (Some(row), Some(values)) = (next.metrics.as_object_mut(), physical.as_object_mut())
        {
            row.append(values);
        }
        if next.check_step(result, job, plan).is_ok()
            && select_metrics(job, &[&result.metrics, &next.metrics])
                .ok()
                .flatten()
                == Some(1)
        {
            next.metrics["merge_pairs_saved"] = json!(
                result.metrics["underground_pairs"].as_i64().unwrap_or(0)
                    - next.metrics["underground_pairs"].as_i64().unwrap_or(0)
            );
            *result = next;
        }
    }
}

pub(super) fn shorten(result: &mut Candidate, job: &Job, plan: &Plan) {
    if job.platform()
        || job.joint_compaction == Some(false)
        || data().heating.contains(&plan.surface)
        || result.b.entities.is_empty()
    {
        return;
    }
    if let Ok(Some(next)) = job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::inserters::dispatch(job, plan, || Ok(offer(job, plan, result)))
        })
    }) {
        *result = next;
    }
    if result.b.tunnels.is_empty() {
        return;
    }
    if let Some(b) = crate::belts::shorten_spans(&result.b, plan) {
        let mut next = Candidate {
            b,
            ..result.clone()
        };
        let mut physical = report::estimate(&next.b, job, plan, &next.heating);
        if let (Some(row), Some(values)) = (next.metrics.as_object_mut(), physical.as_object_mut())
        {
            row.append(values);
        }
        if next.check_step(result, job, plan).is_err() {
            return;
        }
        if !job.optimize.is_empty()
            || !job.build_prices.is_empty()
            || !matches!(
                job.objective.as_str(),
                "area"
                    | "compact"
                    | "balanced"
                    | "machine_occupancy"
                    | "non_routing_occupancy"
                    | "manhattan_hull"
            )
        {
            if select_metrics(job, &[&result.metrics, &next.metrics])
                .ok()
                .flatten()
                != Some(1)
            {
                return;
            }
        }
        *result = next;
    }
}

/// A site on a shorter route can be exchanged for an equivalent field.
/// Retiring a field additionally needs a rate certificate for the actual
/// inserter and belt connections, including direct transfers.
pub(super) fn bypass(result: &mut Candidate, job: &Job, plan: &Plan) {
    if !job.beacons
        || job.joint_compaction == Some(false)
        || job.platform()
        || !job.beacon_passes.is_empty()
        || job.recycle_overflow
        || data().heating.contains(&plan.surface)
        || data().lightning.contains_key(&plan.surface)
        || !result.b.tunnels.iter().any(|t| t.layer == 3)
    {
        return;
    }
    let Some(offers) = crate::pipeline::bypasses(&result.b) else {
        return;
    };
    if offers.is_empty() {
        return;
    }
    let slots = crate::normalize::service_positions(&result.b);
    let mut best = None;
    for offer in offers {
        let mut b = offer.board;
        let id = result.b.occ[&offer.site];
        let beacon = &result.b.entities[id];
        let sites = slots.get(&id).into_iter().flatten().copied();
        let replacement = sites
            .filter(|&p| {
                crate::board::square(p, beacon.size.0).all(|q| {
                    !b.occ.contains_key(&q)
                        && !b.reserved.contains(&q)
                        && !b.openings.contains_key(&q)
                })
            })
            .min_by_key(|p| p.square(offer.site));
        let loads = if let Some(pos) = replacement {
            let mut moved = beacon.clone();
            moved.pos = pos;
            if b.insert(moved).is_err() {
                continue;
            }
            result.loads.clone()
        } else {
            if result.metrics.get("parallel").is_none() {
                continue;
            }
            let Ok(loads) = crate::synthesis::parallel::check(job, plan, &b) else {
                continue;
            };
            if crate::placement::adaptive::supply::coverage(&b, plan)
                .is_none_or(|n| n < 1. - plan::EPS)
            {
                continue;
            }
            loads
        };
        if b.check_belt_spans().is_err() || power::check_consumers(&b).is_err() {
            continue;
        }
        let mut physical = report::estimate(&b, job, plan, &result.heating);
        let mut next = Candidate {
            b,
            loads,
            ..result.clone()
        };
        if let (Some(row), Some(values)) = (next.metrics.as_object_mut(), physical.as_object_mut())
        {
            row.append(values);
        }
        if !eligible(&result.metrics, &next.metrics)
            || next.check_step(result, job, plan).is_err()
            || select_metrics(job, &[&result.metrics, &next.metrics]) != Ok(Some(1))
        {
            continue;
        }
        next.metrics["pipe_exchange"] = json!({"fluid":offer.fluid,"tiles_saved":offer.saved,
            "beacon":[offer.site.0,offer.site.1],"replacement":replacement.map(|p|[p.0,p.1])});
        let origin = best.as_ref().unwrap_or(result);
        if select_metrics(job, &[&origin.metrics, &next.metrics]) == Ok(Some(1)) {
            best = Some(next);
        }
    }
    if let Some(next) = best {
        *result = next;
    }
}

/// Seed alternative routes with the same production decisions. A bend can
/// cost one surface step, or span a range of zero to two steps. Retain
/// explicit prices, and record chosen settings as part of each replay.
pub(super) fn alternatives(job: &Job, plan: &Plan, parent: &Candidate, round: usize) -> Vec<Job> {
    if job.joint_search_steps == Some(0)
        || job.platform()
        || job.recycle_overflow
        || !job.floor.is_empty()
        || !job.allocation.is_empty()
        || !job.design.is_empty()
        || data().heating.contains(&plan.surface)
        || parent.replay["design"]["shared"] != true
        || !parent.metrics["belt_backtrack"]
            .as_u64()
            .is_some_and(|v| v > 0)
    {
        return vec![];
    }
    let Ok(replay) = resolve(job, &parent.replay) else {
        return vec![];
    };
    let step = crate::router::SURFACE_STEP;
    let mut alternatives = vec![];
    let mut offer = |early: i32, bend: Option<i32>, balance: bool| {
        let mut candidate = replay.clone();
        candidate
            .allocation
            .insert("early_bend".into(), json!(early));
        if let Some(bend) = bend.filter(|_| !job.layout_search.contains_key("bend_price")) {
            candidate
                .allocation
                .insert("bend_price".into(), json!(bend));
        }
        if !balance {
            candidate.floor.remove("rebalance");
        }
        if candidate.allocation != replay.allocation || candidate.floor != replay.floor {
            alternatives.push(candidate);
        }
    };
    offer(step, None, true);
    let long = parent.metrics["longest_belt_backtrack"]
        .as_u64()
        .unwrap_or(0)
        >= 2 * plan.belts.allowed.primary().reach() as u64;
    if long {
        if round.is_multiple_of(2) {
            offer(0, Some(step), false);
        } else {
            offer(2 * step, Some(8 * step), true);
        }
    }
    alternatives.truncate(job.joint_search_steps.unwrap_or(2));
    alternatives
}

/// Boundary positions and hand contacts have independent resource domains.
/// A release of either domain can move the route of a third material.
pub(super) fn terminals(job:&Job,plan:&Plan,parent:&Candidate)->Vec<Job> {
    if !super::population::active(job) || job.recycle_overflow
        || data().heating.contains(&plan.surface) || !plan.recycle_s.is_empty()
        || parent.replay["design"]["shared"]!=true || plan.processes.len()<2 {
        return Vec::new();
    }
    let Ok(base)=resolve(job,&parent.replay) else{return Vec::new();};
    let flags=|j:&Job|["movable_inputs","inventory_contacts"].map(|k|j.allocation.get(k)==Some(&json!(true)));
    let current=flags(&base);
    let budget=job.joint_search_steps.unwrap_or(3);
    [[true,true],[true,false],[false,true],[false,false]].into_iter()
       .filter(|&pair|pair!=current)
       .take(budget)
       .map(|pair|{
           let mut c=base.clone();
           for (key,open) in ["movable_inputs","inventory_contacts"].into_iter().zip(pair){
               if open{c.allocation.insert(key.into(),json!(true));}else{c.allocation.remove(key);}
           }
           c
       }).collect()
}

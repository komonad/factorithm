//! A logical trial is independent of how workers are scheduled. A proposal
//! may inspect a current leader, but cannot discard a better-ranked peer.
use super::reopen::Domain;
use super::{
    attempt, resolve, selection, Answer, Candidate, Job, Pending, Plan, Refinement, Score,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize)]
pub(super) struct Outcome {
    pub result: Answer<Score>,
    pub next: Option<Pending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near_miss: Option<super::telemetry::NearMiss>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<Score>,
}

fn reflow(job: &Job, plan: &Plan, replay: &serde_json::Value) -> Option<Refinement> {
    let proposal = resolve(job, replay).ok()?;
    let trial = proposal.floor.get("variant")?.as_u64()? as usize;
    let choices = job
        .inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::supply(plan, || {
                    crate::synthesis::row_moves(
                        &proposal,
                        &super::design_plan(&proposal, plan),
                        trial,
                    )
                })
            })
        })
        .ok()?;
    (!choices.is_empty()).then_some(Refinement::Reflow { choices, index: 0 })
}

pub(super) fn evaluate(
    job: &Job,
    plans: &[Plan],
    trial: usize,
    branch: Option<&super::Branch>,
    stream: bool,
) -> (Outcome, Option<Candidate>) {
    let _routes=crate::router::batch();
    let mut timer=super::telemetry::Timer::start(trial);
    let plan = &plans[trial % plans.len()];
    let parent=branch.and_then(|p|p.step.as_ref());
    let mut next = None;
    let mut near_miss = None;
    crate::progress::phase(crate::progress::Phase::Place, "排布生产单元");
    let mut validate = |mut v: Candidate| {
        if v.dispatch.is_none(){super::services(&mut v, job, plan);}
        // A terminal compaction can shift both rails by one tile.
        crate::contacts::warehouse::align(&mut v.b)?;
        if let Err(reason) = v.admit(job, plan) {
            if let Some(miss) = super::telemetry::NearMiss::from_candidate(&v, job, plan, trial) {
                miss.retain(&mut near_miss);
            }
            return Err(reason);
        }
        Ok(v)
    };
    let first = job.effort == Some(crate::plan::Effort::First);
    let mut batch = Offers::new(job, trial, if stream { plans } else { &[] });
    // All proposal families share the same stopping point. An admitted size
    // miss is eligible for best effort, a known supply deficit is not.
    macro_rules! submit_or_finish {
        ($offer:expr) => {{
            batch.submit($offer);
            if first && batch.ready() {
                let (result, peers, cached) = batch.finish();
                return (Outcome { result, next, adaptive: None, near_miss, peers }, cached);
            }
        }};
    }
    if job.first_route.is_none() && (first || trial == 0 && job.effort.is_some() && job.attempts.is_none()) {
        if let Some(v) = super::opening::solve(job, plan, trial / plans.len()) {
            submit_or_finish!(Ok(v));
        }
    }
    if !plan.nodes.is_empty() {
        let mut adaptive=None;
        let steps=if job.recycle_overflow {0}else{job.joint_search_steps.unwrap_or(2)};
        let proposals=if job.recycle_overflow {Vec::new()}else{super::banks::offers(job,plan,trial,steps)};
        let alternate=proposals.iter().any(|p|p.design.contains_key("share_suppliers"))
            && !trial.is_multiple_of(steps.saturating_add(1));
        let incumbent=branch.and_then(|p|p.recovery_parent())
            .and_then(|s|resolve(job,&s.replay).ok());
        let round=trial/plans.len();
        let mut screened=false;
        let mut details=Vec::new();
        let mut prior=None;
        for opening in [true,false] {
            if opening && (round!=0 || !job.recycle_overflow) {continue;}
            let (recovery,screen)=crate::salvage::candidates(job,plan,round,incumbent.as_ref(),opening);
            if screen.is_null(){break;}
            screened|=!recovery.is_empty();
            let count=recovery.len();
            for (index,cfg) in recovery.into_iter().enumerate() {
                crate::progress::batch("布线并校核回收候选",index+1,count);
                let proposal=attempt(&cfg,plan,0).and_then(&mut validate);
                let mut info=serde_json::json!({"floor":cfg.floor,"design":cfg.design,"allocation":cfg.allocation});
                match &proposal{
                    Ok(c)=>for k in ["depth","interface_width","area","routing_tiles","equipment_gaps","largest_void",
                                      "pattern_score","connected_supply","splitters"]{
                        info[k]=c.metrics[k].clone();
                    },
                    Err(e)=>info["reason"]=serde_json::json!(e),
                }
                details.push(info);
                let viable = proposal.as_ref().is_ok_and(|v| !selection::supply_deficit(&v.metrics));
                submit_or_finish!(proposal);
                if batch.target().is_some_and(|v| !selection::supply_deficit(&v.metrics))
                    && (job.joint_search_steps == Some(1)
                        || index > 0 && (!opening || viable || index >= job.joint_search_steps.unwrap_or(3)))
                {
                    break;
                }
            }
            if opening && !batch.target().is_some_and(|v|!selection::supply_deficit(&v.metrics)){
                prior=Some((screen,std::mem::take(&mut details)));
                continue;
            }
            let mut record=serde_json::json!({"recovery_screen":screen,"recovery_candidates":details});
            if let Some((survey,offers))=prior.take(){
                record["opening"]=serde_json::json!({"recovery_screen":survey,"recovery_candidates":offers});
            }
            adaptive=Some(record);
            break;
        }
        let fallback_allowed=if job.best_effort {batch.leader()}else{batch.target()};
        if !alternate && (!screened || (incumbent.is_none() && fallback_allowed.is_none_or(|v|selection::supply_deficit(&v.metrics)))) {
            crate::progress::batch("布置独立生产排",1,1);
            submit_or_finish!(attempt(job,plan,trial).and_then(&mut validate));
        }
        if !alternate && !plan.processes.is_empty() && steps>0 && job.floor.is_empty() {
            crate::progress::batch("匹配相邻生产排",1,1);
            let layouts=job.inserters.scope(||job.quality.build(job.modules,||{
                crate::inserters::dispatch(job,plan,||crate::placement::adaptive::linked(job,plan,trial,steps))
            }));
            let mut details=Vec::new();
            match layouts {
                Ok(jobs)=>for cfg in jobs{
                    let proposal=attempt(&cfg,plan,0).and_then(&mut validate);
                    let mut row=if let Some(a)=cfg.floor.get("assignment") {
                        serde_json::json!({"footprints":a["size"]})
                    }else{
                        serde_json::json!({"gap":cfg.floor.get("gap"),"aisle":cfg.floor.get("aisle")})
                    };
                    match &proposal {
                        Ok(c)=>{
                            for k in ["area","routing_tiles","process_span","remote_tiles","pattern_loss"] {
                                row[k]=c.metrics[k].clone();
                            }
                        },
                        Err(reason)=>row["reason"]=serde_json::json!(reason),
                    }
                    details.push(row);
                    submit_or_finish!(proposal);
                },
                Err(reason)=>details.push(serde_json::json!({"reason":reason})),
            }
            if !details.is_empty(){
                adaptive=Some(serde_json::json!({"sequence_pairs":details}));
            }
        }
        let mut banks=Vec::new();
        let fallback=if !job.allocation.contains_key("group_inputs") && job.best_effort {
            proposals.iter().filter(|c|c.allocation.get("group_inputs").is_some_and(|v|v==true))
                .max_by_key(|c|(c.design.get("shared_inlets").is_some_and(|v|v==true),
                    !c.design.get("dense").is_some_and(|v|v==true))).cloned()
        }else{None};
        let has_flow_rows = proposals.iter().any(|cfg| {
            cfg.floor.get("flow_rows").is_some_and(|v| v == true)
        });
        let count=proposals.len();
        for (index,cfg) in proposals.into_iter().enumerate() {
            crate::progress::batch("验证装货和供料方案",index+1,count);
            let proposal=attempt(&cfg,plan,0).and_then(&mut validate);
            let mut stats=serde_json::json!({"regions":cfg.floor.get("regions"),
                "population":cfg.design.get("sink_population"),"shape":cfg.design.get("choices"),
                "infill":cfg.design.get("infill"),"pooled":cfg.design.get("share_suppliers"),
                "shared_branches":cfg.design.get("shared_branches"),"sequence":cfg.floor.get("sequence"),
                "dense":cfg.design.get("dense"),"headed":cfg.design.get("opposed_pipes"),"opposed":cfg.design.get("opposed_banks"),
                "repeat_bays":cfg.design.get("repeat_bays"),"aligned":cfg.design.get("align_receivers"),
                "single_bank":cfg.design.get("single_bank"),"regular":cfg.allocation.get("regular"),"buried":cfg.design.get("buried_feeds"),
                "aisle":cfg.floor.get("aisle"),"gap":cfg.floor.get("gap"),
                "outer":cfg.design.get("outer_rails"),"shared_bank":cfg.design.get("shared_bank"),
                "rows":cfg.floor.get("rows"),
                "joined":cfg.design.get("shared_inlets"), "parallel":cfg.design.get("parallel_feeds"),
                "movable_inputs":cfg.allocation.get("movable_inputs"),"border":cfg.floor.get("border"),
                "reverse":cfg.design.get("reverse_chain"),"variant":cfg.floor.get("variant")});
            match &proposal{
                Ok(c)=>for k in ["area","width","height","routing_tiles","pattern_score","repeat_score","repeat_pitch","mirror_score","mirror_axis","non_routing_occupancy","input_breaks","input_gaps",
                    "beacon_order","beacon_disorder","beacon_stagger","beacons_in_rows","beacons","empty_tiles",
                    "edge_recess_tiles","detached_site_tiles","row_mismatch_tiles","cohesion_cost",
                    "receiver_gap_tiles","open_area_3","largest_equipment_gap","equipment_gaps"] {
                    stats[k]=c.metrics[k].clone();
                }
                Err(e)=>stats["reason"]=serde_json::json!(e),
            }
            banks.push(stats);
            submit_or_finish!(proposal);
        }
        if let Some(mut cfg)=fallback.filter(|_|batch.leader().is_none()){
            cfg.allocation.insert("group_inputs".into(),serde_json::json!(false));
            let proposal=attempt(&cfg,plan,0).and_then(&mut validate);
            let mut stats=serde_json::json!({"group_inputs":false});
            match &proposal {
                Ok(c)=>stats["area"]=c.metrics["area"].clone(),
                Err(e)=>stats["reason"]=serde_json::json!(e),
            }
            banks.push(stats);
            submit_or_finish!(proposal);
        }
        if alternate && batch.leader().is_none() {
            submit_or_finish!(attempt(job,plan,trial).and_then(&mut validate));
        }
        if !banks.is_empty(){
            adaptive.get_or_insert_with(||serde_json::json!({}))["banks"]=Value::Array(banks);
        }
        let provision=|batch:&mut Offers<'_>, validate:&mut dyn FnMut(Candidate)->Answer<Candidate>|{
            let c=batch.leader()?;
            let cfg=super::service::provision(job,plan,&c.replay,&c.metrics)?;
            crate::progress::batch("核算关键设备余量",1,1);
            let proposal=attempt(&cfg,plan,0).and_then(validate);
            let trace=match &proposal{
                Ok(c)=>serde_json::json!({"area":c.metrics["area"],"margin":cfg.allocation["margin"],
                    "reserve_cost":c.metrics["reserve_cost"],"beacons":c.metrics["beacons"]}),
                Err(e)=>serde_json::json!({"reason":e,"margin":cfg.allocation["margin"]}),
            };
            batch.submit(proposal);
            Some(trace)
        };
        if let Some(trace)=provision(&mut batch,&mut validate){
            adaptive.get_or_insert_with(||serde_json::json!({}))["reserve"]=trace;
        }
        let mut adjustments = batch.leader().map(|c| super::banks::aisles(job, &c.replay, steps)).unwrap_or_default();
        if let Some(c) = batch.leader() {
            let retry = has_flow_rows.then_some(trial.saturating_add(1));
            adjustments.extend(super::banks::refine(job, plan, &c.replay, round, steps, retry));
        }
        if !adjustments.is_empty() {
            let parent=batch.leader().map(|c|c.replay.clone());
            let mut history = Vec::new();
            let count=adjustments.len();
            for (index,proposal) in adjustments.into_iter().enumerate() {
                crate::progress::batch("复核装货布局与排间距",index+1,count);
                let candidate = attempt(&proposal, plan, 0).and_then(&mut validate);
                let mut stats = serde_json::json!({
                    "aisle":proposal.floor.get("aisle"),"border":proposal.floor.get("border"),
                    "buried_feeds":proposal.design.get("buried_feeds")
                });
                if let Some(refit) = proposal.floor.get("refit") {
                    stats["shrink"] = refit["shrink"].clone();
                }
                match &candidate {
                    Ok(c) => for key in ["area","routing_tiles","empty_tiles","remote_tiles"] {
                        stats[key] = c.metrics[key].clone();
                    },
                    Err(reason) => stats["reason"] = serde_json::json!(reason),
                }
                submit_or_finish!(candidate);
                history.push(stats);
            }
            adaptive.get_or_insert_with(||serde_json::json!({}))["aisles"]=Value::Array(history);
            // Closing an aisle can replace pads on both sides of the seam.
            // Price headroom against the new critical group as well.
            if batch.leader().map(|c|&c.replay)!=parent.as_ref(){
                if let Some(trace)=provision(&mut batch,&mut validate){
                    adaptive.get_or_insert_with(||serde_json::json!({}))["aisle_reserve"]=trace;
                }
            }
        }
        batch.retry_limits(plan, round, &mut validate);
        let (result,peers,cached)=batch.finish();
        return (Outcome{result,next:None,adaptive,near_miss,peers},cached);
    }
    // Replaying a resolved floor reconstructs one proposal. Expanding its
    // neighbours can change the winning collector even with one trial.
    if job.attempts == Some(1) && job.floor.get("resolved").is_some_and(|v| v == true) {
        let mut proposal = job.clone();
        proposal.floor.remove("resolved");
        proposal.service_allocation = None;
        submit_or_finish!(attempt(&proposal, plan, 0).and_then(&mut validate));
        let (result, peers, cached) = batch.finish();
        return (
            Outcome { result, next: None, adaptive: None, near_miss, peers },
            cached,
        );
    }
    let mut run = || -> Answer<Candidate> {
        let mut v = if let Some(p) = parent {
            let mut proposal = resolve(job, &p.replay)?;
            p.movement.apply(&mut proposal);
            let mut repair = attempt(&proposal, plan, 0);
            if matches!(p.movement, Refinement::Tighten { .. }) {
                // Moving a row changes which end can reach each consumer.
                // Keep the shared collector in contention after every move.
                let separate = proposal
                    .floor
                    .get("opposed_outlets")
                    .is_some_and(|v| v == true);
                if separate {
                    proposal.floor.remove("opposed_outlets");
                } else {
                    proposal
                        .floor
                        .insert("opposed_outlets".into(), serde_json::json!(true));
                }
                repair = super::choose(job, plan, repair, attempt(&proposal, plan, 0));
            }
            if matches!(
                p.movement,
                Refinement::Reroute { .. } | Refinement::Tighten { .. }
            ) {
                // Local resynthesis and the independent sample compete under
                // the same constraints. A failed edit cannot consume the sample.
                super::choose(job, plan, attempt(job, plan, trial / plans.len()), repair)?
            } else {
                repair?
            }
        } else {
            attempt(job, plan, trial / plans.len())?
        };
        v.trial = trial;
        // An over-limit candidate can still yield a feasible descendant.
        let source = parent.map(|p| (p.footprint, &p.movement));
        if let Some(mut movement) =
            Refinement::next(job, plan, &v, source, || reflow(job, plan, &v.replay))
        {
            let replay = if v.replay.is_null() {
                super::replay_settings(job, plan, trial / plans.len(), true)?
            } else {
                v.replay.clone()
            };
            if parent.is_none()
                && job.beacons
                && !job.platform()
                && matches!(movement, Refinement::Contract { .. })
                && (job
                    .max_interface
                    .is_some_and(|n| v.metrics["interface_width"] == n)
                    || job.max_depth.is_some_and(|n| v.metrics["depth"] == n))
            {
                if let Some(moves) = resolve(job, &replay)
                    .ok()
                    .and_then(|cfg| crate::placement::explore::exchange::propose(&cfg, plan, &v.b))
                {
                    movement = Refinement::Exchange {
                        moves,
                        fallback: Box::new(movement),
                    };
                }
            }
            next = Some(Pending {
                replay,
                movement,
                refit: None,
                footprint: v.metrics[job.footprint_key()].as_u64().ok_or("候选缺少面积")?,
            });
        }
        Ok(v)
    };
    let raw = run();
    timer.record("initial");
    let incumbent = parent.and_then(|p| p.refit.as_ref());
    let offers = incumbent
        .or_else(|| raw.as_ref().ok().map(|v| &v.replay))
        .filter(|_| !first)
        .map(|replay| super::lines::density(job, plan, replay, trial / plans.len()))
        .unwrap_or_default();
    let mut compact = None;
    for cfg in offers {
        if let Ok(mut candidate) = attempt(&cfg, plan, 0) {
            candidate.trial = trial;
            compact = match compact {
                None => Some(candidate),
                Some(previous) => super::choose(job, plan, Ok(previous), Ok(candidate)).ok(),
            };
        }
    }
    let closest = compact.as_ref().map(|v| v.replay.clone());
    let result = match compact {
        Some(v) => super::choose(job, plan, raw, Ok(v)),
        None => raw,
    }
    .and_then(&mut validate);
    if let Some(p) = parent.filter(|p| {
        (closest.is_some() && next.is_none())
            || result
                .as_ref()
                .ok()
                .is_none_or(|s| s.metrics[job.footprint_key()].as_u64().is_none_or(|v| v >= p.footprint))
    }) {
        // A completed strip edit can still have an active translation
        // frontier. Its sibling keeps that frontier on the same branch.
        if let Some(movement) = p.movement.sibling().filter(|_| {
            !matches!(
                next.as_ref().map(|n| &n.movement),
                Some(Refinement::Crop { .. })
            )
        }) {
            next = Some(Pending {
                movement,
                replay: p.replay.clone(),
                refit: None,
                footprint: p.footprint,
            });
        }
    }
    // Keep the compacted floor separate from the strip contraction. A
    // filtered candidate can cross a density floor in a subsequent round.
    if let Some(child) = &mut next {
        child.refit = closest.or_else(|| incumbent.cloned());
    }
    submit_or_finish!(result);
    // A mixed intake competes against a fully routed independent supply.
    // It can change both the upstream fan-out and the required hand speeds.
    if (trial/plans.len())%4==1 && job.joint_search_steps!=Some(0) && job.floor.is_empty()
        && job.design.is_empty() && !job.platform() && !job.recycle_overflow
        && plan.inputs_s.iter().filter(|(k,q)|!crate::catalog::data().is_fluid(k)
            && **q*2.<=plan.belts.input.rate(crate::catalog::data(),k)+super::plan::EPS).take(2).count()==2
    {
        let mut cfg=job.clone();
        cfg.design.insert("mixed_inlets".into(),Value::Bool(true));
        submit_or_finish!(attempt(&cfg,plan,trial/plans.len()).and_then(&mut validate));
    }
    let mut adaptive = None;
    let mut spare = None;
    // A route estimate changes the starting layout. Keep the unconstrained
    // placement pressure available without changing the final ranking.
    if job.design.is_empty()
        && job.floor.is_empty()
        && job.allocation.is_empty()
        && job.layout_search.is_empty()
        && !job.platform()
        && plan.processes.len() >= 2
        && plan.recycle_s.is_empty()
        && plan.fluid_void_s.is_empty()
        && !job.recycle_overflow
        && !crate::catalog::data().heating.contains(&plan.surface)
    {
        let round = trial / plans.len();
        let large = crate::placement::explore::large(job, plan);
        let compact = job.objective == "compact";
        let focused = job.route_targets().contains(&true);
        let bounded = job.max_depth.is_some() || job.max_interface.is_some();
        let retry = large
            && bounded
            && round == 0
            && batch.target().is_none()
            && job.objective == "area"
            && !focused;
        if retry
            || compact && (!large || (parent.is_none() && (round == 0 || batch.target().is_none())))
        {
            let mut sibling = job.clone();
            sibling
                .floor
                .insert("route_focus".into(), serde_json::json!(!focused));
            let other = attempt(&sibling, plan, round).and_then(&mut validate);
            submit_or_finish!(other);
        }
    }
    if job.recycle_overflow
        && job.floor.keys().all(|k|k=="recovery_contacts")
        && job.design.is_empty()
        && !job.inserters.contains(crate::board::STACK)
    {
        let round = trial / plans.len();
        let mode = ["shallow", "narrow", "return"][round % 3];
        let mut peer = job.clone();
        peer.floor
            .insert("recovery_links".into(), serde_json::json!(mode));
        submit_or_finish!(attempt(&peer, plan, round).and_then(&mut validate));
        let mut columns = Vec::new();
        let (candidates, screen) = crate::salvage::opposed(job, plan, round);
        if !screen.is_null() {
            adaptive.get_or_insert_with(|| serde_json::json!({}))["recovery_screen"] = screen;
        }
        for cfg in candidates {
            let outcome = attempt(&cfg, plan, 0).and_then(&mut validate);
            let mut trace = serde_json::json!({"floor":cfg.floor});
            if !cfg.allocation.is_empty() {
                trace["allocation"] = serde_json::json!(cfg.allocation);
            }
            match &outcome {
                Ok(c) => {
                    let peak = c.loads.as_array().into_iter().flatten()
                        .filter(|item| plan.processes.iter().any(|p| p.machine!="recycler" && p.recipe==item["recipe"]))
                        .filter_map(|item|item["fraction"].as_f64()).fold(0.,f64::max);
                    trace["production_load"] = serde_json::json!(peak);
                    for k in ["width", "height", "equipment_gaps", "routing_tiles", "pattern_score", "non_routing_occupancy", "belt_backtrack", "largest_void", "paired_chutes", "splitters", "recycler_pickups", "recycler_receivers", "sorting_recyclers"] {
                        trace[k] = c.metrics[k].clone();
                    }
                }
                Err(e) => trace["reason"] = serde_json::json!(e),
            }
            columns.push(trace);
            submit_or_finish!(outcome);
        }
        if !columns.is_empty() {
            adaptive.get_or_insert_with(|| serde_json::json!({}))["recovery_columns"] = Value::Array(columns);
        }
        if let Some(folded) = crate::salvage::common_sorter(job, plan, round) {
            let outcome = attempt(&folded, plan, 0).and_then(&mut validate);
            let trace = match &outcome {
                Ok(c) => serde_json::json!({"rows":2, "area":c.metrics["area"],
                    "routing_tiles":c.metrics["routing_tiles"]}),
                Err(e) => serde_json::json!({"rows":2, "reason":e}),
            };
            adaptive.get_or_insert_with(|| serde_json::json!({}))["common_sorter"] = trace;
            submit_or_finish!(outcome);
        }
    }
    if let Some(sibling) = super::lines::end_fed(job, plan, trial / plans.len()) {
        submit_or_finish!(attempt(&sibling, plan, 0).and_then(&mut validate));
    }
    if let Some(sibling) = super::lines::proposal(job, plan, trial / plans.len(), batch.target()) {
        let other = attempt(&sibling, plan, 0).and_then(&mut validate);
        submit_or_finish!(other);
    }
    timer.record("targets");
    if crate::placement::adaptive::enabled(job, plan, batch.target()) {
        let alternative = super::adaptive(
            job,
            plan,
            trial / plans.len(),
            batch.target(),
            &mut validate,
            &mut spare,
        );
        let mut details = match &alternative {
            Ok(v) => {
                serde_json::json!({"depth":v.metrics["depth"],"interface_width":v.metrics["interface_width"],
                "area":v.metrics["area"],"wiring":v.metrics["routing_tiles"],
                "rotated":v.replay["floor"]["rotations"].as_array().map_or(0,Vec::len),
                "sequence":v.replay["floor"]["sequence"].is_object(),"direct":v.metrics["direct"],
                "transverse":v.replay["floor"]["transverse"],
                "seed":v.replay.get("seed").cloned().unwrap_or_else(||serde_json::json!(job.seed))})
            }
            Err(error) => serde_json::json!({"reason":error}),
        };
        details["standard"] = serde_json::json!(batch.target().is_some());
        submit_or_finish!(alternative);
        if let Some(alt) = spare {
            submit_or_finish!(validate(alt));
        }
        adaptive = Some(details);
    }
    if let Some(base) = batch.target() {
        if let Some(sibling) = super::lines::share(job, plan, base) {
            let other = attempt(&sibling, plan, 0).and_then(&mut validate);
            if other
                .as_ref()
                .is_ok_and(|v| super::lines::reclaims(&base.metrics, &v.metrics))
            {
                submit_or_finish!(other);
            }
        }
    }
    if let Some(base) = batch.target() {
        for sibling in super::lines::collectors(job, plan, base) {
            let other = attempt(&sibling, plan, 0).and_then(&mut validate);
            submit_or_finish!(other);
        }
    }
    timer.record("adaptive");
    let cycle=trial/plans.len();
    for (name,group) in [
        ("paired_shelves",super::lines::shelves::offers(job,plan,cycle)),
        ("aligned_bands",super::lines::bands::offers(job,plan,cycle)),
        ("fitted_rows",super::lines::shelves::fitting::offers(job,plan,cycle)),
    ]{
        let Some((offers,trace))=group else {continue;};
        let mut reports=Vec::new();
        let settings=offers.first().map(|cfg|serde_json::json!({
            "choices":cfg.design.get("choices"),"machine_counts":cfg.design.get("machine_counts")}));
        for cfg in offers {
            let attempt=attempt(&cfg,plan,0).and_then(&mut validate);
            let report=match &attempt {
                Ok(v)=>serde_json::json!({"area":v.metrics["area"],"wire":v.metrics["routing_tiles"],
                    "depth":v.metrics["depth"],"interface_width":v.metrics["interface_width"],
                    "coverage":v.metrics["connected_supply"],"direct":v.metrics["direct"],
                    "pattern_score":v.metrics["pattern_score"],"beacon_irregularity":v.metrics["beacon_irregularity"]}),
                Err(e)=>serde_json::json!({"reason":e}),
            };
            reports.push(report);
            submit_or_finish!(attempt);
        }
        adaptive.get_or_insert_with(||serde_json::json!({}))[name]=serde_json::json!({
            "proposals":trace,"routed":reports,"settings":settings});
    }
    timer.record("shelves");
    // Geometric overflow is measured on the routed footprint. A search
    // guide can be wider than the requested bound and still yield a fit.
    if batch.target().is_none() && crate::placement::adaptive::can_refit(job,plan)
    {
        let candidates=job.inserters.scope(||job.quality.build(job.modules,||
            crate::inserters::supply(plan,||Ok(crate::placement::adaptive::frontier(
                job,&super::design_plan(job,plan),cycle
            )))
        )).unwrap_or_default();
        let mut records=Vec::new();
        for (cfg,frame,guide) in candidates {
            let mut detail=serde_json::json!({"guide":guide,"frame":[frame.0,frame.1]});
            let result=attempt(&cfg,plan,cycle).and_then(&mut validate);
            match &result{
                Ok(v)=> {
                    detail["depth"]=v.metrics["depth"].clone();
                    detail["interface_width"]=v.metrics["interface_width"].clone();
                }
                Err(e)=>detail["reason"]=Value::String(e.clone()),
            }
            records.push(detail);
            submit_or_finish!(result);
            if batch.target().is_some() && records.len()>=job.joint_search_steps.unwrap_or(6).div_ceil(2){break;}
        }
        if !records.is_empty(){
            adaptive.get_or_insert_with(||serde_json::json!({}))["profiles"]=Value::Array(records);
        }
    }
    timer.record("profiles");
    if let Some((mut trace, other)) =
        super::reopen::solve(Domain::Full, job, plan, trial / plans.len(), batch.target())
    {
        let previous = batch.leader().map(|v| v.metrics.clone());
        // Each family has a separate probe budget. A lower factor cost
        // alone cannot evict a placement that already has a complete route.
        let round = trial / plans.len();
        let base = batch.target();
        let mut others = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        let (native, device) = {
            let mut native = job.clone();
            let device = native.worker.take().is_some();
            (native, device)
        };
        #[cfg(target_arch = "wasm32")]
        let (native, device) = (job.clone(), false);
        if trace["variable_taps"] == true {
            if let Some((t, c)) =
                super::reopen::solve(Domain::FixedTaps, &native, plan, round, base)
            {
                trace["fixed_taps"] = t;
                others.push(c);
            }
        }
        let mut native_missed = other.is_err();
        if device
            && trace["worker"]["contributed"]
                .as_u64()
                .is_some_and(|n| n > 0)
        {
            if let Some((t, c)) = super::reopen::solve(Domain::Full, &native, plan, round, base) {
                native_missed = c.is_err();
                trace["native"] = t;
                others.push(c);
            }
        }
        if trace["problems"].as_u64().is_some_and(|n| n > 0)
            && (round % 2 == 1 || native_missed && trace["variable_taps"] == true)
        {
            if let Some((t, c)) = super::reopen::solve(Domain::Relaxed, &native, plan, round, base)
            {
                trace["relaxed"] = t;
                others.push(c);
            }
        }
        for values in others.into_iter().chain([other]){
            match values {
                Ok(candidates)=>for c in candidates {submit_or_finish!(validate(c));},
                Err(reason)=>submit_or_finish!(Err(reason)),
            }
        }
        trace["baseline"] = serde_json::json!(previous.is_some());
        trace["improved"] = serde_json::json!(batch
            .leader()
            .is_some_and(|v| Some(&v.metrics) != previous.as_ref()));
        adaptive.get_or_insert_with(|| serde_json::json!({}))["joint"] = trace;
    }
    timer.record("joint");
    if let Some((trace,offers))=super::neighborhood::explore(job,plan,trial/plans.len(),batch.leader()) {
        for candidate in offers {submit_or_finish!(validate(candidate));}
        adaptive.get_or_insert_with(||serde_json::json!({}))["repack"]=trace;
    }
    timer.record("neighborhood");
    if super::population::enabled(job,plan) {
        let round=trial/plans.len();
        let (trace,offspring)=super::population::explore(job,plan,round,branch,batch.growth_seed());
        for v in offspring {submit_or_finish!(validate(v));}
        adaptive.get_or_insert_with(||serde_json::json!({}))["evolution"]=trace;
    }
    timer.record("population");
    if let Some((mut trace, alternatives))=super::assembly::explore(job,plan,trial/plans.len(),batch.leader()){
        let mut admitted=0;
        for proposal in alternatives{
            let checked=validate(proposal);
            admitted+=usize::from(checked.is_ok());
            submit_or_finish!(checked);
        }
        trace["admitted"]=serde_json::json!(admitted);
        adaptive.get_or_insert_with(||serde_json::json!({}))["assembly"]=trace;
    }
    timer.record("assembly");
    let mut explored=0;
    let mut admitted=0;
    let mut represented=std::collections::BTreeSet::new();
    let mut surveys=Vec::new();
    let mut routes=Vec::new();
    let mut frontier=crate::synthesis::parallel::Refinements::default();
    for phase in 0..=1{
        let proposals=if phase==0{
            crate::synthesis::parallel::offers(job,plan,trial/plans.len(),&mut surveys)
        }else{frontier.expand(job,explored)};
        for (family,cfg) in proposals{
            if represented.contains(&family) {continue;}
            explored+=1;
            let position=&cfg.floor["parallel_rows"]["nesting"];
            let mut record=serde_json::json!({"family":family});
            if !position.is_null(){
                record["phase"]=serde_json::json!(phase);
                record["placement"]=position.clone();
                let input=&cfg.floor["parallel_rows"];
                record["form"]=serde_json::json!({"paired_feeds":input["dual_side_feed"],
                    "inset":input["reverse"], "capacity_reserve_percent":input["capacity_reserve_percent"],
                    "through":input.get("through").and_then(Value::as_str).unwrap_or("independent"),
                    "paired_return":input.get("paired_return").is_some_and(|v|v==true),
                    "power":cfg.power});
                record["extent"]=position["extent"].clone();
            }
            let v=match attempt(&cfg,plan,0).and_then(&mut validate) {
                Ok(v)=>v,
                Err(reason)=>{
                    if !position.is_null(){frontier.record(&cfg,None);}
                    record["rejection"]=Value::String(reason);
                    routes.push(record);
                    continue;
                }
            };
            for key in ["area","width","height","routing_tiles","belt_tiles","pipe_tiles","pipe_turns","belt_turns","turns","alignment","belt_backtrack","non_routing_occupancy","cost_index","beacon_periodic_links","beacon_periodic_sites","longest_periodic_run","beacons","underground_pairs","poles","largest_void","empty_tiles"]{
                record[key]=v.metrics[key].clone();
            }
            if !position.is_null(){frontier.record(&cfg,Some(&v.metrics));}
            if let Some(details)=v.metrics.get("parallel"){
                record["physical"]=details.clone();
            }
            routes.push(record);
            if !selection::supply_deficit(&v.metrics) {
                represented.insert(family);
            }
            admitted+=1;
            submit_or_finish!(Ok(v));
        }
    }
    if explored>0 || !surveys.is_empty(){
        adaptive.get_or_insert_with(||serde_json::json!({}))["parallel_rows"]=
            serde_json::json!({"explored":explored,"admitted":admitted,"families":represented.len(),
                "surveys":surveys,"routes":routes});
    }
    timer.record("parallel_rows");

    let mut cuts=Vec::new();
    let mut remaining=job.joint_search_steps.unwrap_or(12);
    let mut expanded=Vec::new();
    while remaining>0 && super::population::active(job) {
        let Some((replay,metrics))=batch.compaction_parent(&expanded) else {break;};
        expanded.push(placement_key(replay));
        // A cut with no completed routes still consumed one probe batch.
        let width=remaining.min(if replay["floor"]["paired_feeds"]==true {2} else {4});
        let (report,children)=super::reopen::shrink(job,plan,trial/plans.len(),replay,metrics,width);
        let routed=report["routed"].as_u64().unwrap_or_default() as usize;
        remaining=remaining.saturating_sub(if routed==0 {width}else{routed});
        cuts.push(report);
        for child in children {submit_or_finish!(validate(child));}
    }
    if !cuts.is_empty(){
        adaptive.get_or_insert_with(||serde_json::json!({}))["adjacent_envelopes"]=serde_json::Value::Array(cuts);
    }
    timer.record("compaction");
    if let Some((cfg,mut trace))=batch.leader().and_then(|v|redispatch(job,plan,v)){
        let proposal=attempt(&cfg,plan,0).and_then(&mut validate);
        match &proposal{
            Ok(v)=>{
                trace["area"]=v.metrics["area"].clone();
                trace["wiring"]=v.metrics["routing_tiles"].clone();
                trace["diagonal_wires"]=v.metrics["diagonal_wires"].clone();
            }
            Err(reason)=>trace["reason"]=serde_json::json!(reason),
        }
        submit_or_finish!(proposal);
        adaptive.get_or_insert_with(||serde_json::json!({}))["redistribution"]=trace;
    }
    timer.record("redistribution");
    let routes=batch.leader().map(|lead|super::transport::alternatives(job,plan,lead,trial/plans.len())).unwrap_or_default();
    let mut rerouted=vec![];
    for cfg in routes {
        let mut trace=serde_json::json!({"early_bend":cfg.allocation.get("early_bend"),
            "bend_price":cfg.allocation.get("bend_price"),"balance":cfg.floor.get("rebalance")});
        let proposal=attempt(&cfg,plan,0).and_then(&mut validate);
        match &proposal {
            Ok(v)=>{
                for key in ["area","routing_tiles","diagonal_wires","belt_backtrack"]{
                    trace[key]=v.metrics[key].clone();
                }
            }
            Err(reason)=>trace["reason"]=serde_json::json!(reason),
        }
        rerouted.push(trace);
        submit_or_finish!(proposal);
    }
    let mut terminals = batch.leader()
        .map(|p| super::transport::terminals(job, plan, p)).unwrap_or_default();
    // A tolerance can favor a different floor once growth has finished.
    // Release its inlet and pickup choices as well as the minimum-area seed.
    if let Some(preferred) = batch.preferred_floor() {
        terminals.extend(super::transport::terminals(job, plan, preferred));
    }
    for settings in terminals{
        let mut trace=serde_json::json!({"movable_inputs":settings.allocation.contains_key("movable_inputs"),
            "inventory_contacts":settings.allocation.contains_key("inventory_contacts")});
        let proposal=attempt(&settings,plan,0).and_then(&mut validate);
        match &proposal {
            Ok(c)=>{
                for key in ["area","routing_tiles","equipment_gaps","input_belts","belt_backtrack","underground_pairs",
                    "beacons","beacon_irregularity","beacons_in_rows","beacon_periodic_sites","turns"]{
                    trace[key]=c.metrics[key].clone();
                }
            }
            Err(reason)=>trace["reason"]=serde_json::json!(reason),
        }
        rerouted.push(trace);
        submit_or_finish!(proposal);
    }
    if let Some((trace,children))=batch.leader().and_then(|v|super::reopen::distribute(job,plan,v,trial/plans.len())){
        for v in children {submit_or_finish!(validate(v));}
        adaptive.get_or_insert_with(||serde_json::json!({}))["supply_layouts"]=trace;
    }
    if !rerouted.is_empty() {
        adaptive.get_or_insert_with(||serde_json::json!({}))["routing"]=Value::Array(rerouted);
    }
    timer.record("routing");
    batch.retry_limits(plan, trial / plans.len(), &mut validate);
    timer.record("fallback");
    // A different tap can change a whole collector. Compare complete routes
    // after recording the parent moves so a tie cannot erase their descendants.
    for proposal in super::lines::perimeter_taps(job, plan, trial / plans.len()) {
        submit_or_finish!(attempt(&proposal, plan, 0).and_then(&mut validate));
    }
    timer.record("perimeter_taps");
    if job.update_priority() && job.design.is_empty() && job.floor.is_empty()
        && job.allocation.is_empty() && job.layout_search.is_empty()
        && !job.recycle_overflow && plan.recycle_s.is_empty()
        && plan.fluid_void_s.is_empty() && !job.platform()
        && !crate::catalog::data().heating.contains(&plan.surface)
        && !crate::catalog::data().lightning.contains_key(&plan.surface)
        && parent.is_none()
    {
        let seed = batch.leader().and_then(|v| {
            if v.replay["design"]["shared"] != true || !v.replay["floor"]["variant"].is_number() {
                return None;
            }
            resolve(job,&v.replay).ok()
        });
        if let Some(seed)=seed {
            let offers=job.inserters.scope(||job.quality.build(job.modules,||{
                crate::inserters::supply(plan,||crate::placement::explore::transfers::alternatives(
                    &seed,plan,trial/plans.len()))
            }));
            let mut survey=match offers {
                Ok((jobs,mut trace))=>{
                    let mut attempts=vec![];
                    for cfg in jobs.into_iter().take(2) {
                        let result=attempt(&cfg,plan,0).and_then(&mut validate);
                        let mut row=serde_json::json!({"choices":cfg.design["choices"]});
                        if let Ok(v)=&result{
                            for key in ["machines","arms","splitters","direct","belt_hand_contacts","ups","area"] {
                                row[key]=v.metrics[key].clone();
                            }
                        } else if let Err(e)=&result {row["reason"]=serde_json::json!(e);}
                        attempts.push(row);
                        let done=result.is_ok();
                        submit_or_finish!(result);
                        if done {break}
                    }
                    trace["routed"]=Value::Array(attempts);
                    trace
                }
                Err(e)=>serde_json::json!({"reason":e}),
            };
            if let Some(v)=batch.leader() {survey["selected_work"]=v.metrics["ups"].clone();}
            adaptive.get_or_insert_with(||serde_json::json!({}))["direct_cells"]=survey;
        }
    }
    timer.record("direct_cells");
    // Keep each row layout available to the refinements that depend on
    // its assignment, even if a shared track has a smaller initial area.
    if job.first_route.is_none()
        && job.floor.is_empty()
        && job.design.is_empty()
        && !crate::catalog::data().heating.contains(&plan.surface)
        && crate::solver::assembly::tracks::enabled(job, plan)
    {
        for mode in ["compact", "regular"] {
            let mut cfg = job.clone();
            cfg.floor.insert("shared_tracks".into(), serde_json::json!(mode));
            if let Ok(candidate) = attempt(&cfg, plan, trial / plans.len()) {
                submit_or_finish!(validate(candidate));
            }
        }
    }
    timer.record("shared_tracks");
    let (result, peers, cached) = batch.finish();
    (
        Outcome {
            result,
            next,
            adaptive,
            near_miss,
            peers,
        },
        cached,
    )
}

/// A saturated outlet couples the allocation of intermediate producers to
/// routing and beacon coverage.
fn redispatch(job:&Job,plan:&Plan,parent:&Candidate)->Option<(Job,Value)> {
    if job.joint_search_steps==Some(0) || job.platform() || job.recycle_overflow
        || !job.floor.is_empty() || !job.allocation.is_empty() || !job.design.is_empty()
        || !job.layout_search.is_empty() || parent.replay["design"]["shared"]!=true
        || plan.processes.len()<2 || crate::catalog::data().heating.contains(&plan.surface)
    {return None;}
    let saturated=parent.replay["floor"]["assignment"].is_object() &&
        plan.outputs_s.iter().any(|(item,rate)|{
            let db=crate::catalog::data();
            if db.is_fluid(item){return false;}
            let n=parent.b.ports.iter().filter(|(_,k,out)|*out && k==item).count();
            n>0 && *rate+crate::plan::EPS>=plan.belts.output.rate(db,item)*n as f64
        });
    if !saturated {return None;}
    let mut cfg=resolve(job,&parent.replay).ok()?;
    let previous=cfg.floor.get("rebalance").and_then(Value::as_f64).unwrap_or(0.);
    // A controller that switches recipes also changes the load on each
    // connected branch. Its requested rates are not a fixed dispatch.
    if previous==0. && parent.b.entities.iter().any(|e|e.attrs["control_behavior"]["set_recipe"]==true){
        return None;
    }
    let next=if previous>0.{0.}else{crate::placement::LOAD_ALLOWANCE};
    cfg.floor.insert("rebalance".into(),serde_json::json!(next));
    Some((cfg,serde_json::json!({"previous":previous,"allowance":next,"saturated":saturated})))
}

/// Keep the geometry only while a proposal may inspect it. Scores carry
/// everything the coordinator needs for replay, ranking and verification.
struct Offers<'a> {
    #[cfg(target_arch = "wasm32")]
    plans: &'a [Plan],
    #[cfg(target_arch = "wasm32")]
    preview: Option<u64>,
    job: &'a Job,
    trial: usize,
    candidates: Vec<(Candidate, u64)>,
    incumbent: usize,
    error: Option<String>,
    signatures: std::collections::BTreeSet<u64>,
    peers: Vec<Score>,
}

impl Score {
    pub(super) fn capture(v: &Candidate, fingerprint: u64) -> Answer<Self> {
        let mut metrics = v.metrics.clone();
        if let Some(obj) = metrics.as_object_mut() {
            obj.retain(|_, v| v.is_number() || v.is_boolean());
            obj.insert(
                "balanced".into(),
                serde_json::json!(crate::report::score(&v.metrics, "balanced")?),
            );
        }
        Ok(Self {
            #[cfg(any(target_arch = "wasm32", test))]
            task_id: None,
            trial: v.trial,
            metrics,
            fingerprint,
            placement: super::telemetry::placement(&v.b),
            replay: v.replay.clone(),
        })
    }
}

pub(super) fn placement_key(replay:&Value)->Value{
    let mut key=replay.clone();
    if let Some(floor)=key["floor"].as_object_mut(){floor.remove("pickup_routes");}
    if let Some(options)=key["allocation"].as_object_mut() {
        for name in ["inlet_run","movable_inputs","inventory_contacts"]{
            options.remove(name);
        }
    }
    key
}

impl<'a> Offers<'a> {
    /// Search peers remain eligible after a plateau. All inlet policies of
    /// one placement share a neighborhood and consume a single expansion.
    fn compaction_parent(&self, expanded:&[Value])->Option<(&Value,&Value)>{
        let parents=self.candidates.iter().map(|(v,_)|(&v.replay,&v.metrics))
            .chain(self.peers.iter().map(|v|(&v.replay,&v.metrics)))
            .filter(|(replay,_)| {
                let assignment=&replay["floor"]["assignment"];
                replay["design"]["shared"]==true && (assignment["free"]==true ||
                    (assignment["free"]==false && !self.job.recycle_overflow && self.job.beacons))
                    && assignment["sites"].as_array().is_some_and(|s|!s.is_empty())
                    && (expanded.is_empty() || !expanded.contains(&placement_key(replay)))
            }).collect::<Vec<_>>();
        // A cut grows from the size of the assigned floor. Trimming and
        // beacon placement only determine the final footprint after routing.
        let area_first = self.job.optimize.first().map_or(self.job.objective == "area",
            |v| v == "area" || v.get("area").is_some());
        let mut parents = parents;
        if parents.iter().any(|(r,_)|r["floor"]["assignment"]["free"]==true){
            parents.retain(|(r,_)|r["floor"]["assignment"]["free"]==true);
        }
        if area_first && !expanded.is_empty() {
            let extent=|p:&(&Value,&Value)|{
                let size=&p.0["floor"]["assignment"]["size"];
                size[0].as_u64().zip(size[1].as_u64()).map(|(w,h)|w.saturating_sub(2)*h)
            };
            if let Some(minimum)=parents.iter().filter_map(extent).min(){
                parents.retain(|p|extent(p)==Some(minimum));
            }
        }
        let metrics=parents.iter().map(|p|p.1).collect::<Vec<_>>();
        let chosen=selection::select_parent(self.job,&metrics).ok()??;
        Some(parents[chosen])
    }

    fn new(job: &'a Job, trial: usize, _plans: &'a [Plan]) -> Self {
        Self {
            #[cfg(target_arch = "wasm32")]
            plans: _plans,
            #[cfg(target_arch = "wasm32")]
            preview: None,
            job,
            trial,
            candidates: Vec::new(),
            incumbent: 0,
            error: None,
            signatures: Default::default(),
            peers: Vec::new(),
        }
    }

    fn leader(&self) -> Option<&Candidate> {
        self.candidates.get(self.incumbent).map(|(v, _)| v)
    }

    fn preferred_floor(&self) -> Option<&Candidate> {
        if !selection::needs_peers(self.job) || self.candidates.len() < 2 {
            return None;
        }
        let metrics = self.candidates.iter().map(|(v, _)| &v.metrics).collect::<Vec<_>>();
        let best = selection::select_metrics(self.job, &metrics).ok()??;
        let candidate = &self.candidates[best].0;
        (best != self.incumbent && placement_key(&candidate.replay) != placement_key(&self.leader()?.replay))
            .then_some(candidate)
    }

    /// The final area tolerance applies after shrinking. Within a set of
    /// independent floors start the next assignment from the tightest frame.
    fn growth_seed(&self) -> Option<&Candidate> {
        let selected=self.leader()?;
        if !self.job.optimize.first().is_some_and(|k|k.get("area").is_some())
            || selected.replay["floor"]["assignment"]["free"]!=true {
            return Some(selected);
        }
        self.candidates.iter().map(|(candidate,_)|candidate).filter(|v|
            v.replay["floor"]["assignment"]["free"]==true
            && !selection::supply_deficit(&v.metrics)
            && super::limits::penalty(self.job,&v.metrics).0==0.)
            .min_by_key(|v|(v.metrics["area"].as_u64(),v.metrics["routing_tiles"].as_u64()))
            .or(Some(selected))
    }

    // An admitted near miss must leave the same search branches open
    // as a trial without a target-compliant layout.
    fn target(&self) -> Option<&Candidate> {
        self.leader()
            .filter(|v| super::limits::penalty(self.job, &v.metrics).0 == 0.)
    }

    fn ready(&self) -> bool {
        self.leader().is_some_and(|v| !selection::supply_deficit(&v.metrics))
    }

    fn retry_limits(
        &mut self,
        plan: &Plan,
        round: usize,
        validate: &mut dyn FnMut(Candidate) -> Answer<Candidate>,
    ) {
        let job = self.job;
        // Some floor builders apply the size target before they can route anything.
        // Reopen those placements without changing the production or equipment plan.
        if super::limits::active(job)
            && self
                .leader()
                .is_none_or(|v| super::limits::penalty(job, &v.metrics).0 > 0.)
        {
            let both = job.max_depth.is_some() && job.max_interface.is_some();
            let mut last = None;
            for keep in [Some("max_depth"), Some("max_interface_width"), None] {
                if !both && keep.is_some() {
                    continue;
                }
                crate::progress::stage(match keep {
                    Some("max_depth") => "保留进深上限重新排布",
                    Some(_) => "保留接口宽度重新排布",
                    None => "放宽布局指标重新排布",
                });
                let other = super::limits::fallback(job, plan, round, keep).and_then(&mut *validate);
                if let Err(e) = &other {
                    last = Some(e.clone());
                }
                self.submit(other);
                if self.ready() && (job.effort == Some(crate::plan::Effort::First) || self.target().is_some())
                {
                    break;
                }
            }
            if self.leader().is_none() {
                if let Some(reason) = last {
                    let scope = if both {
                        "已分别保留进深、保留接口边长，再放宽全部布局指标"
                    } else {
                        "已放宽布局指标重试"
                    };
                    self.error = Some(format!("{reason}。{scope}，仍未完成布局"));
                }
            }
        }
    }

    // The coordinator commits trials. A worker can expose a complete
    // incumbent without advancing counters or rerunning its placement.
    #[cfg(target_arch = "wasm32")]
    fn show_leader(&mut self) {
        let (candidate, fingerprint) = &self.candidates[self.incumbent];
        if self.preview == Some(*fingerprint) || self.plans.is_empty()
            || selection::supply_deficit(&candidate.metrics)
        {
            return;
        }
        self.preview = Some(*fingerprint);
        crate::progress::preview(super::Search::describe(self.job, self.plans, candidate, self.trial + 1, 1));
    }

    fn submit(&mut self, offer: Answer<Candidate>) {
        let mut v = match offer {
            Ok(v) => v,
            Err(e) => {
                self.error.get_or_insert(e);
                return;
            }
        };
        v.trial = self.trial;
        let signature = super::telemetry::fingerprint(&v.b);
        if !self.signatures.insert(signature) {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        if v.replay["first_route"].is_null() || self.job.first_route.is_some() {
            crate::progress::candidate(&super::telemetry::row(self.job, &v, signature));
        }
        self.candidates.push((v, signature));
        if self.candidates.len() == 1 {
            #[cfg(target_arch = "wasm32")]
            self.show_leader();
            return;
        }
        let metrics = self
            .candidates
            .iter()
            .map(|(v, _)| &v.metrics)
            .collect::<Vec<_>>();
        match selection::select_parent(self.job, &metrics) {
            Ok(Some(i)) => self.incumbent = i,
            Err(e) => {
                self.candidates.pop();
                self.error.get_or_insert(e);
                return;
            }
            Ok(None) => unreachable!(),
        }
        #[cfg(target_arch = "wasm32")]
        self.show_leader();
        if !selection::needs_peers(self.job) {
            let loser = self.candidates.swap_remove(1 - self.incumbent);
            self.incumbent = 0;
            if !cfg!(target_arch = "wasm32") || super::population::active(self.job) {
                self.keep(loser);
            }
        }
    }

    fn keep(&mut self, (v, signature): (Candidate, u64)) {
        // A null replay denotes the original trial. It cannot identify a
        // secondary geometry unless the builder exports its own witness.
        if v.replay.is_object() {
            if let Ok(s) = Score::capture(&v, signature) {
                self.peers.push(s);
            }
        }
    }

    fn finish(mut self) -> (Answer<Score>, Vec<Score>, Option<Candidate>) {
        if self.candidates.is_empty() {
            return (
                Err(self.error.unwrap_or_else(|| "没有完成的布局候选".into())),
                vec![],
                None,
            );
        }
        let (winner, signature) = self.candidates.remove(self.incumbent);
        for other in std::mem::take(&mut self.candidates) {
            self.keep(other);
        }
        let score = Score::capture(&winner, signature);
        (score, self.peers, Some(winner))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{board::P, search::Search};
    use serde_json::json;

    #[test]
    fn perimeter_preference_survives_worker_score_capture() -> Answer<()> {
        let job = Job::parse(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"objective":"area"}"#)?;
        let mut candidate = attempt(&job, &crate::plan::for_layout(&job)?, 0)?;
        let mut entries = Vec::new();
        for (area, closed) in [(100, false), (120, true)] {
            candidate.metrics["area"] = json!(area);
            candidate.metrics["heat_perimeter"] = json!(closed);
            let item = Score::capture(&candidate, area)?;
            let decoded: Score = serde_json::from_value(serde_json::to_value(item).unwrap()).unwrap();
            assert_eq!(decoded.metrics["heat_perimeter"], closed);
            entries.push(decoded.metrics);
        }
        assert_eq!(selection::select_metrics(&job, &[&entries[0], &entries[1]])?, Some(1));
        Ok(())
    }

    #[test]
    fn a_plateau_expands_distinct_assignments_before_repeating_an_inlet_choice() {
        let job=Job::parse(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"optimize":["area"]}"#).unwrap();
        let base=attempt(&job,&crate::plan::for_layout(&job).unwrap(),0).unwrap().metrics;
        let mut batch=Offers::new(&job, 0, &[]);
        for (id,(x,inlet)) in [(1,0),(1,1),(2,1)].into_iter().enumerate() {
            batch.peers.push(Score{
                task_id:None,trial:0,fingerprint:id as u64,placement:id as u64,
                metrics:base.clone(),
                replay:json!({"design":{"shared":true},"allocation":{"inlet_run":inlet},
                    "floor":{"assignment":{"free":true,"sites":[[0,0,x,0]]}}})
            });
        }
        let mut expanded=vec![];
        for x in [1,2] {
            let (replay,_)=batch.compaction_parent(&expanded).unwrap();
            assert_eq!(replay["floor"]["assignment"]["sites"][0][2],x);
            expanded.push(placement_key(replay));
        }
        assert!(batch.compaction_parent(&expanded).is_none());
    }

    #[test]
    fn pattern_tolerance_can_reopen_a_distinct_floor_for_compaction() {
        let cfg = r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"optimize":[{"area":0.1},"pattern_score"]}"#;
        let job = Job::parse(cfg).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let mut batch = Offers::new(&job, 0, &[]);
        for (area, pattern, x) in [(100, 70, 1), (106, 88, 2), (117, 99, 3)] {
            let mut v = attempt(&job, &plan, 0).unwrap();
            let b = std::mem::take(&mut v.b);
            v.b.append(&b, P(x, 0)).unwrap();
            v.metrics["area"] = json!(area);
            v.metrics["pattern_score"] = json!(pattern);
            v.replay = json!({"floor":{"assignment":{"sites":[[0,0,x,0]]}}});
            batch.submit(Ok(v));
        }
        assert_eq!(batch.leader().unwrap().metrics["area"], 100);
        assert_eq!(batch.preferred_floor().unwrap().metrics["area"], 106);
        batch.candidates[1].0.replay = batch.leader().unwrap().replay.clone();
        batch.candidates[1].0.replay["allocation"] = json!({"movable_inputs":true});
        batch.candidates[0].0.replay["allocation"] = json!({});
        assert!(batch.preferred_floor().is_none());
    }

    #[test]
    fn a_tighter_cutoff_can_promote_a_peer_of_the_same_trial() {
        let cfg = r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"attempts":2,"optimize":[{"area":0.1},"wiring"]}"#;
        let mut run = Search::new(cfg).unwrap();
        let candidate = |job: &Job, plan: &Plan, area: i64, wire: i64| {
            let mut c = attempt(job, plan, 0).unwrap();
            let b = std::mem::take(&mut c.b);
            c.b.append(&b, P(area as i32, 0)).unwrap();
            c.metrics["area"] = json!(area);
            c.metrics["routing_tiles"] = json!(wire);
            c.replay = json!({"floor":{},"design":{},"allocation":{}});
            c
        };
        for (trial, rows) in [vec![(109, 5), (100, 8)], vec![(95, 10)]]
            .into_iter()
            .enumerate()
        {
            let mut batch = Offers::new(&run.job, trial, &run.plans);
            for (a, w) in rows {
                batch.submit(Ok(candidate(&run.job, &run.plans[0], a, w)));
            }
            let (result, peers, v) = batch.finish();
            run.accept(
                trial,
                Outcome {
                    result,
                    peers,
                    next: None,
                    adaptive: None,
                    near_miss: None,
                },
                v,
            );
            let progress = run.progress().unwrap();
            assert_eq!(progress["best_trial"], 0);
            assert_eq!(progress["best_metrics"]["area"], [109, 100][trial]);
        }
        assert_eq!(run.passes.len(), 3);
        assert_ne!(run.cached_signature, run.telemetry.winner.map(|x| x.1));
    }
}

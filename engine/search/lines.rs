//! Generate a second topology without consuming a placement refinement.
//! Both candidates keep the same external constraints and final ranking.
use super::{data, design_plan, resolve, Answer, Candidate, Job, Plan};
use crate::{placement::explore, synthesis};
use serde_json::{json, Value};
pub(super) mod shelves;
pub(super) mod bands;

fn sample(job: &Job, round: usize) -> Option<usize> {
    let style = |key: &str| {
        matches!(
            key,
            "alignment"
                | "pattern_score"
                | "row_score"
                | "machine_run_score"
                | "arm_run_score"
                | "beacon_run_score"
                | "beacon_periodic_links"
                | "beacon_order" | "beacon_periodic_sites"
                | "longest_periodic_run"
                | "balanced"
        )
    };
    if style(&job.objective) && job.optimize.is_empty()
        || job.optimize.iter().any(|v| {
            v.as_str()
                .or_else(|| v.as_object()?.keys().next().map(String::as_str))
                .is_some_and(style)
        })
    {
        Some(round)
    } else {
        (round % 4 == 1).then_some(round / 4)
    }
}

fn coverage(job: &Job, plan: &Plan, trial: usize) -> Answer<f64> {
    let mut graph = synthesis::lower(job, plan, trial)?;
    crate::discharge::stage(&mut graph, job, plan)?;
    let p = crate::placement::layout(job, plan, &mut graph, trial)?;
    Ok(crate::towers::estimated_coverage(
        job, plan, trial, &graph, &p,
    ))
}

fn draw(job: &Job, plan: &Plan, index: usize, base: Option<&Candidate>) -> Answer<Option<Job>> {
    if !plan
        .outputs_s
        .iter()
        .any(|(k, &q)| !data().is_fluid(k) && q > data().belt_rate(k) * 0.5 + crate::plan::EPS)
    {
        return Ok(None);
    }
    let job = &*job.for_surface(&plan.surface);
    let demand = design_plan(job, plan);
    let mut candidate = if let Some(v) = base.filter(|v| {
        v.replay["design"]["shared"] == true
            && v.replay["floor"]["crop"].is_array()
            && [
                "sequence",
                "rotations",
                "compaction",
                "refit",
                "repair",
                "transverse",
            ]
            .iter()
            .all(|k| v.replay["floor"].get(*k).is_none())
    }) {
        resolve(job, &v.replay)?
    } else if explore::large(job, &demand) {
        // Draw a compact floor even if the first topology failed its boundary.
        // Use the sampled geometry with the original objective on the replay.
        let mut proposal = job.clone();
        proposal.objective = "compact".into();
        proposal.optimize.clear();
        let (mut settings, _, _) = explore::draft(&proposal, &demand, index)?;
        // The floor's wire weights also affect site assignment after replay.
        settings.floor.insert("route_focus".into(), json!(true));
        resolve(job, &super::replay_settings(&settings, plan, index, true)?)?
    } else {
        let mut cfg = job.clone();
        cfg.design.insert("shared".into(), json!(true));
        cfg.floor.insert("variant".into(), json!(index));
        cfg
    };
    // The long collector competes with nearby supply groups for beacon pads.
    // Preserve a resolved allocation policy across topology changes.
    candidate
        .allocation
        .entry("regular".into())
        .or_insert(json!(true));
    let trial = super::variant(&candidate, index)?;
    let options = synthesis::line_groups(&candidate, &demand, trial)?;
    if options.is_empty() {
        return Ok(None);
    }
    let existing = candidate
        .design
        .get("choices")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let choices = existing.as_array().ok_or("生产单元设置需要数组")?;
    let mut fallback = None;
    for group in options
        .iter()
        .cycle()
        .skip(index % options.len())
        .take(options.len().min(6))
    {
        candidate.design.insert(
            "choices".into(),
            serde_json::Value::Array(choices.iter().chain(group).cloned().collect()),
        );
        if !job.beacons || !candidate.floor.contains_key("crop") || options.len() == 1 {
            return Ok(Some(candidate));
        }
        let Ok(ratio) = coverage(&candidate, &demand, trial) else {
            continue;
        };
        if ratio >= 1. - crate::plan::EPS {
            return Ok(Some(candidate));
        }
        if fallback.as_ref().is_none_or(|(r, _)| ratio > *r) {
            fallback = Some((ratio, candidate.clone()));
        }
    }
    Ok(fallback.map(|(_, cfg)| cfg))
}

/// A bidirectional box can join machines in a single process. Keep both
/// independent and end-fed layouts until belts, coverage and supply are checked.
pub(super) fn end_fed(job: &Job, plan: &Plan, round: usize) -> Option<Job> {
    if super::default_shared(plan)
        || !job.design.is_empty()
        || !job.floor.is_empty()
        || !job.layout_search.is_empty()
        || job.recycle_overflow
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
        || data().heating.contains(&plan.surface)
    {
        return None;
    }
    let possible = plan.processes.iter().any(|op| {
        op.solid_output().is_some()
            && !data().machines[&op.machine].bidirectional_ports.is_empty()
            && crate::geometry::fluid_sockets(&op.machine, &op.recipe, crate::board::N)
                .is_ok_and(|ports| crate::geometry::opposed_inlet(&ports, None))
    });
    if !possible {
        return None;
    }
    let first = crate::weave::Front::MOST_JOINED;
    let variant = if round == 0 {
        first
    } else if round == first {
        0
    } else {
        round
    };
    let mut cfg = job.clone();
    cfg.design.insert("shared".into(), json!(true));
    cfg.floor.insert("variant".into(), json!(variant));
    Some(cfg)
}

pub(super) fn perimeter_taps<'a>(
    job: &'a Job,
    plan: &'a Plan,
    round: usize,
) -> impl Iterator<Item = Job> + 'a {
    let available = job.floor.is_empty()
        && job.layout_search.is_empty()
        && !job.recycle_overflow
        && plan.recycle_s.is_empty()
        && plan.fluid_void_s.is_empty()
        && job.design.iter().all(|(k, v)| k == "shared" && v == false);
    let phase = (job.seed as usize).wrapping_add(round);
    available.then_some(plan).into_iter().flat_map(move |p| {
        crate::cell::tap_choices(p, phase).map(move |(index, code)| {
            let mut proposal = job.clone();
            proposal.design.insert("shared".into(), json!(false));
            proposal.floor.insert("variant".into(), json!(round));
            proposal.floor.insert(
                "perimeter_taps".into(),
                json!([p.processes[index].recipe, code]),
            );
            proposal
        })
    })
}

pub(super) fn proposal(
    job: &Job,
    plan: &Plan,
    round: usize,
    base: Option<&Candidate>,
) -> Option<Job> {
    // A full output can require a different collector before a feasible
    // floor exists. Ranking preferences only schedule optional refinements.
    let bounded = job.max_depth.is_some() || job.max_interface.is_some();
    let index = sample(job, round).or_else(|| (bounded && base.is_none()).then_some(round))?;
    if !job.design.is_empty()
        || !job.floor.is_empty()
        || !job.allocation.is_empty()
        || !job.layout_search.is_empty()
        || job.discharge == "straight"
        || job.platform()
        || job.recycle_overflow
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
        || data().heating.contains(&plan.surface)
    {
        return None;
    }
    job.inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::supply(plan, || draw(job, plan, index, base))
            })
        })
        .ok()
        .flatten()
}

pub(super) fn share(job: &Job, plan: &Plan, base: &Candidate) -> Option<Job> {
    if !job.beacons
        || !job.design.is_empty()
        || !job.floor.is_empty()
        || !job.allocation.is_empty()
        || !job.layout_search.is_empty()
        || job.platform()
        || job.recycle_overflow
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
        || data().heating.contains(&plan.surface)
        || base.metrics["double_beacon_span"]
            .as_u64()
            .unwrap_or_default()
            == 0
        || base.replay["design"]["shared"] != true
    {
        return None;
    }
    let proposal = resolve(job, &base.replay).ok()?;
    if !proposal.floor.contains_key("crop")
        || ["regions", "refit", "transverse"]
            .iter()
            .any(|k| proposal.floor.contains_key(*k))
    {
        return None;
    }
    let trial = super::variant(&proposal, 0).ok()?;
    let p = &*proposal.for_surface(&plan.surface);
    job.inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::supply(plan, || {
                    crate::placement::sharing::proposal(p, &design_plan(p, plan), trial, &base.b)
                })
            })
        })
        .ok()
        .flatten()
}

/// A merge must release at least as much beacon footprint as the extra
/// material handling it installs. The final ranking still uses the job.
pub(super) fn reclaims(before: &Value, after: &Value) -> bool {
    let occupied = |m: &Value| Some(m["logistics_tiles"].as_u64()? + 9 * m["beacons"].as_u64()?);
    matches!((occupied(before),occupied(after)),(Some(a),Some(b))if b<=a)
        && matches!((before["double_beacon_span"].as_u64(),after["double_beacon_span"].as_u64()),(Some(a),Some(b))if b<a)
}

pub(super) fn density(job: &Job, plan: &Plan, replay: &Value, round: usize) -> Vec<Job> {
    if !(job.machine_density() || job.vary_rows())
        || job.beacons
        || job.platform()
        || !job.design.is_empty()
        || !job.floor.is_empty()
        || !job.allocation.is_empty()
        || !job.layout_search.is_empty()
        || !plan.recycle_s.is_empty()
        || data().heating.contains(&plan.surface)
        || replay["design"]["shared"] != true
    {
        return Vec::new();
    }
    let Ok(mut cfg) = resolve(job, replay) else {
        return Vec::new();
    };
    if !cfg.floor.contains_key("crop")
        || cfg.floor.contains_key("regions")
        || cfg.floor.contains_key("transverse")
    {
        return Vec::new();
    }
    let Ok(trial) = super::variant(&cfg, 0) else {
        return Vec::new();
    };
    let seed = job.seed.wrapping_add(round as u32);
    if job.vary_rows() {
        cfg.design.insert("dense".into(),json!(true));
    }
    if cfg.floor.contains_key("refit") {
        return crate::placement::density::proposals(&cfg, plan, trial, seed);
    }
    // An exported intermediate and the consumers behind its split need
    // headroom to replenish independent buffers between withdrawals.
    if !plan
        .processes
        .iter()
        .any(|op| op.inputs.keys().any(|k| plan.outputs_s.contains_key(k)))
    {
        cfg.design.insert("reserve".into(), json!(0.));
    }
    cfg.design.insert("return_lanes".into(), json!(0));
    crate::placement::density::proposals(&cfg, plan, trial, seed)
}

pub(super) fn collectors(job: &Job, plan: &Plan, base: &Candidate) -> Vec<Job> {
    if job.design.contains_key("return_lanes")
        || base.replay["design"].get("return_lanes").is_some()
        || base.replay["design"]["shared"] != true
        || synthesis::returns::filters(job).next().is_none()
        || job.platform()
        || !plan.recycle_s.is_empty()
        || data().heating.contains(&plan.surface)
    {
        return vec![];
    }
    let Ok(proposal) = resolve(job, &base.replay) else {
        return vec![];
    };
    let Ok(trial) = super::variant(&proposal, 0) else {
        return vec![];
    };
    let p = &*proposal.for_surface(&plan.surface);
    job.inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::supply(plan, || {
                    let demand = design_plan(p, plan);
                    let graph = synthesis::lower(p, &demand, trial)?;
                    Ok(synthesis::returns::filters(job)
                        .flat_map(|filter| {
                            synthesis::returns::alternatives(&graph, &demand, filter)
                        })
                        .map(|changes| {
                            let mut other = proposal.clone();
                            other.design.insert("return_lanes".into(), changes);
                            other
                        })
                        .collect())
                })
            })
        })
        .unwrap_or_default()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Search;

    #[test]
    fn a_shared_strip_cannot_spend_more_cells_on_its_feeds_than_it_releases() {
        let metrics = |b, n, l| json!({"beacons":b,"double_beacon_span":n,"logistics_tiles":l});
        let before = metrics(14, 12, 80);
        assert!(reclaims(&before, &metrics(10, 0, 116)));
        assert!(!reclaims(&before, &metrics(10, 0, 117)));
        assert!(!reclaims(&before, &metrics(9, 12, 75)));
    }

    fn order(rate: u32) -> Value {
        json!({"per_min":{"logistic-science-pack":rate},"raw":["inserter","transport-belt"],
               "objective":"alignment","attempts":1,"seed":0})
    }

    #[test]
    fn an_unsatisfied_size_bound_admits_full_output_alternatives_for_area() {
        let mut config = order(14400);
        config["objective"] = json!("area");
        config["constraints"] = json!({"max_depth": 120});
        let job = Job::parse(&config.to_string()).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let sibling = proposal(&job, &plan, 0, None).unwrap();
        assert!(sibling.design["choices"].as_array().unwrap()
            .iter().any(|v| v[1] == "duplex" && v[2] == true));
        assert_eq!(sibling.max_depth, job.max_depth);
    }

    #[test]
    fn a_full_output_row_is_selected_and_replays_from_its_resolved_settings() {
        let mut config = order(14400);
        let solve = |config: &Value| {
            let mut search = Search::new(&config.to_string()).unwrap();
            search.step();
            serde_json::from_str::<Value>(&search.finish().unwrap()).unwrap()
        };
        let result = solve(&config);
        let replay = &result["search"]["replay"];
        assert_eq!(replay["allocation"]["regular"], true);
        assert_eq!(
            replay["design"]["choices"],
            json!([["logistic-science-pack", "duplex", true]])
        );
        assert_eq!(result["metrics"]["splitters"], 0);
        config
            .as_object_mut()
            .unwrap()
            .extend(replay.as_object().unwrap().clone());
        let copy = solve(&config);
        assert!(copy["blueprint"] == result["blueprint"]);
    }

    #[test]
    fn one_process_can_feed_an_entire_row_through_connected_boxes() {
        let mut cfg = json!({
            "surface":"fulgora","per_min":{"superconductor":1200},
            "raw":["holmium-plate","copper-plate","plastic-bar","light-oil"],
            "quality":{"machines":"normal","modules":"normal","beacons":"normal","inserters":"normal"},
            "objective":"area","attempts":1,"seed":3
        });
        let solve = |cfg: &Value| {
            let mut search = Search::new(&cfg.to_string()).unwrap();
            search.step();
            serde_json::from_str::<Value>(&search.finish().unwrap()).unwrap()
        };
        let layout = solve(&cfg);
        let replay = &layout["search"]["replay"];
        assert_eq!(replay["design"]["shared"], true);
        let ports = layout["layout"]["fluid_ports"].as_array().unwrap();
        let boxes = layout["layout"]["fluid_boxes"].as_array().unwrap();
        assert!(boxes.len() > 1);
        let joined = ports
            .iter()
            .filter(|a| {
                a[2] == 4
                    && ports.iter().any(|b| {
                        b[2] == 12
                            && a[1] == b[1]
                            && a[3] == b[3]
                            && a[0].as_f64().unwrap() == b[0].as_f64().unwrap() + 1.
                    })
            })
            .count();
        assert_eq!(joined + 1, boxes.len());
        cfg.as_object_mut()
            .unwrap()
            .extend(replay.as_object().unwrap().clone());
        assert_eq!(solve(&cfg)["blueprint"], layout["blueprint"]);
    }

    #[test]
    fn end_fed_proposals_respect_box_directions_and_resolved_topologies() {
        let available = |cfg: &Value| {
            let job = Job::parse(&cfg.to_string()).unwrap();
            let plan = crate::plan::for_layout(&job).unwrap();
            end_fed(&job, &plan, 0).is_some()
        };
        let mut cfg = json!({
            "per_min":{"processing-unit":1200},
            "raw":["electronic-circuit","advanced-circuit","sulfuric-acid"]
        });
        assert!(available(&cfg));
        cfg["design"] = json!({"shared":false});
        assert!(!available(&cfg));
        cfg["design"] = json!({});
        cfg["floor"] = json!({"variant":0});
        assert!(!available(&cfg));
        assert!(!available(&json!({
            "per_min":{"carbon":1200},"raw":["coal","sulfuric-acid"],
            "buildings":{"carbon":"chemical-plant"}
        })));
    }

    #[test]
    fn respect_one_lane_straight_discharge_and_resolved_geometry() {
        let mut config = order(7200);
        let available = |config: &Value| {
            let job = Job::parse(&config.to_string()).unwrap();
            let plan = crate::plan::for_layout(&job).unwrap();
            proposal(&job, &plan, 0, None).is_some()
        };
        config["utilization"] = json!(1.);
        assert!(!available(&config));
        let mut config = order(14400);
        assert!(available(&config));
        config["discharge"] = json!("straight");
        assert!(!available(&config));
        config = order(14400);
        config["design"] = json!({"shared":true});
        assert!(!available(&config));
        config = order(14400);
        config["constraints"] = json!({"max_depth":30});
        assert!(!available(&config));
    }
}

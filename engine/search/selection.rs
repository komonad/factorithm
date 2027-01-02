//! Ranking is a query over a population. Tolerances and dominance are
//! evaluated against the entire eligible set before applying the next key.
use super::{limits, plan, report, Answer, Job, Value};

pub(super) fn needs_peers(job: &Job) -> bool {
    let dependent = |key: &str| matches!(key, "occupancy" | "used_fraction" | "non_routing_occupancy" | "manhattan_hull");
    dependent(&job.objective)
        || job
            .optimize
            .iter()
            .any(|k| k.as_str().is_none_or(dependent))
}

pub(super) fn ranking(job: &Job) -> Answer<Vec<(&str, f64)>> {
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
        if job.objective == "inputs" && job.recycle_overflow {
            keys.push(("balanced", 0.));
        }
        if job.objective == "ups" {
            keys.extend([("ups_entities", 0.), ("splitters", 0.), ("belt_tiles", 0.)]);
        }
        if matches!(
            job.objective.as_str(),
            "manhattan_hull" | "non_routing_occupancy"
        ) {
            if job.objective == "non_routing_occupancy" {
                keys.push(("manhattan_hull", 0.));
            } else {
                keys.push(("non_routing_occupancy", 0.));
            }
            keys.extend([("area", 0.), ("wiring", 0.), ("alignment", 0.)]);
        }
        if job.objective == "area" {
            keys.push(("saturated_feeds", 0.));
            if !job.sinks.is_empty() {
                keys.extend([("receiver_gap_tiles",0.),("edge_recess_tiles",0.),
                    ("detached_site_tiles",0.),("production_gap",0.),("row_mismatch_tiles",0.),
                    ("beacon_disorder",0.),("open_area_3",0.)]);
            }
            if job.recycle_overflow {
                keys.extend([("equipment_gaps", 0.), ("belt_backtrack", 0.), ("wiring", 0.)]);
            } else {
                keys.push(("route_shape", 0.));
            }
            keys.push(("poles", 0.));
        }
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
        ("unpaired_chutes", 0.),
        ("beacon_irregularity", 0.),
    ]);
    Ok(keys)
}

fn conflicts(m:&Value) -> bool {
    ["lane_collisions","foreign_contacts"].into_iter().any(|key|m[key].as_u64().unwrap_or(0)>0)
}

pub(crate) fn heat_ready(m: &Value) -> bool {
    m["unreached_heaters"].as_u64().unwrap_or_default() == 0
        && m["ignition_energy_ratio"].as_f64().unwrap_or_default() <= 1. + plan::EPS
}

pub(super) fn supply_deficit(m: &Value) -> bool {
    conflicts(m) || m["connected_supply"]
        .as_f64()
        .is_some_and(|n| n < 1. - plan::EPS)
}

// Apply the same tolerances and Pareto filter to alternatives within a trial.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage { Provisional, Final }

pub(crate) fn select_metrics(job: &Job, metrics: &[&Value]) -> Answer<Option<usize>> {
    select(job, metrics, Stage::Final)
}

pub(super) fn select_parent(job:&Job,metrics:&[&Value])->Answer<Option<usize>>{
    select(job,metrics,Stage::Provisional)
}

pub(super) fn select_draft(job:&Job,metrics:&[&Value])->Answer<Option<usize>>{
    select(job,metrics,Stage::Provisional)
}

fn select(job: &Job, metrics: &[&Value], stage:Stage) -> Answer<Option<usize>> {
    if metrics.is_empty() {
        return Ok(None);
    }
    let mut eligible: Vec<usize> = (0..metrics.len()).collect();
    // A disconnected surplus cannot serve another lane. Keep a deficient
    // candidate available for finite-window validation if no stronger
    // candidate survives or the stronger one misses in the game.
    if eligible.iter().any(|&i| !conflicts(metrics[i])) {
        eligible.retain(|&i| !conflicts(metrics[i]));
    }
    if (job.placement == plan::PlacementMode::Adaptive
        || eligible.iter().all(|&i|metrics[i]["connected_supply"].is_number()))
        && eligible.iter().any(|&i| !supply_deficit(metrics[i]))
    {
        eligible.retain(|&i| !supply_deficit(metrics[i]));
    }
    if eligible
        .iter()
        .any(|&i| metrics[i]["unreached_heaters"] == 0)
    {
        eligible.retain(|&i| metrics[i]["unreached_heaters"].as_u64().unwrap_or_default() == 0);
    }
    if eligible
        .iter()
        .all(|&i| metrics[i]["ignition_energy_ratio"].is_number())
    {
        let short = |i: usize| {
            metrics[i]["ignition_energy_ratio"]
                .as_f64()
                .unwrap_or_default()
                <= 1. + plan::EPS
        };
        if eligible.iter().any(|&i| short(i)) {
            eligible.retain(|&i| short(i));
        }
    }
    // Intermediate plates have no exterior crossings yet. Their heat
    // radius can change when the two service edges are closed.
    if let Some(target) = job.warmup.as_u64().filter(|&n| {
        n > 0
            && (stage == Stage::Final
                || eligible.iter().all(|&i| metrics[i]["heat_perimeter"] == true))
    }) {
        // Keep overlapping charge estimates for the geometric comparison.
        let estimates = |i: usize| crate::heat::self_fueled::warmup(metrics[i]);
        if eligible.iter().all(|&i| estimates(i).is_some()) {
            let threshold = eligible
                .iter()
                .filter_map(|&i| estimates(i).map(|(_, charge)| charge))
                .min()
                .unwrap()
                .max(target);
            eligible.retain(|&i| estimates(i).is_some_and(|(nominal, _)| nominal <= threshold));
        }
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
    if !job.constraints.contains_key("heat_network")
        && eligible
            .iter()
            .any(|&i| metrics[i]["heat_perimeter"] == true)
    {
        eligible.retain(|&i| metrics[i]["heat_perimeter"] != false);
    }
    if stage==Stage::Final && job.optimize.is_empty()
        && eligible.iter().all(|&i|metrics[i]["fuel_load_excess"].is_number())
        && eligible.iter().any(|&i|metrics[i]["fuel_load_excess"].as_f64().unwrap()<=plan::EPS)
    {
        eligible.retain(|&i|metrics[i]["fuel_load_excess"].as_f64().unwrap()<=plan::EPS);
    }
    let mut keys = ranking(job)?;
    // Geometry is still mutable during expansion. Apply the area allowance
    // against the complete population before ranking repeated patterns.
    if stage==Stage::Provisional && keys.first().is_some_and(|&(k,_)| k=="area")
        && keys.iter().any(|&(k,_)|k=="pattern_score") {
        keys[0].1=0.;
    }
    for (name, tol) in keys {
        if eligible.len() == 1 && job.optimize.is_empty() {
            break;
        }
        if matches!(name, "occupancy" | "used_fraction" | "non_routing_occupancy") {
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn final_warmup_budget_applies_to_open_and_closed_heat_networks() -> Answer<()> {
        let mut job = Job::parse(r#"{"per_min":{"iron-gear-wheel":120},"objective":"area"}"#)?;
        job.warmup = json!(300);
        for framed in [false, true] {
            let slow = json!({"heat_perimeter":framed,"estimated_startup_s":310,"area":100});
            let mut fast = json!({"heat_perimeter":framed,"estimated_startup_s":250,"area":120});
            assert_eq!(select_metrics(&job, &[&slow, &fast])?, Some(1));
            assert_eq!(select_metrics(&job, &[&slow])?, Some(0));
            assert_eq!(select_parent(&job, &[&slow, &fast])?, Some(usize::from(framed)));
            fast["grid_charge_s"] = json!(320);
            assert_eq!(select_metrics(&job, &[&slow, &fast])?, Some(0));
        }
        Ok(())
    }

    #[test]
    fn spatial_shortfalls_compete_with_area_only_in_combined_objectives() -> Answer<()> {
        let mut job = Job::parse(r#"{"per_min":{"iron-gear-wheel":120}}"#)?;
        for key in ["edge_recess_tiles", "detached_site_tiles", "row_mismatch_tiles"] {
            let mut a = json!({"area":400,"width":20,"height":20,"cohesion_cost":435});
            let b = json!({"area":420,"width":21,"height":20,"cohesion_cost":420});
            a[key] = json!(35);
            for (objective, winner) in [("balanced", 1), ("cohesion_cost", 1), ("area", 0)] {
                job.objective = objective.into();
                assert_eq!(select_metrics(&job, &[&a, &b])?, Some(winner), "{key} {objective}");
                assert_eq!(select_parent(&job, &[&a, &b])?, Some(winner));
            }
        }
        Ok(())
    }

    #[test]
    fn interface_travel_competes_with_the_complete_floor() -> Answer<()> {
        let job=Job::parse(r#"{"per_min":{"iron-gear-wheel":120},"objective":"balanced"}"#)?;
        let split=json!({"area":3000,"width":60,"height":50,"input_breaks":1,"input_gather_length":40});
        let joined=json!({"area":3000,"width":60,"height":50,"input_breaks":0,"input_gather_length":0});
        let strip=json!({"area":4000,"width":20,"height":200,"input_breaks":0,"input_gather_length":0});
        assert_eq!(select_metrics(&job,&[&split,&joined])?,Some(1));
        assert_eq!(select_metrics(&job,&[&split,&strip])?,Some(0));
        Ok(())
    }

    #[test]
    fn periodic_objectives_prefer_complete_repetitions() ->Answer<()> {
        for key in ["beacon_order","beacon_periodic_links","beacon_periodic_sites","longest_periodic_run"] {
            let job=Job::parse(&json!({"per_min":{"iron-gear-wheel":120},"objective":key}).to_string())?;
            assert_eq!(select_metrics(&job,&[&json!({(key):4}),&json!({(key):8})])?,Some(1));
        }
        Ok(())
    }

    #[test]
    fn wire_directions_only_rank_when_requested() {
        let mut job=Job::parse(r#"{"per_min":{"iron-gear-wheel":120},"objective":"area"}"#).unwrap();
        let plan=plan::for_layout(&job).unwrap();
        let mut first=super::super::attempt(&job,&plan,0).unwrap().metrics;
        first["diagonal_wires"]=json!(3);
        first["alignment"]=json!(8.);
        let mut second=first.clone();
        second["diagonal_wires"]=json!(0);
        second["alignment"]=json!(7.);
        let values=[&first,&second];
        assert_eq!(select_draft(&job,&values).unwrap(),Some(0));
        assert_eq!(select_metrics(&job,&values).unwrap(),Some(0));
        job.optimize=vec![json!("area"),json!("diagonal_wires")];
        assert_eq!(select_draft(&job,&values).unwrap(),Some(1));
        assert_eq!(select_metrics(&job,&values).unwrap(),Some(1));

        job.placement=plan::PlacementMode::Adaptive;
        let mut wider=second.clone();
        wider["area"]=json!(first["area"].as_u64().unwrap()+1);
        let alternatives=[&first,&wider];
        assert_eq!(select_metrics(&job,&alternatives).unwrap(),Some(0));
        job.optimize.clear();
        assert_eq!(select_metrics(&job,&alternatives).unwrap(),Some(0));
        assert_eq!(select_draft(&job,&alternatives).unwrap(),Some(0));
        assert_eq!(select_parent(&job,&alternatives).unwrap(),Some(0));
        job.power.insert("alignment".into(),json!("adaptive"));
        assert_eq!(select_metrics(&job,&alternatives).unwrap(),Some(0));
    }
}

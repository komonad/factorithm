//! Ranking is a query over a population. Tolerances and dominance are
//! evaluated against the entire eligible set before applying the next key.
use super::{limits, plan, report, Answer, Job, Value};

pub(super) fn needs_peers(job: &Job) -> bool {
    let dependent = |key: &str| matches!(key, "occupancy" | "used_fraction");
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

pub(super) fn supply_deficit(m: &Value) -> bool {
    m["connected_supply"]
        .as_f64()
        .is_some_and(|n| n < 1. - plan::EPS)
}

// Apply the same tolerances and Pareto filter to alternatives within a trial.
pub(super) fn select_metrics(job: &Job, metrics: &[&Value]) -> Answer<Option<usize>> {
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

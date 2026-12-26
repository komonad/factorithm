//! Keep layout targets separate from the conditions that make a factory operable.
use super::{attempt, report, Answer, Candidate, Job, Plan};
use serde_json::{json, Value};

fn bounds(job: &Job) -> impl Iterator<Item = (&str, f64)> {
    let legacy = [
        ("max_interface_width", job.max_interface.map(f64::from)),
        ("max_depth", job.max_depth.map(f64::from)),
        ("max_entities", job.max_entities.map(|n| n as f64)),
        ("max_arms", job.max_arms.map(|n| n as f64)),
        ("max_cost", job.max_cost),
    ];
    job.constraints
        .iter()
        .filter_map(move |(k, v)| {
            let limit = v.as_f64()?;
            if legacy.iter().any(|(name, n)| k == name && n.is_some()) {
                return None;
            }
            Some((k.as_str(), limit))
        })
        .chain(legacy.into_iter().filter_map(|(k, v)| {
            let cap = v?;
            Some((
                k,
                job.constraints
                    .get(k)
                    .and_then(Value::as_f64)
                    .map_or(cap, |n| n.min(cap)),
            ))
        }))
}

fn misses<'a>(job: &'a Job, metrics: &'a Value) -> impl Iterator<Item = (&'a str, f64, f64, f64)> {
    bounds(job).filter_map(|(key, limit)| {
        let (op, k) = key.split_once('_')?;
        let got = metrics[report::column(k)].as_f64()?;
        let delta = if op == "max" {
            got - limit
        } else {
            limit - got
        };
        (delta > 0.).then_some((key, limit, got, delta))
    })
}

// Minimize the worst proportional deviation first, then the total.
// Zero caps are measured in single units, never divided by zero.
pub(super) fn penalty(job: &Job, metrics: &Value) -> (f64, f64) {
    if !job.best_effort {
        return (0., 0.);
    }
    misses(job, metrics).fold((0., 0.), |(worst, total), (_, cap, _, delta)| {
        let d = delta / if cap > 0. { cap } else { 1. };
        (worst.max(d), total + d)
    })
}

pub(super) fn annotate(job: &Job, result: &mut Value) {
    if !job.best_effort {
        return;
    }
    let violations = misses(job, &result["metrics"])
        .map(|(key, limit, actual, delta)| {
            json!({"key":key, "limit":limit, "actual":actual, "delta":delta})
        })
        .collect::<Vec<_>>();
    if !violations.is_empty() {
        result["search"]["violations"] = Value::Array(violations);
    }
}

pub(super) fn active(job: &Job) -> bool {
    job.best_effort && bounds(job).next().is_some()
}

pub(super) fn unrestricted(job: &Job, plan: &Plan, round: usize) -> Answer<Candidate> {
    let mut free = job.clone();
    free.max_depth = None;
    free.max_interface = None;
    free.max_entities = None;
    free.max_arms = None;
    free.max_cost = None;
    free.constraints.retain(|_, v| !v.is_number());
    let mut v = attempt(&free, plan, round)?;
    v.check(job, plan)?;
    // Replay the complete free trial, including any internally selected variant.
    v.replay = json!({"unrestricted_trial":round});
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_effort_preserves_targets_and_reports_all_violations() {
        let mut job: Value =
            serde_json::from_str(include_str!("../../examples/green-circuits.json")).unwrap();
        job["attempts"] = json!(3);
        job["constraints"] =
            json!({"max_depth":2,"max_interface_width":2,"max_area":1,"min_machine_occupancy":1.0});
        assert!(crate::generate(&job.to_string()).is_err());
        job["best_effort"] = json!(true);
        let serial = crate::generate(&job.to_string()).unwrap();
        let result: Value = serde_json::from_str(&serial).unwrap();
        assert_eq!(result["search"]["violations"].as_array().unwrap().len(), 4);
        assert!(result["blueprint"].as_str().unwrap().starts_with('0'));
        assert_eq!(result["verified"], false);
        assert_eq!(
            result["outputs_s"]["electronic-circuit"].as_f64().unwrap(),
            job["per_min"]["electronic-circuit"].as_f64().unwrap() / 60.
        );
        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(
            serial,
            crate::generate_parallel(&job.to_string(), 3).unwrap()
        );
        job["input_limits_s"] = json!({"iron-plate":0.001});
        assert!(crate::generate(&job.to_string()).is_err());
    }

    #[test]
    fn feasible_before_close_before_objective() {
        let job = Job::parse(
            r#"{"spm":60,"best_effort":true,"constraints":{"max_depth":20,"max_splitters":0}}"#,
        )
        .unwrap();
        let sample = |depth, area, splitters| {
            let mut m = json!({});
            for (name, _) in super::super::ranking(&job).unwrap() {
                m[report::column(name)] = json!(0);
            }
            m["depth"] = json!(depth);
            m["area"] = json!(area);
            m["splitters"] = json!(splitters);
            m
        };
        let valid = sample(20, 800, 0);
        let close = sample(21, 600, 0);
        let far = sample(18, 500, 1);
        assert_eq!(
            super::super::select_metrics(&job, &[&far, &close, &valid]).unwrap(),
            Some(2)
        );
        assert_eq!(
            super::super::select_metrics(&job, &[&far, &close]).unwrap(),
            Some(1)
        );
        assert_eq!(penalty(&job, &valid), (0., 0.));
    }
}

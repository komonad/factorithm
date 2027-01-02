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
    bounds(job)
        .filter_map(|(key, limit)| {
            let (op, k) = key.split_once('_')?;
            let got = metrics[report::column(k)].as_f64()?;
            let delta = if op == "max" {
                got - limit
            } else {
                limit - got
            };
            (delta > 0.).then_some((key, limit, got, delta))
        })
        .chain(input_target(job, metrics))
}

fn minimum_inlets(job: &Job) -> bool {
    job.constraints
        .get("minimum_input_belts")
        .is_some_and(|v| v == true)
}

fn input_target(job: &Job, metrics: &Value) -> Option<(&'static str, f64, f64, f64)> {
    if !minimum_inlets(job) {
        return None;
    }
    let expected = metrics["input_belt_minimum"].as_f64()?;
    let actual = metrics["input_belts"].as_f64()?;
    (actual > expected).then_some(("minimum_input_belts", expected, actual, actual - expected))
}

// Minimize the worst proportional deviation first, then the total.
// Zero caps are measured in single units, never divided by zero.
pub(super) fn penalty(job: &Job, metrics: &Value) -> (f64, f64) {
    if !job.best_effort {
        return (0., 0.);
    }
    deviation(job, metrics)
}

fn deviation(job: &Job, metrics: &Value) -> (f64, f64) {
    misses(job, metrics).fold((0., 0.), |(worst, total), (_, cap, _, delta)| {
        let d = delta / if cap > 0. { cap } else { 1. };
        (worst.max(d), total + d)
    })
}

/// Compare preliminary envelopes before paying for a full routing pass.
pub(crate) fn span_rank(job: &Job, size: crate::board::P) -> (f64, f64, i32) {
    let metrics = json!({"depth":size.0,"width":size.0,"height":size.1,
        "interface_width":size.1,"area":size.area()});
    let (worst, total) = deviation(job, &metrics);
    (worst, total, size.area())
}

pub(super) fn violations(job: &Job, metrics: &Value) -> Vec<Value> {
    if !job.best_effort {
        return Vec::new();
    }
    misses(job, metrics)
        .map(|(key, limit, actual, delta)| {
            json!({"key":key, "limit":limit, "actual":actual, "delta":delta})
        })
        .collect()
}

pub(super) fn annotate(job: &Job, result: &mut Value) {
    let violations = violations(job, &result["metrics"]);
    if !violations.is_empty() {
        result["search"]["violations"] = Value::Array(violations);
    }
}

pub(super) fn active(job: &Job) -> bool {
    job.best_effort && (minimum_inlets(job) || bounds(job).next().is_some())
}

/// A two-dimensional target admits two distinct one-dimensional searches.
/// Identify the retained bound in the witness so replay only rebuilds the winner.
pub(super) fn fallback(
    job: &Job,
    plan: &Plan,
    round: usize,
    keep: Option<&str>,
) -> Answer<Candidate> {
    let free = relaxed(job, keep);
    let mut v = attempt(&free, plan, round)?;
    v.replay = json!({"unrestricted_trial":round});
    if let Some(key) = keep {
        v.replay["retained_bound"] = json!(key);
    }
    Ok(v)
}

pub(super) fn relaxed(job: &Job, keep: Option<&str>) -> Job {
    let mut free = job.clone();
    if keep != Some("max_depth") {
        free.max_depth = None;
    }
    if keep != Some("max_interface_width") {
        free.max_interface = None;
    }
    free.max_entities = None;
    free.max_arms = None;
    free.max_cost = None;
    free.constraints
        .retain(|k, v| Some(k.as_str()) == keep || (!v.is_number() && k != "minimum_input_belts"));
    free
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
        job["best_effort"] = json!(false);
        assert!(crate::generate(&job.to_string()).is_err());
        job.as_object_mut().unwrap().remove("best_effort");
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
    fn excessive_supply_and_layout_limits_are_distinct() {
        let mut cfg = json!({
            "per_min":{"iron-gear-wheel":120.},
            "raw":["iron-plate"],
            "attempts":1,
            "constraints":{"max_input_belts":0,"max_arms":0}
        });
        let value: Value =
            serde_json::from_str(&crate::generate(&cfg.to_string()).unwrap()).unwrap();
        let misses = value["search"]["violations"].as_array().unwrap();
        assert_eq!(misses.len(), 2);
        assert!(misses
            .iter()
            .any(|v| v["key"] == "max_input_belts" && v["delta"].as_f64().unwrap() >= 1.));
        assert_eq!(value["outputs_s"]["iron-gear-wheel"], 2.);
        cfg["best_effort"] = json!(false);
        assert!(crate::generate(&cfg.to_string()).is_err());
    }

    #[test]
    fn minimum_ports_count_toward_the_relaxed_target() {
        let job = Job::parse(r#"{"constraints":{"minimum_input_belts":true}}"#).unwrap();
        let mut v = json!({"metrics":{"input_belts":4,"input_belt_minimum":3},"search":{}});
        annotate(&job, &mut v);
        assert_eq!(v["search"]["violations"][0]["key"], "minimum_input_belts");
        assert_eq!(v["search"]["violations"][0]["delta"], 1.);
        assert_eq!(penalty(&job, &v["metrics"]), (1. / 3., 1. / 3.));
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

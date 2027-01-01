//! The discrete speed at the next coverage level determines the reserve
//! worth testing. The committed load is measured again after routing.
use super::{plan, Candidate, Job, Plan, Value};
use serde_json::json;

pub(super) fn coverage_step(job: &Job, plan: &Plan) -> f64 {
    if !job.beacons || job.towers == 0 {
        return 0.;
    }
    let k = job.towers;
    let step = plan
        .processes
        .iter()
        .filter(|op| op.beacons)
        .map(|op| op.capacity(k) / op.capacity(k - 1) - 1.)
        .fold(0., f64::max);
    // The allocation solver accepts a relative load margin up to one half.
    step.min(0.5)
}

// A floor running at fraction u of capacity needs max(1, u * (1+s))
// copies to retain headroom s. Charge only the extra floor area.
fn reserve_area(area: f64, factor: f64) -> f64 {
    area * (factor - 1.).max(0.)
}

pub(super) fn rate(candidate: &mut Candidate, job: &Job, plan: &Plan) {
    let step = coverage_step(job, plan);
    if step <= plan::EPS {
        return;
    }
    let mut target = 1.;
    let mut critical = None;
    for demand in candidate.loads.as_array().into_iter().flatten() {
        let Some(op) = plan
            .processes
            .iter()
            .find(|op| op.beacons && demand["recipe"] == op.recipe)
        else {
            continue;
        };
        let utilization = demand["fraction"].as_f64().unwrap_or(0.);
        let factor = utilization * (1. + step);
        if factor > target {
            target = factor;
            critical = Some(&op.recipe);
        }
    }
    let m = &mut candidate.metrics;
    let area = m["area"].as_f64().unwrap_or_default();
    m["coverage_step"] = json!(step);
    m["reserve_cost"] = json!(reserve_area(area, target));
    m["reserve_bottleneck"] = json!(critical);
    m["balanced_terms"]["reserve"] = m["reserve_cost"].clone();
}

pub(super) fn provision(base: &Job, plan: &Plan, replay: &Value, metrics: &Value) -> Option<Job> {
    if base.allocation.contains_key("margin")
        || !base.floor.is_empty()
        || base.joint_search_steps == Some(0)
        || !base.beacons
        || base.towers == 0
        || metrics["reserve_cost"].as_f64()? <= plan::EPS
    {
        return None;
    }
    let mut cfg = super::resolve(base, replay).ok()?;
    let target = coverage_step(base, plan);
    if target <= crate::towers::margin(&cfg) + plan::EPS {
        return None;
    }
    cfg.allocation.insert("margin".into(), json!(target));
    Some(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_reserve_is_in_area_units() {
        assert_eq!(reserve_area(150., 0.98), 0.);
        assert_eq!(reserve_area(400., 1.125), 50.);
    }
}

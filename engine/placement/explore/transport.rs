//! Compare the internal belts of a production cell and the links the cell
//! requires elsewhere. A contact can remove a link and lengthen several
//! parallel tracks along the whole assembly row.

use super::{layout, sample, screen, Draft, Graph, Job, Placement, Plan};
use crate::plan::EPS;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

// Manifold planning normalizes each physical input belt to 240 items/s.
// A bank can have spare capacity while a disconnected subtree is saturated.
fn exposed(loads: impl Iterator<Item = f64>, margin: f64) -> bool {
    let mut sum = 0.;
    let mut peak = 0f64;
    let mut count = 0;
    for q in loads {
        sum += q;
        peak = peak.max(q);
        count += 1;
    }
    count > 1 && peak > (240. / (1. + margin)).max(sum / count as f64) + EPS
}

fn intake_risk(p: &Placement, margin: f64) -> bool {
    let mut banks = BTreeMap::<&str, Vec<f64>>::new();
    for (at, item, out) in &p.b.ports {
        if !out {
            if let Some(&load) = p.b.feeder_load.get(at) {
                banks.entry(item).or_default().push(load);
            }
        }
    }
    banks.into_values().any(|v| exposed(v.into_iter(), margin))
}

fn length(p: &Placement) -> u64 {
    let mut cost = json!({});
    crate::report::physical::transport(&p.b, &mut cost);
    let links = p
        .links
        .iter()
        .map(|l| (l.from.p.distance(l.to.p) - 1).max(0) as u64)
        .sum::<u64>();
    links + cost["belt_tiles"].as_u64().unwrap_or_default()
}

fn alternatives(job: &Job, g: &Graph, p: &Placement, trial: usize) -> Vec<Job> {
    if sample::aligned(job)
        || job.floor.keys().any(|k| {
            matches!(
                k.as_str(),
                "sequence" | "regions" | "refit" | "transverse" | "rotations" | "compaction"
            )
        })
        || job
            .floor
            .get("repair")
            .is_some_and(|q| q.as_array().is_some_and(|v| !v.is_empty()))
    {
        return vec![];
    }
    let Some(rows) = job
        .floor
        .get("rows")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
    else {
        return vec![];
    };
    let selected = g
        .blocks
        .iter()
        .filter(|b| b.details["bridge"].as_u64().is_some_and(|n| n > 0))
        .filter_map(|b| b.details["item"].as_str())
        .collect::<BTreeSet<_>>();
    let mut loose = job.clone();
    if job
        .constraints
        .get("minimum_input_belts")
        .is_some_and(|v| v == true)
    {
        loose.floor.insert("frontage".into(), json!(true));
    }
    let mut choices = job
        .design
        .get("choices")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for k in selected {
        if !choices.iter().any(|c| c[0] == k && c[1] == "bridge") {
            choices.push(json!([k, "bridge", 0]));
        }
    }
    loose.design.insert("choices".into(), json!(choices));
    // Keep a sixth of a lane free on uneven draws. Each independent outlet
    // must absorb back pressure without borrowing another outlet's capacity.
    let lane = p
        .links
        .iter()
        .filter(|l| !l.item.contains('|'))
        .map(|l| crate::catalog::data().belt_rate(&l.item))
        .fold(0., f64::max)
        * 5.
        / 12.;
    if loose
        .design
        .get("lane")
        .and_then(Value::as_f64)
        .is_some_and(|q| lane > 0. && q > lane)
    {
        loose.design.insert("lane".into(), json!(lane));
    }
    let mut options = vec![loose.clone()];
    let square = (rows as f64 * (f64::from(p.size.0 - 2) / f64::from(p.size.1)).sqrt())
        .round()
        .max(1.) as u64;
    let spread = if trial.is_multiple_of(2) {
        rows * 2
    } else {
        rows.div_ceil(2)
    };
    let mut variants = vec![(square, 2), (square + 1, 3), (spread, 4)];
    if square > 1 {
        variants.extend([
            (square - 1, 2),
            (square, 3),
            (square + 1, 2),
            (square - 1, 3),
        ]);
    }
    for (n, gap) in variants {
        let mut proposal = loose.clone();
        if gap == 2 {
            proposal.design.insert("outlets".into(), json!(4));
        } else if n < square {
            proposal.design.insert("outlets".into(), json!(5));
        }
        if gap == 4 || (gap == 3 && n < square) {
            proposal.floor.insert("aisle".into(), json!(4));
        }
        proposal.floor.insert("gap".into(), json!(gap));
        proposal.floor.insert("rows".into(), json!(n));
        options.push(proposal);
    }
    options
}

pub(crate) fn propose(
    job: &Job,
    plan: &Plan,
    trial: usize,
    g: &Graph,
    p: &Placement,
) -> Option<Draft> {
    let quote = |cfg: &Job, p: &Placement| {
        let reserve = cfg
            .design
            .get("reserve")
            .and_then(Value::as_f64)
            .unwrap_or_default();
        (intake_risk(p, reserve), length(p))
    };
    let mut score = quote(job, p);
    let mut best = None;
    for (round, cfg) in alternatives(job, g, p, trial).into_iter().enumerate() {
        // Probe nearby strip counts if the initial proposals miss their
        // coverage targets or a supply branch would run without headroom.
        if round >= 4 && best.is_some() && !score.0 {
            break;
        }
        let Ok(mut g) = sample::graph(&cfg, plan, trial) else {
            continue;
        };
        let Ok(p) = layout(&cfg, plan, &mut g, trial) else {
            continue;
        };
        if !screen::feasible(&cfg, &p) {
            continue;
        }
        let value = quote(&cfg, &p);
        if value >= score || crate::towers::estimated_coverage(&cfg, plan, trial, &g, &p) + EPS < 1.
        {
            continue;
        }
        score = value;
        best = Some((cfg, g, p));
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spare_capacity_at_another_source_cannot_relieve_a_saturated_cut() {
        assert!(exposed([200., 170., 239., 239.].into_iter(), 0.06));
        assert!(!exposed([218., 210., 210., 210.].into_iter(), 0.06));
        assert!(!exposed([240., 240.].into_iter(), 0.06));
        assert!(!exposed([239.].into_iter(), 0.06));
    }
}

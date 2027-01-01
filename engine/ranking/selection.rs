//! Nondominated candidates and lexicographic preferences with relative tolerances.
use super::{inputs, num};
use crate::{
    board::Board,
    catalog::data,
    plan::{self, Answer, Job, Plan},
    report::{self, Candidate},
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
pub(super) const AXES: &[&str] = &[
    "area",
    "arms",
    "cost_index",
    "input_index",
    "underground_pairs",
    "interface_width",
    "parallel_columns",
    "beacons",
    "routing_tiles",
    "entities",
    "machines",
    "depth",
    "input_belts",
    "poles",
    "pipe_tiles",
    "belt_tiles",
    "surface_belts",
    "underground_ends",
    "splitters",
    "belt_entities",
    "pipe_entities",
    "roboports",
    "construction_missing",
    "across_rows",
    "direct",
];

pub(super) fn pareto(rows: &[Value], eligible: &[usize], keys: &[&str]) -> Answer<Vec<usize>> {
    let values = eligible
        .iter()
        .map(|&i| {
            keys.iter()
                .map(|k| report::score(&rows[i]["metrics"], k))
                .collect::<Answer<Vec<_>>>()
        })
        .collect::<Answer<Vec<_>>>()?;
    Ok(eligible
        .iter()
        .zip(&values)
        .filter_map(|(&i, current)| {
            let dominated = values
                .iter()
                .any(|v| v != current && v.iter().zip(current).all(|(a, b)| a <= b));
            (!dominated).then_some(i)
        })
        .collect())
}

fn narrow(rows: &[Value], ids: &mut Vec<usize>, key: &str, slack: f64) -> Answer<f64> {
    let mut best = f64::INFINITY;
    let mut scores = BTreeMap::new();
    for &i in ids.iter() {
        let score = report::score(&rows[i]["metrics"], key)?;
        best = best.min(score);
        scores.insert(i, score);
    }
    ids.retain(|i| scores[i] <= best + best.abs() * slack);
    Ok(best)
}

pub(super) fn select(rows: &[Value], mut ids: Vec<usize>, goal: &str, slack: f64) -> Answer<usize> {
    if matches!(goal, "occupancy" | "used_fraction" | "non_routing_occupancy") {
        ids = efficient(rows, &ids)?;
    }
    let tolerance = if matches!(goal, "area" | "balanced") {
        slack
    } else {
        0.
    };
    narrow(rows, &mut ids, goal, tolerance)?;
    if goal == "manhattan_hull" {
        ids = efficient(rows,&ids)?;
        narrow(rows,&mut ids,"non_routing_occupancy",0.)?;
    } else if goal == "non_routing_occupancy" {
        narrow(rows,&mut ids,"manhattan_hull",0.)?;
    }
    if matches!(goal,"manhattan_hull"|"non_routing_occupancy") {
        for key in ["area","wiring","alignment"] {
            narrow(rows,&mut ids,key,0.)?;
        }
    }
    narrow(rows, &mut ids, "area", slack)?;
    for key in [
        "interface_width",
        "parallel_columns",
        "beacons",
        "across_rows",
        goal,
        "area",
        "arms",
        "cost_index",
        "underground_pairs",
    ] {
        narrow(rows, &mut ids, key, 0.)?;
    }
    ids.first()
        .copied()
        .ok_or_else(|| "没有符合条件的蓝图".into())
}

pub(super) fn names(rows: &[Value], ids: &[usize]) -> Value {
    json!(ids.iter().map(|&i| &rows[i]["name"]).collect::<Vec<_>>())
}

fn efficient(rows: &[Value], ids: &[usize]) -> Answer<Vec<usize>> {
    pareto(
        rows,
        ids,
        &[
            "area",
            "arms",
            "machines",
            "beacons",
            "belt_entities",
            "pipe_entities",
            "cost_index",
        ],
    )
}

pub(super) fn priorities(
    rows: &[Value],
    mut ids: Vec<usize>,
    keys: &[Value],
) -> Answer<(usize, Vec<Value>)> {
    let mut steps = Vec::new();
    let mut terms = Vec::new();
    for key in keys {
        let (k, tol) = if let Some(k) = key.as_str() {
            (k, 0.)
        } else {
            let (k, v) = key
                .as_object()
                .filter(|r| r.len() == 1)
                .and_then(|o| o.iter().next())
                .ok_or("无效排序条件")?;
            (k.as_str(), num(v)?)
        };
        if matches!(k, "occupancy" | "used_fraction" | "non_routing_occupancy") {
            ids = efficient(rows, &ids)?;
        }
        terms.push(k);
        let best = narrow(rows, &mut ids, k, tol)?;
        let sign = if matches!(
            k,
            "occupancy"
                | "machine_occupancy"
                | "non_routing_occupancy"
                | "used_fraction"
                | "direct"
                | "beacon_joins"
                | "beacon_run_score"
                | "beacon_periodic_links"
                | "beacon_order" | "beacon_periodic_sites"
                | "longest_periodic_run"
                | "machine_run_score"
                | "arm_run_score"
                | "row_score"
                | "alignment"
                | "shared_rows"
                | "across_rows"
        ) {
            -1.
        } else {
            1.
        };
        let remaining = names(rows, &ids);
        steps.push(json!({"metric":k,"tolerance":tol,"best":sign*best,
            "cutoff":sign*(best+best.abs()*tol),"remaining":remaining}));
    }
    for k in terms {
        narrow(rows, &mut ids, k, 0.)?;
    }
    ids.sort_by_key(|&i| rows[i]["name"].as_str());
    Ok((ids[0], steps))
}

pub(super) fn constraints(job: &Job) -> Value {
    let mut limits = json!(job.constraints);
    for (key, value) in [
        ("max_interface_width", job.max_interface.map(f64::from)),
        ("max_depth", job.max_depth.map(f64::from)),
        ("max_entities", job.max_entities.map(|v| v as f64)),
        ("max_arms", job.max_arms.map(|v| v as f64)),
        ("max_cost", job.max_cost),
    ] {
        if let Some(v) = value {
            limits[key] = json!(limits[key].as_f64().unwrap_or(v).min(v));
        }
    }
    limits
}

pub(super) fn meets(row: &Value, job: &Job, p: &Plan) -> Answer<bool> {
    let m = &row["metrics"];
    let req = &job.constraints;
    if req
        .get("switches")
        .is_some_and(|v| v.as_bool() != Some(m["switches"] != 0))
    {
        return Ok(false);
    }
    if let Some(mode) = req
        .get("construction")
        .filter(|_| p.surface != "space-platform")
    {
        if (mode == "connected" && (m["construction_missing"] != 0 || m["robot_networks"] != 1))
            || (mode == "perimeter" && m["perimeter_missing"] != 0)
        {
            return Ok(false);
        }
    }
    let inputs = if row["inputs_s"].is_null() {
        if !job.input_limits_s.is_empty() {
            return Err("原料供应上限需要实测用量或完整生产计划".into());
        }
        Default::default()
    } else {
        inputs(&row["inputs_s"])?
    };
    if req.get("minimum_input_belts").is_some_and(|v| v == true) {
        // Count independent banks per material. Summing widths alone would
        // allow spare capacity on one belt to hide a different missing input.
        let mut lower = p
            .inputs_s
            .iter()
            .filter(|(k, v)| !data().is_fluid(k) && **v > plan::EPS)
            .map(|(k, v)| {
                (
                    k.clone(),
                    (v / job.belts.input.rate(data(), k) - plan::EPS).ceil() as usize,
                )
            })
            .collect::<BTreeMap<_, _>>();
        if let Some(fuel) = m["heating_fuel"].as_str() {
            *lower.entry(fuel.into()).or_default() +=
                m["heat_sources"].as_u64().unwrap_or_default() as usize;
        }
        if m["inlets"] != json!(lower) {
            return Ok(false);
        }
    }
    if job
        .input_limits_s
        .iter()
        .any(|(k, q)| inputs.get(k).is_some_and(|v| *v > *q + plan::EPS))
    {
        return Ok(false);
    }
    let candidate = Candidate {
        compaction_sites: None,
        dispatch: None,
        b: Board::default(),
        metrics: m.clone(),
        loads: Value::Null,
        replay: Value::Null,
        heating: Value::Null,
        trial: 0,
        rounds: 0,
    };
    Ok(candidate.check(job, p).is_ok())
}

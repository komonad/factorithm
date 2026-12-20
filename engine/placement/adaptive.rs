//! Derive a new production graph and local poses from a measured footprint.
use super::{explore, Graph, Job, Plan};
use crate::catalog::data;
use crate::plan::{Answer, PlacementMode};
use serde_json::json;
use std::collections::BTreeMap;

mod pose;
pub(super) mod sequence;

pub(crate) fn enabled(job: &Job, plan: &Plan) -> bool {
    job.placement == PlacementMode::Adaptive
        && job.floor.is_empty()
        && job.design.is_empty()
        && job.allocation.is_empty()
        && job.layout_search.is_empty()
        && !job.recycle_overflow
        && plan.processes.len() >= 2
        && plan.fluid_void_s.is_empty()
        && plan.recycle_s.is_empty()
        && !data().heating.contains(&plan.surface)
        && !data().lightning.contains_key(&plan.surface)
        && !job.platform()
        && !super::regions::large(job, plan)
}

pub(crate) fn apply(job: &Job, graph: &mut Graph) -> Answer<()> {
    let Some(value) = job.floor.get("rotations") else {
        return Ok(());
    };
    let rotations: Vec<(usize, u8)> =
        serde_json::from_value(value.clone()).map_err(|_| "生产单元方向参数无效")?;
    pose::apply(graph, &rotations)
}

fn room(cap: Option<i32>, border: i32) -> i32 {
    cap.map_or(i32::MAX, |n| (n - 2 * border).max(1))
}

/// A long production row can be broken at a rate boundary. Rebuild all
/// upstream allocations because splitting its outlet changes every input.
fn split(job: &mut Job, g: &Graph, extent: i32) -> bool {
    let mut limits = BTreeMap::<&str, f64>::new();
    for b in &g.blocks {
        if b.kind != "row" || b.cell.size.0 <= extent {
            continue;
        }
        let Some(item) = b.details["item"].as_str() else {
            continue;
        };
        let Some(rate) = b.details["rate"].as_f64() else {
            continue;
        };
        let sections = (b.cell.size.0 as usize).div_ceil(extent as usize);
        if sections > b.cell.count || sections > 32 || rate <= 0. {
            continue;
        }
        let limit = rate / sections as f64;
        limits
            .entry(item)
            .and_modify(|q| *q = q.min(limit))
            .or_insert(limit);
    }
    if limits.is_empty() {
        return false;
    }
    let edits = job
        .design
        .entry("choices".to_owned())
        .or_insert_with(|| json!([]));
    let Some(edits) = edits.as_array_mut() else {
        return false;
    };
    edits.extend(
        limits
            .into_iter()
            .map(|(item, limit)| json!([item, "row_limit", limit])),
    );
    true
}

fn floor_value(job: &Job, key: &str) -> i32 {
    job.floor[key].as_i64().unwrap() as i32
}

pub(crate) fn proposal(base: &Job, demand: &Plan, trial: usize) -> Answer<Job> {
    let (mut job, mut g) = explore::seed_floor(base, demand, trial)?;
    let border = floor_value(&job, "border");
    let width = room(base.max_depth, border);
    let height = room(base.max_interface, border);
    let longest = g
        .blocks
        .iter()
        .filter(|b| b.kind == "row")
        .map(|b| b.cell.size.0)
        .max()
        .unwrap_or(0);
    let vertical = longest > width && height > width && !trial.is_multiple_of(4);
    let extent = if vertical { height } else { width };
    if longest > extent && split(&mut job, &g, extent) {
        g = crate::synthesis::lower(&job, demand, trial)?;
        crate::discharge::stage(&mut g, &job, demand)?;
        let gap = floor_value(&job, "gap");
        let length: i64 = g
            .blocks
            .iter()
            .filter(|b| !matches!(b.kind, "goal" | "fork" | "join"))
            .map(|b| i64::from(b.cell.size.0 + gap))
            .sum();
        let rows = (length + i64::from(width) - 1) / i64::from(width);
        job.floor.insert("rows".into(), json!(rows.max(1)));
    }
    let mut rotations = vec![];
    if vertical {
        for (i, b) in g.blocks.iter().enumerate() {
            let s = b.cell.size;
            if pose::turnable(b)
                && s.0 > s.1
                && s.0 <= height
                && (s.0 > width || s.0 * 2 >= longest)
            {
                rotations.push((i, if trial % 4 == 3 { 3 } else { 1 }));
            }
        }
    }
    if sequence::optimize(&mut job, &g, trial, &rotations)? {
        return Ok(job);
    }
    if !rotations.is_empty() {
        job.floor.insert("rotations".into(), json!(rotations));
    }
    Ok(job)
}

//! Derive a new production graph and local poses from a measured footprint.
use super::{explore, Graph, Job, Plan};
use crate::catalog::data;
use crate::plan::{Answer, PlacementMode};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub(super) mod cut;
pub(super) mod pose;
pub(super) mod sequence;
pub(crate) use sequence::grouped;
pub(crate) mod supply;

pub(crate) fn enabled(job: &Job, plan: &Plan, standard: Option<&crate::report::Candidate>) -> bool {
    job.placement == PlacementMode::Adaptive && eligible(job, plan, standard)
}

fn eligible(job: &Job, plan: &Plan, standard: Option<&crate::report::Candidate>) -> bool {
    job.floor.is_empty()
        && job.design.is_empty()
        && job.allocation.is_empty()
        && job.layout_search.is_empty()
        && !job.recycle_overflow
        && (plan.processes.len() >= 2
            || (job.max_depth.is_some()
                && plan.inputs_s.len() == 2
                && crate::pack::tracks::eligible(job, plan)
                && standard
                    .and_then(|c| c.replay["floor"]["row_counts"].as_array())
                    .is_some_and(|r| r.len() > 2)))
        && plan.fluid_void_s.is_empty()
        && plan.recycle_s.is_empty()
        && !data().heating.contains(&plan.surface)
        && !data().lightning.contains_key(&plan.surface)
        && !job.platform()
        && !super::regions::large(job, plan)
}

pub(crate) fn can_refit(job: &Job, plan: &Plan) -> bool {
    (job.best_effort || job.placement == PlacementMode::Adaptive)
        && (job.max_depth.is_some() || job.max_interface.is_some())
        && job.joint_search_steps != Some(0)
        && plan.processes.len() > 1
        && eligible(job, plan, None)
        && (job.placement == PlacementMode::Adaptive || !explore::large(job, plan))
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

/// Rank opposing producer/consumer rows by the rate removed from the belt network.
fn direct(job: &mut Job, plan: &Plan, trial: usize, separate: &BTreeSet<String>) -> bool {
    if job.beacons || trial % 3 == 1 {
        return false;
    }
    let mut edges = vec![];
    for op in &plan.processes {
        let Some((output, _)) = op.solid_output() else {
            continue;
        };
        if separate.contains(output)
            || op.inputs.len() > 2
            || data().machines[&op.machine].size != 3
        {
            continue;
        }
        for (k, &q) in &op.inputs {
            if data().is_fluid(k) || plan.inputs_s.contains_key(k) {
                continue;
            }
            if plan.processes.iter().any(|p| {
                p.outputs.contains_key(k)
                    && p.inputs.len() == 1
                    && data().machines[&p.machine].size == 3
                    && p.inputs.keys().all(|name| !data().is_fluid(name))
            }) {
                edges.push((q * op.runs_s, output, k));
            }
        }
    }
    if edges.is_empty() {
        return false;
    }
    edges.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (_, out, k) = edges[trial % edges.len()];
    job.design
        .entry("choices".into())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .unwrap()
        .push(json!([out, "contact", k]));
    true
}

fn decompose(job: &Job, demand: &Plan, trial: usize) -> Answer<Graph> {
    let mut graph = crate::synthesis::lower(job, demand, trial)?;
    crate::discharge::stage(&mut graph, job, demand)?;
    Ok(graph)
}

/// A long production row can be broken at a rate boundary. Rebuild all
/// upstream allocations because splitting its outlet changes every input.
pub(crate) fn split(job: &mut Job, g: &Graph, extent: i32) -> bool {
    if extent < 1 {
        return false;
    }
    let mut limits = BTreeMap::<&str, f64>::new();
    for b in &g.blocks {
        if !matches!(b.kind, "row" | "coupled") || b.cell.size.0 <= extent {
            continue;
        }
        let Some(item) = b.details["item"]
            .as_str()
            .or_else(|| b.cell.outputs.first().map(|x| x.name.as_str()))
        else {
            continue;
        };
        let Some(rate) = b.details["rate"]
            .as_f64()
            .or_else(|| b.cell.outputs.first().map(|x| x.rate))
        else {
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

fn fits_cell(job: &Job, block: &crate::synthesis::Block) -> bool {
    let s = block.cell.size;
    let fits = |width, height| {
        job.max_depth.is_none_or(|w| width <= w) && job.max_interface.is_none_or(|h| height <= h)
    };
    fits(s.0, s.1) || (pose::turnable(block) && fits(s.1, s.0))
}

pub(crate) fn proposal(base: &Job, demand: &Plan, trial: usize) -> Answer<Job> {
    proposed_frame(base,demand,trial).map(|pair|pair.0)
}

fn proposed_frame(base: &Job, demand: &Plan, trial: usize) -> Answer<(Job,Option<crate::board::P>)> {
    let (mut job, mut g) = explore::seed_floor(base, demand, trial)?;
    // A transfer fixes the distance between production rows. If neither
    // orientation fits, give those stages independent positions and rebuild
    // their supply graph before assigning any block indices to the floor.
    let split_transfers = g
        .blocks
        .iter()
        .filter(|b| matches!(b.kind, "transfer" | "coupled") && !fits_cell(base, b))
        .filter_map(|b| b.details["item"].as_str().map(str::to_owned))
        .collect::<BTreeSet<_>>();
    if !split_transfers.is_empty() {
        let choices = job
            .design
            .entry("choices".to_owned())
            .or_insert_with(|| json!([]));
        choices
            .as_array_mut()
            .ok_or("生产单元策略需要数组")?
            .extend(
                split_transfers
                    .iter()
                    .map(|item| json!([item, "direct", false])),
            );
        g = decompose(&job, demand, trial)?;
    }
    let mut coupled = job.clone();
    if direct(&mut coupled, demand, trial, &split_transfers) {
        if let Ok(candidate) = decompose(&coupled, demand, trial) {
            if !candidate
                .blocks
                .iter()
                .any(|b| matches!(b.kind, "transfer" | "coupled") && !fits_cell(base, b))
            {
                job = coupled;
                g = candidate;
            }
        }
    }
    if g.blocks
        .iter()
        .filter(|b| !matches!(b.kind, "goal" | "fork" | "join"))
        .count()
        > 24
    {
        return Err("生产单元数量超出自由排布预算".into());
    }
    // A producer feeding both a local recipe and an external sink cannot
    // rely on free exchange of work after separate lanes are assigned.
    if demand
        .outputs_s
        .keys()
        .any(|k| demand.processes.iter().any(|op| op.inputs.contains_key(k)))
    {
        job.design.insert("pool_capacity".into(), json!(false));
        job.allocation
            .insert("margin".into(), job.design["reserve"].clone());
    }
    let border = floor_value(&job, "border");
    let width = room(base.max_depth, border);
    let height = room(base.max_interface, border);
    let longest = g
        .blocks
        .iter()
        .filter(|b| matches!(b.kind, "row" | "coupled"))
        .map(|b| b.cell.size.0)
        .max()
        .unwrap_or(0);
    let vertical = longest > width && height > width && !trial.is_multiple_of(4);
    let extent = if vertical { height } else { width };
    if longest > extent && split(&mut job, &g, extent) {
        g = decompose(&job, demand, trial)?;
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
    let frame=sequence::optimize(&mut job, &g, trial, &rotations)?;
    if frame.is_some() {
        return Ok((job,frame));
    }
    if !rotations.is_empty() {
        job.floor.insert("rotations".into(), json!(rotations));
    }
    Ok((job,None))
}

mod profiles;
pub(crate) use profiles::frontier;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::P;
    #[test]
    fn a_bound_must_allow_both_dimensions_in_the_same_pose() {
        let mut job =
            Job::parse(r#"{"per_min":{"iron-gear-wheel":90},"raw":["iron-plate"]}"#).unwrap();
        let mut block = crate::synthesis::Block::new("transfer", 0);
        block.cell.size = P(21, 8);
        block.cell.services.push(crate::cell::Service {
            step: 0,
            required: 1.,
            centers: vec![P(1, 1)],
        });
        job.max_depth = Some(9);
        assert!(fits_cell(&job, &block));
        job.max_interface = Some(20);
        assert!(!fits_cell(&job, &block));
        job.max_interface = Some(21);
        assert!(fits_cell(&job, &block));
        block.cell.board.pipes.insert("water".into(), vec![P(0, 0)]);
        assert!(!fits_cell(&job, &block));
    }
}

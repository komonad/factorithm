//! Recyclers select a hidden recipe from the input on the feed belt.
//! Only materials supplied by an external port or a recovery output seed a
//! recovery path. This keeps arbitrary craft-and-disassemble cycles out.

use crate::catalog::Catalog;
use crate::plan::Job;
use std::collections::BTreeSet;

mod array;
pub(crate) use array::validate_columns;
mod dispatch;
mod distribution;
mod demand;
pub(crate) use demand::controlled_report;
pub(crate) use dispatch::{manifest, Dispatch, Role};
mod junction;
mod layout;
mod ordering;
mod overflow;
pub(crate) use overflow::account as account_residue;
mod packing;
mod production;
mod rack;
mod reserve;
pub(crate) use reserve::{boost,catch_up};
mod risk;
mod shape;
mod sorting;
mod stacks;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod study;
pub(crate) use layout::{shared_face_budget, candidates,decision_floor, decision_probe, estimate, independent, synthesize};
#[cfg(not(target_arch = "wasm32"))]
pub use layout::sweep;
pub(crate) use production::{sorting_conflict, validate};

pub(super) fn joint(job: &Job) -> bool {
    job.floor.get("recovery_supply").map_or(
        job.surplus_strategy == crate::plan::SurplusStrategy::Manufacture,
        |v| v == "joint" || v == "service",
    )
}

pub(crate) fn opposed(job: &Job, plan: &crate::plan::Plan, round: usize) -> (Vec<Job>, serde_json::Value) {
    if job.placement != crate::plan::PlacementMode::Adaptive
        || !job.allocation.is_empty() || !job.layout_search.is_empty()
    {
        return Default::default();
    }
    job.inserters.scope(|| job.quality.build(job.modules, || {
        crate::inserters::dispatch(job, plan, || {
            let initial = array::proposals(job, &production::Network::new(plan)?, round);
            Ok(layout::frontier(plan, initial, round))
        })
    })).unwrap_or_default()
}

/// Two facing streams occupy different lanes of a single collector.
/// The packing phase also checks processor capacity and discharge geometry.
pub(crate) fn common_sorter(job: &Job, plan: &crate::plan::Plan, trial: usize) -> Option<Job> {
    if job.placement != crate::plan::PlacementMode::Adaptive
        || !job.allocation.is_empty()
        || !job.layout_search.is_empty()
    {
        return None;
    }
    let possible = job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::inserters::dispatch(job, plan, || {
                let net = production::Network::new(plan)?;
                let towers = if job.beacons { 2 } else { 0 };
                let pair = net.machine_rate(towers) * net.faces(towers, job) as f64;
                let rate = pair * net.root.outputs.values().sum::<f64>();
                Ok(sorting::Mode::select(job).mixed()
                    && net.root.runs_s > pair * job.utilization.min(0.95)
                    && rate <= production::lane_rate() + crate::plan::EPS)
            })
        })
    }).ok()?;
    if !possible {
        return None;
    }
    let mut peer = job.clone();
    peer.floor.insert("variant".into(), serde_json::json!(trial));
    peer.floor.insert("recovery_rows".into(), serde_json::json!(2));
    Some(peer)
}

// A straight bay can leave one four-tile face for a construction station.
// Recessed delivery has a separate inlet and outlet on the centre line.
fn frontage(job: &Job) -> i32 {
    if job
        .floor
        .get("recovery_supply")
        .is_some_and(|v| v == "service")
    {
        4
    } else if joint(job) {
        3
    } else {
        5
    }
}

#[cfg(test)]
mod tests;

pub(crate) fn recovery_paths(job: &Job, db: &Catalog, site: &str) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    if !job.expected || !db.machines.contains_key("recycler") {
        return paths;
    }
    let mut queue = job.raw.clone().unwrap_or_default();
    let mut visited = BTreeSet::new();
    while let Some(item) = queue.pop() {
        if !visited.insert(item.clone()) {
            continue;
        }
        let name = format!("{item}-recycling");
        let Some(recipe) = db.recipes.get(&name) else {
            continue;
        };
        if !matches!(recipe.inputs.as_slice(), [(feed, count)] if feed == &item && *count == 1.)
            || !db.options(recipe, Some(site)).contains(&"recycler")
            || !recipe.outputs.iter().any(|(k, _)| *k != item)
        {
            continue;
        }
        paths.insert(name);
        queue.extend(recipe.outputs.iter().map(|(k, _)| k.clone()));
    }
    paths
}

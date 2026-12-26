//! Recyclers select a hidden recipe from the input on the feed belt.
//! Only materials supplied by an external port or a recovery output seed a
//! recovery path. This keeps arbitrary craft-and-disassemble cycles out.

use crate::catalog::Catalog;
use crate::plan::Job;
use std::collections::BTreeSet;

mod array;
mod dispatch;
mod distribution;
pub(crate) use dispatch::{manifest, Dispatch, Role};
mod junction;
mod layout;
mod ordering;
mod overflow;
mod packing;
mod production;
mod rack;
mod risk;
mod shape;
mod sorting;
mod stacks;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod study;
pub(crate) use layout::{decision_floor, decision_probe, estimate, independent, synthesize};
pub(crate) use production::{sorting_conflict, validate};

pub(super) fn joint(job: &Job) -> bool {
    job.floor.get("recovery_supply").map_or(
        job.surplus_strategy == crate::plan::SurplusStrategy::Manufacture,
        |v| v == "joint" || v == "service",
    )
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

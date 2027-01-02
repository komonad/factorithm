//! Resolve material obligations before assigning them to rows or corridors.
//! A process contributes a rate, its machine footprint and the items on
//! each side of the recipe. The same physical domains drive enumeration
//! and construction.
use crate::board::{N, P, S};
use crate::catalog::data;
use crate::inserters;
use crate::plan::{Answer, Job, Plan, Process, EPS};
use serde_json::json;
use std::collections::BTreeMap;
mod catalog;
pub(crate) use catalog::Catalog;
mod emit;
#[cfg(not(target_arch = "wasm32"))]
mod exchange;
pub(crate) use emit::{compile, Program};
mod faces;
pub(crate) mod tracks;
mod placement;
pub(crate) use placement::{distribute,unanchored,supply_layouts};
#[cfg(not(target_arch = "wasm32"))]
mod oracle;

#[derive(Clone, Copy, Debug)]
struct Hand {
    name: &'static str,
    reach: i32,
}

fn hands() -> Vec<Hand> {
    data()
        .inserters
        .iter()
        .filter(|(name, _)| inserters::allowed(name))
        .filter_map(|(name, spec)| {
            Some(Hand {
                name: name.as_str(),
                reach: spec.reach()?,
            })
        })
        .collect()
}

fn count(op: &Process, towers: usize) -> usize {
    ((op.runs_s / op.capacity(towers) - EPS).ceil() as usize).max(1)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn space(input: &str) -> Answer<String> {
    let job = Job::parse(input)?;
    let plan = crate::plan::for_layout(&job)?;
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            inserters::dispatch(&job, &plan, || Ok(oracle::inspect(&plan).to_string()))
        })
    })
}

//! The input loaders can deliver stacked items independently of the inserters
//! used inside the factory. A locally produced stream needs a stack inserter
//! at its source to use more than one layer.
use super::{allowed, throughput};
use crate::belts::{Side, Tiers};
use crate::board::{BULK, STACK};
use crate::catalog::Map;
use crate::plan::{Answer, Plan};
use std::cell::RefCell;

#[derive(Default)]
struct Supply {
    tiers: Tiers,
    local: Side,
    interfaces: Map<Side>,
}

thread_local! {
    static SUPPLY: RefCell<Supply> = RefCell::new(Supply::default());
}

pub(crate) fn belt(item: &str) -> Side {
    SUPPLY.with_borrow(|s| s.interfaces.get(item).copied().unwrap_or(s.local))
}

pub(crate) fn tiers() -> Tiers {
    SUPPLY.with_borrow(|s| s.tiers)
}

pub(crate) fn stacked(item: &str) -> bool {
    belt(item).stacked
}

pub(crate) fn supply<R>(plan: &Plan, f: impl FnOnce() -> Answer<R>) -> Answer<R> {
    install(plan, false, f)
}

/// Inventory in a stacked lane is paid for before the next consumer
/// can backpressure its producer. Low-rate intermediates can use a
/// single layer when one moving pickup and one drop cover the total flow.
pub(crate) fn dispatch<R>(
    job: &crate::plan::Job,
    plan: &Plan,
    f: impl FnOnce() -> Answer<R>,
) -> Answer<R> {
    let lean = job.placement == crate::plan::PlacementMode::Adaptive
        && job.discharge == "adaptive"
        && allowed(STACK)
        && allowed(BULK);
    install(plan, lean, f)
}

fn install<R>(plan: &Plan, lean: bool, f: impl FnOnce() -> Answer<R>) -> Answer<R> {
    if !lean && allowed(STACK) && plan.belts == Default::default() {
        return f();
    }
    let mut active = Supply {
        tiers: plan.belts.allowed,
        local: Side {
            tier: plan.belts.allowed.primary().key,
            stacked: allowed(STACK),
            max_layers: plan.belts.input.max_layers,
        },
        interfaces: Map::new(),
    };
    if lean {
        let db = crate::catalog::data();
        let mut streams = Map::<f64>::new();
        let mut fixed = std::collections::BTreeSet::new();
        for op in &plan.processes {
            for (item, q) in &op.outputs {
                if db.is_fluid(item) {
                    continue;
                }
                if op.machine == "recycler" || op.outputs.len() != 1 {
                    fixed.insert(item.as_str());
                }
                *streams.entry(item.clone()).or_default() += op.runs_s * q;
            }
        }
        let channel = active.local.speed(db) * 0.5;
        let batch = super::hand_capacity(BULK);
        for (item, rate) in streams {
            let hand = batch.min(db.stack(&item));
            let pickup = super::belt_service_at(BULK, false, true, hand);
            let drop = super::belt_service_at(BULK, false, false, hand);
            if !fixed.contains(item.as_str()) && rate * 2. <= pickup.min(drop).min(channel) {
                active.interfaces.insert(
                    item,
                    Side {
                        stacked: false,
                        ..active.local
                    },
                );
            }
        }
    }
    for k in plan.inputs_s.keys() {
        active.interfaces.insert(k.clone(), plan.belts.input);
    }
    // A merge of purchased and local supply must accept either source.
    for op in &plan.processes {
        for produced in op.outputs.keys() {
            if let Some(side) = active.interfaces.get_mut(produced) {
                side.stacked &= active.local.stacked;
            }
        }
    }
    for k in plan.outputs_s.keys() {
        active.interfaces.insert(k.clone(), plan.belts.output);
    }
    scoped(active, f)
}

/// Supply from a boundary loader retains its configured stack height.
/// Inside a row whose discharge arms never stack, pickup service and lane
/// capacity must both be evaluated with single-layer items.
pub(crate) fn single_layer_outputs<R>(plan: &Plan, f: impl FnOnce() -> R) -> R {
    let local = Side {
        tier: plan.belts.allowed.primary().key,
        stacked: false,
        max_layers: plan.belts.input.max_layers,
    };
    let outlet = Side {
        stacked: false,
        ..plan.belts.output
    };
    let mut interfaces = Map::new();
    for k in plan.inputs_s.keys() {
        interfaces.insert(k.clone(), plan.belts.input);
    }
    for k in plan.outputs_s.keys() {
        interfaces.insert(k.clone(), outlet);
    }
    scoped(Supply { tiers: plan.belts.allowed, local, interfaces }, f)
}

pub(crate) fn with_tiers<R>(tiers:Tiers,f:impl FnOnce()->R)->R{
    scoped(Supply{tiers,..Supply::default()},f)
}

fn scoped<R>(active:Supply,f:impl FnOnce()->R)->R{
    struct Restore(Supply);
    impl Drop for Restore {
        fn drop(&mut self) {
            SUPPLY.replace(std::mem::take(&mut self.0));
        }
    }
    let _restore = Restore(SUPPLY.replace(active));
    f()
}

pub(crate) fn pickup() -> &'static str {
    [BULK, "fast-inserter", "inserter"]
        .into_iter()
        .find(|&arm| allowed(arm))
        .unwrap_or(STACK)
}

pub(crate) fn output(item: &str) -> &'static str {
    if allowed(STACK) && stacked(item) {
        STACK
    } else {
        pickup()
    }
}

pub(crate) fn speed(arm: &str, mode: &str) -> f64 {
    let rate = throughput(arm, mode);
    if allowed(STACK) {
        rate
    } else if mode.starts_with("feed") {
        rate.min(throughput(arm, "feed-running-single"))
    } else if mode == "extract" {
        rate.min(throughput(arm, "extract-express"))
    } else {
        rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{for_layout, Job};

    #[test]
    fn shared_discharge_does_not_limit_inbound_stacks_or_other_families() -> Answer<()> {
        let job = Job::parse(
            r#"{"raw":["iron-plate","copper-plate"],"per_min":{"electronic-circuit":60},
            "belts":{"input":{"tier":"fast","stacked":true},"output":{"tier":"express","stacked":true}}}"#,
        )?;
        let plan = for_layout(&job)?;
        job.inserters.scope(|| {
            supply(&plan, || {
                assert!(stacked("electronic-circuit"));
                single_layer_outputs(&plan, || {
                    assert_eq!(belt("iron-plate"), plan.belts.input);
                    assert!(stacked("copper-plate"));
                    assert!(!stacked("copper-cable"));
                    assert!(!stacked("electronic-circuit"));
                    assert_eq!(belt("electronic-circuit").tier, plan.belts.output.tier);
                });
                assert!(stacked("electronic-circuit"));
                assert!(stacked("copper-cable"));
                Ok(())
            })
        })
    }

    #[test]
    fn single_layer_intermediates_keep_the_boundary_contract() -> Answer<()> {
        let job = Job::parse(
            r#"{"surface":"nauvis","raw":["iron-plate","copper-plate"],"per_min":{"electronic-circuit":60},"placement":"adaptive","belts":{"output":{"stacked":true}}}"#,
        )?;
        let mut plan = for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                dispatch(&job, &plan, || {
                    assert_eq!(output("copper-cable"), BULK);
                    assert_eq!(output("electronic-circuit"), STACK);
                    assert_eq!(belt("iron-plate"), plan.belts.input);
                    Ok(())
                })?;
                for p in &mut plan.processes {
                    p.runs_s *= 1000.;
                }
                dispatch(&job, &plan, || {
                    assert_eq!(output("copper-cable"), STACK);
                    Ok(())
                })
            })
        })
    }
}

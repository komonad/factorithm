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
    if allowed(STACK) && plan.belts == Default::default() {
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

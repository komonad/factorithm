//! Inserter service curves in items per second for each contact type.
use crate::board::STACK;
use crate::catalog::Rates;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

mod allowed;
mod commission;
mod grades;
mod inventory;
pub(crate) use inventory::{inventory_pickups, Pickup};
pub(crate) use grades::size_short;
mod long;
mod spacing;
pub(crate) use spacing::{adjacent, bank, before_power, parallel, space};
mod supply;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use allowed::capacities;
pub(crate) use allowed::{allowed, hand_capacity, stack_height, Allowed};
pub(crate) use commission::fit;
pub(crate) use commission::stagger;
pub(crate) use long::shorten;
pub(crate) use supply::{belt, with_tiers, dispatch, output, pickup, single_layer_outputs, speed, stacked, supply, tiers};

pub(crate) const LONG: &str = "long-handed-inserter";

pub(crate) fn accepts(arm: &crate::board::Entity, item: &str) -> bool {
    permits(arm, item) && (arm.cargo.is_empty()
        || arm.cargo.iter().flat_map(|v| v.split('|')).any(|name| name == item))
}

pub(crate) fn permits(arm: &crate::board::Entity, item: &str) -> bool {
    let attrs = &arm.attrs;
    // Circuit-driven arms replace the manual list on every tick. A
    // board-independent test can only enforce the static filter bank.
    if attrs["use_filters"] == true && attrs["control_behavior"]["circuit_set_filters"] != true {
        let Some(proto)=crate::catalog::data().inserters.get(&arm.name) else {return false};
        let found=attrs["filters"].as_array().into_iter().flatten().any(|rule| {
            let slot=rule["index"].as_u64().unwrap_or(1) as usize;
            (1..=proto.filters).contains(&slot) && rule["name"] == item
        });
        if found == (attrs["filter_mode"] == "blacklist") { return false; }
    }
    true
}

/// Reserve the same fraction of pickup time as for bulk arms, including on
/// moving single-layer belts and the slower side of a two-lane feed.
pub(crate) fn long_feed(rate: f64, stack: usize) -> bool {
    if !allowed(LONG) {
        return false;
    }
    let limit = [
        "feed",
        "feed-running",
        "feed-near",
        "feed-far",
        "feed-filtered",
        "feed-single-stack",
        "feed-running-single",
    ]
    .into_iter()
    .map(|mode| throughput(LONG, mode))
    .fold(f64::INFINITY, f64::min);
    let cap = hand_capacity(LONG);
    rate > 0. && rate <= limit * stack.min(cap) as f64 / cap as f64 * (5.5 / 6.)
}

pub(crate) fn throughput(arm: &str, mode: &str) -> f64 {
    static RATES: OnceLock<BTreeMap<(&'static str, &'static str), Rates>> = OnceLock::new();
    let rates = RATES.get_or_init(|| {
        let mut rates=BTreeMap::<_,Rates>::new();
        for csv in [
            include_str!("../resources/inserters.csv"),
            include_str!("../resources/relays.csv"),
            include_str!("../resources/belt-transfers.csv"),
        ] {
            let mut rows=csv.lines();
            let keys=rows.next().unwrap().split(',').skip(2).collect::<Vec<_>>();
            for line in rows {
                let mut fields=line.split(',');
                let key=(fields.next().unwrap(),fields.next().unwrap());
                let values=keys.iter().zip(fields).filter_map(|(k,v)|Some((k.to_string(),v.parse::<f64>().ok()?)));
                rates.entry(key).or_default().extend(values);
            }
        }
        rates
    });
    let calibrated = match arm {
        STACK => 16,
        crate::board::BULK => 12,
        _ => 4,
    };
    // Preserve the calibrated cycle time with a smaller hand. Shorter
    // waiting times on moving belts can provide additional headroom.
    let fraction = hand_capacity(arm) as f64 / calibrated as f64;
    fraction
        * rates
            .get(&(crate::quality::active().arm(arm).name(), arm))
            .and_then(|m| m.get(mode))
            .copied()
            .unwrap_or(0.)
}

/// The transfer experiment ends one loaded lane at the pickup. Each speed
/// uses the lowest observed rate across both lanes and three drop headings.
pub(crate) fn transfer(arm:&str, item:&str, tier:crate::board::BeltTier) -> f64 {
    let mode=match tier.key {
        "basic"=>"transfer-basic",
        "fast"=>"transfer-fast",
        "express"=>"transfer-express",
        "turbo"=>"transfer-turbo",
        _=>return 0.,
    };
    let db=crate::catalog::data();
    let hand=hand_capacity(arm);
    let rate=throughput(arm,mode)*db.stack(item).min(hand) as f64 / hand as f64;
    rate.min(db.belts[tier.key].speed*240.)
}

/// A straight discharge from one side supplies one lane. Only a stack
/// inserter can create a multilayer belt stack. Hand size alone is unrelated
/// to the number of belt positions occupied by a swing.
pub(crate) fn discharge_lane(name:&str, item:&str)->f64 {
    let db=crate::catalog::data();
    let side=belt(item);
    let limit=side.layers(db,item);
    let layers=if name==STACK {limit.min(stack_height()).min(hand_capacity(name))}else{1};
    db.belt_rate(item)*0.5 * layers as f64 / limit as f64
}

/// Service rate of a hand at a belt. Stack inserter discharges have their
/// own calibrated plateaus for each additional occupied belt slot.
pub(crate) fn belt_service(name: &str, item: &str, feed: bool, batch: usize) -> f64 {
    belt_service_at(name, stacked(item), feed, batch)
}

/// A particular inlet can be set to a single layer even when the job
/// permits stacking. Use the service curve for the actual belt contents.
pub(crate) fn belt_service_at(name: &str, stacked: bool, feed: bool, batch: usize) -> f64 {
    if !feed && name == STACK {
        return extract_capacity(batch);
    }
    let mode = if !feed {
        "extract"
    } else if stacked {
        "feed"
    } else {
        "feed-running-single"
    };
    throughput(name, mode) * batch as f64 / hand_capacity(name) as f64
}

/// Limit a pickup by the arm's hand size and the stack limit of the item.
pub(crate) fn pickup_limit(stack: usize) -> f64 {
    let arm = pickup();
    let cap = hand_capacity(arm);
    let strokes = speed(arm, "feed") / cap as f64;
    stack.min(cap) as f64 * strokes * (5.5 / 6.)
}

pub(crate) fn drop_limit(item: &str) -> f64 {
    let stack = crate::catalog::data().stack(item);
    let arm = output(item);
    if arm == STACK {
        return extract_capacity(stack.min(16)).min(throughput(STACK, "extract") * (75. / 80.));
    }
    let cap = hand_capacity(arm);
    speed(arm, "extract") * stack.min(cap) as f64 / cap as f64 * (75. / 80.)
}

/// A partial belt stack occupies a whole slot even when the next inserter
/// can drop more. Keep complete stacks on every shared discharge lane.
pub(crate) fn extract_capacity(count: usize) -> f64 {
    let layers = allowed::stack_height().min(crate::catalog::data().inserters.get(STACK).map_or(1,|p|p.belt_layers));
    let cap = count.min(hand_capacity(STACK));
    let stacks = (cap / layers).min(4);
    let calibrated = if layers == 4 { cap } else { 4 * stacks.max(1) };
    let measured = match calibrated {
        0..=3 => throughput(STACK, "extract-4") * cap as f64 / 4.,
        4..=7 => throughput(STACK, "extract-4"),
        8..=11 => throughput(STACK, "extract-8"),
        12..=15 => throughput(STACK, "extract-12"),
        _ => throughput(STACK, "extract"),
    };
    if layers == 4 {
        return measured;
    }
    // Match the measured swing at equal belt slot occupancy. The service
    // table is normalized to a full hand of sixteen items.
    let delivered = if stacks == 0 { cap } else { stacks * layers };
    measured * 16. / hand_capacity(STACK) as f64 * delivered as f64 / calibrated as f64
}

pub(crate) fn discharge(rate: f64, limit: usize) -> (usize, f64) {
    let layers = allowed::stack_height();
    let cap = limit.min(hand_capacity(STACK));
    let maximal = if cap < layers {
        cap
    } else {
        cap / layers * layers
    };
    let count = (layers..=maximal)
        .step_by(layers)
        .find(|&n| rate <= extract_capacity(n))
        .unwrap_or(maximal);
    (count, extract_capacity(count))
}

pub(crate) fn product_slots(item: &str, rate: f64, limit: usize) -> Value {
    if output(item) != STACK {
        return json!({});
    }
    let (n, _) = discharge(rate, limit);
    if n < limit.min(hand_capacity(STACK)) {
        json!({"override_stack_size":n})
    } else {
        json!({})
    }
}

#[cfg(test)]
mod tests;

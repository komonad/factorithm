//! Size direct inventory contacts for a multi-ingredient consumer.
//! A stack arm waits for a full hand. Assign it an exclusive commodity
//! so it cannot hold a scarce ingredient while the next one runs out.
use super::{allowed, hand_capacity, throughput};
use crate::board::{BULK, STACK};
use crate::catalog::Rates;
use crate::plan::EPS;

#[derive(Clone, Debug)]
pub(crate) struct Pickup {
    pub kind: &'static str,
    pub filters: Vec<String>,
}

impl Pickup {
    pub fn attributes(&self) -> serde_json::Value {
        let filters=self.filters.iter().enumerate().map(|(i,s)|
            serde_json::json!({"index":i+1,"name":s,"quality":"normal","comparator":"="})
        ).collect::<Vec<_>>();
        serde_json::json!({"use_filters":true,"filters":filters})
    }
}

/// Assign each large stream a distinct pickup. All material beyond the
/// primary streams can use the remaining time of any bulk arm. The
/// bottleneck is the largest private load or the common pool's average.
pub(crate) fn inventory_pickups(
    fresh: &Rates,
    contacts: usize,
    utilization: f64,
) -> Option<Vec<Pickup>> {
    let mut rates = fresh.iter().filter(|(_, v)| **v > EPS).collect::<Vec<_>>();
    rates.sort_by(|a, b| b.1.total_cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let slots = contacts.min(rates.len());
    if slots == 0 {
        return None;
    }
    let mut best = None;
    for exclusive in 0..=slots {
        if exclusive == slots && exclusive < rates.len() {
            continue;
        }
        if (exclusive > 0 && !allowed(STACK)) || (exclusive < slots && !allowed(BULK)) {
            continue;
        }
        let mut peak = 0f64;
        if exclusive > 0 {
            if rates[..exclusive].iter().any(|(k, q)| {
                crate::catalog::data().stack(k) < hand_capacity(STACK)
                    || **q < hand_capacity(STACK) as f64
            }) {
                continue;
            }
            peak = *rates[0].1 / throughput(STACK, "direct");
        }
        if exclusive < slots {
            if 1 + rates.len() - slots > crate::catalog::data().inserters[BULK].filters {
                continue;
            }
            let pool = rates[exclusive..].iter().map(|(_, q)| **q).sum::<f64>()
                / (slots - exclusive) as f64;
            peak = peak.max(pool.max(*rates[exclusive].1) / throughput(BULK, "direct"));
        }
        if peak > utilization + EPS {
            continue;
        }
        let key = ((peak * 1_000_000.).ceil() as u64, exclusive);
        if best.is_none_or(|old| key < old) {
            best = Some(key);
        }
    }
    let (_, exclusive) = best?;
    Some(
        (0..slots)
            .map(|j| {
                let mut filters = vec![rates[j].0.clone()];
                let kind = if j < exclusive {
                    STACK
                } else {
                    filters.extend(rates[slots..].iter().map(|(k, _)| (*k).clone()));
                    BULK
                };
                Pickup { kind, filters }
            })
            .collect(),
    )
}

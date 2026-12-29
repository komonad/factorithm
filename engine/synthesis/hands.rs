//! Per-hand throughput is measured in the placement mode used at the contact.
use super::*;
use crate::inserters::product_slots;
#[cfg(test)]
use crate::inserters::throughput;

#[derive(Clone, Debug)]
pub(super) struct Hand {
    pub kind: &'static str,
    pub filter: Option<String>,
}

#[derive(Clone)]
pub(super) struct Pickup {
    pub hands: Vec<Hand>,
    pub peak: f64,
}

pub(super) fn choose(mode: &str, loads: &[(&str, f64)], available: usize, policy: &Policy) -> Option<Pickup> {
    if available == 0 {
        return None;
    }
    let mixed = loads.len() > 1;
    let mut best = None;
    for (arm, price) in [(BULK, 4), (STACK, 9), ("fast-inserter", 2), ("inserter", 1)] {
        let cap = crate::inserters::hand_capacity(arm);
        let economical = policy.objective == "cost" && !crate::inserters::allowed(STACK);
        if !crate::inserters::allowed(arm)
            || data().inserters.get(arm).is_none_or(|spec|
                spec.reach()!=Some(1) || (mixed && spec.wait_for_full_hand)
                || (mode=="feed-filtered" && spec.filters==0))
            || (mode == "extract"
                && !economical
                && arm != crate::inserters::output(loads.first()?.0))
        {
            continue;
        }
        let speed =
            crate::inserters::speed(arm, mode) * policy.hand_use * if mixed { 0.76 } else { 1. };
        let effort = loads
            .iter()
            .map(|&(k, q)| q * cap as f64 / data().stack(k).min(cap) as f64)
            .sum::<f64>();
        let n = ((effort / speed - EPS).ceil() as usize).max(1);
        if n > available {
            continue;
        }
        let score = if policy.objective == "cost" {
            (n * price, n)
        } else {
            (n, usize::from(arm == STACK))
        };
        let key = (score, -(speed * 1_000.).round() as i64);
        if best.as_ref().is_none_or(|(old, _)| key < *old) {
            let hand = Hand {
                kind: arm,
                filter: None,
            };
            best = Some((
                key,
                Pickup {
                    hands: vec![hand; n],
                    peak: effort / (speed * n as f64),
                },
            ));
        }
    }
    best.map(|(_, v)| v)
}

pub(super) fn pickup(loads: &[(&str, f64)], available: usize, policy: &Policy) -> Option<Pickup> {
    let shared = choose("feed", loads, available, policy);
    if loads.len() == 1 {
        return shared;
    }
    if let Some(q) = &shared {
        if q.hands.len() < loads.len()
            || (q.peak * policy.margin <= 1.
                && (policy.objective != "arms" || q.hands.len() == loads.len()))
        {
            return shared;
        }
    }
    let budget = shared.as_ref().map_or(available, |v| v.hands.len());
    let mut used = Vec::new();
    let mut peak = 0f64;
    let mut sorted = loads.to_vec();
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (name, q) in sorted {
        let Some(group) = choose(
            "feed-filtered",
            &[(name, q * policy.margin)],
            budget - used.len(),
            policy,
        ) else {
            return shared;
        };
        peak = peak.max(group.peak / policy.margin);
        used.extend(group.hands.into_iter().map(|h| Hand {
            filter: Some(name.into()),
            ..h
        }));
    }
    Some(Pickup { hands: used, peak })
}

pub(super) fn place(
    b: &mut Board,
    pads: &[P],
    travel: u8,
    group: &Pickup,
    names: &[&str],
) -> Option<()> {
    if pads.len() < group.hands.len() {
        return None;
    }
    for (&p, hand) in pads.iter().zip(&group.hands) {
        let mut attrs = json!({});
        if let Some(k) = &hand.filter {
            attrs["use_filters"] = json!(true);
            attrs["filters"] = json!([{"index":1,"name":k,"quality":"normal","comparator":"="}]);
        }
        b.add(hand.kind, p, (travel + 2) % 4, attrs).ok()?;
        for &k in names {
            if hand.filter.as_deref().is_none_or(|f| f == k) {
                b.tag(p, k);
            }
        }
    }
    Some(())
}

pub(super) fn transfer(
    b: &mut Board,
    pads: &[P],
    travel: u8,
    item: &str,
    rate: f64,
    policy: &Policy,
    output: Option<&Plan>,
) -> Option<usize> {
    let mode = if output.is_some() {
        "extract"
    } else {
        "direct"
    };
    let group = choose(mode, &[(item, rate)], pads.len(), policy)?;
    place(b, pads, travel, &group, &[item])?;
    if let Some(plan) = output {
        if policy.flexible && pads.len() > group.hands.len() && travel.is_multiple_of(2) {
            b.hands
                .push((pads[..group.hands.len()].to_vec(), pads.to_vec()));
        }
        let per_hand = rate / group.hands.len() as f64;
        // Steady producers naturally refill a full hand. Bound waiting time
        // only when the target or a slow intermediate would leave one idle.
        let limit = data().stack(item).min(16);
        let full = plan
            .outputs_s
            .get(item)
            .map_or(2. * per_hand + EPS >= limit as f64, |&q| {
                q + EPS >= data().belt_rate(item) || per_hand >= 32.
            });
        if full {
            return Some(group.hands.len());
        }
        let attrs = product_slots(item, per_hand / policy.hand_use, limit);
        if let Some(n) = attrs.get("override_stack_size") {
            for p in pads.iter().take(group.hands.len()) {
                b.entities[b.occ[p]].attrs["override_stack_size"] = n.clone();
            }
        }
    }
    Some(group.hands.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measured_modes_have_independent_limits() {
        assert_eq!(throughput(STACK, "direct"), 120.);
        assert_eq!(throughput(STACK, "extract"), 80.);
        assert_eq!(throughput(BULK, "feed"), 72.);
    }
}

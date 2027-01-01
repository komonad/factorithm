//! A pair of intake recyclers can discharge into different tiles of the
//! same receiver. One intake also takes the returned products. Price the
//! complete alternating sequence, including every surviving item.

use super::*;
use crate::board::STACK;
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub(crate) struct Port {
    pub items: Vec<String>,
    pub arm: &'static str,
}

#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub ports: [Option<Port>; 4],
    pub returning: Vec<String>,
    pub stacked: bool,
    pub separate: Option<Port>,
    pub rate: f64,
    pub arms: usize,
    pub capacity: f64,
}

struct Item {
    name: String,
    rate: f64,
    guarded: bool,
    cost: [f64; 2],
    returns: f64,
    work: f64,
    next: BTreeSet<String>,
    returned: BTreeSet<String>,
    expands: bool,
    self_return: bool,
}

impl Item {
    fn new(job: &Job, k: &str, rate: f64, guarded: bool) -> Option<Self> {
        let mut stages = [Rates::new(), Rates::new()];
        super::super::super::expand(job, k, [1., 0.], &mut Vec::new(), &mut stages).ok()?;
        let cost = [0, 1].map(|j| {
            stages[j]
                .iter()
                .map(|(name, q)| q * seconds(job, &format!("{name}-recycling"), RECYCLER, 3))
                .sum::<f64>()
        });
        let key = format!("{k}-recycling");
        let r = &job.rules().recipes[&key];
        let next = r
            .outputs
            .iter()
            .map(|(k, _)| k.clone())
            .collect::<BTreeSet<_>>();
        Some(Self {
            name: k.into(),
            rate,
            guarded,
            cost,
            returns: (stages[0].values().sum::<f64>() - 1.).max(0.),
            work: seconds(job, &key, RECYCLER, 3),
            self_return: next.contains(k),
            returned: stages[0].keys().cloned().collect(),
            next,
            expands: r.outputs.iter().any(|(_, n)| *n > 1.),
        })
    }
}

#[derive(Clone, Copy, Default)]
struct Cut {
    cost: f64,
    groups: usize,
    mask: usize,
}

fn price(items: &[&Item], bulk: f64, stack: f64) -> Option<f64> {
    let first = items.iter().map(|e| e.rate * e.cost[0]).sum::<f64>();
    let second = items.iter().map(|e| e.rate * e.cost[1]).sum::<f64>();
    let returned = items.iter().map(|e| e.rate * e.returns).sum::<f64>();
    let total = items.iter().map(|e| e.rate).sum::<f64>();
    let fans = items.iter().filter(|e| e.expands).count();
    let heavy = items
        .iter()
        .any(|e| e.work * bulk > 1. && e.rate > bulk / 30.);
    let unguarded = items.iter().all(|e| !e.guarded);
    let supply = if unguarded && !heavy { stack } else { bulk };
    let arms = items
        .iter()
        .map(|e| (e.rate / (supply * 0.8)).ceil().max(1.) as usize)
        .sum::<usize>();
    let small = items
        .iter()
        .filter(|e| !e.guarded && e.rate < bulk / 3.)
        .count();
    let inlet = items.iter().map(|e| e.rate * e.work).sum::<f64>();
    // One intake serves the return chest. The other receives the entire
    // fresh stream when the co-product expands on the second stage.
    if fans > 0
        && !items.iter().any(|e| e.self_return)
        && (inlet > 0.85 || arms > 2 || total > bulk * 0.75)
    {
        return None;
    }
    if fans == 0
        && items
            .iter()
            .filter(|u| u.work * bulk > 1.)
            .any(|u| u.rate * u.work > 0.45)
        && items.len() > 1
    {
        return None;
    }
    if fans > 1
        || arms > 4 + small.saturating_sub(1)
        || first > 1.85
        || second > 0.94
        || returned > stack * 0.84
        || total > 2. * stack
        || heavy && items.len() > 2
    {
        return None;
    }
    let mixed_penalty = if !unguarded && items.iter().any(|e| !e.guarded && e.rate >= bulk / 3.) {
        1.
    } else {
        0.
    };
    let high = if !unguarded
        && items
            .iter()
            .filter(|e| e.guarded && e.rate > bulk * 0.55)
            .count()
            > 0
    {
        1.
    } else {
        0.
    };
    let downstream = items.iter().flat_map(|e|&e.next).collect::<BTreeSet<_>>();
    let independent = items.iter().filter(|v| !v.expands && !items.iter().any(|u|u.expands&&u.next.contains(&v.name))).count();
    let split_cost = if fans>0 { (downstream.len()+independent) as f64 } else {0.};
    let collision = items
        .iter()
        .enumerate()
        .map(|(j, a)| {
            items[..j]
                .iter()
                .map(|b| {
                    let linked = a.next.contains(&b.name) || b.next.contains(&a.name);
                    let distance = (a.work / b.work).ln().abs();
                    let policy = f64::from(a.guarded != b.guarded);
                    let layers = f64::from(a.self_return != b.self_return);
                    (distance + policy * 1.6 + layers * 0.2 - 4. * f64::from(linked))
                        * a.rate.min(b.rate).min(bulk * 0.3)
                        / bulk
                })
                .sum::<f64>()
        })
        .sum::<f64>();
    Some(
        first * first / 4.
            + second * second
            + (returned / stack).powi(2)
            + (total / (2. * stack)).powi(2)
            + split_cost + collision
            + mixed_penalty
            + high * 0.04,
    )
}

fn partition(rest: usize, prices: &[Option<f64>], memo: &mut [Option<Cut>]) -> Cut {
    if rest == 0 {
        return Cut::default();
    }
    if let Some(best) = memo[rest] {
        return best;
    }
    let mut best = Cut {
        cost: f64::INFINITY,
        groups: 5,
        mask: 0,
    };
    let mut mask = rest;
    let anchor = 1 << rest.trailing_zeros();
    while mask != 0 {
        if mask & anchor != 0 {
            if let Some(c) = prices[mask] {
                let child = partition(rest ^ mask, prices, memo);
                if child.groups < 4
                    && (child.groups + 1 < best.groups
                        || child.groups + 1 == best.groups && child.cost + c < best.cost)
                {
                    best = Cut {
                        cost: child.cost + c,
                        groups: child.groups + 1,
                        mask,
                    };
                }
            }
        }
        mask = (mask - 1) & rest;
    }
    memo[rest] = Some(best);
    best
}

fn contacts(mut items: Vec<&Item>, bulk: f64, stack: f64) -> Option<Group> {
    items.sort_by(|a, b| b.rate.total_cmp(&a.rate).then(a.name.cmp(&b.name)));
    let returning = items
        .iter()
        .flat_map(|u| u.returned.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let rate = items.iter().map(|e| e.rate).sum::<f64>();
    let returned = items.iter().map(|e| e.rate * e.returns).sum::<f64>();
    let mut ports: [Option<Port>; 4] = Default::default();
    let single = |v: &Item, arm| {
        Some(Port {
            arm,
            items: vec![v.name.clone()],
        })
    };
    let mut separate=None;
    let capacity = if let Some(big) = items.iter().find(|e| e.expands) {
        let other = items.iter().find(|e| e.name != big.name);
        ports[2] = single(big, BULK);
        if let Some(aux) = other {
            ports[3] = single(aux, BULK);
            if aux.self_return && aux.work * bulk > 1. {
                // A slow survivor must stay drainable when returns fill
                // the first intake. Give it a closed two-machine path.
                separate=single(aux,BULK);
                ports[1] = single(aux, BULK);
                ports[3] = single(big, BULK);
            }
        }
        bulk
    } else {
        let fast = items
            .iter()
            .all(|e| !e.guarded && e.rate >= hand_capacity(STACK) as f64);
        let (arm, speed) = if fast { (STACK, stack) } else { (BULK, bulk) };
        let mut n = 0;
        let mut spare = Vec::new();
        let mut spare_rate = 0.;
        for e in &items {
            if !e.guarded && e.rate < bulk / 3. && spare_rate + e.rate < bulk * 0.7 {
                spare.push(e.name.clone());
                spare_rate += e.rate;
                continue;
            }
            let count = (e.rate / (speed * if fast { 0.8 } else { 0.7 }))
                .ceil()
                .max(1.) as usize;
            for _ in 0..count {
                *ports.get_mut(n)? = single(e, arm);
                n += 1;
            }
        }
        if !spare.is_empty() {
            *ports.get_mut(n)? = Some(Port {
                items: spare,
                arm: BULK,
            });
        }
        speed
    };
    if ports[3].as_ref().is_some_and(|u|u.items.len()>1){ports.swap(2,3);}
    let arms = ports.iter().flatten().count();
    let stacked = returned > bulk * 0.6
        || items.iter().any(|e| e.expands) && !items.iter().any(|e| e.self_return);
    if stacked && ports[0].is_some() {
        return None;
    }
    Some(Group {
        ports,
        returning,
        stacked,
        separate,
        rate,
        arms,
        capacity,
    })
}

pub(super) fn allocate(job: &Job, rates: &Rates, guards: &Map<usize>) -> Option<(Vec<Group>, f64)> {
    let bulk = throughput(BULK, "direct");
    let stack = throughput(STACK, "direct");
    let items = rates
        .iter()
        .map(|(k, &q)| Item::new(job, k, q.max(0.), guards.contains_key(k)))
        .collect::<Option<Vec<_>>>()?;
    if items.len() > 14 || items.is_empty() {
        return None;
    }
    let count = 1 << items.len();
    let mut prices = vec![None; count];
    let members = |mask: usize| {
        items
            .iter()
            .enumerate()
            .filter_map(|(i, e)| (mask & (1 << i) != 0).then_some(e))
            .collect::<Vec<_>>()
    };
    for (mask, slot) in prices.iter_mut().enumerate().skip(1) {
        if mask.count_ones() > 5 {
            continue;
        }
        let subset = members(mask);
        *slot = price(&subset, bulk, stack);
    }
    let mut memo = vec![None; count];
    let mut rest = count - 1;
    let best = partition(rest, &prices, &mut memo);
    if best.groups > 4 {
        return None;
    }
    let mut groups = Vec::new();
    while rest != 0 {
        let mask = memo[rest]?.mask;
        groups.push(contacts(members(mask), bulk, stack)?);
        rest ^= mask;
    }
    groups.sort_by(|a,b|b.rate.total_cmp(&a.rate));
    // A separate pair shares its face with the two exposed intakes of
    // an expanding product. The return-only machine may extend past the
    // end of the stock, but every pickup has to land within the face.
    if let Some(i)=groups.iter().position(|g|g.separate.is_some()){
        let split=groups.remove(i);
        let j=groups.iter().position(|g|g.ports[..2].iter().all(Option::is_none))?;
        let adjacent=groups.remove(j);
        if groups.len()%2!=0{return None;}
        groups.extend([adjacent,split]);
    }
    Some((groups, best.cost))
}

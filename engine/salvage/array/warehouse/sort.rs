//! Assign indivisible products to pickup faces. Every feasible
//! subset has a complete integer equipment schedule before belt assignment.
use super::*;
use crate::salvage::overflow::Schedule;
use std::collections::BTreeMap;

pub(super) struct Streams {
    pub groups: [Rates; 4],
    pub steady: [Rates; 4],
    pub limit: String,
    pub reserve: Rates,
}

#[derive(Clone, Copy, Default)]
struct Pattern {
    machines: usize,
    width: i32,
    objective: f64,
    bins: [usize; 4],
}

impl Pattern {
    fn better(&self, other: &Self) -> bool {
        (self.machines, self.width) < (other.machines, other.width)
            || (self.machines, self.width) == (other.machines, other.width)
                && self.objective < other.objective
    }
}

struct Distributor<'a> {
    job: &'a Job,
    items: &'a [(String, f64)],
    steady: Rates,
    savings: Rates,
    prices: BTreeMap<usize, Option<(usize, i32)>>,
    rates: Vec<f64>,

    capacity: [f64; 4],
    memo: BTreeMap<(usize, usize), Option<Pattern>>,
}
impl Distributor<'_> {
    fn flows(&self, mask: usize) -> (Rates, Rates) {
        let mut peak = Rates::new();
        let mut steady = Rates::new();
        for (i, (k, q)) in self.items.iter().enumerate() {
            if mask & (1 << i) != 0 {
                peak.insert(k.clone(), *q);
                if let Some(&v) = self.steady.get(k) {
                    steady.insert(k.clone(), v);
                }
            }
        }
        (peak, steady)
    }

    // The terminal pair, pickup arms and manufacturing loops are physical
    // decisions. Pricing every feasible subset once includes the rounding
    // cost of splitting the same service over several independent belts.
    fn price(&mut self, mask: usize) -> Option<(usize, i32)> {
        if let Some(&cost) = self.prices.get(&mask) {
            return cost;
        }
        let (peak, steady) = self.flows(mask);
        let charge = Schedule::guided(&peak, &steady, self.job, 11, &self.savings)
            .ok()
            .map(|s| s.charge(self.job))
            .map(|v| (v.devices, v.size.0));
        self.prices.insert(mask, charge);
        charge
    }

    fn search(&mut self, i: usize, rest: usize) -> Option<Pattern> {
        if let Some(&row) = self.memo.get(&(i, rest)) {
            return row;
        }
        let mut best = None;
        if self.rates[rest] <= self.capacity[i..].iter().sum::<f64>() + EPS {
            let mut mask = rest;
            while mask != 0 {
                let remaining = rest ^ mask;
                if self.rates[mask] <= self.capacity[i] + EPS
                    && remaining.count_ones() as usize >= 3 - i
                    && (i == 0 || mask & (1 << rest.trailing_zeros()) != 0)
                    && (i != 3 || remaining == 0)
                {
                    let path = if i == 3 {
                        Some(Pattern::default())
                    } else {
                        self.search(i + 1, remaining)
                    };
                    if let Some((mut chosen, (machines, width))) =
                        path.and_then(|p| self.price(mask).map(|c| (p, c)))
                    {
                        let load = self.rates[mask] / self.capacity[i];
                        chosen.machines += machines;
                        chosen.width += width;
                        chosen.objective += load * load;
                        if best.as_ref().is_none_or(|p: &Pattern| chosen.better(p)) {
                            chosen.bins[i] = mask;
                            best = Some(chosen);
                        }
                    }
                }
                if i == 3 {
                    break;
                }
                mask = (mask - 1) & rest;
            }
        }
        self.memo.insert((i, rest), best);
        best
    }
}

pub(super) fn limiting(net:&Network<'_>,draw:&Rates,groups:usize)->Answer<(f64,String)>{
    let nominal = net.root.runs_s / groups as f64;
    let mut labels = net
        .root
        .outputs
        .iter()
        .filter_map(|(k, &product)| {
            let rate = draw.get(k).copied()?;
            Some((k, rate / (product * nominal), product))
        })
        .collect::<Vec<_>>();
    labels.sort_by(|a, b| ((b.1*1e8).round()).total_cmp(&(a.1*1e8).round()).then_with(|| a.2.total_cmp(&b.2)));
    let limit = labels.first().ok_or("分拣井缺少生产用途")?.0.clone();
    Ok((nominal,limit))
}

pub(super) fn partition(
    job: &Job,
    net: &Network<'_>,
    draw: &Rates,
    groups: usize,
    cap: f64,
    phase: usize,
) -> Answer<Streams> {
    let db = crate::catalog::data();
    let hand = crate::inserters::hand_capacity(STACK) as f64;
    let (nominal,limit)=limiting(net,draw,groups)?;
    let mut reserve = Rates::new();
    let mut items = Vec::new();
    let mut steady = Rates::new();
    for (k, &product) in &net.root.outputs {
        let rate = draw.get(k).copied().unwrap_or_default();
        if rate > product * cap + EPS {
            return Err(format!("分拣井供给量不足 · {k}"));
        }
        if k == &limit {
            continue;
        }
        if product * nominal - rate <= EPS {
            if product * cap - rate > EPS {
                items.push((k.clone(), product * cap - rate));
            }
            reserve.insert(k.clone(), (2. * rate).ceil().max(2. * hand));
            continue;
        }
        steady.insert(k.clone(), product * nominal - rate);
        let stock = if rate > 0. { 2. * hand } else { hand };
        reserve.insert(k.clone(), stock);
        items.push((k.clone(), product * cap - rate));
    }
    items.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let n = items.len();
    if !(4..=14).contains(&n) {
        return Err("余料通道与混料库存不匹配".into());
    }
    let count = 1usize << n;
    let mut rates = vec![0.; count];

    for mask in 1..count {
        let j = mask.trailing_zeros() as usize;
        rates[mask] = rates[mask ^ (1 << j)] + items[j].1;
    }
    let savings = net.factory.solver["recovery"]["manufacturing"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some((
                s["recipe"].as_str()?.to_string(),
                s["saved_per_run"].as_f64()?,
            ))
        })
        .collect();
    let line = items
        .iter()
        .map(|(k, _)| db.belt_rate(k))
        .fold(f64::INFINITY, f64::min);
    let swing = crate::inserters::throughput(STACK, "extract").min(line / 2.);
    // Only one lane receives the central axial drop. The opposite
    // lane is supplied by a single lateral arm.
    let full = (line / 2. + swing).min(3. * swing);
    let mut search = Distributor {
        items: &items,
        rates,
        steady,
        job,
        savings,
        prices: BTreeMap::new(),
        capacity: [swing, full, full, full],
        memo: BTreeMap::new(),
    };
    let mut bins = search
        .search(0, count - 1)
        .ok_or("余料分组超出分拣井出料能力")?
        .bins;
    bins[1..].rotate_left(phase % 3);
    if phase % 6 >= 3 {
        bins[1..].reverse();
    }
    let groups = bins.map(|mask| search.flows(mask).0);
    let steady = bins.map(|mask| search.flows(mask).1);
    Ok(Streams {
        groups,
        steady,
        limit,
        reserve,
    })
}

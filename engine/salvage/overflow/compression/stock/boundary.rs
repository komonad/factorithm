//! Assign work to the exposed faces of a single inventory. The automatic
//! reverse machine supplies ingredients back to its own assembler. Reserve
//! transport only for fresh material that neither station can use.
use super::*;
use crate::board::STACK;
use crate::salvage::overflow::Schedule;

pub(crate) struct Contract {
    pub assembly: Form,
    pub pickups: Vec<crate::inserters::Pickup>,
    pub pair: String,
    pub fast: Vec<String>,
    pub returns: Vec<String>,
    pub vents: Vec<Rates>,
    pub steady: Vec<Rates>,
}

struct Partition {
    price: (usize, i32, u64),
    masks: Vec<usize>,
}

fn vents(job: &Job, peak: &Rates, steady: &Rates, prefer: usize, arms: usize) -> Option<Partition> {
    let n = peak.len();
    if !(arms..=12).contains(&n) {
        return None;
    }
    let end = (1 << n) - 1;
    let limit = throughput(STACK, "extract").min(job.rules().belt_rate(peak.keys().next()?) / 2.);
    let mut price = vec![None; end + 1];
    for (mask, v) in price.iter_mut().enumerate().skip(1) {
        let mix = subset(peak, peak, mask);
        let total = mix.values().sum::<f64>();
        if total > limit * job.utilization.min(0.95) + EPS {
            continue;
        }
        let available = subset(peak, steady, mask);
        let Ok(program) = Schedule::plan(&mix, &available, job, 11) else {
            continue;
        };
        let charge = program.charge(job);
        *v = Some((charge.devices, charge.size, total / limit));
    }
    // One unshared axial contact, two independent filtered pickups.
    let mut best: Option<Partition> = None;
    if arms == 2 {
        price[0] = Some((0, crate::board::P(0, 0), 0.));
    }
    for i in 0..if arms == 3 { n } else { 1 } {
        let branch = if arms == 3 { 1 << i } else { 0 };
        let Some((a, sa, qa)) = price[branch] else {
            continue;
        };
        let rest = end ^ branch;
        let mut left = (rest - 1) & rest;
        while left != 0 {
            let right = rest ^ left;
            if let (Some((b, sb, qb)), Some((c, sc, qc))) = (price[left], price[right]) {
                let area = sa.area() + sb.area() + sc.area();
                let pressure = qb * qb + qc * qc + qa * qa;
                let key = (a + b + c, area, (pressure * 10000.) as u64);
                if best.as_ref().is_none_or(|p| key < p.price) {
                    let masks = if (sb.0 > sc.0) == (prefer % 2 == 0) {
                        [right, left, branch]
                    } else {
                        [left, right, branch]
                    };
                    best = Some(Partition {
                        price: key,
                        masks: masks[..arms].to_vec(),
                    });
                }
            }
            left = (left - 1) & rest;
        }
    }
    best
}

fn subset(keys: &Rates, q: &Rates, mask: usize) -> Rates {
    keys.keys()
        .enumerate()
        .filter_map(|(i, k)| {
            if mask & (1 << i) == 0 {
                return None;
            }
            q.get(k).map(|&v| (k.clone(), v))
        })
        .collect()
}

// Both front recyclers eject into one return machine. Its survivors
// pass through the second front machine, so their load cannot be split.
fn feeders(
    job: &Job,
    pool: &[(String, f64)],
    draw: &Rates,
    margin: f64,
) -> Option<(Vec<String>, Vec<String>)> {
    let mut survivors = std::collections::BTreeSet::new();
    let mut work = Vec::new();
    let mut recirculated = 0.;
    let mut returned = 0.;
    let mut behind = 0.;
    for (name, q) in pool {
        let q = q + draw.get(name).copied().unwrap_or_default();
        let mut path = [Rates::new(), Rates::new()];
        super::super::super::expand(job, name, [q, 0.], &mut Vec::new(), &mut path).ok()?;
        let effort = |k: &str, v: f64| v * seconds(job, &format!("{k}-recycling"), RECYCLER, 2);
        let first = effort(name, q);
        work.push(first);
        recirculated += path[0].iter().map(|(k, &v)| effort(k, v)).sum::<f64>() - first;
        behind += path[1].iter().map(|(k, &v)| effort(k, v)).sum::<f64>();
        returned += path[0].values().sum::<f64>() - q;
        for (k, &amount) in &path[0] {
            let fresh = if k == name { q } else { 0. };
            if amount > fresh + EPS {
                survivors.insert(k.clone());
            }
        }
    }
    if behind > margin || returned > margin * throughput(BULK, "direct") {
        return None;
    }
    let mut best = None;
    let n = pool.len();
    for mask in 1..1usize << n {
        if mask.count_ones() as usize != n - 2 {
            continue;
        }
        let mut costs = [0., recirculated];
        let mut groups = [Vec::new(), Vec::new()];
        for (i, (k, _)) in pool.iter().enumerate() {
            let side = usize::from(mask & (1 << i) == 0);
            costs[side] += work[i];
            groups[side].push(k.clone());
        }
        let peak = costs[0].max(costs[1]);
        if peak > margin {
            continue;
        }
        let price = (peak * 1_000_000.).ceil() as u64;
        if best.as_ref().is_none_or(|(p, _)| price < *p) {
            best = Some((price, groups.into_iter().flatten().collect()));
        }
    }
    best.map(|(_, order)| (order, survivors.into_iter().collect()))
}

pub(crate) fn face(
    job: &Job,
    peak: &Rates,
    steady: &Rates,
    draw: &Rates,
    paired: &[&str],
    phase: usize,
) -> Answer<Contract> {
    let cap = throughput(STACK, "direct");
    let headroom = job.utilization.min(0.90);
    let db = job.rules();
    let mut best = None;
    let mut feasible=[0usize;5];
    let mut tried = std::collections::BTreeSet::new();
    let mut options = alternatives(job, steady);
    options.sort_by(|a, b| b.gain.total_cmp(&a.gain));
    for op in options {
        feasible[0]+=1;
        let mut assembly = op.form;
        let c = &mut assembly.contract;
        let supply = c
            .fresh_s
            .iter()
            .map(|(k, &q)| steady[k] / q)
            .fold(f64::INFINITY, f64::min);
        let speed = c.capacity_s.min(3. * cap / op.gross).min(1. / op.cycle);
        let runs = supply.min(speed * headroom);
        if runs <= EPS {
            continue;
        }
        c.capacity_s = speed;
        c.runs_s = runs;
        c.product_s *= runs;
        for q in c.fresh_s.values_mut().chain(c.returned_s.values_mut()) {
            *q *= runs;
        }
        let Some(pickups) = crate::inserters::inventory_pickups(&c.fresh_s, 3, headroom) else {
            continue;
        };
        feasible[1]+=1;
        let mut left = peak.clone();
        let mut regular = steady.clone();
        for (k, q) in &c.fresh_s {
            *left.get_mut(k).unwrap() -= q;
            *regular.get_mut(k).unwrap() -= q;
        }
        regular.retain(|_, v| *v > EPS);
        let c = &assembly.contract;
        for &pair in paired {
            let Some(&rate) = left.get(pair) else {
                continue;
            };
            if rate > cap * 2. * headroom || !c.fresh_s.contains_key(pair) {
                continue;
            }
            let mut path = [Rates::new(), Rates::new()];
            if super::super::super::expand(job, pair, [rate, 0.], &mut Vec::new(), &mut path)
                .is_err()
            {
                continue;
            }
            if path.iter().any(|stage| {
                stage
                    .iter()
                    .any(|(k, _)| db.recipes[&format!("{k}-recycling")].outputs.len() != 1)
                    || stage
                        .iter()
                        .map(|(k, q)| q * seconds(job, &format!("{k}-recycling"), RECYCLER, 2))
                        .sum::<f64>()
                        > headroom
            }) {
                continue;
            }
            feasible[2]+=1;
            let mut pool = left
                .iter()
                .filter(|(k, q)| {
                    k.as_str() != pair
                        && !c.fresh_s.contains_key(*k)
                        && **q <= cap * headroom
                        && **q >= hand_capacity(STACK) as f64
                        && db
                            .recipes
                            .get(&format!("{k}-recycling"))
                            .is_some_and(|r| r.outputs.len() == 1)
                        && seconds(job, &format!("{k}-recycling"), RECYCLER, 2) * **q < headroom
                })
                .map(|(k, &q)| (k.clone(), q))
                .collect::<Vec<_>>();
            pool.sort_by(|a, b| b.1.total_cmp(&a.1));
            if pool.len() < 3 {
                continue;
            }
            let paired_hands = (rate / (cap * headroom)).ceil().max(1.) as usize;
            // Each reactor exposes two independent inbound contacts. The
            // process with the shared return also feeds the finished product
            // back to its assembler and occupies one extra lateral tile.
            for count in 3..=(5 - paired_hands).min(pool.len()) {
                let Some((fast, returns)) = feeders(job, &pool[..count], draw, headroom) else {
                    continue;
                };
                feasible[3]+=1;
                let mut tail = left.clone();
                tail.remove(pair);
                for k in &fast {
                    tail.remove(k);
                }
                let outlets = 6 - count;
                if tail.values().sum::<f64>() > outlets as f64 * throughput(STACK, "extract") {
                    continue;
                }
                let tag = tail
                    .iter()
                    .map(|(k, q)| (k.clone(), q.to_bits()))
                    .collect::<Vec<_>>();
                if !tried.insert(tag) {
                    continue;
                }
                feasible[4]+=1;
                let Some(part) = vents(job, &tail, &regular, phase, outlets) else {
                    continue;
                };
                let charge = part.price.0 as f64 + tail.values().sum::<f64>() / cap;
                let key = (
                    (charge * 1000.).round() as usize,
                    part.price.1,
                    part.price.2,
                );
                let contract = Contract {
                    assembly: assembly.clone(),
                    pickups: pickups.clone(),
                    pair: pair.into(),
                    fast,
                    returns,
                    vents: part
                        .masks
                        .iter()
                        .map(|&m| subset(&tail, &tail, m))
                        .collect(),
                    steady: part
                        .masks
                        .iter()
                        .map(|&m| subset(&tail, &regular, m))
                        .collect(),
                };
                #[cfg(not(target_arch = "wasm32"))]
                if std::env::var_os("FBG_STAGE_TRACE").is_some() {
                    eprintln!(
                        "face candidate {} {key:?} {runs:.2} {:?}",
                        assembly.recipe, contract.vents
                    );
                }
                if best.as_ref().is_none_or(|(s, _)| key < *s) {
                    best = Some((key, contract));
                }
            }
        }
    }

    best.map(|(_, v)| v).ok_or_else(|| {
        #[cfg(not(target_arch = "wasm32"))]
        if std::env::var_os("FBG_STAGE_TRACE").is_some() {
            eprintln!("inventory candidates {feasible:?}, draws {draw:?}, regular {steady:?}, peak {peak:?}");
        }
        let missing=["可逆合成配方","合成供料臂","独立回收对","并行回流","余料出料臂","余料分配"];
        format!("共享库存缺少可行的{}",missing[feasible.iter().position(|&n|n==0).unwrap_or(feasible.len())])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circulating_inventory_counts_secondary_products() {
        let job = Job::parse(r#"{"surface":"fulgora","per_min":{"iron-plate":1}}"#).unwrap();
        let pool = ["ice", "stone", "copper-cable"]
            .map(|name| (name.to_owned(), 1.));
        let (ordered, returns) = feeders(&job, &pool, &Rates::new(), 1.).unwrap();
        assert_eq!(ordered.len(), pool.len());
        assert!(returns.iter().any(|k| k == "copper-plate"));
        assert!(returns.iter().all(|k| k != "copper-cable"));
        assert!(returns.iter().any(|k| k == "ice"));
    }
}

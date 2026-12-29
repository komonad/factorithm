//! A raw pickup line may continue to another machine. Search over forests
//! of such paths. Once a tail is used, only its downstream residual can be
//! forwarded again, so no branch counts the same spare capacity twice.

use super::*;
use crate::placement::banks::{InletPolicy, Supply};

#[cfg(test)]
mod tests;

#[derive(Clone)]
struct Action {
    sources: Vec<usize>,
    target: usize,
    sizes: Vec<f64>,
}
#[derive(Clone)]
struct State {
    price: f64,
    actions: Vec<Action>,
    free: Vec<f64>,
    used: Vec<bool>,
}

fn distance(pins: &[Option<Tail>], to: Pin, ids: &[usize]) -> f64 {
    let pin = |i: usize| pins[i].unwrap().world;
    let cost = if ids.len() == 1 {
        f64::from(estimate(pin(ids[0]), to))
    } else {
        let mut cost = f64::from(span(ids.iter().copied().map(pin).chain([to])) + 9);
        if ids.len() > 2 {
            for pair in ids.chunks_exact(2) {
                cost += 0.55 * f64::from(pin(pair[0]).p.distance(pin(pair[1]).p)) + 5.;
            }
        }
        cost
    };
    cost - f64::from(to.p.0)
}

fn groups(
    ready: &[usize],
    free: &[f64],
    need: f64,
    lane: f64,
    collect: bool,
) -> Vec<(Vec<usize>, Vec<f64>)> {
    let mut result = Vec::new();
    let mut partial = Vec::new();
    for &i in ready {
        if free[i] + EPS >= need {
            result.push((vec![i], vec![free[i]]));
        } else {
            partial.push(i);
        }
    }
    let enough = |i: usize, j: usize| free[i].min(lane) + free[j].min(lane) + EPS >= need;
    for (q, &i) in partial.iter().enumerate() {
        for &j in &partial[q + 1..] {
            if enough(i, j) {
                result.push((vec![i, j], vec![free[i].min(lane), free[j].min(lane)]));
            }
        }
    }
    if !collect || partial.len() < 3 || need <= lane + EPS {
        return result;
    }
    // At most seven nearest tails are considered for a secondary merge.
    for len in [3, 4] {
        for ids in super::pairing::combinations(&partial, len) {
            if ids.iter().map(|&i| free[i]).sum::<f64>() + EPS < need
                || ids
                    .iter()
                    .enumerate()
                    .any(|(j, &a)| ids[j + 1..].iter().any(|&b| enough(a, b)))
            {
                continue;
            }
            for mut pair in super::pairing::combinations(&ids, 2) {
                if len == 4 && pair[0] != ids[0] {
                    continue;
                }
                let other = ids
                    .iter()
                    .copied()
                    .filter(|i| !pair.contains(i))
                    .collect::<Vec<_>>();
                pair.extend(other);
                let mut sizes = Vec::new();
                for group in pair.chunks(2) {
                    let sum = group.iter().map(|&i| free[i]).sum::<f64>();
                    sizes.extend(group.iter().map(|&i| free[i] * sum.min(lane) / sum));
                }
                if sizes.iter().sum::<f64>() + EPS >= need {
                    result.push((pair, sizes));
                }
            }
        }
    }
    result
}

fn preferred_load(mean: f64, capacity: f64) -> f64 {
    (capacity * 0.98).max(mean + (capacity - mean) * 0.25)
}

fn forest(
    need: &[f64],
    starts: &[Pin],
    tails: &[Option<Tail>],
    count: usize,
    capacity: f64,
    collect: bool,
    mut visit: impl FnMut(&[Action]),
) -> Vec<Action> {
    let n = need.len();
    let total = need.iter().sum::<f64>();
    if count == 0 || count >= n || total > capacity * count as f64 + EPS {
        return Vec::new();
    }
    let mean = total / count as f64;
    let cap = preferred_load(mean, capacity);
    let head = |i: usize| tails[i].map_or(0., |t| cap.min(t.capacity));
    let free = (0..n).map(|i| (head(i) - need[i]).max(0.)).collect();
    let mut states = vec![State {
        price: 0.,
        actions: Vec::new(),
        free,
        used: vec![false; n],
    }];
    let mut best = Vec::new();
    visit(&[]);
    for depth in 1..=n - count {
        let mut unique = BTreeMap::new();
        let mut next = Vec::<State>::new();
        for s in states {
            let ready = (0..n).filter(|&i| s.free[i] > EPS).collect::<Vec<_>>();
            for j in 0..n {
                if s.used[j] {
                    continue;
                }
                let price = |a: &[usize]| distance(tails, starts[j], a);
                let mut options = ready
                    .iter()
                    .copied()
                    .filter(|&i| i != j)
                    .collect::<Vec<_>>();
                if collect && options.len() > 7 {
                    options.sort_by(|&i, &k| price(&[i]).total_cmp(&price(&[k])));
                    options.truncate(7);
                }
                for (ids, sizes) in
                    groups(&options, &s.free, need[j], capacity / 2., collect)
                {
                    let mut free = s.free.clone();
                    let mut used = s.used.clone();
                    for &i in &ids {
                        free[i] = 0.;
                        used[i] = true;
                    }
                    free[j] = (sizes.iter().sum::<f64>().min(head(j)) - need[j]).max(0.);
                    used[j] = true;
                    let mut cost = s.price + price(&ids) + 4. * (ids.len() - 1) as f64;
                    if collect {
                        cost += s
                            .actions
                            .iter()
                            .filter(|a| a.sources.len() > 1 && ids.contains(&a.target))
                            .map(|a| need[a.target])
                            .sum::<f64>();
                    }
                    let key = (
                        used.clone(),
                        free.iter()
                            .map(|q| (q * 1e9).round() as i64)
                            .collect::<Vec<_>>(),
                    );
                    let id = *unique.entry(key).or_insert(next.len());
                    if id < next.len() && next[id].price <= cost {
                        continue;
                    }
                    let mut actions = s.actions.clone();
                    actions.push(Action {
                        sources: ids,
                        target: j,
                        sizes,
                    });
                    let item = State {
                        price: cost,
                        actions,
                        free,
                        used,
                    };
                    if id == next.len() {
                        next.push(item)
                    } else {
                        next[id] = item
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        next.sort_by(|a, b| a.price.total_cmp(&b.price));
        next.truncate(80);
        // Rebuilding an inlet network for every beam entry would dominate
        // search time. Keep several competing roots at each attainable depth.
        for state in next.iter().take(4) {
            visit(&state.actions);
        }
        if depth == n - count || next[0].price < 16. * depth as f64 {
            best = next[0].actions.clone();
        }
        states = next;
    }
    best
}

#[derive(Clone, Copy, Debug)]
struct Score {
    distance: f64,
    splitters: usize,
    peak: f64,
}

impl Score {
    fn dominates(self, other: Self) -> bool {
        self.distance <= other.distance
            && self.splitters <= other.splitters
            && self.peak <= other.peak
    }

    fn price(self, target: f64) -> f64 {
        // A splitter has the same transport weight as in the placement screen.
        // Charge a further splitter when no headroom remains on a busy branch.
        let saturation = (self.peak - target).max(0.) / (1. - target).max(EPS);
        self.distance + 13. * (self.splitters as f64 + saturation.min(1.))
    }
}

struct Evaluation<'a> {
    board: &'a Board,
    height: usize,
    count: usize,
    capacity: f64,
    tight: bool,
    policy: InletPolicy<'a>,
}

impl Evaluation<'_> {
    fn score(
        &self,
        need: &[f64],
        starts: &[Pin],
        tails: &[Option<Tail>],
        actions: &[Action],
    ) -> Option<Score> {
        let mut loads = need.to_vec();
        let mut peak = 0.0_f64;
        let mut length = 0.;
        // Price the actual load forwarded by a child, including all of its
        // descendants, before balancing its sources at the left interface.
        for a in actions.iter().rev() {
            let q = loads[a.target];
            let total = a.sizes.iter().sum::<f64>();
            if q > total + EPS || total <= EPS {
                return None;
            }
            let target = starts[a.target];
            length += distance(tails, target, &a.sources) + 4. * (a.sources.len() - 1) as f64;
            let mut furthest = target.p.0;
            for (&i, &part) in a.sources.iter().zip(&a.sizes) {
                let source = tails[i]?;
                furthest = furthest.max(source.world.p.0);
                loads[i] += q * part / total;
                peak = peak.max(loads[i] / source.capacity);
            }
            // A return run across the incoming trunk consumes a second channel
            // on the same vertical cuts. A shared return is counted once.
            length += f64::from(furthest - target.p.0);
            loads[a.target] = 0.;
        }
        let roots = loads
            .iter()
            .zip(starts)
            .filter(|(q, _)| **q > EPS)
            .map(|(&q, p)| (p.p, q * 240. / self.capacity))
            .collect::<Vec<_>>();
        let supply = Supply::prepare(&roots, self.count, self.tight, self.policy).ok()?;
        let (approach, splitters, bank_peak) =
            supply.estimate(self.board, self.height, self.policy.weight)?;
        peak = peak.max(bank_peak);
        if peak > 1. + EPS {
            return None;
        }
        // distance() subtracts the original inlet-to-consumer x span. All
        // candidates share that constant, including the unsplit baseline.
        Some(Score {
            distance: length + approach,
            splitters,
            peak,
        })
    }

    fn select(
        &self,
        need: &[f64],
        starts: &[Pin],
        tails: &[Option<Tail>],
        collect: bool,
    ) -> Vec<Action> {
        let mut frontier = Vec::<(Score, Vec<Action>)>::new();
        let fallback = forest(
            need,
            starts,
            tails,
            self.count,
            self.capacity,
            collect,
            |actions| {
                if !self.policy.optimize {
                    return;
                }
                let Some(score) = self.score(need, starts, tails, actions) else {
                    return;
                };
                if frontier.iter().any(|(s, _)| s.dominates(score)) {
                    return;
                }
                frontier.retain(|(s, _)| !score.dominates(*s));
                frontier.push((score, actions.to_vec()));
            },
        );
        let mean = need.iter().sum::<f64>() / (self.count as f64 * self.capacity);
        let target = preferred_load(mean, 1.);
        frontier
            .into_iter()
            .min_by(|(a, _), (b, _)| a.price(target).total_cmp(&b.price(target)))
            .map_or(fallback, |(_, plan)| plan)
    }
}

fn combine(
    g: &mut Graph,
    item: &str,
    rates: &[f64],
    z: Endpoint,
    out: &mut Vec<Endpoint>,
) -> Answer<()> {
    if rates.len() == 1 {
        out.push(z);
        return Ok(());
    }
    let mid = if rates.len() > 2 { 2 } else { 1 };
    let (a, b) = rates.split_at(mid);
    let id = merge(
        g,
        item,
        [(item, a.iter().sum()), (item, b.iter().sum())],
        json!({"residual":true,"branches":rates.len()}),
    )?;
    g.edges.push((at(id, 0), z));
    combine(g, item, a, at(id, 0), out)?;
    combine(g, item, b, at(id, 1), out)
}

pub(in crate::placement) fn apply(
    g: &mut Graph,
    b: &mut Board,
    size: P,
    offsets: &mut Vec<P>,
    policy: InletPolicy<'_>,
    saturated: Option<&BTreeSet<String>>,
    collect: bool,
    pickup_routes:usize,
) -> Answer<()> {
    let mut groups = BTreeMap::<String, Vec<Endpoint>>::new();
    for &z in &g.external {
        groups.entry(g.sink(z).name.clone()).or_default().push(z);
    }
    let reserved = reservations(g, offsets);
    let mut blocked = BTreeSet::new();
    for (i, c) in g.blocks.iter().enumerate() {
        if matches!(c.kind, "join" | "fork" | "goal") {
            continue;
        }
        blocked.extend(c.cell.inputs.iter().map(|v| v.pin.before() + offsets[i]));
        blocked.extend(c.cell.outputs.iter().map(|v| v.pin.next() + offsets[i]));
    }
    for (item, ports) in groups {
        let Some(&count) = policy.inlets.get(&item) else {
            continue;
        };
        if count >= ports.len() || saturated.is_some_and(|set| !set.contains(&item)) {
            continue;
        }
        let space = Space {
            board: b,
            size,
            reserved: reserved.clone(),
            offsets,
        };
        if pickup_routes>0 {
            if let Some(network)=pickups::plan(g,&space,&ports,count,&blocked,pickup_routes-1) {
                network.install(g,b,offsets,&ports,&mut blocked)?;
                continue;
            }
        }
        let mut claimed = BTreeSet::new();
        let mut tails = Vec::new();
        for &z in &ports {
            let t = if matches!(g.blocks[z.owner].kind, "join" | "fork" | "goal") {
                None
            } else {
                space.tail(g, z, true).filter(|p| {
                    let escape = p.world.next();
                    !blocked.contains(&escape) && claimed.insert(escape)
                })
            };
            tails.push(t);
        }
        let need = ports.iter().map(|&z| g.sink(z).rate).collect::<Vec<_>>();
        let starts = ports
            .iter()
            .map(|&z| real(g, z, false, offsets))
            .collect::<Vec<_>>();
        let plan = Evaluation {
            board: b,
            height: size.1 as usize,
            count,
            capacity: data().belt_rate(&item),
            tight: policy.balanced.contains(&item),
            policy,
        }
        .select(&need, &starts, &tails, collect);
        let removed = plan
            .iter()
            .map(|a| ports[a.target])
            .collect::<BTreeSet<_>>();
        g.external.retain(|e| !removed.contains(e));
        // A child can forward part of its supply. Accumulate that load before
        // calculating the amount to request from its own parent.
        for action in plan.into_iter().rev() {
            let z = ports[action.target];
            let total = action.sizes.iter().sum::<f64>();
            let rates = action
                .sizes
                .iter()
                .map(|q| g.sink(z).rate * q / total)
                .collect::<Vec<_>>();
            let mut dest = Vec::new();
            combine(g, &item, &rates, z, &mut dest)?;
            offsets.resize(g.blocks.len(), P::default());
            for (i, target) in action.sources.into_iter().zip(dest) {
                let p = ports[i];
                let tail = tails[i].ok_or("原料串接没有合法的出料末端")?;
                b.reserved.remove(&tail.world.next());
                blocked.insert(tail.world.next());
                let rate = g.sink(target).rate;
                let c = &mut g.blocks[p.owner];
                let port = c.cell.outputs.len();
                c.outlet(&item, rate, tail.local);
                c.cell.inputs[p.port].rate += rate;
                g.edges.push((at(p.owner, port), target));
            }
        }
    }
    Ok(())
}

//! Local direct-insertion plans. Quantities on graph edges and remaining
//! inlets are items per second. Only machine work is measured in crafts/s.
use super::{data, provider, Plan, Policy, EPS};
use crate::catalog::Rates;
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub(in crate::synthesis) struct Unit {
    pub step: usize,
    pub work: f64,
    pub item: String,
    pub rate: f64,
    /// Solid inputs remaining after all direct deliveries.
    pub feed: Rates,
    pub fluids: Rates,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::synthesis) struct Edge {
    /// Indices in Allocation::units. The item is units[src].item.
    pub src: usize,
    pub dst: usize,
    pub rate: f64,
}

#[derive(Clone, Debug)]
pub(in crate::synthesis) struct Allocation {
    /// Terminal machines occupy the prefix. All edges have src > dst.
    pub units: Vec<Unit>,
    pub edges: Vec<Edge>,
    pub outputs: usize,
}

struct Search<'a> {
    plan: &'a Plan,
    towers: usize,
    margin: f64,
    share: bool,
}

// Bounds on local enumeration, independent of the size of the full factory.
const MAX_UNITS: usize = 64;
const LAYER_BUDGET: usize = 12;

struct Supply<'a> {
    item: &'a str,
    step: usize,
    capacity: f64,
    requests: Vec<(usize, f64)>,
    total: f64,
}

#[derive(Clone, Copy)]
enum Dispatch {
    Pack,
    Pair,
    Local,
    Even,
    One,
}

impl Supply<'_> {
    /// A lot is the output of one machine, partitioned across its consumers.
    fn lots(&self, mode: Dispatch, free: usize) -> Option<Vec<Vec<(usize, f64)>>> {
        let cap = self.capacity;
        let mut lots = Vec::new();
        match mode {
            Dispatch::Pair | Dispatch::Local | Dispatch::One => {
                let group = if matches!(mode, Dispatch::Local) {
                    1
                } else {
                    2
                };
                for part in self.requests.chunks(group) {
                    if lots.len() == free {
                        return None;
                    }
                    let share = (cap / part.iter().map(|(_, q)| q).sum::<f64>()).min(1.);
                    lots.push(part.iter().map(|&(i, q)| (i, q * share)).collect());
                    if matches!(mode, Dispatch::One) {
                        break;
                    }
                }
            }
            Dispatch::Pack | Dispatch::Even => {
                let n = (self.total / cap).ceil() as usize;
                if n == 0 || n > free {
                    return None;
                }
                // Pack keeps whole demands together if possible. Even spreads
                // work across the minimum number of suppliers.
                let limit = if matches!(mode, Dispatch::Pack) {
                    cap
                } else {
                    self.total / n as f64
                };
                let mut space = vec![limit; n];
                lots.resize_with(n, Vec::new);
                for &(dst, mut need) in &self.requests {
                    if matches!(mode, Dispatch::Pack) {
                        if let Some(i) = space.iter().position(|&s| s + EPS >= need) {
                            lots[i].push((dst, need));
                            space[i] -= need;
                            continue;
                        }
                    }
                    for (lot, left) in lots.iter_mut().zip(&mut space) {
                        if *left > EPS {
                            let take = need.min(*left);
                            lot.push((dst, take));
                            *left -= take;
                            need -= take;
                            if need <= EPS {
                                break;
                            }
                        }
                    }
                    if need > EPS {
                        return None;
                    }
                }
            }
        }
        Some(lots)
    }

    fn machine(&self, plan: &Plan, rate: f64) -> Unit {
        let op = &plan.processes[self.step];
        let work = rate / op.outputs[self.item];
        let (fluids, feed) = op
            .inputs
            .iter()
            .map(|(k, q)| (k.clone(), q * work))
            .partition(|(k, _)| data().is_fluid(k));
        Unit {
            step: self.step,
            item: self.item.into(),
            rate,
            work,
            feed,
            fluids,
        }
    }

    fn attach(&self, plan: &Plan, graph: &mut Allocation, mode: Dispatch) -> Option<()> {
        for lot in self.lots(mode, MAX_UNITS - graph.units.len())? {
            let rate = lot.iter().map(|(_, q)| q).sum::<f64>();
            if rate <= EPS || rate > self.capacity + EPS {
                return None;
            }
            let src = graph.units.len();
            graph.units.push(self.machine(plan, rate));
            for (dst, rate) in lot {
                let feed = &mut graph.units[dst].feed;
                let q = feed.get_mut(self.item)?;
                *q -= rate;
                if *q < -EPS {
                    return None;
                }
                if *q <= EPS {
                    feed.remove(self.item);
                }
                graph.edges.push(Edge { src, dst, rate });
            }
        }
        Some(())
    }
}

impl Allocation {
    fn same(&self, other: &Self) -> bool {
        self.outputs == other.outputs
            && self.units.len() == other.units.len()
            && self.edges.len() == other.edges.len()
            && self
                .units
                .iter()
                .zip(&other.units)
                .all(|(a, b)| a.step == b.step)
            && self
                .edges
                .iter()
                .zip(&other.edges)
                .all(|(a, b)| a.src == b.src && a.dst == b.dst && (a.rate - b.rate).abs() < EPS)
    }
}

impl Search<'_> {
    fn source<'a>(&self, step: usize, item: &'a str) -> Option<Supply<'a>> {
        let op = self.plan.processes.get(step)?;
        if op.outputs.len() != 1 || op.inputs.contains_key(item) || data().is_fluid(item) {
            return None;
        }
        let capacity = op.capacity(self.towers) * op.outputs.get(item)? / self.margin;
        (capacity.is_finite() && capacity > EPS).then_some(Supply {
            item,
            step,
            capacity,
            requests: vec![],
            total: 0.,
        })
    }

    fn offers<'a>(&self, g: &'a Allocation, first: usize) -> Vec<Supply<'a>> {
        // A newly exposed ingredient may also be needed by a downstream
        // machine. Include all pending demand for it in the same dispatch.
        let mut sources = g.units[first..]
            .iter()
            .flat_map(|u| u.feed.keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|k| !g.units.iter().any(|u| u.item == **k))
            .filter_map(|k| {
                let mut source = self.source(provider(self.plan, k)?, k)?;
                for (i, u) in g.units.iter().enumerate() {
                    if let Some(&q) = u.feed.get(k) {
                        source.total += q;
                        source.requests.push((i, q));
                    }
                }
                Some(source)
            })
            .collect::<Vec<_>>();
        sources.sort_by(|a, b| b.total.total_cmp(&a.total));
        sources
    }

    fn next(&self, parents: &[(Allocation, usize)]) -> Vec<(Allocation, usize)> {
        let branches = parents
            .iter()
            .map(|(g, first)| (g, self.offers(g, *first)))
            .filter(|(_, v)| !v.is_empty())
            .collect::<Vec<_>>();
        let mut next: Vec<(Allocation, usize)> = Vec::new();
        let modes = if self.share {
            &[
                Dispatch::Pack,
                Dispatch::Pair,
                Dispatch::Local,
                Dispatch::Even,
                Dispatch::One,
            ][..]
        } else {
            &[Dispatch::Local][..]
        };
        for &mode in modes {
            for (g, offers) in &branches {
                // Try joint supply and individual branches. Unselected solids
                // remain at their consuming machines for belt routing.
                let single = offers
                    .iter()
                    .filter(|_| offers.len() > 1)
                    .map(std::slice::from_ref);
                for selected in std::iter::once(offers.as_slice()).chain(single) {
                    let mut child = (*g).clone();
                    if selected
                        .iter()
                        .all(|o| o.attach(self.plan, &mut child, mode).is_some())
                        && !next.iter().any(|(other, _)| child.same(other))
                    {
                        next.push((child, g.units.len()));
                        if next.len() == LAYER_BUDGET {
                            return next;
                        }
                    }
                }
            }
        }
        next
    }

    fn expand(&self, step: usize, item: &str, q: f64, depth: usize) -> Vec<Allocation> {
        let Some(terminal) = self.source(step, item) else {
            return vec![];
        };
        if !q.is_finite() || q <= EPS || depth == 0 {
            return vec![];
        }
        let min = (q / terminal.capacity).ceil() as usize;
        if min == 0 || min >= MAX_UNITS {
            return vec![];
        }
        let mut result = vec![];
        // One additional terminal can lower the required local beacon count.
        for outputs in min..=(min + 1).min(MAX_UNITS - 1) {
            let unit = terminal.machine(self.plan, q / outputs as f64);
            let seed = Allocation {
                units: vec![unit; outputs],
                edges: vec![],
                outputs,
            };
            let mut frontier = vec![(seed, 0)];
            for _ in 0..depth {
                let next = self.next(&frontier);
                if next.is_empty() {
                    break;
                }
                frontier = next;
                result.extend(frontier.iter().map(|(g, _)| g.clone()));
            }
        }
        result
    }
}

/// depth counts upstream layers; each returned graph has at least one edge.
pub(in crate::synthesis) fn candidates(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    q: f64,
    depth: usize,
) -> Vec<Allocation> {
    if !policy.direct {
        return vec![];
    }
    Search {
        plan,
        towers: policy.towers,
        margin: policy.margin,
        share: policy.shared && policy.grouped,
    }
    .expand(step, item, q, depth)
}

/// Continue a particular contact allocation. Another layer may combine
/// paired local demands that are individually too small for a full machine.
pub(in crate::synthesis) fn shared_input(plan:&Plan,policy:&Policy,g:&Allocation,ends:[usize;2])->Vec<Allocation>{
    let search=Search{plan,towers:policy.towers,margin:policy.margin,share:true};
    let mut graphs=Vec::new();
    for offer in search.offers(g,g.outputs){
        if offer.requests.len()!=2 || offer.total>offer.capacity+EPS ||
            !offer.requests.iter().all(|(i,_)|ends.contains(i)){continue}
        let mut next=g.clone();
        if offer.attach(plan,&mut next,Dispatch::Pair).is_some(){graphs.push(next)}
    }
    graphs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{for_layout, Job};

    fn check(s: &Search, g: &Allocation, item: &str, q: f64) {
        let mut incoming = vec![Rates::new(); g.units.len()];
        let mut outgoing = vec![0.; g.units.len()];
        for e in &g.edges {
            assert!(e.src > e.dst && e.src >= g.outputs && e.rate > 0.);
            let k = &g.units[e.src].item;
            *incoming[e.dst].entry(k.clone()).or_default() += e.rate;
            outgoing[e.src] += e.rate;
        }
        let mut total = 0.;
        for (i, u) in g.units.iter().enumerate() {
            let op = &s.plan.processes[u.step];
            assert!(u.work > 0. && u.work * s.margin <= op.capacity(s.towers) + EPS);
            assert!((u.work * op.outputs[&u.item] - u.rate).abs() < EPS);
            if i < g.outputs {
                assert_eq!(u.item, item);
                total += u.rate;
            } else {
                assert!((outgoing[i] - u.rate).abs() < EPS);
            }
            for (k, v) in u.feed.iter().chain(&u.fluids) {
                assert_eq!(data().is_fluid(k), u.fluids.contains_key(k));
                *incoming[i].entry(k.clone()).or_default() += v;
            }
            assert_eq!(op.inputs.len(), incoming[i].len());
            for (k, v) in &op.inputs {
                assert!((incoming[i][k] - u.work * v).abs() < EPS);
            }
        }
        assert!((total - q).abs() < EPS);
    }

    fn plans(config: &str, item: &str, q: f64) -> Vec<Allocation> {
        let job = Job::parse(config).unwrap();
        let plan = for_layout(&job).unwrap();
        let s = Search {
            plan: &plan,
            towers: job.towers,
            margin: 1.06,
            share: true,
        };
        let step = provider(&plan, item).unwrap();
        assert!(s.expand(step, item, q, 0).is_empty());
        assert!(s.expand(step, item, f64::INFINITY, 2).is_empty());
        let first = s.expand(step, item, q, 1);
        assert!(first
            .iter()
            .all(|g| g.edges.iter().all(|e| e.dst < g.outputs)));
        let all = s.expand(step, item, q, 2);
        assert!(all.len() > first.len());
        for g in &all {
            check(&s, g, item, q);
        }
        all
    }

    #[test]
    fn a_source_supplies_two_intermediate_machines() {
        let plans = plans(
            include_str!("../../examples/planet-vulcanus.json"),
            "metallurgic-science-pack",
            120.,
        );
        assert!(plans.iter().any(|g| {
            g.units.iter().enumerate().any(|(i, u)| {
                u.item == "carbon"
                    && g.edges
                        .iter()
                        .filter(|e| e.src == i && e.dst >= g.outputs)
                        .count()
                        == 2
            })
        }));
        assert!(plans.iter().any(|g| g
            .edges
            .iter()
            .any(|e| { g.units[e.dst].feed.contains_key(&g.units[e.src].item) })));
    }

    #[test]
    fn ordinary_machines_split_work_at_both_levels() {
        let plans = plans(
            include_str!("../../examples/science-normal.json"),
            "piercing-rounds-magazine",
            60. / 7.,
        );
        assert!(plans.iter().any(|g| g.outputs == 4
            && g.units.len() == 8
            && g.units.iter().filter(|u| u.item == "iron-plate").count() == 2
            && g.units
                .iter()
                .filter(|u| u.item == "firearm-magazine")
                .count()
                == 2
            && g.units
                .iter()
                .all(|u| !u.feed.contains_key("iron-plate")
                    && !u.feed.contains_key("firearm-magazine"))));
    }
}

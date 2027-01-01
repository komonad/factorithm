//! Allocate mixed products across parallel outlets and size their returns.

use super::{overflow, production::Network};
use crate::{
    board::{Board, P, STACK},
    catalog::{Map, Rates},
    plan::{Answer, Job},
};

mod allocation;
pub(super) use allocation::allocate;

type Feed = Vec<(String, u64)>;

/// Size alternatives within a single job and build only selected return circuits.
#[derive(Default)]
pub(super) struct Sinks {
    savings:Rates,
    pitch: i32,
    sizes: std::collections::BTreeMap<Feed, Answer<P>>,
    programs: std::collections::BTreeMap<(Feed, Feed), Answer<overflow::Schedule>>,
    modules: std::collections::BTreeMap<(Feed, Feed), (Board, P)>,
}

impl Sinks {
    pub fn with_pitch(pitch: i32) -> Self {
        Self {
            pitch,
            ..Default::default()
        }
    }
    pub fn guide(&mut self, solver:&serde_json::Value) {
        self.savings=solver["recovery"]["manufacturing"].as_array().into_iter().flatten().filter_map(|v|{
            let gain=v["saved_per_run"].as_f64()?;
            (gain>crate::plan::EPS).then_some((v["recipe"].as_str()?.to_string(),gain))
        }).collect();
    }
    pub fn height(&self) -> i32 {
        self.modules.values().map(|(_, v)| v.1).max().unwrap_or(0)
    }
    fn key(rates: &Rates) -> Feed {
        rates
            .iter()
            .map(|(k, v)| (k.clone(), v.to_bits()))
            .collect()
    }
    fn size(&mut self, rates: &Rates, job: &Job) -> Answer<P> {
        self.sizes
            .entry(Self::key(rates))
            .or_insert_with(|| overflow::stacked_fit(rates, job, self.pitch))
            .clone()
    }
    pub fn prepare(&mut self, rates: &Rates, job: &Job) -> Answer<()> {
        self.provision(rates, rates, job)
    }

    fn schedule(
        &mut self,
        rates: &Rates,
        available: &Rates,
        job: &Job,
    ) -> Answer<&overflow::Schedule> {
        self.programs
            .entry((Self::key(rates), Self::key(available)))
            .or_insert_with(|| overflow::Schedule::guided(rates, available, job, self.pitch, &self.savings))
            .as_ref()
            .map_err(Clone::clone)
    }

    pub fn provision(&mut self, rates: &Rates, available: &Rates, job: &Job) -> Answer<()> {
        let key = (Self::key(rates), Self::key(available));
        if !self.modules.contains_key(&key) {
            let module = self.schedule(rates, available, job)?.install(rates, job)?;
            self.modules.insert(key, module);
        }
        Ok(())
    }

    pub fn install(&self, b: &mut Board, start: P, rates: &Rates, available: &Rates) -> Answer<()> {
        let (module, _) = self
            .modules
            .get(&(Self::key(rates), Self::key(available)))
            .ok_or("缺少余料处理单元")?;
        b.append(module, start)
    }
    pub fn matrix(&self, mixes: &[&Blend], board: &mut Board, ends: &[P], job: &Job) -> Option<()> {
        let lines = mixes.iter().map(|mix| {
            let key = (Self::key(&mix.peak), Self::key(&mix.available));
            let schedule = self.programs.get(&key)?.as_ref().ok()?;
            Some((schedule, &mix.peak))
        }).collect::<Option<Vec<_>>>()?;
        overflow::matrix(&lines, board, ends, job)
    }

    pub fn upstream(&self, mix: &Blend, job: &Job, b: &mut Board, end: P) -> Option<(Board, Vec<Board>)> {
        let key = (Self::key(&mix.peak), Self::key(&mix.available));
        let schedule = self.programs.get(&key)?.as_ref().ok()?;
        schedule.upstream(mix, job, b, end)
    }

    pub fn flanks(&self, flow: &Blend, job: &Job) -> Answer<Vec<Board>> {
        let key = (Self::key(&flow.peak), Self::key(&flow.available));
        let schedule = self.programs.get(&key).ok_or("缺少余料处理单元")?
            .as_ref().map_err(Clone::clone)?;
        Ok(schedule.flanks(&flow.peak, job))
    }

    pub fn alternate(&self,flow:&Blend,job:&Job,mode:&str)->Answer<Board>{
        let key=(Self::key(&flow.peak),Self::key(&flow.available));
        let schedule=self.programs.get(&key).ok_or("缺少余料处理单元")?.as_ref().map_err(Clone::clone)?;
        schedule.alternate(&flow.peak,job,mode)
    }
}

/// Peak flow sizes the terminal bank. Manufacturing may draw only material
/// left after the primary consumer has taken its share at the priority tap.
#[derive(Clone)]
pub(super) struct Blend {
    pub peak: Rates,
    pub available: Rates,
}

impl Blend {
    pub fn new(peak: &Rates, steady: &Rates) -> Self {
        let mut peak = peak.clone();
        let mut available = Rates::new();
        for (item, q) in &mut peak {
            let supply = steady.get(item).copied().unwrap_or_default();
            if supply > crate::plan::EPS {
                *q = q.max(supply);
                available.insert(item.clone(), supply);
            }
        }
        Self { peak, available }
    }
}

/// Estimate missed stacks while one hand returns and its partner fills.
/// A mixed belt carries bursts. With Poisson arrivals N in one swing
/// the exposed loss is E[max(N - hand, 0)] stacks per swing.
fn captured(rate: f64, hand: usize, service: f64) -> f64 {
    if rate <= 0. || hand == 0 || service <= 0. {
        return 0.;
    }
    let mean = rate * hand as f64 / service;
    let mut probability = (-mean).exp();
    let mut taken = hand as f64;
    for n in 0..hand {
        taken -= (hand - n) as f64 * probability;
        probability *= mean / (n + 1) as f64;
    }
    (taken * service / hand as f64).clamp(0., rate)
}

/// A residue line can absorb every unclaimed product down to this draw.
pub(super) const MIN_DRAW: f64 = 0.9;

fn hand_limit(available: f64) -> f64 {
    let (arm, layers) = if super::production::unstacked() {
        (crate::board::BULK, 1)
    } else {
        (STACK, crate::inserters::stack_height())
    };
    captured(
        available,
        crate::inserters::hand_capacity(arm) / layers,
        crate::inserters::throughput(arm, "extract"),
    )
}

pub(super) fn draw_limits(nominal: f64, available: f64) -> std::ops::RangeInclusive<f64> {
    let limit = hand_limit(available);
    // An overloaded hand gets a filtered belt tap at this collector.
    let max = if limit < nominal { available } else { limit };
    nominal * MIN_DRAW..=max
}

#[derive(Clone)]
pub(super) struct Split {
    pub protect: std::collections::BTreeSet<String>,
    pub direct: Vec<String>,
    pub owners: Map<usize>,
    pub target: usize,
    pub waste: Rates,
    pub residue: Rates,
    pub discharges: Vec<Blend>,
    pub collector: Option<Blend>,
}
impl Split {
    pub fn plan(
        net: &Network<'_>,
        first: &Rates,
        group: &[usize],
        rows: i32,
        draw: &Rates,
        utilization: f64,
    ) -> Option<Self> {
        let target = group.iter().copied().max_by(|&i, &j| {
            net.branches[i]
                .1
                .runs_s
                .total_cmp(&net.branches[j].1.runs_s)
        })?;
        let high = net.branches[target].0;
        let mut owners = Map::new();
        let mut waste = Rates::new();
        let mut residue = Rates::new();
        let mut load = [0.; 3];
        for (k, &q) in first {
            let category = if k == high {
                0
            } else if draw.contains_key(k) {
                2
            } else {
                1
            };
            owners.insert(k.clone(), 2 - category);
            load[category] += q;
            let take = draw.get(k).copied().unwrap_or(0.);
            if category == 2 {
                residue.insert(k.clone(), (q * rows as f64 - take * MIN_DRAW).max(q * 0.10));
            } else {
                let take = if category == 0 {
                    take / f64::from(rows)
                } else {
                    0.
                };
                waste.insert(k.clone(), (q - take * MIN_DRAW).max(q * 0.25));
            }
        }
        let hand = crate::inserters::throughput(STACK, "extract");
        let full = crate::catalog::data().belt_rate(high);
        if load.iter().any(|&q| q <= 0. || q > 2. * hand)
            || load[2] * rows as f64 > full
            || load[0] + load[1] > full
        {
            return None;
        }
        let protect = draw
            .iter()
            .filter(|(k, need)| {
                let available = first[*k] * rows as f64 * utilization;
                // A tap shared by production and secondary recovery must
                // feed both branches during the other hand's return stroke.
                let shared = net.factory.inputs_s.contains_key(*k)
                    && net.branches.iter().any(|(item, _)| *item == k.as_str());
                let reserve = if shared { MIN_DRAW } else { 1. };
                hand_limit(available) * reserve < **need
            })
            .map(|(k, _)| k.clone())
            .collect();
        Some(Self {
            protect,
            direct: net
                .direct
                .iter()
                .filter(|k| draw.contains_key(*k))
                .cloned()
                .collect(),
            owners,
            target,
            discharges: Vec::new(),
            collector: None,
            waste,
            residue,
        })
    }
}

impl Split {
    /// Rows are indexed from the common outlet. A straight continuation
    /// has priority over the local side load at every merge.
    pub fn provision(
        &mut self,
        sinks: &mut Sinks,
        job: &Job,
        rows: i32,
        fresh: &Rates,
        high: &str,
        draw: &Rates,
    ) -> Answer<()> {
        if job
            .floor
            .get("recovery_supply")
            .is_some_and(|s| s == "pooled")
        {
            self.discharges = (0..rows)
                .map(|_| Blend::new(&self.waste, &self.waste))
                .collect();
            self.collector = Some(Blend::new(&self.residue, &self.residue));
            sinks.prepare(&self.waste, job)?;
            return sinks.prepare(&self.residue, job);
        }
        self.streams(rows, fresh, high, draw, None);
        self.materialize(sinks, job)
    }

    pub(super) fn materialize(&self, sinks: &mut Sinks, job: &Job) -> Answer<()> {
        for blend in self.discharges.iter().chain(&self.collector) {
            sinks.provision(&blend.peak, &blend.available, job)?;
        }
        Ok(())
    }

    fn streams(
        &mut self,
        rows: i32,
        fresh: &Rates,
        high: &str,
        draw: &Rates,
        intake: Option<&Rates>,
    ) {
        let mut remaining = draw.get(high).copied().unwrap_or_default();
        let mut reserved = remaining * MIN_DRAW;
        let mut discharges = Vec::new();
        let overflow = |rate: f64, need: &mut f64| {
            let taken = rate.min(*need);
            *need -= taken;
            rate - taken
        };
        for _ in 0..rows {
            let mut available = fresh.clone();
            if let Some(q) = available.get_mut(high) {
                *q = overflow(*q, &mut remaining);
            }
            let mut upper = self.waste.clone();
            // Maximum residual at a priority merge uses the maximum arrival
            // and the smallest guaranteed draw. Each earlier row consumes
            // part of that guarantee before the next side load is considered.
            if let Some(&cap) = intake.and_then(|m| m.get(high)) {
                let spill = overflow(cap, &mut reserved);
                if spill > crate::plan::EPS {
                    upper.insert(high.into(), spill);
                } else {
                    upper.remove(high);
                }
            }
            discharges.push(Blend::new(&upper, &available));
        }
        discharges.reverse();
        self.discharges = discharges;
        let available = fresh
            .iter()
            .map(|(k, q)| {
                (
                    k.clone(),
                    q * f64::from(rows) - draw.get(k).copied().unwrap_or_default(),
                )
            })
            .collect();
        self.collector = Some(Blend::new(&self.residue, &available));
    }

    pub fn balance(
        &mut self,
        sinks: &mut Sinks,
        job: &Job,
        rows: i32,
        first: &Rates,
        projected: i32,
    ) {
        let mut best = None;
        for option in self.routes(job, rows, first) {
            if let (Ok(w), Ok(r)) = (
                sinks.size(&option.waste, job),
                sinks.size(&option.residue, job),
            ) {
                let width = (14 + w.0).max(projected + r.0);
                let terms = rows * w.0 + r.0;
                let key = (width, terms, option.residue.len());
                if best.is_none_or(|old| key < old) {
                    best = Some(key);
                    *self = option;
                }
            }
        }
    }

    // A selector can move a complete item stream from the row to its
    // collector when both the combined belt and the shared hands have room.
    fn routes(&self, job: &Job, rows: i32, first: &Rates) -> Vec<Self> {
        let cap = self
            .owners
            .keys()
            .map(|k| job.rules().belt_rate(k))
            .fold(f64::INFINITY, f64::min);
        let mut space = cap
            - self
                .residue
                .keys()
                .map(|k| first[k] * rows as f64)
                .sum::<f64>();
        let hand = crate::inserters::throughput(STACK, "extract") * 2.;
        space = space.min(hand * rows as f64 - (cap - space));
        let mut movable = self
            .owners
            .iter()
            .filter_map(|(k, &i)| {
                let amount = first[k] * rows as f64;
                (i == 1 && amount <= space).then_some((k.clone(), amount))
            })
            .collect::<Vec<_>>();
        movable.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut routes = Vec::new();
        let mut stack = vec![(0, space, Vec::<usize>::new())];
        while let Some((index, free, items)) = stack.pop() {
            let mut split = self.clone();
            for &j in &items {
                let (k, q) = &movable[j];
                split.waste.remove(k);
                split.residue.insert(k.clone(), *q);
                split.owners.insert(k.clone(), 0);
            }
            routes.push(split);
            for (j, (_, q)) in movable.iter().enumerate().skip(index) {
                if *q <= free {
                    let mut next = items.clone();
                    next.push(j);
                    stack.push((j + 1, free - *q, next));
                }
            }
        }
        routes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_conversion_and_dispatch_share_a_protected_draw() {
        let job = Job::parse(include_str!("../../examples/fulgora-orbit.json")).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let mut net = Network::new(&plan).unwrap();
        let high = net.branches.iter().position(|(item, _)| *item == "iron-gear-wheel").unwrap();
        let feed = "processing-unit";
        let first = Rates::from([
            ("iron-gear-wheel".to_owned(), 12.),
            ("stone".to_owned(), 4.),
            (feed.to_owned(), 8.),
        ]);
        let draw = Rates::from([(feed.to_owned(), hand_limit(8.) * (1. + MIN_DRAW) * 0.5)]);
        let protected = |net: &Network<'_>| {
            Split::plan(net, &first, &[high], 1, &draw, 1.).unwrap().protect.contains(feed)
        };
        assert!(protected(&net));
        net.factory.inputs_s.remove(feed);
        assert!(!protected(&net));
    }

    #[test]
    fn side_loading_priorities_leave_distinct_surplus_at_each_tap() {
        let mix = Rates::from([
            ("iron-gear-wheel".to_owned(), 10.),
            ("stone".to_owned(), 2.),
        ]);
        let mut split = Split {
            protect: Default::default(),
            direct: vec![],
            owners: Map::new(),
            target: 0,
            waste: mix.clone(),
            residue: Rates::from([("ice".into(), 1.)]),
            discharges: vec![],
            collector: None,
        };
        let job = Job::parse(r#"{"surface":"fulgora"}"#).unwrap();
        let mut sinks = Sinks::with_pitch(11);
        let draw = Rates::from([("iron-gear-wheel".into(), 17.)]);
        split
            .provision(&mut sinks, &job, 3, &mix, "iron-gear-wheel", &draw)
            .unwrap();
        let supply = split
            .discharges
            .iter()
            .map(|m| m.available.get("iron-gear-wheel").copied().unwrap_or(0.))
            .collect::<Vec<_>>();
        assert_eq!(supply, [10., 3., 0.]);
        assert!(split.discharges.iter().all(|m| m.peak == mix));
        split.streams(3, &mix, "iron-gear-wheel", &draw, Some(&mix));
        let caps = split
            .discharges
            .iter()
            .map(|v| v.peak.get("iron-gear-wheel").copied().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(caps[0], 10.);
        assert!((caps[1] - (20. - 17. * MIN_DRAW)).abs() < crate::plan::EPS);
        assert_eq!(caps[2], 0.);
        assert!((caps.iter().sum::<f64>() + 17. * MIN_DRAW - 30.).abs() < crate::plan::EPS);
        for (cap, expected) in caps.into_iter().zip(supply) {
            assert!(cap >= expected);
        }
        assert!(split.discharges.iter().all(|v| v.available["stone"] == 2.));
    }
}

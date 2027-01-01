//! A direct recycler link shares the receiving input slot. Multi-product
//! paths need an independent place to drain at least one side of the loop.

use crate::board::{Board, BULK, E, N, P, S, W};
use crate::catalog::Rates;
use crate::inserters::{hand_capacity, throughput};
use crate::linear::{decimal, scalar};
use crate::plan::{Answer, Job, EPS};
use crate::recovery::pairs::{catalog, Link, Machine, Pair};
use serde_json::json;

mod compression;
pub(crate) use compression::economy::account;
pub(super) use compression::stock;
mod grid;
pub(super) use grid::matrix;
use super::dispatch::Intake;
use compression::Layout;

const RECYCLER: &str = "recycler";
const BIN: &str = "steel-chest";
// A beacon between two columns must reach both recyclers on each side.
const BEACON_COLUMN: i32 = 5;

// The return gate runs from the second bin through the inlet arms to
// the first bin. Minimize its longest span, then the two runs together.
fn wiring(p: &Pair, arms: i32) -> (i32, i32, i32) {
    let xs = [p.left + if arms > 1 { p.face - 1 } else { 0 }, p.left];
    let [a, b] = [0, 1].map(|i| {
        if p.transfer[i].bin().is_none() {
            return 0;
        }
        let P(x, y) = p.machines[i].drop_tile() - P(xs[i], 1);
        x * x + y * y
    });
    (a.max(b), a + b, p.left)
}

fn buffered(arms: i32, depth: i32) -> &'static Pair {
    catalog()
        .iter()
        .filter(|p| p.bins() == [true; 2] && p.face >= arms && p.size.1 <= depth)
        .min_by_key(|p| (p.size.0, p.size.1, wiring(p, arms)))
        .expect("a pair of horizontal recyclers fits at depth three")
}

/// Try the narrowest free option first. Each later branch can trade belt
/// length for a different row spacing, including the shallow horizontal pair.
pub(super) fn pitch_for_branch(minimum: i32, branch: usize) -> i32 {
    let normal = 2 * BEACON_COLUMN + 1;
    let mut pitches = catalog()
        .iter()
        .filter(|p| p.bins() == [true; 2] && p.on_frontier())
        .map(|p| 2 * p.size.1 + 1)
        .collect::<Vec<_>>();
    pitches.sort_unstable_by_key(|&span| (span < normal, span));
    pitches.dedup();
    let free = pitches
        .iter()
        .enumerate()
        .filter(|(_, v)| **v <= minimum.max(normal))
        .max_by_key(|(_, x)| *x)
        .map_or(0, |(i, _)| i);
    pitches.swap(0, free);
    pitches[branch % pitches.len()]
}

/// Input rates at each machine, including every pass through the loop.
fn expand(
    job: &Job,
    item: &str,
    incoming: [f64; 2],
    path: &mut Vec<String>,
    stages: &mut [Rates; 2],
) -> Answer<()> {
    let db = job.rules();
    let name = format!("{item}-recycling");
    let recipe = db
        .recipes
        .get(&name)
        .ok_or_else(|| format!("余料缺少回收配方 · {item}"))?;
    if !matches!(&recipe.inputs[..], [(feed, n)] if feed == item && *n == 1.)
        || !db.options(recipe, Some(&job.surface)).contains(&RECYCLER)
        || db.is_fluid(item)
        || db.spoil_ticks.contains_key(item)
        || recipe.time <= 0.
    {
        return Err(format!("余料无法进入双机回收环路 · {item}"));
    }
    if path.iter().any(|k| k == item) {
        return Err(format!("余料回收出现跨物料循环 · {item}"));
    }
    let research = db.bonus.get(&name).map_or(0., |(key, bonus)| {
        *bonus * job.levels.get(key).copied().unwrap_or(0) as f64
    });
    let factor = decimal(1. + (db.machines[RECYCLER].prod + research).min(recipe.limit));
    let mut products = Rates::new();
    for (k, n) in &recipe.outputs {
        let amount = scalar(&recipe.output(k, *n, &factor));
        if amount > 0. {
            products.insert(k.clone(), amount);
        }
    }
    let p = products.remove(item).unwrap_or(0.);
    if p >= 1. {
        return Err(format!("余料回收没有净消耗 · {item}"));
    }
    // A surviving item alternates sides. Two passes return it to its source.
    let gross = [0, 1].map(|i| (incoming[i] + p * incoming[1 - i]) / (1. - p * p));
    for (stage, rate) in stages.iter_mut().zip(gross) {
        if rate > 0. {
            *stage.entry(item.to_owned()).or_default() += rate;
        }
    }
    path.push(item.to_owned());
    for (k, q) in products {
        expand(job, &k, [q * gross[1], q * gross[0]], path, stages)?;
    }
    path.pop();
    Ok(())
}

#[derive(Clone)]
struct Bank {
    pose: &'static Pair,
    pairs: i32,
    pickups: Vec<Intake>,
    boosted_share: f64,
    gaps: i32,
    slots: [usize; 2],
    stages: [Rates; 2],
    duty: [[f64; 3]; 2],
    handling: f64,
}

// With independent arrivals, two adjacent stacks have the same ingredient
// with probability sum(p_i²). Credit at most one extra stack per pickup.
fn adjacent_stacks(rates: &Rates, total: f64) -> f64 {
    1. + rates.values().map(|q| (q / total).powi(2)).sum::<f64>()
}

/// A pickup locks onto one item. Among H independent belt slots, the
/// expected number matching that first item is 1 + (H - 1) Σ pᵢ².
/// Use the swing rate for this estimate, capped by measured single-layer
/// service. Parallel pickups compete for the same slots.
fn mixed_service(
    rates: &Rates,
    total: f64,
    direct: f64,
    single: f64,
    hand: usize,
    duty: f64,
) -> f64 {
    let probability = adjacent_stacks(rates, total) - 1.;
    let batch = 1. + hand.saturating_sub(1) as f64 * probability;
    // Approximate a partial mixed pickup between an inventory swing and
    // a full single-layer pickup. Interpolate cycle times, not item rates.
    let cycle = hand as f64 * (direct.recip() + single.recip()) / 2.;
    (batch / cycle).min(single) * duty
}

// A plan evaluates many blends under one job. Each unit input has the
// same alternating return coefficients across all those blends.
#[derive(Clone, Copy, PartialEq)]
enum Capacity {
    Peak,
    Envelope,
    Continuous,
}

struct Returns<'a> {
    depth: i32,
    job: &'a Job,
    units: crate::catalog::Map<[Rates; 2]>,
    capacity: Capacity,
    diverted: Rates,
    savings: Rates,
}

impl<'a> Returns<'a> {
    fn new(job: &'a Job) -> Self {
        Self {
            depth: BEACON_COLUMN,
            job,
            units: Default::default(),
            capacity: Capacity::Peak,
            diverted: Rates::new(),
            savings: Rates::new(),
        }
    }

    fn supply(&mut self, peak: &Rates, steady: &Rates) {
        self.capacity = match self.job.floor.get("recovery_capacity").and_then(|v| v.as_str()) {
            Some("envelope") => Capacity::Envelope,
            Some("continuous") => Capacity::Continuous,
            _ => return,
        };
        self.diverted = peak.iter().filter_map(|(k, q)| {
            let draw = q - steady.get(k).copied().unwrap_or_default();
            (draw > EPS).then(|| (k.clone(), draw))
        }).collect();
    }

    fn bank(&mut self, rates: &Rates, stacked: bool) -> Answer<Bank> {
        Bank::with_returns(rates, stacked, &Rates::new(), self)
    }

    fn add(&mut self, item: &str, amount: f64, stages: &mut [Rates; 2]) -> Answer<()> {
        let unit = if let Some(v) = self.units.get(item) {
            v
        } else {
            let mut base = [Rates::new(), Rates::new()];
            expand(self.job, item, [1., 0.], &mut Vec::new(), &mut base)?;
            self.units.entry(item.to_string()).or_insert(base)
        };
        for (stage, parts) in stages.iter_mut().zip(unit) {
            for (name, q) in parts {
                *stage.entry(name.clone()).or_default() += amount * q;
            }
        }
        Ok(())
    }
}

impl Bank {
    fn contact(job: &Job, stages: &[Rates; 2], arms: i32, depth: i32, gaps: i32) -> &'static Pair {
        let mode = job
            .floor
            .get("recovery_links")
            .and_then(|v| v.as_str())
            .unwrap_or("buffered");
        if mode == "buffered" || gaps > 0 && mode != "cascade" {
            return buffered(arms, depth);
        }
        if mode == "pickup" {
            // Either machine may wait for a return of a different item.
            // Leave one independently drainable inventory in the cycle.
            return catalog()
                .iter()
                .filter(|p| p.face >= arms && p.extracts() && p.bins().contains(&true))
                .min_by_key(|p| (p.size.1 > depth, p.size.area(), p.size.0, wiring(p, arms)))
                .unwrap_or_else(|| buffered(arms, depth));
        }
        // A single ingredient can still produce several incompatible items.
        // Inspect the transitive closure, including returns of the other machine.
        // Random outputs can have zero guaranteed yield.
        let split = stages
            .iter()
            .flat_map(|s| s.keys())
            .any(|k| job.rules().recipes[&format!("{k}-recycling")].outputs.len() > 1);
        if mode == "cascade" {
            // A direct return may compete with a fresh ingredient for
            // the same input. Buffer the forward leg of mixed cycles.
            return catalog()
                .iter()
                .filter(|p| p.face >= arms && !p.extracts() && p.bins() == [split, false]
                    && (gaps == 0 || p.size.0 == BEACON_COLUMN))
                .min_by_key(|p| (p.size.1 > depth, p.size.0, p.size.1, wiring(p, arms)))
                .unwrap_or_else(|| buffered(arms, depth));
        }
        let input_bin = mode == "return";
        let links = if split {
            [input_bin, !input_bin]
        } else {
            [false, false]
        };
        catalog()
            .iter()
            .filter(|p| p.face >= arms && p.bins() == links && !p.extracts())
            .min_by_key(|p| {
                if mode == "narrow" {
                    (p.size.0, p.size.1, wiring(p, arms))
                } else {
                    (p.size.1, p.size.0, wiring(p, arms))
                }
            })
            .unwrap_or_else(|| buffered(arms, depth))
    }

    #[cfg(test)]
    fn plan(rates: &Rates, job: &Job) -> Answer<Self> {
        Self::for_belt(rates, job, false)
    }

    #[cfg(test)]
    fn for_belt(rates: &Rates, job: &Job, stacked: bool) -> Answer<Self> {
        Returns::new(job).bank(rates, stacked)
    }

    fn with_returns(
        rates: &Rates,
        stacked: bool,
        loose: &Rates,
        cache: &mut Returns<'_>,
    ) -> Answer<Self> {
        let job = cache.job;
        let db = job.rules();
        let machine = db.machines.get(RECYCLER).ok_or("当前规则没有回收机")?;
        if !job.inserters.contains(BULK) {
            return Err("混合余料回收需要集装机械臂".into());
        }
        let total: f64 = rates.values().sum();
        if !(total > 0. && total.is_finite()) || rates.values().any(|&q| q < 0.) {
            return Err("余料回收需要有效流量".into());
        }
        let mut stages = [Rates::new(), Rates::new()];
        let mut steady = [Rates::new(), Rates::new()];
        let mut sustained = 0.;
        let separate = cache.capacity != Capacity::Peak;
        let mut occupied = 0.;
        let mut extra_slots = 0.;
        let mut feeds = 0;
        for (item, &q) in rates.iter().filter(|(_, q)| **q > 0.) {
            cache.add(item, q, &mut stages)?;
            if separate {
                let net = q - cache.diverted.get(item).copied().unwrap_or(0.);
                if net > EPS {
                    cache.add(item, net, &mut steady)?;
                    sustained += net;
                }
            }
            let layers = if !super::production::unstacked() {
                db.stack(item).min(crate::inserters::stack_height()) as f64
            } else {
                1.
            };
            occupied += q / layers;
            // Compression stages drop single items alongside intact upstream
            // stacks. Only those returns consume extra positions on the belt.
            let singles = loose.get(item).copied().unwrap_or_default().min(q);
            extra_slots += singles * (1. - 1. / layers);
            feeds += 1;
        }
        let belt = db.belts[crate::inserters::tiers().primary().key].speed * 480.;
        occupied += extra_slots;
        if occupied > belt + EPS {
            return Err("混合余料超过一条极速输送带的运力".into());
        }
        let (direct, single) = job.quality.build(job.modules, || {
            (
                throughput(BULK, "direct"),
                throughput(BULK, "feed-running-single"),
            )
        });
        // Mixed pickups often leave with just one belt stack. Both lanes
        // together have at most 60 stack positions per second on a turbo belt.
        let (pickup, sparse) = if feeds == 1 {
            (single, single)
        } else {
            let mean = if stacked {
                total / occupied
            } else {
                (total / belt).max(1.)
            };
            let useful = mean * adjacent_stacks(rates, total) / hand_capacity(BULK) as f64;
            let pickup = (direct * job.utilization.min(0.75) * useful.min(1.)).min(single);
            // A sparse, pre-stacked stream still presents a whole stack per pickup.
            // Empty slots reduce the frequency of pickups.
            let sparse_limit = if stacked && loose.is_empty() {
                direct * job.utilization.min(0.75) * mean / hand_capacity(BULK) as f64
            } else {
                single * mean / hand_capacity(BULK) as f64
            };
            let contact = if super::production::unstacked() {
                mixed_service(
                    rates,
                    total,
                    direct,
                    single,
                    hand_capacity(BULK),
                    job.utilization.min(0.75),
                )
            } else {
                pickup.min(sparse_limit)
            };
            (pickup, contact)
        };
        // The belt and the chutes see the full burst. Continuous operation
        // only consumes items left after the guaranteed production draw.
        let capacity = if sustained > EPS { cache.capacity } else { Capacity::Peak };
        let headroom = job.utilization.min(0.75);
        let require = |peak: f64, steady: f64, reserve: f64| {
            let base = job.utilization.min(reserve);
            match capacity {
                Capacity::Peak => peak / base,
                Capacity::Envelope => (peak / job.utilization).max(steady / base),
                Capacity::Continuous => steady / base,
            }
        };
        let mut transport = if capacity == Capacity::Peak {
            total / (4. * pickup)
        } else {
            require(total, sustained, 0.75) * headroom / (4. * sparse)
        };
        let mut load = [0.; 2];
        let mut duty = [[0.; 3]; 2];
        let mut returns = [0.; 2];
        let mut normal = [0.; 2];
        let mut gain = [0.; 2];
        let mut slots = [machine.slots; 2];
        for (i, stage) in stages.iter().enumerate() {
            if stage.is_empty() {
                continue;
            }
            let amount = stage.values().sum::<f64>();
            let burst = adjacent_stacks(stage, amount);
            let nominal = steady[i].values().sum::<f64>();
            let batch = if nominal > EPS { adjacent_stacks(&steady[i], nominal) } else { 1. };
            let mut fixed = None;
            let mut work = Vec::with_capacity(stage.len());
            for (k, &q) in stage {
                let key = format!("{k}-recycling");
                let layers = if !super::production::unstacked() {
                    db.stack(k).min(crate::inserters::stack_height())
                } else {
                    1
                };
                let changes = (1. - q / amount) / (layers as f64 * burst);
                let rate = steady[i].get(k).copied().unwrap_or(0.);
                let lost = (1. - rate / nominal.max(EPS)) / (layers as f64 * batch);
                work.push((q, rate, db.recipes[&key].time * 60., changes, lost));
                if let Some(n) = job.speed_override(&key) {
                    if n > machine.slots || fixed.is_some_and(|other| other != n) {
                        return Err(format!("同一回收机的速度插件数量不兼容 · {key}"));
                    }
                    fixed = Some(n);
                }
            }
            slots[i] = fixed.unwrap_or(machine.slots);
            let speed = |count| {
                let bonus = db.transmission(count, job.quality.beacons);
                machine.speed
                    * job.quality.machines.multiplier(db)
                    * job.modules.speed_factor(db, 0, slots[i], bonus)
            };
            // A run of the same item can carry fractional crafting progress.
            // Estimate the final partial tick lost on a recipe change.
            let demand = |speed: f64| {
                let (mut peak, mut usual) = (0., 0.);
                for &(q, rate, time, changes, lost) in &work {
                    let ticks = time / speed;
                    let penalty = ticks.ceil() - ticks;
                    peak += q * (ticks + penalty * changes) / 60.;
                    usual += rate * (ticks + penalty * lost) / 60.;
                }
                require(peak, usual, 0.75)
            };
            duty[i] = [0, 1, 2].map(|towers| demand(speed(towers)));
            load[i] = duty[i][0];
            // Both beacons reach each belt-facing machine. The outer
            // machines receive only the beacon on their side of the belt.
            if load[i] > EPS {
                gain[i] = load[i] / duty[i][2 - i] - 1.;
            }
            returns[i] = amount - if i == 0 { total } else { 0. };
            normal[i] = (nominal - if i == 0 { sustained } else { 0. }).max(0.);
            transport = transport.max(require(returns[i], normal[i], 0.75) / direct);
        }
        // Returns interrupt fresh pickups on the first machine. Mixed runs
        // saturate near 60% of a full hand's rate across both return paths
        // and 95% across all transfers, including fresh feed.
        let transferred = returns.iter().sum::<f64>();
        let regular = normal.iter().sum::<f64>();
        transport = transport.max(require(transferred, regular, 0.6) / direct);
        if feeds > 1 {
            // Different ingredients compete for one recycler input even
            // with several arms. Returns can hold that slot during a swing.
            transport = transport.max(require(total + transferred, sustained + regular, 0.95) / direct);
        }
        let pairs = transport.max(load[0]).max(load[1]);
        if !pairs.is_finite() || pairs > (i32::MAX / BEACON_COLUMN) as f64 {
            return Err("余料回收规模超出布局坐标范围".into());
        }
        let mut pairs = (pairs.ceil() as i32).max(1);
        let mut gaps = 0;
        // Each beacon sits between two columns on its side of the belt.
        // Four pairs share a gap. The last column may contain just one pair.
        if job.beacons && machine.beacons {
            // Two opposing pairs can share a leading beacon column.
            if pairs > 2 && transport <= 2. && (0..2).all(|i| load[i] <= 2. * (1. + gain[i])) {
                pairs = 2;
                gaps = 1;
            }
            let integer_cost = !cache.savings.is_empty() || job.floor.contains_key("recovery_storage");
            for count in 1..=(pairs + 1) / 4 {
                if !integer_cost && Self::width(4 * count - 1, count) > Self::width(pairs, gaps) {
                    break;
                }
                let boosted = 4 * count;
                let mut need = transport.max((boosted - 1) as f64);
                for i in 0..2 {
                    need = need
                        .max(load[i] / (1. + gain[i]))
                        .max(load[i] - boosted as f64 * gain[i]);
                }
                let proposed = need.ceil() as i32;
                let cost=|n,g| if integer_cost { (n,Self::width(n,g)) } else { (Self::width(n,g),n) };
                if cost(proposed,count) < cost(pairs,gaps) {
                    pairs = proposed;
                    gaps = count;
                }
            }
        }
        // The belt face has four pickup positions and one return hand.
        // Fill an empty half-column if returns exceed one of those shares.
        let inlet = require(returns[0], normal[0], 0.75) * headroom;
        if pairs % 2 == 1 && pairs > 1 && inlet * 5. > pairs as f64 * direct {
            pairs += 1;
        }
        // Reserve additional pickup positions for gaps on a running belt.
        let intake = match capacity {
            Capacity::Continuous => sustained,
            _ => total,
        };
        let arms = (intake / pairs as f64 / sparse).ceil().clamp(1., 4.) as i32;
        let depth = if gaps == 0 {
            cache.depth
        } else {
            BEACON_COLUMN
        };
        Ok(Self {
            pose: Self::contact(job, &stages, arms, depth, gaps),
            pairs,
            pickups: vec![
                Intake {
                    feed_s: total / f64::from(pairs),
                    peak_s: total / f64::from(pairs),
                    hand_s: sparse,
                    arms,
                };
                pairs as usize
            ],
            boosted_share: load[0].max(load[1])
                / (load[0] / (1. + gain[0]))
                    .max(load[1] / (1. + gain[1]))
                    .max(EPS),
            gaps,
            slots,
            stages,
            duty,
            handling: transport,
        })
    }

    /// Split the expected residue over the available processing capacity.
    /// The opposed receivers of a column have the same beacon coverage.
    /// Keep one pickup even on an idle tail so unclaimed batches can drain.
    fn assign(&mut self, available: &Rates, job: &Job, depth: i32) {
        let total = available.values().sum::<f64>();
        let peak = self.pickups.iter().map(|p| p.peak_s).sum::<f64>();
        let (direct, single) = job.quality.build(job.modules, || {
            (
                throughput(BULK, "direct"),
                throughput(BULK, "feed-running-single"),
            )
        });
        let service = if available.len() <= 1 {
            single * job.utilization.min(0.75)
        } else {
            mixed_service(
                available,
                total,
                direct,
                single,
                hand_capacity(BULK),
                job.utilization.min(0.75),
            )
        };
        let boosted = (4 * self.gaps).min(self.pairs);
        let gain = self.boosted_share.max(1.);
        let sum = f64::from(boosted) * gain + f64::from(self.pairs - boosted);
        let limit = if job.floor.get("recovery_capacity").is_some_and(|v| v == "envelope") {
            // Bursts remain heterogeneous after a primary consumer stops.
            service
        } else { single };
        let mut arms = 1;
        for (i, load) in self.pickups.iter_mut().enumerate() {
            let fraction = if i < boosted as usize { gain } else { 1. } / sum;
            load.feed_s = total * fraction;
            load.peak_s = peak * fraction;
            load.hand_s = service;
            let steady = load.feed_s / service;
            let surge = load.peak_s / limit;
            load.arms = steady.max(surge).ceil().clamp(1., 4.) as i32;
            arms = arms.max(load.arms);
        }
        self.pose = Self::contact(job, &self.stages, arms, depth, self.gaps);
    }

    fn width(pairs: i32, gaps: i32) -> i32 {
        BEACON_COLUMN * ((pairs + 1) / 2) + 3 * gaps
    }

    fn size(&self) -> P {
        P(
            self.pose.size.0 * ((self.pairs + 1) / 2) + 3 * self.gaps,
            2 * self.pose.size.1 + 1,
        )
    }

    fn towers(&self, b: &mut Board, base: P) -> Answer<()> {
        for i in 0..self.gaps {
            let x = if self.pairs == 2 {
                1
            } else {
                BEACON_COLUMN + 1 + (2 * BEACON_COLUMN + 3) * i
            };
            for y in [-2, 2] {
                b.beacon(base + P(x, y))?;
            }
        }
        Ok(())
    }

    fn column(&self, n: i32) -> i32 {
        let gaps = if self.pairs == 2 {
            self.gaps
        } else {
            ((n + 1) / 2).min(self.gaps)
        };
        self.pose.size.0 * n + 3 * gaps
    }

    /// The mirrored version of the same return path may be the only one
    /// reaching the beacon column. Use the realized coverage of both machines.
    fn covered(&self, b: &Board, origin: P, index: i32, arms: i32) -> Answer<&'static Pair> {
        if index >= 4 * self.gaps || self.pose.bins() == [true; 2] {
            return Ok(self.pose);
        }
        let fits = |p: &&Pair| {
            p.size == self.pose.size && p.bins() == self.pose.bins()
                && p.extracts() == self.pose.extracts() && p.face >= arms
                && p.machines.iter().enumerate().all(|(i,m)| {
                    let P(x, y) = m.pos;
                    let center = origin + if index % 2 == 0 {
                        P(p.size.0 - x, 1 - y)
                    } else { m.pos };
                    let size = crate::board::dimensions(RECYCLER, m.direction);
                    crate::towers::coverage_on(b, center, size) >= 2 - i
                })
        };
        catalog().iter().filter(fits).min_by_key(|p| wiring(p, arms))
            .ok_or_else(|| "回流接法的实际插件塔覆盖不足".into())
    }

    fn pickups(&self, upper: bool, arms: i32) -> impl Iterator<Item = i32> + '_ {
        let pose = self.pose;
        (0..arms).map(move |i| {
            let x = pose.left + (pose.face - 1) * i / (arms - 1).max(1);
            if upper {
                pose.size.0 - 1 - x
            } else {
                x
            }
        })
    }

    /// A furnace receives one ingredient at a time. Reserve room for the
    /// largest batch it can discharge and a partial stack from the previous
    /// ingredient. Only the inlet pauses when the return stock is high.
    fn return_stock(&self, side: usize, hand: usize) -> serde_json::Value {
        let db = crate::catalog::data();
        let batch = self.stages.iter().flat_map(|s| s.keys()).filter_map(|item| {
            let recipe = db.recipes.get(&format!("{item}-recycling"))?;
            Some(recipe.outputs.iter().map(|(k, amount)| {
                let extra = recipe.extra_count_fraction.as_ref()
                    .and_then(|v| v[k].as_f64()).unwrap_or(0.);
                let n = ((amount + extra).ceil() as usize).max(1) * hand;
                n.div_ceil(db.stack(k).max(1))
            }).sum::<usize>())
        }).max().unwrap_or(1);
        let working = crate::contacts::storage::working_stock(
            self.stages[1 - side].keys().map(|k| (k.as_str(), 2 * hand)));
        let limit = working["bar"].as_u64().map_or(db.steel_chest_slots, |n| n as usize);
        crate::contacts::storage::bar((batch + 1).min(limit))
    }

    fn pair(
        &self,
        b: &mut Board,
        base: P,
        upper: bool,
        feed: &Rates,
        intake: Intake,
    ) -> Answer<()> {
        // A half turn preserves the local chute side. An even-sized
        // machine has an integer center, a single tile a half-integer center.
        let turn = |d| if upper { d ^ 2 } else { d };
        let mut bins = [None; 2];
        let hand = hand_capacity(BULK);
        let single = super::production::unstacked();
        let threshold = if single { hand } else { 80 };
        for (i, &machine) in self.pose.machines.iter().enumerate() {
            let P(x, y) = machine.pos;
            let p = base
                + if upper {
                    P(self.pose.size.0 - x, 1 - y)
                } else {
                    P(x, y)
                };
            let id = Machine {
                pos: p,
                direction: turn(machine.direction),
                ..machine
            }
            .install(b, self.slots[i])?;
            let bin = b.entities[id].recycler_drop();
            if i == 0 && super::production::unstacked() {
                b.entities[id].recovery = Some(std::sync::Arc::new(super::Role::Intake(intake)));
            }
            let arm = match self.pose.transfer[i] {
                Link::Eject => continue,
                Link::Pickup(delta, dir) => {
                    let arm = if upper {
                        p - delta - P(1, 1)
                    } else {
                        p + delta
                    };
                    b.add(BULK, arm, turn(dir) ^ 2, json!({}))?;
                    arm
                }
                Link::Bin(direction) => {
                    let dir = turn(direction);
                    let arm = bin.step(dir, 1);
                    let limits = if single {
                        self.return_stock(i, hand)
                    } else {
                        let in_flight = (intake.arms as usize + 1) * hand;
                        crate::contacts::storage::working_stock(
                            self.stages[1-i].keys().map(|k|(k.as_str(),threshold+in_flight)))
                    };
                    bins[i] = Some(b.add(BIN, bin, N, limits)?);
                    b.add(BULK, arm, dir ^ 2, json!({}))?;
                    arm
                }
            };
            for (k, &q) in &self.stages[1 - i] {
                if i == 1 && q <= feed.get(k).copied().unwrap_or(0.) {
                    continue;
                }
                if bins[i].is_some() {
                    b.tag(bin, k);
                }
                b.tag(arm, k);
            }
        }
        // Only fresh pickups stop while a buffer drains.
        let controlled = bins.iter().any(Option::is_some);
        let gate = if controlled {
            json!({"control_behavior":{"circuit_enabled":true,"circuit_condition":{
                "first_signal":{"type":"virtual","name":"signal-everything"},
                "comparator":"<","constant":threshold
            }}})
        } else {
            json!({})
        };
        let mut prev = bins[1];
        for x in self.pickups(upper, intake.arms) {
            let arm = base + P(x, if upper { -1 } else { 1 });
            let id = b.add(BULK, arm, turn(N), gate.clone())?;
            if let Some(from) = prev {
                b.wire(from, id, 1);
            }
            if controlled {
                prev = Some(id);
            }
            for (k, &q) in feed {
                if q > 0. {
                    b.tag(arm, k);
                }
            }
        }
        if let (Some(from), Some(to)) = (prev, bins[0]) {
            b.wire(from, to, 1);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn size(rates: &Rates, job: &Job) -> Answer<P> {
    Ok(Layout::plan(rates, job, false)?.size())
}

/// Every stack at the input is full. Splitters preserve that property.
pub(crate) fn stacked_size(rates: &Rates, job: &Job) -> Answer<P> {
    Ok(Layout::plan(rates, job, !super::production::unstacked())?.size())
}

pub(super) fn stacked_fit(rates: &Rates, job: &Job, pitch: i32) -> Answer<P> {
    Ok(Layout::fit(rates, job, !super::production::unstacked(), pitch)?.size())
}

pub(super) struct Schedule(Layout);

#[derive(Clone, Copy, Default)]
pub(super) struct Charge {
    pub size: P,
    pub devices: usize,
    pub work: f64,
}

impl Schedule {
    /// Preserve allocated work, stacks and machine slots. Only the physical
    /// return contacts of this processor change.
    pub fn alternate(&self, rates: &Rates, job: &Job, mode: &str) -> Answer<Board> {
        let mut layout = self.0.clone();
        layout.reseat(job, mode)?;
        let mut b = Board::default();
        job.quality
            .build(job.modules, || layout.build(&mut b, P::default(), rates))?;
        Ok(b)
    }

    pub fn plan(peak: &Rates, available: &Rates, job: &Job, pitch: i32) -> Answer<Self> {
        Self::guided(peak, available, job, pitch, &Rates::new())
    }

    pub fn guided(peak:&Rates,available:&Rates,job:&Job,pitch:i32,savings:&Rates)->Answer<Self>{
        let single = super::production::unstacked();
        let mut layout = Layout::guided(peak, available, job, !single, pitch, savings)?;
        if single {
            layout.assign(available, job, pitch);
        }
        Ok(Self(layout))
    }

    pub fn saving(&self, factors:&Rates) -> f64 {
        self.0.saving(factors)
    }

    pub fn charge(&self, job: &Job) -> Charge {
        Charge {
            size: self.0.size(),
            devices: self.0.score().0,
            work: self.0.work(job),
        }
    }

    pub fn upstream(&self, mix: &super::distribution::Blend, job: &Job, b: &mut Board, end: P) -> Option<(Board, Vec<Board>)> {
        self.0.upstream(mix, job, b, end)
    }

    pub fn flanks(&self, rates: &Rates, job: &Job) -> Vec<Board> {
        self.0.flanks(job, rates)
    }

    pub fn install(&self, rates: &Rates, job: &Job) -> Answer<(Board, P)> {
        let mut b = Board::default();
        job.quality
            .build(job.modules, || self.0.build(&mut b, P::default(), rates))?;
        Ok((b, self.0.size()))
    }
}

#[cfg(test)]
pub(super) fn stacked_build(
    b: &mut Board,
    start: P,
    rates: &Rates,
    job: &Job,
    pitch: i32,
) -> Answer<P> {
    install(b, start, rates, job, true, pitch)
}

/// The first free tile of the eastbound belt lies on the center row.
/// An odd last pair sits above the belt so its arm reaches the end tile.
#[cfg(test)]
pub(crate) fn build(b: &mut Board, start: P, rates: &Rates, job: &Job) -> Answer<P> {
    install(b, start, rates, job, false, 0)
}

#[cfg(test)]
fn install(
    b: &mut Board,
    start: P,
    rates: &Rates,
    job: &Job,
    stacked: bool,
    pitch: i32,
) -> Answer<P> {
    let layout = Layout::fit(rates, job, stacked, pitch)?;
    let size = layout.size();
    let mut local = Board::default();
    job.quality
        .build(job.modules, || layout.build(&mut local, start, rates))?;
    if let Some(p) = local
        .occ
        .keys()
        .find(|p| b.occ.contains_key(p) || b.reserved.contains(p))
    {
        return Err(format!("余料回收单元位置已占用 · {p:?}"));
    }
    b.append(&local, P(0, 0))?;
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_pickups_account_for_hand_size_and_material_concentration() {
        let uniform = Rates::from([
            ("stone".into(), 3.),
            ("iron-plate".into(), 3.),
            ("ice".into(), 3.),
            ("steel-plate".into(), 3.),
        ]);
        let concentrated = Rates::from([("stone".into(), 11.), ("ice".into(), 1.)]);
        let service = mixed_service(&uniform, 12., 20., 10., 8, 0.75);
        assert!((service - 3.4375).abs() < EPS);
        assert!(mixed_service(&concentrated, 12., 20., 10., 8, 0.75) > service);
        assert!(mixed_service(&uniform, 12., 10., 5., 4, 0.75) < service);
    }

    #[test]
    fn residual_intake_tracks_the_sink_after_primary_draws() -> Answer<()> {
        let job = Job::parse(
            r#"{"surface":"fulgora","quality":{"inserters":"normal"},"inserters":["bulk-inserter"],"inserter_capacity_level":5,"belt_stack_size":1}"#,
        )?;
        let rates = Rates::from([
            ("iron-gear-wheel".into(), 5.),
            ("copper-cable".into(), 1.),
            ("concrete".into(), 2.),
            ("steel-plate".into(), 1.),
            ("solid-fuel".into(), 2.),
            ("stone".into(), 1.),
        ]);
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                let mut bank = Bank::plan(&rates, &job)?;
                bank.assign(&rates, &job, 5);
                let first = bank.pickups.iter().map(|p| p.arms).sum::<i32>();
                let reduced = rates.iter().map(|(k, v)| (k.clone(), v / 4.)).collect();
                bank.assign(&reduced, &job, 5);
                assert!(bank.pickups.iter().map(|p| p.arms).sum::<i32>() < first);
                assert!((bank.pickups.iter().map(|p| p.feed_s).sum::<f64>() - 3.).abs() < EPS);
                assert!((bank.pickups.iter().map(|p| p.peak_s).sum::<f64>() - 12.).abs() < EPS);
                assert!(bank
                    .pickups
                    .iter()
                    .all(|p| p.arms >= 1 && f64::from(p.arms) * p.hand_s >= p.feed_s));
                Ok(())
            })
        })
    }

    #[test]
    fn direct_pickups_have_one_drain_inventory_and_a_blocked_chute() -> Answer<()> {
        let job = Job::parse(
            r#"{"surface":"fulgora","beacons":false,"floor":{"recovery_links":"pickup"}}"#,
        )?;
        let rates = Rates::from([("electronic-circuit".to_owned(), 0.2)]);
        let bank = Bank::for_belt(&rates, &job, true)?;
        assert!(bank.pose.extracts());
        for upper in [true, false] {
            let mut b = Board::default();
            bank.pair(&mut b, P(0, 0), upper, &rates, bank.pickups[0])?;
            assert_eq!(b.entities.iter().filter(|e| e.name == BIN).count(), 1);
            for _ in 0..4 {
                let mut links = b
                    .entities
                    .iter()
                    .filter(|e| e.name == RECYCLER)
                    .filter_map(|e| crate::recovery::pickup_receiver(&b, e));
                let (arm, target) = links.next().unwrap();
                assert!(links.next().is_none());
                assert_eq!(b.get(arm.pos.step(arm.d, 1)).unwrap().name, RECYCLER);
                assert_eq!(b.get(arm.pos.step(arm.d, -1)).unwrap().pos, target.pos);
                b.rotate_cw();
            }
        }
        Ok(())
    }

    #[test]
    fn fractional_outputs_break_unbuffered_cycles() -> Answer<()> {
        for strategy in ["narrow", "shallow", "return"] {
            let job = Job::parse(
                &json!({"surface":"fulgora","beacons":false,
                "floor":{"recovery_links":strategy}})
                .to_string(),
            )?;
            for (item, links) in [
                ("solid-fuel", 2),
                ("electronic-circuit", 1),
                ("low-density-structure", 1),
            ] {
                let rates = Rates::from([(item.to_owned(), 0.2)]);
                let bank = Bank::for_belt(&rates, &job, true)?;
                assert_eq!(
                    bank.pose
                        .transfer
                        .iter()
                        .filter(|&&d| d == Link::Eject)
                        .count(),
                    links
                );
                for upper in [true, false] {
                    let mut b = Board::default();
                    bank.pair(&mut b, P(0, 0), upper, &rates, bank.pickups[0])?;
                    let direct = b
                        .entities
                        .iter()
                        .filter(|e| e.name == RECYCLER)
                        .filter(|e| {
                            b.get(e.recycler_drop())
                                .is_some_and(|next| next.name == RECYCLER)
                        })
                        .count();
                    assert_eq!(direct, links);
                    assert_eq!(
                        b.entities.iter().filter(|e| e.name == BIN).count(),
                        2 - links
                    );
                    assert_eq!(b.wires.is_empty(), links == 2);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn alternating_returns_include_fractional_products() {
        let job = Job::parse("{}").unwrap();
        let rates = Rates::from([
            ("iron-gear-wheel".into(), 15.),
            ("processing-unit".into(), 2.),
        ]);
        let bank = Bank::plan(&rates, &job).unwrap();
        let [a, b] = &bank.stages;
        assert_eq!(a["iron-gear-wheel"], 15.);
        assert_eq!(b["advanced-circuit"], 1.);
        assert_eq!(a["electronic-circuit"], 0.5);
        assert_eq!(b["electronic-circuit"], 10.);
        assert_eq!(a["copper-cable"], 8.5);
        assert_eq!(b["copper-cable"], 0.375);
        assert!((a["iron-plate"] - (2.5 + 0.25 * b["iron-plate"])).abs() < EPS);
        assert!((b["iron-plate"] - (7.625 + 0.25 * a["iron-plate"])).abs() < EPS);
    }

    #[test]
    fn changing_a_blend_rescales_only_its_own_return_paths() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let mut cache = Returns::new(&job);
        for (gears, boards) in [(10., 2.), (0., 4.25), (20., 0.), (10., 2.)] {
            let rates = Rates::from([
                ("iron-gear-wheel".into(), gears),
                ("processing-unit".into(), boards),
            ]);
            let bank = cache.bank(&rates, true)?;
            let mut expected = [Rates::new(), Rates::new()];
            for (k, &rate) in &rates {
                if rate > 0. {
                    expand(&job, k, [rate, 0.], &mut Vec::new(), &mut expected)?;
                }
            }
            for (stage, direct) in bank.stages.iter().zip(expected) {
                assert_eq!(stage.len(), direct.len());
                for (k, q) in direct {
                    assert!((stage[&k] - q).abs() < EPS);
                }
            }
        }
        assert_eq!(cache.units.len(), 2);
        Ok(())
    }

    #[test]
    fn two_opposing_pairs_share_the_leading_beacons() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let rates = Rates::from([
            ("copper-plate".into(), 80.),
            ("plastic-bar".into(), 20.),
            ("steel-plate".into(), 8.),
        ]);
        let bank = Bank::plan(&rates, &job)?;
        assert_eq!((bank.pairs, bank.gaps), (2, 1));
        let mut board = Board::default();
        let start = P(6, -4);
        let span = build(&mut board, start, &rates, &job)?;
        assert_eq!(span, P(8, 11));
        let mut coverage = Vec::new();
        for e in &board.entities {
            if e.name == RECYCLER {
                let count = board
                    .entities
                    .iter()
                    .filter(|tower| {
                        tower.name == crate::board::BEACON
                            && e.tiles().any(|p| {
                                (p.0 - tower.pos.0).abs() <= 4 && (p.1 - tower.pos.1).abs() <= 4
                            })
                    })
                    .count();
                coverage.push(count);
            }
        }
        coverage.sort_unstable();
        assert_eq!(coverage, [1, 1, 2, 2]);
        assert!(board.occ.keys().all(|&p| {
            let d = p - start;
            (0..span.0).contains(&d.0) && d.1.abs() <= span.1 / 2
        }));
        Ok(())
    }

    #[test]
    fn sparse_full_stacks_keep_their_pickup_size() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let rates = Rates::from([
            ("copper-plate".into(), 80.),
            ("plastic-bar".into(), 20.),
            ("steel-plate".into(), 8.),
        ]);
        let full = Bank::for_belt(&rates, &job, true)?;
        let loose = Bank::for_belt(&rates, &job, false)?;
        let pickups = |bank: &Bank| bank.pickups.iter().map(|p| p.arms).sum::<i32>();
        let hand = job
            .quality
            .build(job.modules, || throughput(BULK, "direct"));
        let per_stack = hand * job.utilization.min(0.75) * 4. / hand_capacity(BULK) as f64;
        assert!(f64::from(pickups(&full)) * per_stack >= rates.values().sum());
        assert!(pickups(&full) < pickups(&loose));
        assert_eq!(full.stages, loose.stages);
        Ok(())
    }

    #[test]
    fn return_load_accounts_for_both_hands() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let circuits = Rates::from([
            ("electronic-circuit".into(), 120.),
            ("advanced-circuit".into(), 12.),
        ]);
        let bank = Bank::plan(&circuits, &job)?;
        assert_eq!((bank.pairs, bank.size()), (4, P(10, 11)));
        let mixed = Rates::from([
            ("processing-unit".into(), 22.),
            ("ice".into(), 48.),
            ("stone".into(), 20.),
            ("battery".into(), 7.),
            ("copper-cable".into(), 5.),
        ]);
        assert!(Bank::for_belt(&mixed, &job, true)?.pairs > bank.pairs);
        Ok(())
    }

    #[test]
    fn every_pair_ejects_into_bins_and_the_last_pickup_reaches_the_tail() {
        let job = Job::parse("{}").unwrap();
        let start = P(-9, 26);
        for q in [1., 9., 13., 24.] {
            let rates = Rates::from([("steel-plate".into(), q)]);
            let mut board = Board::default();
            let span = build(&mut board, start, &rates, &job).unwrap();
            assert_eq!(span, size(&rates, &job).unwrap());
            let tail = start + P(span.0 - 1, 0);
            let mut at_end = false;
            for e in &board.entities {
                if e.name == RECYCLER {
                    let bin = e.recycler_drop();
                    assert_eq!(board.get(bin).unwrap().name, BIN);
                } else if e.name == BULK {
                    let from = e.pos.step(e.d, 1);
                    let pickup = board.get(from).unwrap();
                    let drop = board.get(e.pos.step(e.d, -1)).unwrap();
                    assert_eq!(drop.name, RECYCLER);
                    assert_eq!(e.attrs["control_behavior"].is_object(), pickup.name != BIN);
                    at_end |= from == tail;
                }
            }
            assert!(at_end);
        }
    }

    #[test]
    fn narrowed_pairs_keep_the_last_pickup_and_both_return_arms() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let start = P(17, 5);
        let rates = Rates::from([("steel-plate".into(), 1.)]);
        let mut widths = Vec::new();
        for (branch, pitch) in [11, 13, 23, 7].into_iter().enumerate() {
            assert_eq!(pitch_for_branch(11, branch), pitch);
            let mut b = Board::default();
            let size = stacked_build(&mut b, start, &rates, &job, pitch)?;
            assert_eq!(size, stacked_fit(&rates, &job, pitch)?);
            widths.push(size.0);
            assert!(size.1 <= pitch);
            let mut last_belt = 0;
            let mut last_pickup = 0;
            let mut returns = 0;
            for e in &b.entities {
                if e.name == RECYCLER {
                    assert_eq!(b.get(e.recycler_drop()).unwrap().name, BIN);
                } else if e.name == BULK {
                    let from = e.pos.step(e.d, 1);
                    assert_eq!(b.get(e.pos.step(e.d, -1)).unwrap().name, RECYCLER);
                    if b.get(from).unwrap().name == BIN {
                        returns += 1;
                    } else {
                        last_pickup = last_pickup.max(from.0);
                    }
                } else if e.pos.1 == start.1 {
                    last_belt = last_belt.max(e.pos.0);
                }
            }
            assert_eq!(returns, 2);
            assert_eq!(last_belt, last_pickup);
            for &[a, _, z, _] in &b.wires {
                assert!(b.entities[a - 1].pos.square(b.entities[z - 1].pos) <= 9 * 9);
            }
        }
        assert_eq!(widths, [5, 4, 2, 10]);
        Ok(())
    }

    #[test]
    fn facing_pairs_share_beacons_across_the_belt() -> Answer<()> {
        let mut job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let recipe = &job.rules().recipes["scrap-recycling"];
        let rates = recipe
            .outputs
            .iter()
            .map(|(item, n)| {
                (
                    item.clone(),
                    scalar(&recipe.output(item, *n, &decimal(370.))),
                )
            })
            .collect::<Rates>();
        let with = Bank::plan(&rates, &job)?;
        assert_eq!((with.pairs, with.gaps), (6, 1));
        let mut board = Board::default();
        let span = build(&mut board, P(0, 0), &rates, &job)?;
        assert_eq!(span, P(18, 11));
        let towers = board
            .entities
            .iter()
            .filter(|e| e.name == crate::board::BEACON)
            .collect::<Vec<_>>();
        assert_eq!(towers.len(), 2);
        for tower in towers {
            let recipients = board
                .entities
                .iter()
                .filter(|m| {
                    m.name == RECYCLER
                        && m.tiles().any(|p| {
                            (p.0 - tower.pos.0).abs() <= 4 && (p.1 - tower.pos.1).abs() <= 4
                        })
                })
                .count();
            assert_eq!(recipients, 6);
        }
        job.beacons = false;
        let bare = Bank::plan(&rates, &job)?;
        assert_eq!(bare.gaps, 0);
        assert!(bare.size().0 > with.size().0);
        Ok(())
    }

    #[test]
    fn shared_furnaces_respect_loadouts_and_fail_atomically() {
        let mut job = Job::parse("{}").unwrap();
        let rates = Rates::from([("iron-gear-wheel".into(), 20.)]);
        let fast = Bank::plan(&rates, &job).unwrap();
        job.machine_modules = false;
        let slow = Bank::plan(&rates, &job).unwrap();
        assert_eq!(slow.slots, [0; 2]);
        assert!(slow.pairs > fast.pairs);
        job.machine_modules = true;
        job.speed_modules.insert("iron-plate-recycling".into(), 2);
        assert_eq!(Bank::plan(&rates, &job).unwrap().slots, [2; 2]);
        job.speed_modules
            .insert("iron-gear-wheel-recycling".into(), 1);
        assert!(size(&rates, &job).is_err());
        job.speed_modules.clear();
        let mut board = Board::default();
        board.reserved.insert(P(4, -5));
        assert!(build(&mut board, P(0, 0), &rates, &job).is_err());
        assert!(board.entities.is_empty() && board.wires.is_empty());
    }
}

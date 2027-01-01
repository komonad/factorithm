//! A compression loop draws selected ingredients from the mixed belt. A
//! second arm brings reclaimed ingredients back from its recycler's chest.

use super::{Answer, Bank, Board, Job, Rates, BIN, BULK, E, EPS, N, P, RECYCLER, S, W};
use crate::board::{modules, Entity};
use crate::inserters::{hand_capacity, throughput};
use crate::linear::{decimal, scalar};
use crate::plan::SurplusStrategy;
use serde_json::json;
mod upstream;
pub(crate) mod economy;
pub(crate) mod stock;

#[derive(Clone)]
struct Loop {
    fresh: Rates,
    runs: f64,
    product_s: f64,
    returned: Rates,
    pickups: i32,
    exported: f64,
    frontage: i32,
    pocket: bool,
    recipe: String,
    output: String,
    reverse: String,
    machine: String,
    assembly: usize,
    recovery: usize,
    capacity: f64,
}

#[derive(Clone)]
pub(super) struct Layout {
    bank: Bank,
    stages: Vec<Loop>,
}

fn setup(job: &Job, key: &str, tool: &str, rate: f64) -> Option<(usize, f64)> {
    if job.buildings.get(key).is_some_and(|fixed| fixed != tool)
        || job.productivity_modules.get(key).is_some_and(|&n| n > 0)
        || job
            .equipment
            .get(key)
            .is_some_and(|options| !options.get(tool).is_some_and(|v| v.contains(&0)))
    {
        return None;
    }
    let db = job.rules();
    let m = &db.machines[tool];
    let fixed = job.speed_override(key);
    (0..=m.slots).find_map(|n| {
        if fixed.is_some_and(|v| v != n) {
            return None;
        }
        let speed =
            m.speed * job.quality.machines.multiplier(db) * job.modules.speed_factor(db, 0, n, 0.);
        let capacity = speed / db.recipes[key].time;
        (capacity * job.utilization.min(0.75) + EPS >= rate).then_some((n, capacity))
    })
}

impl Loop {
    fn candidates(rates: &Rates, job: &Job, stacked: bool) -> Vec<Self> {
        let db = job.rules();
        let site = Some(job.surface.as_str());
        let (swing, single) = job.quality.build(job.modules, || {
            let swing = throughput(BULK, "direct") / hand_capacity(BULK) as f64;
            (swing, throughput(BULK, "feed-running-single"))
        });
        let duty = job.utilization.min(0.75);
        let layers = |k: &str| if stacked {
            db.stack(k).min(crate::inserters::stack_height()) as f64
        } else {
            1.
        };
        let shared = stacked || super::super::joint(job);
        let occupied = rates.iter().map(|(k, q)| q / layers(k)).sum::<f64>();
        let belt = db.belts[crate::inserters::tiers().primary().key].speed * 480.;
        let mut loops = vec![];
        for (name, op) in &db.recipes {
            let [(output, made)] = &op.outputs[..] else {
                continue;
            };
            let mixed = op.inputs.len() > 1;
            // A bulk arm can exclude at most five simultaneous item types.
            if op.inputs.is_empty()
                || op.inputs.len() > 5
                || op
                    .inputs
                    .iter()
                    .any(|(k, _)| rates.get(k).copied().unwrap_or(0.) <= EPS)
                || op.inputs.iter().map(|(_, q)| q).sum::<f64>() <= *made
                || db.is_fluid(output)
                || db.spoil_ticks.contains_key(output)
                || job.recipes.get(output).is_some_and(|key| key != name)
            {
                continue;
            }
            let tools = db.options(op, site);
            if !db.exclusion(op, site, false, &tools).is_empty() {
                continue;
            }
            let reverse = format!("{output}-recycling");
            let Some(back) = db.recipes.get(&reverse) else {
                continue;
            };
            if back.outputs.is_empty() {
                continue;
            }
            let reverse_tools = db.options(back, site);
            if !matches!(&back.inputs[..], [(k, v)] if k == output && *v == 1.)
                || !reverse_tools.contains(&RECYCLER)
                || !db
                    .exclusion_with_recovery(back, site, true, &reverse_tools, true)
                    .is_empty()
            {
                continue;
            }
            let bonus = |recipe: &str, tool: &str| {
                let tech = db.bonus.get(recipe).map_or(0., |(key, n)| {
                    *n * job.levels.get(key).copied().unwrap_or_default() as f64
                });
                decimal(1. + (tech + db.machines[tool].prod).min(db.recipes[recipe].limit))
            };
            let bonus_back = bonus(&reverse, RECYCLER);
            let reclaim = back
                .outputs
                .iter()
                .map(|(k, q)| (k.clone(), scalar(&back.output(k, *q, &bonus_back))))
                .collect::<Rates>();
            let return_moves = reclaim
                .values()
                .map(|q| (q.ceil() / hand_capacity(BULK) as f64).ceil())
                .sum::<f64>();
            for tool in tools {
                let m = &db.machines[tool];
                if m.size != 3 || m.automatic || m.burner.is_some() || m.planning_only {
                    continue;
                }
                let product = scalar(&op.output(output, *made, &bonus(name, tool)));
                if shared && product > EPS && occupied <= belt + EPS {
                    // A product may travel to the terminal mixed recyclers, including
                    // products whose reverse recipe returns the product itself.
                    let inputs = op.inputs.iter().cloned().collect::<Rates>();
                    let swings: f64 = inputs
                        .iter()
                        .map(|(k, n)| n / (swing * layers(k)).min(single))
                        .sum();
                    let supply = inputs
                        .iter()
                        .map(|(k, n)| rates[k] / n)
                        .fold(f64::INFINITY, f64::min);
                    let limit = (2. / swings).min(throughput(BULK, "extract") / product);
                    let rate = supply.min(limit) * duty;
                    if let Some((assembly, forming)) =
                        setup(job, name, tool, rate).filter(|_| rate > EPS)
                    {
                        loops.push(Self {
                            fresh: inputs.into_iter().map(|(k, n)| (k, n * rate)).collect(),
                            runs: rate,
                            product_s: rate * product,
                            returned: Rates::new(),
                            pickups: 2,
                            exported: rate * product,
                            frontage: super::super::frontage(job),
                            pocket: false,
                            recipe: name.clone(),
                            output: output.clone(),
                            reverse: reverse.clone(),
                            machine: tool.into(),
                            assembly,
                            recovery: 0,
                            capacity: forming.min(limit) / rate,
                        });
                    }
                }
                if reclaim
                    .keys()
                    .any(|k| !op.inputs.iter().any(|(input, _)| k == input))
                {
                    continue;
                }
                // Net feed excludes everything carried back from the return
                // chest. Every product still traverses the recycler.
                let mut fresh = Rates::new();
                let mut supply = f64::INFINITY;
                let mut swings = 0.;
                for (input, qty) in &op.inputs {
                    let net = qty - product * reclaim.get(input).copied().unwrap_or(0.);
                    if net <= EPS {
                        supply = 0.;
                        break;
                    }
                    let rate = rates[input];
                    supply = supply.min(rate / net);
                    swings += net / (swing * layers(input)).min(single);
                    fresh.insert(input.clone(), net);
                }
                if supply <= EPS || product <= 0. {
                    continue;
                }
                let pickups = if mixed { 3 } else { 2 };
                let incoming = pickups as f64 / swings;
                let returning = swing / return_moves.max(1.) / product;
                let capacity = incoming.min(returning);
                // Multiple ingredients must all be present in the same
                // machine. Leave pickup slack for random arrival order.
                let runs = if mixed {
                    supply.min(capacity) * duty
                } else if supply <= capacity * duty + EPS {
                    supply
                } else {
                    continue;
                };
                let count = runs * product;
                let Some((assembly, forming)) = setup(job, name, tool, runs) else {
                    continue;
                };
                let Some((recovery, breaking)) = setup(job, &reverse, RECYCLER, count) else {
                    continue;
                };
                let limit = forming.min(breaking / product).min(capacity);
                for q in fresh.values_mut() {
                    *q *= runs;
                }
                loops.push(Self {
                    fresh,
                    runs,
                    product_s: count,
                    returned: reclaim
                        .iter()
                        .map(|(k, q)| (k.clone(), q * count))
                        .collect(),
                    pickups,
                    exported: 0.,
                    frontage: 0,
                    pocket: mixed && job.beacons,
                    recipe: name.clone(),
                    output: output.clone(),
                    reverse: reverse.clone(),
                    machine: tool.into(),
                    assembly,
                    recovery,
                    capacity: limit / runs,
                });
            }
        }
        // Different assemblers can induce the same material balance and footprint.
        // Keep the cheapest equipment with that throughput before combining loops.
        loops.sort_by(|a, b| {
            a.recipe
                .cmp(&b.recipe)
                .then_with(|| a.exported.total_cmp(&b.exported))
                .then_with(|| a.fresh.values().partial_cmp(b.fresh.values()).unwrap())
                .then_with(|| (a.assembly + a.recovery).cmp(&(b.assembly + b.recovery)))
                .then_with(|| b.capacity.total_cmp(&a.capacity))
        });
        loops.dedup_by(|a, b| {
            a.recipe == b.recipe && a.fresh == b.fresh && a.exported == b.exported
        });
        loops
    }

    fn dispatch(&self) -> std::sync::Arc<crate::salvage::Role> {
        std::sync::Arc::new(crate::salvage::Role::Assembly(crate::salvage::Dispatch {
            runs_s: self.runs,
            fresh_s: self.fresh.clone(),
            returned_s: self.returned.clone(),
            product: self.output.clone(),
            product_s: self.product_s,
            recycling: self.reverse.clone(),
            to_mixed_belt: self.returns_to_belt(),
            capacity_s: self.runs * self.capacity,
        }))
    }

    fn returns_to_belt(&self) -> bool {
        self.exported > 0.
    }

    fn width(&self) -> i32 {
        if self.returns_to_belt() {
            self.frontage
        } else {
            self.pickups + 4
        }
    }

    fn shared(&self, b: &mut Board, p: P, side: i32) -> Answer<()> {
        let attrs = if self.assembly == 0 {
            json!({})
        } else {
            json!({"items":modules(0,self.assembly,4)})
        };
        let mut machine = Entity::new(&self.machine, p + P(1, side * 3), N, attrs);
        machine.recipe = self.recipe.clone();
        machine.recovery = Some(self.dispatch());
        machine.cargo.push(self.output.clone());
        b.insert(machine)?;
        let inward = if side > 0 { N } else { S };
        for x in 0..2 {
            let arm = p + P(x, side);
            b.add(BULK, arm, inward, json!({}))?;
            for item in self.fresh.keys() {
                b.tag(arm, item);
            }
        }
        let drop = p + P(2, side);
        b.add(BULK, drop, inward ^ 2, json!({}))?;
        b.tag(drop, &self.output);
        Ok(())
    }

    fn build(&self, b: &mut Board, p: P) -> Answer<()> {
        if self.returns_to_belt() {
            return self.shared(
                b,
                p + if self.frontage == 5 {
                    P(1, -1)
                } else {
                    P::default()
                },
                1,
            );
        }
        let shift = self.pickups - 2;
        let q = p + P(shift, 0);
        for (tool, recipe, pos, slots) in [
            (self.machine.as_str(), &self.recipe, P(1, 2), self.assembly),
            (RECYCLER, &self.reverse, P(5, 4), self.recovery),
        ] {
            let attrs = if slots == 0 {
                json!({})
            } else {
                json!({"items":modules(0,slots,4)})
            };
            let mut e = Entity::new(tool, q + pos, N, attrs);
            e.recipe = recipe.clone();
            if tool == RECYCLER {
                e.cargo.extend(self.fresh.keys().cloned());
            } else {
                e.cargo.push(self.output.clone());
                e.recovery = Some(self.dispatch());
            }
            b.insert(e)?;
        }
        let bar=crate::contacts::storage::working_stock(self.fresh.keys()
            .map(|name|(name.as_str(),2*crate::inserters::hand_capacity(BULK))));
        let chest = b.add(BIN, q + P(4, 1), N, bar)?;
        b.add(BULK, q + P(3, 1), E, json!({}))?;
        b.add(BULK, q + P(3, 2), W, json!({}))?;
        b.tag(q + P(3, 2), &self.output);
        for k in self.fresh.keys() {
            b.tag(q + P(4, 1), k);
            b.tag(q + P(3, 1), k);
        }
        // Suppress only the ingredients waiting in the return chest. A
        // missing ingredient can still enter from the moving belt.
        let mixed = self.fresh.len() > 1;
        for x in 1..=self.pickups {
            let pos = p + P(x, 0);
            let attrs = if mixed {
                json!({"use_filters":true,"filter_mode":"blacklist",
                "control_behavior":{"circuit_set_filters":true}})
            } else {
                json!({})
            };
            let id = b.add(BULK, pos, N, attrs)?;
            if mixed {
                b.wire(chest, id, 1);
            }
            for k in self.fresh.keys() {
                b.tag(pos, k);
            }
        }
        Ok(())
    }
}

impl Layout {
    pub(super) fn straight_bank(&self) -> Option<&Bank> {
        self.stages.is_empty().then_some(&self.bank)
    }

    pub(super) fn reseat(&mut self,job:&Job,mode:&str)->Answer<()> {
        let mut local=job.clone();
        local.floor.insert("recovery_links".into(),json!(mode));
        let bank=&mut self.bank;
        let arms=bank.pickups.iter().map(|load|load.arms).max().unwrap_or(1);
        let next=Bank::contact(&local,&bank.stages,arms,bank.pose.size.1,bank.gaps);
        if next==bank.pose {return Err("回收支路无可替换的接口".into());}
        bank.pose=next;
        Ok(())
    }

    fn pocket(&self) -> bool {
        self.stages.last().is_some_and(|s| !s.returns_to_belt())
            && self.bank.pairs % 2 == 1
            && self.bank.gaps == 0
    }

    // Stages that release onto the belt precede enclosed loops. Adjacent
    // stages use opposite faces of the same three tiles and drop on opposite lanes.
    fn frontage<'a>(stages: impl Iterator<Item = &'a Loop>) -> i32 {
        let (mut width, mut shared) = (0, false);
        for s in stages {
            if !shared || !s.returns_to_belt() {
                width += s.width();
            }
            shared = !shared && s.returns_to_belt() && s.frontage < 5;
        }
        width
    }

    fn offset(&self) -> i32 {
        Self::frontage(self.stages.iter()) - 2 * i32::from(self.pocket())
    }

    pub(super) fn size(&self) -> P {
        let mut span = self.bank.size() + P(self.offset(), 0);
        if !self.stages.is_empty() {
            span.1 = span.1.max(2 * super::BEACON_COLUMN + 1);
        }
        span
    }

    pub(super) fn score(&self) -> (usize, usize, i32, usize, usize) {
        let n = self.bank.pairs as usize;
        let arms = self
            .bank
            .pickups
            .iter()
            .map(|p| p.arms as usize)
            .sum::<usize>();
        let mut machines = 2 * n;
        let transfers = self.bank.pose.transfer.iter().filter(|&&t|t != super::Link::Eject).count();
        let mut hands = arms + n * transfers;
        let bins = self.bank.pose.bins().into_iter().filter(|&b|b).count();
        let mut wires = if bins == 0 { 0 } else { arms + (bins-1)*n };
        let mut modules = n * self.bank.slots.iter().sum::<usize>();
        for unit in &self.stages {
            machines += 1 + usize::from(!unit.returns_to_belt());
            hands += unit.pickups as usize + 1 + usize::from(!unit.returns_to_belt());
            if !unit.returns_to_belt() && unit.fresh.len() > 1 {
                wires += unit.pickups as usize;
            }
            modules += unit.assembly + unit.recovery;
        }
        (machines, wires, self.size().0, hands, modules)
    }

    pub(super) fn work(&self, job: &Job) -> f64 {
        let db = job.rules();
        let time = |recipe: &str, key: &str| {
            let m = &db.machines[key];
            let slots = job.speed_override(recipe).unwrap_or(m.slots);
            let speed = m.speed
                * job.quality.machines.multiplier(db)
                * job.modules.speed_factor(db, 0, slots, 0.);
            db.recipes[recipe].time / speed
        };
        let salvage = self
            .bank
            .stages
            .iter()
            .flat_map(|s| s.iter())
            .map(|(k, q)| {
                let name = format!("{k}-recycling");
                q * time(&name, RECYCLER)
            })
            .sum::<f64>();
        salvage
            + self
                .stages
                .iter()
                .map(|s| {
                    let make = s.runs * time(&s.recipe, &s.machine);
                    let back = if s.returns_to_belt() {
                        0.
                    } else {
                        s.product_s * time(&s.reverse, RECYCLER)
                    };
                    make + back
                })
                .sum::<f64>()
    }

    pub(super) fn saving(&self, factors:&Rates)->f64 {
        self.stages.iter().filter(|s|!s.returns_to_belt()).map(|s|s.runs*factors.get(&s.recipe).copied().unwrap_or_default()).sum()
    }

    fn better(&self, other: &Self, profiles:&super::Returns<'_>) -> bool {
        let job=profiles.job;
        if !profiles.savings.is_empty() {
            if self.score().0 != other.score().0 {
                return self.score().0 < other.score().0;
            }
            let price=|x:&Layout| x.score().0 as f64-x.saving(&profiles.savings);
            let diff=price(self)-price(other);
            if diff.abs()>EPS {return diff<0.;}
        }
        if job.surplus_strategy == SurplusStrategy::Manufacture
            || job.surplus_strategy == SurplusStrategy::Auto && super::super::joint(job)
        {
            let (a, b) = (self.work(job), other.work(job));
            if (a - b).abs() > EPS {
                return a < b;
            }
        }
        self.score() < other.score()
            || self.score() == other.score() && self.margin() > other.margin()
    }

    fn margin(&self) -> f64 {
        self.stages
            .iter()
            .map(|s| s.capacity)
            .fold(f64::INFINITY, f64::min)
    }

    pub(super) fn plan(rates: &Rates, job: &Job, stacked: bool) -> Answer<Self> {
        Self::fit(rates, job, stacked, 0)
    }

    pub(super) fn fit(rates: &Rates, job: &Job, stacked: bool, pitch: i32) -> Answer<Self> {
        Self::allocate(rates, rates, job, stacked, pitch)
    }

    pub(super) fn allocate(
        rates: &Rates,
        available: &Rates,
        job: &Job,
        stacked: bool,
        pitch: i32,
    ) -> Answer<Self> {
        Self::guided(rates,available,job,stacked,pitch,&Rates::new())
    }
    pub(super) fn guided(
        rates: &Rates,
        available: &Rates,
        job: &Job,
        stacked: bool,
        pitch: i32,
        savings:&Rates,
    ) -> Answer<Self> {
        let mut profiles = super::Returns::new(job);
        profiles.savings.clone_from(savings);
        profiles.supply(rates, available);
        if pitch >= 7 {
            profiles.depth = (pitch - 1) / 2;
        }
        let mut best = Self {
            bank: profiles.bank(rates, stacked)?,
            stages: Vec::new(),
        };
        if job.surplus_strategy == SurplusStrategy::Direct {
            return Ok(best);
        }
        let overlap = if !stacked && super::super::joint(job) {
            super::super::frontage(job)
        } else {
            0
        };
        let slack=if !savings.is_empty() && stacked {
            // A pair can occupy the vacant face of the last return column.
            best.bank.pose.size.0
        }else{0};
        let width = best.size().0 + overlap + slack;
        let devices = best.score().0 + 2 * usize::from(overlap > 0);
        // A nonempty residual always reserves a closed pair. Each forming
        // stage also consumes at least one machine from the same budget.
        if devices <= 2 {
            return Ok(best);
        }
        let mut choices = Loop::candidates(available, job, stacked);
        choices.retain(|s| {
            s.fresh
                .iter()
                .all(|(k, q)| rates.get(k).is_some_and(|v| *v + EPS >= *q))
        });
        // An enclosed loop can share two columns with a final unpaired recycler.
        choices.sort_by_key(|s| (!s.returns_to_belt(), s.pickups));
        best.explore(
            &mut profiles,
            rates,
            &choices,
            &mut Vec::new(),
            (width, devices),
            stacked,
        );
        Ok(best)
    }

    // Only independent fresh feeds can run concurrently without a metering circuit.
    // Subtract net uptake and carry any exported product into the next stage.
    fn explore(
        &mut self,
        profiles: &mut super::Returns<'_>,
        rates: &Rates,
        choices: &[Loop],
        path: &mut Vec<Loop>,
        budget: (i32, usize),
        stacked: bool,
    ) {
        let (width, devices) = budget;
        let count = |u: &Loop| 1 + usize::from(!u.returns_to_belt());
        let occupied = 2 + path.iter().map(count).sum::<usize>();
        if occupied >= devices {
            return;
        }
        for (i, unit) in choices.iter().enumerate() {
            if occupied + count(unit) > devices {
                continue;
            }
            if path
                .iter()
                .any(|s| s.fresh.keys().any(|k| unit.fresh.contains_key(k)))
            {
                continue;
            }
            let cost = Self::frontage(path.iter().chain(std::iter::once(unit)));
            let minimum = crate::recovery::pairs::catalog()
                .iter()
                .map(|p| p.size.0)
                .min()
                .unwrap_or_default();
            if cost + minimum - 2 > width {
                continue;
            }
            let mut rest = rates.clone();
            for (k, q) in &unit.fresh {
                *rest.get_mut(k).unwrap() -= q;
            }
            if unit.returns_to_belt() {
                *rest.entry(unit.output.clone()).or_default() += unit.exported;
            }
            rest.retain(|_, q| *q > EPS);
            let mut loose = Rates::new();
            for stage in path
                .iter()
                .chain(std::iter::once(unit))
                .filter(|s| s.returns_to_belt())
            {
                *loose.entry(stage.output.clone()).or_default() += stage.exported;
            }
            let Ok(bank) = Bank::with_returns(&rest, stacked, &loose, profiles) else {
                continue;
            };
            path.push(unit.clone());
            let candidate = Self {
                bank,
                stages: path.clone(),
            };
            if candidate.size().0 <= width
                && candidate.score().0 <= devices
                && candidate.better(self, profiles)
            {
                *self = candidate;
            }
            if choices[i + 1..].iter().any(|next| {
                Self::frontage(path.iter().chain(std::iter::once(next))) + minimum - 2 <= width
            }) {
                self.explore(profiles, &rest, &choices[i + 1..], path, budget, stacked);
            }
            path.pop();
        }
    }

    pub(super) fn assign(&mut self, available: &Rates, job: &Job, pitch: i32) {
        let mut net = available.clone();
        for stage in &self.stages {
            for (name, q) in &stage.fresh {
                *net.entry(name.clone()).or_default() -= q;
            }
            if stage.returns_to_belt() {
                *net.entry(stage.output.clone()).or_default() += stage.exported;
            }
        }
        net.retain(|_, q| *q > EPS);
        let depth = if self.bank.gaps == 0 && pitch >= 7 {
            (pitch - 1) / 2
        } else {
            super::BEACON_COLUMN
        };
        self.bank.assign(&net, job, depth);
    }
    pub(super) fn build(&self, b: &mut Board, start: P, rates: &Rates) -> Answer<()> {
        self.fill(b, start, rates, (self.bank.pairs + 1) / 2)
    }

    /// Only pairs outside the shared beacon columns can change sides.
    /// The leading half-column of a closed manufacturing loop stays clear.
    pub(super) fn flanks(&self, job: &Job, rates: &Rates) -> Vec<Board> {
        let fixed = self.fixed_pairs();
        let mut variants = Vec::new();
        for count in ((fixed + 1) / 2)..=self.bank.pairs - fixed / 2 {
            if count == (self.bank.pairs + 1) / 2 {
                continue;
            }
            let mut b = Board::default();
            if job.quality.build(job.modules, || self.fill(&mut b, P::default(), rates, count)).is_ok() {
                variants.push(b);
            }
        }
        variants
    }

    fn fixed_pairs(&self) -> i32 {
        (4 * self.bank.gaps).min(self.bank.pairs)
    }

    fn fill(&self, b: &mut Board, start: P, rates: &Rates, above: i32) -> Answer<()> {
        let mut feed = rates.clone();
        let mut x = 0;
        let n = self
            .stages
            .partition_point(|s| s.returns_to_belt() && s.frontage < 5);
        for shared in self.stages[..n].chunks(2) {
            let p = start + P(x, 0);
            for (unit, side) in shared.iter().zip([1, -1]) {
                unit.shared(b, p, side)?;
            }
            for i in 0..shared[0].width() {
                let at = p + P(i, 0);
                if i == 2 {
                    for unit in shared {
                        *feed.entry(unit.output.clone()).or_default() += unit.exported;
                    }
                }
                b.belt(at, E)?;
                for k in feed.keys() {
                    b.tag(at, k);
                }
            }
            x += shared[0].width();
        }
        for (index, unit) in self.stages.iter().enumerate().skip(n) {
            let p = start + P(x, 0);
            let corner = if unit.returns_to_belt() {
                4
            } else {
                unit.pickups + 1
            };
            let width = if index + 1 == self.stages.len() {
                self.offset() - x
            } else {
                unit.width()
            };
            for (at, d) in std::iter::once((p, N))
                .chain((0..=corner).map(|i| (p + P(i, -1), if i == corner { S } else { E })))
                .chain((corner..width).map(|i| (p + P(i, 0), E)))
            {
                b.belt(at, d)?;
                for k in feed.keys() {
                    b.tag(at, k);
                }
                if unit.returns_to_belt() && at.0 >= p.0 + 3 {
                    b.tag(at, &unit.output);
                }
            }
            unit.build(b, p)?;
            if unit.returns_to_belt() {
                *feed.entry(unit.output.clone()).or_default() += unit.exported;
            }
            if unit.pocket {
                b.beacon(p + P(width - 2, -3))?;
            }
            x += width;
        }
        let odd = i32::from(self.pocket());
        let mut towers = Board::default();
        self.bank.towers(&mut towers, start + P(self.offset(), 0))?;
        let mut bank = self.bank.clone();
        let mut end = None;
        let mut placements = Vec::new();
        let mut remaining = [above, bank.pairs - above];
        let mut columns = [0, odd];
        for i in 0..bank.pairs {
            let preferred = i as usize % 2;
            let side = if remaining[preferred] == 0 { 1 - preferred } else { preferred };
            let x = self.offset() + bank.column(columns[side]);
            columns[side] += 1;
            remaining[side] -= 1;
            let origin = start + P(x, 0);
            let upper = side == 0;
            let intake = bank.pickups[i as usize];
            bank.pose = self.bank.covered(&towers, origin, i, intake.arms)?;
            end = bank.pickups(upper, intake.arms).map(|v| x + v).chain(end).max();
            placements.push((origin, upper, intake, bank.pose));
        }
        let end = end.ok_or("回收单元缺少取料位置")?;
        for x in self.offset()..=end {
            b.belt(start + P(x, 0), E)?;
            for k in feed.keys() {
                b.tag(start + P(x, 0), k);
            }
        }
        b.append(&towers, P::default())?;
        for (origin, upper, intake, pose) in placements {
            bank.pose = pose;
            bank.pair(b, origin, upper, &feed, intake)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::data;

    fn blended_feed() -> Rates {
        Rates::from([
            ("processing-unit".into(), 7.),
            ("steel-plate".into(), 14.),
            ("iron-gear-wheel".into(), 50.),
            ("concrete".into(), 20.),
            ("advanced-circuit".into(), 10.),
            ("solid-fuel".into(), 24.),
            ("low-density-structure".into(), 3.),
            ("ice".into(), 12.),
            ("stone".into(), 12.),
        ])
    }

    #[test]
    fn mixed_loops_respect_ingredient_supply_and_actual_belt_layers() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let mut rates = blended_feed();
        let single = Loop::candidates(&rates, &job, false);
        let loose = single.iter().find(|u| u.recipe == "recycler").unwrap();
        assert!(loose.fresh.iter().all(|(k, &q)| q <= rates[k]));
        let packed = Loop::candidates(&rates, &job, true);
        assert!(packed.iter().any(|u| u.recipe == loose.recipe && u.runs > loose.runs));
        let mut board = Board::default();
        let size = super::super::stacked_build(&mut board, P(0, 0), &rates, &job, 0)?;
        assert_eq!(size, super::super::stacked_size(&rates, &job)?);
        let variants = Loop::candidates(&rates, &job, true);
        for name in ["recycler", "roboport", "centrifuge"] {
            assert!(variants.iter().any(|u| u.recipe == name), "{name}");
        }
        rates.remove("processing-unit");
        assert!(Loop::candidates(&rates, &job, true)
            .iter()
            .all(|u| u.recipe != "recycler"));
        Ok(())
    }

    #[test]
    fn mixed_loop_returns_displace_fresh_feed_and_block_only_matching_pickups() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let rates = blended_feed();
        let stage = Loop::candidates(&rates, &job, true)
            .into_iter()
            .find(|s| s.recipe == "recycler" && !s.returns_to_belt())
            .unwrap();
        assert_eq!(stage.fresh.len(), 4);
        let cycles = stage.fresh["iron-gear-wheel"] / 30.;
        for (k, amount) in [
            ("steel-plate", 15.),
            ("processing-unit", 4.5),
            ("concrete", 15.),
        ] {
            assert!((stage.fresh[k] - cycles * amount).abs() < EPS, "{k}");
        }
        let mut board = Board::default();
        let p = P(-11, -17);
        let mut rest = rates.clone();
        for (k, q) in &stage.fresh {
            *rest.get_mut(k).unwrap() -= q;
        }
        let layout = Layout {
            bank: Bank::for_belt(&rest, &job, true)?,
            stages: vec![stage.clone()],
        };
        let size = layout.size();
        layout.build(&mut board, p, &rates)?;
        assert!(board.occ.keys().all(|&q| {
            let offset = q - p;
            (0..size.0).contains(&offset.0) && offset.1.abs() <= size.1 / 2
        }));
        let mut arms = 0;
        for (i, e) in board.entities.iter().enumerate() {
            if e.attrs["filter_mode"] == "blacklist" {
                assert_eq!(e.attrs["control_behavior"]["circuit_set_filters"], true);
                assert!(board.wires.iter().any(|&[a, k, b, l]| b == i + 1
                    && k == 1
                    && l == 1
                    && board.entities[a - 1].name == BIN));
                arms += 1;
            }
        }
        assert_eq!(arms, stage.pickups);
        Ok(())
    }

    #[test]
    fn self_returning_products_rejoin_the_mixed_belt() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora"}"#)?;
        let rates = blended_feed();
        let routes = Loop::candidates(&rates, &job, true);
        let unit = routes.into_iter().find(|s| s.recipe == "landfill").unwrap();
        assert!(unit.returns_to_belt());
        assert!((unit.exported * 50. - unit.fresh["stone"]).abs() < EPS);
        let mut rest = rates;
        *rest.get_mut("stone").unwrap() -= unit.fresh["stone"];
        rest.insert(unit.output.clone(), unit.exported);
        let bank = Bank::plan(&rest, &job)?;
        assert!((bank.stages[0]["landfill"] - unit.exported / (1. - 0.25_f64.powi(2))).abs() < EPS);
        let mut board = Board::default();
        unit.build(&mut board, P(0, 0))?;
        assert_eq!(board.get(P(3, 0)).unwrap().d, S);
        Ok(())
    }

    #[test]
    fn two_independent_products_share_one_straight_pickup_belt() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora","surplus_strategy":"manufacture"}"#)?;
        let feed = blended_feed();
        let mut stages = Loop::candidates(&feed, &job, true);
        stages.retain(|s| {
            s.returns_to_belt() && matches!(s.recipe.as_str(), "recycler" | "landfill")
        });
        assert_eq!(stages.len(), 2);
        let mut rest = feed.clone();
        let mut products = Rates::new();
        for stage in &stages {
            for (k, q) in &stage.fresh {
                *rest.get_mut(k).unwrap() -= q;
            }
            rest.insert(stage.output.clone(), stage.product_s);
            products.insert(stage.output.clone(), stage.product_s);
        }
        let bank = Bank::with_returns(
            &rest,
            true,
            &products,
            &mut super::super::Returns::new(&job),
        )?;
        let program = Layout { bank, stages };
        let mut b = Board::default();
        program.build(&mut b, P::default(), &feed)?;
        assert_eq!(program.offset(), 3);
        assert_eq!(
            crate::salvage::manifest([&b], &feed, true)["manufacturing"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        for x in 0..3 {
            assert_eq!(b.get(P(x, 0)).unwrap().d, E);
        }
        for y in [-1, 1] {
            let arm = b.get(P(2, y)).unwrap();
            assert_eq!(arm.pos.step(arm.d, -1), P(2, 0));
        }
        for product in products.keys() {
            assert!(!b.get(P(1, 0)).unwrap().cargo.contains(product));
            assert!(b.get(P(2, 0)).unwrap().cargo.contains(product));
        }
        Ok(())
    }

    #[test]
    fn single_ingredient_loop_fits_inside_the_mixed_bank() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora","beacons":false}"#)?;
        let r = &data().recipes["scrap-recycling"];
        let rates = r
            .outputs
            .iter()
            .map(|(k, n)| (k.clone(), scalar(&r.output(k, *n, &decimal(180.)))))
            .collect::<Rates>();
        let direct = Bank::plan(&rates, &job)?;
        let layout = Layout::plan(&rates, &job, false)?;
        let stage = layout.stages.first().unwrap();
        assert!(stage.fresh.contains_key("steel-plate"));
        assert_eq!(stage.recipe, "steel-chest");
        assert_eq!((stage.assembly, stage.recovery), (0, 0));
        assert!(layout.size().0 <= direct.size().0);
        assert!(layout.bank.pairs + 1 < direct.pairs);
        let mut board = Board::default();
        let p = P(-21, 8);
        let size = super::super::build(&mut board, p, &rates, &job)?;
        assert_eq!(size, layout.size());
        assert!(board.occ.keys().all(|&q| {
            let offset = q - p;
            (0..size.0).contains(&offset.0) && offset.1.abs() <= size.1 / 2
        }));
        let tail = p + P(size.0 - 1, 0);
        assert!(board
            .entities
            .iter()
            .any(|e| e.name == BULK && e.pos.step(e.d, 1) == tail));
        Ok(())
    }

    #[test]
    fn loop_adapts_to_recipe_machine_and_ingredient_limits() -> Answer<()> {
        let mut job = Job::parse("{}")?;
        job.machine_modules = false;
        job.beacons = false;
        let mut rates = Rates::from([("iron-plate".into(), 10.), ("solid-fuel".into(), 3.)]);
        let layout = Layout::plan(&rates, &job, false)?;
        let stage = layout.stages.first().unwrap();
        assert!(stage.fresh.contains_key("iron-plate"));
        assert_eq!(stage.recipe, "iron-chest");
        job.buildings
            .insert("iron-chest".into(), "assembling-machine-2".into());
        assert_eq!(
            Layout::plan(&rates, &job, false)?
                .stages
                .first()
                .unwrap()
                .machine,
            "assembling-machine-2"
        );
        job.recipes
            .insert("iron-chest".into(), "another-source".into());
        assert!(Layout::plan(&rates, &job, false)?
            .stages
            .first()
            .is_none_or(|u| u.recipe != "iron-chest"));
        job.recipes.clear();
        rates.insert("iron-plate".into(), 80.);
        assert!(Layout::plan(&rates, &job, false)?.stages.is_empty());
        Ok(())
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;
    #[test]
    fn a_planned_compression_cycle_survives_placement_and_returns_only_its_own_inputs() -> Answer<()>
    {
        let job = Job::parse(r#"{"surface":"fulgora","surplus_strategy":"manufacture"}"#)?;
        let rates = Rates::from([
            ("iron-gear-wheel".to_owned(), 40.),
            ("steel-plate".to_owned(), 20.),
            ("processing-unit".to_owned(), 6.),
            ("concrete".to_owned(), 20.),
        ]);
        let op = Loop::candidates(&rates, &job, true)
            .into_iter()
            .find(|s| s.recipe == "recycler" && !s.returns_to_belt())
            .unwrap();
        let mut part = Board::default();
        op.build(&mut part, P(0, 0))?;
        part.rotate_cw();
        let mut b = Board::default();
        b.append(&part, P(10, 20))?;
        let report = crate::salvage::manifest([&b], &rates, true);
        let rows = report["manufacturing"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        let recipe = &rows[0];
        let ops = job.rules();
        let entity = b.entities.iter().find(|e| e.recovery.is_some()).unwrap();
        assert_eq!(
            entity.center(),
            (recipe["x"].as_f64().unwrap(), recipe["y"].as_f64().unwrap())
        );
        for (k, n) in &ops.recipes[&op.recipe].inputs {
            assert!(
                (op.fresh[k] + op.returned.get(k).copied().unwrap_or_default() - n * op.runs).abs()
                    < EPS
            );
            assert!(op.fresh[k] <= rates[k] + EPS);
        }
        Ok(())
    }

    #[test]
    fn direct_disposal_never_allocates_a_manufacturing_stage() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora","surplus_strategy":"direct"}"#)?;
        let rates = Rates::from([("stone".to_owned(), 90.), ("ice".to_owned(), 42.)]);
        let plan = Layout::allocate(&rates, &rates, &job, true, 11)?;
        assert!(plan.stages.is_empty());
        Ok(())
    }
}

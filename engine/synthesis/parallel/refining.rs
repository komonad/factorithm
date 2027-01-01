//! A refinery exposes three adjacent product headers. The heavy fraction
//! feeds a second row, while the two other fractions continue to their sinks.
use super::{
    assembly::Chain,
    cascade::{ingredient, source},
    casting::Casting,
    manifold::Bank,
    *,
};

struct Network<'a> {
    plan: &'a Plan,
    chain: Chain<'a>,
    cast: Casting<'a>,
    bank: Bank<'a>,
    column: usize,
    cracking: usize,
    acid: usize,
    sulfur: usize,
    polymer: usize,
    crude: &'a str,
    water: &'a str,
    gas: &'a str,
    heavy: &'a str,
    mineral: &'a str,
    powder: &'a str,
    towers: i32,
}

impl<'a> Network<'a> {
    fn derive(job: &Job, plan: &'a Plan, shape: Shape) -> Option<Self> {
        let ops = &plan.processes;
        let chain = Chain::derive(plan, job.utilization, shape)?;
        let bank = (0..ops.len()).find_map(|i| Bank::derive(plan, i, job.utilization))?;
        let cast = (0..ops.len()).find_map(|i| Casting::derive(plan, i, job.utilization))?;
        if cast.feed != chain.solid || cast.liquids != chain.row.inputs || bank.feeds.len() != 2 {
            return None;
        }
        let gas = bank.feeds[0].fluid;
        let column = ops
            .iter()
            .position(|op| op.outputs.contains_key(gas) && op.outputs.contains_key(bank.fluid))?;
        let refinery = &ops[column];
        let heavy = refinery
            .outputs
            .keys()
            .find(|&k| k != gas && k != bank.fluid)?
            .as_str();
        let cracking = ops
            .iter()
            .position(|op| op.inputs.contains_key(heavy) && op.outputs.contains_key(bank.fluid))?;
        let [water, crude] = ingredient(refinery, true).try_into().ok()?;
        let acid = source(plan, chain.row.liquid)?;
        let powder = ops[acid]
            .inputs
            .keys()
            .find(|&k| !data().is_fluid(k) && k != chain.iron)?
            .as_str();
        let sulfur = source(plan, powder)?;
        let polymer = source(plan, chain.solid)?;
        let [mineral] = ingredient(&ops[polymer], false).try_into().ok()?;
        if !ops[acid].inputs.contains_key(water)
            || !ops[sulfur].inputs.contains_key(gas)
            || !ops[polymer].inputs.contains_key(gas)
            || !ops[cracking].inputs.contains_key(water)
            || [column, acid, sulfur, polymer]
                .iter()
                .any(|&i| data().machines[&ops[i].machine].size != 5)
            || data().machines[&ops[cracking].machine].size != 3
        {
            return None;
        }
        let copies = |id: usize, k| {
            (ops[id].runs_s / (ops[id].capacity(k) * job.utilization) - EPS).ceil() as i32
        };
        let towers = copies(column, 4);
        let converters = copies(cracking, 4);
        if towers < 1 || converters < 1 || converters > towers {
            return None;
        }
        Some(Self {
            plan,
            chain,
            cast,
            bank,
            column,
            cracking,
            acid,
            sulfur,
            polymer,
            crude,
            water,
            gas,
            heavy,
            mineral,
            powder,
            towers,
        })
    }
    fn unit(&self, b: &mut Board, id: usize, p: P, d: u8, mirror: bool) -> Answer<()> {
        rows::oriented_machine(b, self.plan, id, p, d, mirror, false)
            .ok_or_else(|| format!("{} 液体接点冲突 {p:?}", self.plan.processes[id].recipe))
    }

    // Parallel columns turn the casting feeds through a right angle. The
    // short and long strokes service the two different receiving distances.
    fn folded(&self, b: &mut Board, shape: &Shape) -> Answer<P> {
        let row = &self.chain.row;
        let [iron, copper] = row.inputs;
        let inset = 18 + shape.gap as i32;
        self.chain.paired(b, self.plan, P(inset, 0))?;
        let out = self.chain.downstream(b, self.plan, P(inset - 22, 0))?;
        self.unit(b, self.acid, P(3, 4), N, true)?;
        self.unit(b, self.sulfur, P(9, 4), N, false)?;
        self.unit(b, row.sources[0], P(3, 12), N, false)?;
        self.unit(b, row.sources[1], P(9, 17), N, true)?;
        self.unit(b, self.polymer, P(3, 18), W, true)?;
        b.machine(&self.plan.processes[row.center], P(9, 12), N)?;
        for p in [P(3, 8), P(7, 21)] {
            b.beacon(p)?;
        }
        for (arm, p, d, k) in [
            (BULK, P(6, 4), E, self.powder),
            (inserters::LONG, P(5, 8), S, self.chain.iron),
            (BULK, P(6, 11), W, self.chain.iron),
            (BULK, P(8, 14), S, self.chain.wire),
            (BULK, P(9, 14), S, self.chain.wire),
            (STACK, P(11, 12), W, row.supply),
            (STACK, P(11, 13), W, row.supply),
            (inserters::LONG, P(4, 22), S, self.mineral),
            (inserters::LONG, P(5, 22), S, self.mineral),
        ] {
            b.add(arm, p, d, json!({}))?;
            b.tag(p, k);
        }
        for x in 1..=3 {
            b.add(STACK, P(x, 21), N, json!({}))?;
            b.tag(P(x, 21), self.chain.solid);
        }
        b.port(P(0, 15), iron, false)?;
        b.pipe(P(1, 15), iron)?;
        landing(b, iron, P(3, 15), E, 10)?;
        let underpass = shape.nesting.is_some_and(|p| p.underpass);
        if shape.nesting.is_some_and(|p| p.flexible_port) {
            let target = b
                .faces
                .iter()
                .filter(|(_, _, k)| k == copper)
                .map(|(p, _, _)| *p)
                .min_by_key(|p| p.0)
                .ok_or("没有可用的液体触点")?;
            let upper = (0..target.1)
                .rev()
                .map(|y| P(0, y))
                .find(|p| {
                    !b.occ.contains_key(p)
                        && !b.occ.contains_key(&p.step(E, 1))
                        && [N, S]
                            .into_iter()
                            .all(|d| !b.get(p.step(d, 1)).is_some_and(|e| e.name == FLUID))
                })
                .ok_or("无上游液体入口")?;
            b.port(upper, copper, false)?;
            under(b, P(3, 22), P(10, 22))?;
            straight(b, P(1, 22), P(2, 22))?;
            b.belt(P(11, 22), E)?;
        } else if underpass {
            let turn = b
                .faces
                .iter()
                .filter(|(_, _, k)| k == copper)
                .map(|(p, _, _)| *p)
                .min_by_key(|p| p.distance(P(0, 23)))
                .ok_or("没有可用的液体触点")?;
            let target = turn;
            let turn = target.0;
            let inlet = P(0, 23);
            b.port(inlet, copper, false)?;
            landing(b, copper, inlet.step(E, 1), E, turn - 2)?;
            span(b, copper, P(turn, inlet.1), target)?;
            track::fixed(b, P(1, 22), 10, &BTreeSet::from([0, 1, 2]))?;
        } else {
            straight(b, P(1, 22), P(2, 22))?;
            under(b, P(3, 22), P(10, 22))?;
            b.belt(P(11, 22), E)?;
            b.port(P(0, 23), copper, false)?;
            span(b, copper, P(1, 23), P(9, 23))?;
            span(b, copper, P(9, 22), P(9, 20))?;
        }
        if underpass || shape.nesting.is_some_and(|p| p.compact_merge) {
            under(b, P(12, 22), P(12, 20))?;
            path(b, &[P(12, 19), P(12, 11)], E)?;
        } else {
            path(b, &[P(12, 23), P(12, 11)], E)?;
        }
        fork(b, P(13, 11), E)?;
        for (y, target) in [(10, 8), (11, 12)] {
            path(b, &[P(14, y), P(14, target), P(inset - 4, target)], E)?;
        }
        if shape.overlap > 0 {
            let x = inset + 19
                - shape.overlap as i32
                - shape.nesting.map_or(0, |s| s.overlap_columns as i32);
            if shape.nesting.is_some_and(|p| p.compact_merge) {
                span(b, iron, P(14, 15), P(14, 20))?;
                track::header(b, iron, P(14, 20), P(x, 20))?;
            } else {
                span(b, iron, P(14, 15), P(14, 21))?;
                span(b, iron, P(15, 21), P(x, 21))?;
            }
        } else {
            span(b, iron, P(14, 15), P(14, 13))?;
            for (x, w) in [(15, inset - 12), (inset + 4, 6), (inset + 11, 8)] {
                landing(b, iron, P(x, 13), E, w)?;
            }
        }
        b.port(P(0, 24), self.mineral, false)?;
        Ok(out)
    }
}

use crate::solver::nesting::{Silhouette, Space};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Contacts {
    #[default]
    Track,
    Pipe,
    Joint,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Choice {
    offsets: [[i32; 2]; 5],
    extent: [i32; 2],
    reflected: bool,
    approach: u8,
    underpass: bool,
    compact_merge: bool,
    flexible_port: bool,
    pub(super) leading_span: bool,
    pub(super) clear_header: bool,
    contacts: Contacts,
    direct_intake: bool,
    trunk: bool,
    pub(super) align_discharge: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) medium_grid: bool,
    pub(super) mixed_grid: bool,
    pub(super) bank: BankPattern,
    pub(super) complete_lines: bool,
    pub(super) shared_fields: bool,
    pub(super) overlap_columns: u8,
    pub(super) compact_ends: bool,
    pub(super) return_belt: bool,
    pub(super) fill_output: bool,
    mobile: u8,
    preflight: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum BankPattern {
    #[default]
    Lateral,
    Aligned,
    Interlocked,
    Stepped,
}

impl Choice {
    pub(super) fn pocket(self) -> bool {
        self.bank == BankPattern::Interlocked
    }
    fn structural(self) -> bool {
        self.bank != BankPattern::Lateral
    }

    pub(super) fn validate(self, shape: &Shape) -> Answer<()> {
        require(self.approach <= 2 && self.mobile < 32, "组件装配方式无效")?;
        require(!self.medium_grid || !self.mixed_grid, "供电方案冲突")?;
        let lattice = matches!(self.bank, BankPattern::Aligned | BankPattern::Interlocked);
        require(
            !shape.paired_return || lattice,
            "相对进液口需要成对的直插列",
        )?;
        require(
            matches!(self.overlap_columns, 0 | 2 | 3) && (self.overlap_columns == 0 || lattice),
            "生产排端部需要与端列节距匹配",
        )?;
        require(
            !self.compact_ends || lattice && self.overlap_columns == 3,
            "收紧端部需要完整的端列交叠",
        )?;
        require(!self.pocket() || shape.side_transfer, "交错排需要侧向换道")?;
        require(
            !self.return_belt || shape.side_output && shape.side_feed,
            "回转带需要铸造排的侧向进出料",
        )?;
        Ok(())
    }

    pub(super) fn probe_small(&self) -> bool {
        self.structural()
            || self.mobile == 0 && !self.preflight && !self.direct_intake && !self.align_discharge
    }
}

#[derive(Clone)]
struct Blocks {
    loose: Vec<(usize, coverage::Mobile)>,
    parts: [Board; 5],
    stops: BTreeSet<i32>,
    rail: i32,
    feeds: [(Pin, Pin); 2],
    source: Pin,
    drain: Pin,
    intake: P,
    width: i32,
}

impl Network<'_> {
    fn reaction(&self, reflected: bool, pocket: bool) -> Answer<Board> {
        let mut b = Board::default();
        let process = &self.plan.processes[self.column];
        let radius = data().machines[&process.machine].size / 2;
        let pitch = 2 * radius + 1 + dimensions(BEACON, N).0;
        let middle = pitch / 2;
        let taps =
            crate::geometry::oriented_sockets(&process.machine, &process.recipe, S, reflected)?;
        let offset = |name: &str| {
            taps.iter()
                .find(|s| s.fluid == name && s.primary)
                .map(|s| P(s.dx, s.dy))
                .ok_or_else(|| format!("缺少供液口 {name}"))
        };
        let inlet = offset(self.crude)?.step(N, 1);
        let water = offset(self.water)?;
        let gas = offset(self.gas)?;
        let product = offset(self.bank.fluid)?;
        let mut discharge = vec![];
        for j in 0..=self.towers {
            let x = j * pitch - middle;
            for y in [water.1, 0] {
                b.beacon(P(x, y))?;
            }
        }
        for j in 0..self.towers {
            let p = P(j * pitch, 0);
            let q = rows::paired_machines(
                &mut b,
                self.plan,
                (self.column, p, S, reflected),
                (self.cracking, N, !reflected),
                self.heavy,
            )?;
            let second = b.get(q).ok_or("无接收设备")?.sockets()?;
            let tap = |k: &str| {
                second
                    .iter()
                    .find(|s| s.fluid == k && s.primary)
                    .map(|s| q + P(s.dx, s.dy))
                    .ok_or_else(|| format!("缺少接收口 {k}"))
            };
            let output = tap(self.bank.fluid)?;
            if pocket {
                let k = self.bank.fluid;
                let branch = output.step(N, 1);
                let heading = if output.0 > p.0 { E } else { W };
                let tap = output.step(heading, 1);
                let outer = heading == E && j + 1 == self.towers;
                let corner = branch.step(heading, if outer { radius } else { middle });
                span(&mut b, k, output, tap)?;
                span(&mut b, k, tap.step(N, 1), corner)?;
                let main = corner.step(N, 1);
                b.pipe(main, k)?;
                let stem = p + product;
                span(&mut b, k, stem, stem.step(S, 1))?;

                let first = main.step(heading ^ 2, 1);
                let end = stem.step(S, 1).step(heading, 1);
                landing(&mut b, k, first, heading ^ 2, first.distance(end))?;
            } else {
                discharge.push(output);
                discharge.push(P((p + product).0, output.1));
                span(
                    &mut b,
                    self.bank.fluid,
                    p + product,
                    *discharge.last().unwrap(),
                )?;
            }
            b.pipe(p + inlet, self.crude)?;
            if j + 1 < self.towers {
                for (k, tile) in [
                    (self.crude, p + inlet),
                    (self.water, p + water),
                    (self.gas, p + gas),
                    (self.water, tap(self.water)?),
                ] {
                    landing(&mut b, k, tile.step(E, 1), E, pitch - 2)?;
                }
            }
        }
        if pocket {
            return Ok(b);
        }
        let a = discharge.iter().min().copied().ok_or("无共用供液排")?;
        let z = *discharge.iter().max().unwrap();
        span(&mut b, self.bank.fluid, a, z)?;
        Ok(b)
    }

    fn paired_sources(&self, b: &mut Board, origin: P, approach: u8) -> Answer<(Pin, [Pin; 2])> {
        let radius = data().machines[&self.plan.processes[self.polymer].machine].size / 2;
        let spacing = radius + 2;
        let at = |x, y| origin + P(x, y);
        let elbow = approach == 2;
        let stem = at(0, -spacing - 1);
        let entry = if elbow {
            b.belt(stem, S)?;
            Pin::new(stem, E)
        } else {
            Pin::new(stem, S)
        };
        under(b, stem.step(S, i32::from(elbow)), at(0, -1))?;
        b.belt(origin, S)?;
        for d in [E, W] {
            let p = origin.step(d ^ 2, spacing);
            self.unit(b, self.polymer, p, d ^ 2, d == W)?;
            let arm = p.step(d, radius + 1);
            b.add(BULK, arm, d, json!({}))?;
            b.tag(arm, self.mineral);
            b.beacon(p.step(S, spacing + 2))?;
            for side in [N, S] {
                let shift = if elbow && side == N && d == E {
                    -1
                } else {
                    i32::from(d == W || approach == 1 && side == N)
                };
                for dx in -1..=1 {
                    let hand = p.step(side, radius + 1) + P(dx + shift, 0);
                    b.add(STACK, hand, side ^ 2, json!({"override_stack_size":12}))?;
                    b.tag(hand, self.cast.feed);
                }
            }
        }
        let mut gas = b.pipes[self.gas].clone();
        gas.sort();
        span(b, self.gas, gas[0], *gas.last().unwrap())?;
        let mut outlets = [Pin::new(origin, E); 2];
        for (i, d) in [N, S].into_iter().enumerate() {
            let row = |x| origin.step(d, spacing) + P(x, 0);
            if elbow && d == N {
                path(
                    b,
                    &[
                        row(-spacing - radius),
                        row(-3),
                        row(-3).step(d ^ 2, 1),
                        row(-1).step(d ^ 2, 1),
                    ],
                    d,
                )?;
                b.belt(row(-2), E)?;
                under(b, row(-1), row(1))?;
            } else {
                let first = -spacing - 1 + i32::from(approach == 1 && d == N);
                path(
                    b,
                    &[
                        row(first),
                        row(1),
                        row(1).step(d ^ 2, 1),
                        row(3).step(d ^ 2, 1),
                    ],
                    d,
                )?;
            }
            let last = spacing + radius;
            straight(b, row(2), row(last))?;
            outlets[i] = Pin::new(row(last), E);
        }
        Ok((entry, outlets))
    }

    fn blocks(&self, shape: Shape, choice: Choice) -> Answer<Blocks> {
        let mut chain = Board::default();
        let end = self.folded(&mut chain, &shape)?;
        let (entry, _, _) = chain
            .ports
            .iter()
            .find(|(_, k, _)| k == self.mineral)
            .ok_or("缺少固体入口")?;
        let entry = *entry;
        let last = chain
            .entities
            .iter()
            .filter_map(|e| e.stroke())
            .map(|a| a.pickup.tile)
            .filter(|p| p.1 == entry.1)
            .map(|p| p.0)
            .max()
            .ok_or("无取料点")?;
        let source = Pin::new(P(last - 1, entry.1), E);
        straight(&mut chain, entry.step(E, 1), source.p)?;

        let mut foundry = Board::default();
        let mut supply = Board::default();
        let out = self.cast.draw(
            &mut foundry,
            self.plan,
            P::default(),
            &Shape {
                stack_layers: 1,
                ..shape
            },
        )?;
        foundry.port(out.step(E, 1), self.cast.item, true)?;
        let inlet = self.cast.inlets(&shape);
        let (drain, exit) = self.paired_sources(&mut supply, P::default(), choice.approach)?;
        let feeds = std::array::from_fn(|i| (exit[i], Pin::new(inlet[i], E)));
        let mut bank = Board::default();
        let mut last = self.bank.draw(&mut bank, self.plan, P::default(), &shape)?;
        // Keep both end fields whenever another row already pays for their width.
        let west = bank.bounds().0 .0;
        if choice.overlap_columns > 0
            && end.0 - (last.0 - west + 1) >= i32::from(choice.overlap_columns)
        {
            let mut wide = Board::default();
            let full = Shape {
                nesting: Some(Choice {
                    overlap_columns: 0,
                    compact_ends: false,
                    ..choice
                }),
                ..shape
            };
            let z = self.bank.draw(&mut wide, self.plan, P::default(), &full)?;
            if z.0 - wide.bounds().0 .0 + 1 <= end.0 {
                bank = wide;
                last = z;
            }
        }
        let width = end
            .0
            .max(last.0 - bank.bounds().0 .0 + 1)
            .max(out.0 - foundry.bounds().0 .0 + 1);
        for x in end.0 + 1..=width {
            chain.belt(P(x, end.1), E)?;
        }
        chain.port(P(width + 1, end.1), self.chain.row.product, true)?;
        bank.port(last.step(E, 1), self.bank.item, true)?;
        let tower = self.reaction(choice.reflected, choice.pocket())?;
        let intake = tower.pipes[self.crude]
            .iter()
            .min_by_key(|p| (p.1, p.0))
            .copied()
            .ok_or("无原料口")?;
        let stops = (0..self.cast.count)
            .filter(|_| !shape.dual_side_feed)
            .flat_map(|j| [8 * j + 4, 8 * j + 5])
            .collect();
        Ok(Blocks {
            loose: vec![],
            parts: [chain, foundry, bank, tower, supply],
            feeds,
            stops,
            rail: inlet[0].1,
            source,
            drain,
            intake,
            width: width + 2,
        })
    }
}

impl Blocks {
    fn contacts(&self, i: usize) -> BTreeSet<P> {
        let mut contacts = BTreeSet::new();
        if i == 0 {
            contacts.insert(self.source.next());
        }
        if i == 4 {
            contacts.insert(self.drain.before());
            for (start, _) in &self.feeds {
                contacts.insert(start.next());
            }
        }
        if i == 1 && !self.stops.is_empty() {
            contacts.insert(P(0, self.rail));
            contacts.extend(self.stops.iter().map(|&x| P(x, self.rail)));
        }
        contacts
    }
    fn release(&mut self, mask: u8) {
        for i in 0..self.parts.len() {
            if mask & (1 << i) == 0 {
                continue;
            }
            let fixed = self.contacts(i);
            self.loose.extend(
                coverage::release(&mut self.parts[i], &fixed)
                    .into_iter()
                    .map(|m| (i, m)),
            );
        }
    }
    fn space(&self) -> Option<Space> {
        let mut forms = Vec::new();
        for (i, b) in self.parts.iter().enumerate() {
            // A source can feed an adjacent belt directly. Its downstream
            // tile may be the receiving pin of the other module.
            let mut fixed = self.contacts(i);
            if i == 4 {
                for (start, _) in &self.feeds {
                    fixed.remove(&start.next());
                }
            }
            forms.push(Silhouette::read(b, fixed)?);
        }
        Space::new(forms, self.width)
    }
    fn materialize(
        &self,
        job: &Job,
        network: &Network<'_>,
        choice: Choice,
    ) -> Answer<arrange::Floor> {
        let at = choice.offsets.map(|[x, y]| P(x, y));
        let mut b = Board::default();
        let mut protect = BTreeSet::new();
        for (i, (part, p)) in self.parts.iter().zip(at).enumerate() {
            b.append(part, p)?;
            protect.extend(self.contacts(i).into_iter().map(|q| q + p));
        }
        if choice.pocket() {
            network.bank.service(&mut b, network.plan, at[2])?;
        }
        let (lo, hi) = b.bounds();
        require(lo == P(0, 0) && hi.0 == self.width, "接口未贴合边界")?;
        if choice.preflight && job.connected() {
            let saved = b.reserved.clone();
            b.reserved.extend(protect.iter());
            power::construction(&mut b, hi, job)?;
            b.reserved = saved;
        }
        let rail = |b: &mut Board| -> Answer<()> {
            if let Some(&end) = self.stops.last() {
                track::fixed(b, at[1] + P(0, self.rail), end, &self.stops)?;
            }
            Ok(())
        };
        if choice.contacts != Contacts::Pipe {
            rail(&mut b)?;
        }
        let mut branches = 0;
        if choice.contacts != Contacts::Joint {
            let saved = b.reserved.clone();
            b.reserved.extend(protect.iter());
            for k in network.chain.row.inputs {
                branches += crate::pipeline::dock(&mut b, k, hi).unwrap_or_default();
            }
            b.reserved = saved;
        }
        if choice.contacts == Contacts::Pipe {
            rail(&mut b)?;
        }
        let mut links = vec![];
        for (off, end) in self.feeds {
            let from = off.shift(at[4]);
            let to = end.shift(at[1]);
            if track::bridge(&mut b, from, to).is_err() {
                let op = &network.plan.processes[network.cast.step];
                let rate = op.runs_s * op.inputs[network.cast.feed] / self.feeds.len() as f64;
                links.push(fabric::Link {
                    from,
                    to,
                    item: network.cast.feed.to_owned(),
                    rate,
                });
            }
        }
        let shifts =
            coverage::restore(&mut b, &protect, &self.loose, &at, hi, choice.shared_fields)?;
        let from = self.source.shift(at[0]);
        let to = self.drain.shift(at[4]);
        let rate = network.plan.inputs_s[network.mineral];
        let link = fabric::Link {
            from,
            to,
            item: network.mineral.to_owned(),
            rate,
        };
        if choice.trunk {
            track::bridge(&mut b, from, to)?;
        } else {
            links.push(link);
        }
        let intake = self.intake + at[3];
        for name in [network.crude, network.water] {
            let target = if name == network.crude {
                intake
            } else {
                *self.parts[3].pipes[name]
                    .iter()
                    .min_by_key(|p| (p.0, p.1))
                    .ok_or("无进液口")?
                    + at[3]
            };
            let feed = (0..hi.1)
                .map(|y| P(0, y))
                .filter(|&p| {
                    !b.occ.contains_key(&p)
                        && !b.occ.contains_key(&p.step(E, 1))
                        && [N, S]
                            .iter()
                            .all(|&d| !b.get(p.step(d, 1)).is_some_and(|v| v.name == FLUID))
                })
                .min_by_key(|&p| p.distance(target))
                .ok_or("没有可用的流体输入边")?;
            b.port(feed, name, false)?;
            if choice.direct_intake {
                branches += crate::pipeline::dock(&mut b, name, hi).unwrap_or_default();
            }
        }
        Ok(arrange::Floor {
            b,
            size: hi,
            links,
            details: json!({"offsets":choice.offsets,"shifts":shifts.iter().map(|(a,z)|[a.0,a.1,z.0,z.1]).collect::<Vec<_>>(),"branches":branches,"paired":network.bank.pairs(),"sections":network.chain.row.count,"refining":network.towers}),
        })
    }

    fn score(&self, offsets: &[P]) -> i32 {
        let start = self.source.shift(offsets[0]).p;
        let end = self.drain.shift(offsets[4]).p;
        let mut cost = start.distance(end);
        for (a, z) in self.feeds {
            cost += 3 * (a.p + offsets[4]).distance(z.p + offsets[1]);
        }
        for (i, a) in self.parts.iter().enumerate() {
            for (k, ta) in &a.terminals {
                let d = self
                    .parts
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .filter_map(|(j, other)| {
                        let tb = other.terminals.get(k)?;
                        ta.iter()
                            .flat_map(|&p| {
                                tb.iter()
                                    .map(move |&q| (p + offsets[i]).distance(q + offsets[j]))
                            })
                            .min()
                    })
                    .min();
                cost += d.unwrap_or(0);
            }
        }
        cost
    }
}

// A fully loaded output can change the integer counts of independent banks.
// Only placement uses the scaled rates. The requested rates remain the
// delivery contract for route checks, export and in-game measurements.
pub(super) fn output_envelope(plan: &Plan) -> Option<Plan> {
    let scale = plan
        .outputs_s
        .iter()
        .filter(|(_, q)| **q > EPS)
        .map(|(k, q)| plan.belts.output.rate(data(), k) / q)
        .min_by(f64::total_cmp)?;
    if !scale.is_finite() || scale <= 1. + EPS {
        return None;
    }
    let mut envelope = plan.clone();
    for op in &mut envelope.processes {
        op.runs_s *= scale;
    }
    for q in envelope
        .outputs_s
        .values_mut()
        .chain(envelope.inputs_s.values_mut())
    {
        *q *= scale;
    }
    Some(envelope)
}

pub(super) fn assemble(job: &Job, plan: &Plan, shape: Shape) -> Answer<arrange::Floor> {
    let choice = shape.nesting.ok_or("缺少嵌合位置")?;
    choice.validate(&shape)?;
    let padded = choice.fill_output.then(|| output_envelope(plan)).flatten();
    let plan = padded.as_ref().unwrap_or(plan);
    let network = Network::derive(job, plan, shape).ok_or("工艺无法形成供液组件")?;
    let mut blocks = network.blocks(shape, choice)?;
    let limit = blocks
        .parts
        .iter()
        .map(|b| b.bounds().1 .1 - b.bounds().0 .1)
        .sum::<i32>();
    require(
        choice
            .offsets
            .iter()
            .all(|&[x, y]| x.abs_diff(0) <= blocks.width as u32 && y.abs_diff(0) <= limit as u32),
        "组件位置超出尺寸范围",
    )?;
    blocks.release(choice.mobile);
    blocks.materialize(job, &network, choice)
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Proposal {
    cost: i32,
    spec: Shape,
}

fn forms(base: Shape) -> Vec<Shape> {
    let mut forms = vec![];
    for reflected in [false, true] {
        for reverse in [false, true] {
            for dual_side_feed in [false, true] {
                for approach in [0, 2] {
                    for compact_merge in [false, true] {
                        let choice = Choice {
                            reflected,
                            approach,
                            compact_merge,
                            flexible_port: compact_merge,
                            clear_header: true,
                            ..Default::default()
                        };
                        forms.push(Shape {
                            side_pickup: true,
                            side_output: true,
                            side_feed: true,
                            inset_merge: true,
                            folded_feed: true,
                            interleave: !dual_side_feed,
                            overlap: 3,
                            dual_side_feed,
                            reverse,
                            nesting: Some(choice),
                            ..base
                        });
                    }
                }
            }
        }
    }
    forms
}

// Reflected feeds and independent station periods can fit the same
// output width. Each distinct outline gets its own height bound.
fn structural_forms(base: Shape) -> Vec<Shape> {
    let mut result = vec![];
    for spec in forms(base) {
        let k = spec.nesting.unwrap();
        if !spec.dual_side_feed || !spec.reverse || !k.compact_merge {
            continue;
        }
        let mut offer = |bank, overlap_columns, compact_ends, return_belt| {
            let choice = Choice {
                bank,
                overlap_columns,
                compact_ends,
                return_belt,
                align_discharge: true,
                shared_fields: true,
                complete_lines: true,
                ..k
            };
            let shape = Shape {
                nesting: Some(choice),
                ..spec
            };
            result.push(shape);
            if matches!(bank, BankPattern::Interlocked | BankPattern::Aligned) {
                result.push(Shape {
                    paired_return: true,
                    ..shape
                });
            }
        };
        offer(BankPattern::Stepped, 0, false, false);
        for bank in [BankPattern::Aligned, BankPattern::Interlocked] {
            for overlap in [0, 2, 3] {
                offer(bank, overlap, false, false);
            }
            offer(bank, 3, true, true);
        }
    }
    result
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Family {
    height: i32,
    width: i32,
    bank: BankPattern,
    reflected: bool,
    dual_feed: bool,
    approach: u8,
    compact: bool,
    through: Through,
    paired_return: bool,
}

struct Census<'a> {
    surveys: &'a mut Vec<Value>,
    groups: BTreeMap<Family, Vec<Proposal>>,
}

impl Census<'_> {
    fn register(
        &mut self,
        parts: &Blocks,
        spec: Shape,
        mobile: u8,
        maximum: Option<i32>,
    ) -> Option<i32> {
        let choice = spec.nesting?;
        let space = parts.space()?;
        let limits = parts.parts.each_ref().map(|b| b.bounds());
        let mut minimum = None;
        let mut accepted = 0;
        for height in space.lower..=maximum.unwrap_or(space.lower + 8) {
            let mut picks = Vec::new();
            let report = space.enumerate(height, 4096, |at| {
                if at.iter().zip(limits).map(|(o, (a, _))| o.1 + a.1).min() != Some(0)
                    || at.iter().zip(limits).map(|(o, (_, z))| o.1 + z.1).max() != Some(height)
                {
                    return;
                }
                if parts.feeds.iter().any(|(a, z)| {
                    let start = a.p + at[4];
                    let goal = z.p + at[1];
                    goal.0 <= start.0
                }) {
                    return;
                }
                let mut pick = Choice {
                    mobile,
                    extent: [parts.width - 2, height],
                    ..choice
                };
                for (offset, p) in pick.offsets.iter_mut().zip(at) {
                    *offset = [p.0, p.1];
                }
                let cost = parts
                    .source
                    .shift(at[0])
                    .p
                    .distance(parts.drain.shift(at[4]).p)
                    + 3 * parts
                        .feeds
                        .iter()
                        .map(|(a, z)| (a.p + at[4]).distance(z.p + at[1]))
                        .sum::<i32>();
                picks.push((cost, pick));
            });
            self.surveys.push(json!({"through":spec.through,"paired_return":spec.paired_return,"fill_output":choice.fill_output,"bank":choice.bank,"overlap_columns":choice.overlap_columns,"compact_ends":choice.compact_ends, "reflected":choice.reflected,"mobile":mobile,"width":parts.width-2,
                "space":report,"ranked":picks.len(),"side_inlet":choice.approach==2,"paired_feeds":spec.dual_side_feed,
                "reverse":spec.reverse,"compact_merge":choice.compact_merge}));
            if picks.is_empty() {
                continue;
            }
            minimum.get_or_insert(height);
            accepted += picks.len();
            picks.sort_unstable();
            let group = self
                .groups
                .entry(Family {
                    height,
                    width: parts.width,
                    bank: choice.bank,
                    reflected: choice.reflected,
                    dual_feed: spec.dual_side_feed,
                    approach: choice.approach,
                    compact: choice.compact_merge,
                    through: spec.through,
                    paired_return: spec.paired_return,
                })
                .or_default();
            for (_, pick) in picks.into_iter().take(24) {
                let at = pick.offsets.map(|[x, y]| P(x, y));
                let cost = parts.score(&at) + mobile.count_ones() as i32 * 3;
                group.push(Proposal {
                    cost,
                    spec: Shape {
                        nesting: Some(pick),
                        ..spec
                    },
                });
            }
            if accepted >= 24 {
                break;
            }
        }
        minimum
    }

    // Keep geometries distinct while queueing. Each family first gets a
    // route with its natural inlet heading. Further passes exchange the
    // power order, the belt phase or the priority of fluid contacts.
    fn queue(self, connected: bool) -> Vec<Shape> {
        let mut out = vec![];
        let mut seen = BTreeSet::new();
        let mut placements = BTreeSet::new();
        for (family, mut probes) in self.groups {
            let Family {
                height,
                approach,
                compact,
                through,
                ..
            } = family;
            probes.sort_unstable_by_key(|v| (v.cost, !v.spec.reverse, v.spec));
            let mut primary = BTreeSet::new();
            let mut repeats = vec![];
            let mut chosen = vec![];
            for v in probes {
                let k = v.spec.nesting.unwrap();
                if primary.insert((k.offsets, k.structural() && k.mobile != 0)) {
                    chosen.push(v);
                } else {
                    repeats.push(v);
                }
            }
            let width = 8;
            for (rank, v) in chosen
                .into_iter()
                .take(width)
                .chain(repeats.into_iter().take(3))
                .enumerate()
            {
                // Try each supply side even when their shortlisted offsets coincide.
                // A displaced header can admit additional positions.
                let key = Shape {
                    through: Through::Independent,
                    ..v.spec
                };
                let new = placements.insert(key);
                if through != Through::Independent && rank > 0 && !new {
                    continue;
                }
                let p = v.spec.nesting.unwrap();
                let inline = approach == 2 && !compact;
                let main = Choice {
                    trunk: inline,
                    preflight: connected && inline,
                    ..p
                };
                let mut add = |pass: i32, c: Choice, margin: Option<u8>| {
                    let shape = Shape {
                        nesting: Some(c),
                        capacity_reserve_percent: margin,
                        ..v.spec
                    };
                    if seen.insert(shape) {
                        out.push((height, pass, rank, v.cost, shape));
                    }
                };
                add(0, main, Some(0));
                if main.structural() {
                    if main.pocket() {
                        add(
                            1,
                            Choice {
                                contacts: Contacts::Joint,
                                ..main
                            },
                            Some(0),
                        );
                        if connected && rank < 6 {
                            add(
                                2,
                                Choice {
                                    preflight: true,
                                    ..main
                                },
                                Some(0),
                            );
                        }
                    }
                    continue;
                }
                if rank < width && connected && approach == 2 {
                    add(
                        1,
                        Choice {
                            preflight: !main.preflight,
                            trunk: false,
                            ..main
                        },
                        Some(0),
                    );
                }
                if rank < 2 {
                    add(
                        2,
                        Choice {
                            align_discharge: true,
                            ..main
                        },
                        None,
                    );
                    add(
                        3,
                        Choice {
                            contacts: Contacts::Pipe,
                            direct_intake: true,
                            leading_span: true,
                            ..main
                        },
                        Some(0),
                    );
                }
            }
        }
        out.sort_unstable();
        out.into_iter().map(|(_, _, _, _, s)| s).collect()
    }
}

pub(super) fn options(job: &Job, plan: &Plan, base: Shape, surveys: &mut Vec<Value>) -> Vec<Shape> {
    let mut census = Census {
        surveys,
        groups: BTreeMap::new(),
    };
    let mut limits = BTreeMap::new();
    let envelope = output_envelope(plan);
    let reserves = structural_forms(base)
        .into_iter()
        .filter(|s| {
            let p = s.nesting.unwrap();
            envelope.is_some() && p.pocket() && p.compact_ends
        })
        .map(|mut shape| {
            shape.nesting.as_mut().unwrap().fill_output = true;
            shape
        });
    let Some(chain) = Chain::derive(plan, job.utilization, base) else {
        return vec![];
    };
    let flows = Through::alternatives(plan, chain.row.final_id);
    let layouts = forms(base)
        .into_iter()
        .chain(structural_forms(base))
        .chain(reserves);
    for shape in
        layouts.flat_map(|shape| flows.iter().map(move |&through| Shape { through, ..shape }))
    {
        if job.first_route.is_some() {
            let pose = shape.nesting.unwrap();
            if !shape.paired_return || !pose.compact_ends || pose.fill_output
            {
                continue;
            }
        }
        let sized = shape.nesting.unwrap().fill_output;
        let plan = if sized {
            envelope.as_ref().unwrap()
        } else {
            plan
        };
        let Some(network) = Network::derive(job, plan, shape) else {
            continue;
        };
        let parts = match network.blocks(shape, shape.nesting.unwrap()) {
            Ok(parts) => parts,
            Err(reason) => {
                census.surveys.push(json!({"stage":"form","reason":reason}));
                continue;
            }
        };
        let choice = shape.nesting.unwrap();
        let ceiling = limits
            .entry((parts.width, choice.bank, shape.through, shape.paired_return))
            .or_insert(None);
        let rigid = census.register(&parts, shape, 0, *ceiling);
        if let Some(height) = rigid {
            *ceiling = Some(ceiling.map_or(height + 1, |h: i32| h.min(height + 1)));
        }
        if choice.structural() {
            let mask = parts
                .parts
                .iter()
                .enumerate()
                .filter(|(_, b)| b.ports.is_empty())
                .fold(0u8, |bits, (id, _)| bits | 1 << id);
            let mut loose = parts.clone();
            loose.release(mask);
            if let Some(bound) = census.register(&loose, shape, mask, *ceiling) {
                *ceiling = Some(ceiling.map_or(bound + 1, |h| h.min(bound + 1)));
            }
            continue;
        }
        let Some(limit) = rigid.or(*ceiling) else {
            continue;
        };
        let n = parts.parts.len();
        let mut movable = parts.clone();
        movable.release((1 << n) - 1);
        let bits = movable
            .loose
            .iter()
            .fold(0u8, |mask, (i, _)| mask | (1 << i));
        for subset in 1u8..1 << n {
            if subset & !bits != 0 || subset.count_ones() > 2 && subset != bits {
                continue;
            }
            let mut loose = parts.clone();
            for (i, board) in loose.parts.iter_mut().enumerate() {
                if subset & (1 << i) != 0 {
                    board.clone_from(&movable.parts[i]);
                }
            }
            census.register(&loose, shape, subset, Some(limit - 1));
        }
    }
    let mut jobs = census.queue(job.connected());
    if job.first_route.is_some() {
        // A released contact can make neighbouring offsets possible.
        // Spend the first probes on distinct geometry before routing the
        // same placement from the other end of its return belt.
        let mut seen = BTreeSet::new();
        jobs.sort_by_key(|s| s.nesting.map(|p| (p.extent, p.mobile == 0)));
        jobs.retain(|s| s.nesting.is_none_or(|p| seen.insert((p.offsets, p.reflected))));
        jobs.truncate(10);
    }
    jobs
}

#[derive(Default)]
pub(crate) struct Refinements {
    seen: BTreeSet<Shape>,
    seeds: Vec<(i64, i64, Shape)>,
}

impl Refinements {
    pub(crate) fn record(&mut self, cfg: &Job, metrics: Option<&Value>) {
        let Some(args) = cfg.floor.get("parallel_rows") else {
            return;
        };
        let Ok(shape) = Shape::parse(args) else {
            return;
        };
        if shape.nesting.is_none() {
            return;
        }
        self.seen.insert(shape);
        if let Some(m) = metrics {
            let area = m["area"].as_i64().unwrap_or(i64::MAX);
            let price = (2. * report::score(m, "route_shape").unwrap_or(f64::INFINITY)) as i64;
            self.seeds.push((area, price, shape));
        }
    }

    pub(crate) fn expand(&mut self, job: &Job, start: usize) -> Vec<(usize, Job)> {
        self.seeds.sort_unstable();
        let mut jobs = Vec::new();
        let mut geometries = BTreeSet::new();
        let free_grid = job.power.get("pole").is_none() && job.grid_alignment() != "strict";
        for &(_, _, base) in &self.seeds {
            let p = base.nesting.unwrap();
            let compact = p.medium_grid;
            if !geometries.insert((p.offsets, p.reflected)) {
                continue;
            }
            if geometries.len() > 6 {
                break;
            }
            let mut add = |s: Shape, k: Choice, small: bool| {
                let shape = Shape {
                    nesting: Some(Choice {
                        medium_grid: small,
                        ..k
                    }),
                    ..s
                };
                if !self.seen.insert(shape) {
                    return;
                }
                let mut cfg = job.clone();
                cfg.floor.insert("parallel_rows".into(), json!(shape));
                jobs.push((start + jobs.len(), cfg));
            };
            for through in [Through::Independent, Through::FromNorth, Through::FromSouth] {
                let flow = Shape { through, ..base };
                add(flow, p, compact);
                if matches!(p.bank, BankPattern::Interlocked | BankPattern::Aligned) {
                    let paired = Shape {
                        paired_return: !base.paired_return,
                        ..flow
                    };
                    add(paired, p, compact);
                    if free_grid {
                        add(
                            paired,
                            Choice {
                                mixed_grid: true,
                                ..p
                            },
                            false,
                        );
                    }
                }
                if free_grid && p.structural() {
                    add(
                        flow,
                        Choice {
                            mixed_grid: true,
                            ..p
                        },
                        false,
                    );
                }
            }
            if p.structural() {
                add(
                    base,
                    Choice {
                        complete_lines: !p.complete_lines,
                        ..p
                    },
                    compact,
                );
                add(
                    base,
                    Choice {
                        leading_span: !p.leading_span,
                        ..p
                    },
                    compact,
                );
                if job.connected() {
                    add(
                        base,
                        Choice {
                            preflight: !p.preflight,
                            ..p
                        },
                        compact,
                    );
                }
                for contacts in [Contacts::Track, Contacts::Pipe, Contacts::Joint] {
                    if base.dual_side_feed && contacts == Contacts::Pipe {
                        continue;
                    }
                    add(base, Choice { contacts, ..p }, compact);
                }
                if free_grid {
                    add(base, p, !compact);
                }
                continue;
            }
            for reverse in [base.reverse, !base.reverse] {
                let s = Shape { reverse, ..base };
                add(s, p, compact);
                add(
                    s,
                    Choice {
                        align_discharge: !p.align_discharge,
                        ..p
                    },
                    compact,
                );
                add(
                    s,
                    Choice {
                        trunk: !p.trunk,
                        ..p
                    },
                    compact,
                );
                add(
                    s,
                    Choice {
                        contacts: Contacts::Pipe,
                        ..p
                    },
                    compact,
                );
                add(
                    s,
                    Choice {
                        direct_intake: !p.direct_intake,
                        ..p
                    },
                    compact,
                );
                if job.connected() {
                    add(
                        s,
                        Choice {
                            preflight: !p.preflight,
                            ..p
                        },
                        compact,
                    );
                }
                if free_grid {
                    add(s, p, !compact);
                    add(
                        s,
                        Choice {
                            mixed_grid: true,
                            ..p
                        },
                        false,
                    );
                }
                let other = Shape {
                    dual_side_feed: !s.dual_side_feed,
                    interleave: s.dual_side_feed,
                    ..s
                };
                add(other, p, compact);
                add(
                    Shape {
                        capacity_reserve_percent: None,
                        ..s
                    },
                    p,
                    compact,
                );
            }
        }
        jobs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implicit_grid_choices_are_part_of_the_replay() -> Answer<()> {
        let base = Job::parse(include_str!("../../../examples/rocket-supplies.json"))?;
        let shape = Shape {
            double_header: true,
            nesting: Some(Choice {
                bank: BankPattern::Aligned,
                medium_grid: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut proposal = base.clone();
        proposal.floor.insert("parallel_rows".into(), json!(shape));
        let mut frontier = Refinements::default();
        frontier.record(&proposal, Some(&json!({"area":1,"routing_tiles":1})));
        let offers = frontier.expand(&base, 0);
        let mut grids = BTreeSet::new();
        for (_, job) in offers {
            assert_eq!(job.power, base.power);
            let variant = Shape::parse(&job.floor["parallel_rows"])?;
            let grid = variant.nesting.unwrap();
            grids.insert((grid.medium_grid, grid.mixed_grid));
        }
        assert_eq!(
            grids,
            BTreeSet::from([(false, false), (true, false), (false, true)])
        );
        let mut conflict = json!(shape);
        conflict["nesting"]["mixed_grid"] = json!(true);
        assert!(Shape::parse(&conflict).is_err());
        Ok(())
    }

    #[test]
    fn supply_sides_are_independent_placement_families() -> Answer<()> {
        let job = Job::parse(include_str!("../../../examples/rocket-supplies.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                inserters::supply(&plan, || {
                    let base = Shape {
                        recessed: true,
                        side_transfer: true,
                        double_header: true,
                        stack_layers: 2,
                        ..Default::default()
                    };
                    let row = Chain::derive(&plan, job.utilization, base)
                        .ok_or("缺少直插排")?
                        .row;
                    let flows = Through::alternatives(&plan, row.final_id);
                    assert_eq!(flows.len(), 3);
                    let mut surveys = vec![];
                    let mut census = Census {
                        surveys: &mut surveys,
                        groups: BTreeMap::new(),
                    };
                    let spec = structural_forms(base)
                        .into_iter()
                        .find(|v| v.nesting.unwrap().pocket() && v.nesting.unwrap().compact_ends)
                        .ok_or("缺少交错排")?;
                    for &through in flows {
                        let shape = Shape { through, ..spec };
                        let network =
                            Network::derive(&job, &plan, shape).ok_or("无法建立生产排")?;
                        let mut parts = network.blocks(shape, shape.nesting.unwrap())?;
                        let mask = parts
                            .parts
                            .iter()
                            .enumerate()
                            .filter(|(_, b)| b.ports.is_empty())
                            .fold(0u8, |m, (i, _)| m | 1 << i);
                        parts.release(mask);
                        census
                            .register(&parts, shape, mask, None)
                            .ok_or("无可行几何候选")?;
                        assert_eq!(Shape::parse(&json!(shape))?, shape);
                    }
                    let proposals = census.queue(job.connected());
                    for through in flows {
                        assert!(proposals.iter().any(|p| &p.through == through));
                    }
                    Ok(())
                })
            })
        })
    }

    #[test]
    fn translated_sections_expose_their_service_edges() -> Answer<()> {
        let job = Job::parse(include_str!("../../../examples/rocket-supplies.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                inserters::supply(&plan, || {
                    let base = Shape {
                        recessed: true,
                        side_transfer: true,
                        double_header: true,
                        stack_layers: 2,
                        ..Default::default()
                    };
                    let mut surveys = vec![];
                    let mut census = Census {
                        surveys: &mut surveys,
                        groups: BTreeMap::new(),
                    };
                    for side in [false, true] {
                        let spec = forms(base)
                            .into_iter()
                            .find(|p| (p.nesting.unwrap().approach == 2) == side)
                            .ok_or("没有可用入口")?;
                        let network = Network::derive(&job, &plan, spec).ok_or("无法建立生产排")?;
                        let parts = network.blocks(spec, spec.nesting.unwrap())?;
                        census
                            .register(&parts, spec, 0, None)
                            .ok_or("无可用组件位置")?;
                    }
                    let proposals = census.queue(false);
                    assert!(proposals.iter().any(|s| s.nesting.unwrap().trunk));
                    assert!(proposals.iter().any(|s| !s.nesting.unwrap().trunk));
                    let placements = proposals
                        .iter()
                        .map(|s| s.nesting.unwrap().offsets)
                        .collect::<BTreeSet<_>>();
                    assert!(placements.len() > 1);
                    let floor = proposals
                        .iter()
                        .find_map(|&p| assemble(&job, &plan, p).ok())
                        .ok_or("没有可拼接的生产排")?;
                    let mut outputs = BTreeSet::new();
                    for (p, k, out) in &floor.b.ports {
                        if *out {
                            assert_eq!(p.0 + 1, floor.size.0);
                            outputs.insert(k.clone());
                        } else {
                            assert_eq!(p.0, 0);
                        }
                    }
                    assert_eq!(outputs, plan.outputs_s.keys().cloned().collect());
                    let mut corrupt = proposals[0];
                    corrupt.nesting.as_mut().unwrap().offsets[0][0] = i32::MIN;
                    assert!(assemble(&job, &plan, corrupt).is_err());
                    Ok(())
                })
            })
        })
    }
}

//! A common fluid header supplies mirrored pairs of consumers. Two short
//! direct transfers leave the gap between each pair available for a riser.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Feed<'a> {
    pub(super) op: usize,
    pub(super) fluid: &'a str,
    pub(super) pairs: i32,
}

pub(super) struct Bank<'a> {
    pub(super) output: usize,
    pub(super) item: &'a str,
    pub(super) material: &'a str,
    pub(super) fluid: &'a str,
    pub(super) feeds: Vec<Feed<'a>>,
}

impl<'a> Bank<'a> {
    pub(super) fn derive(plan: &'a Plan, output: usize, utilization: f64) -> Option<Self> {
        let db = data();
        let op = &plan.processes[output];
        let (item, &yield_) = op.outputs.first_key_value()?;
        if op.outputs.len() != 1
            || op.inputs.len() != 2
            || !op.beacons
            || db.is_fluid(item)
            || db.machines[&op.machine].size != 3
            || !plan.outputs_s.contains_key(item)
            || !inserters::allowed(BULK)
            || !inserters::allowed(STACK)
            || op.runs_s * yield_ > plan.belts.output.rate(db, item) + EPS
        {
            return None;
        }
        let (material, &quantity) = op.inputs.iter().find(|(k, _)| !db.is_fluid(k))?;
        let fluid = op.inputs.keys().find(|k| db.is_fluid(k))?;
        let mut feeds = Vec::new();
        let mut produced = 0.;
        for (id, source) in plan.processes.iter().enumerate() {
            let Some(&amount) = source.outputs.get(material) else {
                continue;
            };
            let (k, _) = source.inputs.first_key_value()?;
            if !source.beacons
                || db.machines[&source.machine].size != 3
                || source.inputs.len() != 1
                || source.outputs.len() != 1
                || !db.is_fluid(k)
            {
                return None;
            }
            // The second header replaces one shared beacon between adjacent columns.
            let fields = if k == fluid { 4 } else { 3 };
            let per_column = (source.capacity(fields) * amount)
                .min(2. * op.capacity(fields) * quantity)
                .min(2. * inserters::throughput(BULK, "direct"));
            let flow = source.runs_s * amount;
            let pairs = (flow / (per_column * 2. * utilization) - EPS).ceil() as i32;
            if !(1..=32).contains(&pairs) {
                return None;
            }
            feeds.push(Feed {
                op: id,
                fluid: k,
                pairs,
            });
            produced += flow;
        }
        if (produced - op.runs_s * quantity).abs() > EPS || feeds.is_empty() || feeds.len() > 2 {
            return None;
        }
        feeds.sort_by_key(|s| s.fluid == fluid);
        if feeds.last()?.fluid != fluid {
            return None;
        }
        Some(Self {
            output,
            item,
            material,
            fluid,
            feeds,
        })
    }

    pub(super) fn pairs(&self) -> i32 {
        self.feeds.iter().map(|a| a.pairs).sum()
    }

    pub(super) fn draw(&self, b: &mut Board, plan: &Plan, start: P, shape: &Shape) -> Answer<P> {
        if shape.paired_return || shape.service_gap {
            return self.lattice(b, plan, start, shape);
        }
        if let Some(choice) = shape.nesting {
            match choice.bank {
                super::refining::BankPattern::Stepped => {
                    return self.stepped(b, plan, start, shape)
                }
                super::refining::BankPattern::Interlocked
                | super::refining::BankPattern::Aligned => {
                    return self.lattice(b, plan, start, shape)
                }
                super::refining::BankPattern::Lateral => {}
            }
        }
        let pairs = self.pairs();
        let at = |x, y| start + P(x, y);
        let inset = shape.inset_merge && shape.reverse;
        let split = if shape.side_transfer && shape.recessed && pairs > 1 {
            pairs / 2
        } else {
            -1
        };
        let lower = if split > 0 && pairs > 3 && !shape.nesting.is_some_and(|s| s.align_discharge) {
            split + 1
        } else {
            split
        };
        for j in 0..=pairs {
            let x = 12 * j - 3;
            for y in [
                if j == split { 0 } else { -1 },
                4,
                if j == lower { 8 } else { 9 },
            ] {
                if inset && j == pairs {
                    if y != 4 {
                        b.beacon(at(x, if y < 4 { 0 } else { 8 }))?;
                    }
                    continue;
                }
                b.beacon(at(x, y))?;
            }
            if shape.reserve_hands {
                for y in [-5, 13] {
                    b.beacon(at(x, y))?;
                }
            }
        }
        let mut index = 0;
        for feed in &self.feeds {
            let shared = feed.fluid == self.fluid;
            for repeat in 0..feed.pairs {
                let x = index * 12;
                let offset = if shape.recessed { 2 } else { 5 };
                for y in [-offset, 8 + offset] {
                    b.beacon(at(x + 3, y))?;
                }
                if shared {
                    b.beacon(at(x + 3, 5))?;
                }
                for (u, d, away) in [(x, E, -1), (x + 6, W, 1)] {
                    for (y, from) in [(0, S), (8, N)] {
                        let p = at(u, y);
                        rows::oriented_machine(b, plan, self.output, p, d, false, false)
                            .ok_or("直插排的流体入口不可用")?;
                        let arm = p.step(from, 2) + P(away, 0);
                        b.add(BULK, arm, from, json!({}))?;
                        b.tag(arm, self.material);
                        let drop = p.step(from, -2);
                        let mut settings = json!({});
                        if shape.stack_layers > 0 {
                            settings["override_stack_size"] = json!(4 * shape.stack_layers);
                        }
                        b.add(STACK, drop, from, settings)?;
                        b.tag(drop, self.item);
                    }
                    let face = if shared { N } else { S };
                    let mirror = (away < 0) == shared;
                    rows::oriented_machine(b, plan, feed.op, at(u, 4), face, mirror, false)
                        .ok_or("直插排的中间工序无法接入供液管")?;
                }
                for y in [0, 8] {
                    span(b, self.fluid, at(x + 2, y), at(x + 4, y))?;
                }
                b.pipe(at(x + 3, 1), self.fluid)?;
                landing(b, self.fluid, at(x + 3, 3), S, 4)?;
                for (name, y, first) in [(self.fluid, 2, index == 0), (feed.fluid, 6, repeat == 0)]
                {
                    if y == 6 && shared {
                        continue;
                    }
                    if !first || shape.overlap == 0 {
                        let width = if first { 2 } else { 6 };
                        landing(b, name, at(x - width, y), E, width)?;
                    }
                    span(b, name, at(x + 1, y), at(x + 5, y))?;
                }
                index += 1;
            }
        }
        let merge = 12 * pairs - 1;
        for (y, inward, turn) in [(-3, S, 4), (11, N, 5)] {
            let mut first = 0;
            if shape.recessed {
                for j in 0..pairs {
                    let x = 12 * j;
                    if j == if y < 0 { split } else { lower } {
                        let a = at(x - 5, y);
                        let z = at(x - 2, y);
                        path(
                            b,
                            &[at(first, y), a, a.step(inward, 1), z.step(inward, 1)],
                            inward ^ 2,
                        )?;
                        first = x - 3;
                    }
                    straight(b, at(first, y), at(x, y))?;
                    under(b, at(x + 1, y), at(x + 5, y))?;
                    first = x + 6;
                }
            } else if shape.side_transfer && pairs > 1 {
                let split = 6 * (pairs - 1) + 1;
                let entry = at(split, y);
                let exit = at(split + 3, y);
                path(
                    b,
                    &[at(0, y), entry, entry.step(inward, 1), exit.step(inward, 1)],
                    inward ^ 2,
                )?;
                first = split + 2;
            }
            if inset {
                let corner = at(merge - 1, y);
                let junction = at(merge - 1, 4);
                path(b, &[at(first, y), corner], inward)?;
                track::cross(b, corner.step(inward, 1), junction.step(inward, -1), inward)?;
                if y < 0 {
                    straight(b, junction, at(merge, 4))?;
                }
            } else {
                let tail = if y < 0 { E } else { N };
                path(b, &[at(first, y), at(merge, y), at(merge, turn)], tail)?;
            }
        }
        Ok(at(merge, 4))
    }
}

pub(super) fn eligible(job: &Job, plan: &Plan) -> bool {
    !job.platform()
        && !job.recycle_overflow
        && plan.recycle_s.is_empty()
        && plan.fluid_void_s.is_empty()
        && !data().heating.contains(&plan.surface)
        && !data().lightning.contains_key(&plan.surface)
        && plan.belts.input.stacked
        && plan.belts.output.stacked
        && plan.belts.input.max_layers == 4
        && plan.belts.output.max_layers == 4
        && plan.belts.allowed.primary().layer == 1
        && [STACK, BULK].into_iter().all(|k| job.inserters.contains(k))
        && plan.processes.iter().all(|op| op.beacons)
        && plan.outputs_s.iter().all(|(k, &rate)| {
            !data().is_fluid(k) && rate <= plan.belts.output.rate(data(), k) + EPS
        })
}

pub(super) fn options(job: &Job, plan: &Plan, surveys: &mut Vec<Value>) -> Vec<Shape> {
    let shape = Shape {
        recessed: true,
        stack_layers: 1,
        ..Default::default()
    };
    let split = Shape {
        double_header: true,
        side_transfer: true,
        stack_layers: 2,
        ..shape
    };
    match plan.outputs_s.len() {
        3 => super::refining::options(job, plan, split, surveys),
        1 => {
            let item = plan.outputs_s.first_key_value().unwrap().0;
            let n = plan.processes.len();
            if n == 1 && super::casting::Casting::derive(plan, 0, job.utilization).is_some() {
                vec![shape]
            } else if let Some(row) =
                super::cascade::Cascade::derive(plan, item, job.utilization, split)
                    .filter(|_| n == 4)
            {
                Through::alternatives(plan, row.final_id)
                    .iter()
                    .flat_map(|&through| {
                        [
                            Shape { through, ..split },
                            Shape {
                                recessed: false,
                                through,
                                ..split
                            },
                        ]
                    })
                    .collect()
            } else if let Some(chain) = super::assembly::Chain::derive(plan, job.utilization, split)
                .filter(|c| {
                    n > 4
                        && plan.inputs_s.contains_key(c.solid)
                        && plan.inputs_s.contains_key(c.row.liquid)
                })
            {
                Through::alternatives(plan, chain.row.final_id)
                    .iter()
                    .map(|&through| Shape { through, ..split })
                    .collect()
            } else if let Some(bank) = (0..n).find_map(|i| {
                Bank::derive(plan, i, job.utilization).filter(|bank| n == 1 + bank.feeds.len())
            }) {
                let mut options = Vec::new();
                for side_transfer in [false, true] {
                    let base = Shape {
                        side_transfer,
                        ..shape
                    };
                    options.push(base);
                    if bank.feeds.len() == 1 {
                        options.push(Shape {
                            paired_return: true,
                            ..base
                        });
                        if job.connected() && bank.pairs() >= 2 {
                            for paired_return in [false, true] {
                                options.push(Shape {
                                    paired_return,
                                    service_gap: true,
                                    ..base
                                });
                            }
                        }
                    }
                }
                options
            } else {
                vec![]
            }
        }
        _ => vec![],
    }
}

pub(super) fn assemble(job: &Job, plan: &Plan, shape: &Shape) -> Answer<arrange::Floor> {
    require(eligible(job, plan), "工艺不支持堆叠直插排")?;
    if plan.outputs_s.len() == 3 {
        return super::refining::assemble(job, plan, *shape);
    }
    if plan.processes.len() >= 5 {
        let chain = super::assembly::Chain::derive(plan, job.utilization, *shape)
            .ok_or("无可用的级联直插组合")?;
        return chain.separate(plan);
    }
    if plan.processes.len() == 1 {
        if let Some(row) = super::casting::Casting::derive(plan, 0, job.utilization) {
            return row.separate(plan, shape);
        }
    }
    if plan.outputs_s.len() == 1 && plan.processes.len() == 4 {
        let item = plan.outputs_s.first_key_value().unwrap().0;
        if let Some(row) = super::cascade::Cascade::derive(plan, item, job.utilization, *shape) {
            return row.separate(plan);
        }
    }
    let bank = (0..plan.processes.len())
        .find_map(|i| Bank::derive(plan, i, job.utilization))
        .ok_or("没有可共管直插的终端工序")?;
    require(
        plan.outputs_s.len() == 1 && plan.processes.len() == 1 + bank.feeds.len(),
        "直插供液排仍需上游工序",
    )?;
    let mut b = Board::default();
    let inset = if shape.recessed { 3 } else { 0 };
    let start = P(5, 6 - inset);
    let end = bank.draw(&mut b, plan, start, shape)?;
    let primary = if shape.paired_return || shape.service_gap {
        1
    } else {
        2
    };
    for (fluid, y) in [(bank.fluid, primary), (bank.feeds[0].fluid, 6)] {
        if y == 6 && fluid == bank.fluid {
            continue;
        }
        require(plan.inputs_s.contains_key(fluid), "缺少直插排的流体入口")?;
        b.port(P(0, start.1 + y), fluid, false)?;
        span(
            &mut b,
            fluid,
            P(1, start.1 + y),
            P(start.0 - 3, start.1 + y),
        )?;
    }
    // A symmetric pair of rows can meter both output lanes at the exact
    // requested speed. The exposed interface retains its configured tier.
    let layers = plan.belts.output.layers(data(), bank.item) as f64;
    if let Some(tier) = plan.belts.allowed.iter().find(|t| {
        (data().belts[t.key].speed * 480. * layers - plan.outputs_s[bank.item]).abs() <= EPS
    }) {
        if let Some(&id) = b.occ.get(&end) {
            if b.entities[id].name == TURBO
                && b.feeds_belt(end.step(N, 1), S)
                && b.feeds_belt(end.step(S, 1), N)
            {
                b.entities[id].name = tier.ground.into();
            }
        }
    }
    b.belt(end.step(E, 1), E)?;
    b.port(end.step(E, 2), bank.item, true)?;
    let size = P(end.0 + 3, 21 - 2 * inset);
    Ok(arrange::Floor {
        b,
        size,
        links: vec![],
        details: json!({"pairs":bank.pairs()}),
    })
}

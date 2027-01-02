//! Opposite production banks share a gas header. One separator also
//! supplies the burner circuit while the delivery belt is stopped.
use super::*;

#[derive(Clone, Copy)]
struct Banks {
    count: i32,
    close: [bool; 2],
    extended: bool,
}

impl Banks {
    fn uses(self, bank: i32, index: i32, side: i32) -> bool {
        if side < 0 {
            index > 0 || bank > 0
        } else {
            index + 1 != self.count || !self.close[usize::from(bank > 0)]
        }
    }

    fn offset(self, bank: i32, side: i32) -> i32 {
        side * (4 + i32::from(self.extended && side == bank))
    }

    fn end(self, bank: i32) -> i32 {
        if self.uses(bank, self.count - 1, 1) {
            self.offset(bank, 1)
        } else {
            0
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clearance {
    Shared,
    Rim,
    Free,
}

impl Line<'_> {
    /// Each separator owns its solid output. A spare receiver at the
    /// end of another bank cannot absorb more than its own source makes.
    fn delivery_capacity(&self, banks: Banks) -> f64 {
        let solid = self.consumer.inputs[self.solid];
        let max_feed = self.source.capacity(0) * self.source.outputs[self.solid] / solid;
        let transfer = |arm| {
            let hand = crate::inserters::hand_capacity(arm);
            let batch = hand.min(data().stack(self.solid));
            let speed = crate::inserters::throughput(arm, "direct") * batch as f64 / hand as f64;
            (speed / solid).min(self.consumer.capacity(0))
        };
        let short = transfer("fast-inserter");
        let long = transfer(crate::inserters::LONG);
        let mut total = 0.;
        for bank in [-1, 1] {
            for j in 0..banks.count {
                let offered = [-1, 1]
                    .into_iter()
                    .filter(|&s| banks.uses(bank, j, s))
                    .map(|s| {
                        if banks.extended && s == bank {
                            long
                        } else {
                            short
                        }
                    })
                    .sum::<f64>();
                total += max_feed.min(offered);
            }
        }
        total
    }

    pub(super) fn paired(
        &self,
        job: &Job,
        plan: &Plan,
        trial: usize,
        level: u8,
    ) -> Answer<Candidate> {
        let pairs = self.source.runs_s / self.source.capacity(0);
        let users = self.consumer.runs_s / self.consumer.capacity(0);
        let needed =
            ((pairs / job.utilization).max((users / job.utilization + 1.) / 2.) / 2. - EPS).ceil();
        if needed > 128.
            || plan.outputs_s[self.product] > plan.belts.output.rate(data(), self.product) + EPS
        {
            return Err("对置分离区超过单带容量".into());
        }
        let count = needed.max(1.) as i32;
        let mut error = None;
        for extended in [false, true] {
            if extended && !crate::inserters::allowed(crate::inserters::LONG) {
                continue;
            }
            for close in [[true, true], [true, false], [false, true], [false, false]] {
                let banks = Banks {
                    count,
                    close,
                    extended,
                };
                if count == 1 && close[0]
                    || self.delivery_capacity(banks) * job.utilization + EPS < self.consumer.runs_s
                {
                    continue;
                }
                for clearance in [Clearance::Shared, Clearance::Rim, Clearance::Free] {
                    if clearance != Clearance::Free && !crate::heat::perimeter::preferred(job) {
                        continue;
                    }
                    match self.place_banks(job, plan, trial, level, banks, clearance) {
                        Ok(result) => return Ok(result),
                        Err(e) => {
                            crate::progress::route(Some(&e));
                            error.get_or_insert(e);
                        }
                    }
                }
                break;
            }
        }
        Err(error.unwrap_or_else(|| "分离单元的直抓与生产能力不足".into()))
    }

    /// Orient the fuel plant and slide its two direct pickups while the
    /// bank and the external inlets still have independent positions.
    fn burner_station(&self, fuel: P, size: P, trial: usize) -> Answer<Board> {
        let maker = dimensions(&self.fuel.machine, N);
        let tower = dimensions(TOWER, N);
        let mut choices = Vec::new();
        for turn in [N, E, S, W] {
            let mut base = Board::default();
            if supply::attach(&mut base, self.fuel, fuel, turn, None, None).is_err() {
                continue;
            }
            let inlet = base.pipes[self.oil][0];
            let exhaust = base.pipes[self.vapour][0];
            for shift in -tower.0 / 2..=tower.0 / 2 {
                let mut option = base.clone();
                let north = P(tower.0 / 2, fuel.1 - maker.1 / 2 - 2 - tower.1 / 2);
                let east = fuel.step(E, maker.0 / 2 + 2 + tower.0 / 2);
                let grip = north.step(S, tower.1 / 2 + 1).step(W, shift);
                if grip.0 <= 0 || option.get(grip.step(S, 1)).is_none_or(|e| e.pos != fuel) {
                    continue;
                }
                if crate::heat::self_fueled::install(
                    &mut option,
                    north,
                    S,
                    shift,
                    self.combustible,
                    0,
                )
                .is_err()
                    || crate::heat::self_fueled::install(
                        &mut option,
                        east,
                        W,
                        0,
                        self.combustible,
                        0,
                    )
                    .is_err()
                    || !crate::heat::perimeter::seats(&base, size, north, grip)
                {
                    continue;
                }
                if option.occ.keys().any(|p| !p.inside(size)) {
                    continue;
                }
                let oil = (1..size.1 - 1)
                    .map(|y| P(0, y))
                    .filter(|&p| {
                        option.get(p).is_none()
                            && option.get(p.step(E, 1)).is_none_or(|e| {
                                e.name == "pipe" && e.cargo.iter().any(|k| k == self.oil)
                            })
                    })
                    .min_by_key(|p| (p.distance(inlet), p.1.abs_diff(fuel.1)));
                let Some(oil) = oil else {
                    continue;
                };
                option.port(oil, self.oil, false)?;
                let unavailable = option.faces.iter().any(|(p, _, _)| p.0 <= 1);
                let length = oil.distance(inlet) + east.distance(exhaust);
                choices.push(((unavailable, length, shift.abs(), turn), option));
            }
        }
        choices.sort_by_key(|(cost, _)| *cost);
        if choices.is_empty() {
            return Err("燃料生产与热源缺少可共享的边缘".into());
        }
        Ok(choices.swap_remove(trial % choices.len()).1)
    }

    fn place_banks(
        &self,
        job: &Job,
        plan: &Plan,
        trial: usize,
        level: u8,
        banks: Banks,
        clearance: Clearance,
    ) -> Answer<Candidate> {
        let framed = clearance != Clearance::Free;
        let share = clearance == Clearance::Shared;
        let counts = banks.count;
        let consumer = dimensions(&self.consumer.machine, N);
        let source = dimensions(&self.source.machine, N);
        let heater = dimensions(TOWER, N);
        let fuel_width = dimensions(&self.fuel.machine, N).0;
        let tight = source.0 + 2 * (consumer.0 + 1) + i32::from(banks.extended);
        let pitch = tight + ((trial / 2) % 2) as i32;
        let feed = fuel_width / 2 + 2 - i32::from(share);
        let east = feed + fuel_width / 2 + 1 + heater.0;
        let first = east + 1 - banks.offset(1, -1)
            + consumer.0 / 2
            + i32::from(!framed)
            + (trial % 2) as i32;
        let lane = source.1 + consumer.1 / 2 + 2;
        let mid = lane
            + 1
            + if framed {
                0
            } else {
                2 + ((trial / 4) % 2) as i32
            };
        let last = first + pitch * (counts - 1);
        let last_station = last + banks.end(-1).max(banks.end(1));
        let merge = last_station + consumer.0 / 2 + 1 + i32::from(!framed);
        let size = P(merge + 2, mid * 2 + 1);
        let fuel = P(feed, mid + 2);
        let mut b = if share {
            self.burner_station(fuel, size, trial)?
        } else {
            let mut unit = Board::default();
            supply::attach(&mut unit, self.fuel, fuel, N, None, None)?;
            for face in [N, E] {
                crate::heat::self_fueled::install(
                    &mut unit,
                    fuel.step(face, fuel_width / 2 + heater.0 / 2 + 2),
                    face ^ 2,
                    0,
                    self.combustible,
                    0,
                )?;
            }
            unit
        };
        b.port(P(0, mid - 5), self.raw, false)?;
        if !share {
            b.port(P(0, mid + 2 + (trial / 2 % 3) as i32), self.oil, false)?;
        }
        for s in [-1, 1] {
            let out = forward(s);
            let y = mid + 3 * s;
            let lane = mid + 6 * s;
            let mut previous = None;
            for i in 0..counts {
                let x = first + pitch * i;
                let center = P(x, y);
                supply::attach(&mut b, self.source, center, out, None, Some(self.raw))?;
                // A narrow pair can only heat the two transfer arms through
                // opposite sides of the machine. Stagger the live sockets
                // when the input box has more than one usable face.
                let sockets = b.get(center).unwrap().sockets()?;
                let exhaust = sockets
                    .iter()
                    .find(|v| !v.inlet && v.primary && v.fluid == self.vapour)
                    .ok_or("分离设备缺少回气口")?;
                let across = banks.uses(s, i, s);
                let inlet = sockets
                    .iter()
                    .filter(|v| v.inlet && v.fluid == self.raw && v.direction == out)
                    .max_by_key(|v| {
                        (
                            if !banks.extended && across {
                                v.dx.abs_diff(exhaust.dx)
                            } else {
                                0
                            },
                            v.primary,
                        )
                    })
                    .map(|v| center + P(v.dx, v.dy))
                    .ok_or("分离设备缺少供液口")?;
                b.pipe(inlet, self.raw)?;
                if let Some(prev) = previous {
                    let lead = (inlet.distance(prev) - 1 - data().pipe_reach).max(1);
                    for dx in 1..lead {
                        b.pipe(prev.step(E, dx), self.raw)?;
                    }
                    tube(&mut b, prev.step(E, lead), inlet.step(W, 1), E, self.raw)?;
                    b.terminals
                        .get_mut(self.raw)
                        .unwrap()
                        .retain(|&p| p != inlet);
                } else {
                    b.faces.push((inlet, out, self.raw.to_owned()));
                }
                previous = Some(inlet);
                for side in [-1, 1] {
                    if !banks.uses(s, i, side) {
                        continue;
                    }
                    let wide = banks.extended && side == s;
                    let arm = P(x + side * (2 + i32::from(wide && trial / 8 % 2 == 1)), y);
                    let at = P(x + banks.offset(s, side), y);
                    supply::attach(&mut b, self.consumer, at, out ^ 2, None, None)?;
                    let hand = if wide {
                        crate::inserters::LONG
                    } else {
                        "fast-inserter"
                    };
                    b.add(hand, arm, if side > 0 { W } else { E }, json!({}))?;
                    b.tag(arm, self.solid);
                    let drop = at.step(out, 2);
                    b.add("inserter", drop, out ^ 2, json!({}))?;
                    b.tag(drop, self.product);
                }
            }
            let start = if s < 0 { first + 4 } else { first - 4 };
            for x in start..merge {
                b.belt(P(x, lane), E)?;
                b.tag(P(x, lane), self.product);
            }
        }
        let top = trial.is_multiple_of(2);
        let exit = mid + if top { -6 } else { 6 };
        for y in mid - 6..=mid + 6 {
            b.belt(
                P(merge, y),
                if y == exit {
                    E
                } else if top {
                    N
                } else {
                    S
                },
            )?;
            b.tag(P(merge, y), self.product);
        }
        b.port(P(merge + 1, exit), self.product, true)?;
        for side in [-1, 1] {
            let y = mid + side;
            let mut buried = std::collections::BTreeSet::new();
            for i in 0..counts {
                let x = first + i * pitch;
                let mut span = |from: i32, to: i32| -> Answer<()> {
                    let a = x + side * from;
                    let z = x + side * to;
                    buried.extend(a.min(z)..=a.max(z));
                    tube(&mut b, P(a.min(z), y), P(a.max(z), y), E, self.vapour)
                };
                if banks.uses(side, i, -side) {
                    span(-3, 0)?;
                }
                if banks.extended && banks.uses(side, i, side) {
                    span(2, 4)?;
                }
            }
            let end = b.pipes[self.vapour]
                .iter()
                .filter(|p| p.1 == y)
                .map(|p| p.0)
                .max()
                .ok_or("回流排缺少气体接口")?;
            for x in first - 4..=end {
                if !buried.contains(&x) {
                    b.pipe(P(x, y), self.vapour)?;
                }
            }
        }
        let head = P(first - 4, mid);
        b.terminals
            .get_mut(self.vapour)
            .unwrap()
            .retain(|&p| p.0 <= head.0);
        // Keep one thermal path from each ignition source through the fluid headers.
        if !share {
            for y in mid - 6..=mid - 4 {
                b.add(HEAT, P(fuel.0, y), N, json!({}))?;
            }
        }
        for x in fuel.0 + 4..first {
            b.add(HEAT, P(x, mid), N, json!({}))?;
        }
        b.faces.retain(|(p, _, k)| k != self.vapour || p.0 < head.0);
        if framed {
            crate::heat::perimeter::reserve(&mut b, size)?;
        }
        let variants = relief::options(self, &b, plan, job, level, P(first, mid - 3), size, trial)?;
        let mut winner = None;
        let mut error = String::from("没有同时满足热网和接管条件的余料处理位置");
        for (draft, arm) in variants {
            let candidate = self.commission(draft, arm, size, job, plan, trial);
            match candidate {
                Ok(c) => {
                    let n = |key: &str| c.metrics[key].as_u64().unwrap_or_default();
                    let score = (
                        n("area"),
                        n("heat_pipes") + n("pipe_entities"),
                        c.heating["longest_path"].as_u64(),
                        n("routing_tiles"),
                    );
                    if winner.as_ref().is_none_or(|(s, _)| &score < s) {
                        winner = Some((score, c));
                    }
                }
                Err(why) => error = why,
            }
        }
        winner.map(|(_, c)| c).ok_or(error)
    }
    fn commission(
        &self,
        mut b: Board,
        drain: P,
        size: P,
        job: &Job,
        plan: &Plan,
        trial: usize,
    ) -> Answer<Candidate> {
        let rounds = self.route_headers(&mut b, size, job, trial)?;
        let id = b.occ[&drain];
        self.sensor(&mut b, id, false)?;
        if !crate::heat::perimeter::preferred(job) {
            crate::heat::extend_ports(&mut b)?;
        }
        crate::power::construction(&mut b, size, job)?;
        crate::power::install(&mut b, size, job, &plan.surface)?;
        let heating = crate::heat::self_fueled::commission(&mut b, self.combustible, job)?;
        let dispatch = self.balance(plan, &heating)?;
        let loads = loads(&b, &dispatch)?;
        let metrics = report::estimate(&b, job, &dispatch, &heating);
        let candidate = Candidate {
            compaction_sites: None,
            dispatch: Some(std::sync::Arc::new(dispatch)),
            b,
            metrics,
            loads,
            trial,
            rounds,
            heating,
            replay: Value::Null,
        };
        candidate.check_placement(job, plan)?;
        Ok(candidate)
    }

    pub(in crate::circulation) fn balance(&self, plan: &Plan, heating: &Value) -> Answer<Plan> {
        let mut dispatch = plan.clone();
        let op = dispatch
            .processes
            .iter_mut()
            .find(|op| op.recipe == self.fuel.recipe)
            .unwrap();
        let consumed = heating["fuel_per_s"].as_f64().ok_or("缺少热网燃料率")?;
        let target = consumed / op.outputs[self.combustible];
        if target > op.runs_s + EPS || target > op.capacity(0) + EPS {
            return Err("单区供热超出余气供给".into());
        }
        dispatch.fluid_void_s.insert(
            self.vapour.into(),
            (op.runs_s - target) * op.inputs[self.vapour],
        );
        dispatch
            .inputs_s
            .insert(self.oil.into(), target * op.inputs[self.oil]);
        dispatch.recycle_s.insert(self.combustible.into(), consumed);
        op.runs_s = target;
        Ok(dispatch)
    }
}

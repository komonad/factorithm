//! A repeated four-way transfer splits the output of a central machine
//! across two pairs of sinks. A buried riser crosses the two direct faces.
use super::*;

pub(super) struct Cascade<'a> {
    pub(super) final_id: usize,
    pub(super) center: usize,
    pub(super) sources: [usize; 2],
    pub(super) product: &'a str,
    pub(super) supply: &'a str,
    pub(super) secondary: &'a str,
    pub(super) liquid: &'a str,
    pub(super) inputs: [&'a str; 2],
    pub(super) count: i32,
    pub(super) double_header: bool,
    pub(super) shape: Shape,
}

pub(super) fn source(plan: &Plan, name: &str) -> Option<usize> {
    let mut options = plan
        .processes
        .iter()
        .enumerate()
        .filter(|(_, op)| op.outputs.len() == 1 && op.outputs.contains_key(name));
    let (id, _) = options.next()?;
    options.next().is_none().then_some(id)
}

pub(super) fn ingredient<'a>(op: &'a Process, liquid: bool) -> Vec<&'a str> {
    let mut names = op
        .inputs
        .keys()
        .map(String::as_str)
        .filter(|&k| data().is_fluid(k) == liquid)
        .collect::<Vec<_>>();
    names.sort_by(|&a, &b| op.inputs[a].total_cmp(&op.inputs[b]));
    names
}

impl<'a> Cascade<'a> {
    pub(super) fn derive(
        plan: &'a Plan,
        product: &'a str,
        load: f64,
        shape: Shape,
    ) -> Option<Self> {
        let double_header = shape.double_header;
        if shape.side_pickup
            && (!double_header || !shape.recessed || plan.belts.input.belt().reach() < 11)
        {
            return None;
        }
        let final_id = source(plan, product)?;
        let last = &plan.processes[final_id];
        let [secondary, supply] = ingredient(last, false).try_into().ok()?;
        let [liquid] = ingredient(last, true).try_into().ok()?;
        let center = source(plan, supply)?;
        let op = &plan.processes[center];
        let [small, big] = ingredient(op, false).try_into().ok()?;
        if !ingredient(op, true).is_empty() {
            return None;
        }
        let sources = [source(plan, small)?, source(plan, big)?];
        let mut inputs = [""; 2];
        for (i, &step) in sources.iter().enumerate() {
            let s = &plan.processes[step];
            if s.inputs.len() != 1 || data().machines[&s.machine].size != 5 || !s.beacons {
                return None;
            }
            inputs[i] = *ingredient(s, true).first()?;
        }
        if [op, last]
            .iter()
            .any(|r| !r.beacons || data().machines[&r.machine].size != 4)
            || ![STACK, BULK, inserters::LONG]
                .into_iter()
                .all(inserters::allowed)
        {
            return None;
        }
        let rate = last.runs_s;
        let mid = rate * last.inputs[supply] / op.outputs[supply];
        let first = &plan.processes[sources[0]];
        let second = &plan.processes[sources[1]];
        let direct = inserters::throughput(BULK, "direct");
        let (edge, core) = if double_header { (2, 4) } else { (1, 2) };
        let ratio = [
            rate / (4. * last.capacity(edge)),
            mid / op.capacity(core),
            mid * op.inputs[small] / (first.capacity(2) * first.outputs[small]).min(2. * direct),
            mid * op.inputs[big]
                / (second.capacity(2) * second.outputs[big])
                    .min(4. * inserters::throughput(STACK, "direct")),
            rate * last.inputs[supply] / (4. * inserters::throughput(STACK, "direct")),
            rate * last.inputs[secondary]
                / (4. * inserters::throughput(inserters::LONG, "feed-running")),
        ];
        let count = (ratio.into_iter().fold(0., f64::max) / load - EPS).ceil() as i32;
        if !(1..=16).contains(&count) {
            return None;
        }
        Some(Self {
            final_id,
            center,
            sources,
            product,
            supply,
            secondary,
            liquid,
            inputs,
            count,
            double_header,
            shape,
        })
    }

    pub(super) fn draw(&self, b: &mut Board, plan: &Plan, start: P) -> Answer<P> {
        let item = &plan.processes[self.center];
        let mut inlet = i32::from(self.shape.overlap == 3);
        let mut lower = 0;
        let mut acid = 0;
        for j in 0..self.count {
            let base = start + P(16 * j, 0);
            let at = |x, y| base + P(x, y);
            for (id, p, d) in [
                (
                    self.sources[0],
                    at(2, 2),
                    if self.shape.side_pickup { W } else { N },
                ),
                (self.sources[1], at(13, 2), S),
            ] {
                rows::oriented_machine(b, plan, id, p, d, false, false)
                    .ok_or("源头铸造机的液体口冲突")?;
            }
            b.machine(item, at(8, 2), N)?;
            for (index, x, d) in [(0, 5, W), (1, 10, E)] {
                let op = &plan.processes[self.sources[index]];
                let k = op.outputs.first_key_value().unwrap().0;
                let throughput = plan.processes[self.final_id].runs_s
                    * plan.processes[self.final_id].inputs[self.supply]
                    * item.inputs[k]
                    / item.outputs[self.supply]
                    / self.count as f64;
                let arm = if throughput > 4. * inserters::throughput(BULK, "direct") * 0.93 {
                    STACK
                } else {
                    BULK
                };
                let hands = (throughput / (inserters::throughput(arm, "direct") * 0.93) - EPS)
                    .ceil() as i32;
                require(hands <= 4, "源头直插臂吞吐不足")?;
                for y in 0..hands {
                    let p = at(x, (4 - hands) / 2 + y);
                    b.add(arm, p, d, json!({}))?;
                    b.tag(p, k);
                }
            }
            if self.double_header {
                self.faces(b, plan, base, j)?;
            } else {
                for (y, d) in [(-3, S), (7, N)] {
                    for (x, face, u, pick, drop) in [(5, S, 6, 5, 3), (10, N, 8, 9, 11)] {
                        rows::oriented_machine(
                            b,
                            plan,
                            self.final_id,
                            at(x, y),
                            face,
                            false,
                            false,
                        )
                        .ok_or("相向的流体入口无法共用立管")?;
                        let hand = at(u, if d == S { -1 } else { 4 });
                        b.add(STACK, hand, d, json!({}))?;
                        b.tag(hand, self.supply);
                        let edge = if d == S { -6 } else { 9 };
                        b.add(inserters::LONG, at(pick, edge), d ^ 2, json!({}))?;
                        b.tag(at(pick, edge), self.secondary);
                        b.add(STACK, at(drop, edge), d, json!({"override_stack_size":4}))?;
                        b.tag(at(drop, edge), self.product);
                    }
                    for x in [1, 13] {
                        b.beacon(at(x, y))?;
                    }
                }
            }
            // Horizontal pipes pass under hands and machines, independently
            // of the vertical underground connection between paired sockets.
            let x = 16 * j;
            span(b, self.inputs[1], start + P(inlet, -1), at(3, -1))?;
            landing(b, self.inputs[1], at(4, -1), E, 7)?;
            inlet = x + 12;
            if self.shape.side_pickup {
                let k = self.inputs[0];
                landing(b, k, at(5, 4), S, 6)?;
                b.pipe(at(5, 11), k)?;
                let left = if j == 0 { -1 } else { 0 };
                landing(b, k, at(left, 11), E, 4 - left)?;
                if j + 1 < self.count {
                    landing(b, k, at(6, 11), E, 9)?;
                }
                continue;
            }
            span(b, self.inputs[0], start + P(lower, 5), at(1, 5))?;
            if j + 1 < self.count {
                landing(b, self.inputs[0], at(2, 5), E, 10)?;
            }
            lower = x + 13;
            if self.double_header {
                continue;
            }
            span(b, self.liquid, start + P(acid, -6), at(1, -6))?;
            landing(b, self.liquid, at(2, -6), E, 4)?;
            span(b, self.liquid, at(7, -6), at(7, -2))?;
            landing(b, self.liquid, at(7, -1), S, 5)?;
            span(b, self.liquid, at(7, 5), at(7, 7))?;
            if j + 1 < self.count {
                landing(b, self.liquid, at(8, -6), E, 6)?;
            }
            acid = x + 15;
        }
        let w = 16 * self.count;
        span(
            b,
            self.inputs[1],
            start + P(inlet, -1),
            start + P(w - 2, -1),
        )?;
        if self.shape.inset_merge {
            let right = start + P(w - 1, 0);
            let supply_row = -1;
            let cap = self.shape.nesting.is_some_and(|v| v.compact_ends);
            let start_y = 9 - i32::from(cap);
            let reach = BeltTier::ALL[0].routing_reach();
            let exit = if self.shape.nesting.is_some_and(|s| s.clear_header) {
                (start_y - reach).max(supply_row - 1)
            } else {
                supply_row
            };
            let meter = right + P(i32::from(!cap), exit - 1);
            for y in [-7, 10] {
                under(b, start + P(w - 6, y), start + P(w - 2, y))?;
            }
            if cap {
                path(b, &[right + P(0, -7), meter], E)?;
                straight(b, right + P(0, 10), right + P(0, 9))?;
            } else {
                path(b, &[right + P(0, -7), meter.step(W, 1), meter], E)?;
                b.belt(right + P(0, 10), N)?;
            }
            under(b, right + P(0, start_y), right + P(0, exit))?;
            return Ok(meter);
        }
        if self.double_header {
            let z = start + P(w, 2);
            for (y, last, dir) in [(-7, z, E), (10, z.step(S, 1), N)] {
                if self.shape.recessed {
                    under(b, start + P(w - 5, y), start + P(w - 1, y))?;
                    path(b, &[start + P(w, y), last], dir)?;
                } else {
                    path(b, &[start + P(w - 4, y), start + P(w, y), last], dir)?;
                }
            }
            return Ok(z);
        }
        for y in [-8, 11] {
            straight(b, start + P(0, y), start + P(w - 7, y))?;
        }
        let z = start + P(w, 2);
        path(b, &[start + P(3, -7), start + P(w, -7), z], E)?;
        path(b, &[start + P(3, 10), start + P(w, 10), z.step(S, 1)], N)?;
        Ok(z)
    }

    fn faces(&self, b: &mut Board, plan: &Plan, base: P, j: i32) -> Answer<()> {
        let at = |x, y| base + P(x, y);
        let through = self.shape.through;
        let mut inner = BTreeMap::new();
        for (y, d, edge, belt, rail) in [(-3, S, -6, -7, -9), (7, N, 9, 10, 12)] {
            let fed = match through {
                Through::FromNorth => d == S,
                Through::FromSouth => d == N,
                _ => true,
            };
            for (x, face, u, pick) in [(6, E, 7, 5), (10, W, 8, 10)] {
                let center = at(x, y);
                let mirror = (d == N) == (face == E);
                if through == Through::Independent {
                    rows::oriented_machine(b, plan, self.final_id, center, face, mirror, false)
                        .ok_or("外侧供液口冲突")?;
                } else {
                    let id = b.machine(&plan.processes[self.final_id], center, face)?;
                    if mirror {
                        b.entities[id].attrs["mirror"] = json!(true);
                    }
                    let circuits = crate::geometry::circuits(&b.entities[id..])?;
                    let inlet = circuits
                        .first()
                        .filter(|c| {
                            circuits.len() == 1 && c.inlet && c.relays() && c.fluid == self.liquid
                        })
                        .ok_or("相向设备没有可贯通的流体盒")?;
                    for m in &inlet.mouths {
                        if b.openings
                            .insert(m.tile, self.liquid.into())
                            .is_some_and(|old| old != self.liquid)
                        {
                            return Err("流体端口冲突".into());
                        }
                    }
                    let mouth = |heading| {
                        inlet
                            .mouths
                            .iter()
                            .find(|m| m.bidirectional && m.direction == heading)
                            .map(|m| m.tile)
                            .ok_or("流体盒缺少相对开口")
                    };
                    let a = mouth(d)?;
                    if d == S {
                        inner.insert(x, a);
                    } else {
                        let source = *inner.get(&x).ok_or("流体盒缺少相向设备")?;
                        let span = source.distance(a);
                        require(source.step(S, span) == a, "两排管口没有对齐")?;
                        landing(b, self.liquid, source, S, span)?;
                    }
                    if fed {
                        let p = mouth(d ^ 2)?;
                        b.pipe(p, self.liquid)?;
                        b.faces.push((p, d ^ 2, self.liquid.into()));
                    }
                }
                let ny = if d == S { -1 } else { 4 };
                let hands = if self.shape.reserve_hands { 2 } else { 1 };
                for h in 0..hands {
                    let hand = at(u + if u > 7 { h } else { -h }, ny);
                    b.add(if hands == 2 { BULK } else { STACK }, hand, d, json!({}))?;
                    b.tag(hand, self.supply);
                }
                if self.shape.side_pickup {
                    let (u, dir) = if u == 7 { (3, W) } else { (12, E) };
                    let h = at(u, edge).step(d, 1);
                    b.add(BULK, h, dir, json!({}))?;
                    b.tag(h, self.secondary);
                } else {
                    let pick = if self.shape.recessed {
                        if u == 7 {
                            6
                        } else {
                            9
                        }
                    } else {
                        pick
                    };
                    b.add(inserters::LONG, at(pick, belt), d ^ 2, json!({}))?;
                    b.tag(at(pick, belt), self.secondary);
                }
                b.add(
                    STACK,
                    at(u, edge),
                    d,
                    json!({"override_stack_size":4*self.shape.stack_layers.max(1)}),
                )?;
                b.tag(at(u, edge), self.product);
            }
            for x in [2, 13] {
                let tower_y = if y < 0 { -4 } else { 7 };
                b.beacon(if self.shape.side_pickup {
                    at(x, tower_y).step(d, 1)
                } else {
                    at(x, tower_y)
                })?;
            }
            let split = self.shape.side_transfer && self.count > 1;
            let left = split && j == self.count / 2;
            let right = split && j + 1 == self.count / 2;
            if self.shape.recessed {
                let spanning = j + 1 < self.count && !right && self.shape.side_pickup;
                let shift =
                    if spanning && d == S && self.shape.nesting.is_some_and(|p| p.leading_span) {
                        2
                    } else {
                        0
                    };
                if !left && !(self.shape.interleave && y > 0 && j + 1 == self.count) {
                    b.beacon(at(2, belt))?;
                }
                if !right {
                    b.beacon(at(
                        13 - i32::from(self.shape.inset_merge && j + 1 == self.count),
                        belt,
                    ))?;
                }
                if self.shape.side_pickup {
                    let r = edge + if d == S { 1 } else { -1 };
                    if j > 0 {
                        straight(b, at(0, r), at(1, r))?;
                    } else {
                        b.belt(at(1, r), E)?;
                    }
                    under(b, at(2, r), at(13, r))?;
                    if j + 1 < self.count {
                        straight(b, at(14, r), at(15, r))?;
                    }
                    if left {
                        straight(b, at(0, belt), at(3, belt))?;
                        under(b, at(4, belt), at(6, belt))?;
                    }
                    straight(
                        b,
                        at(7, belt),
                        at(
                            10 - shift - i32::from(self.shape.inset_merge && j + 1 == self.count),
                            belt,
                        ),
                    )?;
                } else {
                    let z = if j + 1 < self.count { 15 } else { 9 };
                    straight(b, at(0, rail), at(z, rail))?;
                    if j > 0 {
                        if left {
                            straight(b, at(0, belt), at(4, belt))?;
                        }
                        under(b, at(5, belt), at(7, belt))?;
                    } else {
                        b.belt(at(7, belt), E)?;
                    }
                    under(b, at(8, belt), at(10, belt))?;
                }
                if right {
                    path(
                        b,
                        &[at(11, belt), at(12, belt), at(12, edge), at(15, edge)],
                        d ^ 2,
                    )?;
                    straight(b, at(14, belt), at(15, belt))?;
                } else if j + 1 < self.count {
                    let exit = if self.shape.side_pickup { 22 } else { 20 };
                    under(b, at(11 - shift, belt), at(exit - shift, belt))?;
                    if shift > 0 {
                        straight(b, at(exit - shift + 1, belt), at(exit, belt))?;
                    }
                }
            } else {
                b.beacon(at(7, rail))?;
                straight(b, at(0, rail), at(4, rail))?;
                under(b, at(5, rail), at(10, rail))?;
                if j + 1 < self.count {
                    straight(b, at(11, rail), at(15, rail))?;
                }
                if j > 0 {
                    straight(b, at(0, belt), at(3, belt))?;
                    under(b, at(4, belt), at(6, belt))?;
                }
                straight(b, at(7, belt), at(8, belt))?;
                under(b, at(9, belt), at(11, belt))?;
                if right {
                    path(b, &[at(12, belt), at(12, edge), at(15, edge)], d ^ 2)?;
                    straight(b, at(14, belt), at(15, belt))?;
                } else if j + 1 < self.count {
                    straight(b, at(12, belt), at(15, belt))?;
                }
            }
            if !fed {
                continue;
            }
            if j == 0 && self.shape.overlap == 0 {
                landing(b, self.liquid, at(0, edge), E, 4)?;
            }
            landing(b, self.liquid, at(6, edge), E, 3)?;
            if j + 1 < self.count {
                landing(b, self.liquid, at(11, edge), E, 9)?;
            }
        }
        Ok(())
    }

    pub(super) fn separate(&self, plan: &Plan) -> Answer<arrange::Floor> {
        require(
            plan.inputs_s.contains_key(self.secondary)
                && plan.inputs_s.contains_key(self.liquid)
                && self.inputs.iter().all(|&k| plan.inputs_s.contains_key(k)),
            "缺少生产排外部原料",
        )?;
        let mut b = Board::default();
        let inset = if self.double_header { 2 } else { 0 };
        let shrink = i32::from(self.double_header && self.shape.recessed);
        let start = P(6, 8 + inset - shrink);
        let end = self.draw(&mut b, plan, start)?;
        b.port(P(0, start.1), self.secondary, false)?;
        b.belt(P(1, start.1), E)?;
        fork(&mut b, P(2, start.1 + 1), E)?;
        for (y, side) in [
            (start.1, inset / 2 - shrink),
            (start.1 + 1, 19 + 2 * inset - inset / 2 - shrink),
        ] {
            if self.shape.side_pickup {
                let side = if y == start.1 {
                    start.1 - 5
                } else {
                    start.1 + 8
                };
                path(&mut b, &[P(3, y), P(3, side)], E)?;
                under(&mut b, P(4, side), P(6, side))?;
            } else {
                path(&mut b, &[P(3, y), P(3, side), P(5, side)], E)?;
            }
        }
        for (k, y) in [
            (self.liquid, 2 + inset - shrink),
            (self.inputs[1], 7 + inset - shrink),
            (self.inputs[0], 13 + inset - shrink),
        ] {
            if self.shape.side_pickup && k == self.inputs[0] {
                b.port(P(0, start.1 + 11), k, false)?;
                span(&mut b, k, P(1, start.1 + 11), P(5, start.1 + 11))?;
                continue;
            }
            let y = if k == self.liquid && self.shape.through == Through::FromSouth {
                y + 15
            } else {
                y
            };
            b.port(P(0, y), k, false)?;
            if k == self.liquid && self.double_header {
                landing(&mut b, k, P(1, y), E, 3)?;
                b.pipe(P(5, y), k)?;
                if self.shape.through != Through::Independent {
                    continue;
                }
                landing(&mut b, k, P(5, y + 1), S, 5)?;
                landing(&mut b, k, P(5, y + 7), S, 7)?;
                b.pipe(P(5, y + 15), k)?;
            } else {
                landing(&mut b, k, P(1, y), E, 4)?;
            }
        }
        b.belt(end.step(E, 1), E)?;
        b.port(end.step(E, 2), self.product, true)?;
        Ok(arrange::Floor {
            b,
            size: P(end.0 + 3, 20 + 2 * inset - 2 * shrink),
            links: vec![],
            details: json!({"sections":self.count}),
        })
    }
}

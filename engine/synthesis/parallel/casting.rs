//! Two mirrored rows present the same ordered pair of liquid contacts.
//! Each header crosses the opposite tap between adjacent tower columns.
use super::*;

pub(super) struct Casting<'a> {
    pub(super) step: usize,
    pub(super) item: &'a str,
    pub(super) feed: &'a str,
    pub(super) liquids: [String; 2],
    pub(super) count: i32,
}

impl<'a> Casting<'a> {
    pub(super) fn derive(plan: &'a Plan, step: usize, utilization: f64) -> Option<Self> {
        let op = &plan.processes[step];
        let (item, &amount) = op.outputs.first_key_value()?;
        let db = data();
        if op.outputs.len() != 1
            || op.inputs.len() != 3
            || !op.beacons
            || db.machines[&op.machine].size != 5
            || !plan.outputs_s.contains_key(item)
            || db.is_fluid(item)
            || !inserters::allowed(STACK)
            || !inserters::allowed(BULK)
            || op.runs_s * amount > plan.belts.output.rate(db, item) + EPS
        {
            return None;
        }
        let feed = op.inputs.keys().find(|k| !db.is_fluid(k))?;
        let sockets = crate::geometry::fluid_sockets(&op.machine, &op.recipe, N).ok()?;
        let mut liquids = [String::new(), String::new()];
        for (i, x) in [-1, 1].into_iter().enumerate() {
            let tap = sockets
                .iter()
                .find(|s| s.primary && s.inlet && s.dy == 3 && s.dx == x)?;
            liquids[i] = tap.fluid.clone();
        }
        if liquids[0] == liquids[1] {
            return None;
        }
        let count = (op.runs_s / (2. * op.capacity(6) * utilization) - EPS).ceil() as i32;
        if !(1..=24).contains(&count) {
            return None;
        }
        Some(Self {
            step,
            item,
            feed,
            liquids,
            count,
        })
    }

    pub(super) fn inlets(&self, shape: &Shape) -> [P; 2] {
        [
            P(0, if shape.dual_side_feed { 0 } else { -4 }),
            P(0, if shape.side_feed { 7 } else { 11 }),
        ]
    }

    pub(super) fn width(&self) -> i32 {
        8 * self.count + 3
    }

    // The first lane crosses the outer faces. Completed items leave through
    // the gap between two casters and land on an underground exit.
    fn side_output(&self, b: &mut Board, plan: &Plan, start: P, shape: &Shape) -> Answer<P> {
        let at = |x, y| start + P(x, y);
        let dock = shape.nesting.is_some_and(|p| p.return_belt);
        let end = self.width() - i32::from(dock);
        let body = data().machines[&plan.processes[self.step].machine].size;
        let pitch = body + dimensions(BEACON, N).0;
        for j in 0..=self.count {
            let x = pitch * j + body - pitch / 2;
            let bias = i32::from(dock && j == self.count);
            let (upper, lower) = if bias > 0 { (3, 6) } else { (2, 5) };
            for y in [upper, lower] {
                if dock && j == self.count && y == 2 + bias {
                    continue;
                }
                b.beacon(at(x, y))?;
            }
        }
        for (y, d, hand, rail, output, turn) in [(0, N, -3, -4, -2, 3), (7, S, 10, 11, 9, 4)] {
            let side = if d == S {
                shape.side_feed
            } else {
                shape.dual_side_feed
            };
            if side {
                let op = &plan.processes[self.step];
                let per_machine = op.runs_s * op.inputs[self.feed] / (2 * self.count) as f64;
                require(
                    per_machine
                        <= inserters::belt_service(
                            STACK,
                            self.feed,
                            true,
                            inserters::hand_capacity(STACK),
                        ) + EPS,
                    "侧向取料速度不足",
                )?;
            }
            if !side && shape.nesting.is_none() {
                let stops = (0..self.count)
                    .flat_map(|j| [8 * j + 4, 8 * j + 5])
                    .collect();
                track::fixed(b, at(0, rail), end - 6, &stops)?;
            }
            for j in 0..self.count {
                let x = pitch * j + body;
                rows::oriented_machine(b, plan, self.step, at(x, y), d, d == S, false)
                    .ok_or("侧出料铸造接点被占用")?;
                if side {
                    let pickup = at(x - 4, y);
                    let arm = at(x - 3, y);
                    b.add(STACK, arm, W, json!({}))?;
                    b.tag(arm, self.feed);
                    if j == 0 {
                        b.belt(at(0, y), E)?;
                    }
                    if j + 1 < self.count {
                        under(b, pickup, at(x + 3, y))?;
                    } else {
                        b.belt(pickup, E)?;
                    }
                } else {
                    for u in [x - 1, x] {
                        b.add(BULK, at(u, hand), d, json!({}))?;
                        b.tag(at(u, hand), self.feed);
                    }
                }
                let drop = at(x + 3, output);
                b.add(
                    STACK,
                    drop,
                    W,
                    json!({"override_stack_size":4*shape.stack_layers.max(1)}),
                )?;
                b.tag(drop, self.item);
                if j == 0 {
                    b.belt(at(x + 4, output), E)?;
                }
                if j + 1 < self.count {
                    under(b, at(x + 5, output), at(x + 12, output))?;
                } else {
                    let exit = end;
                    if dock {
                        if d == N {
                            path(b, &[at(exit, output), at(exit, 0)], E)?;
                        } else {
                            b.belt(at(exit, output), N)?;
                            under(b, at(exit, output - 1), at(exit, 1))?;
                        }
                    } else {
                        path(
                            b,
                            &[at(x + 5, output), at(exit, output), at(exit, turn)],
                            if d == N { E } else { N },
                        )?;
                    }
                }
            }
        }
        for j in 1..self.count {
            let x = 8 * j - 3;
            landing(b, &self.liquids[0], at(x, 3), E, 6)?;
            landing(b, &self.liquids[1], at(x + 2, 4), E, 6)?;
        }
        Ok(at(end, if dock { 0 } else { 3 }))
    }

    pub(super) fn draw(&self, b: &mut Board, plan: &Plan, start: P, shape: &Shape) -> Answer<P> {
        if shape.side_output {
            return self.side_output(b, plan, start, shape);
        }
        let at = |x, y| start + P(x, y);
        let w = self.width();
        for j in 0..=self.count {
            for y in [-1, 2, 5, 8] {
                let offset = 1;
                b.beacon(at(8 * j + offset, y))?;
            }
        }
        for j in 0..self.count {
            let x = 8 * j + 5;
            for (y, d, hand, belt, rail) in [(0, N, -3, -4, -5), (7, S, 10, 11, 12)] {
                rows::oriented_machine(b, plan, self.step, at(x, y), d, d == S, false)
                    .ok_or("双液铸造接点被占用")?;
                let head = if j == 0 { 0 } else { x - 9 };
                if j + 1 < self.count {
                    straight(b, at(head, rail), at(x - 3, rail))?;
                    fork(b, at(x - 2, rail.max(belt)), E)?;
                    b.belt(at(x - 1, belt), E)?;
                } else {
                    path(
                        b,
                        &[
                            at(head, rail),
                            at(x - 2, rail),
                            at(x - 2, belt),
                            at(x - 1, belt),
                        ],
                        E,
                    )?;
                }
                b.belt(at(x, belt), d ^ 2)?;
                for t in [x - 1, x] {
                    b.add(BULK, at(t, hand), d, json!({}))?;
                    b.tag(at(t, hand), self.feed);
                }
                b.add(
                    STACK,
                    at(x + 2, hand),
                    d ^ 2,
                    json!({"override_stack_size":4*shape.stack_layers.max(1)}),
                )?;
                b.tag(at(x + 2, hand), self.item);
                if j == 0 {
                    b.belt(at(x + 1, belt), E)?;
                }
                b.belt(at(x + 2, belt), E)?;
                if j + 1 < self.count {
                    under(b, at(x + 3, belt), at(x + 9, belt))?;
                } else {
                    let z = if d == N { 3 } else { 4 };
                    path(
                        b,
                        &[at(x + 3, belt), at(w, belt), at(w, z)],
                        if d == N { E } else { N },
                    )?;
                }
            }
            if j + 1 < self.count {
                landing(b, &self.liquids[0], at(x, 3), E, 6)?;
                landing(b, &self.liquids[1], at(x + 2, 4), E, 6)?;
            }
        }
        Ok(at(w, 3))
    }

    pub(super) fn separate(&self, plan: &Plan, shape: &Shape) -> Answer<arrange::Floor> {
        let mut b = Board::default();
        let start = P(6, 5);
        let end = self.draw(&mut b, plan, start, shape)?;
        for (y, rail) in [(1, 0), (2, 17)] {
            b.port(P(0, y), self.feed, false)?;
            path(&mut b, &[P(1, y), P(2, y), P(2, rail), P(5, rail)], E)?;
        }
        let [first, second] = &self.liquids;
        b.port(P(0, 8), first, false)?;
        landing(&mut b, first, P(1, 8), E, 8)?;
        b.port(P(0, 11), second, false)?;
        landing(&mut b, second, P(1, 11), E, 2)?;
        span(&mut b, second, P(4, 9), P(4, 11))?;
        landing(&mut b, second, P(5, 9), E, 6)?;
        b.belt(end.step(E, 1), E)?;
        b.port(end.step(E, 2), self.item, true)?;
        Ok(arrange::Floor {
            b,
            size: P(end.0 + 3, 18),
            links: vec![],
            details: json!({"columns":self.count}),
        })
    }
}

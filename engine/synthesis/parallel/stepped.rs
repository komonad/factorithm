//! A periodic column has one wet converter feeding two consumers. A
//! vertical bore crosses a continuous header on the other pipe axis.
use super::{manifold::Bank, *};

struct Cell<'a, 'b> {
    bank: &'b Bank<'a>,
    plan: &'b Plan,
    wet: &'a str,
    pitch: i32,
}

pub(super) fn source(b: &mut Board, plan: &Plan, id: usize, center: P, port: P) -> Answer<()> {
    let op = &plan.processes[id];
    for d in [N, E, S, W] {
        for mirror in [false, true] {
            let ports = crate::geometry::oriented_sockets(&op.machine, &op.recipe, d, mirror)?;
            if ports
                .iter()
                .any(|v| v.inlet && v.primary && center + P(v.dx, v.dy) == port)
            {
                return rows::oriented_machine(b, plan, id, center, d, mirror, false)
                    .map(drop)
                    .ok_or("错位直插的供液口冲突".into());
            }
        }
    }
    Err("供液设备没有所需的接口".into())
}

impl Cell<'_, '_> {
    fn consumer(
        &self,
        b: &mut Board,
        p: P,
        d: u8,
        transfer: P,
        arm: P,
        dir: u8,
        stack: u8,
    ) -> Answer<P> {
        rows::oriented_machine(b, self.plan, self.bank.output, p, d, false, false)
            .ok_or("错位直插的组装口冲突")?;
        let feed = if transfer.1 > p.1 { S } else { N };
        b.add(BULK, transfer, feed, json!({}))?;
        b.tag(transfer, self.bank.material);
        b.add(
            STACK,
            arm,
            dir,
            json!({"override_stack_size":4*stack.max(1)}),
        )?;
        b.tag(arm, self.bank.item);
        Ok(arm.step(dir, -1))
    }

    fn down(&self, b: &mut Board, start: P, end: P) -> Answer<()> {
        b.connect_socket(start, end, S)?;
        b.tag(end, self.wet);
        b.pipes.entry(self.wet.into()).or_default().push(end);
        Ok(())
    }
}

impl<'a> Bank<'a> {
    pub(super) fn stepped(&self, b: &mut Board, plan: &Plan, start: P, shape: &Shape) -> Answer<P> {
        let size = data().machines[&plan.processes[self.output].machine].size;
        let pitch = size + dimensions(BEACON, N).0;
        let cell = Cell {
            bank: self,
            plan,
            wet: self.fluid,
            pitch,
        };
        let rail = 2 * cell.pitch;
        let column_count = self.pairs() * 2;
        let edge = column_count * cell.pitch - 1;
        let two = self.feeds.iter().any(|f| f.fluid != self.fluid);
        let seam = if two { 2 } else { 0 };
        let left = edge - (column_count - 1) * pitch - seam - 4;
        let mut drops: [BTreeSet<i32>; 2] = Default::default();
        let shift = shape.side_transfer;
        let side = shape.nesting.is_some_and(|p| p.align_discharge);
        let mut jog = None;
        let mut index = 0;
        for feed in &self.feeds {
            let common = feed.fluid == self.fluid;
            for j in 0..feed.pairs * 2 {
                let x = left + pitch * index + if common { seam } else { 0 };
                let at = |u, v| start + P(x + u, v);
                source(b, plan, feed.op, at(0, 5), at(1, 7))?;
                if j > 0 {
                    landing(b, feed.fluid, at(2 - pitch, 7), E, pitch - 2)?;
                }
                let (top, bottom) = if !common {
                    for (u, v) in [(-1, 2), (3, 5), (1, 9)] {
                        b.beacon(at(u, v))?;
                    }
                    let a =
                        cell.consumer(b, at(2, 1), S, at(1, 3), at(0, 0), E, shape.stack_layers)?;
                    let z = cell.consumer(
                        b,
                        at(-2, 9),
                        S,
                        at(-1, 7),
                        at(-1, 11),
                        N,
                        shape.stack_layers,
                    )?;
                    cell.down(b, at(2, 3), at(2, 11))?;
                    landing(b, self.fluid, at(-2, 12), E, 3)?;
                    span(b, self.fluid, at(2, 12), at(3, 12))?;
                    b.pipe(at(3, 11), self.fluid)?;
                    if j == 0 {
                        b.pipe(at(-3, 7), feed.fluid)?;
                        landing(b, feed.fluid, at(-2, 7), E, 2)?;
                        span(b, self.fluid, at(-3, 11), at(-3, 12))?;
                    }
                    if j + 1 == 2 * feed.pairs {
                        span(b, self.fluid, at(3, 7), at(3, 11))?;
                        landing(b, self.fluid, at(4, 7), E, pitch + seam - 4)?;
                    }
                    (a, z)
                } else {
                    let last = side && index + 1 == column_count;
                    let a = cell.consumer(
                        b,
                        at(0, 1),
                        S,
                        at(-1, 3),
                        at(2, i32::from(last)),
                        W,
                        shape.stack_layers,
                    )?;
                    let switch = shift && index == column_count / 2 + 1 && j > 0;
                    if switch {
                        jog = Some(at(-pitch - 2, rail));
                    }
                    let z = cell.consumer(
                        b,
                        at(-2, 9),
                        E,
                        at(-1, 7),
                        at(if switch { -1 } else { -3 }, 11),
                        N,
                        shape.stack_layers,
                    )?;
                    if index + 1 < column_count {
                        b.beacon(at(3, 2))?;
                    }
                    if j == 0 {
                        b.beacon(at(-3, 2))?;
                    }
                    b.beacon(at(3, 5))?;
                    b.beacon(at(1, 11))?;
                    cell.down(b, at(0, 3), at(0, 8))?;
                    span(b, self.fluid, at(1, 7), at(1, 9))?;
                    (a, z)
                };
                for (row, p) in drops.iter_mut().zip([top, bottom]) {
                    row.insert(p.0);
                }
                index += 1;
            }
        }
        let junction = rail - 3;
        for (stops, y, d) in [(drops[0].clone(), 0, S), (drops[1].clone(), rail, N)] {
            let end = start + P(edge, y);
            let first = *stops.first().ok_or("缺少出料点")?;
            let draw = |b: &mut Board, p: P, q: P| -> Answer<()> {
                let taps = stops.range(p.0..=q.0).map(|x| x - p.0).collect();
                track::fixed(b, p, q.0 - p.0, &taps)
            };
            if y == 0 && side {
                let turn = end.step(W, 1);
                draw(b, P(first, end.1), turn.step(W, 1))?;
                path(b, &[turn, turn.step(S, 2), end.step(S, 2)], S)?;
                track::cross(b, end.step(S, 3), start + P(edge, junction - 1), S)?;
                continue;
            }
            if let Some(a) = jog.filter(|_| y == rail) {
                let z = a.step(E, pitch);
                draw(b, P(first, end.1), a.step(W, 1))?;
                path(b, &[a, a.step(N, 1)], E)?;
                under(b, a.step(N, 1).step(E, 1), z.step(N, 1).step(W, 1))?;
                b.belt(z.step(N, 1), S)?;
                draw(b, z.step(W, 1), end.step(W, 1))?;
                b.belt(end, d)?;
                track::cross(
                    b,
                    end.step(d, 1),
                    (start + P(edge, junction)).step(d, -1),
                    d,
                )?;
                continue;
            }
            let offsets = stops.iter().map(|x| x - first).collect();
            track::fixed(b, P(first, end.1), end.0 - first - 1, &offsets)?;
            b.belt(end, d)?;
            track::cross(
                b,
                end.step(d, 1),
                (start + P(edge, junction)).step(d, -1),
                d,
            )?;
        }
        let out = start + P(edge, junction);
        b.belt(out, E)?;
        Ok(out)
    }
}

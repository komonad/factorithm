//! A paired intermediate row has its own cast feed. Its two other
//! ingredients share one belt with an independent lane for each item.
use super::{
    cascade::{ingredient, source, Cascade},
    *,
};

pub(super) struct Chain<'a> {
    pub(super) row: Cascade<'a>,
    pub(super) step: usize,
    pub(super) solid: &'a str,
    pub(super) wire: &'a str,
    pub(super) iron: &'a str,
}

impl<'a> Chain<'a> {
    pub(super) fn derive(plan: &'a Plan, load: f64, shape: Shape) -> Option<Self> {
        if !shape.double_header || !shape.recessed {
            return None;
        }
        let row = plan
            .outputs_s
            .keys()
            .find_map(|name| Cascade::derive(plan, name, load, shape))?;
        let step = source(plan, row.secondary)?;
        let op = &plan.processes[step];
        let wire = plan.processes[row.sources[1]].outputs.first_key_value()?.0;
        let iron = plan.processes[row.sources[0]].outputs.first_key_value()?.0;
        let solid = op
            .inputs
            .keys()
            .find(|k| k.as_str() != row.supply && k.as_str() != wire)?;
        if op.inputs.len() != 3
            || !ingredient(op, true).is_empty()
            || !op.inputs.contains_key(wire)
            || !op.inputs.contains_key(row.supply)
            || data().machines[&op.machine].size != 4
            || op.runs_s > op.capacity(6) * 4. * load + EPS
        {
            return None;
        }
        Some(Self {
            row,
            step,
            solid,
            wire,
            iron,
        })
    }

    fn feed(&self, b: &mut Board, plan: &Plan, base: P) -> Answer<()> {
        let at = |x, y| base + P(x, y);
        let row = &self.row;
        rows::oriented_machine(b, plan, row.sources[0], at(3, 7), N, false, false)
            .ok_or("铸造供液口冲突")?;
        rows::oriented_machine(b, plan, row.sources[1], at(14, 7), S, false, false)
            .ok_or("铸造供液口冲突")?;
        b.machine(&plan.processes[row.center], at(9, 7), N)?;
        b.beacon(at(9, 3))?;
        for (x, y, d, k) in [
            (6, 6, W, self.iron),
            (11, 6, E, self.wire),
            (11, 7, E, self.wire),
        ] {
            b.add(BULK, at(x, y), d, json!({}))?;
            b.tag(at(x, y), k);
        }
        for x in [9, 10] {
            b.add(STACK, at(x, 9), N, json!({}))?;
            b.tag(at(x, 9), row.supply);
        }
        under(b, at(6, 13), at(6, 10))?;
        path(b, &[at(6, 9), at(8, 9)], S)?;
        straight(b, at(7, 10), at(15, 10))?;
        fork(b, at(16, 11), E)?;
        for (y, t) in [(10, 8), (11, 12)] {
            path(b, &[at(17, y), at(17, t)], E)?;
        }
        Ok(())
    }

    pub(super) fn paired(&self, b: &mut Board, plan: &Plan, base: P) -> Answer<()> {
        let at = |x, y| base + P(x, y);
        let row = &self.row;
        let op = &plan.processes[self.step];
        let join = row.shape.nesting.map_or(0, |v| v.overlap_columns as i32);
        for x in [-2, 16] {
            if join > 0 && x == 16 {
                continue;
            }
            let levels: &[i32] = if row.shape.folded_feed && x < 0 {
                &[3, 6, 10, 15, 18]
            } else if row.shape.side_pickup && x == 16 {
                &[3, 6, 9, 13, 16]
            } else {
                &[2, 5, 8, 13, 16, 19]
            };
            for &y in levels {
                if join < 3 || y != 10 {
                    b.beacon(at(x, y))?;
                }
            }
        }
        let bridge: &[i32] = if join == 3 {
            &[0, 3, 7, 10, 13]
        } else if join > 0 {
            &[1, 4, 8, 11, 14]
        } else {
            &[1, 4, 10, 13]
        };
        for &x in bridge {
            b.beacon(at(x, 10))?;
        }
        for (y, dy, src, cy, out, output, edge) in
            [(5, S, 8, 5, 1, 0, 0), (16, N, 12, 15, 19, 21, 20)]
        {
            rows::oriented_machine(b, plan, row.sources[1], at(7, cy), dy ^ 2, dy == N, false)
                .ok_or("共享铸造机进料口冲突")?;
            if !row.shape.side_pickup || dy == N {
                for x in [5, 9] {
                    b.beacon(at(x, if dy == S { 1 } else { 19 }))?;
                }
            }
            for (x, u, d) in [(2, 4, E), (13, 10, W)] {
                b.machine(op, at(x, y), N)?;
                b.add(BULK, at(u, y), d, json!({}))?;
                b.tag(at(u, y), self.wire);
                let hand = if dy == S { 7 } else { 13 };
                for (dx, k) in [(-1, row.supply), (0, self.solid)] {
                    b.add(
                        BULK,
                        at(x + dx, hand),
                        dy,
                        json!({"use_filters":true,"filters":[{"index":1,"name":k}]}),
                    )?;
                    b.tag(at(x + dx, hand), k);
                }
                let drop = at(x, out).step(dy, 1);
                b.add(STACK, drop, dy, json!({"override_stack_size":8}))?;
                b.tag(drop, row.secondary);
            }
            let entry = if row.shape.folded_feed { -3 } else { -4 };
            under(b, at(entry, src), at(0, src))?;
            straight(b, at(1, src), at(2, src))?;
            under(b, at(3, src), at(11, src))?;
            straight(b, at(12, src), at(14, src))?;
            b.belt(at(2, out), E)?;
            under(b, at(3, out), at(11, out))?;
            straight(b, at(12, out), at(13, out))?;
            if row.shape.side_pickup {
                let side = if dy == S { 4 } else { 17 };
                path(
                    b,
                    &[at(14, out), at(18 - join, out), at(18 - join, side)],
                    E,
                )?;
                if row.shape.overlap == 0 {
                    under(b, at(19, side), at(21, side))?;
                } else {
                    for u in 19..=21 - row.shape.overlap as i32 {
                        b.belt(at(u, side), E)?;
                    }
                }
            } else {
                under(b, at(14, out), at(18, out))?;
                path(
                    b,
                    &[at(19, out), at(19, edge), at(19, output), at(20, output)],
                    E,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn draw(&self, b: &mut Board, plan: &Plan, base: P) -> Answer<P> {
        let row = &self.row;
        let at = |x, y| base + P(x, y);
        self.feed(b, plan, base)?;
        self.paired(b, plan, at(22, 0))?;
        let [first, second] = row.inputs;
        landing(b, second, at(1, 4), E, 5)?;
        landing(b, second, at(7, 4), E, 6)?;
        span(b, second, at(14, 4), at(18, 4))?;
        landing(b, second, at(18, 5), S, 4)?;
        b.pipe(at(18, 10), second)?;
        landing(b, second, at(19, 10), E, 9)?;
        span(b, first, at(1, 10), at(3, 10))?;
        span(b, first, at(3, 11), at(3, 13))?;
        for (x, n) in [(4, 10), (15, 10), (26, 6), (33, 8)] {
            landing(b, first, at(x, 13), E, n)?;
        }
        self.downstream(b, plan, base)
    }

    pub(super) fn downstream(&self, b: &mut Board, plan: &Plan, base: P) -> Answer<P> {
        let at = |x, y| base + P(x, y);
        let row = &self.row;
        let join = row.shape.nesting.map_or(0, |s| s.overlap_columns as i32);
        let shrink = row.shape.overlap as i32 + join;
        let end = row.draw(b, plan, at(43 - shrink, 9))?;
        let [first, second] = row.inputs;
        if join > 0 {
            let riser = 28 - i32::from(join == 3);
            span(b, second, at(riser, 8), at(29, 8))?;
            span(b, second, at(riser, 12), at(29, 12))?;
            landing(b, second, at(riser, 9), S, 2)?;
        } else {
            span(b, second, at(29, 8), at(29, 12))?;
        }
        if shrink > 0 {
            landing(b, second, at(30, 8), E, 10 - join)?;
            if shrink < 3 {
                span(b, second, at(41, 8), at(43 - shrink, 8))?;
            }
            b.pipe(at(41 - shrink, 20), first)?;
            return Ok(end);
        }
        if row.shape.side_pickup {
            landing(b, second, at(30, 10), E, 10)?;
            span(b, second, at(41, 8), at(41, 11))?;
            b.pipe(at(42, 8), second)?;
        } else {
            landing(b, second, at(30, 10), E, 9)?;
            span(b, second, at(40, 8), at(40, 10))?;
            span(b, second, at(41, 8), at(42, 8))?;
        }
        b.pipe(at(42, 13), first)?;
        b.pipe(at(42, 14), first)?;
        if row.shape.side_pickup {
            b.pipe(at(41, 14), first)?;
            landing(b, first, at(41, 15), S, 4)?;
            b.pipe(at(41, 20), first)?;
        }
        let k = row.liquid;
        if row.shape.through != Through::FromSouth {
            b.pipe(at(42, 3), k)?;
        }
        if row.shape.through == Through::Independent {
            landing(b, k, at(42, 4), S, 5)?;
            landing(b, k, at(42, 10), S, 7)?;
        }
        if row.shape.through != Through::FromNorth {
            b.pipe(at(42, 18), k)?;
        }
        Ok(end)
    }

    pub(super) fn separate(&self, plan: &Plan) -> Answer<arrange::Floor> {
        require(
            plan.inputs_s.contains_key(self.solid) && plan.inputs_s.contains_key(self.row.liquid),
            "缺少级联排的外接原料",
        )?;
        let mut b = Board::default();
        let end = self.draw(&mut b, plan, P(0, 0))?;
        for (k, y) in [
            (self.row.inputs[0], 10),
            (self.row.inputs[1], 4),
            (self.solid, 14),
            (self.row.liquid, 21),
        ] {
            b.port(P(0, y), k, false)?;
        }
        path(&mut b, &[P(1, 14), P(6, 14)], N)?;
        b.belt(end.step(E, 1), E)?;
        b.port(end.step(E, 2), self.row.product, true)?;
        Ok(arrange::Floor {
            b,
            size: P(end.0 + 3, 22),
            links: vec![],
            details: json!({"sections":self.row.count}),
        })
    }
}

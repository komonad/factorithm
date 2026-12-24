//! One wet assembly row can accept the output of an aligned dry row
//! across a service strip. A pair of transfers shares one tunnel.
use super::*;

struct Stage<'a> {
    step: usize,
    runs: f64,
    feed: &'a str,
    rate: f64,
    min: usize,
}

fn stage<'a>(
    plan: &'a Plan,
    policy: &Policy,
    k: &str,
    qty: f64,
    omit: &str,
    wet: bool,
) -> Option<Stage<'a>> {
    let step = provider(plan, k)?;
    let op = &plan.processes[step];
    if op.beacons || data().machines[&op.machine].size != 3 || op.outputs.len() != 1 {
        return None;
    }
    let mut inputs = op
        .inputs
        .iter()
        .filter(|(s, _)| s.as_str() != omit && !data().is_fluid(s));
    let (feed, q) = inputs.next()?;
    if inputs.next().is_some()
        || op.inputs.keys().filter(|s| data().is_fluid(s)).count() != usize::from(wet)
    {
        return None;
    }
    let runs = needs(plan, step, k, qty);
    let min = (runs * policy.margin / op.capacity(0) - EPS).ceil().max(1.) as usize;
    Some(Stage {
        step,
        runs,
        feed,
        rate: q * runs,
        min,
    })
}

struct Chain<'a> {
    plan: &'a Plan,
    policy: &'a Policy,
    item: &'a str,
    qty: f64,
    handoff: [(&'a str, f64); 2],
    stages: [Stage<'a>; 3],
}

impl Chain<'_> {
    fn build(self) -> Option<Block> {
        let [a, m, z] = &self.stages;
        let [(first, qty1), (second, qty2)] = self.handoff;
        let repeat = a
            .min
            .div_ceil(3)
            .max(m.min.div_ceil(2))
            .max(z.min.div_ceil(2));
        if !(1..=12).contains(&repeat) || a.min + m.min + z.min + 3 < repeat * 7 {
            return None;
        }
        let per = |q: f64| q / (repeat * 2) as f64;
        let pair = |s: &Stage| s.rate <= data().belt_rate(s.feed) + EPS;
        let transfer_arms = if self.policy.dense {
            long_transfers(self.policy, second, per(qty2))
        } else if inserters::long_feed(per(qty2) * self.policy.margin, data().stack(second)) {
            1
        } else {
            return None;
        };
        if !pair(m)
            || !pair(z)
            || transfer_arms > 2
            || 2 * (1 + transfer_arms as i32) > inserters::tiers().primary().reach()
            || !inserters::long_feed(per(z.rate) * self.policy.margin, data().stack(z.feed))
        {
            return None;
        }
        let mid_rate = per(m.rate);
        let middle = hands::pickup(&[(m.feed, mid_rate)], 1, self.policy)?;
        let count = repeat * 3;
        let upstream = a.rate / count as f64;
        let input = hands::pickup(&[(a.feed, upstream)], 1, self.policy)?;
        let limit = data().belt_rate(a.feed);
        let next = if a.rate <= limit + EPS {
            count
        } else {
            count.div_ceil(2)
        };
        if next as f64 * upstream > limit + EPS
            || next < count
                && !self.policy.dense
                && !inserters::long_feed(upstream * self.policy.margin, data().stack(a.feed))
        {
            return None;
        }
        let mut block = Block::new("transfer", z.step);
        let width = (repeat * 9) as i32;
        for (n, height) in [(next, -2), (count - next, -3)] {
            if n == 0 {
                continue;
            }
            let turn_in = height == -3 && self.policy.dense;
            let length = if height == -2 {
                next * 3 - 1
            } else if turn_in {
                next * 3
            } else {
                count * 3 - 1
            };
            let q = upstream * n as f64;
            block.inlet(a.feed, q, Pin::new(P(0, height), E), q > limit * 0.5 + EPS);
            for x in 0..length as i32 {
                let p = P(x, height);
                block.cell.board.belt(p, E).ok()?;
                block.cell.board.tag(p, a.feed);
            }
            if !turn_in {
                block.cell.board.reserved.insert(P(length as i32, height));
            } else {
                // The second feed takes over one tile after the end of
                // the first. Both machine groups use short pickups.
                let b = &mut block.cell.board;
                let turn = P(length as i32, height);
                b.belt(turn, S).ok()?;
                b.tag(turn, a.feed);
                for x in length as i32..count as i32 * 3 - 1 {
                    let p = P(x, height + 1);
                    b.belt(p, E).ok()?;
                    b.tag(p, a.feed);
                }
                b.reserved.insert(P(count as i32 * 3 - 1, height + 1));
            }
        }
        for (s, y) in [(m, 8), (z, 15)] {
            block.inlet(
                s.feed,
                s.rate,
                Pin::new(P(0, y), E),
                s.rate > data().belt_rate(s.feed) * 0.5 + EPS,
            );
        }
        let mut centers = [vec![], vec![], vec![]];
        let mut drops = vec![];
        let b = &mut block.cell.board;
        for i in 0..count {
            let x = i as i32 * 3 + 1;
            b.machine(&self.plan.processes[a.step], P(x, 1), N).ok()?;
            centers[0].push(P(x, 1));
            if i < next || self.policy.dense {
                hands::place(b, &[P(x, -1)], S, &input, &[a.feed])?;
            } else {
                b.add(LONG, P(x, -1), N, json!({})).ok()?;
                b.tag(P(x, -1), a.feed);
            }
        }
        for i in 0..repeat as i32 {
            let base = 9 * i;
            for (dx, amount) in [(1, 2.), (3, 1.), (5, 1.), (7, 2.)] {
                hands::transfer(
                    b,
                    &[P(base + dx, 3)],
                    S,
                    first,
                    qty1 * amount / (6. * repeat as f64),
                    self.policy,
                    None,
                )?;
            }
            let left = 3 - transfer_arms as i32;
            let right = 8 - left;
            b.underground(P(base + left, 8), P(base + right, 8), E, 1)
                .ok()?;
            for dx in (0..=left).chain(right..=8) {
                let tile = P(base + dx, 8);
                if b.get(tile).is_none() {
                    b.belt(tile, E).ok()?;
                }
                b.tag(tile, m.feed);
            }
            for (dx, edge, dir) in [(2, left, 1), (6, right, -1)] {
                let x = base + dx;
                b.machine(&self.plan.processes[m.step], P(x, 5), N).ok()?;
                centers[1].push(P(x, 5));
                hands::place(b, &[P(base + edge, 7)], N, &middle, &[m.feed])?;
                for i in 1..=transfer_arms as i32 {
                    let p = P(base + edge + dir * i, 8);
                    b.add(LONG, p, N, json!({})).ok()?;
                    b.tag(p, second);
                }
                rows::fluid_machine(b, self.plan, z.step, P(x, 11), N, false)?;
                centers[2].push(P(x, 11));
                b.add(LONG, P(x - 1, 13), S, json!({})).ok()?;
                b.tag(P(x - 1, 13), z.feed);
                hands::transfer(
                    b,
                    &[P(x, 13)],
                    S,
                    self.item,
                    per(self.qty),
                    self.policy,
                    Some(self.plan),
                )?;
                drops.push(x);
            }
        }
        let (fluid, taps) = b.terminals.first_key_value()?;
        if taps.len() != repeat * 2 || taps.iter().any(|p| p.1 != 9) {
            return None;
        }
        let name = fluid.clone();
        for x in 2..width - 2 {
            b.pipe(P(x, 9), &name).ok()?;
        }
        for x in 0..width - 3 {
            b.belt(P(x, 15), E).ok()?;
            b.tag(P(x, 15), z.feed);
        }
        b.reserved.extend([P(width, 8), P(width - 3, 15)]);
        let end = crate::weave::collect(b, 14, self.item, drops).ok()?;
        block.outlet(self.item, self.qty, Pin::new(end, E));
        for (layer, centers) in self.stages.iter().zip(centers) {
            block.cell.services.push(Service {
                step: layer.step,
                required: layer.runs,
                centers,
            });
        }
        block.details = json!({"item":self.item,"rate":self.qty,"transfers":[first,second],"ratio":[3,2,2],"repeat":repeat});
        block.finish().ok()
    }
}

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    qty: f64,
) -> Option<Block> {
    let op = &plan.processes[step];
    if !op.inputs.keys().any(|k| data().is_fluid(k)) {
        return None;
    }
    let work = needs(plan, step, item, qty);
    for (second, q) in op.inputs.iter().filter(|(k, _)| !data().is_fluid(k)) {
        let Some(mid) = provider(plan, second) else {
            continue;
        };
        let qty2 = work * q;
        let units = needs(plan, mid, second, qty2);
        for (first, n) in plan.processes[mid]
            .inputs
            .iter()
            .filter(|(k, _)| !data().is_fluid(k))
        {
            let qty1 = n * units;
            let Some(a) = stage(plan, policy, first, qty1, "", false) else {
                continue;
            };
            let Some(m) = stage(plan, policy, second, qty2, first, false) else {
                continue;
            };
            let Some(z) = stage(plan, policy, item, qty, second, true) else {
                continue;
            };
            if let Some(b) = (Chain {
                plan,
                policy,
                item,
                qty,
                handoff: [(first, qty1), (second, qty2)],
                stages: [a, m, z],
            })
            .build()
            {
                return Some(b);
            }
        }
    }
    None
}

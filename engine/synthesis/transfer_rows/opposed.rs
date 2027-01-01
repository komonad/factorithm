//! Matching rows have one local flow constraint per pair. A second
//! ingredient can occupy a track between the rows when the transfer
//! inserter reaches across it. The exterior faces remain available to pipes.
use super::*;
use crate::{geometry::fluid_sockets, weave};

struct Row<'a> {
    step: usize,
    side: i32,
    runs: f64,
    count: usize,
    feed: Option<(&'a str, f64)>,
}

impl<'a> Row<'a> {
    fn new(plan: &'a Plan, policy: &Policy, step: usize, runs: f64, direct: &str) -> Option<Self> {
        let op = &plan.processes[step];
        let machine = &data().machines[&op.machine];
        let side = machine.size;
        if op.outputs.len() != 1
            || side < 2
            || machine.size_at(N) != P(side, side)
            || machine.vector_to_place_result.is_some()
        {
            return None;
        }
        let mut other = op
            .inputs
            .iter()
            .filter(|(k, _)| k.as_str() != direct && !data().is_fluid(k));
        let feed = other.next().map(|(k, q)| (k.as_str(), q * runs));
        if other.next().is_some() || feed.is_some_and(|(k, q)| q > data().belt_rate(k) + EPS) {
            return None;
        }
        let count = (runs * policy.margin / op.capacity(policy.towers) - EPS)
            .ceil()
            .max(1.) as usize;
        Some(Self {
            step,
            side,
            runs,
            count,
            feed,
        })
    }

    fn install(&self, b: &mut Block, plan: &Plan, top: i32, exterior: u8) -> Option<()> {
        let op = &plan.processes[self.step];
        let sockets = fluid_sockets(&op.machine, &op.recipe, N).ok()?;
        let d = sockets
            .first()
            .map_or(N, |s| (4 + exterior - s.direction) % 4);
        let front = weave::Front::uniform(d, self.side, self.count);
        let board = &mut b.cell.board;
        let first = board.faces.len();
        let centers = front.install(board, op, top, false).ok()?;
        for i in first..board.faces.len() {
            let (p, dir, fluid) = board.faces[i].clone();
            if dir != exterior {
                return None;
            }
            board.pipe(p.step(dir, 1), &fluid).ok()?;
        }
        // Different pairs cannot borrow spare capacity across a direct hand.
        for p in centers {
            b.cell.services.push(Service {
                step: self.step,
                centers: vec![p],
                required: self.runs / self.count as f64,
            });
        }
        Some(())
    }

    fn input(&self, block: &mut Block, y: i32, policy: &Policy) -> Option<()> {
        let Some((k, q)) = self.feed else {
            return Some(());
        };
        let load = q / self.count as f64;
        let b = &mut block.cell.board;
        let side = self.side;
        let group = hands::pickup(&[(k, load)], side as usize, policy)?;
        let n = group.hands.len();
        let windows = (0..self.count as i32)
            .map(|i| (side * i, side * i + side - 1, n, 0))
            .collect::<Vec<_>>();
        let first = if b.get(P(0, y)).is_some() { -1 } else { 0 };
        let xs = weave::feed(b, y, first, self.count as i32 * side - 1, &windows).ok()?;
        for &x in &xs {
            b.tag(P(x, y), k)
        }
        for (a, z, _, _) in windows {
            let pads = weave::pads(
                b,
                xs.iter().copied().filter(|x| (a..=z).contains(x)),
                a + side / 2,
                y + 1,
            );
            hands::place(b, &pads, S, &group, &[k])?;
        }
        block.inlet(k, q, Pin::new(P(first, y), E), false);
        Some(())
    }
}

fn build(
    plan: &Plan,
    policy: &Policy,
    source: &Row<'_>,
    sink: &Row<'_>,
    mid: &str,
    rate: f64,
    item: &str,
    qty: f64,
) -> Option<Block> {
    let mut block = Block::new("transfer", sink.step);
    let side = source.side;
    let long = sink.feed.is_some();
    if long && !inserters::allowed(LONG) {
        return None;
    }
    let arm_y = side + i32::from(long);
    let drop_y = arm_y + 1 + side;
    source.install(&mut block, plan, 0, N)?;
    sink.install(&mut block, plan, arm_y + 1, S)?;
    source.input(&mut block, -2, policy)?;
    sink.input(&mut block, side, policy)?;
    let b = &mut block.cell.board;
    let mut drops = Vec::new();
    for i in 0..source.count as i32 {
        let start = i * side;
        let xs = start..start + side;
        let center = start + side / 2;
        let pads = weave::pads(b, xs.clone(), center, arm_y);
        let flow = rate / source.count as f64;
        if long {
            let count = long_transfers(policy, mid, flow);
            for &p in pads.get(..count)? {
                b.add(LONG, p, N, json!({})).ok()?;
                b.tag(p, mid);
            }
        } else {
            hands::transfer(b, &pads, S, mid, flow, policy, None)?;
        }
        let pads = weave::pads(b, xs, center, drop_y);
        let n = hands::transfer(
            b,
            &pads,
            S,
            item,
            qty / source.count as f64,
            policy,
            Some(plan),
        )?;
        drops.extend(pads[..n].iter().map(|p| p.0));
    }
    let end = weave::collect(b, drop_y + 1, item, drops).ok()?;
    if b.get(end.step(E, 1)).is_some() {
        return None;
    }
    b.reserved.insert(end.step(E, 1));
    block.outlet(item, qty, Pin::new(end, E));
    block.details = json!({"item":item,"transfers":[mid],"rate":qty,"count":source.count});
    block.finish().ok()
}

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    qty: f64,
) -> Option<Block> {
    if !policy.direct || data().is_fluid(item) || qty > data().belt_rate(item) * 0.5 + EPS {
        return None;
    }
    let runs = needs(plan, step, item, qty);
    let op = &plan.processes[step];
    op.inputs
        .iter()
        .filter(|(k, _)| {
            !data().is_fluid(k)
                && policy
                    .contact
                    .as_deref()
                    .is_none_or(|target| target == k.as_str())
        })
        .filter_map(|(mid, q)| {
            let id = provider(plan, mid)?;
            if id == step {
                return None;
            }
            let rate = runs * q;
            let a = Row::new(plan, policy, id, needs(plan, id, mid, rate), "")?;
            let z = Row::new(plan, policy, step, runs, mid)?;
            if a.side != z.side || a.count != z.count || a.count > 128 {
                return None;
            }
            let pair = build(plan, policy, &a, &z, mid, rate, item, qty)?;
            Some((rate, pair))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, b)| b)
}

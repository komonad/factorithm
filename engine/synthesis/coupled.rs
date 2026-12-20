//! Opposing rows with unequal machine counts. Each producer and consumer
//! owns an interval of the material flow. Intersections require a reachable
//! transfer pad with enough capacity for that fraction of the flow.
use super::*;
use crate::inserters::{long_feed, LONG};

struct Row<'a> {
    step: usize,
    work: f64,
    inlet: Option<(&'a str, f64)>,
    count: usize,
}

impl<'a> Row<'a> {
    fn new(
        plan: &'a Plan,
        policy: &Policy,
        step: usize,
        work: f64,
        direct: Option<&str>,
    ) -> Option<Self> {
        let op = &plan.processes[step];
        if op.outputs.len() != 1
            || dimensions(&op.machine, N) != P(3, 3)
            || op.inputs.keys().any(|k| data().is_fluid(k))
        {
            return None;
        }
        let mut inputs = op.inputs.iter().filter(|(k, _)| Some(k.as_str()) != direct);
        let inlet = inputs.next().map(|(k, r)| (k.as_str(), r * work));
        if inputs.next().is_some() || inlet.is_some_and(|(k, q)| q > data().belt_rate(k) + EPS) {
            return None;
        }
        let count = (work * policy.margin / op.capacity(0) - EPS).ceil().max(1.) as usize;
        (count <= 128).then_some(Self {
            step,
            work,
            inlet,
            count,
        })
    }

    fn centers(&self, width: usize) -> Vec<i32> {
        (0..self.count)
            .map(|i| ((2 * i + 1) * width / (2 * self.count)) as i32)
            .collect()
    }
}

fn track(
    block: &mut Block,
    item: &str,
    rate: f64,
    y: i32,
    left: i32,
    right: i32,
    output: bool,
) -> Option<()> {
    // A belt extending beyond the last actual pickup can side-load an
    // adjacent outlet when the receiving row is turned across the floor.
    let contacts = block.cell.board.entities.iter().filter_map(|e| {
        if !e.name.ends_with("inserter") {
            return None;
        }
        let reach = if e.name == LONG { 2 } else { 1 };
        let tip = e.pos.step(e.d, if output { -reach } else { reach });
        (tip.1 == y && (left..=right).contains(&tip.0)).then_some(tip.0)
    });
    let left = if output {
        contacts.clone().min()?
    } else {
        left
    };
    let right = if output { right } else { contacts.max()? };
    for x in left..=right {
        let p = P(x, y);
        block.cell.board.belt(p, E).ok()?;
        block.cell.board.tag(p, item);
    }
    if output {
        block.outlet(item, rate, Pin::new(P(right, y), E));
    } else {
        block.inlet(item, rate, Pin::new(P(left, y), E), false);
    }
    Some(())
}

struct Pair<'a> {
    source: Row<'a>,
    target: Row<'a>,
    input: &'a str,
    flow: f64,
    output: &'a str,
    qty: f64,
}

impl Pair<'_> {
    fn build(&self, plan: &Plan, policy: &Policy) -> Option<Block> {
        let (p, c) = (self.source.count, self.target.count);
        let width = p.max(c) * 3;
        let src = self.source.centers(width);
        let dst = self.target.centers(width);
        let (raw, rate) = self.source.inlet?;
        let mut block = Block::new("coupled", self.target.step);
        let per = rate / p as f64;
        let pickup = hands::pickup(&[(raw, per)], 3, policy)?;
        for &x in &src {
            block
                .machine(
                    plan,
                    self.source.step,
                    P(x, 3),
                    N,
                    self.source.work / p as f64,
                )
                .ok()?;
            hands::place(
                &mut block.cell.board,
                &[P(x, 1), P(x - 1, 1), P(x + 1, 1)],
                S,
                &pickup,
                &[raw],
            )?;
        }
        track(&mut block, raw, rate, 0, src[0] - 1, src[p - 1] + 1, false)?;
        for (j, &x) in dst.iter().enumerate() {
            block
                .machine(
                    plan,
                    self.target.step,
                    P(x, 7),
                    N,
                    self.target.work / c as f64,
                )
                .ok()?;
            for (i, &center) in src
                .iter()
                .enumerate()
                .take(((j + 1) * p).div_ceil(c))
                .skip(j * p / c)
            {
                let share = ((i + 1) * c).min((j + 1) * p) - (i * c).max(j * p);
                let pads: Vec<_> = (x.max(center) - 1..=x.min(center) + 1)
                    .map(|z| P(z, 5))
                    .collect();
                let q = self.flow * share as f64 / (p * c) as f64;
                hands::transfer(&mut block.cell.board, &pads, S, self.input, q, policy, None)?;
            }
            let mut pads = vec![P(x, 9), P(x + 1, 9), P(x - 1, 9)];
            if let Some((k, q)) = self.target.inlet {
                let n = (1..=2).find(|n| long_feed(q / (c * n) as f64, data().stack(k)))?;
                for _ in 0..n {
                    let pad = pads.pop()?;
                    block.cell.board.add(LONG, pad, S, json!({})).ok()?;
                    block.cell.board.tag(pad, k);
                }
            }
            hands::transfer(
                &mut block.cell.board,
                &pads,
                S,
                self.output,
                self.qty / c as f64,
                policy,
                Some(plan),
            )?;
        }
        if let Some((k, q)) = self.target.inlet {
            track(&mut block, k, q, 11, dst[0] - 1, dst[c - 1] + 1, false)?;
        }
        track(
            &mut block,
            self.output,
            self.qty,
            10,
            dst[0] - 1,
            dst[c - 1] + 1,
            true,
        )?;
        block.finish().ok()
    }
}

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    output: &str,
    qty: f64,
    input: &str,
) -> Option<Block> {
    if !policy.direct
        || policy.towers != 0
        || data().is_fluid(output)
        || qty > 0.5 * data().belt_rate(output) + EPS
    {
        return None;
    }
    let source = provider(plan, input)?;
    if source == step {
        return None;
    }
    let work = needs(plan, step, output, qty);
    let flow = plan.processes[step].inputs.get(input)? * work;
    let mut pair = Pair {
        source: Row::new(plan, policy, source, needs(plan, source, input, flow), None)?,
        target: Row::new(plan, policy, step, work, Some(input))?,
        input,
        flow,
        output,
        qty,
    };
    let (p, c) = (pair.source.count, pair.target.count);
    // Additional machines can create an overlap missing at the capacity minimum.
    for extra in 0..=3 {
        for a in 0..=extra {
            pair.source.count = p + a;
            pair.target.count = c + extra - a;
            if let Some(block) = pair.build(plan, policy) {
                return Some(block);
            }
        }
    }
    None
}

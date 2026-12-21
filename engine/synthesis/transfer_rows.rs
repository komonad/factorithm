//! Parallel production rows with direct contacts at a rational machine ratio.
//! Flow between uniform rows is the overlap of cumulative supply and demand.
use super::*;
use crate::inserters::{self, LONG};
mod cascade;

#[derive(Clone)]
struct Line<'a> {
    step: usize,
    side: i32,
    work: f64,
    count: usize,
    feeds: Vec<(&'a str, f64)>,
}

impl<'a> Line<'a> {
    fn new(plan: &'a Plan, policy: &Policy, step: usize, work: f64, omit: &str) -> Option<Self> {
        let op = &plan.processes[step];
        let side = data().machines[&op.machine].size;
        if !(2..=5).contains(&side)
            || op.beacons
            || op.outputs.len() != 1
            || op.inputs.keys().any(|k| data().is_fluid(k))
        {
            return None;
        }
        let count = (work * policy.margin / op.capacity(0) - EPS).ceil().max(1.) as usize;
        let feeds: Vec<_> = op
            .inputs
            .iter()
            .filter(|(k, _)| k.as_str() != omit)
            .map(|(k, &v)| (k.as_str(), v * work))
            .collect();
        if feeds.is_empty() || feeds.len() > 2 {
            return None;
        }
        let lane = policy
            .lane
            .min(data().belts[plan.belts.allowed.primary().key].speed * 240.);
        if feeds
            .iter()
            .any(|&(k, rate)| rate > lane.min(data().belt_rate(k)) + EPS)
        {
            return None;
        }
        Some(Self {
            step,
            side,
            work,
            count,
            feeds,
        })
    }

    fn install(&self, b: &mut Block, plan: &Plan, starts: &[i32], top: i32) -> Option<()> {
        let mut centers = Vec::new();
        let half = self.side / 2;
        for &x in starts {
            let p = P(x + half, top + half);
            b.cell
                .board
                .machine(&plan.processes[self.step], p, N)
                .ok()?;
            centers.push(p);
        }
        b.cell.services.push(Service {
            step: self.step,
            required: self.work,
            centers,
        });
        Some(())
    }

    fn track(&self, b: &mut Block, y: i32, width: i32) -> Option<()> {
        let left = if self.feeds.len() == 1 { 0 } else { -1 };
        for (i, &(k, rate)) in self.feeds.iter().enumerate() {
            let face = if left == 0 { E } else { [S, N][i] };
            b.inlet(k, rate, Pin::new(P(left, y), face), false);
        }
        for x in left..width {
            b.cell.board.add(TURBO, P(x, y), E, json!({})).ok()?;
            for &(k, _) in &self.feeds {
                b.cell.board.tag(P(x, y), k);
            }
        }
        b.cell.board.reserved.insert(P(width, y));
        Some(())
    }
}

struct Unit {
    top: usize,
    bottom: usize,
    repeat: usize,
    pitch: i32,
}

impl Unit {
    fn starts(&self, n: usize, side: i32) -> Vec<i32> {
        let mut starts = Vec::new();
        for j in 0..self.repeat {
            for i in 0..n {
                let num = (2 * i + 1) as i32 * self.pitch - side * n as i32;
                starts.push(j as i32 * self.pitch + (num + n as i32) / (2 * n as i32));
            }
        }
        starts
    }
}

struct Pair<'a> {
    plan: &'a Plan,
    policy: &'a Policy,
    name: &'a str,
    qty: f64,
    mid: &'a str,
    rate: f64,
    a: Line<'a>,
    z: Line<'a>,
}

impl Pair<'_> {
    fn build(&self, unit: &Unit) -> Option<Block> {
        let mut block = Block::new("transfer", self.z.step);
        let w = unit.pitch * unit.repeat as i32;
        let upper = unit.starts(unit.top, self.a.side);
        let lower = unit.starts(unit.bottom, self.z.side);
        let (m, n) = (upper.len(), lower.len());
        let y = self.a.side;
        let south = y + 1 + self.z.side;
        self.a.install(&mut block, self.plan, &upper, 0)?;
        self.z.install(&mut block, self.plan, &lower, y + 1)?;
        self.a.track(&mut block, -2, w)?;
        self.z.track(&mut block, south + 2, w)?;
        let feeds = self
            .a
            .feeds
            .iter()
            .map(|&(k, q)| (k, q / m as f64))
            .collect::<Vec<_>>();
        let names = feeds.iter().map(|t| t.0).collect::<Vec<_>>();
        let pickup = hands::pickup(&feeds, self.a.side as usize, self.policy)?;
        for (i, &x) in upper.iter().enumerate() {
            let pads = crate::weave::pads(
                &block.cell.board,
                x..x + self.a.side,
                x + self.a.side / 2,
                -1,
            );
            hands::place(&mut block.cell.board, &pads, S, &pickup, &names)?;
            // [i/m,(i+1)/m) and [j/n,(j+1)/n) in units of 1/(mn).
            for (j, &u) in lower
                .iter()
                .enumerate()
                .take(((i + 1) * n).div_ceil(m))
                .skip(i * n / m)
            {
                let width = ((i + 1) * n).min((j + 1) * m) - (i * n).max(j * m);
                let q = self.rate * width as f64 / (m * n) as f64;
                let overlap = x.max(u)..(x + self.a.side).min(u + self.z.side);
                let pads = crate::weave::pads(&block.cell.board, overlap, x + self.a.side / 2, y);
                hands::transfer(
                    &mut block.cell.board,
                    &pads,
                    S,
                    self.mid,
                    q,
                    self.policy,
                    None,
                )?;
            }
        }
        let load = self.z.feeds.iter().map(|t| t.1).sum::<f64>() / n as f64;
        let stack = self.z.feeds.iter().map(|t| data().stack(t.0)).min()?;
        let overhead = if self.z.feeds.len() == 2 { 0.70 } else { 1. };
        if !inserters::long_feed(load * self.policy.margin / overhead, stack) {
            return None;
        }
        let mut drops = Vec::new();
        for &x in &lower {
            let p = P(x, south);
            block.cell.board.add(LONG, p, S, json!({})).ok()?;
            for &(k, _) in &self.z.feeds {
                block.cell.board.tag(p, k);
            }
            let pads = crate::weave::pads(
                &block.cell.board,
                x + 1..x + self.z.side,
                x + self.z.side / 2,
                south,
            );
            let count = hands::transfer(
                &mut block.cell.board,
                &pads,
                S,
                self.name,
                self.qty / n as f64,
                self.policy,
                Some(self.plan),
            )?;
            drops.extend(pads[..count].iter().map(|p| p.0));
        }
        let end = crate::weave::collect(&mut block.cell.board, south + 1, self.name, drops).ok()?;
        block.outlet(self.name, self.qty, Pin::new(end, E));
        block.details = json!({"item":self.name,"rate":self.qty,"transfer":self.mid,"ratio":[unit.top,unit.bottom],"repeat":unit.repeat});
        block.finish().ok()
    }

    fn select(&self) -> Option<Block> {
        let mut proposals = Vec::new();
        for top in 1usize..=4 {
            for bottom in 1usize..=4 {
                let repeat = self
                    .a
                    .count
                    .div_ceil(top)
                    .max(self.z.count.div_ceil(bottom));
                let count = (top + bottom) * repeat;
                let pitch = (top as i32 * self.a.side).max(bottom as i32 * self.z.side);
                if count > self.a.count + self.z.count + 2 || pitch * repeat as i32 > 80 {
                    continue;
                }
                let score = count * 4 + pitch as usize * repeat;
                proposals.push((
                    score,
                    Unit {
                        top,
                        bottom,
                        repeat,
                        pitch,
                    },
                ));
            }
        }
        proposals.sort_by_key(|t| t.0);
        proposals.iter().find_map(|(_, u)| self.build(u))
    }
}

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    name: &str,
    qty: f64,
) -> Option<Block> {
    if !policy.direct
        || policy.objective != "cost"
        || plan.belts.input.stacked
        || inserters::allowed(STACK)
        || !inserters::allowed(LONG)
        || data().is_fluid(name)
        || qty > data().belt_rate(name) * 0.5 + EPS
    {
        return None;
    }
    if policy.contact.is_none() {
        if let Some(b) = cascade::select(plan, policy, step, name, qty) {
            return Some(b);
        }
    }
    let work = needs(plan, step, name, qty);
    let op = &plan.processes[step];
    let mut possible = op
        .inputs
        .iter()
        .filter(|(k, a)| {
            **a * work >= 2. * qty - EPS
                && !data().is_fluid(k)
                && policy
                    .contact
                    .as_deref()
                    .is_none_or(|target| target == k.as_str())
        })
        .collect::<Vec<_>>();
    possible.sort_by(|a, b| b.1.total_cmp(a.1));
    possible.into_iter().find_map(|(mid, &amount)| {
        let source = provider(plan, mid)?;
        let rate = amount * work;
        let a = Line::new(plan, policy, source, needs(plan, source, mid, rate), "")?;
        let z = Line::new(plan, policy, step, work, mid)?;
        if a.count < 2 || z.count < 2 {
            return None;
        }
        Pair {
            plan,
            policy,
            name,
            qty,
            mid,
            rate,
            a,
            z,
        }
        .select()
    })
}

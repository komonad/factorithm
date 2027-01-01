//! Parallel production rows with direct contacts at a rational machine ratio.
//! Flow between uniform rows is the overlap of cumulative supply and demand.
use super::*;
use crate::inserters::{self, LONG};
mod cascade;
mod facing;
mod header;
mod interleaved;
mod local;
pub(super) use facing::select as facing_rows;
mod paths;
pub(super) use paths::series;
mod side;
#[cfg(test)]
mod tests;
mod wet;
mod opposed;

fn long_transfers(policy: &Policy, item: &str, per_machine: f64) -> usize {
    let capacity = inserters::hand_capacity(LONG);
    let service = inserters::throughput(LONG, "direct") * data().stack(item).min(capacity) as f64
        / capacity as f64;
    ((per_machine * policy.margin / (service * policy.hand_use) - EPS).ceil() as usize).max(1)
}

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
        if feeds.is_empty() || feeds.len() > 3 {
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

    fn inlet(
        &self,
        block: &mut Block,
        width: i32,
        count: usize,
        policy: &Policy,
        starts: &[i32],
    ) -> Option<()> {
        let slots = self.side as usize;
        let mut choices = Vec::new();
        for mask in 1..1usize << self.feeds.len() {
            let (near, far): (Vec<_>, Vec<_>) = self
                .feeds
                .iter()
                .copied()
                .enumerate()
                .partition(|(i, _)| mask & (1 << i) != 0);
            if near.len() > 2 || far.len() > 2 || far.len() == 2 && near.len() == 2 {
                continue;
            }
            let near = near.into_iter().map(|(_, p)| p).collect::<Vec<_>>();
            let far = far.into_iter().map(|(_, p)| p).collect::<Vec<_>>();
            let loads = near
                .iter()
                .map(|&(k, q)| (k, q / count as f64))
                .collect::<Vec<_>>();
            let Some(group) = hands::pickup(&loads, slots - usize::from(!far.is_empty()), policy)
            else {
                continue;
            };
            let far_rate = far.iter().map(|(_, q)| q).sum::<f64>() / count as f64;
            if let Some(stack) = far.iter().map(|(k, _)| data().stack(k)).min() {
                let allowance = policy.hand_use * if far.len() > 1 { 0.7 } else { 1. };
                if !inserters::long_feed(far_rate * policy.margin / allowance, stack) {
                    continue;
                }
            }
            let score = (
                !far.is_empty(),
                group.hands.len(),
                near.len() > 1
                    && near
                        .iter()
                        .any(|&(k, q)| q * 2. > data().belt_rate(k) + EPS),
                (far_rate * 10000.).round() as usize,
            );
            choices.push((score, near, far, group))
        }
        let (_, near, far, group) = choices.into_iter().min_by_key(|t| t.0)?;
        let near_names = near.iter().map(|&(k, _)| k).collect::<Vec<_>>();
        for &x in starts {
            let y = -1;
            let xs = x..x + self.side;
            let pads = crate::weave::pads(&block.cell.board, xs.clone(), x + self.side / 2, y);
            hands::place(&mut block.cell.board, &pads, S, &group, &near_names)?;
            if !far.is_empty() {
                let p = *crate::weave::pads(&block.cell.board, xs, x + self.side / 2, y).first()?;
                block.cell.board.add(LONG, p, N, json!({})).ok()?;
                for &(k, _) in &far {
                    block.cell.board.tag(p, k);
                }
            }
        }
        for (i, feeds) in [near, far].into_iter().enumerate() {
            if feeds.is_empty() {
                continue;
            }
            let y = -2 - i as i32;
            let left = if feeds.len() == 1 { 0 } else { -2 };
            for (j, &(k, rate)) in feeds.iter().enumerate() {
                let face = if feeds.len() == 1 { E } else { [S, N][j] };
                block.inlet(k, rate, Pin::new(P(left, y), face), false);
            }
            for x in left..width {
                let p = P(x, y);
                block.cell.board.belt(p, E).ok()?;
                for &(k, _) in &feeds {
                    block.cell.board.tag(p, k);
                }
            }
            block.cell.board.reserved.insert(P(width, y));
        }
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
    // Consecutive machines are disjoint. Intersecting rate intervals
    // require at least one common tile on the two facing edges.
    fn positions(&self, upper: i32, lower: i32) -> Option<(Vec<i32>, Vec<i32>)> {
        let (m, n) = (self.top, self.bottom);
        let mut edges = Vec::new();
        for (first, len, side) in [(0, m, upper), (m, n, lower)] {
            for i in first + 1..first + len {
                edges.push((i - 1, i, side));
            }
        }
        for i in 0..m {
            for j in i * n / m..((i + 1) * n).div_ceil(m) {
                edges.push((i, m + j, 1 - lower));
                edges.push((m + j, i, 1 - upper));
            }
        }
        let mut min = vec![0; m + n];
        let mut max = (0..m + n)
            .map(|i| self.pitch - if i < m { upper } else { lower })
            .collect::<Vec<_>>();
        for _ in 0..m + n {
            let mut changed = false;
            for &(a, b, d) in &edges {
                if min[a] + d > max[b] {
                    return None;
                }
                if min[b] < min[a] + d {
                    min[b] = min[a] + d;
                    changed = true;
                }
                if max[a] > max[b] - d {
                    max[a] = max[b] - d;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let positions = |first: usize, len: usize| {
            let mut values = Vec::new();
            for unit in 0..self.repeat {
                for i in first..first + len {
                    values.push((min[i] + max[i] + 1) / 2 + unit as i32 * self.pitch);
                }
            }
            values
        };
        Some((positions(0, m), positions(m, n)))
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
        let (upper, lower) = unit.positions(self.a.side, self.z.side)?;
        let (m, n) = (upper.len(), lower.len());
        let y = self.a.side;
        let south = y + 1 + self.z.side;
        self.a.install(&mut block, self.plan, &upper, 0)?;
        self.z.install(&mut block, self.plan, &lower, y + 1)?;
        if local::supply(
            &mut block,
            self.plan,
            self.policy,
            &self.a,
            &upper,
            south + 3,
        )
        .is_none()
        {
            self.a.inlet(&mut block, w, m, self.policy, &upper)?;
        }
        self.z.track(&mut block, south + 2, w)?;
        for (i, &x) in upper.iter().enumerate() {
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
        if self.plan.outputs_s.contains_key(self.name) && self.policy.variant % 5 != 3 {
            if let Some(b) = side::select(self) {
                return Some(b);
            }
        }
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
                let required = self.a.count + self.z.count;
                if count > required + 2.max(required.div_ceil(6))
                    || pitch * repeat as i32 > 80
                    || (top == 1 && bottom > 2)
                    || (bottom == 1 && top > 2)
                {
                    continue;
                }
                // Balanced cycle capacities avoid wasting the last stations
                // on one face when the other face reaches saturation.
                let a = self.a.work / self.plan.processes[self.a.step].capacity(0);
                let z = self.z.work / self.plan.processes[self.z.step].capacity(0);
                let idle = ((top as f64 - bottom as f64 * a / z).abs() * repeat as f64 * 3.).round()
                    as usize;
                let score = count * 4 + pitch as usize * repeat + idle;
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
    let ordinary = standard(plan, policy, step, name, qty).or_else(|| {
        let feed = policy.contact.as_deref()?;
        coupled::select(plan, policy, step, name, qty, feed)
            .or_else(|| contact::adjacent(plan, policy, step, name, qty, feed))
    });
    if !(policy.facing_suppliers || policy.contact.is_some()) {
        return ordinary;
    }
    let Some(pair) = opposed::select(plan, policy, step, name, qty) else {
        return ordinary;
    };
    let Some(mut parent) = ordinary else {
        return Some(pair);
    };
    // Equal incident flows let the joint placer compare the two contact
    // arrangements without reconnecting the supply graph. With different
    // port budgets the graph must be rebuilt for the other alternative.
    if parent.full == pair.full {
        let slot = (forms::ASSEMBLY..forms::TERMINALS).find(|id| !parent.forms.contains_key(id));
        if slot.is_some_and(|id| parent.offer(id, pair.cell.clone())) {
            return Some(parent);
        }
    }
    Some(if policy.variant.is_multiple_of(2) { parent } else { pair })
}

fn standard(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    name: &str,
    qty: f64,
) -> Option<Block> {
    if !policy.direct
        || (policy.objective != "cost" && (policy.towers > 0 || policy.variant % 5 == 4))
        || plan.belts.input.stacked
        || inserters::allowed(STACK)
        || !inserters::allowed(LONG)
        || data().is_fluid(name)
        || qty > data().belt_rate(name) * 0.5 + EPS
    {
        return None;
    }
    if policy.contact.is_none() {
        if plan.outputs_s.contains_key(name) {
            if let Some(b) = paths::select(plan, policy, step, name, qty) {
                return Some(b);
            }
        }
        if policy.dense {
            if let Some(b) = wet::select(plan, policy, step, name, qty) {
                return Some(b);
            }
        }
        if let Some(b) = cascade::select(plan, policy, step, name, qty) {
            return Some(b);
        }
        if let Some(b) = header::select(plan, policy, step, name, qty) {
            return Some(b);
        }
        if let Some(b) = interleaved::select(plan, policy, step, name, qty) {
            return Some(b);
        }
        if let Some(b) = local::select(plan, policy, step, name, qty) {
            return Some(b);
        }
    }
    let work = needs(plan, step, name, qty);
    let op = &plan.processes[step];
    let mut possible = op
        .inputs
        .iter()
        .filter(|(k, _)| {
            !data().is_fluid(k)
                && policy
                    .contact
                    .as_deref()
                    .is_none_or(|target| target == k.as_str())
        })
        .collect::<Vec<_>>();
    let span = |k: &str, q: f64| {
        let Some(step) = provider(plan, k) else {
            return f64::INFINITY;
        };
        let source = &plan.processes[step];
        let count = |work: f64, speed: f64| (policy.margin * work / speed - EPS).ceil();
        let a = count(needs(plan, step, k, q * work), source.capacity(0))
            * data().machines[&source.machine].size as f64;
        let z = count(work, op.capacity(0)) * data().machines[&op.machine].size as f64;
        (a - z).abs()
    };
    possible.sort_by(|(a, q), (b, r)| {
        span(a, **q)
            .total_cmp(&span(b, **r))
            .then_with(|| r.total_cmp(q))
    });
    possible.into_iter().find_map(|(mid, &amount)| {
        let source = provider(plan, mid)?;
        let rate = amount * work;
        let a = Line::new(plan, policy, source, needs(plan, source, mid, rate), "")?;
        let z = Line::new(plan, policy, step, work, mid)?;
        let local = z.count == 1 && a.count == 2 && a.feeds.len() == 1 && z.feeds.len() == 1;
        if (!local && (a.count < 2 || z.count < 2)) || z.feeds.len() > 2 {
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

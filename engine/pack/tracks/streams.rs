//! Two output rows share a raw feed. Each connected component of the middle
//! row uses only direct transfers internally. Its two products can travel in
//! opposite directions, with a separate prefix capacity test on each belt.
use super::*;
use crate::cell::Service;
use crate::fabric::lanes::collector::{Filter, Shared};
use crate::inserters::{self, LONG};
use crate::plan::Process;
use std::collections::BTreeMap;

const HEIGHT: i32 = 21;
// The inlet column precedes one underground mouth and the crossing shaft.
const HEAD: i32 = 2;
const LIMIT: usize = 6;

type Chain = Vec<(usize, f64)>;

struct Network<'a> {
    plan: &'a Plan,
    makers: BTreeMap<&'a str, usize>,
    raw: [&'a str; 2],
    upper: usize,
    lower: usize,
    fringe: usize,
    roots: [usize; 2],
    quantity: [f64; 2],
    count: [i32; 3],
}

fn product(op: &Process) -> &str {
    op.outputs.keys().next().unwrap()
}
fn rate(op: &Process, runs: f64) -> f64 {
    op.outputs[product(op)] * runs
}

impl<'a> Network<'a> {
    fn read(job: &Job, plan: &'a Plan) -> Option<Self> {
        if plan.surface != "nauvis"
            || plan.inputs_s.len() != 2
            || plan.outputs_s.len() != 2
            || !plan.recycle_s.is_empty()
            || !plan.fluid_void_s.is_empty()
            || plan.belts.input.stacked
            || plan.belts.output.stacked
            || !inserters::allowed(LONG)
            || job.design.get("direct").is_some_and(|v| v == false)
            || job.max_interface.is_some_and(|n| n < HEIGHT - 2)
        {
            return None;
        }
        let ops = &plan.processes;
        let mut makers = BTreeMap::new();
        for (i, op) in ops.iter().enumerate() {
            if op.beacons
                || op.outputs.len() != 1
                || data().machines[&op.machine].size != 3
                || op.inputs.keys().any(|k| data().is_fluid(k))
                || data().is_fluid(product(op))
                || op
                    .inputs
                    .keys()
                    .filter(|k| plan.inputs_s.contains_key(*k))
                    .count()
                    > 1
                || plan.inputs_s.contains_key(product(op))
                || makers.insert(product(op), i).is_some()
            {
                return None;
            }
        }
        let mut goals = plan
            .outputs_s
            .keys()
            .map(|k| makers.get(k.as_str()).copied());
        let mut upper = goals.next()??;
        let mut lower = goals.next()??;
        let common = |i: usize| {
            ops[i]
                .inputs
                .keys()
                .find(|&k| plan.inputs_s.contains_key(k))
        };
        if common(upper).is_none() {
            std::mem::swap(&mut upper, &mut lower)
        }
        let shared = common(upper)?;
        let single = plan.inputs_s.keys().find(|&k| k != shared)?;
        if common(lower).is_some() || ops[upper].inputs.len() != 2 || ops[lower].inputs.len() != 2 {
            return None;
        }
        let fringe = *makers.get(ops[upper].inputs.keys().find(|&k| k != shared)?.as_str())?;
        let first = &ops[fringe];
        if first.inputs.len() != 1 || !first.inputs.contains_key(single) {
            return None;
        }
        let start = ops[upper].inputs[product(first)] * ops[upper].runs_s;
        let front = start / first.outputs[product(first)];
        let separate = front * first.inputs[single];
        let inlet = |k: &str| plan.belts.input.rate(data(), k);
        if separate > inlet(single) + EPS
            || plan.inputs_s[single] - separate > inlet(single) + EPS
            || plan.inputs_s[shared] > inlet(shared) * 0.5 + EPS
            || start > data().belt_rate(product(first)) * 0.5 + EPS
            || plan
                .outputs_s
                .iter()
                .any(|(k, &q)| q > plan.belts.output.rate(data(), k) * 0.5 + EPS)
            || (job.constraints.get("minimum_input_belts") == Some(&json!(true))
                && plan.inputs_s[single] <= inlet(single) + EPS)
        {
            return None;
        }
        let mut feeders = ops[lower]
            .inputs
            .keys()
            .map(|k| makers.get(k.as_str()).copied());
        let roots = [feeders.next()??, feeders.next()??];
        let quantity = roots.map(|i| ops[lower].inputs[product(&ops[i])] * ops[lower].runs_s);
        for (&i, q) in roots.iter().zip(quantity) {
            if q > data().belt_rate(product(&ops[i])) * 0.5 + EPS {
                return None;
            }
        }
        let units = |idx: usize, q: f64| ((q / ops[idx].capacity(0) - EPS).ceil() as i32).max(1);
        let mut count = [
            units(fringe, front),
            units(upper, ops[upper].runs_s),
            units(lower, ops[lower].runs_s),
        ];
        let front_hands = (count[0]..=128).find(|&n| {
            arm(separate / n as f64, "feed", false, false).is_some()
                && arm(start / n as f64, "extract", false, false).is_some()
        })?;
        count[0] = front_hands;
        if count.iter().any(|&v| v > 128) {
            return None;
        }
        Some(Self {
            plan,
            makers,
            raw: [shared, single],
            upper,
            lower,
            fringe,
            roots,
            quantity,
            count,
        })
    }

    fn demand(
        &self,
        i: usize,
        q: f64,
        runs: &mut BTreeMap<usize, f64>,
        path: &mut Vec<usize>,
    ) -> Option<()> {
        // Each root's entire output goes onto one belt. A root inside
        // another root's chain would also require a direct output split.
        if path.len() >= 8 || path.contains(&i) || (!path.is_empty() && self.roots.contains(&i)) {
            return None;
        }
        let op = &self.plan.processes[i];
        let work = q / op.outputs[product(op)];
        let load = runs.entry(i).or_default();
        *load += work;
        if *load > op.capacity(0) + EPS {
            return None;
        }
        path.push(i);
        for (k, &n) in &op.inputs {
            if !self.plan.inputs_s.contains_key(k) {
                self.demand(*self.makers.get(k.as_str())?, n * work, runs, path)?;
            }
        }
        path.pop();
        Some(())
    }

    // A common ancestor can service both roots if their combined work fits
    // and the undirected contact graph is a single path.
    fn chain(&self, n: [usize; 2]) -> Option<Chain> {
        let mut runs = BTreeMap::new();
        for (t, &copies) in n.iter().enumerate() {
            if copies > 0 {
                self.demand(
                    self.roots[t],
                    self.quantity[t] / copies as f64,
                    &mut runs,
                    &mut vec![],
                )?
            }
        }
        let ops = &self.plan.processes;
        let mut adj = BTreeMap::<usize, Vec<usize>>::new();
        for &i in runs.keys() {
            adj.entry(i).or_default();
            for k in ops[i].inputs.keys() {
                if let Some(&j) = self.makers.get(k.as_str()) {
                    adj.entry(i).or_default().push(j);
                    adj.entry(j).or_default().push(i);
                }
            }
        }
        if adj.values().any(|a| a.len() > 2) {
            return None;
        }
        let mut i = *adj.iter().find(|(_, a)| a.len() < 2)?.0;
        let mut result = vec![];
        while let Some(q) = runs.remove(&i) {
            result.push((i, q));
            let Some(&next) = adj[&i].iter().find(|j| runs.contains_key(j)) else {
                break;
            };
            i = next;
        }
        runs.is_empty().then_some(result)
    }
}

#[derive(Clone, Debug)]
struct Pattern {
    stations: Vec<(i32, usize, f64, i32)>,
    width: i32,
    start: i32,
    directions: [u8; 2],
    shifts: [i32; 2],
    reach: [i32; 2],
}

/// Compute an interval for the first consumer. Before source j comes
/// online, at most floor(j * sinks / sources) receivers can be supplied.
fn feasible(taps: &[i32], d: u8, count: i32, arm: i32) -> i32 {
    let end = taps.len() as i32;
    let mut bound = if d == E { i32::MIN } else { i32::MAX };
    for j in 0..end {
        let prefix = j * count / end;
        if d == E {
            bound = bound.max(taps[j as usize] - 1 - (2 + arm + 3 * prefix));
        } else {
            bound =
                bound.min(taps[(end - 1 - j) as usize] + 1 - (2 + arm + 3 * (count - 1 - prefix)));
        }
    }
    bound
}

type Score = (i32, usize, i32, i32, i32);
struct Sweep<'b, 'a> {
    net: &'b Network<'a>,
    best: Option<(Score, Pattern)>,
}

impl Sweep<'_, '_> {
    fn order(
        &mut self,
        groups: &[Chain; 3],
        counts: &mut [usize; 3],
        line: &mut Vec<(usize, bool)>,
    ) {
        if counts == &[0; 3] {
            self.positions(groups, line);
            return;
        }
        for i in 0..3 {
            if counts[i] == 0 {
                continue;
            }
            counts[i] -= 1;
            for flip in [false, true] {
                if flip && groups[i].len() == 1 {
                    continue;
                }
                line.push((i, flip));
                self.order(groups, counts, line);
                line.pop();
            }
            counts[i] += 1;
        }
    }

    fn positions(&mut self, groups: &[Chain; 3], line: &[(usize, bool)]) {
        let net = self.net;
        let [front, upper, n] = net.count;
        let base = HEAD + 3 * (front + upper);
        let mut layout = vec![];
        let mut start = 2;
        let (idx, flip) = line[0];
        let branch = &groups[idx];
        let (step, runs) = branch[if flip { branch.len() - 1 } else { 0 }];
        if let Some(q) = net.plan.processes[step].inputs.get(net.raw[1]) {
            if arm(runs * q, "feed", false, false).is_none() {
                // The inlet shaft uses both columns before the first tap.
                start = HEAD + 1;
            }
        }
        for (j, &(id, flip)) in line.iter().enumerate() {
            let group = &groups[id];
            for k in 0..group.len() {
                let (i, q) = group[if flip { group.len() - 1 - k } else { k }];
                layout.push((start, i, q, j as i32));
                start += 4;
            }
            start -= 1;
        }
        let span = start - 2;
        let spaces = (line.len() as i32 - 1).max(1);
        let max = self
            .best
            .as_ref()
            .map_or(base.max(3 * n) + 12, |(score, _)| score.0);
        if span > max {
            return;
        }
        let mut taps = [Vec::new(), Vec::new()];
        for padding in 0..=(max - span).min(16) {
            for row in &mut taps {
                row.clear()
            }
            let x = |p: i32, j: i32| p + (padding * j + spaces / 2) / spaces;
            let mut last = [0; 2];
            let mut ok = true;
            for &(p, i, _, j) in &layout {
                let p = x(p, j);
                for (t, &root) in net.roots.iter().enumerate() {
                    if root == i {
                        taps[t].push(p)
                    }
                }
                for (t, &raw) in net.raw.iter().enumerate() {
                    if net.plan.processes[i].inputs.contains_key(raw) {
                        let min = if t == 0 { HEAD + 4 } else { 2 };
                        if p < min {
                            ok = false
                        }
                        last[t] = p;
                    }
                }
            }
            if !ok || taps.iter().any(Vec::is_empty) || last[1] < 3 {
                continue;
            }
            for directions in [[E, W], [W, E], [E, E], [W, W]] {
                for shifts in [[1, -1], [-1, 1]] {
                    let mut lo = 0;
                    let mut hi = 12;
                    for k in 0..2 {
                        let bound = feasible(&taps[k], directions[k], n, shifts[k]);
                        if directions[k] == E {
                            lo = lo.max(bound)
                        } else {
                            hi = hi.min(bound)
                        }
                    }
                    if lo > hi {
                        continue;
                    }
                    let width = base.max(span + padding).max(lo + 3 * n);
                    if width > max {
                        continue;
                    }
                    let reach = [0, 1].map(|k| {
                        if directions[k] == E {
                            taps[k][0] - 1
                        } else {
                            *taps[k].last().unwrap() + 1
                        }
                    });
                    let len = [0, 1]
                        .into_iter()
                        .map(|k| {
                            let end = lo
                                + 2
                                + shifts[k]
                                + if directions[k] == E { 3 * (n - 1) } else { 0 };
                            (reach[k] - end).abs() + 1
                        })
                        .sum::<i32>();
                    let score = (
                        width,
                        layout.len(),
                        len + last[1] + last[0].max(base - 1) - lo,
                        (padding + spaces - 1) / spaces,
                        padding,
                    );
                    if self.best.as_ref().is_some_and(|(s, _)| *s <= score) {
                        continue;
                    }
                    let stations = layout
                        .iter()
                        .map(|&(p, i, q, j)| (x(p, j), i, q, j))
                        .collect();
                    self.best = Some((
                        score,
                        Pattern {
                            stations,
                            width,
                            start: lo,
                            directions,
                            shifts,
                            reach,
                        },
                    ));
                }
            }
        }
    }

    fn resolve(mut self) -> Option<Pattern> {
        let net = self.net;
        let mut branches: [Vec<Option<Chain>>; 2] = Default::default();
        for (i, branch) in branches.iter_mut().enumerate() {
            for copies in 1..=LIMIT {
                let mut n = [0, 0];
                n[i] = copies;
                branch.push(net.chain(n));
            }
        }
        let [a, b] = branches;
        for (i, left) in a.iter().enumerate() {
            let Some(left) = left else { continue };
            for (j, right) in b.iter().enumerate() {
                let Some(right) = right else { continue };
                let n = [i + 1, j + 1];
                if !(0..2).any(|near| {
                    (0..2).all(|k| {
                        arm(net.quantity[k] / n[k] as f64, "extract", k != near, false).is_some()
                    })
                }) {
                    continue;
                }
                let shared = net.chain(n);
                let max_shared = if shared.is_some() { n[0].min(n[1]) } else { 0 };
                let groups = [left.clone(), right.clone(), shared.unwrap_or_default()];
                for m in 0..=max_shared {
                    let mut counts = [n[0] - m, n[1] - m, m];
                    if counts.iter().sum::<usize>() > LIMIT {
                        continue;
                    }
                    let middle = groups
                        .iter()
                        .zip(counts)
                        .map(|(g, c)| g.len() * c)
                        .sum::<usize>();
                    let span = 4 * middle - counts.iter().sum::<usize>();
                    if self.best.as_ref().is_some_and(|(s, _)| span > s.0 as usize) {
                        continue;
                    }
                    self.order(&groups, &mut counts, &mut vec![]);
                }
            }
        }
        self.best.map(|(_, p)| p)
    }
}
fn arm(q: f64, mode: &str, long: bool, mixed: bool) -> Option<&'static str> {
    let rates = &["inserter", "fast-inserter"];
    let allowed = if long {
        std::slice::from_ref(&LONG)
    } else {
        rates.as_slice()
    };
    allowed.iter().copied().find(|&a| {
        if !inserters::allowed(a) {
            return false;
        }
        let batch = inserters::hand_capacity(a);
        let time = if mode == "feed" && mixed {
            // Each item causes its own swing.
            q / inserters::throughput(a, "feed-mixed") * batch as f64
        } else {
            q / inserters::throughput(a, mode)
        };
        time <= 0.9
    })
}

fn hand(b: &mut Board, p: P, d: u8, cargo: &[&str], q: f64, mode: &str, long: bool) -> Option<()> {
    let name = arm(q, mode, long, cargo.len() > 1)?;
    b.add(name, p, d, json!({})).ok()?;
    for k in cargo {
        b.tag(p, k)
    }
    Some(())
}

fn contact(b: &mut Board, p: P, d: u8, item: &str, q: f64, long: bool) -> Option<()> {
    let direct = d % 2 == 1;
    let mode = if direct { "direct" } else { "feed" };
    let count = if arm(q, mode, long, false).is_some() {
        1
    } else {
        2
    };
    for j in 0..count {
        let pos = if direct {
            P(p.0, p.1 - j)
        } else {
            P(p.0 - j, p.1)
        };
        if !direct && pos.0 < if long { HEAD + 3 } else { HEAD } {
            return None;
        }
        hand(b, pos, d, &[item], q / f64::from(count), mode, long)?;
    }
    Some(())
}

fn line(b: &mut Board, y: i32, a: i32, z: i32, cargo: &[&str]) -> Option<()> {
    for x in a.min(z)..=a.max(z) {
        let p = P(x, y);
        b.belt(p, if z < a { W } else { E }).ok()?;
        for k in cargo {
            b.tag(p, k)
        }
    }
    Some(())
}

impl Network<'_> {
    fn render(&self, s: &Pattern, near: usize, filter: Option<Filter>, inset:i32) -> Option<(Cell, Draft)> {
        let ops = &self.plan.processes;
        let mut b = Board::default();
        let mut services = Vec::new();
        let mut machine = |b: &mut Board, p: P, i: usize, q: f64| -> Option<()> {
            b.machine(&ops[i], p, N).ok()?;
            services.push(Service {
                step: i,
                required: q,
                centers: vec![p],
            });
            Some(())
        };
        let [shared, single] = self.raw;
        let [first, upper, bottom] = self.count;
        let top = &ops[self.upper];
        let low = &ops[self.lower];
        let pre = &ops[self.fringe];
        let k = product(pre);
        let front = top.inputs[k] * top.runs_s / first as f64;
        let top_width = HEAD + 3 * (first + upper);
        let mut upper_depth = s.width;
        let mut return_lane = None;
        let mut shifted;
        let mut s = s;
        if let Some(method) = filter {
            let t = s.directions.iter().position(|&d| d == E)?;
            if s.directions[t ^ 1] != W {
                return None;
            }
            let ingredient = product(&ops[self.roots[t]]);
            let share = Shared::new(
                E,
                (ingredient, S, self.quantity[t]),
                (product(low), N, rate(low, low.runs_s)),
            )?;
            upper_depth += 2-inset;
            if inset>0 && method!=Filter::Splitter {return None;}
            if method == Filter::Entrance {
                // Move the complete last chain so its westbound feed crosses
                // the outlet. Moving an upstream tap farther east is safe.
                if t != near {
                    return None;
                }
                let &(x, root, _, group) = s.stations.last()?;
                if self.roots[t ^ 1] != root {
                    return None;
                }
                shifted = s.clone();
                for st in shifted
                    .stations
                    .iter_mut()
                    .rev()
                    .take_while(|st| st.3 == group)
                {
                    if st.1 == self.roots[t] {
                        return None;
                    }
                    st.0 += upper_depth - 1 - x;
                }
                shifted.reach[t ^ 1] = upper_depth;
                s = &shifted;
            }
            return_lane = Some((t, share, method));
        }
        let size = P(upper_depth + 2, HEIGHT - 2 * i32::from(filter.is_some()));
        // The first bank ends one tile before the upper product starts.
        // Its adjacent inlet serves the middle row through the vertical shaft.
        for (y, item) in [(0, single), (1, single), (5, shared)] {
            b.port(P(0, y), item, false).ok()?;
        }
        line(&mut b, 0, 1, HEAD + 3 * first - 1, &[single])?;
        line(&mut b, 1, 1, HEAD - 1, &[single])?;
        for y in 1..7 {
            let p = P(HEAD, y);
            b.belt(p, S).ok()?;
            b.tag(p, single);
        }
        // The first discharge owns the far lane. The shared raw material
        // crosses underneath that arm and side-loads the other lane.

        b.underground(P(HEAD-1, 5), P(HEAD+2, 5), E, 1).ok()?;
        b.belt(P(HEAD+3, 5), S).ok()?;
        for x in [HEAD-1, HEAD+2, HEAD+3] {
            b.tag(P(x, 5), shared)
        }
        line(&mut b, 6, HEAD+1, HEAD+2, &[k])?;
        for j in 0..first {
            let x = HEAD + 2 + 3 * j;
            let runs = front / pre.outputs[k];
            machine(&mut b, P(x, 3), self.fringe, runs)?;
            hand(
                &mut b,
                P(x, 1),
                N,
                &[single],
                runs * pre.inputs[single],
                "feed",
                false,
            )?;
            hand(
                &mut b,
                P(x - i32::from(j == 0), 5),
                N,
                &[k],
                front,
                "extract",
                false,
            )?;
        }
        for j in 0..upper {
            let x = HEAD + 3 * first + 2 + 3 * j;
            let q = top.runs_s / upper as f64;
            machine(&mut b, P(x, 3), self.upper, q)?;
            hand(
                &mut b,
                P(x, 5),
                S,
                &[k, shared],
                q * (top.inputs[k] + top.inputs[shared]),
                "feed",
                false,
            )?;
            hand(
                &mut b,
                P(x, 1),
                S,
                &[product(top)],
                rate(top, q),
                "extract",
                false,
            )?;
        }
        let mut last = [top_width - 1, 0];
        for (j, &(x, i, runs, chain)) in s.stations.iter().enumerate() {
            let op = &ops[i];
            machine(&mut b, P(x, 10), i, runs)?;
            for (t, &raw) in self.raw.iter().enumerate() {
                let Some(part) = op.inputs.get(raw) else {
                    continue;
                };
                let tap = x.max(HEAD);
                last[t] = last[t].max(tap);
                contact(&mut b, P(tap, 8), N, raw, runs * part, t == 0)?;
            }
            if j > 0 {
                let (prev, left, other, previous_chain) = s.stations[j - 1];
                if chain == previous_chain {
                    debug_assert_eq!(x - prev, 4);
                    let source = product(&ops[left]);
                    let here = product(op);
                    if let Some(&n) = op.inputs.get(source) {
                        contact(&mut b, P(x - 2, 10), W, source, runs * n, false)?;
                    } else if let Some(&n) = ops[left].inputs.get(here) {
                        contact(&mut b, P(x - 2, 10), E, here, other * n, false)?;
                    }
                }
            }
            if let Some(t) = self.roots.iter().position(|&r| r == i) {
                let shift = if s.directions[t] == E { -1 } else { 1 };
                hand(
                    &mut b,
                    P(x + shift, 12),
                    N,
                    &[product(op)],
                    rate(op, runs),
                    "extract",
                    t != near,
                )?;
            }
        }
        line(&mut b, 6, HEAD+3, last[0], &[k, shared])?;
        line(&mut b, 7, HEAD, last[1], &[single])?;
        let end_of_mix=upper_depth-2;
        let center=s.start+2+3*(bottom-1);
        // The filter can be located under the last intake. The blocked
        // splitter half carries the ingredient and the other half releases
        // product. Enumerate all assignments of the three contact pads.
        let tail=if inset>0 {
            let (east,_,_)=return_lane?;
            let west=east^1;
            let split=end_of_mix+1;
            let mut assignment=None;
            for out in [center,center+1,center-1] {
                for a in [center-1,center,center+1] {
                    if a==out {continue;}
                    let z=3*center-a-out;
                    if a<s.reach[east] || z>s.reach[west] || out==split || a>split
                        || (east!=near && (split<=center+1 || a==split))
                        || (east==near && z>=split) || out>upper_depth {continue;}
                    let mut feed=[0;2];
                    feed[east]=a;
                    feed[west]=z;
                    assignment=Some((feed,out));
                    break;
                }
                if assignment.is_some(){break;}
            }
            Some(assignment?)
        }else{None};
        for (t, &i) in self.roots.iter().enumerate() {
            let item = product(&ops[i]);
            let active = s.start + 2 + s.shifts[t];
            let end = active
                + if s.directions[t] == E {
                    3 * (bottom - 1)
                } else {
                    0
                };
            let y = 13 + i32::from(t != near);
            if return_lane.is_some_and(|(east, _, _)| east == t) {
                let first_drop = s.start + 2;
                line(&mut b, y, s.reach[t].min(first_drop), end_of_mix, &[item])?;
                for x in first_drop..=end_of_mix {
                    b.tag(P(x, y), product(low));
                }
            } else {
                line(&mut b, y, s.reach[t], end, &[item])?;
            }
            for j in 0..bottom {
                let at=if j+1==bottom {tail.map(|a|a.0[t])}else{None}
                    .unwrap_or(active+3*j);
                let far=t==near && !(tail.is_some() && at==end_of_mix+1);
                hand(
                    &mut b,
                    P(at, 15),
                    N,
                    &[item],
                    self.quantity[t] / bottom as f64,
                    "feed",
                    far,
                )?;
            }
        }
        for j in 0..bottom {
            let x = s.start + 2 + 3 * j;
            let q = low.runs_s / bottom as f64;
            machine(&mut b, P(x, 17), self.lower, q)?;
            let (y, d, long) = return_lane.map_or((19, N, false), |(t, _, _)| (15, S, t == near));
            hand(
                &mut b,
                P(if j+1==bottom {tail.map_or(x,|v|v.1)}else{x}, y),
                d,
                &[product(low)],
                rate(low, q),
                "extract",
                long,
            )?;
        }
        line(
            &mut b,
            0,
            HEAD + 3 * first + 2,
            upper_depth,
            &[product(top)],
        )?;
        b.port(P(upper_depth + 1, 0), product(top), true).ok()?;
        let meter = if let Some((t, share, method)) = return_lane {
            share.separate(&mut b, P(end_of_mix + 1, 13 + i32::from(t != near)), method)?
        } else {
            line(&mut b, 20, s.start + 2, s.width, &[product(low)])?;
            P(s.width, 20)
        };
        b.port(meter.step(E, 1), product(low), true).ok()?;
        for (i, op) in ops.iter().enumerate() {
            let total = services
                .iter()
                .filter(|s| s.step == i)
                .map(|s| s.required)
                .sum::<f64>();
            if (total - op.runs_s).abs() > EPS {
                return None;
            }
        }
        let cell = Cell {
            board: Board::default(),
            inputs: vec![],
            outputs: vec![],
            count: services.len(),
            step: self.lower,
            required: low.runs_s,
            origin: P::default(),
            size,
            services,
        };
        Some((
            cell,
            Draft {
                b,
                size,
                links: vec![],
                offsets: vec![P::default()],
            },
        ))
    }
}

pub(crate) fn propose(job: &Job, plan: &Plan, trial: usize) -> Option<Candidate> {
    if trial > 1
        || job.floor.keys().any(|k| k != "variant")
        || !job.design.is_empty()
        || !job.allocation.is_empty()
    {
        return None;
    }
    if plan.inputs_s.len() != 2 || plan.outputs_s.len() != 2 {
        return None;
    }
    let demand = crate::search::design_plan(job, plan);
    let net = Network::read(job, &demand)?;
    let pattern = Sweep {
        net: &net,
        best: None,
    }
    .resolve()?;
    if job.max_depth.is_some_and(|d| d < pattern.width) {
        return None;
    }
    let mut choices = [(None,0),(Some(Filter::Splitter),0),(Some(Filter::Entrance),0),
        (Some(Filter::Splitter),1),(Some(Filter::Splitter),2)]
        .into_iter()
        .filter_map(|(f, inset)| {
            let (cell, draft) = net
                .render(&pattern, trial % 2, f, inset)
                .or_else(|| net.render(&pattern, 1 - trial % 2, f, inset))?;
            crate::search::finish(job, plan, trial, vec![cell], draft, false).ok()
        });
    let mut c = choices.next()?;
    for other in choices {
        c = crate::search::choose(job, plan, Ok(c), Ok(other)).ok()?;
    }
    c.replay = crate::search::replay_settings(job, plan, trial, false).ok()?;
    c.replay["design"] = json!(job.design);
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_bounds_match_each_consumers_available_producers() {
        for taps in [vec![6, 21, 43], vec![15, 22], vec![7]] {
            for d in [E, W] {
                for arm in [-1, 1] {
                    for count in 1..=20 {
                        let limit = feasible(&taps, d, count, arm);
                        for start in 0..=24 {
                            let valid = (0..count).all(|i| {
                                let x = start + 2 + 3 * i + arm;
                                let src = taps
                                    .iter()
                                    .filter(|&&t| if d == E { t - 1 <= x } else { t + 1 >= x })
                                    .count() as i32;
                                let sinks = if d == E { i + 1 } else { count - i };
                                src * count >= sinks * taps.len() as i32
                            });
                            assert_eq!(
                                valid,
                                if d == E {
                                    start >= limit
                                } else {
                                    start <= limit
                                }
                            );
                        }
                    }
                }
            }
        }
    }

    fn pair() -> Job {
        let mut spec: serde_json::Value =
            serde_json::from_str(include_str!("../../../examples/early-pair.json")).unwrap();
        spec["inserter_capacity_level"] = json!(7);
        spec["belt_stack_size"] = json!(4);
        spec["belts"]["allowed"] = json!(["basic","fast"]);
        Job::parse(&spec.to_string()).unwrap()
    }

    fn candidate(job: &Job) -> Candidate {
        let plan = crate::plan::for_layout(job).unwrap();
        let result = job
            .inserters
            .scope(|| {
                job.quality.build(job.modules, || {
                    inserters::supply(&plan, || Ok(propose(job, &plan, 0)))
                })
            })
            .unwrap()
            .unwrap();
        result.check(job, &plan).unwrap();
        result.b.check_belt_spans().unwrap();
        result
    }

    #[test]
    fn single_layer_production_stays_on_the_available_tier() {
        let job = Job::parse(include_str!("../../../examples/early-pair.json")).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let pair = crate::search::finalize(&job, &plan, candidate(&job)).unwrap();
        assert_eq!(pair.metrics["height"], 19);
        assert_eq!(pair.metrics["counts"]["splitter"], 1);
        assert_eq!(pair.b.ports.iter().filter(|e| e.2).count(), 2);
        assert_eq!(job.inserter_capacity_level, Some(0));
    }

    #[test]
    fn connected_producers_supply_both_rows_with_one_crossing() {
        let mut job = pair();
        job.max_depth = Some(62);
        job.constraints.insert("max_splitters".into(), json!(0));
        let result = candidate(&job);
        assert_eq!(result.metrics["input_belts"], 3);
        assert_eq!(result.metrics["splitters"], 0);
        assert!(result.metrics["underground_pairs"].as_u64().unwrap() <= 1);
        assert!(result.metrics["direct"].as_u64().unwrap() >= 8);
        assert!(result.metrics["area"].as_u64().unwrap() <= 1400);
        assert!(result.metrics["belt_tiles"].as_u64().unwrap() <= 380);
    }

    #[test]
    fn compare_separate_and_shared_lanes_under_the_same_order() {
        let mut job = pair();
        let shared = candidate(&job);
        assert_eq!(shared.metrics["height"], 19);
        let splitter = shared
            .b
            .entities
            .iter()
            .find(|e| e.name.ends_with("splitter"))
            .unwrap();
        assert_eq!(splitter.attrs["filter"]["name"], "logistic-science-pack");
        assert!(shared.b.entities.iter().any(|e| e.name.ends_with("belt")
            && e.cargo.iter().any(|k| k == "inserter")
            && e.cargo.iter().any(|k| k == "logistic-science-pack")));
        job.optimize = vec![json!("layout_complexity")];
        let separate = candidate(&job);
        assert!(separate.metrics["area"].as_u64() > shared.metrics["area"].as_u64());
        assert!(
            separate.metrics["layout_complexity"].as_u64()
                < shared.metrics["layout_complexity"].as_u64()
        );
        assert!(separate.metrics["belt_tiles"].as_u64() > shared.metrics["belt_tiles"].as_u64());
        job.max_interface = Some(19);
        job.constraints.insert("max_splitters".into(), json!(0));
        let hood = candidate(&job);
        assert_eq!(hood.metrics["lane_filters"], 1);
        assert_eq!(hood.metrics["splitters"], 0);
        assert_eq!(hood.metrics["height"], 19);
    }

    #[test]
    fn separates_oversubscribed_machine_and_combines_small_requests() {
        let job = pair();
        let plan = crate::plan::for_layout(&job).unwrap();
        let graph = Network::read(&job, &plan).unwrap();
        assert!(graph.chain([1, 1]).is_none());
        let left = graph.chain([3, 0]).unwrap();
        let right = graph.chain([0, 3]).unwrap();
        let together = graph.chain([3, 3]).unwrap();
        assert_eq!(together.len() + 1, left.len() + right.len());
        let a = |g: &Chain| g.iter().map(|x| x.1).sum::<f64>();
        assert!((a(&left) + a(&right) - a(&together)).abs() < EPS);
    }

    #[test]
    fn constrained_banks_and_interface_widths_remove_the_offer() {
        let mut job = pair();
        let plan = crate::plan::for_layout(&job).unwrap();
        job.max_interface = Some(HEIGHT - 3);
        assert!(Network::read(&job, &plan).is_none());
        job.max_interface = Some(HEIGHT);
        let mut demand = plan.clone();
        for r in demand.inputs_s.values_mut() {
            *r = 80.;
        }
        assert!(Network::read(&job, &demand).is_none());
    }
}

//! Pack the final production stages along the delivery boundary. A job can
//! have several exits from a single stage. Only its physical footprint
//! consumes space on the boundary.
use super::*;

fn index(r: &mut Twister, n: usize) -> usize {
    ((u64::from(r.next()) * n as u64) >> 32) as usize
}

#[derive(Clone)]
struct Planar {
    outputs: Vec<usize>,
    inputs: Vec<usize>,
    space: Vec<i32>,
    free: Vec<usize>,
    y: Vec<i32>,
    lean: Vec<i32>,
}

struct Frame {
    gap: P,
    exit_gap: i32,
    area_weight: f64,
    height: i32,
    order: Vec<usize>,
    nearby: Vec<Vec<usize>>,
    feeders: Vec<(usize, usize)>,
}
impl Frame {
    fn align(&self, state: &mut Planar, c: &[Cell]) {
        let mut y = 0;
        for &id in &state.outputs {
            state.y[id] = y;
            y += c[id].height + self.exit_gap;
        }
        let mut y = 0;
        for (k, &i) in state.inputs.iter().enumerate() {
            y += state.space[k];
            state.y[i] = y;
            y += c[i].height + self.gap.1;
        }
    }
    fn mutate(&self, s: &Search<'_>, state: &mut Planar, r: &mut Twister) {
        let n = state.free.len();
        let i = index(r, n);
        let j = index(r, n);
        let (a, b) = (state.free[i], state.free[j]);
        let c = &s.cells;
        let y = match r.next() % 30 {
            25..=29 if !state.inputs.is_empty() => {
                let m = state.inputs.len();
                let left = index(r, m);
                let right = index(r, m);
                if left == right || r.next().is_multiple_of(3) {
                    let (u, v) = (index(r, m + 1), index(r, m + 1));
                    let amount = index(r, state.space[u] as usize + 1) as i32;
                    state.space[u] -= amount;
                    state.space[v] += amount;
                } else if r.next() & 1 == 1 {
                    state.inputs.swap(left, right);
                } else {
                    let v = state.inputs.remove(left);
                    state.inputs.insert(right, v);
                }
                self.align(state, c);
                return;
            }
            20..=21 => {
                let m = state.outputs.len();
                let from = index(r, m);
                let to = index(r, m);
                if from == to {
                    return;
                }
                let old = state.y.clone();
                if r.next() & 1 == 0 {
                    state.outputs.swap(from, to);
                } else {
                    let id = state.outputs.remove(from);
                    state.outputs.insert(to, id);
                }
                self.align(state, c);
                for &id in &state.free {
                    let Some(&goal) = self.nearby[id]
                        .iter()
                        .filter(|z| state.outputs.contains(z))
                        .min_by_key(|&&z| (old[z] - old[id]).abs())
                    else {
                        continue;
                    };
                    state.y[id] =
                        (old[id] + state.y[goal] - old[goal]).clamp(0, self.height - c[id].height);
                }
                return;
            }
            22 => {
                for &id in state.free.iter().chain(&state.outputs).chain(&state.inputs) {
                    state.y[id] = self.height - c[id].height - state.y[id];
                }
                state.outputs.reverse();
                state.inputs.reverse();
                state.space.reverse();
                return;
            }
            23 => {
                let (low, high) = (state.y[a], state.y[a] + c[a].height);
                let delta = index(r, 13) as i32 - 6;
                for &id in &state.free {
                    let mid = state.y[id] + c[id].height / 2;
                    if (low..high).contains(&mid) {
                        state.y[id] = (state.y[id] + delta).clamp(0, self.height - c[id].height);
                    }
                }
                return;
            }
            24 => {
                let v = state.free.remove(i);
                state.free.insert(j, v);
                state.y[b]
            }
            0..=2 => {
                let m = state.outputs.len();
                state.outputs.swap(index(r, m), index(r, m));
                self.align(state, c);
                return;
            }
            3 => {
                state.free.swap(i, j);
                return;
            }
            4 => {
                state.free.remove(i);
                state.free.insert(j, a);
                return;
            }
            5 => {
                state.lean[a] = index(r, 3) as i32;
                return;
            }
            6..=7 => {
                state.y.swap(a, b);
                if r.next() & 1 == 0 {
                    state.free.swap(i, j);
                }
                state.y[b] = state.y[b].min(self.height - c[b].height);
                state.y[a]
            }
            8 => index(r, self.height as usize) as i32,
            9 => {
                if r.next() & 1 == 0 {
                    0
                } else {
                    self.height - c[a].height
                }
            }
            10..=11 => state.y[a] + index(r, 11) as i32 - 5,
            _ => {
                let near = &self.nearby[a];
                let z = if !near.is_empty() && r.next() & 1 == 0 {
                    near[index(r, near.len())]
                } else if r.next() & 1 == 0 {
                    b
                } else {
                    state.outputs[index(r, state.outputs.len())]
                };
                match r.next() % 6 {
                    0 => state.y[z],
                    1 => state.y[z] + c[z].height - c[a].height,
                    2 | 3 => state.y[z] + c[z].height + self.gap.1,
                    _ => state.y[z] - c[a].height - self.gap.1,
                }
            }
        };
        state.y[a] = y.clamp(0, self.height - c[a].height);
    }
    fn project(&mut self, s: &mut Search<'_>, state: &Planar) -> P {
        let c = &s.cells;
        let y = &state.y;
        let overlap = |i: usize, j: usize| {
            y[i] + c[i].height + self.gap.1 > y[j] && y[j] + c[j].height + self.gap.1 > y[i]
        };
        self.order.clear();
        self.order.extend_from_slice(&state.inputs);
        self.order.extend_from_slice(&state.free);
        self.order.extend_from_slice(&state.outputs);
        let mut width = 0;
        for (k, &i) in self.order.iter().enumerate() {
            let mut x = 0;
            let end = k.min(state.inputs.len() + state.free.len());
            for &j in &self.order[..end] {
                if overlap(i, j) {
                    x = x.max(s.paths[j].0 + c[j].width + self.gap.0);
                }
            }
            width = width.max(x + c[i].width);
            s.paths[i] = P(x, y[i]);
        }
        // The reverse sweep fixes the last operation of each output chain.
        // Intermediates may slide inside the resulting intervals.
        for &i in &state.outputs {
            s.paths[i].0 = width - c[i].width;
        }
        for (k, &i) in state.free.iter().enumerate().rev() {
            let mut x = width;
            for &j in &self.order[state.inputs.len() + k + 1..] {
                if overlap(i, j) {
                    x = x.min(s.paths[j].0 - self.gap.0);
                }
            }
            let slack = x - c[i].width - s.paths[i].0;
            s.paths[i].0 += slack * state.lean[i] / 2;
        }
        for &i in &self.order {
            s.pos[i] = (s.paths[i].0 - c[i].left, y[i] - c[i].top);
        }
        s.across.clear();
        s.across.extend_from_slice(&self.order);
        self.order.sort_unstable_by_key(|&i| (y[i], s.paths[i].0));
        P(width, self.height)
    }
    fn price(&mut self, s: &mut Search<'_>, state: &Planar) -> f64 {
        let span = self.project(s, state);
        let mut cost = s.cost(&self.order, span).0;
        cost += self.area_weight * f64::from(span.0) * f64::from(span.1);
        let (mut lo, mut hi) = (span, P::default());
        for net in &s.nets.pipes {
            for tap in &net.taps {
                let i = tap.block;
                let p = s.paths[i];
                let c = s.cells[i];
                lo.0 = lo.0.min(p.0);
                lo.1 = lo.1.min(p.1);
                hi.0 = hi.0.max(p.0 + c.width);
                hi.1 = hi.1.max(p.1 + c.height);
            }
        }
        for &(i, j) in &self.feeders {
            let a = s.paths[i];
            let b = s.paths[j];
            let dx = (b.0 - a.0 - s.cells[i].width).abs();
            let dy = (b.1 + s.cells[j].height / 2 - a.1 - s.cells[i].height / 2).abs();
            cost += f64::from((dx - 3).max(0)) * 9. + f64::from((dy - 4).max(0)) * 15.;
        }
        let wet = hi - lo;
        cost + f64::from(wet.0.max(0)) * f64::from(wet.1.max(0)) * 0.32
    }
}

// Select the broad upstream lines that can share the intake edge. The
// remaining strips have access to recesses between either bank.
fn intake(s: &Search<'_>, ids: &mut Vec<usize>, height: i32, pitch: i32) -> Vec<usize> {
    if ids.len() < 4 || height > 512 {
        return Vec::new();
    }
    let n = (height + pitch) as usize;
    let mut dp = vec![(0i64, 0u64); n + 1];
    for (k, &i) in ids.iter().enumerate() {
        let c = s.cells[i];
        let sole = s.nets.edges.iter().filter(|e| e.from.block == i).count() == 1;
        let feeder = sole
            && s.nets
                .edges
                .iter()
                .any(|e| e.from.block == i && s.nets.sinks.iter().any(|p| p.block == e.to.block));
        if c.width < c.height || c.width < 12 || feeder && c.width * 5 < 2 * height {
            continue;
        }
        let h = (c.height + pitch) as usize;
        let value = i64::from(c.width)
            * i64::from(c.height)
            * (8 - i64::from(s.nets.anchors[i]).clamp(-2, 0));
        for budget in (h..=n).rev() {
            let (cost, set) = dp[budget - h];
            if cost + value > dp[budget].0 {
                dp[budget] = (cost + value, set | (1u64 << k));
            }
        }
    }
    let used = dp[n].1;
    if used.count_ones() as usize == ids.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut k = 0;
    ids.retain(|&i| {
        let fixed = used & (1u64 << k) != 0;
        if fixed {
            out.push(i);
        }
        k += 1;
        !fixed
    });
    out
}

pub(super) fn solve(
    t: &Topology,
    s: &mut Search<'_>,
    r: &mut Twister,
    dense: bool,
) -> Option<(P, Vec<usize>)> {
    let mut outputs = s.nets.sinks.iter().map(|c| c.block).collect::<Vec<_>>();
    outputs.sort_unstable();
    outputs.dedup();
    let mut free = t
        .shelves
        .iter()
        .copied()
        .filter(|i| !outputs.contains(i))
        .collect::<Vec<_>>();
    if outputs.len() < 2 || free.is_empty() || outputs.len() + free.len() != t.shelves.len() {
        return None;
    }
    // Independent output belts can leave side by side. The approach
    // channels feeding the rows still need room for transverse routes.
    let gap = if dense {
        P(s.padding.0 - 1, 1)
    } else {
        P(s.padding.0 - 1, 2)
    };
    let exit_gap = if dense {
        i32::from(s.settings.aisle >= 5)
    } else {
        gap.1
    };
    let height = outputs
        .iter()
        .map(|&i| s.cells[i].height + exit_gap)
        .sum::<i32>()
        - exit_gap;
    let area = t
        .shelves
        .iter()
        .map(|&i| {
            let c = s.cells[i];
            f64::from(c.width + gap.0) * f64::from(c.height + gap.1)
        })
        .sum::<f64>();
    if f64::from(height).powi(2) > area * 3.
        || f64::from(height).powi(2) < area * 0.25
        || free.iter().any(|&id| s.cells[id].height > height)
    {
        return None;
    }
    let mut nearby = vec![Vec::new(); s.cells.len()];
    for e in &s.nets.edges {
        let (a, b) = (e.from.block, e.to.block);
        nearby[a].push(b);
        nearby[b].push(a);
    }
    let feeders = s
        .nets
        .edges
        .iter()
        .filter_map(|e| {
            let (a, b) = (e.from.block, e.to.block);
            (outputs.contains(&b)
                && s.nets.edges.iter().filter(|q| q.from.block == a).count() == 1
                && s.cells[a].width * 5 < height * 2)
                .then_some((a, b))
        })
        .collect();
    let mut frame = Frame {
        exit_gap,
        area_weight: if dense { 2.1 } else { 0.74 },
        feeders,
        gap,
        height,
        order: Vec::with_capacity(t.shelves.len()),
        nearby,
    };
    let inputs = intake(s, &mut free, height, gap.1);
    let used = inputs
        .iter()
        .map(|&id| s.cells[id].height + gap.1)
        .sum::<i32>();
    let mut space = vec![0; inputs.len() + 1];
    let slot = if inputs.is_empty() {
        0
    } else {
        index(r, inputs.len() + 1)
    };
    space[slot] = height + gap.1 - used;
    let mut current = Planar {
        outputs,
        inputs,
        space,
        free,
        y: vec![0; s.cells.len()],
        lean: vec![0; s.cells.len()],
    };
    frame.align(&mut current, &s.cells);
    current.free.sort_by_key(|&i| s.nets.anchors[i]);
    for &i in &current.free {
        current.y[i] = index(r, (height - s.cells[i].height + 1) as usize) as i32;
    }
    let mut best = current.clone();
    let mut candidate = best.clone();
    let mut price = frame.price(s, &current);
    let mut optimum = price;
    let iters = s.settings.anneal.clamp(16000, 35000);
    for k in 0..iters {
        candidate.outputs.clone_from(&current.outputs);
        candidate.inputs.clone_from(&current.inputs);
        candidate.space.clone_from(&current.space);
        candidate.free.clone_from(&current.free);
        candidate.y.clone_from(&current.y);
        candidate.lean.clone_from(&current.lean);
        frame.mutate(s, &mut candidate, r);
        let value = frame.price(s, &candidate);
        let temperature =
            (if dense { 1020. } else { 590. }) * (-6.4 * k as f64 / iters as f64).exp();
        if value <= price || r.draw() < ((price - value) / temperature).exp() {
            std::mem::swap(&mut current, &mut candidate);
            price = value;
            if price < optimum {
                best = current.clone();
                optimum = price;
            }
        }
    }
    let span = frame.project(s, &best);
    Some((span, frame.order))
}

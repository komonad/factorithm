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
    free: Vec<usize>,
    y: Vec<i32>,
    lean: Vec<i32>,
}

struct Frame {
    gap: P,
    height: i32,
    order: Vec<usize>,
    nearby: Vec<Vec<usize>>,
}
impl Frame {
    fn align(&self, state: &mut Planar, c: &[Cell]) {
        let mut y = 0;
        for &id in &state.outputs {
            state.y[id] = y;
            y += c[id].height + self.gap.1;
        }
    }
    fn mutate(&self, s: &Search<'_>, state: &mut Planar, r: &mut Twister) {
        let n = state.free.len();
        let i = index(r, n);
        let j = index(r, n);
        let (a, b) = (state.free[i], state.free[j]);
        let c = &s.cells;
        let y = match r.next() % 20 {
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
        self.order.extend_from_slice(&state.free);
        self.order.extend_from_slice(&state.outputs);
        let mut width = 0;
        for (k, &i) in self.order.iter().enumerate() {
            let mut x = 0;
            for &j in &state.free[..k.min(state.free.len())] {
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
            for &j in &self.order[k + 1..] {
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
        cost += 0.85 * f64::from(span.0) * f64::from(span.1);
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
        let wet = hi - lo;
        cost + f64::from(wet.0.max(0)) * f64::from(wet.1.max(0)) * 0.24
    }
}

pub(super) fn solve(t: &Topology, s: &mut Search<'_>, r: &mut Twister) -> Option<(P, Vec<usize>)> {
    let mut outputs = s.nets.sinks.iter().map(|c| c.block).collect::<Vec<_>>();
    outputs.sort_unstable();
    outputs.dedup();
    let free = t
        .shelves
        .iter()
        .copied()
        .filter(|i| !outputs.contains(i))
        .collect::<Vec<_>>();
    if outputs.len() < 2 || free.is_empty() || outputs.len() + free.len() != t.shelves.len() {
        return None;
    }
    let gap = P(2 + (s.padding.0 - 3).max(0), s.padding.1 - 2);
    let height = outputs
        .iter()
        .map(|&i| s.cells[i].height + gap.1)
        .sum::<i32>()
        - gap.1;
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
    let mut frame = Frame {
        gap,
        height,
        order: Vec::with_capacity(t.shelves.len()),
        nearby,
    };
    let mut current = Planar {
        outputs,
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
    let iters = s.settings.anneal.clamp(12000, 44000);
    for k in 0..iters {
        candidate.outputs.clone_from(&current.outputs);
        candidate.free.clone_from(&current.free);
        candidate.y.clone_from(&current.y);
        candidate.lean.clone_from(&current.lean);
        frame.mutate(s, &mut candidate, r);
        let value = frame.price(s, &candidate);
        let temperature = 570. * (-6.4 * k as f64 / iters as f64).exp();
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

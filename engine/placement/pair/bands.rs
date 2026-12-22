//! Parallel production bands share continuous main corridors. A band
//! can fit a second tier of short producers between its full-height units.
use super::*;

fn choose(r: &mut Twister, n: usize) -> usize {
    ((u64::from(r.next()) * n as u64) >> 32) as usize
}

#[derive(Clone)]
struct Order {
    sequence: Vec<usize>,
    row: Vec<usize>,
    lower: Vec<bool>,
    split: Vec<usize>,
}
#[derive(Default)]
struct Line {
    members: Vec<usize>,
    width: i32,
    height: i32,
}
impl Line {
    fn clear(&mut self) {
        self.members.clear();
        self.width = 0;
        self.height = 0;
    }
    fn push(&mut self, id: usize, cell: Cell, pitch: i32) {
        self.members.push(id);
        self.width += cell.width + pitch;
        self.height = self.height.max(cell.height);
    }
}
#[derive(Default)]
struct Band {
    whole: Line,
    part: [Line; 2],
    width: i32,
    height: i32,
}

struct Planar {
    bands: Vec<Band>,
    row_order: Vec<usize>,
    short: Vec<usize>,
    gap: P,
    links: Vec<(usize, usize, f64)>,
}

impl Planar {
    fn place(&mut self, s: &mut Search<'_>, state: &Order) -> P {
        let gap = self.gap;
        for b in &mut self.bands {
            b.whole.clear();
            for p in &mut b.part {
                p.clear();
            }
        }
        for &id in &state.sequence {
            let b = &mut self.bands[state.row[id]];
            let c = s.cells[id];
            if c.height <= 9 {
                b.part[usize::from(state.lower[id])].push(id, c, gap.0);
            } else {
                b.whole.push(id, c, gap.0);
            }
        }
        let mut size = P::default();
        for b in &mut self.bands {
            let w = b.part[0].width.max(b.part[1].width);
            let mut h = b.part[0].height + b.part[1].height;
            if b.part.iter().all(|l| l.height > 0) {
                h += gap.1;
            }
            b.height = b.whole.height.max(h);
            b.width = (b.whole.width + w - gap.0).max(0);
            size.0 = size.0.max(b.width);
            if b.width > 0 {
                size.1 += b.height + gap.1;
            }
        }
        size.1 -= gap.1;
        self.row_order.clear();
        let mut y = 0;
        for (j, b) in self.bands.iter().enumerate() {
            if b.width == 0 {
                continue;
            }
            let part = b.part[0].width.max(b.part[1].width);
            let count = b.whole.members.len() + usize::from(part > 0);
            let pivot = if part == 0 {
                count
            } else {
                state.split[j] % (b.whole.members.len() + 1)
            };
            let mut x = 0;
            let mut put = |i: usize, x: i32, y: i32| {
                self.row_order.push(i);
                s.paths[i] = P(x, y);
                s.pos[i] = (x - s.cells[i].left, y - s.cells[i].top);
            };
            let spread = |k: usize, n: usize, free: i32| {
                if n <= 1 {
                    free / 2
                } else {
                    free * k as i32 / (n - 1) as i32
                }
            };
            for k in 0..count {
                let left = x + spread(k, count, size.0 - b.width);
                if k == pivot {
                    for (row, l) in b.part.iter().enumerate() {
                        let mut dx = left;
                        for (c, &id) in l.members.iter().enumerate() {
                            let cell = s.cells[id];
                            let top = if b.part[row ^ 1].height == 0 {
                                (b.height - cell.height) / 2
                            } else if row == 0 {
                                0
                            } else {
                                b.height - cell.height
                            };
                            put(id, dx + spread(c, l.members.len(), part - l.width), y + top);
                            dx += cell.width + gap.0;
                        }
                    }
                    x += part;
                } else {
                    let id = b.whole.members[k - usize::from(k > pivot)];
                    let cell = s.cells[id];
                    put(id, left, y + (b.height - cell.height) / 2);
                    x += cell.width + gap.0;
                }
            }
            y += b.height + gap.1;
        }
        size
    }

    fn score(&mut self, s: &mut Search<'_>, state: &Order) -> f64 {
        let span = self.place(s, state);
        let mut cost = s.cost(&self.row_order, span).0;
        cost += f64::from(span.0) * f64::from(span.1) * 0.25;
        for b in &self.bands {
            if b.width == 0 {
                cost += 4000.;
                continue;
            }
            cost += f64::from(span.0 - b.width) * 2.5
                + f64::from((b.part[0].width - b.part[1].width).abs()) * 1.5;
        }
        for &(a, z, w) in &self.links {
            let p = s.paths[a];
            let q = s.paths[z];
            let x = s.cells[a];
            let y = s.cells[z];
            let dx = (p.0 - q.0 - y.width).max(q.0 - p.0 - x.width);
            let dy = (p.1 - q.1 - y.height).max(q.1 - p.1 - x.height);
            let dist = f64::from((dx.max(0) + dy.max(0) - 3).max(0));
            cost +=
                w * (2.1 * dist + 0.023 * dist * dist + if dx >= 0 && dy >= 0 { 12. } else { 0. });
        }
        cost
    }

    fn mutate(&self, order: &mut Order, r: &mut Twister) {
        let n = order.sequence.len();
        let rows = self.bands.len();
        let x = choose(r, n);
        let y = choose(r, n);
        let (a, b) = (order.sequence[x], order.sequence[y]);
        match r.next() % 13 {
            0 | 1 => order.sequence.swap(x, y),
            2 | 3 => {
                order.row.swap(a, b);
                order.sequence.swap(x, y);
            }
            4 | 5 => order.row[a] = choose(r, rows),
            6 if !self.short.is_empty() => {
                let j = self.short[choose(r, self.short.len())];
                order.lower[j] ^= true;
            }
            7 => order.split[choose(r, rows)] = choose(r, n),
            8 => {
                let (i, j) = (choose(r, rows), choose(r, rows));
                for v in &mut order.row {
                    if *v == i {
                        *v = j;
                    } else if *v == j {
                        *v = i;
                    }
                }
                order.split.swap(i, j);
            }
            9 | 10 if !self.links.is_empty() => {
                let (a, b, _) = self.links[choose(r, self.links.len())];
                if r.next() & 1 == 1 {
                    order.row[a] = order.row[b];
                } else {
                    order.row[b] = order.row[a];
                }
            }
            _ => {
                let z = order.sequence.remove(x);
                order.sequence.insert(y, z);
                if r.next() & 1 == 1 {
                    order.row[a] = order.row[b];
                }
            }
        }
    }
}

pub(super) fn solve(t: &Topology, s: &mut Search<'_>, r: &mut Twister) -> (P, Vec<usize>) {
    let ids = &t.shelves;
    let n = ids.len();
    let mut lengths = ids.iter().map(|&i| s.cells[i].height).collect::<Vec<_>>();
    lengths.sort_unstable();
    let pitch = (lengths[3 * n / 4] + s.padding.1).max(1);
    let area: f64 = ids
        .iter()
        .map(|&i| {
            let c = s.cells[i];
            f64::from(c.width + s.padding.0) * f64::from(c.height + s.padding.1)
        })
        .sum();
    let expected = (area / s.settings.aspect).sqrt() / f64::from(pitch);
    let rows = (expected.round() as usize).clamp(2, n.min(12));
    let mut state = Order {
        sequence: ids.clone(),
        row: vec![0; s.cells.len()],
        lower: vec![false; s.cells.len()],
        split: vec![0; rows],
    };
    state.sequence.sort_by_key(|&id| -s.cells[id].width);
    let mut fill = vec![0; rows];
    for &id in &state.sequence {
        let j = (0..rows).min_by_key(|&i| fill[i]).unwrap();
        state.row[id] = j;
        state.lower[id] = r.next() & 1 == 1;
        fill[j] += s.cells[id].width * if s.cells[id].height > 9 { 2 } else { 1 };
    }
    let mut links = Vec::new();
    for path in &t.paths {
        let Origin::Local(p) = path.start else {
            continue;
        };
        if t.g.blocks[path.end.owner].kind == "goal" {
            continue;
        }
        let load = t.g.sink(path.end).rate.min(10.).sqrt();
        links.push((p.owner, path.end.owner, path.weight * (1. + load)));
    }
    let mut layout = Planar {
        bands: (0..rows).map(|_| Band::default()).collect(),
        row_order: Vec::with_capacity(n),
        short: ids
            .iter()
            .copied()
            .filter(|&i| s.cells[i].height <= 9)
            .collect(),
        gap: P(s.padding.0, s.padding.1 - 1),
        links,
    };
    let mut test = state.clone();
    let mut winner = state.clone();
    let mut best = layout.score(s, &state);
    let mut current = best;
    let iters = (s.settings.anneal / 2).clamp(8000, 24000);
    for k in 0..iters {
        test.sequence.clone_from(&state.sequence);
        test.row.clone_from(&state.row);
        test.lower.clone_from(&state.lower);
        test.split.clone_from(&state.split);
        layout.mutate(&mut test, r);
        let price = layout.score(s, &test);
        let temp = 385. * (-6.3 * k as f64 / iters as f64).exp();
        if price <= current || r.draw() < ((current - price) / temp).exp() {
            std::mem::swap(&mut state, &mut test);
            current = price;
            if price < best {
                best = price;
                winner = state.clone();
            }
        }
    }
    layout.gap.0 -= 1;
    let span = layout.place(s, &winner);
    (span, layout.row_order)
}

//! Minimize directed wire estimates while keeping each strip within a fixed outline.

#[derive(Clone, Copy, Default)]
pub(crate) struct Cell {
    pub width: i32,
    pub height: i32,
    pub left: i32,
    pub top: i32,
}

#[derive(Clone)]
pub(crate) struct Band {
    pub x: i32,
    pub y: i32,
    pub height: i32,
    pub width: i32,
}
#[derive(Clone)]
pub(crate) struct Net {
    pub from: usize,
    pub to: usize,
    pub dx: i32,
    pub dy: i32,
    pub weight: f64,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Pin {
    pub x: i32,
    pub y: i32,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Default)]
pub(crate) struct Floor {
    pub lock_rows: bool,
    pub cells: Vec<Cell>,
    pub bands: Vec<Band>,
    pub nets: Vec<Net>,
    pub fluids: Vec<Vec<(usize, i32, i32)>>,
    pub(super) conversions: super::fluids::Connections,
    pub pos: Vec<(i32, i32)>,
    pub gap: i32,
    pub outputs: Vec<(usize, Vec<(usize, i32)>)>,
    pub locality: f64,
    pub raw: Vec<bool>,
    pub exchange: f64,
    pub pins: Vec<Pin>,
    pub(super) alternatives: Vec<[Option<(i32, usize)>; 2]>,
    pub movable: Vec<Vec<usize>>,
    pub spines: f64,
    pub banks: Vec<Vec<usize>>,
    pub supplies: Vec<super::supply::Transport>,
}

// A bounding box gives the same value for a concentrated bus and scattered taps.
// Prim's tree approximates branches and rewards consecutive collinear terminals.
fn tree_cost(terminals: &[(usize, i32, i32)], pos: &[(i32, i32)], raw: bool) -> i32 {
    if terminals.is_empty() {
        return 0;
    }
    let n = terminals.len();
    let mut pending = Vec::with_capacity(n);
    let mut left = i32::MAX;
    for &(i, dx, dy) in terminals {
        let (x, y) = (pos[i].0 + dx, pos[i].1 + dy);
        pending.push((x, y, i32::MAX));
        left = left.min(x);
    }
    let mut cost = if raw { left } else { 0 };
    let mut current = 0;
    while pending.len() > 1 {
        let (x, y, _) = pending.swap_remove(current);
        let mut minimum = i32::MAX;
        for (j, (u, v, dist)) in pending.iter_mut().enumerate() {
            let dx = (x - *u).abs();
            let dy = (y - *v).abs();
            *dist = (*dist).min(dx + dy + 3 * i32::from(dx > 0 && dy > 0));
            if *dist < minimum {
                minimum = *dist;
                current = j;
            }
        }
        cost += minimum;
    }
    cost
}

impl Floor {
    // Swapping the entire source descriptor is an involution. Only equal-rate,
    // single-destination connections of the same material enter these lists.
    fn exchange_sources(&mut self, i: usize, j: usize) {
        let p = self.pins[i];
        let q = self.pins[j];
        let a = self.nets[i].from;
        self.nets[i].from = self.nets[j].from;
        self.nets[j].from = a;
        self.nets[i].dx += p.x - q.x;
        self.nets[i].dy += p.y - q.y;
        self.nets[j].dx += q.x - p.x;
        self.nets[j].dy += q.y - p.y;
        if !self.alternatives.is_empty() {
            let a = self.alternatives[i][0];
            self.alternatives[i][0] = self.alternatives[j][0];
            self.alternatives[j][0] = a;
        }
        self.pins[i] = Pin { end: p.end, ..q };
        self.pins[j] = Pin { end: q.end, ..p };
    }
    fn score(&mut self, groups: &[Vec<usize>]) -> (f64, i32) {
        let mut wire = 0.;
        let mut overflow = 0;
        for (row, items) in self.bands.iter().zip(groups) {
            let fill = items
                .iter()
                .map(|&i| self.cells[i].width + self.gap)
                .sum::<i32>();
            let extra = (row.width - fill).max(0);
            overflow += (fill - row.width).max(0);
            let mut x = row.x;
            for (j, &i) in items.iter().enumerate() {
                let cell = self.cells[i];
                let slack = if items.len() > 1 {
                    extra * j as i32 / (items.len() - 1) as i32
                } else {
                    extra / 2
                };
                self.pos[i] = (
                    x + slack - cell.left,
                    row.y + (row.height - cell.height) / 2 - cell.top,
                );
                x += cell.width + self.gap;
                overflow += 5 * (cell.height - row.height).max(0);
            }
        }
        for (id, feeds) in &self.outputs {
            if !feeds.is_empty() {
                self.pos[*id].1 =
                    feeds.iter().map(|&(k, y)| self.pos[k].1 + y).sum::<i32>() / feeds.len() as i32;
            }
        }
        for (k, n) in self.nets.iter().enumerate() {
            let (x, y) = self.pos[n.to];
            if n.from >= self.cells.len() {
                let mut distance = x + n.dx;
                if let Some([_, Some((delta, d))]) = self.alternatives.get(k) {
                    distance = (distance + if self.pins[k].end == 3 { 6 } else { 0 })
                        .min(distance + delta + if *d == 3 { 6 } else { 0 });
                }
                wire += n.weight * distance as f64;
            } else {
                let (a, b) = self.pos[n.from];
                let dx = x - a + n.dx;
                let dy = (y - b + n.dy).abs();
                if let Some(&[source, sink]) = self.alternatives.get(k) {
                    let pin = self.pins[k];
                    let delta = y - b + n.dy;
                    let cost = |x: i32, start: usize, end: usize| {
                        let project = |d: usize| [-delta, x, delta, -x][d];
                        let length = x.abs() + dy;
                        let turns = i32::from(x != 0 && dy > 0) * 2
                            + i32::from(project(start) <= 0) * 7
                            + i32::from(project(end) <= 0) * 5;
                        let excess = (length - 35).max(0) as f64;
                        (length + turns) as f64 + self.locality * excess * excess * 0.008
                    };
                    let mut distance = cost(dx, pin.start, pin.end);
                    if let Some((u, start)) = source {
                        distance = distance.min(cost(dx - u, start, pin.end) + 1.);
                        if let Some((v, end)) = sink {
                            distance = distance.min(cost(dx + v - u, start, end) + 2.);
                        }
                    }
                    if let Some((v, end)) = sink {
                        distance = distance.min(cost(dx + v, pin.start, end) + 1.);
                    }
                    wire += distance * n.weight;
                    continue;
                }
                let mut v = (dx - 1).abs() as f64 + dy as f64 * 1.24;
                if dx < 1 {
                    v += 10. + (1 - dx) as f64 * 1.24;
                }
                if dy > 0 {
                    v += if dx <= 3 { 10. } else { 3. };
                }
                if self.locality > 0.0 {
                    let long = ((dx.abs() + dy - 48).max(0) as f64).powi(2);
                    v += self.locality * (0.003 * long + if dx < 0 { 8. } else { 0. });
                }
                if self.exchange > 0.0 {
                    let pin = self.pins[k];
                    let dist = |dir: usize| [b - y - n.dy, dx, y - b + n.dy, -dx][dir];
                    let mut local = (dx.abs() + dy) as f64;
                    if dist(pin.start) <= 0 {
                        local += 4.;
                    }
                    if dist(pin.end) <= 0 {
                        local += 4.;
                    }
                    if dx != 0 && dy > 0 {
                        local += 2.;
                    }
                    v += self.exchange * (local - v);
                }
                wire += v * n.weight;
            }
        }
        wire += self.conversions.price(&self.cells, &self.pos);
        for bank in &mut self.supplies {
            wire += bank.score(&self.pos);
        }
        for (j, f) in self.fluids.iter().enumerate() {
            let (mut l, mut r, mut u, mut v) = (10000, -10000, 10000, -10000);
            for &(i, dx, dy) in f {
                let (x, y) = self.pos[i];
                l = l.min(x + dx);
                r = r.max(x + dx);
                u = u.min(y + dy);
                v = v.max(y + dy);
            }
            let w = if f.len() < 15 { 0.6 } else { 0.25 };
            wire += w * (r - l + v - u) as f64;
            if self.locality > 0.0 {
                wire += self.locality
                    * if self.raw[j] {
                        (r + v - u) as f64 * 1.5
                    } else {
                        (r - l + v - u) as f64 * 1.7
                    };
            }
        }
        if self.spines > 0. {
            for (j, pins) in self.fluids.iter().enumerate() {
                wire += self.spines * tree_cost(pins, &self.pos, self.raw[j]) as f64;
            }
            let mut rows = Vec::new();
            for bank in &self.banks {
                if bank.len() < 2 {
                    continue;
                }
                rows.clear();
                for &i in bank {
                    rows.push(self.pos[self.nets[i].to].1 + self.pins[i].y);
                }
                rows.sort_unstable();
                let mut cost = 0;
                for j in 0..rows.len() / 2 {
                    let k = rows.len() - 1 - j;
                    cost += (rows[k] - rows[j] - (k - j) as i32).max(0);
                }
                wire += self.spines * cost as f64;
            }
        }
        (wire, overflow)
    }
}

struct Random(u64);
impl Random {
    fn draw(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn index(&mut self, length: usize) -> usize {
        (self.draw() % length as u64) as usize
    }
    fn unit(&mut self) -> f64 {
        (self.draw() >> 11) as f64 / ((1u64 << 53) as f64)
    }
}

pub(crate) fn optimize(
    mut floor: Floor,
    mut groups: Vec<Vec<usize>>,
    seed: u32,
    iters: usize,
) -> (f64, Vec<Vec<usize>>) {
    let mut random = Random(seed as u64 + 10763);
    let locality = floor.locality;
    let (mut cur, mut out) = floor.score(&groups);
    let mut best = cur;
    let mut answer = groups.clone();
    let num = groups.len();
    for step in 0..iters {
        let p = step as f64 / iters as f64;
        let repair = locality > 0.0 && step >= iters * 3 / 4;
        if repair && step == iters * 3 / 4 && out != 0 {
            groups.clone_from(&answer);
            (cur, out) = floor.score(&groups);
        }
        let temp = if repair {
            65. * (-5. * (p - 0.75) * 4.).exp()
        } else {
            90. * (-6.4 * p).exp()
        };
        let penalty = if repair {
            100000.
        } else if locality > 0.0 {
            3. + 65. * p + 1250. * p.powi(4)
        } else {
            3. + 18. * p + 270. * p.powi(8)
        };
        if !floor.movable.is_empty() && random.index(6) == 0 {
            let bucket = &floor.movable[random.index(floor.movable.len())];
            let i = bucket[random.index(bucket.len())];
            let j = bucket[random.index(bucket.len())];
            if i == j {
                continue;
            }
            floor.exchange_sources(i, j);
            let (v, _) = floor.score(&groups);
            if v <= cur || random.unit() < ((cur - v) / temp).exp() {
                cur = v;
                if out == 0 && v < best {
                    answer.clone_from(&groups);
                    best = v;
                }
            } else {
                floor.exchange_sources(i, j);
            }
            continue;
        }
        let a = random.index(num);
        if groups[a].is_empty() {
            continue;
        }
        let b = if floor.lock_rows || random.index(4) == 0 {
            a
        } else {
            random.index(num)
        };
        let i = random.index(groups[a].len());
        let j = random.index(groups[b].len() + 1);
        let swap = j < groups[b].len() && random.index(3) != 0;
        let j = if a == b && j > i && !swap { j - 1 } else { j };
        if a == b && i == j {
            continue;
        }
        if swap {
            let t = groups[a][i];
            groups[a][i] = groups[b][j];
            groups[b][j] = t;
        } else {
            let t = groups[a].remove(i);
            groups[b].insert(j, t);
        }
        let (v, bad) = floor.score(&groups);
        let delta = v - cur + penalty * (bad - out) as f64;
        if delta <= 0. || random.unit() < (-delta / temp).exp() {
            cur = v;
            out = bad;
            if bad == 0 && v < best {
                answer.clone_from(&groups);
                best = v;
            }
        } else if swap {
            let t = groups[a][i];
            groups[a][i] = groups[b][j];
            groups[b][j] = t;
        } else {
            let t = groups[b].remove(j);
            groups[a].insert(i, t);
        }
    }
    (best, answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_tree_has_no_inlet_cost() {
        assert_eq!(tree_cost(&[], &[], true), 0);
    }

    #[test]
    fn raw_tree_pays_once_for_the_leftmost_connection() {
        let pos = [(9, 6), (13, 6), (6, 6)];
        let taps = [(0, 0, 0), (1, 1, 0), (2, 0, 0)];
        assert_eq!(tree_cost(&taps, &pos, false), 8);
        assert_eq!(tree_cost(&taps, &pos, true), 14);
        let mut flipped = taps;
        flipped.reverse();
        assert_eq!(tree_cost(&flipped, &pos, true), 14);
    }
}

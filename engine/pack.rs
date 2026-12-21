//! Pack rows using their transport terminals. Tower footprints remain movable
//! until the packing has fixed the relative positions of neighboring rows.

use crate::board::*;
use crate::catalog::{data, Map};
use crate::cell::Cell;
use crate::plan::{Answer, Job, Plan, EPS};

mod partition;
pub(crate) mod tracks;

pub fn cores(cells: &[Cell]) -> Vec<Cell> {
    cells
        .iter()
        .map(|c| {
            let mut cell = c.clone();
            let b = &mut cell.board;
            while b.entities.last().is_some_and(|e| e.name == BEACON) {
                for p in b.entities.pop().unwrap().tiles() {
                    b.occ.remove(&p);
                }
            }
            let (lo, hi) = b.bounds();
            cell.origin = lo;
            cell.size = hi - lo;
            cell
        })
        .collect()
}

struct Weights {
    costs: Vec<(usize, usize, P, P, i64)>,
    raw: Vec<(usize, i64)>,
    goal: Vec<(usize, i64)>,
}

impl Weights {
    fn new(job: &Job, plan: &Plan, cells: &[Cell]) -> Self {
        let targets = job.route_targets();
        let weight = |k: &str| 1 + i64::from(targets[usize::from(data().is_fluid(k))]);
        let mut ports = Map::<Vec<(usize, P)>>::new();
        let mut out = Self {
            costs: Vec::new(),
            raw: Vec::new(),
            goal: Vec::new(),
        };
        let mut seen = vec![0; cells.len()];
        for (i, c) in cells.iter().enumerate() {
            for o in &c.outputs {
                ports.entry(o.name.clone()).or_default().push((i, o.pin.p));
            }
            for (k, v) in &plan.processes[c.step].outputs {
                if data().is_fluid(k) && *v > EPS {
                    ports.entry(k.to_string()).or_default().push((i, c.origin));
                }
            }
        }
        for (j, c) in cells.iter().enumerate() {
            let op = &plan.processes[c.step];
            for k in c
                .outputs
                .iter()
                .map(|v| &v.name)
                .chain(op.outputs.keys().filter(|k| data().is_fluid(k)))
            {
                if plan.outputs_s.contains_key(k) {
                    out.goal.push((j, 14 * weight(k)));
                }
            }
            for k in c
                .inputs
                .iter()
                .map(|v| &v.name)
                .chain(op.inputs.keys().filter(|k| data().is_fluid(k)))
            {
                let input = c.inputs.iter().find(|a| &a.name == k);
                let (z, w) = input.map_or((c.origin, 2), |a| {
                    (a.pin.p, 4 + (a.rate / 20.).round() as i64)
                });
                let w = w * weight(k);
                if plan.inputs_s.contains_key(k) {
                    out.raw.push((j, w));
                }
                if let Some(v) = ports.get(k) {
                    if let Some(&(i, a)) = v
                        .iter()
                        .filter(|(id, _)| *id != j)
                        .min_by_key(|(id, _)| (seen[*id], id.abs_diff(j)))
                    {
                        seen[i] += 1;
                        out.costs.push((i, j, a, z, w));
                    }
                }
            }
        }
        out
    }
    fn length(&self, positions: &[P], width: i32) -> i64 {
        let mut c = 0;
        for &(i, j, a, z, w) in &self.costs {
            let a = a + positions[i];
            let z = z + positions[j];
            c += w * i64::from(a.distance(z) + (a.0 - z.0).max(0));
        }
        for &(i, w) in &self.raw {
            c += i64::from(positions[i].0) * w;
        }
        for &(i, w) in &self.goal {
            c += i64::from(width - positions[i].0) * w;
        }
        c
    }
}

#[derive(Clone)]
struct Placement {
    pos: Vec<P>,
    size: P,
    cost: i64,
}

struct Shelves<'a> {
    cells: &'a [Cell],
    job: &'a Job,
    weights: Weights,
    gap: i32,
    between: i32,
    start: i32,
    end: i32,
    min_h: i32,
    phase: usize,
    partitioned: bool,
}

impl Shelves<'_> {
    fn eval(&self, shelves: &[Vec<usize>]) -> Placement {
        let mut pos = vec![P(0, 0); self.cells.len()];
        let mut y = 3;
        let spacing = |ids: &[usize]| {
            ids.iter()
                .map(|&i| self.cells[i].size.0 + self.gap)
                .sum::<i32>()
                - self.gap
        };
        let width = shelves.iter().map(|v| spacing(v)).max().unwrap_or(0);
        for (j, ids) in shelves.iter().enumerate() {
            let height = ids.iter().map(|&i| self.cells[i].size.1).max().unwrap_or(0);
            let rest = width - spacing(ids);
            let target = ids
                .last()
                .is_some_and(|i| self.weights.goal.iter().any(|(id, _)| i == id));
            let mut x = self.start
                + if target {
                    rest
                } else if self.phase & 1 == 1 {
                    rest / 2
                } else {
                    0
                };
            for &i in ids {
                let c = &self.cells[i];
                let lift = match self.phase % 4 {
                    2 => 0,
                    3 => height - c.size.1,
                    _ if j % 2 == 0 => height - c.size.1,
                    _ => 0,
                };
                pos[i] = P(x, y + lift) - c.origin;
                x += c.size.0 + self.gap;
            }
            y += height + self.between;
        }
        let size = P(
            width + self.start + self.end,
            (y - self.between + 3).max(self.min_h),
        );
        let too_tall = (size.1 - 2 - self.job.max_interface.unwrap_or(size.1)).max(0);
        let too_long = (size.0 - 2 - self.job.max_depth.unwrap_or(size.0)).max(0);
        let weight = if self.job.route_targets().contains(&true) {
            2
        } else if self.job.objective == "area" {
            10
        } else {
            6
        };
        let cost = i64::from(size.area()) * weight
            + self.weights.length(&pos, size.0)
            + i64::from(too_tall + too_long) * 2000
            + i64::from(size.1) * 3;
        Placement { pos, size, cost }
    }
    fn optimize(&self, levels: &[usize], n: usize, seed: u32) -> Placement {
        let mut rng = seed.wrapping_mul(0x879abcd1).wrapping_add(97531);
        let mut pick = |limit: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            (rng as usize) % limit
        };
        let priority = |i: usize| {
            let c = &self.cells[i];
            let output = self.weights.goal.iter().any(|&(id, _)| id == i);
            (output, levels[c.step])
        };
        let widths: Vec<_> = self.cells.iter().map(|c| c.size.0 + self.gap).collect();
        let mut shelves = if self.partitioned {
            partition::groups(&self.weights, &widths, n, seed)
        } else {
            let mut order: Vec<_> = (0..self.cells.len()).collect();
            order.sort_by_cached_key(|&i| (self.cells[i].size.0, priority(i), pick(256)));
            let mut shelves = vec![Vec::new(); n];
            let mut lengths = vec![0; n];
            for i in order.into_iter().rev() {
                let row = (0..n).min_by_key(|&j| lengths[j]).unwrap();
                lengths[row] += widths[i];
                shelves[row].push(i);
            }
            shelves
        };
        for v in &mut shelves {
            v.sort_by_cached_key(|&i| (priority(i), pick(256)));
        }
        let mut best = self.eval(&shelves);
        let mut cost = best.cost;
        let iters = (60 * self.cells.len()).min(1600);
        for step in 0..iters {
            let (r, t) = (pick(n), pick(n));
            let (a, b) = (pick(shelves[r].len()), pick(shelves[t].len()));
            if r == t && a == b {
                continue;
            }
            let mut next = shelves.clone();
            let u = next[r][a];
            if r != t && next[r].len() > 1 && pick(4) == 0 {
                next[r].remove(a);
                next[t].insert(b, u);
            } else {
                next[r][a] = next[t][b];
                next[t][b] = u;
            }
            let v = self.eval(&next);
            let temp = (iters - step) as f64 / iters as f64
                * (best.cost as f64 / self.cells.len() as f64)
                * 0.055;
            if v.cost < cost
                || (temp > 0.
                    && ((cost - v.cost) as f64 / temp).exp() * 65536. > pick(65536) as f64)
            {
                shelves = next;
                cost = v.cost;
                if v.cost < best.cost {
                    best = v;
                }
            }
        }
        best
    }
}

pub fn arrange(
    job: &Job,
    plan: &Plan,
    cells: &[Cell],
    trial: usize,
    min_h: i32,
    levels: &[usize],
) -> Answer<(Vec<P>, P)> {
    let n = cells.len();
    let density = (trial / 2) % 5;
    let heavy = n >= 40;
    let terminals = cells
        .iter()
        .map(|c| c.inputs.len() + c.outputs.len())
        .sum::<usize>();
    // A balanced cut crosses roughly the square root of the terminal count.
    // Each additional corridor needs room for both entry and exit approaches.
    let pressure = (2 * ((terminals as f64).sqrt() as i32 / 4 - 2)).clamp(0, 6);
    let partitioned = pressure > 0 && trial % 4 != 3;
    let fluid_only = cells.iter().all(|c| c.inputs.is_empty());
    let gap = if fluid_only {
        [1, 2, 3, 2, 4][density]
    } else {
        [2, 3, 2, 4, 3][density]
    } + i32::from(heavy);
    let between = [3, 3, 4, 3, 5][density] + i32::from(heavy);
    let gap = gap + pressure;
    let between = between + (pressure - 1).max(0);
    let start = if n == 1 {
        2
    } else if heavy {
        12
    } else {
        3
    } + (trial % 3) as i32;
    let end = if n == 1 {
        3
    } else if heavy {
        9
    } else {
        3
    } + i32::from(trial % 3 == 2) * 2;
    let area = cells
        .iter()
        .map(|c| (c.size + P(gap, between)).area())
        .sum::<i32>();
    let pitch = cells.iter().map(|c| c.size.1 + between).sum::<i32>() as f64 / n as f64;
    let ratio = if matches!(job.objective.as_str(), "area" | "compact") {
        1.5
    } else {
        2.3
    };
    let ideal = (area as f64 / ratio).sqrt() / pitch;
    let lo = ((ideal * 0.55).ceil() as usize).max(1).min(n);
    let hi = ((ideal * 1.6).ceil() as usize).max(lo).min(n);
    let choices: Vec<_> = (lo..=hi).collect();
    let mut order = choices.clone();
    order.sort_by_key(|&k| ((k as f64 - ideal).abs() * 1000.) as i32);
    let shift = (trial / 2 + job.seed as usize) % choices.len();
    let mut num = order[if trial.is_multiple_of(2) { 0 } else { shift }];
    if let Some(limit) = job.max_interface {
        num = num.min(((limit + 2) as f64 / pitch).floor().max(1.) as usize);
    }
    if let Some(limit) = job.max_depth {
        num = num
            .max(((area as f64 / limit as f64) / pitch).ceil() as usize)
            .min(n);
    }
    let planner = Shelves {
        cells,
        job,
        weights: Weights::new(job, plan, cells),
        gap,
        between,
        start,
        end,
        min_h,
        phase: trial,
        partitioned,
    };
    let p = planner.optimize(levels, num, job.seed.wrapping_add(trial as u32));
    if p.size.area() > 120000 {
        return Err("区域超过可用网格".into());
    }
    Ok((p.pos, p.size))
}

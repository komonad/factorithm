//! Two adjacent consumers can share a producer in the intersection of
//! their reachable faces. Reflect identical upstream branches across the
//! same axis and assign transfer pads before asking for belt contacts.
use super::*;
use crate::synthesis::upstream::Allocation;

struct Branches {
    fork: Option<usize>,
    flanks: Vec<[usize; 2]>,
    radius: Vec<i32>,
}

impl Branches {
    fn new(plan: &Plan, a: &Allocation) -> Option<Self> {
        if a.outputs != 2 || a.units[..2].iter().any(|u| u.feed.len() > 1) {
            return None;
        }
        if a.units[0].feed != a.units[1].feed {
            return None;
        }
        let mut shared = Vec::new();
        let mut pairs = BTreeMap::<usize, [Option<usize>; 2]>::new();
        for i in 2..a.units.len() {
            let mut ends = a
                .edges
                .iter()
                .filter(|e| e.src == i)
                .map(|e| e.dst)
                .collect::<Vec<_>>();
            ends.sort_unstable();
            match ends.as_slice() {
                [0, 1] => shared.push(i),
                &[j] if j < 2 => {
                    if pairs.entry(a.units[i].step).or_default()[j]
                        .replace(i)
                        .is_some()
                    {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        if shared.len() > 1 {
            return None;
        }
        let fork = shared.first().copied();
        let flanks = pairs
            .into_values()
            .map(|[a, b]| Some([a?, b?]))
            .collect::<Option<Vec<_>>>()?;
        let radius = a
            .units
            .iter()
            .map(|u| {
                let m = &data().machines[&plan.processes[u.step].machine];
                (m.size % 2 == 1 && m.size_at(N) == P(m.size, m.size)).then_some(m.size / 2)
            })
            .collect::<Option<Vec<_>>>()?;
        (flanks.len() <= 2 - usize::from(fork.is_some())).then_some(Self {
            fork,
            flanks,
            radius,
        })
    }

    fn centers(&self, width: i32) -> Vec<Vec<P>> {
        let mut forms = Vec::new();
        let r = self.radius[0];
        // The assembly is symmetric about x=0. A common feed has to reach
        // both terminals. Otherwise the receiving faces determine the span.
        let limit = self.fork.map_or(width / 2 + 1, |j| r + self.radius[j]);
        for d in r + 1..=limit {
            let mut base = vec![P::default(); self.radius.len()];
            base[0] = P(-d, 0);
            base[1] = P(d, 0);
            if let Some(i) = self.fork {
                base[i] = P(0, -(r + self.radius[i] + 2));
            }
            let mut partial = vec![base];
            for &[l, h] in &self.flanks {
                let f = self.radius[l];
                let mut next = Vec::new();
                for prev in partial {
                    let mut put = |x: i32, y: i32| {
                        if x <= f {
                            return;
                        }
                        let p = P(x, y);
                        for (id, &q) in prev.iter().enumerate() {
                            if q == P::default() {
                                continue;
                            }
                            if (p.0 - q.0).abs().max((p.1 - q.1).abs()) <= self.radius[id] + f {
                                return;
                            }
                        }
                        let mut centers = prev.clone();
                        centers[l] = P(-x, y);
                        centers[h] = p;
                        next.push(centers);
                    };
                    for x in d - r - f..=d + r + f {
                        put(x, -(r + f + 2));
                    }
                    for y in -(r + f)..=0 {
                        put(d + r + f + 2, y);
                    }
                }
                partial = next;
            }
            forms.extend(partial);
        }
        forms.sort_by_key(|v| {
            let extent = v
                .iter()
                .zip(&self.radius)
                .map(|(p, &r)| p.0.abs() + r)
                .max()
                .unwrap();
            let front = v
                .iter()
                .zip(&self.radius)
                .map(|(p, &r)| r - p.1)
                .max()
                .unwrap();
            let pitch = v[1].0 * 2;
            let rows = v.iter().map(|p| p.1).collect::<BTreeSet<_>>().len();
            (
                (extent * 2 + 1).max(width * 2) * (2 * r + front + 2) + 2 * (pitch - width).abs(),
                rows,
            )
        });
        forms
    }
}

struct Terminals {
    positions: Vec<P>,
    edge: i32,
}

impl Terminals {
    fn new(f: &Face, count: usize) -> Self {
        let gap = if f.store { 3 } else { 1 };
        let top = f.size / 2 + 1 + gap;
        let height = dimensions(&f.device.entity, N).1;
        let first = -((count as i32 - 1) * f.width + 1) / 2;
        let positions = (0..count as i32)
            .map(|i| P(first + i * f.width, top + height / 2))
            .collect();
        Self {
            positions,
            edge: top + height,
        }
    }
    fn install(
        &self,
        f: &Face,
        plan: &Plan,
        policy: &Policy,
        b: &mut Block,
        centers: &[P],
        axis: i32,
    ) -> Option<()> {
        for &pos in &self.positions {
            put(&mut b.cell.board, f.device, pos, N).ok()?;
        }
        let per = 2 / self.positions.len();
        let rate = f.rate / per as f64;
        for (i, &src) in centers[..2].iter().enumerate() {
            let pos = self.positions[i / per];
            let lo = (src.0 - f.size / 2).max(pos.0 - f.width / 2);
            let hi = (src.0 + f.size / 2).min(pos.0 + (f.width - 1) / 2);
            let pads = weave::pads(
                &b.cell.board,
                lo..=hi,
                src.0 + src.0.signum() * axis,
                f.size / 2 + 1,
            );
            if f.store {
                f.buffer(&mut b.cell.board, plan, policy, &pads, rate, S)?;
            } else {
                hands::transfer(
                    &mut b.cell.board,
                    &pads,
                    S,
                    f.item,
                    rate / f.open,
                    policy,
                    None,
                )?;
            }
        }
        Some(())
    }

    /// Repeat the production face independently of the supply rails.
    /// A shared rail only needs enough throughput for the residual inputs.
    fn extend(
        &self,
        f: &Face,
        job: &Job,
        plan: &Plan,
        base: &Block,
        repeats: usize,
        trial: usize,
    ) -> Option<Vec<Block>> {
        let shared = job
            .design
            .get("shared_bank")
            .and_then(Value::as_bool)
            .unwrap_or(trial % 2 == 1);
        let exterior = shared
            && repeats.is_multiple_of(2)
            && job
                .design
                .get("outer_rails")
                .and_then(Value::as_bool)
                .unwrap_or(trial % 3 == 2);
        let rows = if shared && repeats.is_multiple_of(2) {
            2
        } else {
            1
        };
        let columns = if shared { repeats / rows } else { 1 };
        let mut group = base.clone();
        let mut ends = self.positions.clone();
        let aisle = if trial % 3 == 1 { 3 } else { 1 };
        let pitch = base.cell.size.0 + aisle;
        for i in 1..columns {
            let shift = P(pitch * i as i32, 0);
            append(&mut group, base.clone(), shift)?;
            ends.extend(self.positions.iter().map(|&p| p + shift));
        }
        if exterior {
            let size = dimensions(&f.device.entity, N);
            let mirrored = ends
                .iter()
                .rev()
                .map(|p| P(-p.0 - size.0 % 2, -p.1 - size.1 % 2))
                .collect::<Vec<_>>();
            let mut above = f.complete(
                job,
                plan,
                &turned(&group)?,
                &mirrored,
                -self.edge - 1,
                false,
                N,
            )?;
            let mut below = f.complete(job, plan, &group, &ends, self.edge, false, S)?;
            above.details["rail"] = json!(N);
            below.details["rail"] = json!(S);
            return Some(vec![above, below]);
        }
        let finished = f.complete(job, plan, &group, &ends, self.edge, rows == 2, S)?;
        Some(vec![finished; repeats / (rows * columns)])
    }
}

pub(super) fn bank(
    f: &Face,
    job: &Job,
    plan: &Plan,
    policy: &Policy,
    trial: usize,
    depth: usize,
) -> Option<Vec<Block>> {
    if f.sources > 2 || f.width < 2 {
        return None;
    }
    let count = if f.sources == 2 || depth > 1 { 1 } else { 2 };
    let repeats = (f.device.count as usize).checked_div(count)?;
    let ends = Terminals::new(f, count);
    let graphs = upstream::candidates(plan, policy, f.step, f.item, count as f64 * f.rate, 1);
    let mut families = BTreeMap::new();
    let mut classes = BTreeSet::new();
    for (slot, a) in graphs.into_iter().enumerate() {
        let Some(branches) = Branches::new(plan, &a) else {
            continue;
        };
        let key = (
            branches.fork.is_some(),
            a.units.iter().map(|u| u.step).collect::<Vec<_>>(),
        );
        if !classes.insert(key) {
            continue;
        }
        let shapes = branches.centers(f.width);
        let budget = if shapes.len() <= 16 { shapes.len() } else { 16 };
        for offset in 0..budget {
            let shape = (offset + (trial / 2) * budget) % shapes.len();
            let cs = &shapes[shape];
            let r = f.size / 2;
            let axes = if shapes.len() > 16 {
                vec![if trial % 2 == 0 { 0 } else { r }]
            } else {
                vec![0, -r, r]
            };
            for axis in axes {
                let Some(mut base) = plane::receiving(plan, policy, &a, cs, |b| {
                    ends.install(f, plan, policy, b, cs, axis)
                }) else {
                    continue;
                };
                f.provision(&mut base, 1);
                for j in 0..2 {
                    let phase = (trial + j) % 4;
                    let Some(group) = plane::ingress(base.clone(), plan, policy, &a, cs, phase)
                    else {
                        continue;
                    };
                    let size = group.cell.size;
                    let taps = group.cell.inputs.len() as i32;
                    let feeders = group
                        .cell
                        .board
                        .entities
                        .iter()
                        .filter(|e| e.name.ends_with("belt"))
                        .count() as i32;
                    let required = a.units[..a.outputs]
                        .iter()
                        .map(|u| u.feed.len())
                        .sum::<usize>();
                    let cost = size.area() + feeders + taps * size.0.min(size.1);
                    families
                        .entry((required, slot))
                        .or_insert_with(Vec::new)
                        .push((cost, shape, group));
                }
            }
        }
    }
    // Areas are comparable only for the same allocation. Each distinct
    // set of residual inputs has to compete after its suppliers are routed.
    if families.is_empty() {
        return None;
    }
    let n = families.len();
    for offset in 0..n {
        let options = families.values_mut().nth((trial + offset) % n)?;
        options.sort_by_key(|v| (v.0, v.1));
        let mut seen = BTreeSet::new();
        options.retain(|(_, shape, _)| seen.insert(*shape));
        let rank = (trial / n) % options.len().clamp(1, 5);
        for j in 0..options.len() {
            let b = &options[(rank + j) % options.len()].2;
            if let Some(blocks) = ends.extend(f, job, plan, b, repeats, trial) {
                return Some(blocks);
            }
        }
    }
    None
}

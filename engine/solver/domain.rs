//! Candidate coordinates are induced by the current contacts, available
//! clear rows and the requested envelope. Packing order is not a constraint.
use super::floor::{Floor, Placement, Prices, Proposal, Region, Target};
use crate::board::P;
use crate::plan::Job;
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct Stats {
    pub domains: usize,
    pub visited: usize,
    pub pruned: usize,
    pub complete: usize,
    pub solutions: usize,
    pub relax: bool,
    pub worker: Option<String>,
    pub sampled: u64,
    pub contributed: usize,
    pub invalid: usize,
    pub lowered: usize,
    pub error: Option<String>,
}

fn project(x: i32, length: i32, from: i32, to: i32) -> i32 {
    let span = from - length;
    if span <= 0 {
        return x;
    }
    ((i64::from(x) * i64::from(to - length) + i64::from(span / 2)) / i64::from(span)) as i32
}

pub(super) fn anchor(at: P, old: P, new: P) -> P {
    at + P((old.0 - new.0).div_euclid(2), (old.1 - new.1).div_euclid(2))
}

impl Prices {
    pub(super) fn new(job: &Job) -> Self {
        let [belts, pipes] = job.route_targets();
        Self {
            belt: if belts { 6 } else { 2 },
            pipe: if pipes { 8 } else { 3 },
            movement: if job.beacons { 9 } else { 3 },
        }
    }
}

impl Floor {
    fn moves(&self, size: P, focus: &[P], radius: i32) -> Vec<Vec<Placement>> {
        let delta = self.size - size;
        let mut domains = Vec::with_capacity(self.units.len());
        let mut neighbors = vec![BTreeSet::new(); self.units.len()];
        for n in &self.nets {
            if let Target::Peer(end) = n.to {
                let i = n.start.0;
                let j = end.0;
                if i != j {
                    neighbors[i].insert(j);
                    neighbors[j].insert(i);
                }
            }
        }
        for (i, u) in self.units.iter().enumerate() {
            let mut domain = Vec::new();
            let old = u.shapes[0].size;
            let target = P(
                project(u.at.0, old.0, self.size.0, size.0),
                project(u.at.1, old.1, self.size.1, size.1),
            );
            let near = focus.is_empty()
                || focus.iter().any(|p| {
                    let d = *p - u.at;
                    (-radius..=old.0 + radius).contains(&d.0)
                        && (-radius..=old.1 + radius).contains(&d.1)
                });
            let mut offsets = vec![target, u.at, u.at - delta];
            // A simultaneous shift can pass through an occupied position.
            for k in 1..=radius {
                for d in 0..4 {
                    offsets.push(target.step(d, k));
                }
            }
            if near && delta == P::default() {
                for &j in &neighbors[i] {
                    let neighbor = &self.units[j];
                    let corner = neighbor.at;
                    let far = corner + neighbor.shapes[0].size;
                    offsets.extend([
                        P(corner.0, target.1),
                        P(target.0, corner.1),
                        P(far.0 - old.0, target.1),
                        P(target.0, far.1 - old.1),
                    ]);
                    for gap in [1, 0] {
                        offsets.extend([
                            P(far.0 + gap, corner.1),
                            P(corner.0 - old.0 - gap, corner.1),
                            P(corner.0, far.1 + gap),
                            P(corner.0, corner.1 - old.1 - gap),
                        ]);
                    }
                }
            }
            for (n, p) in offsets.into_iter().enumerate() {
                for (shape, v) in u.shapes.iter().enumerate() {
                    if shape != 0 && (n > 0 || !near) {
                        continue;
                    }
                    let at = anchor(p, old, v.size);
                    domain.push(Placement { shape, at });
                }
            }
            domains.push(domain);
        }
        domains
    }

    fn envelopes(&self, job: &Job, round: usize, focus: &[P]) -> Vec<P> {
        let full = self.size;
        let excess = P(
            job.max_depth.map_or(0, |x| (full.0 - 2 - x).max(0)),
            job.max_interface.map_or(0, |x| (full.1 - x).max(0)),
        );
        let mut sizes = vec![full];
        if !focus.is_empty() {
            return sizes;
        }
        if excess != P::default() {
            sizes.push(full - P(excess.0.min(8), excess.1.min(8)));
        }
        let depth_first = match (excess.0, excess.1) {
            (0, 0) => match (job.max_depth.is_some(), job.max_interface.is_some()) {
                (true, false) => false,
                (false, true) => true,
                _ => full.0 >= full.1,
            },
            (x, y) => x >= y,
        };
        let larger = (2 + round.isqrt() as i32).min(6);
        let first = if depth_first { P(1, 0) } else { P(0, 1) };
        let second = P(1, 1) - first;
        sizes.extend([
            full - first,
            full - P(first.0 * larger, first.1 * larger),
            full - second,
            full - P(1, 1),
        ]);
        let mut seen = BTreeSet::new();
        sizes.retain(|&p| p.0 >= 5 && p.1 >= 3 && seen.insert(p));
        sizes
    }

    pub fn regions(&self, job: &Job, round: usize, heat: &[(P, i32)]) -> Vec<Region> {
        let prices = Prices::new(job);
        let focus = heat.iter().map(|&(p, _)| p).collect::<Vec<_>>();
        let mut regions = Vec::new();
        for size in self.envelopes(job, round, &focus) {
            let radius = if !heat.is_empty() {
                4
            } else if self.units.len() <= 20 {
                3
            } else {
                2
            };
            let choices = self.moves(size, &focus, radius);
            if let Some(region) = self.compile(size, choices, prices, heat) {
                regions.push(region);
            }
        }
        regions
    }

    pub fn propose(
        &self,
        job: &Job,
        round: usize,
        heat: &[(P, i32)],
        stats: &mut Stats,
    ) -> Vec<Proposal> {
        let mut result = Vec::new();
        for r in self.regions(job, round, heat) {
            result.extend(self.solve_region(job, &r, stats));
        }
        result
    }
    pub(super) fn solve_region(&self, job: &Job, r: &Region, stats: &mut Stats) -> Vec<Proposal> {
        let mut result = Vec::new();
        stats.domains += 1;
        // A fixed node budget makes a replay independent of host speed.
        let limit = (50000 / self.units.len().max(1)).clamp(560, 5000);
        let limit = limit.max(r.pads.len() + r.domains.len() + 1);
        let run = r.problem.project(4, limit, r.domains.len());
        #[cfg(not(target_arch = "wasm32"))]
        let run = augment(job, r, run, stats);
        let run = if stats.relax
            && !(run.exhausted && run.ranked.len() < 4)
            && r.domains.iter().filter(|v| v.len() > 1).count() >= 2
        {
            let mut run = run;
            let (n, candidates) = r.problem.relax(&run.ranked, job.seed, r.domains.len());
            let before = run.ranked.first().map(|s| s.cost);
            let count = run.ranked.len();
            run.ranked.extend(candidates);
            run.ranked.sort_unstable();
            run.ranked.dedup();
            stats.sampled += n;
            stats.contributed += run.ranked.len() - count;
            if run
                .ranked
                .first()
                .is_some_and(|s| before.is_none_or(|c| s.cost < c))
            {
                stats.lowered += 1;
            }
            run
        } else {
            run
        };
        stats.visited += run.visited;
        stats.pruned += run.pruned;
        stats.complete += usize::from(run.exhausted);
        for solution in run.ranked {
            let p = self.decode(r, &solution.values, solution.cost);
            if p.size == self.size && p.changes.is_empty() {
                continue;
            }
            stats.solutions += 1;
            result.push(p);
        }
        result
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn augment(
    job: &Job,
    r: &Region,
    mut run: super::finite::ResultSet,
    stats: &mut Stats,
) -> super::finite::ResultSet {
    let Some(worker) = &job.worker else {
        return run;
    };
    if stats.error.is_some()
        || (run.exhausted && run.ranked.len() < 4)
        || r.domains.iter().filter(|v| v.len() > 1).count() < 2
    {
        return run;
    }
    let before = run.ranked.first().map(|s| s.cost);
    match worker.propose(&r.problem, &run.ranked, job.seed) {
        Ok(c) => {
            stats.worker = Some(c.name);
            stats.sampled = stats.sampled.saturating_add(c.samples);
            stats.invalid += c.invalid;
            let count = run.ranked.len();
            run.ranked.extend(c.proposals);
            run.ranked.sort_unstable();
            run.ranked.dedup();
            stats.contributed += run.ranked.len() - count;
            if run
                .ranked
                .first()
                .is_some_and(|s| before.is_none_or(|old| s.cost < old))
            {
                stats.lowered += 1;
            }
        }
        Err(reason) => {
            stats.error = Some(reason);
        }
    }
    run
}

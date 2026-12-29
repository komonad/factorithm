//! A cut contracts one dimension by distributing the displacement across
//! production units and the beacon pads that couple them. The relative order
//! along the other axis is free to change in a separate pose neighbourhood.
use super::domain::Stats;
use super::finite::{BLOCKED, WIDTH};
use super::pressure::Pressure;
use super::floor::{Floor, Placement, Prices, Region, Shape};
use crate::{board::P, plan::Job};

fn reaches(p: P, c: P, side: i32) -> bool {
    let start = c - P(side / 2 + 4, side / 2 + 4);
    (p - start).inside(P(side + 8, side + 8))
}

fn nearby(a: P, b: P, dist: i32) -> bool {
    (a.0 - b.0).abs() < dist && (a.1 - b.1).abs() < dist
}

fn pad_cost(s: &Shape, at: P, pad: P, original: &Shape, home: P, origin: P) -> i32 {
    let q = pad - at;
    let z = origin - home;
    if q.0 < -6 || q.0 > s.size.0 + 6 || q.1 < -6 || q.1 > s.size.1 + 6 {
        if z.0 < -6 || z.0 > original.size.0 + 6 || z.1 < -6 || z.1 > original.size.1 + 6 {
            return 0;
        }
    } else if s.body.iter().chain(&s.clear).any(|&p| nearby(q, p, 2)) {
        return BLOCKED;
    }
    let mut lost = 0;
    let mut gain = 0;
    for (&(center, side, _), &(pos, _, _)) in original.beacon_load.iter().zip(&s.beacon_load) {
        match (reaches(z, center, side), reaches(q, pos, side)) {
            (true, false) => lost += 1,
            (false, true) => gain += 1,
            _ => {}
        }
    }
    70 * lost - 2 * gain
}

impl Floor {
    fn attach(&self, r: &mut Region, sources: &[P]) {
        let diff = self.size - r.size;
        for &pad in sources {
            let mut available = Vec::new();
            for dx in 0..=diff.0 {
                for dy in 0..=diff.1 {
                    let p = pad - P(dx, dy);
                    if p.0 >= 2 && p.0 < r.size.0 - 2 && p.1 >= 1 && p.1 < r.size.1 - 1 {
                        available.push(p);
                    }
                }
            }
            // Anchors outside the target box are released to the allocator.
            if available.is_empty() {
                continue;
            }
            let mut factors = Vec::new();
            let mut valid = vec![true; available.len()];
            for (i, choices) in r.domains.iter().enumerate() {
                let u = &self.units[i];
                let base = &u.shapes[0];
                let mut matrix = Vec::with_capacity(choices.len() * available.len());
                let mut possible = vec![false; available.len()];
                for choice in choices {
                    let s = &u.shapes[choice.shape];
                    for (j, &p) in available.iter().enumerate() {
                        let price = pad_cost(s, choice.at, p, base, u.at, pad);
                        possible[j] |= price != BLOCKED;
                        matrix.push(price);
                    }
                }
                for (v, ok) in valid.iter_mut().zip(possible) {
                    *v &= ok;
                }
                if matrix.iter().any(|&x| x != 0) {
                    factors.push((i, matrix));
                }
            }
            if !valid.iter().any(|v| *v) {
                continue;
            }
            let id = r.problem.variable(
                available
                    .iter()
                    .zip(valid)
                    .map(|(&p, ok)| if ok { p.distance(pad) } else { BLOCKED })
                    .collect(),
            );
            for (i, terms) in factors {
                r.problem.pair(i, id, terms);
            }
            for (j, other) in r.pads.iter().enumerate() {
                if !nearby(other[0], available[0], 4 + diff.0 + diff.1) {
                    continue;
                }
                let mut prices = Vec::new();
                for &left in other {
                    for &right in &available {
                        prices.push(if nearby(left, right, 3) { BLOCKED } else { 0 });
                    }
                }
                r.problem.pair(self.units.len() + j, id, prices);
            }
            r.pads.push(available);
        }
    }

    fn cut(&self, job: &Job, delta: P, pads: &[P], lock: &[P]) -> Option<Region> {
        let size = self.size - delta;
        // A support variable enumerates the Cartesian product of the
        // offsets on both axes in a single finite-domain bit mask.
        if size.0 < 4 || size.1 < 3 || delta.0 < 0 || delta.1 < 0
            || (i64::from(delta.0)+1)*(i64::from(delta.1)+1)>WIDTH as i64
        {
            return None;
        }
        let options = self
            .units
            .iter()
            .map(|u| {
                let mut v = Vec::new();
                let footprint = u.shapes[0].size;
                if lock.iter().any(|&p| {
                    let q = p - u.at;
                    q.0 >= -4 && q.0 <= footprint.0 + 4 && q.1 >= -4 && q.1 <= footprint.1 + 4
                }) {
                    return vec![Placement { at: u.at, shape: 0 }];
                }
                for dx in 0..=delta.0 {
                    for dy in 0..=delta.1 {
                        v.push(Placement {
                            shape: 0,
                            at: u.at - P(dx, dy),
                        });
                    }
                }
                v
            })
            .collect();
        let prices = Prices {
            movement: 2,
            ..Prices::new(job)
        };
        let mut r = self.compile(size, options, prices, &[])?;
        self.attach(&mut r, pads);
        Some(r)
    }

    /// Every orientation in this domain shares the original envelope.
    /// Different feed faces can turn over together without moving the body.
    fn faces(&self, job: &Job, pads: &[P]) -> Option<Region> {
        let choices = self
            .units
            .iter()
            .map(|u| {
                let base = u.shapes[0].size;
                u.shapes
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.size == base)
                    .map(|(shape, _)| Placement { at: u.at, shape })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let prices = Prices {
            movement: 28,
            ..Prices::new(job)
        };
        let mut r = self.compile(self.size, choices, prices, &[])?;
        self.attach(&mut r, pads);
        Some(r)
    }

    /// Restore the incident access corridor, then search for another
    /// cut of the same width. A blocked inlet need not fix the whole row.
    pub fn restore_access(
        &self,
        job: &Job,
        proposal: &super::floor::Proposal,
        pads: &[P],
        pressure: &Pressure,
        stats: &mut Stats,
    ) -> Vec<super::floor::Proposal> {
        if proposal.size == self.size {
            return Vec::new();
        }
        let lock=pressure.focus.iter().copied().collect::<Vec<_>>();
        let Some(r) = self.cut(job, self.size - proposal.size, pads, &lock) else {
            // A large resize can still be repaired around the actual
            // incident contacts. The tower allocator owns unpinned pads.
            return self.repair(job, proposal, pressure, stats);
        };
        self.solve_region(job, &r, stats)
    }

    pub fn supported(
        &self,
        job: &Job,
        round: usize,
        pads: &[P],
        stats: &mut Stats,
    ) -> Vec<super::floor::Proposal> {
        let mut results = Vec::new();
        for delta in [
            P(1, 0),
            P(0, 1),
            if round.is_multiple_of(2) {
                P(2, 0)
            } else {
                P(0, 2)
            },
        ] {
            if let Some(r) = self.cut(job, delta, pads, &[]) {
                results.extend(self.solve_region(job, &r, stats));
            }
        }
        if let Some(r) = self.faces(job, pads) {
            results.extend(self.solve_region(job, &r, stats));
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::floor::{Proposal,Unit};

    #[test]
    fn wide_two_axis_cut_reopens_contact_window_without_a_wide_pad_mask() {
        let at=P(8,5);
        let floor=Floor{
            size:P(60,48),nets:vec![],
            units:vec![Unit{id:0,at,shapes:vec![Shape{
                size:P(1,1),body:vec![P::default()],..Shape::default()
            }]}],
        };
        let job=Job::parse(r#"{"per_min":{"iron-plate":30}}"#).unwrap();
        let pads=[P(20,17)];
        let mut pressure=Pressure::default();
        pressure.focus.insert(at);
        let base=Proposal{size:P(48,40),changes:vec![],cost:0,pads:vec![]};
        assert!(floor.cut(&job,P(7,7),&pads,&[]).is_some());
        assert!(floor.cut(&job,floor.size-base.size,&pads,&[]).is_none());
        let mut stats=Stats::default();
        let next=floor.restore_access(&job,&base,&pads,&pressure,&mut stats);
        assert!(!next.is_empty());
        assert!(next.iter().all(|p|p.size==base.size && !p.changes.is_empty()));
    }
}

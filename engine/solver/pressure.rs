//! Negotiated costs live in production coordinates. Only the variables
//! incident to the reported conflict are reopened in a repair window.
use super::domain::Stats;
use super::floor::{Floor, Placement, Prices, Proposal};
use crate::board::{square, P};
use crate::fabric::Conflict;
use crate::plan::Job;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone)]
pub(crate) struct Pressure {
    pub focus: BTreeSet<P>,
    costs: BTreeMap<P, i32>,
}

impl Pressure {
    fn charge(&mut self, p: P, amount: i32) {
        let cost = self.costs.entry(p).or_default();
        *cost = cost.saturating_add(amount).min(2048);
    }

    pub fn conflict(&mut self, conflict: Conflict, by: P) {
        match conflict {
            Conflict::Unknown => {}
            Conflict::Boundary(p) | Conflict::Contact(p) => {
                self.focus.insert(p - by);
                self.charge(p - by, 320);
            }
            Conflict::Access { blocked, endpoint } => {
                self.focus.extend([blocked - by, endpoint - by]);
                self.charge(blocked - by, 350);
                self.charge(endpoint - by, 80);
            }
            Conflict::Path(points) => self.routes(points, by, 120),
            Conflict::Capacity(points) => self.routes(points, by, 65),
        }
    }

    pub fn routes(&mut self, points: impl IntoIterator<Item = P>, by: P, weight: i32) {
        for p in points.into_iter().take(48) {
            let p = p - by;
            self.focus.insert(p);
            self.charge(p, weight);
            for n in p.neighbors() {
                self.charge(n, weight / 3);
            }
        }
    }

    pub fn coverage(&mut self, sites: impl IntoIterator<Item = P>, by: P) {
        for p in sites.into_iter().take(16) {
            let p = p - by;
            self.focus.insert(p);
            for q in square(p, 11) {
                if q.distance(p) >= 3 {
                    self.charge(q, 4);
                }
            }
        }
    }

    pub fn protect(&mut self, pads: impl IntoIterator<Item = P>, by: P) {
        for p in pads {
            for q in square(p - by, 3) {
                self.charge(q, 16);
            }
        }
    }

    pub fn weights(&self) -> Vec<(P, i32)> {
        self.costs.iter().map(|(&p, &cost)| (p, cost)).collect()
    }
}

impl Floor {
    fn current(&self, proposal: &Proposal) -> Vec<Placement> {
        self.units
            .iter()
            .map(|u| {
                if let Some(m) = proposal.changes.iter().find(|m| m.id == u.id) {
                    Placement {
                        at: m.at,
                        shape: u.shapes.iter().position(|v| v.code == m.code).unwrap(),
                    }
                } else {
                    Placement { at: u.at, shape: 0 }
                }
            })
            .collect()
    }

    /// Distances are measured to occupied extents. A long production strip
    /// may block an entry at either end, far from the strip's centre.
    pub fn repair(
        &self,
        job: &Job,
        proposal: &Proposal,
        pressure: &Pressure,
        stats: &mut Stats,
    ) -> Vec<Proposal> {
        if pressure.focus.is_empty() {
            return Vec::new();
        }
        let current = self.current(proposal);
        let mut near = Vec::new();
        for (i, v) in current.iter().enumerate() {
            let size = self.units[i].shapes[v.shape].size;
            let d = pressure
                .focus
                .iter()
                .map(|&p| {
                    let q = p - v.at;
                    (-q.0).max(0).max(q.0 - size.0 + 1) + (-q.1).max(0).max(q.1 - size.1 + 1)
                })
                .min()
                .unwrap();
            if d <= 6 {
                near.push((d, i));
            }
        }
        near.sort_unstable();
        let mut domains = current.iter().map(|v| vec![*v]).collect::<Vec<_>>();
        for &(d, i) in near.iter().take(10) {
            let options = &mut domains[i];
            let unit = &self.units[i];
            let v = current[i];
            options.push(Placement {
                at: unit.at,
                shape: 0,
            });
            for dist in 1..=if d <= 2 { 4 } else { 2 } {
                for dir in 0..4 {
                    options.push(Placement {
                        at: v.at.step(dir, dist),
                        ..v
                    });
                }
            }
            for (shape, s) in unit.shapes.iter().enumerate() {
                if shape == v.shape {
                    continue;
                }
                let at = super::domain::anchor(v.at, unit.shapes[v.shape].size, s.size);
                options.push(Placement { shape, at });
                if d <= 2 {
                    for next in at.neighbors() {
                        options.push(Placement { shape, at: next });
                    }
                }
            }
        }
        let prices = Prices::new(job);
        let Some(r) = self.compile(proposal.size, domains, prices, &pressure.weights()) else {
            return Vec::new();
        };
        self.solve_region(job, &r, stats)
            .into_iter()
            .filter(|p| p.changes != proposal.changes)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::floor::{Shape, Unit};

    #[test]
    fn an_access_conflict_in_a_translated_frame_only_reopens_nearby_units() {
        let sizes = [P(5, 3), P(20, 3)];
        let floor = Floor {
            size: P(30, 9),
            nets: vec![],
            units: sizes
                .into_iter()
                .enumerate()
                .map(|(id, at)| Unit {
                    id,
                    at,
                    shapes: vec![Shape {
                        size: P(1, 1),
                        body: vec![P(0, 0)],
                        ..Shape::default()
                    }],
                })
                .collect(),
        };
        let p = Proposal {
            size: floor.size,
            changes: Vec::new(),
            cost: 0,
            pads: Vec::new(),
        };
        let job = Job::parse(r#"{"per_min":{"iron-plate":30}}"#).unwrap();
        let mut pressure = Pressure::default();
        let by = P(9, 20);
        pressure.conflict(
            Conflict::Access {
                blocked: sizes[0] + by,
                endpoint: sizes[0] + by + P(1, 0),
            },
            by,
        );
        let repairs = floor.repair(&job, &p, &pressure, &mut Stats::default());
        assert!(!repairs.is_empty());
        for r in repairs {
            assert_eq!(r.changes.len(), 1);
            assert_eq!(r.changes[0].id, 0);
            assert_ne!(r.changes[0].at, sizes[0]);
        }
    }
}

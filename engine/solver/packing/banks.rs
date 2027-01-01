//! A consuming bank fixes a long edge but leaves parts of its footprint
//! available for its suppliers. Derive trial boxes from that edge and
//! the projected depth of the remaining production units.
use super::*;
use crate::solver::floor::Move;

impl Floor {
    fn bank_boxes(&self, job: &Job, round: usize) -> Vec<P> {
        let mut mass = 0;
        let mut extent = P::default();
        let mut main = 0;
        let mut support = 0;
        for u in &self.units {
            let s = &u.shapes[0];
            let sites = s.beacon_load.iter().map(|q| q.2).sum::<usize>();
            let tiles = (s.body.len() + clear(s).len() + sites * 9 / 2) as i32;
            mass += tiles;
            let size = s.size;
            let footprint = tiles.max(size.area());
            if footprint > main {
                support = support.max(extent.0.min(extent.1));
                extent = size;
                main = footprint;
            } else {
                support = support.max(size.0.min(size.1));
            }
        }
        if main * 2 < mass || extent.area() == 0 {
            return self.free_boxes(job, round);
        }
        let long = extent.0.max(extent.1);
        let short = extent.0.min(extent.1);
        let mut boxes = Vec::new();
        let scale = if job.beacons { 3 } else { 1 };
        for n in 0..4 {
            let side = n % 2;
            let phase = (round / 2 + n / 2) % 3;
            let border = scale + phase as i32;
            let (span, depth) = if side == 0 {
                (long, short)
            } else {
                (short, long)
            };
            let span = span + border + phase as i32;
            let min_area = (mass * (5 + phase as i32) + 3) / 4;
            let depth = (depth + support + border).max((min_area + span - 1) / span);
            let (width, height) = if (round + n) % 2 == 0 {
                (span, depth)
            } else {
                (depth, span)
            };
            let size = P(
                width.min(job.max_depth.unwrap_or(width)) + 2,
                height.min(job.max_interface.unwrap_or(height)),
            );
            if crate::fabric::check_grid(size).is_ok()
                && size.area() >= mass
                && !boxes.contains(&size)
            {
                boxes.push(size);
            }
        }
        boxes
    }

    pub(crate) fn interlock(&self, job: &Job, round: usize) -> Vec<Proposal> {
        if self.units.is_empty() || !self.global_window() {
            return vec![];
        }
        let plane = Plane::new(self);
        let mut out = Vec::new();
        for (i, size) in self.bank_boxes(job, round).into_iter().take(3).enumerate() {
            let mut beam = plane.beam(size, round * 7 + i, 5);
            beam.sort_by_key(|s| s.cost + plane.service(s, size));
            for state in beam.into_iter().take(3) {
                let changes = self
                    .units
                    .iter()
                    .zip(&state.placements)
                    .map(|(u, p)| {
                        let p = p.as_ref().unwrap();
                        Move {
                            id: u.id,
                            code: u.shapes[p.shape].code,
                            at: p.at,
                        }
                    })
                    .collect();
                out.push(Proposal {
                    size,
                    changes,
                    cost: state.cost + plane.service(&state, size),
                    pads: Vec::new(),
                });
            }
        }
        out.sort_by_key(|p| p.cost + i64::from(p.size.area()));
        out
    }
}

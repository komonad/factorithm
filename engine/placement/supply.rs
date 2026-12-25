//! Transport bounds for loads recovered at fixed locations on a production floor.

use super::{Pin, P};
use crate::catalog::Map;

/// Lateral sources are relative to the inlet edge. Sources below the
/// manufacturing floor are relative to its bottom right corner.
#[derive(Clone, Default)]
pub(crate) struct Sources {
    pub ports: Map<Vec<Pin>>,
    pub size: P,
    pub lateral: bool,
}

impl Sources {
    pub fn pins(&self, item: &str, size: P) -> Vec<P> {
        self.ports
            .get(item)
            .into_iter()
            .flatten()
            .map(|p| {
                P(
                    if self.lateral { p.p.0 } else { size.0 + p.p.0 },
                    if !self.lateral && p.d == crate::board::N {
                        size.1 + p.p.1
                    } else {
                        p.p.1
                    },
                )
            })
            .collect()
    }
}

#[derive(Clone)]
pub(super) struct Transport {
    fixed: Vec<P>,
    // Rates are measured in full belts. Negative values supply a moving inlet.
    pins: Vec<(usize, P, f64)>,
    cuts: Vec<(i32, f64)>,
    total: f64,
    weight: f64,
}

impl Transport {
    pub fn new(fixed: Vec<P>, weight: f64) -> Self {
        Self {
            fixed,
            pins: Vec::new(),
            cuts: Vec::new(),
            total: 0.,
            weight,
        }
    }
    pub fn add(&mut self, owner: usize, delta: P, q: f64) {
        self.pins.push((owner, delta, q));
        self.total += q;
    }
    /// Across any cut, at least ceil(abs(net flow) / belt capacity)
    /// belts must cross. Summing the horizontal and vertical projections
    /// bounds the length before accounting for bends and obstacles.
    pub fn score(&mut self, positions: &[(i32, i32)]) -> f64 {
        let mut sum = 0.;
        for axis in 0..2 {
            self.cuts.clear();
            if !self.fixed.is_empty() {
                let q = -self.total / self.fixed.len() as f64;
                self.cuts.extend(
                    self.fixed
                        .iter()
                        .map(|p| (if axis == 0 { p.0 } else { p.1 }, q)),
                );
            }
            self.cuts.extend(self.pins.iter().map(|&(i, p, rate)| {
                let (x, y) = positions[i];
                (if axis == 0 { x + p.0 } else { y + p.1 }, rate)
            }));
            self.cuts.sort_unstable_by_key(|v| v.0);
            let mut crossed: f64 = 0.;
            for pair in self.cuts.windows(2) {
                crossed += pair[0].1;
                let distance = pair[1].0 - pair[0].0;
                sum += f64::from(distance) * (crossed.abs() - crate::plan::EPS).ceil();
            }
        }
        sum * self.weight
    }
}

#[test]
fn crossings_cancel_only_for_balanced_local_pairs() {
    let mut t = Transport::new(vec![], 1.);
    for i in 0..4 {
        t.add(i, P(0, 0), if i % 2 == 0 { 0.75 } else { -0.75 });
    }
    let near = t.score(&[(0, 0), (0, 1), (10, 0), (10, 1)]);
    let far = t.score(&[(0, 0), (10, 0), (0, 1), (10, 1)]);
    assert!(near > 0. && far > 9. * near);
    let mut fixed = Transport::new(vec![P(1, 0), P(8, 0)], 1.);
    fixed.add(0, P(1, 0), 1.);
    fixed.add(1, P(0, 0), 1.);
    assert_eq!(fixed.score(&[(0, 0), (8, 0)]), 0.);
    assert!(fixed.score(&[(0, 0), (10, 0)]) > 0.);
}

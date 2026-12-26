//! Min-conflicts proposals for finite placement domains. A run can cross
//! forbidden tuples. Only exact, fully checked assignments leave this module.
use super::{Model, Solution, BLOCKED, WIDTH};

const SWEEPS: u32 = 10;

fn mix(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}

impl Model {
    fn chain(&self, hints: &[Solution], seed: u32, sample: u32) -> Option<Solution> {
        let n = self.domains.len();
        let start = mix(seed ^ (sample + 1).wrapping_mul(0x9e3779b9));
        let mut state = Vec::with_capacity(n);
        for (i, d) in self.domains.iter().enumerate() {
            if d.is_empty() {
                return None;
            }
            let x = mix(start.wrapping_add(i as u32));
            let value =
                if !hints.is_empty() && !sample.is_multiple_of(3) && (x >> 16) % 8 > sample % 4 {
                    hints[sample as usize % hints.len()].values[i]
                } else {
                    x as usize % d.len()
                };
            state.push(value);
        }
        let mut costs = [0i64; WIDTH];
        for pass in 0..SWEEPS {
            let order = mix(start.wrapping_add(pass));
            let penalty = if pass + 2 >= SWEEPS {
                1 << 27
            } else {
                48 << pass
            };
            let noise = if pass + 2 >= SWEEPS {
                0
            } else {
                (16 << (sample % 5)) / (1 + pass)
            };
            let cost = |q: i32| if q == BLOCKED { penalty } else { i64::from(q) };
            for j in 0..n {
                let step = if order & 1 != 0 { j } else { n - 1 - j };
                let i = ((order >> 1) as usize + step) % n;
                let domain = &self.domains[i];
                if domain.len() <= 1 {
                    continue;
                }
                let prices = &mut costs[..domain.len()];
                for ((v, &q), k) in prices.iter_mut().zip(domain).zip(0u32..) {
                    *v = cost(q);
                    if noise > 0 {
                        let r = mix(order ^ ((i as u32).wrapping_mul(65537).wrapping_add(k)));
                        *v += i64::from(r % (noise + 1));
                    }
                }
                for edge in &self.incident[i] {
                    let other = state[edge.other];
                    let f = &self.factors[edge.factor];
                    let (mut at, stride) = if edge.reverse {
                        (other * f.stride, 1)
                    } else {
                        (other, f.stride)
                    };
                    for price in &mut *prices {
                        *price += cost(f.prices[at]);
                        at += stride;
                    }
                }
                state[i] = prices.iter().enumerate().min_by_key(|p| p.1)?.0;
            }
        }
        self.cost(&state).map(|cost| Solution {
            cost,
            values: state,
        })
    }

    pub(crate) fn relax(
        &self,
        hints: &[Solution],
        seed: u32,
        primary: usize,
    ) -> (u64, Vec<Solution>) {
        let work = self
            .domains
            .iter()
            .zip(&self.incident)
            .map(|(d, arcs)| d.len() * (1 + arcs.len()))
            .sum::<usize>();
        if work == 0 || self.domains.len() > 8192 {
            return (0, Vec::new());
        }
        let count = (350_000 / work).clamp(12, 192) as u32;
        let mut samples = (0..count)
            .filter_map(|i| self.chain(hints, seed, i))
            .collect::<Vec<_>>();
        samples.sort_unstable();
        let mut seen = std::collections::BTreeSet::new();
        samples.retain(|p| seen.insert(p.values[..primary].to_vec()));
        let mut kept = samples.drain(..samples.len().min(4)).collect::<Vec<_>>();
        // Distinct arm faces survive even when auxiliary tower choices vary.
        while kept.len() < 16 && !samples.is_empty() {
            let best = samples
                .iter()
                .enumerate()
                .max_by_key(|(i, p)| {
                    let distance = kept
                        .iter()
                        .map(|q| {
                            p.values[..primary]
                                .iter()
                                .zip(&q.values)
                                .filter(|(a, b)| a != b)
                                .count()
                        })
                        .min();
                    (distance, std::cmp::Reverse(*i))
                })
                .unwrap()
                .0;
            kept.push(samples.remove(best));
        }
        (u64::from(count), kept)
    }
}

#[test]
fn conflict_cost_can_relax_but_illegal_assignments_do_not_escape() {
    let mut model = Model::default();
    model.variable(vec![4, 0]);
    model.variable(vec![2, 1, 7]);
    model.pair(0, 1, vec![0, 4, BLOCKED, BLOCKED, 0, BLOCKED]);
    let (n, proposals) = model.relax(&[], 49, 2);
    assert!(n > 0);
    assert_eq!(proposals[0].cost, 1);
    assert_eq!((n, proposals), model.relax(&[], 49, 2));
    model.pair(0, 1, vec![BLOCKED; 6]);
    assert!(model.relax(&[], 49, 2).1.is_empty());
}

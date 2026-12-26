//! A finite domain per decision. Costs on a pair are conditional on both
//! choices. A missing support is a hard conflict, never a high score.
use std::cmp::Reverse;

pub(crate) const BLOCKED: i32 = i32::MAX;
pub(crate) const WIDTH: usize = u64::BITS as usize;

#[derive(Default, Clone)]
pub(crate) struct Model {
    domains: Vec<Vec<i32>>,
    factors: Vec<Factor>,
    // Both orientations of each relation carry support masks. The cost
    // table has just one copy even when both variables have 64 options.
    incident: Vec<Vec<Arc>>,
}

#[derive(Clone)]
struct Factor {
    ends: [usize; 2],
    prices: Vec<i32>,
    stride: usize,
}

#[derive(Clone)]
struct Arc {
    other: usize,
    supports: Vec<u64>,
    factor: usize,
    reverse: bool,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Solution {
    pub cost: i64,
    pub values: Vec<usize>,
}

#[derive(Default)]
pub(crate) struct ResultSet {
    pub ranked: Vec<Solution>,
    pub visited: usize,
    pub pruned: usize,
    pub exhausted: bool,
}

fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let i = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(i)
    })
}

impl Model {
    pub fn variable(&mut self, unary: Vec<i32>) -> usize {
        assert!(unary.len() <= WIDTH);
        let index = self.domains.len();
        self.domains.push(unary);
        self.incident.push(Vec::new());
        index
    }

    pub fn pair(&mut self, a: usize, b: usize, prices: Vec<i32>) {
        assert_ne!(a, b);
        let (w, h) = (self.domains[b].len(), self.domains[a].len());
        assert_eq!(prices.len(), w * h);
        if prices.iter().all(|&v| v == 0) {
            return;
        }
        let mut rows = vec![0; h];
        let mut cols = vec![0; w];
        for (i, row) in rows.iter_mut().enumerate() {
            for (j, col) in cols.iter_mut().enumerate() {
                if prices[i * w + j] != BLOCKED {
                    *row |= 1 << j;
                    *col |= 1 << i;
                }
            }
        }
        let factor = self.factors.len();
        self.factors.push(Factor {
            ends: [a, b],
            prices,
            stride: w,
        });
        self.incident[a].push(Arc {
            other: b,
            supports: rows,
            factor,
            reverse: false,
        });
        self.incident[b].push(Arc {
            other: a,
            supports: cols,
            factor,
            reverse: true,
        });
    }

    fn masks(&self) -> Vec<u64> {
        self.domains
            .iter()
            .map(|v| {
                v.iter()
                    .enumerate()
                    .filter(|(_, c)| **c != BLOCKED)
                    .fold(0, |m, (i, _)| m | (1u64 << i))
            })
            .collect()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn encode(&self, hints: &[Solution], seed: u32) -> Result<Vec<u8>, String> {
        #[derive(serde::Serialize)]
        struct Request<'a> {
            seed: u32,
            blocked: i32,
            unary: &'a [Vec<i32>],
            pairs: Vec<(usize, usize, &'a [i32])>,
            hints: Vec<&'a [usize]>,
        }
        let problem = Request {
            seed,
            blocked: BLOCKED,
            unary: &self.domains,
            pairs: self
                .factors
                .iter()
                .map(|f| (f.ends[0], f.ends[1], f.prices.as_slice()))
                .collect(),
            hints: hints.iter().map(|s| s.values.as_slice()).collect(),
        };
        let mut body = serde_json::to_vec(&problem).map_err(|e| e.to_string())?;
        body.push(b'\n');
        Ok(body)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn cost(&self, values: &[usize]) -> Option<i64> {
        if values.len() != self.domains.len() {
            return None;
        }
        let price = |x: i32| (x != BLOCKED).then_some(i64::from(x));
        let mut cost = 0;
        for (domain, &v) in self.domains.iter().zip(values) {
            cost += price(*domain.get(v)?)?;
        }
        for f in &self.factors {
            cost += price(f.prices[values[f.ends[0]] * f.stride + values[f.ends[1]]])?;
        }
        Some(cost)
    }

    #[cfg(test)]
    pub fn solve(&self, count: usize, budget: usize) -> ResultSet {
        self.project(count, budget, self.domains.len())
    }

    /// Keep one minimum-price auxiliary assignment per primary tuple.
    pub fn project(&self, count: usize, budget: usize, primary: usize) -> ResultSet {
        assert!(primary <= self.domains.len());
        let mut state = State {
            model: self,
            masks: self.masks(),
            trail: Vec::new(),
            queue: Vec::new(),
            pending: vec![false; self.domains.len()],
            count,
            primary,
            budget,
            result: ResultSet {
                exhausted: true,
                ..Default::default()
            },
        };
        if count == 0 || state.masks.contains(&0) {
            return state.result;
        }
        for i in 0..self.domains.len() {
            state.push(i);
        }
        state.branch();
        state.result
    }
}

struct State<'a> {
    model: &'a Model,
    masks: Vec<u64>,
    trail: Vec<(usize, u64)>,
    queue: Vec<usize>,
    pending: Vec<bool>,
    count: usize,
    primary: usize,
    budget: usize,
    result: ResultSet,
}

struct Decision {
    variable: usize,
    top: usize,
    choices: std::vec::IntoIter<usize>,
}

impl State<'_> {
    fn push(&mut self, i: usize) {
        if !std::mem::replace(&mut self.pending[i], true) {
            self.queue.push(i);
        }
    }

    fn narrow(&mut self, i: usize, domain: u64) {
        self.trail
            .push((i, std::mem::replace(&mut self.masks[i], domain)));
        self.push(i);
    }

    fn restore(&mut self, top: usize) {
        for (i, mask) in self.trail.drain(top..).rev() {
            self.masks[i] = mask;
        }
        for i in self.queue.drain(..) {
            self.pending[i] = false;
        }
    }

    fn propagate(&mut self) -> bool {
        while let Some(i) = self.queue.pop() {
            self.pending[i] = false;
            for edge in &self.model.incident[i] {
                let old = self.masks[edge.other];
                let mut support = 0;
                for x in bits(self.masks[i]) {
                    support |= edge.supports[x];
                    if support & old == old {
                        break;
                    }
                }
                let valid = old & support;
                if valid == 0 {
                    return false;
                }
                if old != valid {
                    self.narrow(edge.other, valid);
                }
            }
        }
        true
    }

    // Charge each factor once, to its endpoint with the smaller domain.
    // Conditional minima over the other endpoint are admissible even if
    // the minimizers of two different factors cannot coexist.
    fn choices(&self, i: usize, cost: &mut [i64; WIDTH]) {
        let dim = (self.masks[i].count_ones(), i);
        for x in bits(self.masks[i]) {
            cost[x] = i64::from(self.model.domains[i][x]);
        }
        for arc in &self.model.incident[i] {
            let j = arc.other;
            if dim > (self.masks[j].count_ones(), j) {
                continue;
            }
            let f = &self.model.factors[arc.factor];
            debug_assert_eq!(f.ends[usize::from(arc.reverse)], i);
            for x in bits(self.masks[i]) {
                let (offset, step) = if arc.reverse {
                    (x, f.stride)
                } else {
                    (x * f.stride, 1)
                };
                let min = bits(self.masks[j] & arc.supports[x])
                    .map(|y| f.prices[offset + step * y])
                    .min()
                    .unwrap();
                cost[x] += i64::from(min);
            }
        }
    }

    // Keep the trail cursors on the heap. A long production line can
    // introduce hundreds of independent beacon decisions.
    fn branch(&mut self) {
        let mut stack = Vec::new();
        loop {
            if let Some(d) = self.expand() {
                stack.push(d);
            }
            if !self.result.exhausted {
                return;
            }
            loop {
                let Some(d) = stack.last_mut() else {
                    return;
                };
                self.restore(d.top);
                if let Some(x) = d.choices.next() {
                    self.narrow(d.variable, 1 << x);
                    break;
                }
                stack.pop();
            }
        }
    }

    fn expand(&mut self) -> Option<Decision> {
        if self.result.visited >= self.budget {
            self.result.exhausted = false;
            return None;
        }
        self.result.visited += 1;
        if !self.propagate() {
            self.result.pruned += 1;
            return None;
        }
        let mut next = None;
        let mut bound = 0i64;
        let mut cost = [0; WIDTH];
        for (i, &mask) in self.masks.iter().enumerate() {
            self.choices(i, &mut cost);
            bound += bits(mask).map(|x| cost[x]).min().unwrap();
            let rank = (
                i >= self.primary,
                mask.count_ones(),
                Reverse(self.model.incident[i].len()),
                i,
            );
            if rank.1 > 1 && next.is_none_or(|v| rank < v) {
                next = Some(rank);
            }
        }
        let ranked = &mut self.result.ranked;
        if ranked.len() == self.count && bound > ranked[self.count - 1].cost {
            self.result.pruned += 1;
            return None;
        }
        if next.is_none_or(|(secondary, ..)| secondary) && self.primary < self.masks.len() {
            let lower = || self.masks.iter().map(|m| m.trailing_zeros() as usize);
            if ranked.iter().any(|s| {
                lower()
                    .take(self.primary)
                    .eq(s.values[..self.primary].iter().copied())
                    && (bound > s.cost
                        || (bound == s.cost && !lower().cmp(s.values.iter().copied()).is_lt()))
            }) {
                self.result.pruned += 1;
                return None;
            }
        }
        let Some((_, _, _, i)) = next else {
            let solution = Solution {
                cost: bound,
                values: self
                    .masks
                    .iter()
                    .map(|m| m.trailing_zeros() as usize)
                    .collect(),
            };
            if self.primary < solution.values.len() {
                ranked.retain(|s| s.values[..self.primary] != solution.values[..self.primary]);
            }
            let at = ranked.partition_point(|s| s < &solution);
            if at < self.count {
                ranked.insert(at, solution);
                ranked.truncate(self.count);
            }
            return None;
        };
        self.choices(i, &mut cost);
        let mut order = bits(self.masks[i]).collect::<Vec<_>>();
        order.sort_unstable_by_key(|&x| (cost[x], x));
        Some(Decision {
            variable: i,
            top: self.trail.len(),
            choices: order.into_iter(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_domain_and_last_bit() {
        let mut m = Model::default();
        let a = m.variable(vec![0; 64]);
        let b = m.variable(vec![2]);
        let mut support = vec![BLOCKED; 64];
        support[63] = 4;
        m.pair(a, b, support);
        let r = m.solve(3, 1);
        assert!(r.exhausted);
        assert_eq!(
            r.ranked,
            [Solution {
                cost: 6,
                values: vec![63, 0]
            }]
        );
        m.variable(vec![]);
        assert!(m.solve(1, 3).ranked.is_empty());
    }
    #[test]
    fn a_budget_is_not_an_infeasibility_proof() {
        let mut m = Model::default();
        for _ in 0..5 {
            m.variable(vec![0, 0]);
        }
        let r = m.solve(1, 1);
        assert!(r.ranked.is_empty() && !r.exhausted);
        let r = m.solve(1, 6);
        assert_eq!(r.ranked[0].values, vec![0; 5]);
        assert!(!r.exhausted);
    }
    #[test]
    fn top_k_matches_exhaustive_search_with_negative_prices_and_conflicts() {
        let mut seed = 27u32;
        let mut price = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            if seed.is_multiple_of(7) {
                BLOCKED
            } else {
                (seed % 41) as i32 - 18
            }
        };
        for _ in 0..160 {
            let mut m = Model::default();
            for n in [3, 4, 2, 5, 2] {
                m.variable((0..n).map(|_| price()).collect());
            }
            for (a, b) in [(4, 1), (0, 1), (2, 3), (3, 1), (4, 3), (0, 2), (4, 1)] {
                let n = m.domains[a].len() * m.domains[b].len();
                m.pair(a, b, (0..n).map(|_| price()).collect());
            }
            let mut exact = Vec::new();
            for mut index in 0..240 {
                let values = m
                    .domains
                    .iter()
                    .map(|d| {
                        let v = index % d.len();
                        index /= d.len();
                        v
                    })
                    .collect::<Vec<_>>();
                let prices = m
                    .domains
                    .iter()
                    .zip(&values)
                    .map(|(d, &x)| d[x])
                    .chain(m.factors.iter().map(|f| {
                        let [a, b] = f.ends;
                        f.prices[values[a] * f.stride + values[b]]
                    }))
                    .collect::<Vec<_>>();
                if !prices.contains(&BLOCKED) {
                    exact.push(Solution {
                        cost: prices.into_iter().map(i64::from).sum(),
                        values,
                    });
                }
            }
            exact.sort();
            for primary in [0, 1, 3, 4] {
                let mut seen = std::collections::BTreeSet::new();
                let want = exact
                    .iter()
                    .filter(|s| seen.insert(&s.values[..primary]))
                    .take(6)
                    .collect::<Vec<_>>();
                let result = m.project(6, usize::MAX, primary);
                assert!(result.exhausted);
                assert_eq!(result.ranked.iter().collect::<Vec<_>>(), want);
            }
            exact.truncate(6);
            let result = m.solve(6, usize::MAX);
            assert!(result.exhausted);
            assert_eq!(result.ranked, exact);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn submitted_assignments_are_scored_locally() {
    let mut model = Model::default();
    let a = model.variable(vec![3, 4, BLOCKED]);
    let b = model.variable(vec![-9, 8]);
    model.pair(b, a, vec![2, BLOCKED, 1, 7, 8, 9]);
    assert_eq!(model.cost(&[0, 0]), Some(-4));
    assert_eq!(model.cost(&[1, 1]), Some(20));
    for bad in [
        &[1, 0][..],
        &[2, 1],
        &[3, 0],
        &[0, usize::MAX],
        &[1],
        &[1, 1, 1],
    ] {
        assert_eq!(model.cost(bad), None);
    }
    let solution = model.solve(2, 100);
    let wire: serde_json::Value =
        serde_json::from_slice(&model.encode(&solution.ranked, 19).unwrap()).unwrap();
    assert_eq!(wire["hints"][0], serde_json::json!([0, 0]));
    assert_eq!(wire["pairs"][0][2][1], BLOCKED);
}

#[cfg(test)]
#[test]
fn equal_cost_beacon_assignments_do_not_evict_alternative_machine_placements() {
    let mut m = Model::default();
    m.variable(vec![0, 2, 4]);
    m.variable(vec![0, 0, 0]);
    m.variable(vec![0, 0, 0]);
    m.pair(0, 2, vec![4, 0, 0, 0, 1, 1, 0, 0, 0]);
    let result = m.project(3, 200, 1);
    assert!(result.exhausted);
    assert_eq!(
        result
            .ranked
            .into_iter()
            .map(|s| (s.cost, s.values))
            .collect::<Vec<_>>(),
        [(0, vec![0, 0, 1]), (2, vec![1, 0, 0]), (4, vec![2, 0, 0])]
    );
}

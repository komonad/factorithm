//! Two-phase simplex for the small material-balance problems in a browser worker.
//! The dictionary stores only non-basic columns plus one right-hand side.

const TOL: f64 = 1e-9;
const INFEASIBLE: &str = "原料、配方和产量约束无法同时满足，检查外供上限和副产品去向";

struct Dictionary {
    rows: Vec<Vec<f64>>,
    basic: Vec<usize>,
    nonbasic: Vec<usize>,
    artificial: usize,
}

impl Dictionary {
    fn pivot(&mut self, leave: usize, enter: usize) {
        let row = &mut self.rows[leave];
        let k = 1.0 / row[enter];
        row[enter] = 1.0;
        for x in row.iter_mut() {
            *x *= k;
        }
        let pivot = row.clone();
        for (i, other) in self.rows.iter_mut().enumerate() {
            if i == leave {
                continue;
            }
            let multiple = other[enter];
            if multiple == 0.0 {
                continue;
            }
            for (x, y) in other.iter_mut().zip(&pivot) {
                *x -= multiple * y;
            }
            other[enter] = -multiple * k;
        }
        std::mem::swap(&mut self.basic[leave], &mut self.nonbasic[enter]);
    }

    fn optimize(&mut self, objective: usize) -> Result<(), String> {
        let rhs = self.nonbasic.len();
        for iteration in 0..10000 {
            let cost = &self.rows[objective];
            // Prefer a steep descent, switching to Bland's ordering for prolonged degeneracy.
            let entering = (0..rhs)
                .filter(|&j| self.nonbasic[j] != self.artificial && cost[j] < -TOL)
                .min_by(|&a, &b| {
                    let bland = self.nonbasic[a].cmp(&self.nonbasic[b]);
                    if iteration > 4 * (rhs + self.basic.len()) {
                        bland
                    } else {
                        cost[a].total_cmp(&cost[b]).then(bland)
                    }
                });
            let Some(j) = entering else { return Ok(()) };
            let mut best = f64::INFINITY;
            let mut leave = None;
            for (i, row) in self.rows[..self.basic.len()].iter().enumerate() {
                if row[j] <= TOL {
                    continue;
                }
                let limit = row[rhs].max(0.) / row[j];
                if limit < best - 1e-13
                    || ((limit - best).abs() <= 1e-13
                        && leave.is_some_and(|at| self.basic[i] < self.basic[at]))
                {
                    best = limit;
                    leave = Some(i);
                }
            }
            self.pivot(leave.ok_or("物料规划目标无界")?, j);
        }
        Err("物料平衡迭代未收敛".into())
    }
}

/// Minimize c·x subject to A·x ≤ b and nonnegative activity rates.
pub fn minimum(cost: &[f64], constraints: Vec<(Vec<f64>, f64)>) -> Result<Vec<f64>, String> {
    let n = cost.len();
    let m = constraints.len();
    let mut rows = Vec::with_capacity(m + 2);
    for (mut a, b) in constraints {
        debug_assert_eq!(a.len(), n);
        a.extend([-1.0, b]);
        rows.push(a);
    }
    let mut main = cost.to_vec();
    main.extend([0.0, 0.0]);
    rows.push(main);
    let mut phase = vec![0.0; n + 2];
    phase[n] = 1.0;
    rows.push(phase);
    let mut t = Dictionary {
        rows,
        basic: (n..n + m).collect(),
        nonbasic: (0..n).chain([m + n]).collect(),
        artificial: m + n,
    };
    let low = (0..m).min_by(|&i, &j| t.rows[i][n + 1].total_cmp(&t.rows[j][n + 1]));
    if let Some(i) = low.filter(|&i| t.rows[i][n + 1] < -TOL) {
        t.pivot(i, n);
        t.optimize(m + 1)?;
        if t.rows[m + 1][n + 1].abs() > TOL {
            return Err(INFEASIBLE.into());
        }
        if let Some(i) = t.basic.iter().position(|&v| v == t.artificial) {
            if let Some(j) = (0..=n).find(|&j| t.rows[i][j].abs() > TOL) {
                t.pivot(i, j);
            }
        }
    }
    t.optimize(m)?;
    let mut x = vec![0.0; n];
    for (row, &var) in t.rows.iter().zip(&t.basic) {
        if var < n {
            x[var] = row[n + 1].max(0.0);
        }
    }
    Ok(x)
}

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};
use std::collections::{BTreeMap, BTreeSet};

pub type Q = BigRational;
pub type Terms = BTreeMap<usize, Q>;
pub fn whole<T: Into<BigInt>>(n: T) -> Q {
    Q::from_integer(n.into())
}
pub fn frac(a: i64, b: i64) -> Q {
    Q::new(a.into(), b.into())
}

pub fn number(value: &str) -> Result<Q, String> {
    let s = value.trim();
    let invalid = || format!("无法解析数量 {s}");
    if let Some((a, b)) = s.split_once('/') {
        let a = a.trim().parse::<BigInt>().map_err(|_| invalid())?;
        let b = b.trim().parse::<BigInt>().map_err(|_| invalid())?;
        if b.is_zero() {
            return Err(invalid());
        }
        return Ok(Q::new(a, b));
    }
    let (mantissa, exponent) = match s.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i32>().map_err(|_| invalid())?),
        None => (s, 0),
    };
    let (units, decimals) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if !decimals.bytes().all(|b| b.is_ascii_digit()) || !(-324..=308).contains(&exponent) {
        return Err(invalid());
    }
    let digits = format!("{units}{decimals}")
        .parse::<BigInt>()
        .map_err(|_| invalid())?;
    let shift = exponent - decimals.len() as i32;
    let power = BigInt::from(10).pow(shift.unsigned_abs());
    Ok(if shift < 0 {
        Q::new(digits, power)
    } else {
        whole(digits * power)
    })
}

/// Prototype values are decimal quantities, including the beacon profile.
pub fn decimal(v: f64) -> Q {
    if v.fract() == 0. && v.abs() < i64::MAX as f64 {
        whole(v as i64)
    } else {
        number(&v.to_string()).expect("finite catalog number")
    }
}

pub fn scalar(q: &Q) -> f64 {
    q.to_f64().expect("rational to f64")
}
pub fn rounded_up(q: &Q) -> u64 {
    q.ceil().to_integer().to_u64().unwrap_or(u64::MAX)
}

/// Recover the closest fraction with a denominator at most 10^9. The final
/// semiconvergent can be closer than the last regular convergent.
pub fn approximate(n: &Q) -> Q {
    let m = BigInt::from(1_000_000_000u64);
    if n.denom() <= &m {
        return n.clone();
    }
    if n.is_negative() {
        return -approximate(&-n);
    }
    let (mut a, mut b) = (n.numer().clone(), n.denom().clone());
    let (mut p0, mut q0, mut p1, mut q1) =
        (BigInt::zero(), BigInt::one(), BigInt::one(), BigInt::zero());
    loop {
        let t = &a / &b;
        let q2 = &q0 + &q1 * &t;
        if q2 > m {
            break;
        }
        let p2 = &p0 + &p1 * &t;
        (p0, q0, p1, q1) = (p1, q1, p2, q2);
        (a, b) = (b.clone(), a - t * b);
    }
    let k = (&m - &q0) / &q1;
    let first = Q::new(p0 + &p1 * &k, q0 + &q1 * k);
    let last = Q::new(p1, q1);
    if (&last - n).abs() <= (&first - n).abs() {
        last
    } else {
        first
    }
}

pub fn add_term(row: &mut Terms, index: usize, value: Q) {
    if value.is_zero() {
        return;
    }
    let item = row.entry(index).or_default();
    *item += value;
    if item.is_zero() {
        row.remove(&index);
    }
}

/// Eliminate only the requested variables. A missing numerical estimate
/// distinguishes an underdetermined system from an inconsistent one.
pub fn eliminate(
    equations: &[(Terms, Q)],
    active: &BTreeSet<usize>,
    estimate: Option<&[f64]>,
) -> Result<Option<Terms>, String> {
    let mut pivots = BTreeMap::<usize, (Terms, Q)>::new();
    let mut order = Vec::new();
    for (terms, constant) in equations {
        let mut row: Terms = terms
            .iter()
            .filter(|(i, q)| active.contains(i) && !q.is_zero())
            .map(|(&i, q)| (i, q.clone()))
            .collect();
        let mut rhs = constant.clone();
        loop {
            let Some(&i) = row
                .keys()
                .find(|i| pivots.contains_key(i))
                .or_else(|| row.keys().next())
            else {
                if !rhs.is_zero() {
                    return Err("物料方程不相容，请检查输入和副产品去向".into());
                }
                break;
            };
            let factor = row.remove(&i).unwrap();
            if let Some((other, old)) = pivots.get(&i) {
                rhs -= old * &factor;
                for (&k, v) in other {
                    add_term(&mut row, k, -v * &factor);
                }
            } else {
                for v in row.values_mut() {
                    *v /= &factor;
                }
                pivots.insert(i, (row, rhs / factor));
                order.push(i);
                break;
            }
        }
    }
    let mut out = Terms::new();
    for &i in active {
        if pivots.contains_key(&i) {
            continue;
        }
        let Some(estimate) = estimate else {
            return Ok(None);
        };
        out.insert(i, approximate(&decimal(estimate[i])));
    }
    for i in order.into_iter().rev() {
        let (terms, mut value) = pivots.remove(&i).unwrap();
        for (k, v) in terms {
            value -= v * &out[&k];
        }
        if value.is_negative() {
            return Err("物料方程需要负流量，请检查副产品去向".into());
        }
        out.insert(i, value);
    }
    Ok(Some(out))
}

#[derive(Clone, Default)]
pub struct Program {
    costs: Vec<f64>,
    integers: BTreeSet<usize>,
    caps: Terms,
    equations: Vec<(Terms, Q)>,
    bounds: Vec<(Terms, Q)>,
}

pub struct Solution {
    pub rates: Vec<Q>,
    pub value: Q,
}

fn dot(terms: &Terms, values: &[Q]) -> Q {
    terms.iter().map(|(i, q)| q * &values[*i]).sum()
}

type Branch = (usize, bool, f64);
type SparseRow = (Vec<(usize, f64)>, f64);

struct Intervals {
    lower: Vec<f64>,
    upper: Vec<f64>,
}
impl Intervals {
    fn new(n: usize, branch: &[Branch]) -> Self {
        let mut out = Self {
            lower: vec![0.; n],
            upper: vec![f64::INFINITY; n],
        };
        for &(i, upper, v) in branch {
            if upper {
                out.upper[i] = out.upper[i].min(v);
            } else {
                out.lower[i] = out.lower[i].max(v);
            }
        }
        out
    }

    /// Propagate material demand through signed rows before branching.
    /// Fractional bounds on a machine count imply whole-machine cuts.
    fn tighten(&mut self, rows: &[SparseRow], integer: &BTreeSet<usize>) -> bool {
        let n = self.lower.len();
        for _ in 0..n {
            let mut changed = false;
            for (row, b) in rows {
                let mut finite = 0.;
                let mut unbounded = 0;
                for &(i, a) in row {
                    let term = a * if a > 0. { self.lower[i] } else { self.upper[i] };
                    if term.is_finite() {
                        finite += term;
                    } else {
                        unbounded += 1;
                    }
                }
                if unbounded > 1 {
                    continue;
                }
                if unbounded == 0 && finite > *b + TOL * (1. + b.abs()) {
                    return false;
                }
                for &(i, a) in row {
                    let endpoint = if a > 0. { self.lower[i] } else { self.upper[i] };
                    if unbounded == 1 && endpoint.is_finite() {
                        continue;
                    }
                    let rest = if endpoint.is_finite() {
                        finite - a * endpoint
                    } else {
                        finite
                    };
                    let mut next = (b - rest) / a;
                    if integer.contains(&i) {
                        next = if a > 0. {
                            (next + TOL).floor()
                        } else if next > 0. && rest > b + TOL {
                            (next - TOL).ceil().max(1.)
                        } else {
                            (next - TOL).ceil()
                        };
                    }
                    if a > 0. && next < self.upper[i] - TOL {
                        self.upper[i] = next;
                        changed = true;
                    } else if a < 0. && next > self.lower[i] + TOL {
                        self.lower[i] = next;
                        changed = true;
                    }
                    if self.lower[i] > self.upper[i] + TOL * (1. + self.lower[i]) {
                        return false;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        true
    }

    /// Each term is cheapest at its lower bound for positive prices and
    /// at its upper bound for credits. An unbounded credit prevents pruning.
    fn objective_bound(&self, cost: &[f64]) -> f64 {
        cost.iter()
            .enumerate()
            .map(|(i, &c)| c * if c < 0. { self.upper[i] } else { self.lower[i] })
            .sum()
    }

    /// Substitute fixed flows and shift remaining integer columns by their
    /// lower bounds. This reduces both tableau size and integrality gaps.
    fn relax(
        &self,
        rows: &[SparseRow],
        integer: &BTreeSet<usize>,
        cost: &[f64],
    ) -> Result<Vec<f64>, String> {
        let mut point = vec![0.; cost.len()];
        let mut indices = vec![usize::MAX; cost.len()];
        let mut reduced = Vec::new();
        for i in 0..cost.len() {
            if self.upper[i] - self.lower[i] <= TOL {
                point[i] = self.lower[i];
            } else {
                if integer.contains(&i) {
                    point[i] = self.lower[i];
                }
                indices[i] = reduced.len();
                reduced.push(cost[i]);
            }
        }
        if reduced.is_empty() {
            return Ok(point);
        }
        let mut matrix = Vec::new();
        for (terms, b) in rows {
            let mut row = vec![0.; reduced.len()];
            let mut rhs = *b;
            for &(i, v) in terms {
                rhs -= point[i] * v;
                if indices[i] != usize::MAX {
                    row[indices[i]] = v;
                }
            }
            if rhs >= -TOL && row.iter().all(|v| *v <= 0.) {
                continue;
            }
            if row.iter().all(|v| *v == 0.) {
                if rhs < -TOL * (1. + b.abs()) {
                    return Err(INFEASIBLE.into());
                }
                continue;
            }
            matrix.push((row, rhs));
        }
        for &i in integer {
            if self.upper[i].is_finite() && indices[i] != usize::MAX {
                let mut row = vec![0.; reduced.len()];
                row[indices[i]] = 1.;
                matrix.push((row, self.upper[i] - point[i]));
            }
        }
        let result = minimum(&reduced, matrix)?;
        for (i, j) in indices.into_iter().enumerate() {
            if j != usize::MAX {
                point[i] += result[j];
            }
        }
        Ok(point)
    }
}

impl Program {
    pub fn variable(&mut self, cost: f64, cap: Option<Q>, integer: bool) -> usize {
        let index = self.costs.len();
        self.costs.push(cost);
        if integer {
            self.integers.insert(index);
        }
        if let Some(v) = cap {
            self.caps.insert(index, v);
        }
        index
    }
    pub fn equal(&mut self, terms: Terms, rhs: Q) {
        self.equations.push((terms, rhs));
    }
    pub fn at_most(&mut self, terms: Terms, rhs: Q) {
        self.bounds.push((terms, rhs));
    }

    fn recover(&self, x: &[f64]) -> Result<Vec<Q>, String> {
        let active: BTreeSet<_> = (0..x.len()).filter(|&i| x[i] > TOL).collect();
        let mut equations = self.equations.clone();
        for &i in self.integers.intersection(&active) {
            equations.push((Terms::from([(i, Q::one())]), decimal(x[i].round())));
        }
        let exact = match eliminate(&equations, &active, None)? {
            Some(values) => values,
            None => {
                for (&i, q) in &self.caps {
                    if active.contains(&i) && (x[i] - scalar(q)).abs() < 1e-8 {
                        equations.push((Terms::from([(i, Q::one())]), q.clone()));
                    }
                }
                for (row, b) in &self.bounds {
                    let v: f64 = row.iter().map(|(&i, q)| x[i] * scalar(q)).sum();
                    if (v - scalar(b)).abs() < 1e-8 {
                        equations.push((row.clone(), b.clone()));
                    }
                }
                eliminate(&equations, &active, Some(x))?.unwrap()
            }
        };
        let mut rates = vec![Q::zero(); x.len()];
        for (i, q) in exact {
            rates[i] = q;
        }
        if self.caps.iter().any(|(&i, cap)| rates[i] > *cap) {
            return Err("外部输入超过上限".into());
        }
        if self.equations.iter().any(|(a, b)| dot(a, &rates) != *b)
            || self.bounds.iter().any(|(a, b)| dot(a, &rates) > *b)
        {
            return Err("精确恢复后物料或设备容量超出限制".into());
        }
        Ok(rates)
    }

    /// Incompatible setups share a recipe. If two are in use, every valid
    /// assignment omits at least one of them. No artificial rate cap is needed.
    fn solve(&self, groups: &[Vec<usize>], cost: &[f64]) -> Result<Vec<Q>, String> {
        let n = cost.len();
        if n == 0 {
            return Err("没有可用的生产或供给路线".into());
        }
        let mut rows = Vec::new();
        for (terms, q) in &self.equations {
            let mut row = vec![0.; n];
            for (&k, v) in terms {
                row[k] = scalar(v);
            }
            rows.push((row.iter().map(|v| -v).collect(), -scalar(q)));
            rows.push((row, scalar(q)));
        }
        for (terms, q) in &self.bounds {
            let mut row = vec![0.; n];
            for (&k, v) in terms {
                row[k] = scalar(v);
            }
            rows.push((row, scalar(q)));
        }
        for (&i, q) in &self.caps {
            let mut row = vec![0.; n];
            row[i] = 1.;
            rows.push((row, scalar(q)));
        }
        let sparse = if self.integers.is_empty() {
            Vec::new()
        } else {
            rows.iter()
                .map(|(row, b)| {
                    (
                        row.iter()
                            .copied()
                            .enumerate()
                            .filter(|(_, q)| *q != 0.)
                            .collect(),
                        *b,
                    )
                })
                .collect::<Vec<SparseRow>>()
        };
        let mut best: Option<(f64, Vec<Q>)> = None;
        let mut pending = vec![Vec::<(usize, bool, f64)>::new()];
        let objective = |x: &[f64]| cost.iter().zip(x).map(|(k, x)| k * x).sum::<f64>();
        let mut last_error = None;
        let mut explored = 0;
        while let Some(branch) = pending.pop() {
            explored += 1;
            if explored % 64 == 0 {
                crate::progress::step("整数规划分支", explored, 0);
            }
            let relaxation = if self.integers.is_empty() {
                let mut model = rows.clone();
                for &(i, upper, v) in &branch {
                    let mut a = vec![0.; n];
                    a[i] = if upper { 1. } else { -1. };
                    model.push((a, if upper { v } else { -v }));
                }
                minimum(cost, model)
            } else {
                let mut intervals = Intervals::new(n, &branch);
                if !intervals.tighten(&sparse, &self.integers) {
                    continue;
                }
                if best
                    .as_ref()
                    .is_some_and(|(v, _)| intervals.objective_bound(cost) >= *v - TOL)
                {
                    continue;
                }
                intervals.relax(&sparse, &self.integers, cost)
            };
            let x = match relaxation {
                Ok(x) => x,
                Err(msg) if msg == INFEASIBLE => continue,
                Err(e) => return Err(e),
            };
            let lb = objective(&x);
            if best.as_ref().is_some_and(|(v, _)| lb >= *v - TOL) {
                continue;
            }
            if let Some((a, b)) = groups.iter().find_map(|g| {
                let mut used = g.iter().copied().filter(|&i| x[i] > TOL);
                let a = used.next()?;
                let b = used.next()?;
                Some(if x[a] > x[b] { (a, b) } else { (b, a) })
            }) {
                let mut left = branch.clone();
                left.push((a, true, 0.));
                let mut right = branch;
                right.push((b, true, 0.));
                pending.extend([left, right]);
                continue;
            }
            let split = self
                .integers
                .iter()
                .copied()
                .filter(|&i| (x[i] > 0. && x[i] < 0.5) || (x[i].round() - x[i]).abs() > TOL)
                .max_by(|&a, &b| {
                    (x[a] - x[a].round())
                        .abs()
                        .total_cmp(&(x[b] - x[b].round()).abs())
                });
            if let Some(i) = split {
                // Rounding equipment up gives a feasible incumbent unless a
                // locked primary cost or an explicit equality rules it out.
                let mut rounded = x.clone();
                for &j in &self.integers {
                    rounded[j] = if x[j] > 0. {
                        (x[j] - TOL).ceil().max(1.)
                    } else {
                        0.
                    };
                }
                let value = objective(&rounded);
                if best.as_ref().is_none_or(|(v, _)| value < *v - TOL) {
                    if let Ok(rates) = self.recover(&rounded) {
                        best = Some((value, rates));
                    }
                }
                if best.as_ref().is_some_and(|(v, _)| lb >= *v - TOL) {
                    continue;
                }
                let mut left = branch.clone();
                left.push((i, false, x[i].ceil()));
                let mut right = branch;
                right.push((i, true, x[i].floor()));
                pending.extend([left, right]);
                continue;
            }
            match self.recover(&x) {
                Ok(rates) => best = Some((lb, rates)),
                Err(e) => last_error = Some(e),
            }
        }
        best.map(|(_, rates)| rates)
            .ok_or_else(|| last_error.unwrap_or_else(|| INFEASIBLE.into()))
    }

    /// Change only flow units when a requested rate approaches simplex tolerance.
    /// With x' = scale × x, both sides of every constraint and both objectives
    /// scale together. Whole-machine variables keep their original unit.
    pub fn minimize(
        &mut self,
        groups: &[Vec<usize>],
        mut primary: Terms,
    ) -> Result<Solution, String> {
        let smallest = self
            .equations
            .iter()
            .map(|(_, q)| q.abs())
            .filter(|q| !q.is_zero())
            .min();
        let Some(unit) = smallest.filter(|q| scalar(q) < TOL.sqrt()) else {
            return self.lexicographic(groups, primary);
        };
        let scale = unit.recip();
        let mut scaled = self.clone();
        for (row, rhs) in scaled.equations.iter_mut().chain(&mut scaled.bounds) {
            *rhs *= &scale;
            for (&i, q) in row {
                if self.integers.contains(&i) {
                    *q *= &scale;
                }
            }
        }
        for (&i, q) in &mut scaled.caps {
            if !self.integers.contains(&i) {
                *q *= &scale;
            }
        }
        for &i in &self.integers {
            scaled.costs[i] *= scalar(&scale);
            if let Some(q) = primary.get_mut(&i) {
                *q *= &scale;
            }
        }
        let mut solution = scaled.lexicographic(groups, primary)?;
        for (i, q) in solution.rates.iter_mut().enumerate() {
            if !self.integers.contains(&i) {
                *q *= &unit;
            }
        }
        solution.value *= unit;
        Ok(solution)
    }

    /// Freeze the first optimum exactly before using the secondary costs.
    fn lexicographic(&mut self, groups: &[Vec<usize>], primary: Terms) -> Result<Solution, String> {
        let scale = primary.values().map(Signed::abs).max().unwrap_or_default();
        if scale.is_zero() {
            return Ok(Solution {
                rates: self.solve(groups, &self.costs)?,
                value: Q::zero(),
            });
        }
        let mut cost = vec![0.; self.costs.len()];
        let mut unit = Terms::new();
        for (i, v) in primary {
            if v.is_zero() {
                continue;
            }
            let normalized = &v / &scale;
            cost[i] = scalar(&normalized);
            unit.insert(i, normalized);
        }
        let first = self.solve(groups, &cost)?;
        let optimum = dot(&unit, &first);
        self.equal(unit, optimum.clone());
        let second = self.solve(groups, &self.costs);
        self.equations.pop();
        Ok(Solution {
            rates: second?,
            value: optimum * scale,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_and_infeasible_rows() {
        let x = minimum(&[1., 3.], vec![(vec![-1., -1.], -4.), (vec![1., 0.], 1.)]).unwrap();
        assert!((x[0] - 1.).abs() < TOL && (x[1] - 3.).abs() < TOL);
        assert!(minimum(&[1.], vec![(vec![-1.], -1.), (vec![1.], 0.)]).is_err());
        assert!(minimum(&[-1.], vec![]).is_err());
    }
    #[test]
    fn degenerate_cycle() {
        let rows = vec![
            (vec![1., -1.], 0.),
            (vec![-1., 1.], 0.),
            (vec![-1., 0.], -2.),
        ];
        assert_eq!(minimum(&[1., 1.], rows).unwrap(), vec![2., 2.]);
    }

    #[test]
    fn decimal_notation_and_fractional_materials_round_trip_exactly() {
        assert_eq!(number(" 3.125e-2 ").unwrap(), frac(1, 32));
        assert_eq!(number("40/120").unwrap(), frac(1, 3));
        assert_eq!(
            approximate(&number("0.3333333333333333").unwrap()),
            frac(1, 3)
        );
        assert_eq!(
            approximate(&number("-0.142857142857143").unwrap()),
            frac(-1, 7)
        );
        assert!(number("1/0").is_err());
        assert!(number("42e2000000").is_err());
    }

    #[test]
    fn active_bounds_determine_exact_rates_and_secondary_costs() {
        let mut p = Program::default();
        let a = p.variable(1., Some(frac(5, 7)), false);
        let b = p.variable(2., None, false);
        let c = p.variable(0., None, false);
        p.equal(
            Terms::from([(a, whole(1)), (b, whole(1)), (c, whole(1))]),
            whole(1),
        );
        let cost = Terms::from([(a, frac(1, 3)), (b, frac(1, 3)), (c, whole(1))]);
        let answer = p.minimize(&[], cost).unwrap();
        assert_eq!(answer.value, frac(1, 3));
        assert_eq!(answer.rates, vec![frac(5, 7), frac(2, 7), whole(0)]);
        assert_eq!(p.equations.len(), 1);
    }

    #[test]
    fn exclusive_columns_select_a_complete_feasible_setup() {
        let mut p = Program::default();
        let a = p.variable(1., Some(frac(2, 3)), false);
        let b = p.variable(2., None, false);
        p.equal(Terms::from([(a, whole(1)), (b, whole(1))]), whole(1));
        let answer = p.minimize(&[vec![a, b]], Terms::new()).unwrap();
        assert_eq!(answer.rates, vec![whole(0), whole(1)]);
        p.at_most(Terms::from([(b, whole(1))]), frac(2, 3));
        assert!(p.minimize(&[vec![a, b]], Terms::new()).is_err());
    }

    #[test]
    fn integral_capacity_matches_bounded_enumeration() {
        for target in 1..=47 {
            let mut p = Program::default();
            let a = p.variable(1., None, true);
            let b = p.variable(2., None, true);
            p.at_most(
                Terms::from([(a, whole(-5)), (b, whole(-7))]),
                whole(-target),
            );
            let price = Terms::from([(a, whole(3)), (b, whole(4))]);
            let answer = p.minimize(&[], price).unwrap();
            let (value, _, x, y) = (0..=10)
                .flat_map(|x| (0..=10).map(move |y| (x, y)))
                .filter(|(x, y)| 5 * x + 7 * y >= target)
                .map(|(x, y)| (3 * x + 4 * y, x + 2 * y, x, y))
                .min()
                .unwrap();
            assert_eq!(answer.value, whole(value));
            assert_eq!(answer.rates, vec![whole(x), whole(y)]);
        }
    }

    #[test]
    fn negative_cost_does_not_prune_a_better_integer_branch() {
        let mut p = Program::default();
        let x = p.variable(-3., None, true);
        let y = p.variable(-5., None, true);
        p.at_most(Terms::from([(x, whole(2)), (y, whole(3))]), whole(4));
        // The relaxation takes x=1/2, y=1. The x=0 branch gives -5,
        // but the interval 1<=x<=2 still contains the optimum -6.
        let solution = p.minimize(&[], Terms::new()).unwrap();
        assert_eq!(solution.rates, vec![whole(2), whole(0)]);
    }

    #[test]
    fn low_throughput_retains_positive_flows_and_integer_capacity() {
        let demand = frac(1, 1_000_000_000_000);
        for integer in [false, true] {
            let mut p = Program::default();
            let rate = p.variable(1., None, false);
            let count = p.variable(1., None, integer);
            p.equal(Terms::from([(rate, whole(3))]), demand.clone());
            p.at_most(
                Terms::from([(rate, whole(1)), (count, whole(-100))]),
                whole(0),
            );
            let answer = p.minimize(&[], Terms::from([(count, whole(1))])).unwrap();
            assert_eq!(answer.rates[rate], &demand / whole(3));
            let expected = if integer {
                whole(1)
            } else {
                &demand / whole(300)
            };
            assert_eq!(answer.value, expected);
            assert_eq!(answer.rates[count], expected);
        }
    }
}

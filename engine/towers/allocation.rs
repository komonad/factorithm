//! Select disjoint beacon and power footprints under per-consumer rate
//! constraints. Tight production groups are priced independently of reserves.

use super::{Cell, Model, EPS};
use crate::board::P;
use crate::power::guard::Pads;
use std::collections::{BTreeMap, BTreeSet};

/// Services connected by direct insertion compete at the slower stage of
/// each chain. Only completed output can be pooled across chains.
#[derive(Clone)]
pub(super) struct Row {
    pub lines: Vec<Vec<usize>>,
    pub ceilings:Vec<f64>,
    pub branch: Option<super::feeds::Branch>,
}

impl Row {
    pub fn single(i: usize) -> Self {
        Self {
            lines: vec![vec![i]],
            ceilings:Vec::new(),
            branch: None,
        }
    }
    fn ratio(&self, m: &Model, capacity: &[f64]) -> f64 {
        self.service(&m.demand, capacity)
    }
    pub(super) fn service(&self, demand: &[f64], capacity: &[f64]) -> f64 {
        if self.lines.len() == 1 && self.lines[0].len() == 1 {
            let i = self.lines[0][0];
            return capacity[i] / demand[i].max(EPS);
        }
        let (mut supplied, mut needed) = (0., 0.);
        for (index,line) in self.lines.iter().enumerate() {
            let weight = demand[line[0]];
            let bottleneck = line
                .iter()
                .map(|&k| capacity[k] / demand[k].max(EPS))
                .fold(self.ceilings.get(index).copied().unwrap_or(f64::INFINITY), f64::min);
            supplied += weight * bottleneck;
            needed += weight;
        }
        supplied / needed.max(EPS)
    }
}

pub(super) fn rows(
    m: &Model,
    cells: &[Cell],
    offsets: &[P],
    pool: bool,
    through: bool,
    network: Option<(&super::Board, &[super::Link])>,
) -> Vec<Row> {
    let mut rows = production_rows(&m.groups, cells, offsets, pool, through);
    rows.extend(super::feeds::limits(m, cells, offsets, network));
    rows
}

pub(super) fn production_rows(
    work: &[super::Group],
    cells: &[Cell],
    offsets: &[P],
    pool: bool,
    through: bool,
) -> Vec<Row> {
    let mut grouped = BTreeSet::new();
    let mut rows = Vec::new();
    if pool {
        let mut groups = BTreeMap::new();
        for (i, g) in work.iter().enumerate() {
            if g.rates.len() == 1 {
                for &p in &g.positions {
                    groups.insert(p, i);
                }
            }
        }
        for (cell, &origin) in cells.iter().zip(offsets) {
            if cell.services.len() < 4 || !through && cell.outputs.len() != 1 {
                continue;
            }
            // A through belt forwards part of an inlet to the next row. Its
            // exit is independent of the belt collecting finished products.
            let finished = cell
                .outputs
                .iter()
                .filter(|out| {
                    out.name.split('|').any(|item| {
                        !cell
                            .inputs
                            .iter()
                            .any(|input| input.name.split('|').any(|part| part == item))
                    })
                })
                .count();
            if finished != 1 {
                continue;
            }
            let mut consumers = BTreeSet::new();
            let mut feeds = BTreeMap::<P, BTreeSet<usize>>::new();
            for service in &cell.services {
                if service.step != cell.step {
                    continue;
                }
                for &pos in &service.centers {
                    if let Some(&id) = groups.get(&(pos + origin)) {
                        consumers.insert(id);
                        feeds.entry(pos + origin).or_default();
                    }
                }
            }
            if consumers.len() < 2 {
                continue;
            }
            for e in &cell.board.entities {
                if !e.name.ends_with("inserter") {
                    continue;
                }
                let Some(producer) = cell.board.get(e.pos.step(e.d, 1)) else {
                    continue;
                };
                let Some(user) = cell.board.get(e.pos.step(e.d, -1)) else {
                    continue;
                };
                let Some(&source) = groups.get(&(producer.pos + origin)) else {
                    continue;
                };
                if let Some(line) = feeds.get_mut(&(user.pos + origin)) {
                    line.insert(source);
                }
            }
            let mut seen = BTreeSet::new();
            let mut lines = Vec::new();
            let mut recipe_order = None;
            for &end in &consumers {
                // Machines on one shared outlet can exchange work only if each
                // can draw from the same set of direct suppliers.
                let sites = &work[end].positions;
                let Some(feed) = feeds.get(&sites[0]) else {
                    break;
                };
                if feed.is_empty() || !sites.iter().all(|pos| feeds.get(pos) == Some(feed)) {
                    break;
                }
                let line = std::iter::once(end)
                    .chain(feed.iter().copied())
                    .collect::<Vec<_>>();
                let steps = line.iter().map(|&k| work[k].rates[0].0).collect::<Vec<_>>();
                if recipe_order.as_ref().is_some_and(|other| *other != steps)
                    || line
                        .iter()
                        .any(|&k| grouped.contains(&k) || !seen.insert(k))
                {
                    break;
                }
                recipe_order = Some(steps);
                lines.push(line);
            }
            if lines.len() == consumers.len() {
                rows.push(Row {
                    lines,
                    ceilings:Vec::new(),
                    branch: None,
                });
                grouped.extend(seen);
            }
        }
    }
    rows.extend(
        (0..work.len())
            .filter(|k| !grouped.contains(k))
            .map(Row::single),
    );
    rows
}

#[derive(Clone, Debug)]
pub(super) struct Solution {
    pub anchors: BTreeSet<P>,
    pub critical: BTreeSet<P>,
    pub stations: Vec<P>,
    pub weak: BTreeSet<usize>,
    pub minimum: f64,
    pub power_missing: usize,
    pub cost: f64,
}

impl Solution {
    pub fn valid(&self) -> bool {
        self.minimum >= 1. - EPS && self.power_missing == 0
    }
}

pub(super) fn preferences(m: &Model, share: f64) -> BTreeMap<P, f64> {
    m.sites
        .iter()
        .map(|s| {
            let mut above = false;
            let mut below = false;
            for &id in &s.ids {
                let c = &m.clients[id];
                let offset = 2 * (c.pos.1 - s.pos.1) + c.size.1 % 2 - 1;
                above |= offset <= -6;
                below |= offset >= 6;
            }
            let contact = s.ids.len().min(8) as f64 / 8.;
            let score = if above && below { 0.74 } else { 0. };
            (s.pos, -share * (score + 0.26 * contact))
        })
        .collect()
}

struct Variable {
    pos: P,
    cost: f64,
    hits: Vec<usize>,
    conflicts: Vec<usize>,
    peers: Vec<(usize, f64)>,
}

/// A pad always costs more than the sum of its possible pair credits.
/// This keeps an otherwise redundant beacon removable even on a long row.
fn link_peers(vars: &mut [Variable], by_pos: &BTreeMap<P, usize>, pairs: &[(P, P)]) {
    if pairs.is_empty() {
        return;
    }
    let mut degree = vec![0usize; vars.len()];
    for &(p, q) in pairs {
        if let (Some(&i), Some(&j)) = (by_pos.get(&p), by_pos.get(&q)) {
            degree[i] += 1;
            degree[j] += 1;
        }
    }
    for &(p, q) in pairs {
        if let (Some(&i), Some(&j)) = (by_pos.get(&p), by_pos.get(&q)) {
            let credit = vars[i].cost.min(vars[j].cost).max(0.) / (1 + degree[i].max(degree[j])) as f64;
            vars[i].peers.push((j, credit));
            vars[j].peers.push((i, credit));
        }
    }
}

struct Clause {
    trigger: Option<usize>,
    choices: Vec<usize>,
    weight: f64,
    reserve: f64,
}

struct Problem<'a> {
    model: &'a Model,
    limited: &'a [bool],
    rows: &'a [Row],
    vars: Vec<Variable>,
    clauses: Vec<Clause>,
}

impl<'a> Problem<'a> {
    fn new(
        m: &'a Model,
        limited: &'a [bool],
        rows: &'a [Row],
        costs: &BTreeMap<P, f64>,
        pads: &Pads,
        margin: f64,
    ) -> Self {
        let mut service = vec![Vec::new(); m.clients.len()];
        let mut customers = vec![Vec::new(); m.groups.len()];
        for (i, c) in m.clients.iter().enumerate() {
            customers[c.group].push(i);
        }
        let mut fixed = vec![false; m.groups.len()];
        for (c, &existing) in m.clients.iter().zip(&m.fixed) {
            fixed[c.group] |= existing > 0;
        }
        let mut clauses = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let mut weight = 0.;
            for &k in row.lines.iter().flatten() {
                if row.branch.is_none() {
                    for &j in &customers[k] {
                        service[j].push(i);
                    }
                    weight += m.groups[k].positions.len() as f64;
                }
            }
            if let Some(branch) = &row.branch {
                for (clients, _) in &branch.lanes {
                    for &j in clients {
                        service[j].push(i);
                    }
                    weight += clients.len() as f64;
                }
            }
            clauses.push(Clause {
                choices: Vec::new(),
                trigger: None,
                weight,
                reserve: if row.branch.is_some() || row.lines.iter().flatten().any(|&k| fixed[k]) {
                    0.
                } else {
                    margin
                },
            });
        }
        let mut by_pos = BTreeMap::new();
        let mut vars = Vec::new();
        for s in &m.sites {
            let i = vars.len();
            let mut hits = s
                .ids
                .iter()
                .flat_map(|&j| service[j].iter().copied())
                .collect::<Vec<_>>();
            hits.sort_unstable();
            hits.dedup();
            for &k in &hits {
                clauses[k].choices.push(i);
            }
            vars.push(Variable {
                pos: s.pos,
                cost: 1. + costs.get(&s.pos).copied().unwrap_or_default(),
                hits,
                conflicts: Vec::new(),
                peers: Vec::new(),
            });
            by_pos.insert(s.pos, i);
        }
        link_peers(&mut vars, &by_pos, &m.pad_pairs);
        let mut poles = BTreeMap::new();
        for need in &pads.needs {
            let trigger = need.trigger.and_then(|p| by_pos.get(&p).copied());
            if need.trigger.is_some() && trigger.is_none() {
                continue;
            }
            let k = clauses.len();
            if let Some(i) = trigger {
                vars[i].hits.push(k);
            }
            let mut choices = Vec::new();
            for &p in &need.choices {
                let i = *poles.entry(p).or_insert_with(|| {
                    let next = vars.len();
                    vars.push(Variable {
                        pos: p,
                        cost: 0.001,
                        hits: Vec::new(),
                        conflicts: Vec::new(),
                        peers: Vec::new(),
                    });
                    next
                });
                choices.push(i);
                vars[i].hits.push(k);
            }
            clauses.push(Clause {
                trigger,
                choices,
                weight: 1.,
                reserve: 0.,
            });
        }
        let mut occupants = BTreeMap::<P, Vec<usize>>::new();
        for i in 0..vars.len() {
            let side = if i < m.sites.len() { 3 } else { pads.side };
            for t in crate::board::square(vars[i].pos, side) {
                let list = occupants.entry(t).or_default();
                for &j in list.iter() {
                    vars[i].conflicts.push(j);
                    vars[j].conflicts.push(i);
                }
                list.push(i);
            }
        }
        for v in &mut vars {
            v.conflicts.sort_unstable();
            v.conflicts.dedup();
        }
        Self {
            model: m,
            limited,
            rows,
            vars,
            clauses,
        }
    }

    fn rate(&self, id: usize, n: usize) -> f64 {
        let c = &self.model.clients[id];
        if self.limited[c.group] {
            c.rate(&self.model.speeds, n)
        } else {
            self.model.speeds[c.group][n]
        }
    }

    fn state(&self) -> State {
        let m = self.model;
        let mut capacity = vec![0.; m.groups.len()];
        for (id, c) in m.clients.iter().enumerate() {
            capacity[c.group] += self.rate(id, m.fixed[id]);
        }
        State {
            selected: vec![false; self.vars.len()],
            fixed: m.fixed.clone(),
            capacity,
            stations: vec![0; self.clauses.len()],
            cost: 0.,
        }
    }
}

#[derive(Clone)]
struct State {
    selected: Vec<bool>,
    fixed: Vec<usize>,
    capacity: Vec<f64>,
    stations: Vec<usize>,
    cost: f64,
}

impl State {
    fn marginal(&self, v: &Variable) -> f64 {
        v.peers.iter().fold(v.cost, |cost, &(other, credit)| {
            if self.selected[other] { cost - credit } else { cost }
        })
    }

    fn set(&mut self, problem: &Problem, i: usize, active: bool) {
        debug_assert_ne!(self.selected[i], active);
        self.selected[i] = active;
        let price = self.marginal(&problem.vars[i]);
        self.cost += if active { price } else { -price };
        let m = problem.model;
        if i < m.sites.len() {
            for &j in &m.sites[i].ids {
                let k = m.clients[j].group;
                let n = self.fixed[j];
                let next = if active { n + 1 } else { n - 1 };
                self.capacity[k] += problem.rate(j, next) - problem.rate(j, n);
                self.fixed[j] = next;
            }
        } else {
            for &k in &problem.vars[i].hits {
                if active {
                    self.stations[k] += 1;
                } else {
                    self.stations[k] -= 1;
                }
            }
        }
    }

    fn ratio(&self, problem: &Problem, k: usize) -> f64 {
        if let Some(row) = problem.rows.get(k) {
            if let Some(branch) = &row.branch {
                return branch.ratio(problem.model, &self.fixed);
            }
            return row.ratio(problem.model, &self.capacity);
        }
        if self.stations[k] > 0
            || problem.clauses[k]
                .trigger
                .is_some_and(|t| !self.selected[t])
        {
            1.
        } else {
            0.
        }
    }

    fn deficit(&self, problem: &Problem, k: usize) -> f64 {
        let rate = self.ratio(problem, k);
        if k >= problem.rows.len() {
            return if rate < 1. { 50_000. } else { 0. };
        }
        let reserve = (1. + problem.clauses[k].reserve - rate).max(0.);
        let loss = (1. - rate).max(0.);
        let weight = problem.clauses[k].weight;
        let mut partial=0.;
        if loss>EPS && !problem.rows[k].ceilings.is_empty(){
            // Several stages may tie at the same bottleneck. Giving each
            // incomplete stage a gradient prevents a flat search direction
            // until the last one has received its first beacon.
            for &g in problem.rows[k].lines.iter().flatten(){
                let ratio=self.capacity[g]/problem.model.demand[g].max(EPS);
                partial+=(1.-ratio).max(0.);
            }
        }
        weight * (120. * reserve + 60_000. * loss)+120.*partial
    }

    fn cost(&self, problem: &Problem) -> f64 {
        self.cost
            + (0..problem.clauses.len())
                .map(|k| self.deficit(problem, k))
                .sum::<f64>()
    }

    fn solution(mut self, problem: &Problem) -> Solution {
        let mut anchors = BTreeSet::new();
        let mut critical = BTreeSet::new();
        let mut stations = Vec::new();
        for (id, v) in problem.vars.iter().enumerate() {
            if !self.selected[id] {
                continue;
            }
            if id >= problem.model.sites.len() {
                stations.push(v.pos);
                continue;
            }
            anchors.insert(v.pos);
            self.set(problem, id, false);
            if v.hits.iter().any(|&k| self.ratio(problem, k) + EPS < 1.) {
                critical.insert(v.pos);
            }
            self.set(problem, id, true);
        }
        let mut minimum = f64::INFINITY;
        let mut weak = BTreeSet::new();
        for (k, row) in problem.rows.iter().enumerate() {
            let r = self.ratio(problem, k);
            if r + EPS < 1. {
                weak.extend(row.lines.iter().flatten().copied());
            }
            minimum = minimum.min(r);
        }
        let power_missing = (problem.rows.len()..problem.clauses.len())
            .filter(|&k| self.ratio(problem, k) < 1.)
            .count();
        Solution {
            anchors,
            critical,
            stations,
            weak,
            minimum,
            power_missing,
            cost: self.cost(problem),
        }
    }
}

/// A move may displace up to four disjoint pads. Only incident constraints
/// can change their value, so trials need no copy of the entire state.
#[derive(Default)]
struct Exchange {
    displaced: Vec<usize>,
    hits: Vec<usize>,
}

impl Exchange {
    fn apply(&mut self, s: &mut State, p: &Problem, i: usize, prices: &[f64]) -> f64 {
        self.displaced.clear();
        self.hits.clear();
        self.hits.extend_from_slice(&p.vars[i].hits);
        // Sum independent pad prices before the much larger service
        // penalties. Pair credits depend on the order of removals.
        let paired = !p.model.pad_pairs.is_empty();
        let mut delta = if paired { 0. } else { p.vars[i].cost };
        for &j in &p.vars[i].conflicts {
            if s.selected[j] {
                if !paired { delta -= p.vars[j].cost; }
                self.displaced.push(j);
                self.hits.extend_from_slice(&p.vars[j].hits);
            }
        }
        self.hits.sort_unstable();
        self.hits.dedup();
        for &k in &self.hits {
            delta -= s.deficit(p, k) * prices[k];
        }
        for &j in &self.displaced {
            if paired { delta -= s.marginal(&p.vars[j]); }
            s.set(p, j, false);
        }
        if paired { delta += s.marginal(&p.vars[i]); }
        s.set(p, i, true);
        for &k in &self.hits {
            delta += s.deficit(p, k) * prices[k];
        }
        delta
    }

    fn revert(&self, s: &mut State, p: &Problem, i: usize) {
        s.set(p, i, false);
        for &j in &self.displaced {
            s.set(p, j, true);
        }
    }
}

fn mix(mut z: usize) -> u32 {
    z = z.wrapping_mul(0x9e3779b9);
    let mut h = z as u32;
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846ca68b);
    h ^ (h >> 16)
}

fn trim(s: &mut State, p: &Problem, prices: &[f64]) {
    for id in (0..p.vars.len()).rev() {
        if !s.selected[id] {
            continue;
        }
        let var = &p.vars[id];
        let penalty = |s: &State| {
            var.hits
                .iter()
                .map(|&k| s.deficit(p, k) * prices[k])
                .sum::<f64>()
        };
        let before = penalty(s) + s.marginal(var);
        s.set(p, id, false);
        if penalty(s) > before + EPS {
            s.set(p, id, true);
        }
    }
}

fn polish(s: &mut State, p: &Problem) {
    let mut change = Exchange::default();
    let prices = vec![1.; p.clauses.len()];
    trim(s, p, &prices);
    for iter in 0..4 {
        let mut count = 0;
        for j in 0..p.vars.len() {
            let i = if iter % 2 == 0 {
                j
            } else {
                p.vars.len() - j - 1
            };
            if s.selected[i] {
                continue;
            }
            let delta = change.apply(s, p, i, &prices);
            if delta >= -1e-6 {
                change.revert(s, p, i);
            } else {
                count += 1;
            }
        }
        trim(s, p, &prices);
        if count == 0 {
            break;
        }
    }
}

/// Seed a disjoint set by marginal coverage per unit cost. During seeding
/// stations have the price of one pad, so they compete for space on the same
/// scale as the beacons whose operation they enable.
fn greedy(s: &mut State, p: &Problem, seed: usize) {
    let mut open = vec![true; p.vars.len()];
    for (i, v) in p.vars.iter().enumerate() {
        if s.selected[i] {
            open[i] = false;
            for &j in &v.conflicts {
                open[j] = false;
            }
        }
    }
    let mut gain = vec![0.; p.vars.len()];
    let mut changed = vec![true; p.vars.len()];
    loop {
        let mut best = None;
        let mut best_value = 0.;
        for (i, v) in p.vars.iter().enumerate() {
            if !open[i] {
                continue;
            }
            if changed[i] {
                let before = v.hits.iter().map(|&k| s.deficit(p, k)).sum::<f64>();
                s.set(p, i, true);
                let after = v.hits.iter().map(|&k| s.deficit(p, k)).sum::<f64>();
                s.set(p, i, false);
                let price = s.marginal(v);
                let cost = if i < p.model.sites.len() { price } else { 1. };
                let order = if seed == 0 {
                    1.
                } else {
                    0.92 + 0.16 * mix(i ^ seed) as f64 / u32::MAX as f64
                };
                gain[i] = if before > after + price {
                    order * (before - after) / cost.max(0.05)
                } else {
                    0.
                };
                changed[i] = false;
            }
            if gain[i] > best_value {
                best_value = gain[i];
                best = Some(i);
            }
        }
        let Some(i) = best else {
            break;
        };
        s.set(p, i, true);
        open[i] = false;
        for &j in &p.vars[i].conflicts {
            open[j] = false;
        }
        for &(j, _) in &p.vars[i].peers {
            changed[j] = true;
        }
        for &k in &p.vars[i].hits {
            for &j in &p.clauses[k].choices {
                changed[j] = true;
            }
            if let Some(j) = p.clauses[k].trigger {
                changed[j] = true;
            }
        }
    }
}

/// Local branch and bound removes one pad, then follows only production
/// groups that lost service. The search budget bounds both the number of
/// displaced towers and the total number of trial moves.
struct Repair<'a> {
    old: Vec<f64>,
    locked: Vec<bool>,
    prices: Vec<f64>,
    evaluations: usize,
    root: usize,
    problem: &'a Problem<'a>,
}

impl Repair<'_> {
    fn visit(&mut self, state: &mut State, delta: f64, depth: usize) -> bool {
        if delta < -1e-5 {
            return true;
        }
        if self.evaluations == 0 || depth == 0 {
            return false;
        }
        let p = self.problem;
        let pivot = (0..p.clauses.len())
            .filter(|&k| state.deficit(p, k) > self.old[k] + 1e-6)
            .min_by_key(|&k| p.clauses[k].choices.len());
        let Some(k) = pivot else {
            return false;
        };
        let before = state.deficit(p, k);
        let mut moves = Vec::new();
        let mut change = Exchange::default();
        for &i in &p.clauses[k].choices {
            if state.selected[i]
                || i == self.root
                || p.vars[i].conflicts.iter().any(|&j| self.locked[j])
            {
                continue;
            }
            let shift = change.apply(state, p, i, &self.prices);
            self.evaluations = self.evaluations.saturating_sub(1);
            if delta + shift < -1e-5 {
                return true;
            }
            if depth > 1 && change.displaced.len() < depth && state.deficit(p, k) < before - 1e-6 {
                moves.push((shift, i));
            }
            change.revert(state, p, i);
        }
        moves.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (shift, i) in moves.into_iter().take(4) {
            self.locked[i] = true;
            change.apply(state, p, i, &self.prices);
            let ok = self.visit(state, delta + shift, depth - 1);
            self.locked[i] = false;
            if ok {
                return true;
            }
            change.revert(state, p, i);
            if self.evaluations == 0 {
                break;
            }
        }
        false
    }
}

fn improve(state: &mut State, p: &Problem) {
    let n = p.model.sites.len();
    let mut repair = Repair {
        old: Vec::new(),
        locked: vec![false; p.vars.len()],
        prices: vec![1.; p.clauses.len()],
        evaluations: 0,
        root: 0,
        problem: p,
    };
    for pass in 0..2 {
        let mut order = (0..n).filter(|&i| state.selected[i]).collect::<Vec<_>>();
        order.sort_by(|&i, &j| p.vars[j].cost.total_cmp(&p.vars[i].cost).then(i.cmp(&j)));
        let mut count = 0;
        for i in order {
            if !state.selected[i] {
                continue;
            }
            let v = &p.vars[i];
            repair.old.clear();
            repair
                .old
                .extend((0..p.clauses.len()).map(|k| state.deficit(p, k)));
            state.set(p, i, false);
            let delta = v
                .hits
                .iter()
                .map(|&k| state.deficit(p, k) - repair.old[k])
                .sum::<f64>()
                - state.marginal(v);
            repair.evaluations = if v.cost > 1. { 1500 } else { 160 };
            repair.root = i;
            if repair.visit(state, delta, if pass == 0 { 3 } else { 4 }) {
                count += 1;
            } else {
                state.set(p, i, true);
            }
        }
        if count == 0 {
            break;
        }
        polish(state, p);
    }
}

fn search(p: &Problem, seed: usize, initial: &BTreeSet<P>, budget: usize) -> State {
    let mut best = p.state();
    let mut best_value = best.cost(p);
    let mut pressure = vec![1.0_f64; p.clauses.len()];
    let mut candidate = Exchange::default();
    let mut moved = vec![0; p.vars.len()];
    for restart in 0..3 {
        moved.fill(0);
        let mut s = p.state();
        if restart == 0 && !initial.is_empty() {
            for (i, v) in p.vars.iter().take(p.model.sites.len()).enumerate() {
                if initial.contains(&v.pos) && v.conflicts.iter().all(|&j| !s.selected[j]) {
                    s.set(p, i, true);
                }
            }
        }
        let salt = seed.wrapping_add(restart * 991);
        greedy(&mut s, p, salt);
        polish(&mut s, p);
        let mut since = 0usize;
        for iter in 1..=budget {
            let current = s.cost(p);
            if current + 1e-5 < best_value {
                best = s.clone();
                best_value = current;
                since = 0;
            }
            let mut targets = Vec::new();
            for (k, pressure) in pressure.iter_mut().enumerate() {
                if s.ratio(p, k) + EPS < 1. {
                    targets.push(k);
                    *pressure = (*pressure + 0.04).min(8.);
                }
            }
            if targets.is_empty() {
                break;
            }
            if since > budget / 3 {
                break;
            }
            let hash = mix(salt ^ iter) as usize;
            let k = targets[hash % targets.len()];
            let mut choice = None;
            let mut score = f64::INFINITY;
            let mut options = p.clauses[k].choices.clone();
            if let Some(trigger) = p.clauses[k].trigger {
                for &t in &p.vars[trigger].hits {
                    if t < p.rows.len() {
                        options.extend_from_slice(&p.clauses[t].choices);
                    }
                }
            }
            for i in options {
                if s.selected[i] || moved[i] > iter {
                    continue;
                }
                let delta = candidate.apply(&mut s, p, i, &pressure);
                let noise = mix(i ^ hash) as f64 / u32::MAX as f64;
                let rank = delta + noise * (0.6 + delta.abs() * 0.08);
                candidate.revert(&mut s, p, i);
                if rank < score {
                    score = rank;
                    choice = Some(i);
                }
            }
            if let Some(i) = choice {
                candidate.apply(&mut s, p, i, &pressure);
                for &j in &candidate.displaced {
                    moved[j] = iter + 3 + (hash ^ j) % 8;
                }
            } else if let Some(i) = p.clauses[k].trigger {
                if s.selected[i] {
                    s.set(p, i, false);
                    moved[i] = iter + 8;
                }
            }
            since += 1;
            if iter % 31 == 0 {
                polish(&mut s, p);
            }
        }
        if (0..p.clauses.len()).all(|k| best.ratio(p, k) + EPS >= 1.) {
            break;
        }
    }
    polish(&mut best, p);
    improve(&mut best, p);
    best
}

pub(super) fn solve(
    m: &Model,
    rows: &[Row],
    costs: &BTreeMap<P, f64>,
    pads: &Pads,
    margin: f64,
    seed: usize,
    initial: &BTreeSet<P>,
) -> Solution {
    // Branch bounds are cuts. An inactive bound must not change any
    // marginal gain, tie-break or search budget of the primary model.
    let split = rows.partition_point(|r| r.branch.is_none());
    let mut active = rows[..split].to_vec();
    let mut pending = rows[split..].iter().collect::<Vec<_>>();
    let mut retained = initial.clone();
    let mut limited = vec![false; m.groups.len()];
    loop {
        let p = Problem::new(m, &limited, &active, costs, pads, margin);
        let budget = (12 * p.clauses.len()).clamp(128, 1800);
        let state = search(&p, seed, &retained, budget);
        let mut violated = Vec::new();
        pending.retain(|&row| {
            if row.branch.as_ref().unwrap().ratio(m, &state.fixed) + EPS < 1. {
                violated.push(row.clone());
                false
            } else {
                true
            }
        });
        // Activate transfer ceilings on a row only when the nominal solution
        // relies on service that its installed contacts cannot deliver.
        let mut supplied = vec![0.; m.groups.len()];
        for (c, &n) in m.clients.iter().zip(&state.fixed) {
            supplied[c.group] += c.rate(&m.speeds, n);
        }
        let result = state.solution(&p);
        if !result.valid() {
            return result;
        }
        let mut clipped = false;
        for row in &rows[..split] {
            if row.ratio(m, &supplied) + EPS < 1. {
                for &k in row.lines.iter().flatten() {
                    clipped |= !limited[k];
                    limited[k] = true;
                }
            }
        }
        if violated.is_empty() && !clipped {
            return result;
        }
        retained = result.anchors;
        active.extend(violated);
    }
}

pub(super) fn check_anchors(
    m: &Model,
    rows: &[Row],
    sites: &BTreeSet<P>,
    margin: f64,
) -> Option<Solution> {
    let limited = vec![true; m.groups.len()];
    let none = Pads {
        side: 1,
        needs: Vec::new(),
    };
    let problem = Problem::new(m, &limited, rows, &BTreeMap::new(), &none, margin);
    let mut state = problem.state();
    for (i, site) in m.sites.iter().enumerate() {
        if sites.contains(&site.pos) {
            if problem.vars[i]
                .conflicts
                .iter()
                .any(|&id| state.selected[id])
            {
                return None;
            }
            state.set(&problem, i, true);
        }
    }
    let result = state.solution(&problem);
    (result.valid() && result.anchors.len() == sites.len()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{for_layout, Job};
    use crate::synthesis::lower;

    #[test]
    fn paired_beacon_cost_survives_multiple_displacements_and_rollback() {
        let points = [P(0,0),P(9,0),P(18,0),P(1,0)];
        let model = Model {
            groups: vec![], clients: vec![], speeds: vec![], demand: vec![], fixed: vec![],
            sites: points.iter().map(|&pos| super::super::Site{pos,ids:vec![],span:0}).collect(),
            pad_pairs: vec![(points[0],points[1]),(points[1],points[2])],
        };
        let pads=Pads{side:1,needs:vec![]};
        let p=Problem::new(&model,&[],&[],&BTreeMap::new(),&pads,0.);
        let mut s=p.state();
        for i in 0..3 {s.set(&p,i,true);}
        let full=s.cost;
        assert!((full-7./3.).abs()<EPS);
        assert!(s.marginal(&p.vars[1])>0.);
        let mut edit=Exchange::default();
        let delta=edit.apply(&mut s,&p,3,&[]);
        assert!(!s.selected[0] && s.selected[3]);
        assert!((s.cost-full-delta).abs()<EPS && delta>0.);
        edit.revert(&mut s,&p,3);
        assert!((s.cost-full).abs()<EPS);
        trim(&mut s,&p,&[]);
        assert!(!s.selected.iter().any(|v|*v));
        assert!(s.cost.abs()<EPS);
    }

    #[test]
    fn shared_output_pools_completed_units_but_not_intermediates() {
        let job =
            Job::parse(r#"{"spm":14400,"design":{"bridge":8,"feed_mode":"forward"}}"#).unwrap();
        let plan = for_layout(&job).unwrap();
        let g = lower(&job, &plan, 0).unwrap();
        let b = g
            .blocks
            .iter()
            .find(|b| b.details["bridge"].as_u64().is_some_and(|n| n >= 2))
            .unwrap();
        let cell = &b.cell;
        let units = b.details["bridge"].as_u64().unwrap() as usize;
        let offset = P(3, 3) - cell.origin;
        let mut board = super::super::Board::default();
        board.append(&cell.board, offset).unwrap();
        let cells = std::slice::from_ref(cell);
        let m = Model::new(&board, cell.size + P(6, 6), &[], &plan, cells, &[offset]);
        let clauses = rows(&m, cells, &[offset], true, true, None);
        let pooled = clauses.iter().find(|r| r.lines.len() == units).unwrap();
        assert!(pooled.lines.iter().all(|t| t.len() == 2
            && m.groups[t[0]].positions.len() == 2
            && m.groups[t[1]].positions.len() == 1));
        let mut capacity = m.demand.clone();
        let (a, b) = (&pooled.lines[0], &pooled.lines[1]);
        capacity[a[0]] *= 1.5;
        capacity[b[0]] *= 0.5;
        assert!(pooled.ratio(&m, &capacity) < 1.);
        capacity[a[1]] *= 1.5;
        assert!((pooled.ratio(&m, &capacity) - 1.).abs() < EPS);
        assert!(rows(&m, cells, &[offset], false, true, None)
            .iter()
            .all(|r| r.lines.len() == 1));

        let mut broken = cell.clone();
        let isolated = m.groups[a[0]].positions[0] - offset;
        let local = broken.board.clone();
        broken.board.entities.retain(|e| {
            !e.name.ends_with("inserter")
                || local
                    .get(e.pos.step(e.d, -1))
                    .is_none_or(|t| t.pos != isolated)
        });
        let clauses = rows(
            &m,
            std::slice::from_ref(&broken),
            &[offset],
            true,
            true,
            None,
        );
        assert!(clauses.iter().all(|r| r.lines.len() == 1));
    }
}

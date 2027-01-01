//! Joint coverage of adjacent production rows. Capacity is additive within
//! one row, while beacon transmission has decreasing marginal gain per machine.

use crate::board::*;
use crate::catalog::{data, Map};
use crate::cell::Cell;
use crate::fabric::Link;
use crate::plan::{Answer, Plan, Process, EPS};
use std::collections::{BTreeMap, BTreeSet};

mod allocation;
mod balance;
mod compact;
pub(crate) use balance::{balance, reflections};
mod feeds;
mod delivery;
mod lines;
mod outlook;
pub(crate) use outlook::outlook;
pub(crate) use lines::align as straighten;
mod replay;
mod routing;
pub(crate) mod sharing;
mod transfer;
pub(crate) use compact::place as assign_compact;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use routing::quote;
pub(crate) use routing::{coverage, estimated_coverage, margin, project, route, DEFAULT_PRICE};

struct Consumer {
    group: usize,
    size: P,
    pos: P,
    limit: f64,
}

impl Consumer {
    fn rate(&self, speeds: &[Speeds], n: usize) -> f64 {
        speeds[self.group][n].min(self.limit)
    }

    fn sites(&self) -> impl Iterator<Item = P> {
        let lo=self.pos-P(self.size.0/2,self.size.1/2);
        let r=data().beacon.reach+1;
        rect(lo-P(r,r),lo+self.size+P(r,r))
    }
}

pub(crate) fn coverage_at(b: &Board, pos: P, side: i32) -> usize {
    coverage_on(b, pos, P(side,side))
}

pub(crate) fn coverage_on(b:&Board,pos:P,size:P)->usize {
    Consumer {
        group: 0,
        limit: f64::INFINITY,
        pos,
        size,
    }
    .sites()
    .filter(|&p| b.get(p).is_some_and(|e| e.name == BEACON && e.pos == p))
    .count()
}

pub(crate) fn commissioned_capacity(b: &Board, op: &Process, pos: P) -> f64 {
    let size=b.get(pos).map_or_else(||data().machines[&op.machine].size_at(0),|e|e.size);
    let count=coverage_on(b,pos,size);
    op.capacity(count).min(transfer::limit(b, pos, op, true))
}

struct Site {
    pos: P,
    ids: Vec<usize>,
    span: i32,
}

fn possible(
    b: &Board,
    clients: &[Consumer],
    size: P,
    links: &[Link],
    speeds: &[Speeds],
) -> Vec<Site> {
    if !speeds.iter().any(Speeds::receives) {
        return Vec::new();
    }
    let mut blocked = vec![false; size.area() as usize];
    let mut ban = |p: P| {
        if p.inside(size) {
            blocked[p.index(size.0)] = true;
        }
    };
    for &p in b.occ.keys().chain(&b.reserved) {
        ban(p);
    }
    for v in links {
        ban(v.from.next());
        ban(v.to.before());
    }
    for (p, d, _) in &b.faces {
        if b.get(*p).is_some_and(|e| e.name == "pipe") {
            ban(p.step(*d, 1));
        }
    }
    for (p, k, out) in &b.ports {
        if data().is_fluid(k) {
            ban(p.step(if *out { W } else { E }, 1));
        }
    }
    let mut table = BTreeMap::<P, Vec<usize>>::new();
    for (i, m) in clients.iter().enumerate() {
        if !speeds[m.group].receives() {
            continue;
        }
        for p in m.sites() {
            if p.0 < 2 || p.0 >= size.0 - 2 || p.1 < 1 || p.1 >= size.1 - 1 {
                continue;
            }
            if square(p, 3).any(|q| blocked[q.index(size.0)]) {
                continue;
            }
            table.entry(p).or_default().push(i);
        }
    }
    table
        .into_iter()
        .map(|(pos, ids)| {
            let ys = ids.iter().map(|&i| clients[i].pos.1);
            let span = ys.clone().max().unwrap() - ys.min().unwrap();
            Site { pos, ids, span }
        })
        .collect()
}

struct Group {
    node: Option<(usize,f64)>,
    positions: Vec<P>,
    rates: Vec<(usize, f64)>,
}

fn groups(cells: &[Cell], offsets: &[P]) -> Vec<Group> {
    let mut out = Vec::new();
    for (cell, &delta) in cells.iter().zip(offsets) {
        let first = out.len();
        for mut spec in cell.demands() {
            if spec.centers.is_empty() {
                continue;
            }
            spec.centers.iter_mut().for_each(|p| *p = *p + delta);
            spec.centers.sort_unstable();
            if let Some(g) = out[first..]
                .iter_mut()
                .find(|g: &&mut Group| g.positions == spec.centers)
            {
                g.rates.push((spec.step, spec.required));
            } else {
                out.push(Group {
                    node:None,
                    positions: spec.centers,
                    rates: vec![(spec.step, spec.required)],
                });
            }
        }
    }
    out
}

impl Group {
    fn name<'a>(&self,plan:&'a Plan)->&'a str{
        match self.node {
            Some((i,_))=>&plan.nodes[i].entity,
            None=>&plan.processes[self.rates[0].0].recipe,
        }
    }
    fn limit(&self, b: &Board, plan: &Plan, pos: P) -> f64 {
        match self.rates.as_slice() {
            &[(step, _)] => transfer::limit(b, pos, &plan.processes[step], false),
            _ => f64::INFINITY,
        }
    }

    // All time shares use the same machine and modules. Beacon speed changes
    // their capacities proportionally, leaving the recipe time ratio fixed.
    fn required(&self, plan: &Plan) -> f64 {
        if let Some((_,q))=self.node{return q}
        let speed = plan.processes[self.rates[0].0].capacity(0);
        self.rates
            .iter()
            .map(|&(i, q)| q * speed / plan.processes[i].capacity(0))
            .sum()
    }
}

fn targets(b: &Board, groups: &[Group], plan: &Plan) -> Vec<Consumer> {
    groups
        .iter()
        .enumerate()
        .flat_map(|(i, g)| {
            let side = data().machines[&plan.processes[g.rates[0].0].machine].size;
            g.positions.iter().map(move |&pos| Consumer {
                group: i,
                limit: g.limit(b, plan, pos),
                size:b.get(pos).map_or(P(side,side),|e|e.size),
                pos,
            })
        })
        .collect()
}

struct Speeds(Vec<f64>);

impl Speeds {
    fn receives(&self) -> bool {
        self.0.len() > 1
    }
}

impl std::ops::Index<usize> for Speeds {
    type Output = f64;
    fn index(&self, n: usize) -> &f64 {
        &self.0[n.min(self.0.len() - 1)]
    }
}

fn greedy(
    sites: &[Site],
    clients: &[Consumer],
    speeds: &[Speeds],
    demand: &[f64],
    phase: usize,
    fixed: &[usize],
) -> Option<Vec<P>> {
    let mut available = vec![true; sites.len()];
    let mut coverage = fixed.to_vec();
    let mut total = vec![0.; speeds.len()];
    for (m, &n) in clients.iter().zip(fixed) {
        total[m.group] += m.rate(speeds, n);
    }
    let mut taken = Vec::new();
    let mut delta = vec![0.; total.len()];
    let mut hits = Vec::new();
    let mut axes = BTreeSet::new();
    while total.iter().zip(demand).any(|(a, b)| a + EPS < *b) {
        let mut best = None;
        let mut high = 0i64;
        for (j, s) in sites.iter().enumerate() {
            if !available[j] {
                continue;
            }
            for &id in &s.ids {
                let k = clients[id].group;
                let n = coverage[id];
                if total[k] + EPS >= demand[k] || n + 1 >= speeds[k].0.len() {
                    continue;
                }
                let gain = clients[id].rate(speeds, n + 1) - clients[id].rate(speeds, n);
                if gain <= 0. {
                    continue;
                }
                if delta[k] == 0. {
                    hits.push(k);
                }
                delta[k] += gain;
            }
            let mut gain = 0.;
            for &k in &hits {
                let rem = demand[k] - total[k];
                let base = speeds[k][1] - speeds[k][0];
                if base > 0. {
                    gain += delta[k].min(rem) / base + 0.025;
                }
                delta[k] = 0.;
            }
            hits.clear();
            if gain <= 0. {
                continue;
            }
            let p = s.pos;
            let lattice = (p.0 - phase as i32).rem_euclid(3) == 0;
            let score = (gain * 10000.).round() as i64
                + i64::from(s.span > 3) * 320
                + i64::from(lattice) * 150
                + i64::from(axes.contains(&p.1)) * 95
                + i64::from(s.ids.len().min(6) as i32) * 23;
            if score > high {
                high = score;
                best = Some(j);
            }
        }
        let s = &sites[best?];
        axes.insert(s.pos.1);
        for &id in &s.ids {
            let k = clients[id].group;
            let prev = coverage[id];
            total[k] += clients[id].rate(speeds, prev + 1) - clients[id].rate(speeds, prev);
            coverage[id] += 1;
        }
        taken.push(s);
        for (candidate, free) in sites.iter().zip(&mut available) {
            if *free
                && (candidate.pos.0 - s.pos.0).abs() < 3
                && (candidate.pos.1 - s.pos.1).abs() < 3
            {
                *free = false;
            }
        }
    }
    // A later tower can also cover a row that was completed earlier.
    let mut result = Vec::new();
    for s in taken.into_iter().rev() {
        for &id in &s.ids {
            let k = clients[id].group;
            let n = coverage[id];
            total[k] -= clients[id].rate(speeds, n) - clients[id].rate(speeds, n - 1);
        }
        if s.ids.iter().any(|&id| {
            let k = clients[id].group;
            total[k] + EPS < demand[k]
        }) {
            for &id in &s.ids {
                let k = clients[id].group;
                let n = coverage[id];
                total[k] += clients[id].rate(speeds, n) - clients[id].rate(speeds, n - 1);
            }
            result.push(s.pos);
        } else {
            for &id in &s.ids {
                coverage[id] -= 1;
            }
        }
    }
    Some(result)
}

struct Model {
    groups: Vec<Group>,
    clients: Vec<Consumer>,
    speeds: Vec<Speeds>,
    demand: Vec<f64>,
    fixed: Vec<usize>,
    sites: Vec<Site>,
    pad_pairs: Vec<(P, P)>,
}

impl Model {
    fn rate(&self, id: usize, n: usize) -> f64 {
        self.clients[id].rate(&self.speeds, n)
    }

    fn new(b: &Board, size: P, links: &[Link], plan: &Plan, cells: &[Cell], offsets: &[P]) -> Self {
        let groups = groups(cells, offsets);
        Self::from_groups(b, b, size, links, plan, groups)
    }

    fn from_groups(
        b: &Board,
        clearances: &Board,
        size: P,
        links: &[Link],
        plan: &Plan,
        mut groups: Vec<Group>,
    ) -> Self {
        let mut clients = targets(b, &groups, plan);
        let mut speeds = groups
            .iter()
            .map(|c| {
                let op = &plan.processes[c.rates[0].0];
                let max = if op.beacons {
                    data().beacon.profile.len()
                } else {
                    0
                };
                Speeds((0..=max).map(|k| op.capacity(k)).collect())
            })
            .collect::<Vec<_>>();
        let mut demand = groups.iter().map(|c| c.required(plan)).collect::<Vec<_>>();
        // An isolated outlet cannot borrow spare throughput from another
        // branch. A single physical pad may serve many independent loads.
        for (i,n) in plan.nodes.iter().enumerate() {
            let Some(profile)=n.profile.as_ref() else{continue};
            if !n.coverage_required(){continue}
            for e in b.entities.iter().filter(|e|e.attrs["tags"]["factorithm_node"]==n.id){
                let required=n.required_at(e);
                if required<=profile.capacity[0]+EPS {continue}
                let group=groups.len();
                groups.push(Group{node:Some((i,required)),positions:vec![e.pos],rates:vec![]});
                clients.push(Consumer{group,pos:e.pos,size:e.size,limit:f64::INFINITY});
                speeds.push(Speeds(profile.capacity.clone()));
                demand.push(required);
            }
        }
        let anchors: BTreeSet<_> = b
            .entities
            .iter()
            .filter(|e| e.name == BEACON)
            .map(|e| e.pos)
            .collect();
        let fixed = clients
            .iter()
            .map(|m| {
                if speeds[m.group].receives() {
                    m.sites().filter(|p| anchors.contains(p)).count()
                } else {
                    0
                }
            })
            .collect::<Vec<_>>();
        let sites = possible(clearances, &clients, size, links, &speeds);
        Self {
            groups,
            clients,
            speeds,
            demand,
            fixed,
            sites,
            pad_pairs: Vec::new(),
        }
    }

    fn greedy(&self, trial: usize) -> Option<Vec<P>> {
        (0..3)
            .filter_map(|iteration| {
                greedy(
                    &self.sites,
                    &self.clients,
                    &self.speeds,
                    &self.demand,
                    (trial % 3) + iteration,
                    &self.fixed,
                )
            })
            .min_by_key(Vec::len)
    }
}

/// Solve a local group in the same coordinate system as the containing board.
#[allow(clippy::too_many_arguments)]
pub(crate) fn local(
    b: &Board,
    size: P,
    plan: &Plan,
    cell: &Cell,
    offset: P,
    margin: f64,
    seed: usize,
    costs: &BTreeMap<P, f64>,
    initial: &BTreeSet<P>,
) -> Option<Vec<P>> {
    let cells = std::slice::from_ref(cell);
    let m = Model::new(b, size, &[], plan, cells, &[offset]);
    let rows = allocation::rows(&m, cells, &[offset], false, false, None);
    let none = crate::power::guard::Pads {
        side: 1,
        needs: Vec::new(),
    };
    let solution = allocation::solve(&m, &rows, costs, &none, margin, seed, initial);
    solution
        .valid()
        .then(|| solution.anchors.into_iter().collect())
}

pub fn assign(
    b: &mut Board,
    size: P,
    links: &[Link],
    plan: &Plan,
    cells: &[Cell],
    offsets: &[P],
    trial: usize,
) -> Answer<()> {
    let best = Model::new(b, size, links, plan, cells, offsets)
        .greedy(trial)
        .ok_or("布置后的插件塔可用位置无法满足生产负荷")?;
    for p in best {
        b.beacon(p)?;
    }
    Ok(())
}

/// Use powered, unoccupied pads for residual capacity only. The gain of a pad
/// is capped by each row's remaining shortfall, including time-shared machines.
pub(crate) fn reserve(
    b: &mut Board,
    size: P,
    job: &crate::plan::Job,
    plan: &Plan,
    cells: &[Cell],
    offsets: &[P],
) -> Answer<()> {
    if !job.beacons {
        return Ok(());
    }
    let Some(margin) = job
        .allocation
        .get("reserve_margin")
        .and_then(serde_json::Value::as_f64)
        .filter(|&m| m > 0.)
    else {
        return Ok(());
    };
    let mut m = Model::new(b, size, &[], plan, cells, offsets);
    let supplied = (!job.platform())
        .then(|| crate::power::supplied_tiles(b, job))
        .transpose()?;
    let (lo, hi) = b.bounds();
    m.sites.retain(|s| {
        supplied
            .as_ref()
            .is_none_or(|tiles| square(s.pos, 3).any(|p| tiles.contains(&p)))
            && square(s.pos, 3).all(|p| (p - lo).inside(hi - lo))
    });
    let mut remaining: Vec<_> = m.demand.iter().map(|q| q * (1. + margin)).collect();
    for (consumer, &n) in m.clients.iter().zip(&m.fixed) {
        remaining[consumer.group] -= consumer.rate(&m.speeds, n);
    }
    loop {
        let mut best = None;
        let mut high = EPS;
        for s in &m.sites {
            let mut change = BTreeMap::<usize, f64>::new();
            for &i in &s.ids {
                let k = m.clients[i].group;
                let n = m.fixed[i];
                *change.entry(k).or_default() += m.rate(i, n + 1) - m.rate(i, n);
            }
            let gain = change
                .iter()
                .map(|(&k, &v)| v.min(remaining[k].max(0.)) / m.demand[k].max(EPS))
                .sum::<f64>();
            if gain > high {
                high = gain;
                best = Some((s, change));
            }
        }
        let Some((s, change)) = best else {
            break;
        };
        let p = s.pos;
        b.beacon(p)?;
        for (k, q) in change {
            remaining[k] -= q;
        }
        for &i in &s.ids {
            m.fixed[i] += 1;
        }
        m.sites
            .retain(|t| (p.0 - t.pos.0).abs() >= 3 || (p.1 - t.pos.1).abs() >= 3);
    }
    Ok(())
}

pub fn capacity(
    b: &Board,
    plan: &Plan,
    cells: &[Cell],
    offsets: &[P],
) -> Answer<(Map<f64>, Map<usize>)> {
    let beacons: BTreeSet<_> = b
        .entities
        .iter()
        .filter(|e| e.name == BEACON)
        .map(|e| e.pos)
        .collect();
    let mut capacity = Map::<f64>::new();
    let mut machines = Map::new();
    for g in groups(cells, offsets) {
        let base = &plan.processes[g.rates[0].0];
        let counts = g
            .positions
            .iter()
            .map(|&pos| {
                let m = Consumer {
                    pos,
                    group: 0,
                    limit: f64::INFINITY,
                    size:b.get(pos).map_or_else(||data().machines[&base.machine].size_at(0),|e|e.size),
                };
                m.sites().filter(|p| beacons.contains(p)).count()
            })
            .collect::<Vec<_>>();
        let mut duty = 0.;
        for &(step, rate) in &g.rates {
            let op = &plan.processes[step];
            let speed = counts
                .iter()
                .zip(&g.positions)
                .map(|(&k, &p)| op.capacity(k).min(transfer::limit(b, p, op, true)))
                .sum::<f64>();
            *capacity.entry(op.recipe.clone()).or_default() += speed;
            *machines.entry(op.recipe.clone()).or_insert(0usize) += counts.len();
            // Filtered buffers can drain while the machine crafts the other
            // recipe. Only machine time is shared between these discharges.
            if g.rates.len() > 1 {
                duty += rate / counts.iter().map(|&n| op.capacity(n)).sum::<f64>();
            }
        }
        if g.rates.len() > 1 && duty > 1. + EPS {
            return Err(format!("{} 的共享机器总负荷超限", base.recipe));
        }
    }
    Ok((capacity, machines))
}

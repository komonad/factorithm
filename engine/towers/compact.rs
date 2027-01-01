//! Bound the available speed per row before selecting mutually disjoint
//! beacon pads. A selected anchor can serve several independent groups.

use super::{Answer, Board, Cell, Link, Model, Plan, Site, EPS, P};
use crate::board::{square, BEACON};
use crate::catalog::label;
use std::cmp::Reverse;
use std::collections::BTreeMap;

/// Every subset of anchors inside one 3×3 tile box is a clique. Partitioning
/// the free anchors in four orders yields independent upper bounds.
fn bound(points: &[P]) -> usize {
    if points.len() < 2 {
        return points.len();
    }
    let mut limit = points.len();
    let mut rows = Vec::with_capacity(limit);
    let mut ys = Vec::with_capacity(limit);
    for (transpose, sign) in [(false, 1), (false, -1), (true, 1), (true, -1)] {
        rows.clear();
        rows.extend(points.iter().map(|&P(x, y)| {
            if transpose {
                (sign * y, x)
            } else {
                (sign * x, y)
            }
        }));
        rows.sort_unstable();
        let mut start = 0;
        let mut count = 0;
        while start < rows.len() {
            let end = rows[start].0 + 2;
            ys.clear();
            while start < rows.len() && rows[start].0 <= end {
                ys.push(rows[start].1);
                start += 1;
            }
            ys.sort_unstable();
            let mut top = i32::MIN;
            for &y in &ys {
                if y > top {
                    count += 1;
                    top = y + 2;
                }
            }
        }
        limit = limit.min(count);
    }
    limit
}

struct Index {
    by_pos: BTreeMap<P, usize>,
    clients: Vec<Vec<usize>>,
    groups: Vec<Vec<usize>>,
    sites: Vec<Vec<usize>>,
    overlap: Vec<Vec<usize>>,
}

impl Index {
    fn new(m: &Model) -> Self {
        let mut clients = vec![Vec::new(); m.clients.len()];
        let mut groups = vec![Vec::new(); m.groups.len()];
        let mut sites = vec![Vec::new(); m.groups.len()];
        for (i, c) in m.clients.iter().enumerate() {
            groups[c.group].push(i);
        }
        let mut by_pos = BTreeMap::new();
        for (i, s) in m.sites.iter().enumerate() {
            by_pos.insert(s.pos, i);
            for &j in &s.ids {
                clients[j].push(i);
                let owners = &mut sites[m.clients[j].group];
                if owners.last() != Some(&i) {
                    owners.push(i);
                }
            }
        }
        let overlap = m
            .sites
            .iter()
            .map(|s| {
                square(s.pos, 5)
                    .filter_map(|p| by_pos.get(&p).copied())
                    .collect()
            })
            .collect();
        Self {
            by_pos,
            clients,
            groups,
            sites,
            overlap,
        }
    }
}

struct Cover<'a> {
    m: &'a Model,
    index: &'a Index,
    blocked: Vec<u16>,
    count: Vec<usize>,
    total: Vec<f64>,
}

impl<'a> Cover<'a> {
    fn new(m: &'a Model, index: &'a Index) -> Self {
        let mut total = vec![0.; m.groups.len()];
        for (c, &count) in m.clients.iter().zip(&m.fixed) {
            total[c.group] += c.rate(&m.speeds, count);
        }
        Self {
            m,
            index,
            blocked: vec![0; m.sites.len()],
            count: m.fixed.clone(),
            total,
        }
    }

    fn update(&mut self, site: usize, add: bool) {
        for &k in &self.index.overlap[site] {
            if add {
                self.blocked[k] += 1;
            } else {
                self.blocked[k] -= 1;
            }
        }
        for &client in &self.m.sites[site].ids {
            let group = self.m.clients[client].group;
            let counts = &mut self.count[client];
            let previous = *counts;
            if add {
                *counts += 1;
            } else {
                *counts -= 1;
            }
            self.total[group] += self.m.rate(client, *counts) - self.m.rate(client, previous);
        }
    }

    fn active(&self, g: usize) -> bool {
        self.total[g] + EPS < self.m.demand[g]
    }

    fn optimistic(&self, group: usize) -> f64 {
        let mut maximum = 0.;
        let mut free = Vec::new();
        for &id in &self.index.groups[group] {
            free.clear();
            free.extend(
                self.index.clients[id]
                    .iter()
                    .filter(|&&s| self.blocked[s] == 0)
                    .map(|&s| self.m.sites[s].pos),
            );
            maximum += self.m.rate(id, self.count[id] + bound(&free));
        }
        maximum
    }

    fn increment(&self, group: usize, site: &Site) -> f64 {
        site.ids
            .iter()
            .filter(|&&id| self.m.clients[id].group == group)
            .map(|&id| {
                let n = self.count[id];
                self.m.rate(id, n + 1) - self.m.rate(id, n)
            })
            .sum()
    }

    fn affected(&self, site: usize) -> Vec<usize> {
        let mut adjacent = self.index.overlap[site]
            .iter()
            .flat_map(|&q| self.m.sites[q].ids.iter())
            .map(|&id| self.m.clients[id].group)
            .filter(|&g| self.active(g))
            .collect::<Vec<_>>();
        adjacent.sort_unstable();
        adjacent.dedup();
        adjacent
    }

    fn complete(&self) -> bool {
        (0..self.total.len()).all(|g| !self.active(g))
    }

    /// Once a row is tight, allow a placement only when all rows it can
    /// interfere with still have enough independently attainable capacity.
    fn constrained(mut self, order: &[usize], phase: i32) -> Option<Vec<P>> {
        let mut chosen = Vec::new();
        for &g in order {
            while self.active(g) {
                let mut options = Vec::new();
                for &id in &self.index.sites[g] {
                    if self.blocked[id] > 0 {
                        continue;
                    }
                    let site = &self.m.sites[id];
                    let own = self.increment(g, site);
                    if own <= 0. {
                        continue;
                    }
                    let mut gain = 0.;
                    let mut last = None;
                    for &v in &site.ids {
                        let row = self.m.clients[v].group;
                        if last == Some(row) || !self.active(row) {
                            continue;
                        }
                        last = Some(row);
                        let free =
                            (self.m.demand[row] - self.total[row]).min(self.increment(row, site));
                        gain += free / (self.m.speeds[row][1] - self.m.speeds[row][0]).max(EPS);
                    }
                    let score = (10000. * gain).round() as i64
                        + 460 * i64::from(site.span >= 6)
                        + 270 * i64::from((site.pos.0 - phase).rem_euclid(3) == 0)
                        - 12 * self.index.overlap[id].len() as i64;
                    options.push((Reverse(score), id));
                }
                options.sort_unstable();
                let mut selected = None;
                for (_, id) in options {
                    self.update(id, true);
                    if self
                        .affected(id)
                        .into_iter()
                        .all(|row| self.optimistic(row) + EPS >= self.m.demand[row])
                    {
                        selected = Some(id);
                        break;
                    }
                    self.update(id, false);
                }
                chosen.push(self.m.sites[selected?].pos);
            }
        }
        self.complete().then_some(chosen)
    }

    /// Use surplus contacts for straight, contiguous runs. Rechecking only
    /// groups covered by the lifted beacon is sufficient for a single move.
    fn align(mut self, initial: &[P], size: P, b: &Board) -> Vec<P> {
        let mut chosen = initial
            .iter()
            .map(|p| self.index.by_pos[p])
            .collect::<Vec<_>>();
        let mut grid = Cadence::new(size);
        for p in b
            .entities
            .iter()
            .filter(|e| e.name == BEACON)
            .map(|e| e.pos)
        {
            grid.add(p, true);
        }
        for &id in &chosen {
            self.update(id, true);
            grid.add(self.m.sites[id].pos, true);
        }
        for _ in 0..4 {
            let mut changed = false;
            let mut next = Vec::with_capacity(chosen.len());
            for original in chosen.into_iter().rev() {
                let site = &self.m.sites[original];
                self.update(original, false);
                grid.add(site.pos, false);
                let mut missing = site
                    .ids
                    .iter()
                    .map(|&id| self.m.clients[id].group)
                    .filter(|&g| self.active(g))
                    .collect::<Vec<_>>();
                missing.dedup();
                let Some(&first) = missing.iter().min_by_key(|&&g| self.index.sites[g].len())
                else {
                    changed = true;
                    continue;
                };
                let mut best = original;
                let mut score = grid.score(site);
                for &id in &self.index.sites[first] {
                    if self.blocked[id] > 0 || id == original {
                        continue;
                    }
                    let candidate = &self.m.sites[id];
                    let value = grid.score(candidate);
                    if value <= score {
                        continue;
                    }
                    if missing.iter().all(|&g| {
                        self.total[g] + self.increment(g, candidate) + EPS >= self.m.demand[g]
                    }) {
                        best = id;
                        score = value;
                    }
                }
                changed |= best != original;
                next.push(best);
                self.update(best, true);
                grid.add(self.m.sites[best].pos, true);
            }
            chosen = next;
            if !changed {
                break;
            }
        }
        debug_assert!(self.complete());
        chosen.into_iter().map(|id| self.m.sites[id].pos).collect()
    }
}

struct Cadence {
    size: P,
    taken: Vec<bool>,
    columns: Vec<i32>,
    rows: Vec<i32>,
}

impl Cadence {
    fn new(size: P) -> Self {
        Self {
            size,
            taken: vec![false; size.area() as usize],
            columns: vec![0; size.0 as usize],
            rows: vec![0; size.1 as usize],
        }
    }
    fn add(&mut self, p: P, insert: bool) {
        let delta = if insert { 1 } else { -1 };
        self.taken[p.index(self.size.0)] = insert;
        self.columns[p.0 as usize] += delta;
        self.rows[p.1 as usize] += delta;
    }
    fn score(&self, site: &Site) -> i32 {
        let p = site.pos;
        let present = |q: P| q.inside(self.size) && self.taken[q.index(self.size.0)];
        let axis = self.columns[p.0 as usize].min(8) + self.rows[p.1 as usize].min(8);
        let links = (0..4)
            .map(|d| i32::from(present(p.step(d, 3))))
            .sum::<i32>();
        let runs = (0..2)
            .map(|d| i32::from(present(p.step(d, 3)) && present(p.step(d, -3))))
            .sum::<i32>();
        let offset = [-3, 3]
            .into_iter()
            .flat_map(|dy| [-2, -1, 1, 2].into_iter().map(move |dx| p + P(dx, dy)))
            .filter(|&q| present(q))
            .count();
        150 * i32::from(site.span >= 6)
            + 22 * site.ids.len().min(8) as i32
            + 4 * axis
            + 70 * links
            + 48 * runs
            - 42 * offset as i32
    }
}

pub(crate) fn place(
    b: &mut Board,
    size: P,
    links: &[Link],
    plan: &Plan,
    cells: &[Cell],
    offsets: &[P],
    trial: usize,
) -> Answer<()> {
    let mut m = Model::new(b, size, links, plan, cells, offsets);
    let index = Index::new(&m);
    // Site ordering uses the nominal headroom. Reprice the row only when
    // an installed hand prevents the proposed anchors from meeting demand.
    let limits = m
        .clients
        .iter_mut()
        .map(|c| std::mem::replace(&mut c.limit, f64::INFINITY))
        .collect::<Vec<_>>();
    let draft = choose(b, size, plan, &m, &index, trial);
    for (c, limit) in m.clients.iter_mut().zip(limits) {
        c.limit = limit;
    }
    let feasible = |points: &[P]| {
        let mut cover = Cover::new(&m, &index);
        for p in points {
            cover.update(index.by_pos[p], true);
        }
        cover.complete()
    };
    let selected = match draft {
        Ok(points) if feasible(&points) => points,
        _ => choose(b, size, plan, &m, &index, trial)?,
    };
    for p in selected {
        b.beacon(p)?;
    }
    Ok(())
}

fn choose(
    b: &Board,
    size: P,
    plan: &Plan,
    m: &Model,
    index: &Index,
    trial: usize,
) -> Answer<Vec<P>> {
    let base = Cover::new(m, index);
    if base.complete() {
        return Ok(Vec::new());
    }
    let mut order = Vec::new();
    for (id, group) in m.groups.iter().enumerate() {
        if !base.active(id) {
            continue;
        }
        let limit = base.optimistic(id);
        let goal = m.demand[id];
        if limit + EPS < goal {
            let name=group.name(plan);
            return Err(format!(
                "{} 机组（首台 {:?}，共 {} 台）的插件塔空间不足，总需求 {:.3} 次/秒，总产能上限 {:.3} 次/秒",
                label(name),
                group.positions[0],
                group.positions.len(),
                goal,
                limit
            ));
        }
        let weight = (limit - goal) / (m.speeds[id][1] - m.speeds[id][0]).max(EPS);
        order.push(((weight * 1000.).round() as i64, index.sites[id].len(), id));
    }
    order.sort_unstable();
    let priority = order.into_iter().map(|(_, _, i)| i).collect::<Vec<_>>();
    let chosen = m
        .greedy(trial)
        .or_else(|| (0..3).find_map(|phase| Cover::new(m, index).constrained(&priority, phase)))
        .ok_or("相邻生产组无法同时满足插件塔覆盖")?;
    Ok(base.align(&chosen, size, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_anchor_in_a_three_tile_box_conflicts() {
        let points = square(P(3, 3), 3).collect::<Vec<_>>();
        assert_eq!(bound(&points), 1);
        let mut two = points.clone();
        two.extend(points.iter().map(|&p| p + P(3, 0)));
        assert_eq!(bound(&two), 2);
    }
}

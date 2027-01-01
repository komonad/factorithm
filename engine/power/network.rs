//! Connected set cover on buildable pole footprints. Each row can stand for
//! a receiver, a connection to an external supply, or a buried crossing
//! whose only surface obstruction is currently a pole.
use super::clearance::Clearance;
use super::{data, external_source, outlet, Board, Grid, Job, P, POWER};
use crate::board::{rect, square};
use crate::solver::Components;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

mod axial;
mod bridge;
mod spacing;
mod heterogeneous;
pub(super) use heterogeneous::solve as solve_mixed;

#[derive(Default)]
struct Preference {
    order: Vec<usize>,
    limits: [Option<usize>; 3],
}

impl Preference {
    fn new(job: &Job) -> Self {
        let mut order = Vec::new();
        let keys = job
            .optimize
            .iter()
            .filter_map(|v| {
                v.as_str()
                    .or_else(|| v.as_object()?.keys().next().map(String::as_str))
            })
            .chain(job.optimize.is_empty().then_some(job.objective.as_str()));
        for k in keys {
            let id = match k {
                "poles" | "entities" | "cost" | "cost_index" => 0,
                "diagonal_wires" => 1,
                "pole_axes" => 2,
                _ => continue,
            };
            if !order.contains(&id) {
                order.push(id);
            }
        }
        let limits = ["max_poles", "max_diagonal_wires", "max_pole_axes"].map(|k| {
            job.constraints
                .get(k)
                .and_then(|v| v.as_f64())
                .map(|n| n as usize)
        });
        Self { order, limits }
    }

    fn rank(&self, values: [usize; 3]) -> (usize, [usize; 3]) {
        let excess = self
            .limits
            .iter()
            .zip(values)
            .map(|(l, n)| n.saturating_sub(l.unwrap_or(n)))
            .sum();
        let mut rank = [0; 3];
        for (j, &i) in self.order.iter().enumerate() {
            rank[j] = values[i];
        }
        (excess, rank)
    }
}

struct Pads {
    preference: Preference,
    sites: Vec<P>,
    rows: Vec<Vec<usize>>,
    covers: Vec<Vec<usize>>,
    overlaps: Vec<Vec<usize>>,
    initial: Vec<usize>,
    range: i32,
    // Mixed grids store squared reach per site in half-tile coordinates.
    ranges: Vec<i32>,
    align: bool,
    cost: Vec<usize>,
}

impl Pads {
    fn reaches(&self, i:usize, j:usize, distance:i32)->bool {
        if self.ranges.is_empty() {
            distance <= self.range
        } else {
            distance <= self.ranges[i].min(self.ranges[j])
        }
    }

    fn spacing(&self, distance:i32)->i32 {
        if self.ranges.is_empty() {distance} else {distance/4}
    }

    fn reduce(mut rows:Vec<Vec<usize>>,site_count:usize)->Option<(Vec<Vec<usize>>,Vec<Vec<usize>>)> {
        // A superset of an existing row is automatically satisfied. Sites
        // remain distinct even when they serve exactly the same loads.
        rows.sort_unstable_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        rows.dedup();
        let mut retained: Vec<Vec<usize>> = Vec::new();
        let mut starts = vec![Vec::<usize>::new(); site_count];
        let mut covers = vec![Vec::<usize>::new(); site_count];
        let mut mark = vec![0; site_count];
        for (stamp, row) in rows.into_iter().enumerate() {
            for &i in &row {
                mark[i] = stamp + 1;
            }
            if row.iter().any(|&i| {
                starts[i]
                    .iter()
                    .any(|&k| retained[k].iter().all(|&s| mark[s] == stamp + 1))
            }) {
                continue;
            }
            let k = retained.len();
            let &pivot = row.iter().min_by_key(|&&i| starts[i].len())?;
            starts[pivot].push(k);
            for &i in &row {
                covers[i].push(k);
            }
            retained.push(row);
        }
        Some((retained,covers))
    }

    fn new(b: &Board, grid: &Grid, surface: &str) -> Option<Self> {
        Self::domain(b,grid,surface,None,false)
    }

    fn domain(b:&Board,grid:&Grid,surface:&str,clear:Option<&Clearance>,rectangle:bool)->Option<Self>{
        let mut old = BTreeSet::new();
        let mut rods = Vec::new();
        let mut internal = false;
        for e in &b.entities {
            if e.is_pole() {
                if e.name != grid.name
                    || e.attrs["quality"].as_str().unwrap_or("normal") != grid.quality
                {
                    return None;
                }
                old.insert(e.pos);
            } else if e.name == "lightning-rod" {
                rods.push(e.pos);
            } else if e.name == POWER {
                internal = true;
            }
        }
        if old.len() < 2 {
            return None;
        }
        for &[i, a, j, c] in &b.wires {
            let p = b.entities[i - 1].is_pole();
            let q = b.entities[j - 1].is_pole();
            if (p || q) && !(p && q && a == 5 && c == 5) {
                return None;
            }
        }
        let (lo, hi) = b.bounds();
        let hull = crate::report::hull::spans(b, lo, hi);
        let s = grid.spec.size;
        let mut left=hi.0;
        let mut right=lo.0;
        let mut top=hi.1;
        let mut bottom=lo.1;
        for (i,&(x,z)) in hull.iter().enumerate().filter(|(_,r)|r.0<r.1) {
            left=left.min(x);
            right=right.max(z);
            top=top.min(i as i32+lo.1);
            bottom=bottom.max(i as i32+lo.1+1);
        }
        let open = |p: P| {
            if !(p - lo).inside(hi - lo) {
                return false;
            }
            let (a,z) = hull[(p.1 - lo.1) as usize];
            ((a..z).contains(&p.0) || (rectangle && (left..right).contains(&p.0)
                && (top..bottom).contains(&p.1))) && (b.get(p).is_none_or(|e|e.is_pole()) || clear.is_some_and(|moves|moves.allows(p)))
                && (b.tails.is_empty() || !b.reserved.contains(&p))
        };
        let radius = if rectangle {None} else {data().lightning.get(surface)};
        let protected = |p: P| {
            let offset = s % 2 - 1;
            let center = p + p + P(offset, offset);
            radius.is_none_or(|r| {
                rods.iter()
                    .any(|&q| center.square(q + q) as f64 <= 4. * r * r)
            })
        };
        let sites: Vec<_> = rect(lo, hi)
            .filter(|&p| old.contains(&p) || (square(p, s).all(open) && protected(p)
                && clear.is_none_or(|moves|square(p,s).all(|q|b.get(q).is_none_or(|e|e.is_pole()))
                    || moves.conflict(&square(p,s).collect()).is_none())))
            .collect();
        let cost=sites.iter().map(|&p| {
            square(p,s).filter(|&q|b.get(q).is_some_and(|e| !e.is_pole())).count()
        }).collect();
        let ids: BTreeMap<_, _> = sites.iter().enumerate().map(|(i, &p)| (p, i)).collect();
        let initial = old.iter().map(|p| ids[p]).collect::<Vec<_>>();
        let mut rows: Vec<Vec<usize>> = b
            .entities
            .iter()
            .filter(|e| e.electrical())
            .map(|e| {
                grid.choices(e)
                    .filter_map(|p| ids.get(&p).copied())
                    .collect()
            })
            .collect();
        if !internal {
            // The external 2×2 source needs at least two rows and columns
            // after the boundary poles have been relocated.
            if s == 1 {
                let fixed = b
                    .entities
                    .iter()
                    .filter(|e| !e.is_pole())
                    .flat_map(|e| e.tiles())
                    .collect::<Vec<_>>();
                let origin = *fixed.first()?;
                for axis in [|p: P| p.0, |p: P| p.1] {
                    if fixed.iter().all(|&q| axis(q) == axis(origin)) {
                        rows.push(
                            sites
                                .iter()
                                .enumerate()
                                .filter_map(|(i, &p)| (axis(p) != axis(origin)).then_some(i))
                                .collect(),
                        );
                    }
                }
            }
            rows.push(
                sites
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &p)| outlet((lo, hi), p, grid.spec).map(|_| i))
                    .collect(),
            );
        }
        for t in b.tunnels.iter().filter(|t| t.layer != 3 && !rectangle && !b.filters_lanes(t)) {
            if t.inside().any(|p| b.get(p).is_some_and(|e| !e.is_pole())) {
                continue;
            }
            let mut options = Vec::new();
            for p in t.inside() {
                let start = p - P((s - 1) / 2, (s - 1) / 2);
                options.extend(rect(start, start + P(s, s)).filter_map(|q| ids.get(&q).copied()));
            }
            rows.push(options);
        }
        for row in &mut rows {
            row.sort_unstable();
            row.dedup();
            if row.is_empty() || (!rectangle && !row.iter().any(|&i| old.contains(&sites[i]))) {
                return None;
            }
        }
        let (retained,covers)=Self::reduce(rows,sites.len())?;
        let overlaps = sites
            .iter()
            .map(|&p| {
                square(p, 2 * s - 1)
                    .filter_map(|q| ids.get(&q).copied())
                    .collect()
            })
            .collect();
        Some(Self {
            preference: Preference::default(),
            cost,
            sites,
            rows: retained,
            covers,
            overlaps,
            initial,
            range: grid.spec.reach.powi(2) as i32,
            ranges: Vec::new(),
            align: grid.align != "free",
        })
    }
}

#[derive(Clone)]
struct Cover {
    sites: Vec<usize>,
    blocked: Vec<usize>,
    hits: Vec<usize>,
}
impl Cover {
    fn new(pads: &Pads, sites: &[usize]) -> Self {
        let mut c = Self {
            sites: Vec::new(),
            blocked: vec![0; pads.sites.len()],
            hits: vec![0; pads.rows.len()],
        };
        for &i in sites {
            c.add(pads, i);
        }
        c
    }
    fn add(&mut self, pads: &Pads, i: usize) {
        debug_assert_eq!(self.blocked[i], 0);
        for &k in &pads.overlaps[i] {
            self.blocked[k] += 1;
        }
        for &k in &pads.covers[i] {
            self.hits[k] += 1;
        }
        self.sites.push(i);
    }
    fn remove(&mut self, pads: &Pads, idx: usize) -> usize {
        let i = self.sites.swap_remove(idx);
        for &k in &pads.overlaps[i] {
            self.blocked[k] -= 1;
        }
        for &k in &pads.covers[i] {
            self.hits[k] -= 1;
        }
        i
    }
}

struct Draw(u64);
impl Draw {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as u32 as usize
    }
    fn shuffle(&mut self, v: &mut [usize]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.next() % (i + 1));
        }
    }
}

/// Contract the remaining grid twice. Reattaching to k components reduces
/// the number of components by k-1. In a connected grid, exactly A-1
/// diagonals are needed when axial links alone give A components.
struct Network {
    groups: Vec<(usize, usize)>,
    count: usize,
    axial: usize,
    seen: Vec<(usize, usize)>,
    stamp: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Contact {
    joined: usize,
    clearance: i32,
    straight: usize,
    axes: usize,
    neighbors: usize,

}

impl Network {
    fn new(pads: &Pads, c: &Cover) -> Self {
        let n = c.sites.len();
        let mut full = Components::new(n);
        let mut axial = Components::new(n);
        for (i, &u) in c.sites.iter().enumerate() {
            let p = pads.sites[u];
            for (j, &v) in c.sites[..i].iter().enumerate() {
                let q = pads.sites[v];
                if !pads.reaches(u,v,p.square(q)) {
                    continue;
                }
                full.join(i, j);
                if pads.align && (p.0 == q.0 || p.1 == q.1) {
                    axial.join(i, j);
                }
            }
        }
        let groups: Vec<_> = (0..n).map(|i| (full.root(i), axial.root(i))).collect();
        let count = groups.iter().enumerate().filter(|&(i, w)| w.0 == i).count();
        let axial = groups.iter().enumerate().filter(|&(i, w)| w.1 == i).count();
        Self {
            groups,
            count,
            axial,
            seen: vec![(0, 0); n],
            stamp: 0,
        }
    }
    fn links(&mut self, pads: &Pads, c: &Cover, site: usize) -> Contact {
        self.stamp += 1;
        let p = pads.sites[site];
        let (mut x, mut y) = (false, false);
        let (mut joined, mut straight, mut neighbors) = (0, 0, 0);
        let mut near = i32::MAX;
        for (&v, &(a, b)) in c.sites.iter().zip(&self.groups) {
            let q = pads.sites[v];
            x |= p.0 == q.0;
            y |= p.1 == q.1;
            let d = p.square(q);
            near = near.min(pads.spacing(d));
            if !pads.reaches(site,v,d) {
                continue;
            }
            neighbors += 1;
            if self.seen[a].0 != self.stamp {
                joined += 1;
                self.seen[a].0 = self.stamp;
            }
            if pads.align && (p.0 == q.0 || p.1 == q.1) && self.seen[b].1 != self.stamp {
                straight += 1;
                self.seen[b].1 = self.stamp;
            }
        }
        let axes = if pads.align {
            usize::from(x) + usize::from(y)
        } else {
            0
        };
        Contact {
            joined,
            straight,
            axes,
            neighbors,
            clearance: near.min(spacing::CLEAR),
        }
    }
}

impl Pads {
    fn repair(&self, c: &mut Cover, rng: &mut Draw, limit: usize) -> bool {
        let mut missing: Vec<_> = c
            .hits
            .iter()
            .enumerate()
            .filter_map(|(k, &n)| (n == 0).then_some(k))
            .collect();
        let noise = rng.next() % 4;
        if noise > 0 {
            missing.sort_by_cached_key(|&k| self.rows[k].len() * 8 + rng.next() % (1 + noise * 12));
        }
        let alignment = if self.align { rng.next() % 36 } else { 0 };
        for k in missing {
            if c.hits[k] > 0 {
                continue;
            }
            if c.sites.len() >= limit {
                return false;
            }
            let mut score = |&i: &usize| {
                let gain: usize = self.covers[i]
                    .iter()
                    .filter(|&&j| c.hits[j] == 0)
                    .map(|&j| 36 + 96 / self.rows[j].len())
                    .sum();
                let p = self.sites[i];
                let mut same = 0;
                let mut near = i32::MAX;
                let mut linked = false;
                for &u in &c.sites {
                    let q = self.sites[u];
                    let distance = p.square(q);
                    near = near.min(self.spacing(distance));
                    if self.reaches(i,u,distance) {
                        linked = true;
                        same += usize::from(p.0 == q.0 || p.1 == q.1);
                    }
                }
                gain + alignment * same.min(2)
                    + usize::from(linked) * 16
                    + 4 * near.min(spacing::CLEAR) as usize
                    + rng.next() % (1 + noise * 14)
            };
            let Some(&i) = self.rows[k]
                .iter()
                .filter(|&&i| c.blocked[i] == 0)
                .max_by_key(|&i| score(i))
            else {
                return false;
            };
            c.add(self, i);
        }
        true
    }

    fn settle(&self, c: &mut Cover, rng: &mut Draw) {
        let mut order = c.sites.clone();
        rng.shuffle(&mut order);
        for u in order {
            let idx = c.sites.iter().position(|&v| v == u).unwrap();
            c.remove(self, idx);
            let vacant = |&k: &usize| c.hits[k] == 0;
            let scarce = self.covers[u].iter().copied().find(vacant);
            let mut net = Network::new(self, c);
            if scarce.is_none() && net.count <= 1 {
                continue;
            }
            let feasible = |i: usize| {
                c.blocked[i] == 0
                    && self.covers[u]
                        .iter()
                        .copied()
                        .filter(vacant)
                        .all(|j| self.covers[i].binary_search(&j).is_ok())
            };
            let mut score = |i: usize| (net.links(self, c, i), self.covers[i].len(), rng.next());
            let mut chosen = u;
            let mut best = score(u);
            if let Some(k) = scarce {
                for &i in &self.rows[k] {
                    if i != u && feasible(i) {
                        let next = score(i);
                        if next > best {
                            best = next;
                            chosen = i;
                        }
                    }
                }
            } else {
                // A relay can be removed if losing it does not split a component.
                if best.0.joined < 2 {
                    continue;
                }
                for (i, &p) in self.sites.iter().enumerate() {
                    if c.blocked[i] != 0 || !self.reaches(u,i,self.sites[u].square(p)) {
                        continue;
                    }
                    let next = score(i);
                    if next > best {
                        best = next;
                        chosen = i;
                    }
                }
            }
            c.add(self, chosen);
        }
    }

    fn bridge(&self, c: &mut Cover, net: &mut Network) -> bool {
        let pick = (0..self.sites.len())
            .filter(|&i| c.blocked[i] == 0)
            .map(|i| (net.links(self, c, i), i))
            .filter(|v| v.0.joined >= 2)
            .max();
        if let Some((_, site)) = pick {
            c.add(self, site);
            return true;
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Price {
    requested: (usize, [usize; 3]),
    equipment: usize,
    poles: usize,
    crowding: usize,
    axes: usize,
    distance: i64,
}
impl Pads {
    fn price(&self, c: &Cover, net: &Network) -> Price {
        let n = c.sites.len();
        let diag = if self.align {
            net.axial.saturating_sub(1)
        } else {
            0
        };
        let axes = if self.align {
            let mut columns = BTreeSet::new();
            let mut rows = BTreeSet::new();
            for &i in &c.sites {
                let p = self.sites[i];
                columns.insert(p.0);
                rows.insert(p.1);
            }
            columns.len() + rows.len()
        } else {
            0
        };
        let mut edges = Vec::new();
        let mut crowding = 0;
        for (i, &u) in c.sites.iter().enumerate() {
            let p = self.sites[u];
            for (j, &v) in c.sites[..i].iter().enumerate() {
                let q = self.sites[v];
                let d = p.square(q);
                crowding += spacing::penalty(self.spacing(d));
                if self.reaches(u,v,d) {
                    edges.push((self.align && p.0 != q.0 && p.1 != q.1, d, i, j));
                }
            }
        }
        edges.sort_unstable();
        let mut components = Components::new(n);
        let mut distance = 0;
        for (_, d, i, j) in edges {
            if components.root(i) != components.root(j) {
                components.join(i, j);
                distance += i64::from(d);
            }
        }
        Price {
            requested: self.preference.rank([n, diag, axes]),
            equipment: 3 * n + 2 * diag,
            poles: n,
            crowding,
            axes,
            distance,
        }
    }

    fn discard_redundant(&self,cover:&mut Cover) {
        loop{
            let mut best=None;
            for j in 0..cover.sites.len(){
                let index=cover.sites[j];
                if self.covers[index].iter().any(|&row|cover.hits[row]<=1){continue;}
                let mut next=cover.clone();
                next.remove(self,j);
                let network=Network::new(self,&next);
                if network.count!=1{continue;}
                let price=self.price(&next,&network);
                if best.as_ref().is_none_or(|(score,_)|price<*score){best=Some((price,next));}
            }
            let Some((_,next))=best else{break;};
            *cover=next;
        }
    }

    fn solve(&self) -> Option<Vec<P>> {
        let mut rng = Draw(0xc3f6_4d17_d8a1_b657);
        let mut best = Cover::new(self, &self.initial);
        let n = best.sites.len();
        let base = self.price(&best, &Network::new(self, &best));
        let mut price = base;
        let mut current = best.clone();
        let mut current_price = price;
        let mut order = Vec::new();
        let volume = n
            .saturating_pow(3)
            .saturating_add(self.sites.len().saturating_mul(n));
        let rounds = (18_000_000 / volume.max(1)).clamp(3, (n * 16).min(440));
        for round in 0..rounds {
            let mut c = if round % 11 == 0 {
                Cover::new(self, &[])
            } else if round % 3 == 0 {
                best.clone()
            } else {
                current.clone()
            };
            if round > 0 && !c.sites.is_empty() {
                let len = c.sites.len();
                let center = self.sites[c.sites[rng.next() % len]];
                let k = (2 + rng.next() % ((len / 2).clamp(3, 18))).min(len);
                order.clear();
                order.extend(c.sites.iter().map(|&i| (self.sites[i].square(center), i)));
                order.sort_unstable();
                for &(_, u) in &order[..k] {
                    let i = c.sites.iter().position(|&v| v == u).unwrap();
                    c.remove(self, i);
                }
            }
            if !self.repair(&mut c, &mut rng, n + 3) {
                continue;
            }
            self.settle(&mut c, &mut rng);
            if c.sites.len() > n || c.sites.is_empty() {
                continue;
            }
            let mut net = Network::new(self, &c);
            if net.count > 1 {
                self.settle(&mut c, &mut rng);
                net = Network::new(self, &c);
            }
            while net.count > 1 && c.sites.len() < n && self.bridge(&mut c, &mut net) {
                net = Network::new(self, &c);
            }
            if net.count != 1 {
                continue;
            }
            let mut next = self.price(&c, &net);
            // A relay at an intersection can replace multiple diagonals. It
            // need not have any exclusive receiver of its own.
            if self.align && net.axial > 1 && next.equipment <= price.equipment + 3 {
                while c.sites.len() < n && net.axial > 1 {
                    let pivot = (0..self.sites.len())
                        .filter(|&i| c.blocked[i] == 0)
                        .map(|i| (net.links(self, &c, i), i))
                        .filter(|(s, _)| s.straight >= 2)
                        .max();
                    let Some((_, i)) = pivot else { break };
                    c.add(self, i);
                    net = Network::new(self, &c);
                    let with = self.price(&c, &net);
                    if with >= next {
                        c.remove(self, c.sites.len() - 1);
                        break;
                    }
                    next = with;
                }
            }
            if next < price {
                price = next;
                best = c.clone();
            }
            if next <= current_price
                || (next.equipment <= price.equipment + 5 && rng.next().is_multiple_of(5))
            {
                current_price = next;
                current = c;
            }
        }
        if !self.align {
            self.discard_redundant(&mut best);
            spacing::improve(self, &mut best);
            self.discard_redundant(&mut best);
            price = self.price(&best, &Network::new(self, &best));
        }
        if price >= base {
            return None;
        }
        let mut points = best
            .sites
            .iter()
            .map(|&i| self.sites[i])
            .collect::<Vec<_>>();
        points.sort_unstable();
        Some(points)
    }
}

pub(super) fn improve(b: &Board, job: &Job, surface: &str) -> Option<Board> {
    if job.platform() || super::strict(job) {
        return None;
    }
    let grid = Grid::parse(job).ok()?;
    let cold = data().heating.iter().any(|s| s == surface);
    if cold && data().heat_watts.contains_key(grid.name) {
        return None;
    }
    let mut pads = Pads::new(b, &grid, surface)?;
    pads.preference = Preference::new(job);
    let build=Build{initial:b,job,grid:&grid,surface};
    let mut trials=Trials::default();
    if pads.align {
        if let Some(next)=build.axial(b,&mut pads,None,false,&mut trials) {
            return Some(next);
        }
    }
    // Moving a heated entity changes the cost and reach of the heat network.
    if cold{return None;}
    if pads.align {
        let moves=Clearance::salvage(b,None);
        if let Some(mut domain)=Pads::domain(b,&grid,surface,Some(&moves),false) {
            domain.preference=Preference::new(job);
            if domain.sites.len()>pads.sites.len() {
                if let Some(next)=build.axial(b,&mut domain,Some(&moves),false,&mut trials) {
                    return Some(next);
                }
            }
        }
        let base=release(b);
        let mut clear=Clearance::salvage(&base,None);
        let mut open=Pads::domain(&base,&grid,surface,Some(&clear),true);
        if let Some(domain)=&mut open {
            domain.preference=Preference::new(job);
            if let Some(next)=build.axial(&base,domain,Some(&clear),true,&mut trials) {
                return Some(next);
            }
        }
        if clear.detours(&base) {
            open=Pads::domain(&base,&grid,surface,Some(&clear),true);
            if let Some(domain)=&mut open {
                domain.preference=Preference::new(job);
                if let Some(next)=build.axial(&base,domain,Some(&clear),true,&mut trials){
                    return Some(next);
                }
            }
        }
        if let Some(domain)=&open {
            if let Some(next)=build.bridge(&base,domain,&clear,&mut trials){
                return Some(next);
            }
        }
    }
    let selected=pads.solve()?;
    install(b,job,&grid,&pads,&selected,None).ok()
}

/// Standalone supply and lightning protection can follow the final copper
/// network. Remove only fixtures with no electrical or circuit endpoints.
fn release(b:&Board)->Board{
    let wired=b.wires.iter().flat_map(|w|[w[0]-1,w[2]-1]).collect::<BTreeSet<_>>();
    let removed=b.entities.iter().enumerate().filter_map(|(i,e)| {
        (!wired.contains(&i) && matches!(e.name.as_str(),POWER|"lightning-rod")).then_some(e.pos)
    }).collect();
    let mut base=b.clone();
    base.remove_unwired(&removed);
    // Routing approaches are provisional. Keep the exact discharge bypasses
    // for flow validation after the final wires have been installed.
    if !base.tails.is_empty() {
        let mut protected=base.heat_clearance.clone();
        for tail in &base.tails {
            protected.extend(tail.channel());
            protected.insert(tail.drop.step(tail.forward,-2).step(tail.toward,1));
        }
        base.reserved.retain(|p|protected.contains(p));
    }
    base
}

struct Build<'a> {
    initial:&'a Board,
    job:&'a Job,
    grid:&'a Grid<'a>,
    surface:&'a str,
}

#[derive(Default)]
struct Trials {
    checked:usize,
    installed:usize,
    rejected:BTreeMap<&'static str,usize>,
    pairs:usize, retries:usize,
    eligible:usize, bypassed:usize, domains:usize,
    beacon_choices:usize,beacon_domains:usize,
}

impl Build<'_> {
    /// Connectivity and receiver coverage are necessary before installation.
    /// A failed belt cut or lightning placement only rejects this cover.
    fn axial(&self, board:&Board, pads:&mut Pads, clear:Option<&Clearance>, loose:bool, trials:&mut Trials)->Option<Board> {
        for round in 0..4 {
        let mut best=None;
        let mut clashes=Vec::new();
        let solution=axial::arrange(pads,|ids| {
            trials.checked+=1;
            let mut sites=ids.iter().map(|&id|pads.sites[id]).collect::<Vec<_>>();
            sites.sort_unstable();
            let mut attempt=|| {
                if let Some(clear)=clear{
                    let cuts=sites.iter().flat_map(|&q|square(q,self.grid.spec.size)).collect();
                    if let Some(p)=clear.conflict(&cuts) {
                        clashes.push((p,ids.to_vec()));
                        return Err("clearance");
                    }
                }
                let mut next=install(board,self.job,self.grid,pads,&sites,clear)?;
                if let Some(&radius)=data().lightning.get(self.surface).filter(|_|loose) {
                    let (lo,hi)=self.initial.production_bounds().ok_or("bounds")?;
                    let mut served=super::supplied_tiles(&next,self.job).map_err(|_|"supply")?;
                    served.retain(|&p|(p-lo).inside(hi-lo) && !self.initial.reserved.contains(&p));
                    super::rods(&mut next,&served,radius).map_err(|_|"lightning")?;
                }
                Ok(next)
            };
            match attempt() {
                Ok(next)=>{trials.installed+=1;best=Some(next);true}
                Err(reason)=>{*trials.rejected.entry(reason).or_default()+=1;false}
            }
        });
        if solution.is_some() {return best;}
        if clashes.is_empty() || round==3 {break;}
        trials.retries+=1;
        let clear=clear?;
        let side=self.grid.spec.size;
        let mut combinations=BTreeSet::new();
        let mut relaxed=BTreeSet::new();
        for (point,ids) in clashes {
            // A shared tunnel or arm pool may admit each pad in isolation.
            // Reject the pair together for this repair pass. Higher-order
            // conflicts only affect the next pass's displacement costs.
            let mut found=false;
            for &i in &ids {
                if !square(pads.sites[i],side).any(|p|p==point) {continue;}
                for &j in &ids {
                    if i==j || pads.overlaps[i].contains(&j){continue;}
                    let cuts=square(pads.sites[i],side).chain(square(pads.sites[j],side)).collect();
                    if clear.conflict(&cuts).is_some(){
                        combinations.insert((i.min(j),i.max(j)));
                        found=true;
                    }
                }
            }
            if !found {
                if let Some(&id)=ids.iter().filter(|&&i|pads.cost[i]>0).min_by_key(|&&i|pads.sites[i].square(point)){
                    relaxed.insert(id);
                }
            }
        }
        if combinations.is_empty() && relaxed.is_empty() {break;}
        trials.pairs+=combinations.len();
        for (a,b) in combinations {
            pads.overlaps[a].push(b);
            pads.overlaps[b].push(a);
        }
        for i in relaxed {pads.cost[i]+=side.pow(2) as usize+1;}
        }
        None
    }
}

fn diagonal(b:&Board)->usize {
    b.wires.iter().filter(|&&[i,k,j,_]|{
        let p=b.entities[i-1].pos;
        let q=b.entities[j-1].pos;
        k==5 && p.0!=q.0 && p.1!=q.1
    }).count()
}

fn install(b:&Board, job:&Job, grid:&Grid, pads:&Pads, selected:&[P], moves:Option<&Clearance>) -> Result<Board,&'static str> {
    if selected.len() == pads.initial.len()
        && diagonal(b)==0
        && selected
            .iter()
            .copied()
            .eq(pads.initial.iter().map(|&i| pads.sites[i]))
    {
        return Ok(b.clone());
    }
    let mut next = b.clone();
    next.wires
        .retain(|&[a, _, _, _]| !b.entities[a - 1].is_pole());
    let removed = pads.initial.iter().map(|&i| pads.sites[i]).collect();
    next.remove_unwired(&removed);
    if let Some(moves)=moves {
        let marks=selected.iter().flat_map(|&p|square(p,grid.spec.size)).collect();
        moves.apply(&mut next,&marks).map_err(|_|"contact")?;
    }
    let mut nodes = Vec::new();
    for &p in selected {
        grid.put(&mut next, &mut nodes, p).map_err(|_|"footprint")?;
    }
    grid.tree(&mut next, b.bounds().1, &mut nodes).map_err(|_|"connection")?;
    if nodes.len() != selected.len() {
        return Err("relay");
    }
    if next.check_belt_spans().is_err() {
        moves.ok_or("uncovered_span")?;
        next.open_spans().map_err(|_|"open_span")?;
        next.check_belt_spans().map_err(|_|"span")?;
    }
    if !next.entities.iter().any(|e| e.name == POWER) && !next.generates_power() && external_source(&next).is_none() {
        return Err("outlet");
    }
    let supplied = super::supplied_tiles(&next, job).map_err(|_|"supply")?;
    if next
        .entities
        .iter()
        .filter(|e| e.electrical())
        .any(|e| !e.tiles().any(|p| supplied.contains(&p)))
    {
        return Err("receiver");
    }
    Ok(next)
}

/// Component coverage gives a necessary condition before disjoint footprints,
/// shared underground spans and simultaneous arm moves are imposed.
#[cfg(not(target_arch="wasm32"))]
pub(crate) fn census(b:&Board, job:&Job, surface:&str,detail:bool)->crate::plan::Answer<serde_json::Value> {
    let grid=Grid::parse(job)?;
    let moves=Clearance::salvage(b,None);
    let base=release(b);
    let mut expanded=Clearance::salvage(&base,None);
    let sample=|board:&Board,clear:Option<&Clearance>,loose:bool| {
        let mut pads=Pads::domain(board,&grid,surface,clear,loose)?;
        pads.preference=Preference::new(job);
        let (groups,missing,largest)=axial::coverage(&pads);
        let mut omitted=vec![];
        if missing>0 {
            let sites=pads.sites.iter().enumerate().map(|(i,p)|(*p,i)).collect::<BTreeMap<_,_>>();
            for e in board.entities.iter().filter(|e|e.electrical()){
                let domain=grid.choices(e).filter_map(|p|sites.get(&p).copied()).collect::<Vec<_>>();
                if domain.iter().all(|&i|!largest[i]){
                    let pads=domain.into_iter().map(|i|{let P(x,y)=pads.sites[i];[x,y]}).collect::<Vec<_>>();
                    omitted.push(serde_json::json!({"position":[e.pos.0,e.pos.1],"name":e.name,"sites":pads}));
                }
            }
        }
        let build=Build{initial:b,job,grid:&grid,surface};
        let mut trials=Trials::default();
        let mut installed=build.axial(board,&mut pads,clear,loose,&mut trials);
        if installed.is_none() && loose && (clear.is_some_and(Clearance::has_fluids) || !board.entities.iter().any(|e|e.name=="pipe")) {
            installed=build.bridge(board,&pads,clear?,&mut trials);
        }
        let count=installed.as_ref().map(|b|b.entities.iter().filter(|e|e.is_pole()).count());
        let complete=trials.checked;
        let remaining=installed.as_ref().map(diagonal);
        let mut report=serde_json::json!({"poles":pads.initial.len(),"sites":pads.sites.len(),
            "movable_sites":pads.cost.iter().filter(|&&c|c>0).count(),"requirements":pads.rows.len(),
            "components":groups,"minimum_uncovered":missing,"covers_checked":complete,"axial_poles":count,
            "installed":trials.installed,"rejected":trials.rejected,"diagonals":remaining,
            "unreached":omitted,"reservations":board.reserved.len(),"tails":board.tails.len(),"retries":trials.retries,
            "incompatible_pairs":trials.pairs,"bridge_sites":trials.eligible,"rerouted":trials.bypassed,
            "domains":trials.domains,"beacon_choices":trials.beacon_choices,"beacon_domains":trials.beacon_domains});
        if detail {
            let mut coordinates=Vec::new();
            for (i,&P(x,y)) in pads.sites.iter().enumerate(){
                coordinates.push((x,y,largest[i],pads.cost[i]));
            }
            report["positions"]=serde_json::json!(coordinates);
            report["reach"]=serde_json::json!(grid.spec.reach);
            report["supply"]=serde_json::json!(grid.spec.supply);
            report["side"]=serde_json::json!(grid.spec.size);
        }
        Some(report)
    };
    let rectangle=sample(&base,Some(&expanded),true);
    let fluids=if expanded.detours(&base){sample(&base,Some(&expanded),true)}else{None};
    Ok(serde_json::json!({"fixed":sample(b,None,false),"flexible":sample(b,Some(&moves),false),
        "rectangle":rectangle,"fluids":fluids}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, N};
    use crate::plan::Answer;
    use serde_json::json;

    fn job(pole: &str) -> Job {
        Job::parse(&json!({"spm":60,"power":{"pole":pole}}).to_string()).unwrap()
    }

    #[test]
    fn grid_direction_is_an_explicit_choice() -> Answer<()> {
        let mut cfg = job("small-electric-pole");
        assert_eq!(Grid::parse(&cfg)?.align, "free");
        cfg.placement = crate::plan::PlacementMode::Adaptive;
        assert_eq!(Grid::parse(&cfg)?.align, "free");
        cfg.optimize = vec![json!("area"),json!({"diagonal_wires":0.1})];
        assert_eq!(Grid::parse(&cfg)?.align, "adaptive");
        cfg.optimize.clear();
        cfg.constraints.insert("max_diagonal_wires".into(),json!(0));
        assert_eq!(Grid::parse(&cfg)?.align, "adaptive");
        cfg.power.insert("alignment".into(),json!("strict"));
        assert_eq!(Grid::parse(&cfg)?.align, "strict");
        Ok(())
    }

    fn strip() -> Answer<(Board, Job)> {
        let job = job("medium-electric-pole");
        let grid = Grid::parse(&job)?;
        let mut b = Board::default();
        let mut nodes = Vec::new();
        for x in [-6, 0, 7] {
            b.add(BULK, P(x, 1), N, json!({}))?;
            grid.put(&mut b, &mut nodes, P(x, 0))?;
        }
        grid.tree(&mut b, P(9, 4), &mut nodes)?;
        Ok((b, job))
    }

    #[test]
    fn all_initial_poles_have_an_exclusive_receiver() -> Answer<()> {
        let (b, job) = strip()?;
        let next = improve(&b, &job, "nauvis").unwrap_or_else(|| {
            panic!(
                "proposal {:?}",
                Pads::new(&b, &Grid::parse(&job).unwrap(), "nauvis")
                    .unwrap()
                    .solve()
            )
        });
        assert_eq!(next.entities.iter().filter(|e| e.is_pole()).count(), 2);
        assert_eq!(next.wires.len(), 1);
        let tiles = super::super::supplied_tiles(&next, &job)?;
        for p in b.entities.iter().filter(|e| e.electrical()) {
            assert!(p.tiles().any(|q| tiles.contains(&q)));
        }
        assert_eq!(next.bounds(), b.bounds());
        Ok(())
    }

    #[test]
    fn circuit_endpoints_and_strict_lattices_are_fixed() -> Answer<()> {
        let (mut b, mut job) = strip()?;
        job.power.insert("alignment".into(), json!("strict"));
        assert!(improve(&b, &job, "nauvis").is_none());
        job.power.insert("alignment".into(), json!("adaptive"));
        b.wire(1, 3, 1);
        assert!(improve(&b, &job, "nauvis").is_none());
        Ok(())
    }

    #[test]
    fn relay_bridges_a_gap_without_exclusive_consumers() -> Answer<()> {
        let job = job("medium-electric-pole");
        let grid = Grid::parse(&job)?;
        let mut b = Board::default();
        let mut nodes = Vec::new();
        for x in [0, 22] {
            b.add(BULK, P(x, 0), N, json!({}))?;
        }
        for p in [P(2, 1), P(7, 1), P(14, 1), P(20, 1)] {
            grid.put(&mut b, &mut nodes, p)?;
        }
        grid.tree(&mut b, P(24, 2), &mut nodes)?;
        let next = improve(&b, &job, "nauvis").unwrap();
        assert_eq!(next.wires.len(), 2);
        assert_eq!(next.entities.iter().filter(|e| e.is_pole()).count(), 3);
        for &[a, _, z, _] in &next.wires {
            assert!(grid.linked(next.entities[a - 1].pos, next.entities[z - 1].pos));
        }
        Ok(())
    }

    #[test]
    fn substations_reserve_all_four_tiles() -> Answer<()> {
        let job = job("substation");
        let grid = Grid::parse(&job)?;
        let mut b = Board::default();
        for x in [0, 17] {
            b.add(BULK, P(x, 0), N, json!({}))?;
        }
        for x in [1, 9, 17] {
            grid.add_pole(&mut b, P(x, 2))?;
        }
        let pads = Pads::new(&b, &grid, "nauvis").unwrap();
        let i = pads.sites.iter().position(|&p| p == P(9, 2)).unwrap();
        let c = Cover::new(&pads, &[i]);
        for (&p, &n) in pads.sites.iter().zip(&c.blocked) {
            assert_eq!(n != 0, (p.0 - 9).abs() <= 1 && (p.1 - 2).abs() <= 1);
        }
        Ok(())
    }
}

//! Compact a physically legal heat network after material routes are fixed.
//! Tunnel interiors must retain a surface obstruction through every edit.

use super::{crossings, heating, sources};
use crate::board::*;
use crate::catalog::data;
use crate::plan::Answer;
use serde_json::json;
use std::cmp::Reverse;
use std::collections::{BTreeSet, VecDeque};

pub(crate) fn startup(watts: f64, count: usize, paths: impl Iterator<Item = usize>) -> u64 {
    startup_gradient(watts * 0.5, count, paths, 1. + watts / 15e6)
}

pub(super) fn startup_gradient(
    mean_draw: f64,
    count: usize,
    paths: impl Iterator<Item = usize>,
    gradient: f64,
) -> u64 {
    let t = &data().thermal;
    let (mut n, mut sum, mut longest) = (0, 0, 0);
    for d in paths {
        n += 1;
        sum += d;
        longest = longest.max(d);
    }
    let delta = t.freezing - 15.;
    let gradient = gradient.max(2.);
    let tower = count as f64 * t.tower_capacity * (delta + gradient * longest as f64);
    let pipes = t.pipe_capacity * (n as f64 * delta + gradient * (n * longest - sum) as f64);
    let net = count as f64 * super::tower_watts() - mean_draw;
    if net <= 0. {
        return u64::MAX;
    }
    ((tower + pipes) / net).ceil() as u64
}

struct Cover {
    width: i32,
    roots: Vec<usize>,
    edges: Vec<Vec<usize>>,
    hits: Vec<Vec<usize>>,
    groups: usize,
    watts: f64,
    sources: usize,
}

impl Cover {
    fn new(b: &Board, size: P, bounds: (P, P)) -> Self {
        let (ports, hot) = sources(b);
        let (lo, hi) = bounds;
        let width = size.0;
        let free = |p: P| {
            p.0 > 0 && p.0 < width - 1 && (p - lo).inside(hi - lo) && !b.occ.contains_key(&p)
        };
        let mut edges = vec![Vec::new(); size.area() as usize];
        for p in rect(lo, hi).filter(|&p| free(p)) {
            edges[p.index(width)] = p
                .neighbors()
                .into_iter()
                .filter(|&q| free(q))
                .map(|q| q.index(width))
                .collect();
        }
        let roots = ports
            .into_iter()
            .filter(|&p| free(p))
            .map(|p| p.index(width))
            .collect();
        let mut hits = vec![Vec::new(); edges.len()];
        let mut groups = 0;
        let mut add = |cells: Vec<P>| {
            for p in cells {
                if free(p) {
                    hits[p.index(width)].push(groups);
                }
            }
            groups += 1;
        };
        let rates = &data().heat_watts;
        for e in &b.entities {
            if rates.get(&e.name).is_some_and(|v| *v > 0.) && !e.contact().any(|p| hot.contains(&p))
            {
                add(e.contact().collect());
            }
        }
        for t in &b.tunnels {
            if t.layer != 3 && !b.filters_lanes(t) && !t.inside().any(|p| b.occ.contains_key(&p)) {
                add(t.inside().collect());
            }
        }
        Self {
            width,
            roots,
            edges,
            hits,
            groups,
            watts: heating(b),
            sources: b.entities.iter().filter(|e| e.name == TOWER).count(),
        }
    }

    fn distances(&self, active: &[bool]) -> Vec<usize> {
        let mut d = vec![0; active.len()];
        let mut queue = VecDeque::new();
        for &i in &self.roots {
            if active[i] {
                d[i] = 1;
                queue.push_back(i);
            }
        }
        while let Some(p) = queue.pop_front() {
            for &q in &self.edges[p] {
                if active[q] && d[q] == 0 {
                    d[q] = d[p] + 1;
                    queue.push_back(q);
                }
            }
        }
        d
    }

    fn cost(&self, tree: &[usize]) -> Option<u64> {
        let mut active = vec![false; self.edges.len()];
        let mut served = vec![false; self.groups];
        for &p in tree {
            active[p] = true;
            for &i in &self.hits[p] {
                served[i] = true;
            }
        }
        if served.contains(&false) {
            return None;
        }
        let d = self.distances(&active);
        if tree.iter().any(|&p| d[p] == 0) {
            return None;
        }
        let seconds = startup(self.watts, self.sources, tree.iter().map(|&p| d[p]));
        Some(seconds.saturating_add(4 * tree.len() as u64))
    }

    fn prune(&self, mut tree: Vec<usize>) -> Vec<usize> {
        let mut active = vec![false; self.edges.len()];
        let mut count = vec![0; self.groups];
        for &p in &tree {
            active[p] = true;
            for &i in &self.hits[p] {
                count[i] += 1;
            }
        }
        let d = self.distances(&active);
        tree.sort_unstable_by_key(|&p| Reverse((d[p], p)));
        for &p in &tree {
            if self.hits[p].iter().any(|&i| count[i] <= 1) {
                continue;
            }
            active[p] = false;
            let neighbors = self.edges[p].iter().filter(|&&q| active[q]).count();
            if neighbors + usize::from(self.roots.contains(&p)) > 1 {
                let d = self.distances(&active);
                if self.edges[p].iter().any(|&q| active[q] && d[q] == 0) {
                    active[p] = true;
                    continue;
                }
            }
            for &i in &self.hits[p] {
                count[i] -= 1;
            }
        }
        tree.retain(|&p| active[p]);
        tree
    }

    fn grow(&self, weight: usize, seed: &[usize]) -> Option<Vec<usize>> {
        let mut served = vec![false; self.groups];
        let mut left = self.groups;
        let mut prev = vec![0; self.edges.len()];
        let mut seen = vec![0; prev.len()];
        let mut tree = Vec::new();
        let mut active = vec![false; prev.len()];
        let mut queue = VecDeque::new();
        if !seed.is_empty() {
            for &p in seed {
                active[p] = true;
            }
            let live = self.distances(&active);
            for &p in seed {
                active[p] = live[p] > 0;
                if !active[p] {
                    continue;
                }
                tree.push(p);
                for &i in &self.hits[p] {
                    if !served[i] {
                        served[i] = true;
                        left -= 1;
                    }
                }
            }
        }
        let limit = self.hits.iter().map(Vec::len).max().unwrap_or(0);
        while left > 0 {
            let mark = tree.len() + 1;
            let mut start = |p: usize| {
                if !active[p] && seen[p] != mark {
                    seen[p] = mark;
                    prev[p] = p;
                    queue.push_back((1, p));
                }
            };
            for &p in &self.roots {
                start(p);
            }
            for &p in &tree {
                for &q in &self.edges[p] {
                    start(q);
                }
            }
            let mut best = None;
            while let Some((d, p)) = queue.pop_front() {
                if best.is_some_and(|(v, _, _)| (d + weight) * 100 > (v + 1) * limit) {
                    break;
                }
                let count = self.hits[p].iter().filter(|&&i| !served[i]).count();
                if count > 0 {
                    let score = ((d + weight) * 100 / count, d, p);
                    if best.is_none_or(|old| score < old) {
                        best = Some(score);
                    }
                }
                for &q in &self.edges[p] {
                    if !active[q] && seen[q] != mark {
                        seen[q] = mark;
                        prev[q] = p;
                        queue.push_back((d + 1, q));
                    }
                }
            }
            queue.clear();
            let mut p = best?.2;
            loop {
                for &i in &self.hits[p] {
                    if !served[i] {
                        served[i] = true;
                        left -= 1;
                    }
                }
                active[p] = true;
                tree.push(p);
                if prev[p] == p {
                    break;
                }
                p = prev[p];
            }
        }
        Some(tree)
    }
}

pub(super) const EXTRA_SOURCE_SECONDS: u64 = 300;

fn choose(cover: &Cover, initial: Option<Vec<usize>>, seed: &[usize]) -> Option<(u64, Vec<usize>)> {
    let mut best = None;
    let mut consider = |tree: Vec<usize>| {
        let Some(cost) = cover.cost(&tree) else {
            return;
        };
        if best.as_ref().is_none_or(|(v, _): &(u64, _)| cost < *v) {
            best = Some((cost, tree));
        }
    };
    if let Some(initial) = initial {
        let pruned = cover.prune(initial.clone());
        consider(initial);
        consider(pruned);
    }
    for weight in [0, 2] {
        if let Some(next) = cover.grow(weight, &[]) {
            consider(cover.prune(next));
        }
        if !seed.is_empty() {
            if let Some(next) = cover.grow(weight, seed) {
                consider(cover.prune(next));
            }
        }
    }
    best
}

pub(super) fn refine(b: &mut Board, size: P) -> Answer<()> {
    let bounds = b.bounds();
    let old = b
        .entities
        .iter()
        .filter(|e| e.name == HEAT)
        .map(|e| e.pos)
        .collect::<BTreeSet<_>>();
    if old.is_empty() || old.len() > 1800 {
        return Ok(());
    }
    crossings::remove(b, &old);
    let cover = Cover::new(b, size, bounds);
    let width = cover.width;
    let initial = old.iter().map(|p| p.index(width)).collect();
    let (mut cost, mut tree) = choose(&cover, Some(initial), &[]).ok_or("热管与设备接触不完整")?;

    // Additional sources trade construction effort for estimated cold-start time.
    // A single source suffices if even halving the estimate cannot offset its cost.
    let startup = cost.saturating_sub(4 * tree.len() as u64);
    if cover.sources == 1
        && (startup > 2 * EXTRA_SOURCE_SECONDS || cover.watts > super::tower_watts())
    {
        let mut replacement = None;
        for direction in [-1, 1] {
            let Some(candidate) = super::paired(b, size, direction) else {
                continue;
            };
            let (a, z) = candidate.bounds();
            let (lo, hi) = bounds;
            let window = (
                P(a.0.min(lo.0), a.1.min(lo.1)),
                P(z.0.max(hi.0), z.1.max(hi.1)),
            );
            let alt = Cover::new(&candidate, size, window);
            let seed = old
                .iter()
                .filter_map(|p| (!candidate.occ.contains_key(p)).then_some(p.index(width)))
                .collect::<Vec<_>>();
            let Some((next, new)) = choose(&alt, None, &seed) else {
                continue;
            };
            let score = next.saturating_add(EXTRA_SOURCE_SECONDS);
            if score < cost || (replacement.is_none() && cover.watts > super::tower_watts()) {
                replacement = Some(candidate);
                cost = score;
                tree = new;
            }
        }
        if let Some(next) = replacement {
            *b = next;
        }
    }
    tree.sort_unstable();
    for i in tree {
        b.add(HEAT, P(i as i32 % width, i as i32 / width), N, json!({}))?;
    }
    Ok(())
}

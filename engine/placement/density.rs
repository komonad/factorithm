//! A move translates an entire production block. The table prices relative
//! offsets of two blocks, so a sweep can allow simultaneous displacement of
//! many neighbours without routing an invalid intermediate floor.
use super::{topology::Origin, *};
use crate::board::{E, N, S, W};

use serde_json::{json, Value};
use std::collections::BTreeMap;

mod boundary;
pub(crate) use boundary::seams;

const MOTION: i32 = 11;
const R: i32 = 2 * MOTION;
const STRIDE: i32 = 2 * R + 1;
const LENGTH: usize = (STRIDE * STRIDE) as usize;

struct Shape {
    fixed: BTreeSet<P>,
    access: BTreeMap<P, i32>,
    lo: P,
    hi: P,
    terminal_edges: [i32; 2],
}
struct Line {
    other: Option<usize>,
    delta: P,
    weight: i32,
}
struct Table {
    size: P,
    parts: Vec<Shape>,
    edges: Vec<Vec<Line>>,
    costs: Vec<Vec<i32>>,
}
fn offset(P(x, y): P) -> usize {
    ((y + R) * STRIDE + x + R) as usize
}

impl Shape {
    fn new(c: &Cell, by: P) -> Option<Self> {
        let mut fixed: BTreeSet<P> = c
            .board
            .occ
            .keys()
            .chain(&c.board.reserved)
            .map(|&p| p + by)
            .collect();
        let approaches = c
            .inputs
            .iter()
            .map(|f| f.pin.before() + by)
            .chain(c.outputs.iter().map(|f| f.pin.next() + by))
            .collect::<Vec<_>>();
        fixed.extend(&approaches);
        let mut lo = *fixed.first()?;
        let mut hi = lo;
        let mut access = BTreeMap::new();
        for &p in &fixed {
            lo = P(lo.0.min(p.0), lo.1.min(p.1));
            hi = P(hi.0.max(p.0), hi.1.max(p.1));
            for q in p.neighbors() {
                access.insert(q, 1);
            }
        }
        let mut terminal_edges = [1, 1];
        for &p in c.board.terminals.values().flatten() {
            let p = p + by;
            if p.1 == lo.1 {
                terminal_edges[0] += 8;
            }
            if p.1 == hi.1 {
                terminal_edges[1] += 8;
            }
            for d in [N, E, S, W] {
                for n in 1..=3 {
                    let q = p.step(d, n);
                    if fixed.contains(&q) {
                        break;
                    }
                    *access.entry(q).or_default() += 2 * (4 - n);
                }
            }
        }
        for p in approaches {
            for q in p.neighbors() {
                if !fixed.contains(&q) {
                    *access.entry(q).or_default() += 6;
                }
            }
        }
        Some(Self {
            fixed,
            access,
            lo,
            hi,
            terminal_edges,
        })
    }

    fn price(&self, other: &Self) -> Vec<i32> {
        let a = self;
        let b = other;
        if a.hi.0 + R + 3 < b.lo.0
            || b.hi.0 + R + 3 < a.lo.0
            || a.hi.1 + R + 3 < b.lo.1
            || b.hi.1 + R + 3 < a.lo.1
        {
            return vec![];
        }
        let mut cost = vec![0; LENGTH];
        let mut add = |q: P, weight: i32| {
            if q.0.abs() <= R && q.1.abs() <= R {
                cost[offset(q)] += weight;
            }
        };
        for &p in &a.fixed {
            for &q in &b.fixed {
                add(q - p, 65536);
            }
            for (&q, &w) in &b.access {
                add(q - p, w);
            }
        }
        for &p in &b.fixed {
            for (&q, &w) in &a.access {
                add(p - q, w);
            }
        }
        cost
    }
}

impl Table {
    fn new(g: &Graph, frame: &Outline, size: P, at: &[P]) -> Option<Self> {
        let ids = &frame.order;
        let n = ids.len();
        // Bound both the pair table and the overlap convolution per trial.
        if !(2..=32).contains(&n)
            || ids
                .iter()
                .map(|&id| g.blocks[id].cell.board.occ.len())
                .sum::<usize>()
                > 6400
        {
            return None;
        }
        let parts = ids
            .iter()
            .map(|&id| Shape::new(&g.blocks[id].cell, at[id]))
            .collect::<Option<Vec<_>>>()?;
        let mut edges: Vec<Vec<Line>> = (0..n).map(|_| vec![]).collect();
        let graph = Topology::new(g).ok()?;
        let index = |i| ids.iter().position(|&k| k == i);
        for p in graph.paths {
            let z = p.end;
            let q = g.sink(z).pin.p + at[z.owner];
            match p.start {
                Origin::Local(a) => {
                    let Some(i) = index(a.owner) else { continue };
                    let start = g.source(a).pin.p + at[a.owner];
                    if let Some(j) = index(z.owner) {
                        edges[i].push(Line {
                            other: Some(j),
                            delta: start - q,
                            weight: 5,
                        });
                        edges[j].push(Line {
                            other: Some(i),
                            delta: q - start,
                            weight: 5,
                        });
                    } else {
                        edges[i].push(Line {
                            other: None,
                            delta: P(start.0 - size.0, 0),
                            weight: 4,
                        });
                    }
                }
                Origin::External(_) => {
                    if let Some(j) = index(z.owner) {
                        edges[j].push(Line {
                            other: None,
                            delta: P(q.0, 0),
                            weight: 2,
                        });
                    }
                }
            }
        }
        let mut fluids = BTreeMap::<&str, BTreeMap<usize, Vec<P>>>::new();
        for (i, &id) in ids.iter().enumerate() {
            for (k, pads) in &g.blocks[id].cell.board.terminals {
                if !pads.is_empty() {
                    fluids
                        .entry(k)
                        .or_default()
                        .insert(i, pads.iter().map(|&p| p + at[id]).collect());
                }
            }
        }
        for groups in fluids.values() {
            let mut joined = BTreeSet::from([*groups.keys().next()?]);
            while joined.len() < groups.len() {
                let mut best = None;
                for &i in &joined {
                    for (&j, pads) in groups {
                        if joined.contains(&j) {
                            continue;
                        }
                        for &a in &groups[&i] {
                            for &b in pads {
                                let test = (a.distance(b), i, j, a - b);
                                if best.is_none_or(|v| test < v) {
                                    best = Some(test);
                                }
                            }
                        }
                    }
                }
                let (_, i, j, delta) = best?;
                edges[i].push(Line {
                    other: Some(j),
                    delta,
                    weight: 4,
                });
                edges[j].push(Line {
                    other: Some(i),
                    delta: P(0, 0) - delta,
                    weight: 4,
                });
                joined.insert(j);
            }
        }
        let mut costs = vec![vec![]; n * n];
        for i in 0..n {
            for j in 0..i {
                let forward = parts[i].price(&parts[j]);
                costs[j * n + i] = forward.iter().rev().copied().collect();
                costs[i * n + j] = forward;
            }
        }
        Some(Self {
            size,
            parts,
            edges,
            costs,
        })
    }
    fn propose(&self, shrink: P, sample: u32, seed: u32) -> Option<Offer> {
        let n = self.parts.len();
        let size = self.size - shrink;
        let mut state = sample.wrapping_add(7).wrapping_mul(0x9e3779b9)
            ^ seed.wrapping_add(1024).wrapping_mul(0x4c957f2d);
        let mut draw = |m: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % m) as i32
        };
        let blend = draw(7);
        let tension = draw(6) * if sample.is_multiple_of(3) { 5 } else { 1 };
        let mut shift = [P(0, 0); 32];
        let mut bounds = [(P(0, 0), P(0, 0)); 32];
        for (i, b) in self.parts.iter().enumerate() {
            let a = P((1 - b.lo.0).max(-MOTION), (-b.lo.1).max(-MOTION));
            let z = P(
                (size.0 - 2 - b.hi.0).min(MOTION),
                (size.1 - 1 - b.hi.1).min(MOTION),
            );
            if a.0 > z.0 || a.1 > z.1 {
                return None;
            }
            bounds[i] = (a, z);
            let mut dx = -(shrink.0 * (b.lo.0 + b.hi.0) + size.0) / (2 * size.0);
            let mut dy = -(shrink.1 * (b.lo.1 + b.hi.1) + size.1) / (2 * size.1);
            let rad = 1 + (sample % 6).min(4) as i32;
            if draw(4) != 0 {
                dx += draw(2 * rad as u32 + 1) - rad;
                dy += draw(2 * rad as u32 + 1) - rad;
            }
            if draw(16) == 1 {
                dx = draw(R as u32) - MOTION;
                dy = draw(R as u32) - MOTION;
            }
            shift[i] = P(dx.clamp(a.0, z.0), dy.clamp(a.1, z.1));
        }
        let mut offer = Offer {
            wire: 0,
            access: 0,
            motion: 0,
            shrink,
            shifts: Vec::new(),
        };
        for pass in 0..10 {
            let base = draw(n as u32) as usize;
            for k in 0..n {
                let i = (base + k) % n;
                let b = &self.parts[i];
                let (lo, hi) = bounds[i];
                let mut best = (i32::MAX, shift[i]);
                let mut tried = [P(0, 0); 16];
                for probe in 0..if pass == 9 { 1 } else { 16 } {
                    let mut change = shift[i];
                    match probe {
                        0 => {}
                        1..=8 => {
                            let a = probe as i32 - 1 + i32::from(probe >= 5);
                            change = change + P(a % 3 - 1, a / 3 - 1);
                        }
                        9 => change = P(0, 0),
                        _ => {
                            let r = if pass < 6 { 6 } else { 3 };
                            change =
                                change + P(draw(2 * r + 1) - r as i32, draw(2 * r + 1) - r as i32);
                        }
                    }
                    let q = P(change.0.clamp(lo.0, hi.0), change.1.clamp(lo.1, hi.1));
                    let noise = if pass < 4 { draw(60) } else { 0 };
                    if pass >= 4 && tried[..probe].contains(&q) {
                        continue;
                    }
                    tried[probe] = q;
                    let mut overlap = 0;
                    let mut access = 0;
                    for (pair, &other) in self.costs[i * n..i * n + n].iter().zip(&shift) {
                        if pair.is_empty() {
                            continue;
                        }
                        let v = pair[offset(q - other)];
                        overlap += v >> 16;
                        access += v & 65535;
                    }
                    if pass == 9 && overlap != 0 {
                        return None;
                    }
                    let mut wire = 0;
                    for e in &self.edges[i] {
                        let r = e.delta + q;
                        wire += e.weight * e.other.map_or(r.0.abs(), |j| r.distance(shift[j]));
                    }
                    access += (1 - b.lo.1 - q.1).max(0) * b.terminal_edges[0]
                        + (2 - size.1 + b.hi.1 + q.1).max(0) * b.terminal_edges[1];
                    access += 4 * ((3 - b.lo.0 - q.0).max(0) + (4 - size.0 + b.hi.0 + q.0).max(0));
                    let motion = q.0.abs() + q.1.abs();
                    let cost = 10000 * overlap + access * blend + wire + motion * tension + noise;
                    if cost < best.0 {
                        best = (cost, q);
                    }
                    if pass == 9 {
                        offer.wire += wire;
                        offer.motion += motion;
                        offer.access += access;
                    }
                }
                shift[i] = best.1;
            }
        }
        offer.shifts = shift[..n].to_vec();
        Some(offer)
    }
}

#[derive(Clone)]
struct Offer {
    wire: i32,
    access: i32,
    motion: i32,
    shrink: P,
    shifts: Vec<P>,
}

impl Offer {
    fn accumulate(&mut self, ids: &[usize], previous: &Refit) {
        let [x, y] = previous.shrink;
        self.shrink = self.shrink + P(x, y);
        for &(id, u, v) in &previous.moves {
            if let Some(i) = ids.iter().position(|&k| k == id) {
                self.shifts[i] = self.shifts[i] + P(u, v);
            }
        }
    }

    fn setting(&self, ids: &[usize]) -> Value {
        refit_value(ids, &self.shifts, self.shrink)
    }
}

fn refit_value(ids: &[usize], shifts: &[P], shrink: P) -> Value {
    let moves = ids
        .iter()
        .zip(shifts)
        .filter(|(_, p)| **p != P(0, 0))
        .map(|(&id, p)| (id, p.0, p.1))
        .collect::<Vec<_>>();
    json!({"moves":moves,"shrink":[shrink.0,shrink.1]})
}

// Keep several different outlines in contention. A wider field can need
// fewer trunk crossings, while a shorter field can expose more pipe taps.
fn frames(parts: &[Shape], size: P) -> Vec<P> {
    let solids = parts.iter().map(|s| s.fixed.len() as i32).sum::<i32>();
    let outline = parts
        .iter()
        .map(|s| (s.hi - s.lo + P(1, 1)).area())
        .sum::<i32>();
    let span = parts.iter().fold(P(0, 0), |v, b| {
        let P(x, y) = b.hi - b.lo;
        P(v.0.max(x + 3), v.1.max(y + 1))
    });
    let mut sizes = Vec::new();
    for x in 0..=MOTION.min(size.0 - span.0) {
        for y in 0..=MOTION.min(size.1 - span.1) {
            if x + y == 0 {
                continue;
            }
            let s = P(x, y);
            let area = (size - s).area();
            if area > solids && area * 100 >= outline * 115 {
                sizes.push(s);
            }
        }
    }
    sizes
}

fn neighbors(table: &Table, seed: u32, budget: usize) -> Vec<Offer> {
    let mut offers = Vec::new();
    let steps = [P(0, 1), P(1, 0), P(1, 1), P(0, 2), P(2, 0)];
    for (index, step) in steps.into_iter().enumerate() {
        let mut moves = BTreeMap::new();
        for k in (index..budget * 2).step_by(steps.len()) {
            if let Some(v) = table.propose(step, k as u32, seed) {
                moves.entry(v.shifts.clone()).or_insert(v);
            }
        }
        let mut variants = moves.into_values().map(|off| (0, off)).collect::<Vec<_>>();
        for i in 0..12 {
            let (a, b, c) = [(2, 1, 1), (7, 1, 4), (1, 3, 45), (0, 2, 0), (1, 1, 8)][i % 5];
            let Some((id, _)) = variants
                .iter()
                .enumerate()
                .min_by_key(|(_, (repeat, v))| v.access * a + v.wire * b + v.motion * c + repeat)
            else {
                break;
            };
            let (_, next) = variants.swap_remove(id);
            for (extra, other) in &mut variants {
                let d: i32 = other
                    .shifts
                    .iter()
                    .zip(&next.shifts)
                    .map(|(x, &y)| x.distance(y))
                    .sum();
                *extra += 10 * (15 - d).max(0);
            }
            offers.push((i, next));
        }
    }
    offers.sort_by_key(|(i, _)| *i);
    offers.into_iter().map(|(_, v)| v).collect()
}

fn shortlist(g: &Graph, frame: &Outline, size: P, at: &[P], seed: u32, refine: bool) -> Vec<Offer> {
    let Some(table) = Table::new(g, frame, size, at) else {
        return vec![];
    };
    let n = table.parts.len();
    let budget = (480000usize / (n * n)).clamp(512, 6144);
    if refine {
        return neighbors(&table, seed, budget);
    }
    let options = frames(&table.parts, size);
    if options.is_empty() {
        return vec![];
    }
    let mut kept = BTreeMap::<P, Vec<(i32, Offer)>>::new();
    for sample in 0..budget {
        let shrink = options[sample % options.len()];
        let Some(candidate) = table.propose(shrink, sample as u32, seed) else {
            continue;
        };
        let cost = candidate.access * 4 + candidate.wire + candidate.motion * 50;
        let slot = kept.entry(shrink).or_default();
        if slot
            .iter()
            .any(|(old, t)| *old == cost && t.shifts == candidate.shifts)
        {
            continue;
        }
        let i = slot.partition_point(|(value, _)| *value <= cost);
        if i < 4 {
            slot.insert(i, (cost, candidate));
            slot.truncate(4);
        }
    }
    let mut list = kept
        .into_values()
        .flat_map(|v| v.into_iter().enumerate())
        .collect::<Vec<_>>();
    list.sort_by_key(|(rank, (score, p))| {
        let dims = size - p.shrink;
        (
            dims.area() * 3 + *score / 5 + *rank as i32 * 50,
            dims.area(),
            p.motion,
        )
    });
    list.into_iter().map(|(_, (_, p))| p).collect()
}

fn generate(job: &Job, demand: &Plan, trial: usize, seed: u32) -> Answer<Vec<Job>> {
    let mut graph = crate::synthesis::lower(job, demand, trial)?;
    crate::discharge::stage(&mut graph, job, demand)?;
    adaptive::apply(job, &mut graph)?;
    let frame = Outline::prepare(job, demand, &mut graph, trial)?;
    let f = Settings::new(job, demand, &graph, trial)?;
    let mut resolved = graph.clone();
    let (size, at) = frame.arrange(job, demand, &mut resolved, &f)?;
    let mut cfg = job.clone();
    let parent = job
        .floor
        .get("refit")
        .and_then(|v| serde_json::from_value::<Refit>(v.clone()).ok());
    if parent.is_none() && seed.is_multiple_of(2) {
        use crate::synthesis::returns;
        if let Some(change) = returns::filters(job).find_map(|f| {
            returns::alternatives(&resolved, demand, f)
                .into_iter()
                .next()
        }) {
            returns::apply(&mut resolved, demand, &change)?;
            cfg.design.insert("return_lanes".into(), change);
        }
    }
    let proposals = shortlist(&resolved, &frame, size, &at, seed, parent.is_some());
    let mut quota = BTreeMap::<P, usize>::new();
    let mut results = Vec::new();
    for mut change in proposals.into_iter().take(128) {
        if let Some(old) = &parent {
            change.accumulate(&frame.order, old);
        } else if quota.get(&change.shrink).copied().unwrap_or_default() >= 2 {
            continue;
        }
        let mut alt = cfg.clone();
        alt.floor
            .insert("refit".into(), change.setting(&frame.order));
        let mut g = graph.clone();
        let Ok(p) = mount(&alt, demand, &mut g, trial, &frame) else {
            continue;
        };
        if p.links.iter().any(|l| {
            l.from.next() != l.to.p
                && [l.from.next(), l.to.before()]
                    .iter()
                    .any(|&p0| p.b.get(p0).is_some())
        }) {
            continue;
        }
        let Ok(hot) = crate::fabric::congestion(
            &p.b,
            p.size,
            &p.links,
            alt.floor.get("seed").and_then(serde_json::Value::as_u64)
                .map_or(alt.seed.wrapping_add(trial as u32), |s| s as u32),
            &alt,
        ) else {
            continue;
        };
        *quota.entry(change.shrink).or_default() += 1;
        let rank = p.size.area()
            + 31 * hot as i32
            + change.access / 15
            + if parent.is_some() { change.wire / 5 } else { 0 };
        results.push((rank, alt));
        if results.len() >= 44 {
            break;
        }
    }
    results.sort_by_key(|(rank, _)| *rank);
    Ok(results.into_iter().take(6).map(|(_, alt)| alt).collect())
}

pub(crate) fn proposals(job: &Job, plan: &Plan, trial: usize, seed: u32) -> Vec<Job> {
    job.inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::supply(plan, || {
                    generate(job, &crate::search::design_plan(job, plan), trial, seed)
                })
            })
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn pad(lo: P, hi: P) -> Shape {
        let fixed = (lo.0..=hi.0)
            .flat_map(|x| (lo.1..=hi.1).map(move |y| P(x, y)))
            .collect::<BTreeSet<_>>();
        let mut access = BTreeMap::new();
        for &p in &fixed {
            for q in p.neighbors() {
                access.insert(q, 1);
            }
        }
        Shape {
            fixed,
            access,
            lo,
            hi,
            terminal_edges: [1; 2],
        }
    }

    #[test]
    fn replay_composes_relative_moves_by_block_identity() {
        let original = Refit {
            shrink: [3, 1],
            moves: vec![(4, 1, 0), (1, -1, 4)],
        };
        let order = [1, 5, 4];
        let mut delta = Offer {
            wire: 0,
            access: 0,
            motion: 0,
            shrink: P(1, 2),
            shifts: vec![P(1, -4), P(0, 2), P(1, 1)],
        };
        let start = P(22, 24);
        let mut at = vec![P(10, 10); 6];
        let step: Refit = serde_json::from_value(delta.setting(&order)).unwrap();
        let mid = original.apply(start, &order, &mut at).unwrap();
        let end = step.apply(mid, &order, &mut at).unwrap();
        delta.accumulate(&order, &original);
        let replay: Refit = serde_json::from_value(delta.setting(&order)).unwrap();
        let mut flat = vec![P(10, 10); 6];
        assert_eq!(replay.apply(start, &order, &mut flat).unwrap(), end);
        assert_eq!(flat, at);
        assert_eq!(replay.moves, vec![(5, 0, 2), (4, 2, 1)]);
    }

    #[test]
    fn relative_translation_prices_contacts_and_reverses_with_block_order() {
        let a = pad(P(2, 1), P(4, 3));
        let b = pad(P(8, 2), P(9, 4));
        let cost = a.price(&b);
        assert!(cost.iter().rev().eq(b.price(&a).iter()));
        assert_eq!(cost[offset(P(2, 0))], 0);
        assert_eq!(cost[offset(P(3, 0))], 4);
        assert_eq!(cost[offset(P(4, 0))] >> 16, 2);
        assert_eq!(cost[offset(P(6, 1))] >> 16, 6);
    }

    #[test]
    fn a_compacted_frame_preserves_approaches_and_never_emits_an_overlap() {
        let parts = vec![pad(P(2, 1), P(6, 4)), pad(P(10, 2), P(13, 5))];
        let size = P(16, 7);
        let costs = vec![
            vec![],
            parts[0].price(&parts[1]),
            parts[1].price(&parts[0]),
            vec![],
        ];
        let options = frames(&parts, size);
        assert!(!options.contains(&P(0, 0)));
        let table = Table {
            size,
            parts,
            costs,
            edges: vec![vec![], vec![]],
        };
        let mut ok = 0;
        for i in 0..128 {
            let shrink = options[i % options.len()];
            let Some(offer) = table.propose(shrink, i as u32, 43) else {
                continue;
            };
            let mut occupied = BTreeSet::new();
            for (part, &by) in table.parts.iter().zip(&offer.shifts) {
                for &p in &part.fixed {
                    let q = p + by;
                    assert!(q.inside(size - shrink));
                    assert!(q.0 > 0 && q.0 + 1 < size.0 - shrink.0);
                    assert!(occupied.insert(q));
                }
            }
            assert_eq!(
                offer.setting(&[3, 0]),
                table
                    .propose(shrink, i as u32, 43)
                    .unwrap()
                    .setting(&[3, 0])
            );
            ok += 1;
        }
        assert!(ok > 0);
    }
}

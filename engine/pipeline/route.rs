//! Shortest pipe connections between a pair of isolated manifolds and a
//! severed supply line. A buried endpoint forces the following step.
use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

const FREE: u8 = 4;
const HEADING: u8 = 5;
const OTHER: u8 = 4;

#[derive(Clone, Copy, Default)]
struct Tile {
    blocked: bool,
    displacement: u8,
    axes: u8,
    touch: u8,
    goal: [u8; 2],
}

#[derive(Clone)]
pub(super) struct Field {
    pub lo: P,
    pub hi: P,
    tiles: Vec<Tile>,
    limits: [Bounds; 2],
}

#[derive(Clone, Copy)]
pub(super) struct Step {
    start: P,
    end: P,
    d: u8,
}

impl Step {
    pub(super) fn surface(self) -> [P; 2] {
        [self.start, self.end]
    }

    pub(super) fn length(self) -> i32 {
        1 + self.start.distance(self.end)
    }

    pub(super) fn place(self, b: &mut Board, name: &str) -> Answer<()> {
        if self.d == FREE {
            return b.pipe(self.end, name);
        }
        b.underground(self.start, self.end, self.d, 3)?;
        for p in [self.start, self.end] {
            b.tag(p, name);
            b.pipes.entry(name.into()).or_default().push(p);
        }
        Ok(())
    }
}

impl Field {
    fn id(&self, p: P) -> Option<usize> {
        let size = self.hi - self.lo;
        (p - self.lo)
            .inside(size)
            .then(|| (p - self.lo).index(size.0))
    }
    fn block(&mut self, p: P) {
        if let Some(i) = self.id(p) {
            self.tiles[i].blocked = true;
        }
    }
    fn mark(&mut self, p: P, d: u8, side: u8, goal: bool) {
        self.block(p);
        for f in [N, E, S, W] {
            if d != FREE && d != f {
                continue;
            }
            if let Some(i) = self.id(p.step(f, 1)) {
                self.tiles[i].touch |= side;
                if goal {
                    self.tiles[i].goal[(side - 1) as usize] |= 1 << (f ^ 2);
                }
            }
        }
    }
    fn bore(&mut self, start: P, end: P, d: u8) {
        for i in 0..=start.distance(end) {
            if let Some(k) = self.id(start.step(d, i)) {
                self.tiles[k].axes |= 1 << (d % 2);
            }
        }
    }
    pub(super) fn new(
        b: &Board,
        lo: P,
        hi: P,
        parts: [&Points; 2],
        supply: &Supply,
        pair: [P; 2],
    ) -> Self {
        Self::build(
            b,
            lo,
            hi,
            parts,
            &supply.protected,
            &pair.into_iter().collect(),
            false,
        )
    }

    pub(super) fn reconnect(
        b: &Board,
        limits: (P, P),
        parts: [&Points; 2],
        protected: &Points,
        removed: &Points,
        max_length: i32,
        ports: &[Vec<(P, u8)>; 2],
    ) -> Option<Vec<Step>> {
        let (lo, hi) = limits;
        let mut m = Self::build(b, lo, hi, parts, protected, removed, true);
        if parts[0].is_empty() {
            let start = ports[0].first()?.0;
            m.limits[0] = Bounds {
                lo: start,
                hi: start,
            };
        }
        let mut taps = parts[0]
            .iter()
            .filter_map(|&p| {
                let e = b.get(p)?;
                let mut exits = [N, E, S, W].into_iter().filter(|&d| {
                    let q = p.step(d, 1);
                    parts[0].contains(&q) && b.get(q).is_some_and(|q| faces(q, d ^ 2))
                });
                let heading = if e.name == END {
                    e.d
                } else if let (Some(d), None) = (exits.next(), exits.next()) {
                    HEADING + (d ^ 2)
                } else {
                    FREE
                };
                Some((p, heading))
            })
            .collect::<Vec<_>>();
        for (side, open) in ports.iter().enumerate() {
            for &(inside, d) in open {
                let p = inside.step(d, 1);
                let Some(i) = m.id(p) else {
                    continue;
                };
                if b.get(p).is_some() || b.reserved.contains(&p) || b.heat_clearance.contains(&p) {
                    continue;
                }
                m.tiles[i].blocked = false;
                m.mark(inside, d, 1, side == 1);
                if side == 0 {
                    taps.push((inside, d));
                }
            }
        }
        m.search(taps, 0, Some(max_length))
    }

    fn build(
        b: &Board,
        lo: P,
        hi: P,
        parts: [&Points; 2],
        protected: &Points,
        removed: &Points,
        same_network: bool,
    ) -> Self {
        let mut m = Self {
            lo,
            hi,
            tiles: vec![Tile::default(); (hi - lo).area() as usize],
            limits: parts.map(Bounds::of),
        };
        for &p in b.occ.keys() {
            if !removed.contains(&p) {
                m.block(p)
            }
        }
        for &p in removed {
            if b.get(p).is_some_and(|e| e.name == BEACON) {
                if let Some(i) = m.id(p) {
                    m.tiles[i].displacement = 12;
                }
            }
        }
        for &p in b.reserved.iter().chain(protected) {
            m.block(p)
        }
        for e in &b.entities {
            if removed.contains(&e.pos) {
                continue;
            }
            let d = match e.name.as_str() {
                FLUID | "pipe" => FREE,
                END => e.d,
                n if n.ends_with("-valve") => {
                    m.mark(e.pos, FREE, OTHER, false);
                    continue;
                }
                _ => continue,
            };
            let side = if parts[0].contains(&e.pos) {
                1
            } else if parts[1].contains(&e.pos) {
                2
            } else {
                OTHER
            };
            if same_network && side != OTHER {
                m.mark(e.pos, d, 1, side == 2);
            } else {
                m.mark(e.pos, d, side, side != OTHER);
            }
        }
        for t in b
            .tunnels
            .iter()
            .filter(|t| t.layer == 3 && !removed.contains(&t.a))
        {
            m.bore(t.a, t.b, t.d);
        }
        m
    }
    pub(super) fn fits(&self, p: P, k: usize) -> bool {
        let Some(i) = self.id(p) else { return false };
        !self.tiles[i].blocked
            && (if k == 1 || k == 2 {
                true
            } else {
                let side = usize::from(k == 3);
                self.limits[side].with(p).extent() <= LIMIT
                    && self.tiles[i].touch & !(1 << side) == 0
            })
    }
    pub(super) fn occupy(&mut self, p: P, k: usize) {
        match k {
            0 => self.mark(p, FREE, 1, false),
            3 => self.mark(p, FREE, 2, false),
            _ => self.block(p),
        }
    }
    fn place_step(&mut self, step: Step, side: usize) -> bool {
        let Step { start, end, d } = step;
        let mask = 1 << side;
        for p in [start, end] {
            let i = self.id(p).unwrap();
            self.limits[side] = self.limits[side].with(p);
            if self.limits[side].extent() > LIMIT || self.tiles[i].blocked {
                return false;
            }
        }
        if d == FREE {
            self.mark(end, FREE, mask, false);
        } else {
            let axis = 1 << (d % 2);
            if (0..=start.distance(end))
                .any(|n| self.tiles[self.id(start.step(d, n)).unwrap()].axes & axis != 0)
            {
                return false;
            }
            self.bore(start, end, d);
            self.mark(start, d ^ 2, mask, false);
            self.mark(end, d, mask, false);
        }
        true
    }

    pub(super) fn connect(&mut self, taps: &[P], side: usize) -> Option<Vec<Step>> {
        self.search(taps.iter().map(|&p| (p, FREE)).collect(), side, None)
    }

    fn search(&mut self, taps: Vec<(P, u8)>, side: usize, limit: Option<i32>) -> Option<Vec<Step>> {
        let mut path = self.steps(&taps, side, limit, false);
        if path.is_none() {
            path = self.steps(&taps, side, limit, true);
        }
        let path = path?;
        for &step in &path {
            if !self.place_step(step, side) {
                return None;
            }
        }
        Some(path)
    }

    fn steps(
        &mut self,
        taps: &[(P, u8)],
        side: usize,
        limit: Option<i32>,
        adjacent: bool,
    ) -> Option<Vec<Step>> {
        let mut queue = BinaryHeap::new();
        let stride = if limit.is_some() { 9 } else { 5 };
        let mut prev = vec![(i32::MAX, P(0, 0), FREE); self.tiles.len() * stride];
        let key = |i: usize, d: u8| i * stride + d as usize;
        for &(p, exit) in taps {
            let i = self.id(p)?;
            prev[key(i, exit)] = (0, p, exit);
            self.limits[side] = self.limits[side].with(p);
            queue.push(Reverse((0, p, exit)));
        }
        let within = |p| self.limits[side].with(p).extent() <= LIMIT;
        let reach = crate::catalog::data().pipe_reach;
        let mut budget = 20000usize;
        while let Some(Reverse((cost, p, exit))) = queue.pop() {
            if limit.is_some_and(|max| cost >= max * 12 + 96) {
                break;
            }
            let i = self.id(p)?;
            if prev[key(i, exit)].0 < cost {
                continue;
            }
            let goal = self.tiles[i].goal[side];
            if goal != 0 && (exit >= FREE || goal & (1 << exit) != 0) {
                let mut path = Vec::new();
                let (mut q, mut d) = (p, exit);
                loop {
                    let (c, a, old) = prev[key(self.id(q)?, d)];
                    if c == 0 {
                        break;
                    }
                    let step = Step {
                        start: if d >= FREE { q } else { a.step(d, 1) },
                        end: q,
                        d: d.min(FREE),
                    };
                    path.push(step);
                    (q, d) = (a, old);
                }
                return Some(path);
            }
            budget = budget.checked_sub(1)?;
            let mut visit = |q: P, i: usize, d: u8, weight: i32| {
                let k = key(i, d);
                if prev[k].0 > cost + weight {
                    prev[k] = (cost + weight, p, exit);
                    queue.push(Reverse((cost + weight, q, d)));
                }
            };
            for d in [N, E, S, W] {
                if exit < FREE && d != exit {
                    continue;
                }
                // An immediate reversal would place two mouths or pipes on
                // the same tile and invalidate the entire reconstructed path.
                if cost > 0 && exit >= HEADING && exit - HEADING == (d ^ 2) {
                    continue;
                }
                let bend = if exit >= HEADING && exit - HEADING != d {
                    24
                } else {
                    0
                };
                let a = p.step(d, 1);
                let Some(j) = self.id(a) else { continue };
                let t = self.tiles[j];
                if t.blocked || !within(a) {
                    continue;
                }
                let bend = bend + i32::from(t.displacement);
                if t.touch & !(1 << side) == 0 {
                    if limit.is_some() {
                        let turns = t.goal[side] != 0 && t.goal[side] & (1 << d) == 0;
                        visit(a, j, HEADING + d, 12 + bend + 24 * i32::from(turns));
                    } else {
                        visit(a, j, FREE, 2)
                    }
                }
                let axis = 1 << (d % 2);
                if t.axes & axis != 0 {
                    continue;
                }
                for n in 1..=reach {
                    let q = a.step(d, n);
                    let Some(m) = self.id(q) else { break };
                    if self.tiles[m].axes & axis != 0 || !within(q) {
                        break;
                    }
                    let isolate = adjacent && (t.touch | self.tiles[m].touch) & !(1 << side) != 0;
                    if (n >= 2 || isolate) && !self.tiles[m].blocked {
                        visit(
                            q,
                            m,
                            d,
                            if limit.is_some() {
                                10 * (n + 1) + 12 + bend + i32::from(self.tiles[m].displacement)
                            } else {
                                6 + n / 4
                            },
                        );
                    }
                }
            }
        }
        None
    }
}

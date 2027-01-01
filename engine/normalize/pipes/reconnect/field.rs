//! Dense occupancy and contact masks for the current routing pass.
use super::*;

impl Field {
    pub(super) fn new(b: &Board, map: &Space, pins: &BTreeMap<P, u8>) -> Self {
        let (lo, hi) = b.bounds();
        let size = hi - lo;
        let mut field = Self {
            lo,
            size,
            tiles: vec![Tile::default(); size.area() as usize],
            stamp: 0,
        };
        for p in b.occ.keys() {
            field.at(*p).occupied = true;
        }
        for p in b
            .reserved
            .iter()
            .chain(&b.power_reserve)
            .chain(b.openings.keys())
            .chain(pins.keys())
        {
            if (*p - lo).inside(size) {
                field.at(*p).keep = true;
            }
        }
        for e in &b.entities {
            if matches!(e.name.as_str(), "pipe" | END | FLUID) || e.name.ends_with("-valve") {
                let mask = [N, E, S, W]
                    .into_iter()
                    .filter(|&d| graph::joins(e, d))
                    .fold(0u8, |bits, d| bits | (1 << d));
                field.faces(e.pos, mask);
            }
        }
        for (&p, &mask) in &b.tunnel_barriers {
            if mask & (1 << 3) != 0 && (p-lo).inside(size) {
                field.at(p).axes |= 3;
            }
        }
        for &(p, d) in map.axis.keys() {
            field.at(p).axes |= 1 << d;
        }
        field
    }
    pub(super) fn at(&mut self, p: P) -> &mut Tile {
        &mut self.tiles[(p - self.lo).index(self.size.0)]
    }
    pub(super) fn read(&self, p: P) -> Tile {
        let p = p - self.lo;
        if p.inside(self.size) {
            self.tiles[p.index(self.size.0)]
        } else {
            Tile {
                keep: true,
                ..Tile::default()
            }
        }
    }
    pub(super) fn faces(&mut self, point: P, mask: u8) {
        self.at(point).occupied = true;
        for d in [N, E, S, W] {
            let p = point.step(d, 1);
            if mask & (1 << d) != 0 && (p - self.lo).inside(self.size) {
                self.at(p).contacts |= 1 << ((d + 2) % 4);
            }
        }
    }
}

impl Region<'_> {
    pub(super) fn free(&self, p: P) -> bool {
        let t = self.field.read(p);
        if t.excluded { return false; }
        t.stamp == self.field.stamp
            || (!t.occupied
                && !t.keep
                && p.0 >= self.lo.0
                && p.0 < self.hi.0
                && p.1 >= self.lo.1
                && p.1 < self.hi.1)
    }
    pub(super) fn clear(&self, p: P, d: u8) -> bool {
        self.field.read(p).axes & (1 << (d % 2)) == 0
            || self
                .map
                .axis
                .get(&(p, d % 2))
                .is_some_and(|owner| self.inside.contains(owner))
    }
    pub(super) fn adjacent(&self, p: P, from: Option<P>) -> u8 {
        let mut external = self.pins.get(&p).copied().unwrap_or(0);
        let faces = self.field.read(p).contacts;
        for d in [N, E, S, W] {
            let q = p.step(d, 1);
            if faces & (1 << d) != 0 && self.field.read(q).stamp != self.field.stamp {
                external |= 1 << d;
            }
            if Some(q) == from {
                external &= !(1 << d);
            }
        }
        external
    }
    pub(super) fn source_open(&self, p: P, origin: P) -> bool {
        let tile = self.field.read(p);
        p == origin
            || (!tile.occupied
                && !tile.keep
                && [N, S, W]
                    .into_iter()
                    .all(|d| p.step(d, 1) == origin || tile.contacts & (1 << d) == 0))
    }
}

impl Region<'_> {
    // A branch may slide along its own trunk. Flood from one boundary,
    // excluding the old run, edits already made, and all directional devices.
    // Each new tap is thus reachable without crossing a pressure boundary.
    pub(super) fn starts(
        &self,
        start: P,
        goal: P,
        cost: Cost,
        retired: &BTreeSet<P>,
    ) -> Vec<(P, u8)> {
        let mut result = Vec::new();
        let Some(t) = self
            .b
            .get(start)
            .filter(|t| t.name == "pipe" && t.cargo.len() == 1)
        else {
            return result;
        };
        let mut seen = BTreeSet::new();
        let mut stack = vec![start];
        let mut stable = self.pins.get(&start).copied().unwrap_or(0).count_ones();
        while let Some(p) = stack.pop() {
            if self.inside.contains(&p)
                || retired.contains(&p)
                || start.distance(p) > 2 * REACH.max(cost.length as i32 / 2)
                || !seen.insert(p)
            {
                continue;
            }
            let Some(e) = self
                .b
                .get(p)
                .filter(|e| e.cargo == t.cargo && matches!(e.name.as_str(), "pipe" | END))
            else {
                continue;
            };
            if let Some(&q) = self.map.pairs.get(&p) {
                stack.push(q);
            }
            for d in [N, E, S, W] {
                if !graph::joins(e, d) {
                    continue;
                }
                let q = p.step(d, 1);
                if self.inside.contains(&q) {
                    if e.name == "pipe" && p != start {
                        result.push((q, d));
                    }
                    continue;
                }
                if self.b.get(q).is_some_and(|z| graph::joins(z, (d + 2) % 4)) {
                    if p == start {
                        stable += 1;
                    }
                    stack.push(q);
                } else if e.name == "pipe"
                    && (q.distance(goal) as usize) < cost.length
                    && self.free(q)
                {
                    result.push((q, d));
                }
            }
        }
        // Removing the old branch must not leave a dangling pipe.
        if stable < 2 {
            result.clear();
        }
        result
    }
}

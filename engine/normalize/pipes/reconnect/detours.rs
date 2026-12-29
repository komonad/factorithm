//! Preserve the two pressure domains at each end of a pipe run. Groups of
//! reserved surface cells may be crossed underground, but cannot host a mouth.
use super::*;
use crate::plan::Answer;

pub(crate) struct Detours {
    base: Box<Board>,
    field: Field,
    map: Space,
    pins: BTreeMap<P, u8>,
    paths: Vec<Vec<P>>,
    owner: BTreeMap<P, usize>,
    lo: P,
    hi: P,
}

impl Detours {
    pub(crate) fn new(b: &Board) -> Option<Self> {
        if !b.heat_clearance.is_empty()
            || !b.entities.iter().any(|e| e.name == "pipe" || e.name == END)
        {
            return None;
        }
        let map = Space::read(b)?;
        if !map.heat.is_empty() {
            return None;
        }
        let (lo, hi) = b.production_bounds()?;
        let pins = graph::outlets(b);
        let mut paths = graph::paths(b, &map.pairs, &pins);
        paths.retain(|path| {
            if path.len() < 4 || path.first() == path.last() {
                return false;
            }
            let inside = &path[1..path.len() - 1];
            inside
                .iter()
                .all(|p| map.pairs.get(p).is_none_or(|q| inside.contains(q)))
        });
        let mut owner = BTreeMap::new();
        for (id, path) in paths.iter().enumerate() {
            for &p in &path[1..path.len() - 1] {
                if !pins.contains_key(&p) {
                    owner.insert(p, id);
                }
            }
        }
        if owner.is_empty() {
            return None;
        }
        let field = Field::new(b, &map, &pins);
        Some(Self {
            base: Box::new(b.clone()),
            map,
            pins,
            paths,
            owner,
            field,
            lo,
            hi,
        })
    }

    pub(crate) fn allows(&self, p: P) -> bool {
        self.owner.contains_key(&p)
    }

    fn plan(&self, cuts: &BTreeSet<P>) -> Result<Changes, P> {
        let mut touched = BTreeMap::new();
        for &p in cuts {
            if let Some(&index) = self.owner.get(&p) {
                touched.insert(index, p);
            }
        }
        let mut changes = Changes::default();
        if touched.is_empty() {
            return Ok(changes);
        }
        let mut field = self.field.clone();
        for &p in cuts {
            if (p - field.lo).inside(field.size) {
                field.at(p).excluded = true;
            }
        }
        let b = &*self.base;
        let mut locked = BTreeSet::new();
        for (id, cut) in touched {
            let path = &self.paths[id];
            let inside = path[1..path.len() - 1]
                .iter()
                .copied()
                .collect::<BTreeSet<_>>();
            if !locked.is_disjoint(&inside) {
                return Err(cut);
            }
            field.stamp += 1;
            for &p in &inside {
                field.at(p).stamp = field.stamp;
            }
            let r = Region {
                b,
                field: &field,
                map: &self.map,
                pins: &self.pins,
                inside: &inside,
                lo: self.lo,
                hi: self.hi,
            };
            let old = Cost::measured(b, path, &self.map);
            let budget = Cost {
                pieces: old.pieces + 6,
                pairs: old.pairs + 2,
                bends: old.bends + 4,
                length: old.length + 2 * REACH as usize,
                bare: old.bare + 2,
            };
            let route =
                search::solve(&r, path, budget, false, usize::MAX, &changes.retired).ok_or(cut)?;
            if route.tiles.keys().any(|p| cuts.contains(p)) {
                return Err(cut);
            }
            let cargo = b.get(path[1]).ok_or(cut)?.cargo[0].clone();
            changes.retired.extend(&inside);
            changes.removed.extend(
                inside
                    .iter()
                    .filter(|p| !route.tiles.contains_key(p))
                    .copied(),
            );
            locked.extend([route.inlet, route.outlet]);
            for (&p, &face) in &route.tiles {
                field.faces(p, face.map_or(15, |d| 1 << d));
            }
            for t in &route.tubes {
                for p in t.inside().chain([t.a, t.b]) {
                    field.at(p).axes |= 1 << (t.d % 2);
                }
            }
            changes.routes.push((cargo, route));
        }
        Ok(changes)
    }

    pub(crate) fn conflict(&self, cuts: &BTreeSet<P>) -> Option<P> {
        self.plan(cuts).err()
    }

    pub(crate) fn apply(&self, b: &mut Board, cuts: &BTreeSet<P>) -> Answer<()> {
        let changes = self.plan(cuts).map_err(|p| format!("管道无法绕过 {p:?}"))?;
        if changes.routes.is_empty() {
            return Ok(());
        }
        for (_, route) in &changes.routes {
            for p in route.tiles.keys() {
                if b.occ.contains_key(p) && !changes.retired.contains(p) {
                    return Err(format!("改道的管口与设备冲突 {p:?}"));
                }
            }
        }
        changes.write(b);
        crate::pipeline::check(b, crate::pipeline::LIMIT)
    }
}

//! Shared pad clearance for routed belts and interchangeable inserter contacts.
//! A set of pads is committed together because one cut can invalidate another.

use crate::board::*;
use crate::fabric;
use crate::heat::Crossings;
use crate::plan::Answer;
use std::collections::{BTreeMap, BTreeSet};

struct Pool {
    current: Vec<P>,
    // Each interchangeable arm slot has one exposed contact on the belt.
    slots: Vec<(P, P)>,
}

#[derive(Default)]
struct Moves {
    arms: BTreeMap<P, P>,
    exposed: BTreeSet<P>,
}

pub(crate) struct Clearance {
    belts: Crossings,
    fluids: Option<crate::normalize::pipes::Detours>,
    pools: Vec<Pool>,
    arms: BTreeSet<P>,
}

impl Moves {
    // A relocated arm can sit over an existing tunnel. Its new footprint
    // must stay unavailable to the tunnel's replacement mouths.
    fn claimed<'a>(&self, cuts: &'a BTreeSet<P>) -> std::borrow::Cow<'a, BTreeSet<P>> {
        if self.arms.is_empty() {
            std::borrow::Cow::Borrowed(cuts)
        } else {
            std::borrow::Cow::Owned(cuts.iter().chain(self.arms.values()).copied().collect())
        }
    }
}

impl Clearance {
    pub fn new(b: &Board) -> Self {
        Self::build(b, None, false)
    }

    pub fn routing(b: &Board, links: &[fabric::Link]) -> Self {
        Self::build(b, Some(links), false)
    }

    pub(crate) fn salvage(b: &Board, links: Option<&[fabric::Link]>) -> Self {
        Self::build(b, links, true)
    }

    fn build(b: &Board, links: Option<&[fabric::Link]>, flexible: bool) -> Self {
        let mut pins = BTreeSet::new();
        for link in links.unwrap_or_default() {
            pins.extend([link.from.p, link.to.p]);
            if flexible {
                pins.extend([link.from.next(), link.to.before()]);
            }
        }
        let index = |pins: &BTreeSet<P>| {
            if flexible {
                Crossings::space(b, pins)
            } else {
                Crossings::new(b, pins)
            }
        };
        let mut pools = Vec::new();
        let mut arms = BTreeSet::new();
        for t in &b.tails {
            pins.extend(t.channel());
            pins.extend((-2..=1).map(|k| t.drop.step(t.forward, k)));
        }
        for &[a, _, z, _] in &b.wires {
            pins.extend([b.entities[a - 1].pos, b.entities[z - 1].pos]);
        }
        if links.is_some() {
            return Self {
                belts: index(&pins),
            fluids:None,
                pools,
                arms,
            };
        }
        for (old, slots) in fabric::hand_pools(b) {
            if old.iter().any(|p| pins.contains(p)) {
                continue;
            }
            let e = b.get(old[0]).unwrap();
            let Some(station) = crate::contacts::Station::at(b, e) else {
                continue;
            };
            let slots = slots
                .into_iter()
                .filter(|q| !b.reserved.contains(q) && !pins.contains(q))
                .map(|q| (q, station.contact(q)))
                .collect::<Vec<_>>();
            if slots.len() <= old.len() {
                continue;
            }
            if !flexible {
                for &(q, _) in &slots {
                    pins.extend([station.machine(q), station.contact(q)]);
                }
            }
            arms.extend(&old);
            pools.push(Pool {
                current: old,
                slots,
            });
        }
        Self {
            belts: index(&pins),
            fluids:None,
            pools,
            arms,
        }
    }

    #[cfg(not(target_arch="wasm32"))]
    pub(crate) fn has_fluids(&self)->bool {self.fluids.is_some()}

    pub(crate) fn detours(&mut self,b:&Board) -> bool {
        self.fluids=crate::normalize::pipes::Detours::new(b);
        self.fluids.is_some()
    }

    pub fn allows(&self, p: P) -> bool {
        self.belts.allows(p) || self.arms.contains(&p)
            || self.fluids.as_ref().is_some_and(|f|f.allows(p))
    }

    fn moves(&self, cuts: &BTreeSet<P>) -> Result<Moves, P> {
        let mut moves = Moves::default();
        if self.arms.is_disjoint(cuts) {
            return Ok(moves);
        }
        for pool in &self.pools {
            let mut free = pool.slots.iter().filter(|(q, tile)| {
                !cuts.contains(q) && !cuts.contains(tile) && !pool.current.contains(q)
            });
            for &p in pool.current.iter().filter(|p| cuts.contains(p)) {
                let &(q, tile) = free.next().ok_or(p)?;
                moves.arms.insert(p, q);
                moves.exposed.insert(tile);
            }
        }
        Ok(moves)
    }

    pub fn conflict(&self, cuts: &BTreeSet<P>) -> Option<P> {
        match self.moves(cuts) {
            Ok(moves) => self
                .belts
                .conflict_exposing(&moves.claimed(cuts), &moves.exposed)
                .or_else(||self.fluids.as_ref()?.conflict(&moves.claimed(cuts))),
            Err(p) => Some(p),
        }
    }

    pub fn apply(&self, b: &mut Board, cuts: &BTreeSet<P>) -> Answer<()> {
        let moves = self
            .moves(cuts)
            .map_err(|p| format!("机械臂接触点不足 {p:?}"))?;
        self.belts
            .apply_exposing(b, &moves.claimed(cuts), &moves.exposed)?;
        if let Some(fluids)=&self.fluids{
            fluids.apply(b,&moves.claimed(cuts))?;
        }
        let moves = moves.arms;
        for (&p, &q) in &moves {
            if let Some(e) = b.get(q) {
                return Err(format!("机械臂移位冲突 {:?} {}", q, e.name));
            }
            let id = b.occ.remove(&p).ok_or("机械臂接触点丢失")?;
            b.entities[id].pos = q;
            b.occ.insert(q, id);
        }
        b.move_anchors(&moves);
        Ok(())
    }
}

#[cfg(test)]
mod tests;

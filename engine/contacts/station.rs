//! Interchangeable pivots retain both ends of a machine-to-belt transfer.
//! Only the contact point touches the belt. The swing can cross other rows.
use super::{BeltTier, Entity, Lane, Point, P};
use crate::board::Board;

#[derive(Clone, Copy)]
pub(crate) struct Station {
    machine: usize,
    face: P,
    belt: Point,
    tier: usize,
    heading: u8,
    drop: Option<Lane>,
}

impl Station {
    pub fn at(board: &Board, arm: &Entity) -> Option<Self> {
        let s = arm.stroke()?;
        let (contact, mut belt, output) = if board.get(s.pickup.tile)?.recipe.is_empty() {
            (s.drop.tile, s.pickup, false)
        } else {
            (s.pickup.tile, s.drop, true)
        };
        let machine = *board.occ.get(&contact)?;
        if board.entities[machine].recipe.is_empty() {
            return None;
        }
        let e = board.get(belt.tile)?;
        let tier = BeltTier::by_name(&e.name)?.layer;
        let drop = if output { Some(belt.landing(board, e)?) } else { None };
        belt.tile = belt.tile - arm.pos;
        Some(Self { machine, face: contact - arm.pos, belt, tier, heading: e.d, drop })
    }

    pub fn contact(&self, pivot: P) -> P {
        pivot + self.belt.tile
    }

    pub fn machine(&self, pivot: P) -> P {
        pivot + self.face
    }

    pub fn permits(&self, b: &Board, pivot: P) -> bool {
        b.occ.get(&self.machine(pivot)) == Some(&self.machine) && self.on_track(b, pivot)
    }

    /// The inventory endpoint can move independently during floor compaction.
    pub(crate) fn on_track(&self, b: &Board, pivot: P) -> bool {
        let point = Point { tile: self.contact(pivot), ..self.belt };
        b.get(point.tile).is_some_and(|e| {
            e.d == self.heading && BeltTier::by_name(&e.name).is_some_and(|v| v.layer == self.tier)
                && self.drop.is_none_or(|lane| point.landing(b, e) == Some(lane))
        })
    }
}

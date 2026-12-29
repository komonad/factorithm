//! One surface step maps each incoming lane to at most one receiving lane.
//! Tunnels pair underground separately. A splitter has two physical outputs
//! with the same lane map, subject to its filter and priorities.
use super::Lane;
use crate::board::{BeltTier, Board, Entity, P, LOAD};

impl Entity {
    pub(crate) fn emits_belt(&self) -> bool {
        (self.name == LOAD || BeltTier::component(&self.name).is_some()) && self.attrs["type"] != "input"
    }

    pub(crate) fn transfer(&self, approach: u8, lane: Lane, corner: bool) -> Option<Lane> {
        if self.name == LOAD {
            return (self.attrs["type"] == "input" && approach == self.d).then_some(lane);
        }
        let tier = BeltTier::component(&self.name)?;
        if approach == self.d {
            return (self.name != tier.underground || self.attrs["type"] == "input").then_some(lane);
        }
        if approach == (self.d ^ 2) || self.name == tier.splitter {
            return None;
        }
        if self.name == tier.ground && corner {
            return Some(lane);
        }
        if self.name == tier.underground {
            let entrance = match self.attrs["type"].as_str()? {
                "input" => true,
                "output" => false,
                _ => return None,
            };
            if Lane::admitted(approach, self.d, entrance)? != lane {
                return None;
            }
        }
        Lane::deposited(self.d, approach)
    }
}

impl Board {
    pub(crate) fn feeds_belt(&self, at: P, d: u8) -> bool {
        self.get(at).is_some_and(|e| e.d == d && e.emits_belt())
    }

    /// The outgoing direction is fixed by the placed belt. A single
    /// perpendicular predecessor sets the incoming tangent of a curve.
    pub(crate) fn bend(&self, e: &Entity) -> Option<u8> {
        if !e.name.ends_with("transport-belt") {
            return None;
        }
        let arrives = |d| self.feeds_belt(e.pos.step(d, -1), d);
        if arrives(e.d) {
            return None;
        }
        let a = (e.d + 1) % 4;
        let z = a ^ 2;
        match (arrives(a), arrives(z)) {
            (true, false) => Some(a),
            (false, true) => Some(z),
            _ => None,
        }
    }

    /// The approach can be a proposed edge. Only the other incoming edges
    /// need to exist for the capacity of this attachment to be known.
    pub(crate) fn entrance(&self, e: &Entity, approach: u8, lane: Lane) -> Option<Lane> {
        let corner = e.d % 2 != approach % 2 && e.name.ends_with("transport-belt")
            && [e.d, approach ^ 2].into_iter().all(|d| !self.feeds_belt(e.pos.step(d, -1), d));
        e.transfer(approach, lane, corner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N, S, W};
    use serde_json::json;
    use Lane::*;

    #[test]
    fn predecessor_changes_a_corner_into_a_merge() {
        let mut b=Board::default();
        let p=P(2,2);
        let belt=BeltTier::ALL[0].ground;
        b.add(belt,p,N,json!({})).unwrap();
        b.add(belt,p.step(W,1),E,json!({})).unwrap();
        assert_eq!(b.bend(b.get(p).unwrap()),Some(E));
        assert_eq!(b.entrance(b.get(p).unwrap(),E,Right),Some(Right));
        b.add(belt,p.step(S,1),N,json!({})).unwrap();
        assert_eq!(b.bend(b.get(p).unwrap()),None);
        assert_eq!(b.entrance(b.get(p).unwrap(),E,Right),Some(Left));
    }

    #[test]
    fn each_underground_hood_rejects_one_side_lane() {
        for tier in BeltTier::ALL {
            for d in 0..4 {
                for approach in [(d+1)%4,(d+3)%4] {
                    for lane in [Left, Right] {
                        let valid = ["input","output"].into_iter().filter_map(|kind| {
                            Entity::new(tier.underground, P::default(), d, json!({"type":kind}))
                                .transfer(approach, lane, false)
                        }).collect::<Vec<_>>();
                        assert_eq!(valid, [Lane::deposited(d, approach).unwrap()]);
                    }
                }
            }
        }
    }
}

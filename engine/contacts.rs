//! Physical item contacts. A pose determines a continuous contact point.
//! Its tile selects the receiver and the residual displacement selects a lane.
pub(crate) mod joins;
pub(crate) mod recycling;
pub(crate) mod access;
mod transport;
pub(crate) mod paths;
pub(crate) mod pairing;
pub(crate) mod storage;
pub(crate) mod warehouse;
mod station;
pub(crate) use station::Station;

use crate::board::{BeltTier, Entity, P};
use crate::catalog::{data, Drill, Inserter, Machine};

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub(crate) enum Lane {
    Left,
    Right,
}

impl Lane {
    pub(crate) fn at(direction: u8, side: u8) -> Option<Self> {
        match (4 + side - direction) % 4 {
            1 => Some(Self::Right),
            3 => Some(Self::Left),
            _ => None,
        }
    }
    pub(crate) fn deposited(trunk: u8, approach: u8) -> Option<Self> {
        Self::at(trunk, approach ^ 2)
    }
    // The uncovered half of an entrance is behind the hood. The uncovered
    // half of an exit is in front of it.
    pub(crate) fn admitted(approach: u8, tunnel: u8, entrance: bool) -> Option<Self> {
        Self::at(approach, if entrance { tunnel ^ 2 } else { tunnel })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Point {
    pub tile: P,
    offset: [f64; 2],
    mirrored: bool,
}

impl Point {
    fn oriented(center: P, size: P, direction: u8, mirror: bool, [mut x, mut y]: [f64; 2]) -> Self {
        if mirror {
            x = -x;
        }
        for _ in 0..direction % 4 {
            (x, y) = (-y, x);
        }
        x += f64::from(size.0 % 2) * 0.5;
        y += f64::from(size.1 % 2) * 0.5;
        let dx = x.floor();
        let dy = y.floor();
        Self {
            tile: center + P(dx as i32, dy as i32),
            mirrored: mirror,
            offset: [x - dx - 0.5, y - dy - 0.5],
        }
    }

    /// Applies to straight belts and both underground mouths. Insertion
    /// on the centerline uses mirroring to break the tie. A turn has a different tangent.
    pub(crate) fn lane(self, direction: u8) -> Lane {
        let [x, y] = self.offset;
        let P(dx, dy) = P::default().step(direction, 1);
        let across = f64::from(dx) * y - f64::from(dy) * x;
        if across < 0. || (across == 0. && self.mirrored) {
            Lane::Left
        } else {
            Lane::Right
        }
    }

    /// The two lanes of a turn are concentric around the inside corner.
    /// The tile center separates the observed inner and outer drop regions.
    pub(crate) fn landing(self, board: &crate::board::Board, e: &Entity) -> Option<Lane> {
        let straight = self.on_belt(e)?;
        let Some(from) = board.bend(e) else {return Some(straight)};
        let P(dx,dy) = P::default().step(from,-1).step(e.d,1);
        let [x,y] = self.offset;
        let r2 = (x-0.5*f64::from(dx)).powi(2) + (y-0.5*f64::from(dy)).powi(2);
        let inside = r2 < 0.5;
        Lane::at(from, if inside {e.d} else {e.d^2})
    }

    pub(crate) fn on_belt(self, e: &Entity) -> Option<Lane> {
        let tier = BeltTier::by_name(&e.name)?;
        (self.tile == e.pos
            && (e.name == tier.ground
                || matches!(e.attrs["type"].as_str(), Some("input" | "output"))))
        .then(|| self.lane(e.d))
    }
}

impl Machine {
    pub(crate) fn size_at(&self, d: u8) -> P {
        let [w, h] = self.footprint.unwrap_or([self.size; 2]);
        if d.is_multiple_of(2) {
            P(w, h)
        } else {
            P(h, w)
        }
    }

    pub(crate) fn eject(&self, pos: P, d: u8, mirror: bool) -> Option<Point> {
        if mirror && !self.use_mirroring {
            return None;
        }
        Some(Point::oriented(
            pos,
            self.size_at(d),
            d,
            mirror,
            self.vector_to_place_result?,
        ))
    }
}

impl Drill {
    pub(crate) fn size_at(&self, d: u8) -> P {
        let [w, h] = self.footprint;
        if d.is_multiple_of(2) { P(w, h) } else { P(h, w) }
    }

    fn eject(&self, pos: P, d: u8, mirror: bool) -> Option<Point> {
        (!mirror || self.use_mirroring).then(|| Point::oriented(
            pos, self.size_at(d), d, mirror, self.vector_to_place_result,
        ))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Stroke {
    pub pickup: Point,
    pub drop: Point,
}

impl Inserter {
    pub(crate) fn stroke(&self, pos: P, d: u8) -> Stroke {
        self.oriented_stroke(pos, d, false)
    }

    pub(crate) fn oriented_stroke(&self, pos: P, d: u8, mirror: bool) -> Stroke {
        let point = |v| Point::oriented(pos, P(1, 1), d, mirror && self.use_mirroring, v);
        Stroke {
            pickup: point(self.pickup),
            drop: point(self.insert),
        }
    }

    /// Both ends of the swing are committed. Only equivalent tile contacts
    /// may change the lane during routing.
    pub(crate) fn aim(&self, pos: P, d: u8, mirror: bool, heading: u8, lane: Lane) -> Option<bool> {
        let stroke = self.oriented_stroke(pos, d, mirror);
        if stroke.drop.lane(heading) == lane {
            return Some(mirror);
        }
        if !self.use_mirroring {
            return None;
        }
        let other = self.oriented_stroke(pos, d, !mirror);
        (other.pickup.tile == stroke.pickup.tile && other.drop.tile == stroke.drop.tile
            && other.drop.lane(heading) == lane).then_some(!mirror)
    }

    /// The straight-run constructors require a symmetric swing in whole tiles.
    pub(crate) fn reach(&self) -> Option<i32> {
        let stroke = self.stroke(P::default(), 0);
        let P(x, y) = stroke.pickup.tile;
        (x == 0 && y < 0 && stroke.drop.tile == P(0, -y)).then_some(-y)
    }
}

impl Entity {
    pub(crate) fn stroke(&self) -> Option<Stroke> {
        Some(data().inserters.get(&self.name)?.oriented_stroke(
            self.pos, self.d, self.attrs["mirror"] == true,
        ))
    }

    pub(crate) fn set_mirror(&mut self, mirror: bool) {
        if mirror {
            self.attrs["mirror"] = serde_json::json!(true);
        } else if let Some(attrs) = self.attrs.as_object_mut() {
            attrs.shift_remove("mirror");
        }
    }

    pub(crate) fn hand_reach(&self) -> Option<i32> {
        data().inserters.get(&self.name)?.reach()
    }

    pub(crate) fn ejection(&self) -> Option<Point> {
        let db = data();
        let mirror = self.attrs["mirror"] == true;
        if let Some(m) = db.machines.get(&self.name) {
            return m.eject(self.pos, self.d, mirror);
        }
        db.drills.get(&self.name)?.eject(self.pos, self.d, mirror)
    }

    pub(crate) fn recycler_drop(&self) -> P {
        debug_assert_eq!(self.name, "recycler");
        self.ejection().expect("recycler chute").tile
    }
}

/// A fixed automatic output must have a receiver for every possible item,
/// including low-probability products. Independent residual pickups require
/// a separate service proof.
pub(crate) fn accepted_products<'a>(source:&'a crate::catalog::Recipe, target:&'a crate::catalog::Recipe)
    -> impl Iterator<Item=&'a str> + 'a {
    source.outputs.iter().filter_map(move |(k,_)| {
        target.inputs.iter().any(|(input,_)|input==k).then_some(k.as_str())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N, S, W};
    use serde_json::json;

    #[test]
    fn rotations_preserve_subtile_contacts() {
        let pos = P(-4, 3);
        for mirror in [false, true] {
            let mut machine = Entity::new("recycler", pos, N, json!({"mirror":mirror}));
            let mut delta = P(if mirror { 0 } else { -1 }, -3);
            for d in [N, E, S, W] {
                machine.d = d;
                let end = machine.ejection().unwrap();
                assert_eq!(end.tile, pos + delta);
                assert_eq!(end.lane(d), if mirror { Lane::Left } else { Lane::Right });
                assert_eq!(end.lane((d + 1) % 4), Lane::Right);
                delta = delta.rotate_cw();
            }
        }
    }

    #[test]
    fn both_profiles_share_axial_geometry() {
        for (name, h) in &crate::catalog::profile("base").unwrap().inserters {
            assert!(h.reach().is_some());
            let other = &data().inserters[name];
            assert_eq!(h.pickup, other.pickup);
            assert_eq!(h.insert, other.insert);
        }
        assert!(data().inserters.values().all(|h| h.reach().is_some()));
    }
}

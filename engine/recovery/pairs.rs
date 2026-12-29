//! Exhaustive geometry for two recyclers facing a straight input belt.
//! Each chute either delivers to an inventory or is blocked by a transfer arm.

use super::RECYCLER;
use crate::board::{dimensions, tiles, P};
#[cfg(not(target_arch = "wasm32"))]
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::OnceLock};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Machine {
    pub pos: P,
    pub direction: u8,
    pub mirrored: bool,
}

impl Machine {
    fn poses() -> impl Iterator<Item = Machine> {
        (0..4).flat_map(|d| Self::outlets(P::default(), d))
    }

    pub(crate) fn outlets(pos: P, direction: u8) -> impl Iterator<Item = Self> {
        let prototype = &crate::catalog::data().machines[RECYCLER];
        [false, true].into_iter().filter_map(move |mirrored| {
            prototype.eject(pos, direction, mirrored)?;
            Some(Self { pos, direction, mirrored })
        })
    }

    pub(crate) fn outlet(self) -> crate::contacts::Point {
        crate::catalog::data().machines[RECYCLER]
            .eject(self.pos, self.direction, self.mirrored)
            .expect("recycler chute")
    }

    pub(crate) fn drop_tile(self) -> P {
        self.outlet().tile
    }

    pub(crate) fn process(
        self,
        board: &mut crate::board::Board,
        op: &crate::plan::Process,
    ) -> crate::plan::Answer<P> {
        debug_assert_eq!(op.machine, RECYCLER);
        let id = board.machine(op, self.pos, self.direction)?;
        if self.mirrored {
            board.entities[id].attrs["mirror"] = serde_json::json!(true);
        }
        Ok(board.entities[id].recycler_drop())
    }

    pub(crate) fn footprint(self) -> impl Iterator<Item = P> {
        tiles(self.pos, dimensions(RECYCLER, self.direction))
    }

    pub fn install(
        self,
        board: &mut crate::board::Board,
        slots: usize,
    ) -> crate::plan::Answer<usize> {
        let mut attrs = serde_json::json!({});
        if slots != 0 {
            attrs["items"] = serde_json::json!(crate::board::modules(0, slots, 4));
        }
        if self.mirrored {
            attrs["mirror"] = serde_json::json!(true);
        }
        board.add(RECYCLER, self.pos, self.direction, attrs)
    }
}
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Link {
    Eject,
    Bin(u8),
    Pickup(P, u8),
}

fn links(d: u8) -> Vec<Link> {
    let mut options = vec![
        Link::Eject,
        Link::Bin(0),
        Link::Bin(1),
        Link::Bin(2),
        Link::Bin(3),
    ];
    let source = Machine {
        pos: P::default(),
        direction: d,
        mirrored: false,
    };
    for p in source.footprint() {
        for dir in 0..4 {
            let arm = p.step(dir, 1);
            if !source.footprint().any(|q| q == arm) {
                options.push(Link::Pickup(arm, dir));
            }
        }
    }
    options
}

impl Link {
    pub(crate) fn pickup(self) -> bool {
        matches!(self, Self::Pickup(..))
    }
    pub(crate) fn bin(self) -> Option<u8> {
        if let Self::Bin(d) = self {
            Some(d)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Pair {
    /// Width and occupied depth from the belt. Row zero is the belt itself.
    pub size: P,
    pub machines: [Machine; 2],
    pub transfer: [Link; 2],
    pub left: i32,
    pub face: i32,
}

fn target(machine: Machine, link: Link) -> P {
    let drop = machine.drop_tile();
    match link {
        Link::Eject => drop,
        Link::Bin(dir) => drop.step(dir, 2),
        Link::Pickup(at, dir) => (machine.pos + at).step(dir, 1),
    }
}

impl Pair {
    fn fit(machines: [Machine; 2], transfer: [Link; 2]) -> Option<Self> {
        let mut occupied = BTreeSet::new();
        let mut arms = BTreeSet::new();
        for (i, &machine) in machines.iter().enumerate() {
            let p = machine.pos;
            if !machines[1 - i]
                .footprint()
                .any(|q| q == target(machine, transfer[i]))
                || !machine.footprint().all(|q| occupied.insert(q))
            {
                return None;
            }
            if let Link::Pickup(at, _) = transfer[i] {
                if !occupied.insert(p + at) {
                    return None;
                }
                arms.insert(p + at);
            }
            if let Some(dir) = transfer[i].bin() {
                let drop = machine.drop_tile();
                arms.insert(drop.step(dir, 1));
                if !occupied.insert(drop) || !occupied.insert(drop.step(dir, 1)) {
                    return None;
                }
            }
        }
        if machines
            .iter()
            .zip(transfer)
            .any(|(m, link)| link.pickup() && !arms.contains(&m.drop_tile()))
        {
            return None;
        }
        let lo = P(occupied.first()?.0, occupied.iter().map(|p| p.1).min()?);
        let hi = P(occupied.last()?.0, occupied.iter().map(|p| p.1).max()?);
        let P(face, h) = dimensions(RECYCLER, machines[0].direction);
        if machines[0].pos.1 - h / 2 != lo.1 {
            return None;
        }
        let machines = machines.map(|m| Machine {
            pos: m.pos - lo + P(0, 2),
            ..m
        });
        let P(x, _) = machines[0].pos;
        Some(Self {
            size: hi - lo + P(1, 2),
            left: x - face / 2,
            machines,
            transfer,
            face,
        })
    }

    pub(crate) fn bins(&self) -> [bool; 2] {
        self.transfer.map(|v| v.bin().is_some())
    }

    pub(crate) fn extracts(&self) -> bool {
        self.transfer.into_iter().any(Link::pickup)
    }

    /// Only compare empty rectangles with interchangeable pickup columns.
    /// A dominated rectangle may still fit around an obstacle at a real site.
    pub(crate) fn on_frontier(&self) -> bool {
        !catalog().iter().any(|other| {
            self.bins() == other.bins()
                && self.transfer.map(Link::pickup) == other.transfer.map(Link::pickup)
                && other.size.0 <= self.size.0
                && other.size.1 <= self.size.1
                && other.face >= self.face
                && (other.size != self.size || other.face != self.face)
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn report(&self) -> Value {
        json!({"width":self.size.0,"depth_from_belt":self.size.1,
        "empty_rectangle_frontier":self.on_frontier(),
        "pickup_columns":(self.left..self.left+self.face).collect::<Vec<_>>(),
        "machines":self.machines.map(|m|{
            let P(x,y) = m.pos;
            let P(a,b) = m.drop_tile();
            json!({"x":x,"y":y,"direction":m.direction,"mirror":m.mirrored,"drop":[a,b]})
        }),
        "chest_transfer_directions":self.transfer.map(Link::bin),
        "pickup_arms": ([0,1].map(|i|match self.transfer[i]{
            Link::Pickup(at,dir)=>{
                let P(x,y)=self.machines[i].pos+at;
                json!({"x":x,"y":y,"direction":dir^2})
            },
            _=>Value::Null
        }))})
    }
}

fn enumerate() -> Vec<Pair> {
    let mut result = BTreeSet::new();
    let modes = [0, 1, 2, 3].map(links);
    for a in Machine::poses() {
        for &ab in &modes[a.direction as usize] {
            for pose in Machine::poses() {
                // A receiving tile pins the second center, so no bounding box
                // or maximum separation is needed to close the search.
                for offset in pose.footprint() {
                    let b = Machine {
                        pos: target(a, ab) - offset,
                        ..pose
                    };
                    for &ba in &modes[pose.direction as usize] {
                        if let Some(pair) = Pair::fit([a, b], [ab, ba]) {
                            result.insert(pair);
                        }
                    }
                }
            }
        }
    }
    result.into_iter().collect()
}

pub(crate) fn catalog() -> &'static [Pair] {
    static ALL: OnceLock<Vec<Pair>> = OnceLock::new();
    ALL.get_or_init(enumerate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchored_search_covers_every_relative_translation() {
        // A drop is at most three tiles from A, the transfer spans two,
        // and any receiving tile is at most two from B along each axis.
        let mut brute = BTreeSet::new();
        let modes = [0, 1, 2, 3].map(links);
        for a in Machine::poses() {
            for pose in Machine::poses() {
                for y in -7..=7 {
                    for x in -7..=7 {
                        for &ab in &modes[a.direction as usize] {
                            for &ba in &modes[pose.direction as usize] {
                                if let Some(p) = Pair::fit(
                                    [
                                        a,
                                        Machine {
                                            pos: P(x, y),
                                            ..pose
                                        },
                                    ],
                                    [ab, ba],
                                ) {
                                    brute.insert(p);
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(catalog().iter().copied().collect::<BTreeSet<_>>(), brute);
        for bins in 0..=2 {
            assert!(catalog()
                .iter()
                .any(|p| p.bins().into_iter().filter(|&v| v).count() == bins));
        }
    }

    #[test]
    fn the_empty_rectangle_frontier_keeps_every_feasible_port_budget() {
        for p in catalog() {
            assert!(catalog().iter().any(|q| {
                q.on_frontier()
                    && p.bins() == q.bins()
                    && p.extracts() == q.extracts()
                    && q.face >= p.face
                    && q.size.0 <= p.size.0
                    && q.size.1 <= p.size.1
            }));
        }
    }

    #[test]
    fn every_declared_pickup_and_transfer_has_a_clear_path() {
        use crate::board::{Board, BULK, N};
        for pair in catalog() {
            let mut board = Board::default();
            for machine in pair.machines {
                machine.install(&mut board, 0).unwrap();
            }
            for (i, &machine) in pair.machines.iter().enumerate() {
                let p = machine.pos;
                let mut end = board.get(p).unwrap().recycler_drop();
                if let Link::Pickup(at, dir) = pair.transfer[i] {
                    board.add(BULK, p + at, dir ^ 2, json!({})).unwrap();
                    assert_eq!(board.get((p + at).step(dir, -1)).unwrap().pos, p);
                    end = (p + at).step(dir, 1);
                }
                if let Some(dir) = pair.transfer[i].bin() {
                    board.add("steel-chest", end, N, json!({})).unwrap();
                    board
                        .add(BULK, end.step(dir, 1), dir ^ 2, json!({}))
                        .unwrap();
                    end = end.step(dir, 2);
                }
                assert_eq!(board.get(end).unwrap().pos, pair.machines[1 - i].pos);
            }
            for machine in pair.machines {
                assert!(board.get(machine.drop_tile()).is_some());
            }
            for x in pair.left..pair.left + pair.face {
                board.add(BULK, P(x, 1), N, json!({})).unwrap();
                assert_eq!(board.get(P(x, 2)).unwrap().pos, pair.machines[0].pos);
            }
            assert_eq!(board.bounds(), (P(0, 1), pair.size + P(0, 1)));
        }
    }
}

//! A stopped pickup on a saturated dead end can be tested with a curved
//! terminal. Preserve every upstream tile and keep the belt disconnected.
use crate::board::{BeltTier, Board, E, LOAD, N, P, S, W};
use crate::plan::Answer;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub(super) struct Pickup {
    hand: [i32; 2],
    item: String,
    samples: u64,
}

fn coordinate(row: &Value) -> Option<P> {
    let tile = |v: &Value| {
        let x = v.as_f64()?;
        let n = x.floor() as i32;
        (x == n as f64 + 0.5).then_some(n)
    };
    Some(P(tile(&row["x"])?, tile(&row["y"])?))
}

impl Pickup {
    fn turn(&self, b: &Board) -> Option<(usize, u8)> {
        let arm = b.get(P(self.hand[0], self.hand[1]))?;
        if !arm.name.ends_with("inserter")
            || arm.name == crate::inserters::LONG
            || arm.attrs["use_filters"] == true
            || !arm.attrs["control_behavior"].is_null()
            || !crate::inserters::accepts(arm, &self.item)
            || b.get(arm.pos.step(arm.d, -1))?.recipe.is_empty()
        {
            return None;
        }
        let p = arm.pos.step(arm.d, 1);
        let id = *b.occ.get(&p)?;
        let belt = &b.entities[id];
        let forward = belt.d;
        if !belt.name.ends_with("transport-belt")
            || forward % 2 == arm.d % 2
            || !belt.attrs["control_behavior"].is_null()
            || b.wires.iter().any(|w| w[0] == id + 1 || w[2] == id + 1)
            || belt.cargo.iter().any(|s| s != &self.item)
        {
            return None;
        }
        let feeds = |d| crate::fabric::access::feeds(b, p.step(d, -1), d);
        if !feeds(forward) || [N, E, S, W].into_iter().any(|d| d != forward && feeds(d)) {
            return None;
        }
        for d in [forward, arm.d] {
            if b.get(p.step(d, 1))
                .is_some_and(|e| e.name == LOAD || BeltTier::component(&e.name).is_some())
            {
                return None;
            }
        }
        // The turn changes lane geometry. The observed pickup must be
        // the only hand reaching this tile in either direction.
        for d in [N, E, S, W] {
            for r in [1, 2] {
                if let Some(other) = b.get(p.step(d, r)) {
                    if other.pos != arm.pos
                        && other.name.ends_with("inserter")
                        && other.d % 2 == d % 2
                        && (other.name == crate::inserters::LONG) == (r == 2)
                    {
                        return None;
                    }
                }
            }
        }
        Some((id, arm.d))
    }

    pub(super) fn apply(&self, b: &mut Board) -> Answer<()> {
        let (id, d) = self.turn(b).ok_or("末端取料位置与实测不符")?;
        b.entities[id].d = d;
        Ok(())
    }
}

pub(super) fn choose(b: &Board, case: &Value, seconds: u64) -> Option<Pickup> {
    let hands = case["hands"].as_array()?;
    hands
        .iter()
        .filter_map(|row| {
            if row["moved"] != 0 || row["occupied_ticks"] != 0 {
                return None;
            }
            let p = coordinate(&row["position"])?;
            let arm = b.get(p)?;
            if coordinate(&row["source"])? != p.step(arm.d, 1) {
                return None;
            }
            let (item, wait) = row["pickup_wait"]
                .as_object()?
                .iter()
                .max_by_key(|(_, w)| w["samples"].as_u64())?;
            let samples = wait["samples"].as_u64()?;
            if samples < seconds.div_ceil(2).max(2) {
                return None;
            }
            let pickup = Pickup {
                hand: [p.0, p.1],
                item: item.clone(),
                samples,
            };
            pickup.turn(b)?;
            Some(pickup)
        })
        .max_by_key(|s| s.samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Entity, BULK};
    use serde_json::json;

    fn terminal(dir: u8) -> (Board, Value) {
        let p = P(10, 10);
        let d = (dir + 1) % 4;
        let mut b = Board::default();
        b.belt(p.step(d, -1), d).unwrap();
        b.belt(p, d).unwrap();
        b.tag(p, "iron-plate");
        let arm = p.step(dir, -1);
        b.add(BULK, arm, dir, json!({})).unwrap();
        let mut m = Entity::new("assembling-machine-2", p.step(dir, -3), 0, json!({}));
        m.recipe = "iron-gear-wheel".into();
        b.insert(m).unwrap();
        let case = json!({"hands":[{"position":{"x":arm.0 as f64+0.5,"y":arm.1 as f64+0.5},
            "source":{"x":10.5,"y":10.5},"moved":0,"occupied_ticks":0,
            "pickup_wait":{"iron-plate":{"samples":30}}}]});
        (b, case)
    }

    #[test]
    fn isolated_terminal_replays_once_in_every_orientation() {
        for d in [N, E, S, W] {
            let (mut b, case) = terminal(d);
            let proposal = choose(&b, &case, 30).unwrap();
            let mut replay = b.clone();
            proposal.apply(&mut b).unwrap();
            let copy: Pickup = serde_json::from_value(json!(proposal)).unwrap();
            copy.apply(&mut replay).unwrap();
            assert_eq!(b.get(P(10, 10)).unwrap().d, d);
            assert_eq!(replay.get(P(10, 10)).unwrap().d, d);
            assert!(proposal.apply(&mut b).is_err());
            assert!(choose(&b, &case, 30).is_none());
        }
    }

    #[test]
    fn transient_waits_and_shared_tiles_keep_the_main_line() {
        let (b, mut case) = terminal(N);
        assert!(choose(&b, &case, 90).is_none());
        for p in [P(11, 10), P(10, 9)] {
            let mut shared = b.clone();
            shared.belt(p, E).unwrap();
            assert!(choose(&shared, &case, 30).is_none());
        }
        let mut shared = b.clone();
        shared
            .add(crate::inserters::LONG, P(10, 8), S, json!({}))
            .unwrap();
        assert!(choose(&shared, &case, 30).is_none());
        case["hands"][0]["moved"] = json!(32);
        assert!(choose(&b, &case, 30).is_none());
    }
}

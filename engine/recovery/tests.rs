use super::*;
use crate::board::{E, N, S, W};

#[test]
fn underground_both_mouths_accept_inventory_drops() {
    use crate::board::{BeltTier, Entity};
    for tier in BeltTier::ALL {
        for direction in 0..4 {
            for mirror in [false, true] {
                let machine=Entity::new(RECYCLER,P(1,-2),direction,json!({"mirror":mirror}));
                let point=machine.ejection().unwrap();
                for d in 0..4 {
                    let belt=Entity::new(tier.ground,point.tile,d,json!({}));
                    for end in ["input","output"] {
                        let mouth=Entity::new(tier.underground,point.tile,d,json!({"type":end}));
                        assert_eq!(point.on_belt(&mouth),point.on_belt(&belt));
                        assert!(point.on_belt(&mouth).is_some());
                    }
                }
            }
        }
    }
}

fn slots(b: &Board) -> Vec<usize> {
    b.entities
        .iter()
        .filter(|e| e.name == RECYCLER)
        .map(|e| {
            e.attrs["items"][0]["items"]["in_inventory"]
                .as_array()
                .map_or(0, Vec::len)
        })
        .collect()
}

#[test]
fn loop_scales_consumption_capacity_and_heat() {
    let job = Job::parse("{}").unwrap();
    for (rate, arms, modules) in [
        (9., 1, vec![0, 0]),
        (72., 1, vec![1, 0]),
        (90., 2, vec![2, 0]),
        (120., 2, vec![3, 1]),
    ] {
        let mut b = Board::default();
        absorb(&mut b, P(0, 0), E, 1, "solid-fuel", rate, &job).unwrap();
        assert_eq!(b.bounds(), (P(0, 0), P(2, 10)));
        assert_eq!(b.entities.len(), 2 + 2 * arms);
        assert_eq!(slots(&b), modules);
        let heat: f64 = b.entities.iter().map(|e| data().heat_watts[&e.name]).sum();
        assert_eq!(heat, 200_000. + 60_000. * arms as f64);
        assert!(b
            .entities
            .iter()
            .all(|e| e.serialized(0).get("recipe").is_none()));
    }
}

#[test]
fn recycler_capacity_respects_empty_slots_and_fixed_counts() -> Answer<()> {
    let empty = Job::parse(r#"{"machine_modules":false}"#)?;
    let mut b = Board::default();
    assert!(absorb(&mut b, P(0, 0), E, 1, "solid-fuel", 72., &empty).is_err());
    assert!(b.entities.is_empty());
    absorb(&mut b, P(0, 0), E, 1, "solid-fuel", 9., &empty)?;
    assert_eq!(slots(&b), [0, 0]);

    let fixed = Job::parse(r#"{"speed_modules":{"solid-fuel-recycling":2}}"#)?;
    let mut b = Board::default();
    absorb(&mut b, P(0, 0), E, 1, "solid-fuel", 9., &fixed)?;
    assert_eq!(slots(&b), [2, 2]);
    Ok(())
}

#[test]
fn opposite_recyclers_drop_into_each_other_after_rotation() {
    let job = Job::parse("{}").unwrap();
    for d in [N, E, S, W] {
        for side in [-1, 1] {
            let mut b = Board::default();
            absorb(&mut b, P(-5, 3), d, side, "solid-fuel", 120., &job).unwrap();
            let readings = probes(&b);
            assert_eq!(readings.len(), 2);
            for (i, g) in readings.iter().enumerate() {
                let q: P = P(
                    g["drop"][0].as_i64().unwrap() as i32,
                    g["drop"][1].as_i64().unwrap() as i32,
                );
                let opposite = b.get(q).unwrap();
                assert_eq!(opposite.name, RECYCLER);
                assert_eq!(json!(opposite.center()), readings[1 - i]["machine"]);
            }
            assert_eq!(readings[0]["arms"].as_array().unwrap().len(), 2);
            assert_eq!(readings[1]["arms"].as_array().unwrap().len(), 0);
        }
    }
}

#[test]
fn rocket_fuel_returns_a_fractional_expected_solid_fuel_stream() {
    for d in [N, E, S, W] {
        for side in [-1, 1] {
            let mut b = Board::default();
            let ret = recover(&mut b, P(-2, -3), d, side, "rocket-fuel", 8.).unwrap();
            assert_eq!(ret.name, "solid-fuel");
            assert_eq!(ret.rate, 20.);
            assert_eq!(slots(&b), [4]);
            assert_eq!(json!([ret.pin.p.0, ret.pin.p.1]), probes(&b)[0]["drop"]);
            assert_eq!(b.get(ret.pin.p).unwrap().d, d);
            assert!(b.get(ret.pin.next()).is_none());
        }
    }
}

#[test]
fn priority_is_on_the_through_lane() {
    let job = Job::parse("{}").unwrap();
    for d in [N, E, S, W] {
        for side in [-1, 1] {
            let mut b = Board::default();
            let origin = P(-3, 7);
            let pin = install(&mut b, origin, d, side, "solid-fuel", 72., &job).unwrap();
            let splitter = b.get(origin).unwrap();
            assert_eq!(
                splitter.attrs["output_priority"],
                if side == 1 { "left" } else { "right" }
            );
            assert_eq!(pin.p, origin);
            assert_eq!(pin.d, d);
            assert!(b.get(pin.next()).is_none());
        }
    }
}

#[test]
fn unsupported_streams_and_overlap_leave_the_board_unchanged() {
    let job = Job::parse("{}").unwrap();
    let mut b = Board::default();
    b.belt(P(0, 2), E).unwrap();
    for (item, q) in [
        ("solid-fuel", 0.),
        ("solid-fuel", 121.),
        ("solid-fuel", f64::NAN),
        ("rocket-fuel", 4.),
        ("crude-oil", 4.),
        ("solid-fuel", 72.),
    ] {
        assert!(absorb(&mut b, P(0, 0), E, 1, item, q, &job).is_err());
        assert_eq!(b.entities.len(), 1);
        assert_eq!(b.occ.len(), 1);
    }
    assert!(recover(&mut b, P(0, 0), E, 1, "rocket-fuel", 8.1).is_err());
    assert!(recover(&mut b, P(0, 0), E, 1, "solid-fuel", 30.).is_err());
    assert!(install(&mut b, P(0, 0), E, 0, "solid-fuel", 5., &job).is_err());
}

#[test]
fn direct_loop_uses_the_available_side_of_an_obstacle() -> Answer<()> {
    let job = Job::parse("{}")?;
    for (block, size) in [(P(0, 4), P(8, 4)), (P(6, 2), P(2, 10))] {
        let mut b = Board::default();
        b.reserved.insert(block);
        absorb(&mut b, P(0, 0), E, 1, "solid-fuel", 120., &job)?;
        assert!(!b.occ.contains_key(&block));
        let (lo, hi) = b.bounds();
        assert_eq!(hi - lo, size);
        assert_eq!(probes(&b).len(), 2);
    }
    Ok(())
}

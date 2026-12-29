use super::*;
use serde_json::json;

fn row() -> Board {
    let mut b = Board::default();
    for x in 1..=11 {
        b.belt(P(x, 3), E).unwrap();
    }
    let machine = b
        .add("assembling-machine-3", P(5, 6), N, json!({}))
        .unwrap();
    b.entities[machine].recipe = "iron-gear-wheel".into();
    b.add(BULK, P(4, 4), S, json!({})).unwrap();
    b.hands
        .push((vec![P(4, 4)], (4..=6).map(|x| P(x, 4)).collect()));
    b
}

#[test]
fn unused_pickup_positions_can_be_buried_between_active_contacts() {
    let mut b = row();
    let p = P(6, 2);
    let footprint = square(p, 3).collect();
    let options = Clearance::salvage(&b, None);
    assert!(options.allows(P(5, 3)));
    assert!(!options.allows(P(4, 3)));
    assert!(options.conflict(&footprint).is_none());
    options.apply(&mut b, &footprint).unwrap();
    b.beacon(p).unwrap();
    b.open_spans().unwrap();
    assert_eq!(b.get(P(4, 3)).unwrap().attrs["type"], "input");
    assert_eq!(b.tunnels.len(), 1);
    assert_eq!(b.tunnels[0].a, P(4, 3));
    assert_eq!(b.tunnels[0].b, P(8, 3));
}

#[test]
fn moving_an_arm_requires_an_exposed_belt_at_its_new_slot() {
    let mut b = row();
    let options = Clearance::salvage(&b, None);
    let mut cuts = BTreeSet::from([P(4, 4), P(5, 3), P(6, 3)]);
    assert_eq!(options.conflict(&cuts), Some(P(4, 4)));
    assert!(options.apply(&mut b, &cuts).is_err());
    assert_eq!(b.get(P(4, 4)).unwrap().name, BULK);
    cuts.remove(&P(6, 3));
    assert!(options.conflict(&cuts).is_none());
    options.apply(&mut b, &cuts).unwrap();
    assert_eq!(b.get(P(6, 4)).unwrap().name, BULK);
    assert_eq!(b.get(P(6, 3)).unwrap().attrs["type"], "output");
    assert_eq!(b.hands[0].0, [P(6, 4)]);
}

fn bridged_line(layer: usize) -> (Board, P) {
    let mut b = Board::default();
    let belt = BeltTier::by_layer(layer).unwrap();
    let start = P(1, 2);
    let end = start.step(E, belt.reach());
    b.underground(start, end, E, layer).unwrap();
    for item in ["iron-plate", "copper-plate"] {
        b.tag(start, item);
    }
    b.add("steel-chest", P(2, 2), N, json!({})).unwrap();
    for x in 1..=4 {
        b.add(belt.ground, end.step(E, x), E, json!({})).unwrap();
    }
    (b, end.step(E, 1))
}

#[test]
fn a_mouth_can_move_inside_a_long_crossing_without_changing_tier() {
    for layer in [1, 7, 5, 4] {
        let (mut b, pad) = bridged_line(layer);
        let belt = BeltTier::by_layer(layer).unwrap();
        let cuts = square(pad, 3).collect();
        let options = Clearance::salvage(&b, Some(&[]));
        assert!(options.allows(pad.step(W, 1)));
        assert!(options.conflict(&cuts).is_none());
        options.apply(&mut b, &cuts).unwrap();
        b.beacon(pad).unwrap();
        b.open_spans().unwrap();
        assert_eq!(b.tunnels.len(), 2);
        for t in &b.tunnels {
            assert_eq!(t.layer, layer);
            assert!(t.a.distance(t.b) <= belt.reach());
            assert!(t.inside().any(|p| b.occ.contains_key(&p)));
            for p in [t.a, t.b] {
                let e = b.get(p).unwrap();
                assert_eq!(e.name, belt.underground);
                if p.0 > 1 && p.0 < pad.0 - 1 {
                    assert_eq!(e.cargo, ["iron-plate", "copper-plate"]);
                }
            }
        }
    }
}

#[test]
fn a_reserved_or_side_loaded_tile_cannot_become_a_new_mouth() {
    let (mut b, pad) = bridged_line(4);
    b.reserved.insert(P(3, 2));
    b.belt(P(4, 1), S).unwrap();
    let options = Clearance::salvage(&b, None);
    assert!(!options.allows(pad.step(W, 1)));
}

#[test]
fn intersecting_bores_leave_the_crossing_underground() {
    let (mut b, pad) = bridged_line(1);
    b.underground(P(4, 1), P(4, 3), S, 7).unwrap();
    b.belt(P(3, 1), S).unwrap();
    let mut cuts = square(pad, 3).collect::<BTreeSet<_>>();
    cuts.extend(square(P(6, 2), 3));
    let options = Clearance::salvage(&b, None);
    assert!(options.allows(pad.step(W, 1)));
    assert!(options.conflict(&cuts).is_none());
    options.apply(&mut b, &cuts).unwrap();
    assert!(b.get(P(4, 2)).is_none());
    assert!(b.get(P(3, 2)).is_none());
    assert!(cuts.iter().all(|&p| b.get(p).is_none()));
    assert!(b.tunnels.iter().any(|t| t.d == S && t.layer == 7));
    assert!(b.tunnels.iter().filter(|t| t.d == E).all(|t| t.layer == 1));
}

#[test]
fn a_saturated_power_window_can_use_a_straight_belt() {
    let mut b = Board::default();
    for x in 1..=15 {
        b.belt(P(x, 4), E).unwrap();
    }
    let arm = P(8, 6);
    b.add(BULK, arm, E, json!({})).unwrap();
    for p in rect(P(6, 5), P(11, 9)).filter(|&p| p != arm) {
        b.add("steel-chest", p, N, json!({})).unwrap();
    }
    let job =
        crate::plan::Job::parse(r#"{"spm":60,"power":{"pole":"small-electric-pole"}}"#).unwrap();
    crate::power::install(&mut b, P(17, 11), &job, "nauvis").unwrap();
    assert!(crate::power::supplied_tiles(&b, &job)
        .unwrap()
        .contains(&arm));
    assert_eq!(b.tunnels.len(), 1);
    assert!(b.tunnels[0]
        .inside()
        .any(|q| b.get(q).is_some_and(|e| e.name == "small-electric-pole")));
}

#[test]
fn moving_a_long_hand_keeps_its_outer_contact_exposed() {
    for d in [N, S] {
        let mut b=Board::default();
        let machine=b.add("assembling-machine-3", P(5,7), N, json!({})).unwrap();
        b.entities[machine].recipe="iron-gear-wheel".into();
        for x in 1..=10 {
            b.belt(P(x,2), E).unwrap();
            b.belt(P(x,3), W).unwrap();
        }
        b.add(crate::inserters::LONG,P(4,4),d,json!({})).unwrap();
        b.hands.push((vec![P(4,4)],vec![P(4,4),P(5,4),P(6,4)]));
        let options=Clearance::salvage(&b,None);
        let mut cuts=BTreeSet::from([P(4,4),P(5,2),P(6,2)]);
        assert_eq!(options.conflict(&cuts),Some(P(4,4)));
        cuts.remove(&P(6,2));
        options.apply(&mut b,&cuts).unwrap();
        assert_eq!(b.get(P(6,4)).unwrap().name,crate::inserters::LONG);
        assert!(b.get(P(6,2)).is_some());
        assert_eq!(b.hands[0].0,[P(6,4)]);
    }
}

use super::*;
use serde_json::json;

const SIZE: P = P(16, 14);

fn loopback(b: &mut Board, row: i32, kind: &str, bore: bool) {
    for (p, d) in [
        (P(2, row), E),
        (P(3, row), S),
        (P(3, row + 1), S),
        (P(3, row + 2), E),
        (P(9, row + 2), N),
        (P(9, row + 1), N),
        (P(9, row), E),
        (P(10, row), E),
        (P(11, row), E),
    ] {
        b.add(kind, p, d, json!({})).unwrap();
    }
    if bore {
        let (_, layer, _) = level(kind);
        b.underground(P(4, row + 2), P(8, row + 2), E, layer)
            .unwrap();
        for y in row..=row + 2 {
            b.add("steel-chest", P(6, y), N, json!({})).unwrap();
        }
    } else {
        for x in 4..=8 {
            b.add(kind, P(x, row + 2), E, json!({})).unwrap();
        }
    }
}

#[test]
fn a_swing_past_the_receiving_row_can_be_cut_after_a_locked_prefix() {
    let mut b = Board::default();
    b.belt(P(2, 1), E).unwrap();
    for y in 1..9 {
        b.belt(P(3, y), S).unwrap();
    }
    for x in 3..9 {
        b.belt(P(x, 9), E).unwrap();
    }
    b.belt(P(9, 9), N).unwrap();
    b.underground(P(9, 8), P(9, 4), N, 1).unwrap();
    for x in 9..=11 {
        b.belt(P(x, 3), E).unwrap();
    }
    b.add("steel-chest", P(6, 3), N, json!({})).unwrap();
    let set = Contacts::new(&b);
    let run = Segment::trace(&b, &set, Pin::new(P(2, 1), E)).unwrap();
    let (tail, edit) = run.suffix(&b, &set, SIZE, &Bores::index(&b)).unwrap();
    assert_eq!(tail.start.p, P(3, 2));
    assert_eq!(edit.length, 8);
    assert_eq!(commit(&mut b, &[(tail, edit)], &set, &Rates::new()), 12);
    assert_eq!(b.get(P(3, 2)).unwrap().d, S);
    assert_eq!(b.get(P(3, 3)).unwrap().d, E);
    assert_eq!(b.get(P(11, 3)).unwrap().d, E);
    assert!(b.get(P(3, 9)).is_none());
    assert_eq!(b.tunnels.len(), 1);
    assert_eq!(b.tunnels[0].d, E);
    b.check_belt_spans().unwrap();
}

#[test]
fn two_lane_materials_keep_fixed_endpoints() {
    let mut b = Board::default();
    loopback(&mut b, 2, TURBO, false);
    for name in ["iron-plate", "copper-plate"] {
        b.tag(P(6, 4), name);
    }
    b.add(STACK, P(2, 1), S, json!({})).unwrap();
    b.add(BULK, P(11, 3), N, json!({})).unwrap();
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 4);
    for x in 2..=11 {
        assert_eq!(b.get(P(x, 2)).unwrap().d, E);
    }
    assert_eq!(b.get(P(6, 2)).unwrap().cargo.len(), 2);
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 0);
}

#[test]
fn a_real_obstruction_supports_a_relocated_pair_at_each_tier() {
    for kind in ["transport-belt", "fast-transport-belt", EXPRESS, TURBO] {
        let mut b = Board::default();
        loopback(&mut b, 2, kind, true);
        assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 4);
        assert_eq!(b.tunnels.len(), 1);
        let t = &b.tunnels[0];
        assert_eq!(t.a.1, 2);
        assert!(t.inside().any(|p| p == P(6, 2)));
        let (name, layer, reach) = level(kind);
        assert_eq!(t.layer, layer);
        assert_eq!(b.get(t.a).unwrap().name, name);
        assert_eq!(b.get(t.b).unwrap().name, name);
        assert!(t.a.distance(t.b) <= reach);
    }
}

#[test]
fn a_side_feed_is_never_picked_up_by_the_new_path() {
    let mut b = Board::default();
    loopback(&mut b, 2, TURBO, false);
    b.belt(P(6, 1), S).unwrap();
    b.reserved.insert(P(6, 3));
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 0);
    assert!(b.get(P(6, 2)).is_none());
    assert!(b.get(P(6, 3)).is_none());
}

#[test]
fn long_reach_pickup_and_a_join_protect_their_contact_tiles() {
    let mut b = Board::default();
    loopback(&mut b, 2, TURBO, false);
    b.add("long-handed-inserter", P(5, 6), N, json!({}))
        .unwrap();
    b.belt(P(7, 5), N).unwrap();
    let contacts = Contacts::new(&b);
    for p in [P(5, 4), P(7, 4)] {
        assert!(contacts.fixed.contains(&p));
    }
    shorten(&mut b, SIZE, &Rates::new());
    for p in [P(5, 4), P(7, 4)] {
        assert_eq!(b.get(p).unwrap().d, E);
    }
}

#[test]
fn an_observed_line_is_frozen_beyond_the_wired_tile() {
    let mut b = Board::default();
    loopback(&mut b, 2, EXPRESS, true);
    let id = b.occ[&P(2, 2)];
    let pole = b.add("small-electric-pole", P(1, 1), N, json!({})).unwrap();
    b.wire(id, pole, 1);
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 0);
    assert_eq!(b.tunnels[0].a, P(4, 4));
}

#[test]
fn a_blocked_edit_does_not_discard_an_independent_improvement() {
    let mut b = Board::default();
    loopback(&mut b, 2, TURBO, false);
    loopback(&mut b, 8, TURBO, false);
    b.underground(P(6, 3), P(6, 5), S, 7).unwrap();
    let a = b.occ[&P(6, 3)];
    let z = b.occ[&P(6, 5)];
    b.wire(a, z, 1);
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 4);
    assert!(b.get(P(6, 4)).is_some());
    assert!(b.get(P(6, 10)).is_none());
    assert_eq!(b.get(P(6, 8)).unwrap().d, E);
    assert_eq!(b.entities[b.wires[0][0] - 1].pos, P(6, 3));
    assert_eq!(b.entities[b.wires[0][2] - 1].pos, P(6, 5));
}

#[test]
fn a_parallel_bore_requires_a_different_row() {
    let mut b = Board::default();
    loopback(&mut b, 2, TURBO, true);
    b.underground(P(4, 2), P(8, 2), E, 1).unwrap();
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 2);
    assert_eq!(b.tunnels.len(), 2);
    assert!(b.tunnels.iter().any(|t| t.a == P(4, 2) && t.b == P(8, 2)));
    assert!(b.tunnels.iter().any(|t| t.a.1 == 3 && t.b.1 == 3));
}

#[test]
fn a_perpendicular_bore_can_cross_the_same_tier() {
    let mut b = Board::default();
    loopback(&mut b, 2, TURBO, true);
    b.underground(P(5, 1), P(5, 3), S, 1).unwrap();
    b.add("steel-chest", P(5, 2), N, json!({})).unwrap();
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 4);
    assert_eq!(b.tunnels.len(), 2);
    assert!(b.tunnels.iter().any(|t| t.a == P(5, 1) && t.b == P(5, 3)));
    assert!(b
        .tunnels
        .iter()
        .any(|t| t.d == E && t.inside().any(|p| p == P(5, 2))));
}

#[test]
fn removing_an_obstruction_preserves_clearance_at_an_opened_tunnel() {
    let mut b = Board::default();
    loopback(&mut b, 2, TURBO, false);
    b.underground(P(6, 3), P(6, 6), S, 7).unwrap();
    b.reserved.insert(P(6, 5));
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 0);
    assert!(b.get(P(6, 4)).is_some());
    assert!(b.get(P(6, 5)).is_none());
}

fn offset_ports(kind: &str) -> Board {
    let mut b = Board::default();
    let id = b.port(P(0, 1), "iron-plate", false).unwrap();
    b.entities[id].attrs["belt_stack_size_override"] = json!(2);
    b.feeder_load.insert(P(0, 1), 0.5);
    for (p, d) in [
        (P(1, 1), E),
        (P(2, 1), S),
        (P(2, 2), S),
        (P(2, 3), E),
        (P(3, 3), E),
        (P(4, 3), E),
        (P(5, 3), E),
        (P(6, 3), N),
        (P(6, 2), E),
        (P(7, 2), E),
    ] {
        b.add(kind, p, d, json!({})).unwrap();
        b.tag(p, "iron-plate");
    }
    b.port(P(8, 2), "iron-plate", true).unwrap();
    b.add("steel-chest", P(1, 5), N, json!({})).unwrap();
    b.add("steel-chest", P(7, 5), N, json!({})).unwrap();
    b.add(BULK, P(4, 4), S, json!({})).unwrap();
    b
}

#[test]
fn sliding_both_interfaces_preserves_capacity_cargo_and_wires() {
    for kind in ["transport-belt", "fast-transport-belt", EXPRESS, TURBO] {
        let mut b = offset_ports(kind);
        let a = b
            .add("medium-electric-pole", P(4, 5), N, json!({}))
            .unwrap();
        let z = b
            .add("medium-electric-pole", P(5, 5), N, json!({}))
            .unwrap();
        b.wire(a, z, 5);
        assert_eq!(align(&mut b), 3);
        assert_eq!(align(&mut b), 0);
        assert_eq!((b.ports[0].0, b.ports[1].0), (P(0, 3), P(8, 3)));
        assert_eq!(b.feeder_load, BTreeMap::from([(P(0, 3), 0.5)]));
        let inlet = b.get(P(0, 3)).unwrap();
        assert_eq!(inlet.attrs["belt_stack_size_override"], 2);
        assert_eq!(inlet.attrs["filters"][0]["name"], "iron-plate");
        for x in 1..=7 {
            let e = b.get(P(x, 3)).unwrap();
            assert_eq!((e.name.as_str(), e.d), (kind, E));
            assert_eq!(e.cargo, ["iron-plate"]);
        }
        let [a, _, z, _] = b.wires[0];
        assert_eq!(b.entities[a - 1].pos, P(4, 5));
        assert_eq!(b.entities[z - 1].pos, P(5, 5));
    }
}

#[test]
fn a_shift_cannot_capture_a_side_feed_or_cross_a_pickup() {
    let mut b = offset_ports(TURBO);
    b.add(TURBO, P(1, 4), N, json!({})).unwrap();
    b.add(BULK, P(7, 1), N, json!({})).unwrap();
    assert_eq!(align(&mut b), 0);
    assert_eq!((b.ports[0].0, b.ports[1].0), (P(0, 1), P(8, 2)));
}

#[test]
fn signals_reservations_and_other_loaders_keep_their_slots() {
    let mut b = offset_ports(EXPRESS);
    let id = b.occ[&P(3, 3)];
    b.entities[id].attrs["control_behavior"] = json!({"circuit_read_hand_contents":true});
    assert_eq!(align(&mut b), 0);
    let mut b = offset_ports(EXPRESS);
    b.reserved.insert(P(1, 3));
    b.port(P(8, 3), "coal", true).unwrap();
    assert_eq!(align(&mut b), 0);
}

#[test]
fn all_parallel_extensions_stop_at_the_first_shared_column() {
    let mut b = Board::default();
    for y in [2, 5] {
        b.port(P(0, y), "iron-plate", false).unwrap();
        b.feeder_load.insert(P(0, y), 0.25);
        for x in 1..=10 {
            b.belt(P(x, y), E).unwrap();
        }
        b.port(P(11, y), "iron-plate", true).unwrap();
    }
    b.add(BULK, P(3, 1), N, json!({})).unwrap();
    b.add(BULK, P(8, 6), S, json!({})).unwrap();
    assert_eq!(trim_edges(&mut b), 8);
    assert_eq!(trim_edges(&mut b), 0);
    for &(p, _, out) in &b.ports {
        assert_eq!(p.0, if out { 9 } else { 2 });
        assert_eq!(b.get(p).unwrap().name, LOAD);
        if !out {
            assert_eq!(b.feeder_load[&p], 0.25);
        }
    }
}

#[test]
fn shortening_keeps_a_straight_meter_after_the_last_turn() {
    let mut b = Board::default();
    for (x, y, d) in [
        (6, 1, E),
        (7, 1, N),
        (7, 0, W),
        (6, 0, W),
        (5, 0, S),
        (5, 1, S),
        (5, 2, S),
        (5, 3, S),
        (5, 4, E),
        (6, 4, E),
        (7, 4, E),
    ] {
        b.belt(P(x, y), d).unwrap();
    }
    b.port(P(8, 4), "iron-plate", true).unwrap();
    assert!(shorten(&mut b, P(9, 6), &Rates::new()) > 0);
    assert_eq!(curved_meter(&b), None);
    assert_eq!(b.get(P(6, 4)).unwrap().d, E);
}

#[test]
fn a_single_side_feed_curves_the_meter_but_opposing_feeds_do_not() {
    let mut b = Board::default();
    b.belt(P(3, 1), S).unwrap();
    b.belt(P(3, 2), E).unwrap();
    b.port(P(4, 2), "iron-plate", true).unwrap();
    assert_eq!(curved_meter(&b), Some(P(3, 2)));
    b.belt(P(3, 3), N).unwrap();
    assert_eq!(curved_meter(&b), None);
}

#[test]
fn a_side_merge_keeps_one_straight_output_buffer() {
    let mut b = Board::default();
    for (p, d) in [
        (P(3, 1), S),
        (P(3, 3), N),
        (P(3, 2), E),
        (P(4, 2), E),
        (P(5, 2), E),
    ] {
        b.belt(p, d).unwrap();
    }
    b.port(P(6, 2), "iron-plate", true).unwrap();
    assert_eq!(trim_edges(&mut b), 1);
    assert_eq!(b.get(P(4, 2)).unwrap().d, E);
    assert_eq!(b.get(P(5, 2)).unwrap().name, LOAD);
}

#[test]
fn a_manhattan_path_can_still_lose_two_turns() {
    let mut b = Board::default();
    for (x, y, d) in [
        (2, 3, E),
        (3, 3, E),
        (4, 3, S),
        (4, 4, E),
        (5, 4, E),
        (6, 4, S),
        (6, 5, S),
        (6, 6, S),
    ] {
        b.belt(P(x, y), d).unwrap();
    }
    b.add(BULK, P(2, 2), N, json!({})).unwrap();
    b.add(BULK, P(7, 6), W, json!({})).unwrap();
    assert_eq!(shorten(&mut b, SIZE, &Rates::new()), 0);
    for x in 2..6 {
        assert_eq!(b.get(P(x, 3)).unwrap().d, E);
    }
    for y in 3..=6 {
        assert_eq!(b.get(P(6, y)).unwrap().d, S);
    }
    assert!(b.get(P(4, 4)).is_none());
}

#[test]
fn a_power_footprint_can_bury_a_surface_run_without_changing_lanes(){
    for tier in BeltTier::ALL {
        let mut b=Board::default();
        for x in 1..=12{
            b.add(tier.ground,P(x,3),E,json!({})).unwrap();
            for item in ["copper-plate","iron-plate"]{b.tag(P(x,3),item);}
        }
        b.add(BULK,P(1,2),N,json!({})).unwrap();
        b.add(BULK,P(12,4),N,json!({})).unwrap();
        let index=Corridors::new(&b).unwrap();
        let center=P(7,3);
        let cuts=square(center,2).collect::<BTreeSet<_>>();
        assert!(cuts.iter().filter(|p|p.1==3).all(|&p|index.allows(p)));
        let mut next=index.avoid(&cuts).unwrap();
        assert!(cuts.iter().all(|&p|next.get(p).is_none()));
        next.add(POLE,center,N,json!({})).unwrap();
        next.check_belt_spans().unwrap();
        let path=Segment::trace(&next,&Contacts::new(&next),Pin::new(P(1,3),E)).unwrap();
        assert_eq!(path.end,Pin::new(P(12,3),E));
        assert_eq!(path.kind,tier.ground);
        assert_eq!(path.cargo.len(),2);
        assert!(next.tunnels.iter().any(|t|t.layer==tier.layer && t.inside().any(|p|cuts.contains(&p))));
    }
}

#[test]
fn whole_belt_observers_lock_their_entire_run_against_pad_clearance(){
    let mut b=Board::default();
    loopback(&mut b,2,TURBO,false);
    b.entities[b.occ[&P(5,4)]].attrs=json!({"control_behavior":{"read_contents":true}});
    assert!(Corridors::new(&b).is_none());
}

#[test]
fn rerouting_a_turn_retains_its_arrival_at_the_downstream_contact(){
    let mut b=Board::default();
    loopback(&mut b,2,TURBO,false);
    let pins=Contacts::new(&b);
    let before=Segment::trace(&b,&pins,Pin::new(P(2,2),E)).unwrap();
    let index=Corridors::new(&b).unwrap();
    let removed=P(3,4);
    assert!(index.allows(removed));
    let next=index.avoid(&BTreeSet::from([removed])).unwrap();
    assert!(next.get(removed).is_none());
    let after=Segment::trace(&next,&Contacts::new(&next),before.start).unwrap();
    assert_eq!(after.end,before.end);
}

#[test]
fn the_output_and_power_cut_share_one_boundary(){
    let job=crate::plan::Job::parse(r#"{"spm":60,"power":{"pole":"medium-electric-pole"}}"#).unwrap();
    let mut b=Board::default();
    b.port(P(0,1),"iron-plate",false).unwrap();
    for x in 1..=12 {
        let p=P(x,1);
        b.belt(p,E).unwrap();b.tag(p,"iron-plate");
    }
    b.port(P(13,1),"iron-plate",true).unwrap();
    for x in [5,8]{
        b.add(BULK,P(x,2),N,json!({})).unwrap();
        b.add("steel-chest",P(x,3),N,json!({})).unwrap();
    }
    let first=b.add("medium-electric-pole",P(4,2),N,json!({})).unwrap();
    let last=b.add("medium-electric-pole",P(12,2),N,json!({})).unwrap();
    b.wire(first,last,5);
    assert!(contract(&b).is_none());
    let next=contract_grid(&b,&job,"nauvis").unwrap();
    assert!(next.bounds().1.0<14);
    assert_eq!(next.ports[1].0,P(10,0));
    assert!(next.entities.iter().any(Entity::is_pole));
    assert!(crate::import::check_edges(&next).is_ok());
    b.wire(first,last,1);
    assert!(contract_grid(&b,&job,"nauvis").is_none());
}

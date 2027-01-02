use super::*;
use crate::board::{E, N, P};
use crate::catalog::data;

#[test]
fn heat_cut_preserves_inserter_targets_and_one_based_wires() {
    let mut b = Board::default();
    for x in 0..8 {
        b.belt(P(x, 3), E).unwrap();
        b.tag(P(x, 3), "iron-plate");
    }
    let a = b.add(BULK, P(3, 4), N, json!({})).unwrap();
    let z = b
        .add("medium-electric-pole", P(3, 2), N, json!({}))
        .unwrap();
    b.wire(a, z, 1);
    let cuts = Crossings::new(&b, &BTreeSet::new());
    assert!(!cuts.allows(P(3, 3)));
    assert!(cuts.allows(P(2, 3)) && cuts.allows(P(4, 3)));
    let conflict = BTreeSet::from([P(2, 3), P(4, 3)]);
    let preferred = BTreeMap::from([(P(4, 3), 1)]);
    assert_eq!(cuts.conflicts(&conflict), BTreeSet::from([P(4, 3)]));
    assert_eq!(
        cuts.prioritized(&conflict, &preferred),
        BTreeSet::from([P(2, 3)])
    );
    let tree = BTreeSet::from([P(1, 3), P(5, 3)]);
    install(&mut b, &tree, &cuts).unwrap();
    assert_eq!(b.tunnels.len(), 2);
    assert_eq!(b.get(P(3, 3)).unwrap().cargo, ["iron-plate"]);
    assert!(b
        .tunnels
        .iter()
        .all(|t| t.inside().any(|p| tree.contains(&p))));
    let [a, _, z, _] = b.wires[0];
    assert_eq!(b.entities[a - 1].name, BULK);
    assert_eq!(b.entities[z - 1].name, "medium-electric-pole");
    for (i, e) in b.entities.iter().enumerate() {
        for p in e.tiles() {
            assert_eq!(b.occ[&p], i);
        }
    }
}

#[test]
fn cuts_respect_each_tier_and_parallel_tunnels() {
    for (name, layer, key) in [
        (TURBO, 1, "turbo"),
        (EXPRESS, 7, "express"),
        ("fast-transport-belt", 5, "fast"),
        ("transport-belt", 4, "basic"),
    ] {
        let mut b = Board::default();
        let width = data().belts[key].reach;
        for x in 0..=width + 1 {
            b.add(name, P(x, 3), E, json!({})).unwrap();
        }
        let mut tree = (1..width).map(|x| P(x, 3)).collect::<BTreeSet<_>>();
        let cuts = Crossings::new(&b, &BTreeSet::new());
        assert!(cuts.conflicts(&tree).is_empty());
        tree.insert(P(width, 3));
        assert_eq!(cuts.conflicts(&tree).len(), 1);
        tree.remove(&P(width, 3));
        install(&mut b, &tree, &cuts).unwrap();
        assert_eq!(b.tunnels[0].layer, layer);
        assert_eq!(b.tunnels[0].b, P(width, 3));
        let mut b = Board::default();
        b.underground(P(0, 0), P(5, 0), E, layer).unwrap();
        for x in 1..5 {
            b.add(name, P(x, 0), E, json!({})).unwrap();
        }
        assert!(!Crossings::new(&b, &BTreeSet::new()).allows(P(2, 0)));
    }
}

#[test]
fn terminal_and_merge_sites_remain_exposed() {
    let mut b = Board::default();
    for x in 1..=8 {
        b.belt(P(x, 3), E).unwrap();
    }
    b.belt(P(3, 4), N).unwrap();
    b.port(P(9, 3), "iron-plate", true).unwrap();
    let cuts = Crossings::new(&b, &BTreeSet::new());
    assert!(!cuts.allows(P(3, 3)) && !cuts.allows(P(8, 3)));
    assert!(cuts.allows(P(5, 3)));
}

#[test]
fn a_visible_hole_can_still_be_unreachable() {
    let mut b = Board::default();
    for p in rect(P(0, 0), P(5, 5)) {
        if p != P(2, 2) {
            b.add(BULK, p, N, json!({})).unwrap();
        }
    }
    assert!(!prepare(&mut b, 0));
}

#[test]
fn fuel_pickups_leave_the_used_edges_of_a_tower_conducting() -> Answer<()> {
    let job=Job::parse(include_str!("../../examples/aquilo.json"))?;
    let plan=crate::plan::for_layout(&job)?;
    let size=P(18,11);
    for trial in [3,4] {
        let mut b=Board::default();
        reserve(&mut b,size,&plan,trial,&job)?;
        let tower=b.entities.iter().find(|e|e.name==TOWER).unwrap().pos;
        let contact=tower.step(W,2);
        assert!(b.get(contact).is_none());
        let direction=(size.1/2-tower.1).signum();
        let alternate=paired(&b,size,direction).unwrap();
        assert_eq!(alternate.ports[0].0.1,tower.1+direction);
        perimeter::reserve(&mut b,size)?;
        assert_eq!(b.get(contact).unwrap().name,HEAT);
        let mut closed=coupling::close(&b,&plan)?;
        perimeter::bridge(&mut closed)?;
        assert!(perimeter::connected(&closed));
        assert_eq!(crate::report::metrics(&closed)["perimeter_tower_tiles"],3);
        assert_eq!(closed.bounds().1.1,size.1);
    }
    Ok(())
}

#[test]
fn paired_towers_keep_ports_contiguous_and_resolve_disconnected_nodes() {
    let mut b = Board::default();
    add_tower(&mut b, P(3, 4), 4, "solid-fuel").unwrap();
    let mut next = paired(&b, P(20, 15), 1).unwrap();
    assert_eq!(
        next.ports.iter().map(|(p, _, _)| *p).collect::<Vec<_>>(),
        [P(0, 5), P(0, 6)]
    );
    next.add(HEAT, P(5, 4), N, json!({})).unwrap();
    assert_eq!(finish(&mut next).unwrap()["sources"], 2);
    next.add(HEAT, P(9, 10), N, json!({})).unwrap();
    assert!(finish(&mut next).is_err());
}

#[test]
fn startup_accounts_for_heat_capacity_distance_and_burners() {
    let quick = compact::startup(5e6, 1, 1..=30);
    let long = compact::startup(5e6, 1, 1..=90);
    assert!(quick < long);
    assert!(compact::startup(5e6, 2, 1..=90) < long);
}

#[test]
fn power_budget_can_exceed_two_towers() {
    let w = super::tower_watts();
    assert_eq!(battery::count(w * 0.2, 1), 1);
    assert_eq!(battery::count(w, 2), 2);
    assert!(battery::count(w * 2.1, 2) > 2);
    assert!(battery::can_feed(6, "solid-fuel"));
    assert!(!battery::can_feed(40, "coal"));
}

#[test]
fn large_cold_flows_keep_shared_rows_on_the_dedicated_feed_trials() {
    let job =
        Job::parse(r#"{"surface":"aquilo","per_min":{"cryogenic-science-pack":28800}}"#).unwrap();
    let plan = crate::plan::for_layout(&job).unwrap();
    for trial in [2, 3] {
        let cells = crate::cell::build(&job, &plan, trial).unwrap();
        let devices = cells.iter().map(|c| c.count).sum::<usize>();
        assert!(cells.iter().any(|c| c.count > 1));
        assert!(cells.len() * 2 < devices);
    }
}

#[test]
fn distributed_and_stacked_towers_have_a_heated_feeder() {
    for (size, expected_xs) in [(P(81, 12), 5), (P(12, 26), 2)] {
        for trial in 0..2 {
            let mut b = Board::default();
            battery::reserve(&mut b, size, 5, trial, "solid-fuel").unwrap();
            let xs = b
                .entities
                .iter()
                .filter(|e| e.name == TOWER)
                .map(|e| e.pos.0)
                .collect::<BTreeSet<_>>();
            assert_eq!(xs.len(), expected_xs);
            assert_eq!(b.ports.len(), 2);
            assert_eq!(b.ports[0].0.distance(b.ports[1].0), 1);
            assert!(b.occ.keys().all(|&p| p.inside(size)));
            assert_eq!(b.wires.len(), 5);
            let fixed = b.clone();
            forest::refine(&mut b, &fixed, size).unwrap();
            let record = finish(&mut b).unwrap();
            assert_eq!(record["sources"], 5);
            assert_eq!(record["fuel"], "solid-fuel");
            assert!(b.entities.iter().all(|e| e.name != "heat-interface"));
        }
    }
}

#[test]
fn the_feeder_mirrors_to_a_vacant_edge() {
    let mut b = Board::default();
    b.add("pipe", P(5, 0), N, json!({})).unwrap();
    battery::reserve(&mut b, P(80, 24), 4, 0, "solid-fuel").unwrap();
    assert!(b.ports.iter().all(|(p, _, _)| p.1 >= 21));
    let before = b.entities.len();
    assert!(battery::reserve(&mut b, P(10, 9), 5, 1, "solid-fuel").is_err());
    assert_eq!(b.entities.len(), before);
}

#[test]
fn replacing_a_short_feed_keeps_production_wires_and_inlet_sites() {
    let mut b = Board::default();
    let size = P(70, 40);
    let fuel = "solid-fuel";
    add_tower(&mut b, P(3, 16), 17, fuel).unwrap();
    add_tower(&mut b, P(3, 19), 18, fuel).unwrap();
    let pin = P(0, 23);
    b.port(pin, "iron-plate", false).unwrap();
    let hand = b.add(BULK, P(20, 18), N, json!({})).unwrap();
    let pole = b
        .add("medium-electric-pole", P(20, 16), N, json!({}))
        .unwrap();
    b.wire(hand, pole, 1);
    let next = battery::rebuild(&b, size, &[], 0, 4).unwrap();
    assert_eq!(next.entities.iter().filter(|e| e.name == TOWER).count(), 4);
    assert_eq!(next.wires.len(), 5);
    let [a, _, z, _] = next.wires[0];
    assert_eq!(next.entities[a - 1].name, BULK);
    assert_eq!(next.entities[z - 1].name, "medium-electric-pole");
    assert_eq!(next.ports[2].0, pin);
    assert!(next.ports[..2].iter().all(|(_, k, _)| k == fuel));
    assert_eq!(b.wires.len(), 3);
}

#[test]
fn new_underground_mouths_can_trigger_an_additional_tower() {
    let quality = crate::quality::Quality {
        heating_towers: crate::quality::Grade::Normal,
        ..Default::default()
    };
    quality.build(Default::default(), || {
        let size = P(98, 64);
        let mut b = Board::default();
        for y in 0..12 {
            for x in 0..24 {
                b.beacon(P(9 + 3 * x, 10 + 4 * y)).unwrap();
            }
        }
        battery::reserve(&mut b, size, 3, 0, "solid-fuel").unwrap();
        assert_eq!(battery::required(&b), 3);
        for y in 0..3 {
            for x in 0..8 {
                b.underground(P(2 + 9 * x, 58 + y), P(5 + 9 * x, 58 + y), E, 1)
                    .unwrap();
            }
        }
        assert_eq!(battery::required(&b), 4);
        battery::augment(&mut b, size).unwrap();
        assert_eq!(b.entities.iter().filter(|e| e.name == TOWER).count(), 4);
        assert_eq!(b.wires.len(), 4);
        assert_eq!(b.ports.len(), 2);
    });
}

#[test]
fn shared_beacons_preserve_modules_circuits_and_reserved_contacts() {
    let mut base = Board::default();
    let mut row = Board::default();
    let offset = P(2, 6);
    let p = P(4, 2);
    base.beacon(p + offset).unwrap();
    let beacon = row.beacon(p).unwrap();
    let arm = row.add(BULK, P(4, 4), N, json!({})).unwrap();
    let pole = row
        .add("medium-electric-pole", P(5, 5), N, json!({}))
        .unwrap();
    row.wire(arm, pole, 1);
    assert!(can_overlap(&base, &row, offset));
    let mut mismatch = row.clone();
    mismatch.entities[beacon].attrs["quality"] = json!("uncommon");
    assert!(!can_overlap(&base, &mismatch, offset));
    mismatch = row.clone();
    mismatch.entities[beacon].attrs["items"] = json!([]);
    assert!(!can_overlap(&base, &mismatch, offset));
    mismatch = row.clone();
    mismatch.wire(beacon, pole, 1);
    assert!(!can_overlap(&base, &mismatch, offset));
    assert!(!can_overlap(&base, &row, offset + P(1, 0)));
    base.reserved.insert(P(4, 4) + offset);
    assert!(!can_overlap(&base, &row, offset));
    base.reserved.clear();
    append_shared(&mut base, &row, offset).unwrap();
    assert_eq!(base.entities.len(), 3);
    assert_eq!(base.wires, [[2, 1, 3, 1]]);
    assert_eq!(base.entities[1].name, BULK);
    assert_eq!(
        base.get(p + offset).unwrap().attrs,
        row.entities[beacon].attrs
    );
}

#[test]
fn neighboring_cold_rows_share_their_common_beacon_strip() {
    let quality = crate::quality::Quality {
        heating_towers: crate::quality::Grade::Normal,
        ..Default::default()
    };
    quality.build(Default::default(), || {
        let job = Job::parse(r#"{"surface":"aquilo","raw":["ice","lithium-plate","fluoroketone-cold"],"per_min":{"cryogenic-science-pack":28800}}"#)
            .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let trial = (0..16).find(|&i| spacing(i) == Spacing::Shared).unwrap();
        let cells = crate::cell::build(&job, &plan, trial).unwrap();
        let nominal = cells
            .iter()
            .flat_map(|c| &c.board.entities)
            .filter(|e| e.name == BEACON)
            .count();
        let draft = crate::floor::place(&job, &plan, &cells, trial).unwrap();
        let real = draft.b.entities.iter().filter(|e| e.name == BEACON).count();
        assert!(real < nominal);
        for (c, &offset) in cells.iter().zip(&draft.offsets) {
            for e in c.board.entities.iter().filter(|e| e.name == BEACON) {
                let installed = draft.b.get(e.pos + offset).unwrap();
                assert_eq!(installed.name, BEACON);
                assert_eq!(installed.attrs, e.attrs);
                assert_eq!(installed.pos, e.pos + offset);
            }
        }
    });
}

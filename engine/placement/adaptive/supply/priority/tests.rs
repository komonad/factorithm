use super::super::{compress, Contacts};
use super::*;
use crate::board::{E, EXPRESS, N, P, S, W};
use crate::plan::{self, Job};

fn example() -> Plan {
    let job = Job::parse(
        &json!({
            "per_min":{"electronic-circuit":3600},
            "raw":["iron-plate","copper-cable"],
            "buildings":{"electronic-circuit":"assembling-machine-3"},
            "quality":{"inserters":"legendary"},
            "beacons":false, "machine_modules":false,
        })
        .to_string(),
    )
    .unwrap();
    plan::for_layout(&job).unwrap()
}

// The mixed belt serves two output networks. Three upstream consumers can
// draw 27 crafts/s. The downstream pair needs 10 of the 30 available crafts/s.
fn fixture(relief: f64) -> (Board, Model) {
    let mut b = Board::default();
    b.underground(P(3, 0), P(6, 0), E, 7).unwrap();
    b.belt(P(4, 0), W).unwrap();
    for x in [0, 1, 2, 3, 6, 7, 8] {
        if b.get(P(x, 0)).is_none() {
            b.add(EXPRESS, P(x, 0), E, json!({})).unwrap();
        }
        b.tag(P(x, 0), "iron-plate|copper-cable");
    }
    let mut machines = Vec::new();
    for (x, capacity, net) in [
        (0, 10., 0),
        (2, 9., 0),
        (3, 8., 0),
        (6, 8., 1),
        (8, 9., 1),
        (-2, relief, 0),
    ] {
        let mut contacts = Contacts::default();
        if x >= 0 {
            let hand = b.add(BULK, P(x, 1), N, json!({})).unwrap();
            for item in ["copper-cable", "iron-plate"] {
                b.tag(P(x, 1), item);
            }
            contacts.feed.push(hand);
        }
        machines.push(Machine {
            op: 0,
            capacity,
            contacts,
            signature: vec![(net, (-1f64).to_bits())],
            column: 0,
        });
    }
    (b, compress(machines, vec![(23., 0.), (10., 0.)], 1., vec![]).unwrap())
}

#[test]
fn an_opposed_belt_inside_a_tunnel_does_not_feed_the_mixed_lane() {
    let plan = example();
    let (mut b, mut model) = fixture(4.);
    plan.quality.build(plan.modules, || {
        let edits = proposals(&b, &plan, &mut model);
        assert_eq!(edits.len(), 1);
        let (_, edit) = &edits[0];
        assert_eq!(edit.pickup, [2, 1]);
        assert_eq!(edit.batch, 1);
        assert!((edit.downstream_min_s - 10.).abs() < EPS);
        assert!((edit.belt_crafts_s - 30.).abs() < EPS);
        assert!(edit.upstream_peak_s + edit.downstream_min_s <= edit.belt_crafts_s);
        assert!(model.fraction().unwrap() >= 1. - EPS);
        let mut loads = json!([]);
        let mut model = fixture(4.).1;
        assert!(reserve(&mut b, &plan, &mut model, &mut loads).is_empty());
        assert!(b
            .get(P(2, 1))
            .unwrap()
            .attrs
            .get("override_stack_size")
            .is_none());
    });
}

#[test]
fn scarce_relief_and_ambiguous_or_controlled_pickups_preserve_the_settings() {
    let plan = example();
    plan.quality.build(plan.modules, || {
        let (b, mut model) = fixture(1.);
        let before = model.limits.clone();
        assert!(proposals(&b, &plan, &mut model).is_empty());
        assert_eq!(model.limits, before);
        let (mut b, mut model) = fixture(4.);
        for x in [0, 2, 3] {
            let id = b.occ[&P(x, 1)];
            b.entities[id].attrs["control_behavior"] = json!({});
        }
        assert!(proposals(&b, &plan, &mut model).is_empty());
        let (mut b, mut model) = fixture(4.);
        b.belt(P(1, -1), S).unwrap();
        assert!(proposals(&b, &plan, &mut model).is_empty());
    });
}

use super::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn split(direction: u8, shortages: [i32; 2]) -> (Board, Value) {
    let mut b = Board::default();
    let left = P(12, 13);
    let right = left.step(direction + 1, 1);
    let anchor = P(left.0.max(right.0), left.1.max(right.1));
    b.add("turbo-splitter", anchor, direction, json!({}))
        .unwrap();
    b.tag(anchor, "iron-plate");
    let mut machines = Vec::new();
    for (index, start) in [left, right].into_iter().enumerate() {
        let end = start.step(direction, 4);
        b.underground(
            start.step(direction, 1),
            end,
            direction,
            if index == 0 { 1 } else { 7 },
        )
        .unwrap();
        for p in [start.step(direction, 1), end] {
            b.tag(p, "iron-plate");
        }
        let outward = (direction + if index == 0 { 3 } else { 1 }) % 4;
        b.add(BULK, end.step(outward, 1), (outward + 2) % 4, json!({}))
            .unwrap();
        let pos = end.step(outward, 3);
        let id = b.add("assembling-machine-3", pos, N, json!({})).unwrap();
        b.entities[id].recipe = "iron-gear-wheel".into();
        b.tag(pos, "iron-gear-wheel");
        let n = shortages[index];
        machines.push(
            json!({"position":{"x":pos.0 as f64+0.5,"y":pos.1 as f64+0.5},
            "states":{"item_ingredient_shortage":n},"lacking":{"iron-plate":n}}),
        );
    }
    (b, json!({"machines":machines}))
}

#[test]
fn fork_priority_obeys_direction_across_both_underground_tiers() {
    let deficits = BTreeSet::from(["iron-gear-wheel".to_string()]);
    for d in [N, E, S, W] {
        for (observed, expected) in [([500, 250], "left"), ([25, 200], "right")] {
            let (mut b, case) = split(d, observed);
            let winner = priority::choose(&b, &case, &deficits).unwrap();
            assert_eq!(winner.output_priority, expected);
            assert_eq!(winner.shortage_ticks, observed.map(|n| n as u64));
            winner.apply(&mut b).unwrap();
            assert!(priority::choose(&b, &case, &deficits).is_none());
            assert!(winner.apply(&mut b).is_err());
        }
    }
}

#[test]
fn priority_needs_an_imbalance_related_to_the_missing_output() {
    let (b, mut case) = split(E, [150, 150]);
    let deficits = BTreeSet::from(["iron-gear-wheel".to_string()]);
    assert!(priority::choose(&b, &case, &deficits).is_none());
    case["machines"][0]["lacking"]["iron-plate"] = json!(1);
    assert!(priority::choose(&b, &case, &BTreeSet::from(["copper-plate".to_string()])).is_none());
    assert!(priority::choose(&b, &case, &deficits).is_some());
    case["machines"][0]["states"]["full_output"] = json!(600);
    assert!(priority::choose(&b, &case, &deficits).is_none());
}

#[test]
fn a_backed_up_parallel_outlet_does_not_mask_the_starved_producers() {
    let (mut b, mut case) = split(E, [320, 0]);
    let item = "iron-gear-wheel";
    let deficits = BTreeSet::from([item.to_owned()]);
    let mut outputs = Vec::new();
    for (i, row) in case["machines"].as_array().unwrap().iter().enumerate() {
        let pos = &row["position"];
        let p = P(
            pos["x"].as_f64().unwrap() as i32,
            pos["y"].as_f64().unwrap() as i32,
        );
        b.add(BULK, p.step(E, 2), W, json!({})).unwrap();
        let out = p.step(E, 3);
        b.port(out, item, true).unwrap();
        outputs.push(json!({"name":item,"passed":i==1,"position":{"x":out.0 as f64+0.5,"y":out.1 as f64+0.5}}));
    }
    case["outputs"] = json!(outputs);
    case["machines"][1]["states"]["full_output"] = json!(700);
    let shift = priority::choose(&b, &case, &deficits).unwrap();
    assert_eq!(shift.shortage_ticks, [320, 0]);
    assert_eq!(shift.output_priority, "left");
    case["outputs"][0]["passed"] = json!(true);
    case["outputs"][1]["passed"] = json!(false);
    assert!(priority::choose(&b, &case, &deficits).is_none());
}

fn delivery(b: &mut Board, y: i32) -> Value {
    let t = Tail {
        drop: P(4, y),
        forward: E,
        toward: N,
    };
    for dx in -2..=2 {
        b.belt(t.point(dx, 0), if dx == 2 { N } else { E }).unwrap();
    }
    b.add(STACK, t.point(0, 1), N, json!({})).unwrap();
    b.belt(t.point(2, 1), E).unwrap();
    let exit = t.point(3, 1);
    b.port(exit, "iron-gear-wheel", true).unwrap();
    b.tails.push(t);
    json!({"name":"iron-gear-wheel","position":{"x":exit.0 as f64+0.5,"y":exit.1 as f64+0.5},"passed":true})
}

#[test]
fn successive_repairs_restore_the_earlier_priority_and_only_the_deficient_ports() {
    let (mut base, mut case) = split(E, [90, 0]);
    let a = delivery(&mut base, 30);
    let b = delivery(&mut base, 36);
    // The first tail draws gears from the iron-starved side of the fork.
    base.add(BULK, P(16, 8), S, json!({})).unwrap();
    for x in 2..=16 {
        base.belt(P(x, 7), W).unwrap();
    }
    for y in 7..30 {
        base.belt(P(1, y), S).unwrap();
    }
    base.belt(P(1, 30), E).unwrap();
    case["outputs"] = json!([a, b]);
    case["outputs"][0]["passed"] = json!(false);
    let mut feedback = json!({"cases":[case],"strict":true});
    let mut board = base.clone();
    let first = repair(&mut board, &Value::Null, &feedback)
        .unwrap()
        .unwrap();
    assert_eq!(first["kind"], "priority");
    let next = repair(&mut base.clone(), &first, &feedback)
        .unwrap()
        .unwrap();
    assert_eq!(next["changes"][1]["outlet"], json!([7, 29]));
    feedback["cases"][0]["outputs"][0]["passed"] = json!(true);
    feedback["replicas"] = json!({"validation":{"defects":[{"item":"iron-gear-wheel","plot":1}]},
        "plots":[{"outputs":[{"item":"iron-gear-wheel","target":2,"samples":[2,2]},
                             {"item":"iron-gear-wheel","target":2,"samples":[1,3]}]}]});
    let mut rebuilt = base.clone();
    let last = repair(&mut rebuilt, &next, &feedback).unwrap().unwrap();
    assert_eq!(last["kind"], "combined");
    assert_eq!(last["changes"][2]["replicas"], json!([1]));
    assert_eq!(last["changes"][2]["outlet"], json!([7, 35]));
    assert_eq!(rebuilt.tunnels.len(), base.tunnels.len() + 2);
    assert!(repair(&mut base, &last, &feedback).unwrap().is_none());
}

#[test]
fn occupied_machine_face_keeps_a_buffer_on_the_discharge_lane() -> Answer<()> {
    for d in [E, N, S, W] {
        let drop = P(10, 10);
        let toward = (d + 3) % 4;
        for tunnel in [true, false] {
            let mut b = Board::default();
            let first = drop.step(d, -3);
            if tunnel {
                b.underground(first, drop, d, 1)?;
            } else {
                for i in 0..=3 {
                    b.belt(first.step(d, i), d)?;
                }
            }
            b.add(STACK, drop.step(toward, 1), toward, json!({}))?;
            let socket = drop.step(d, -2).step(toward, 1);
            b.pipe(socket, "water")?;
            let pin = Pin::new(drop, d);
            assert!(Tail::find(&b, pin).is_none());
            let (t, span) = Tail::outside(&b, pin).unwrap();
            let end = t.spill(&mut b, "iron-plate", span)?;
            assert_eq!(b.tunnels.len(), 1);
            let path = &b.tunnels[0];
            assert_eq!(path.a, if tunnel { first } else { drop.step(d, -1) });
            assert_eq!(path.b, drop.step(d, 1));
            assert_eq!(b.get(socket).unwrap().name, "pipe");
            assert_eq!(b.get(drop).unwrap().d, toward ^ 2);
            assert_eq!(b.get(end.p.step(toward, -1)).unwrap().d, toward);
            assert_eq!(b.get(end.p).unwrap().d, d);
            assert_eq!(b.get(path.b).unwrap().attrs["type"], "output");
        }
    }
    Ok(())
}

#[test]
fn discharge_respects_tunnel_reach_and_reserved_contacts() -> Answer<()> {
    let mut b = Board::default();
    let drop = P(12, 10);
    b.add(STACK, drop.step(N, 1), N, json!({}))?;
    let pin = Pin::new(drop, E);
    let reach = BeltTier::by_layer(1).unwrap().reach();
    b.underground(drop.step(W, reach), drop, E, 1)?;
    assert!(Tail::outside(&b, pin).is_none());
    let mut b = Board::default();
    b.add(STACK, drop.step(N, 1), N, json!({}))?;
    b.underground(drop.step(W, reach - 1), drop, E, 1)?;
    b.reserved.insert(drop.step(S, 1));
    assert!(Tail::outside(&b, pin).is_none());
    Ok(())
}

#[test]
fn side_load_lands_after_the_last_fluid_socket() -> Answer<()> {
    let mut b = Board::default();
    let drop = P(3, 0);
    b.underground(P(0, 0), drop, E, 1)?;
    b.add(STACK, P(3, -1), N, json!({}))?;
    b.pipe(P(5, 0), "water")?;
    let (tail, span) = Tail::outside(&b, Pin::new(drop, E)).unwrap();
    let pin = tail.spill(&mut b, "iron-plate", span)?;
    assert_eq!(b.tunnels[0].b, P(6, 0));
    assert_eq!(pin.p, P(7, 0));
    assert_eq!(b.get(P(7, 1)).unwrap().d, N);
    Ok(())
}

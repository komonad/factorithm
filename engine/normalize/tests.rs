use super::*;
fn sample() -> Value {
    json!({"blueprint":{"label":"test","entities":[
        {"entity_number":1,"name":BEACON,"position":{"x":5.5,"y":5.5}},
        {"entity_number":21,"name":BEACON,"position":{"x":9.5,"y":6.5}},
        {"entity_number":5,"name":POLE,"position":{"x":7,"y":2}},
        {"entity_number":6,"name":"assembling-machine-3","position":{"x":7.5,"y":10.5}},
        {"entity_number":8,"name":TURBO,"position":{"x":2.5,"y":4.5}},
        {"entity_number":9,"name":TURBO,"position":{"x":12.5,"y":4.5}}
    ]}})
}

#[test]
fn restores_preview_and_revokes_only_changed_evidence() {
    let doc = sample();
    let mut a = regularize(&json!(exchange::encode(&doc)), 0).unwrap();
    a["verified"] = json!(true);
    a["measurement"] = json!({"passed":true});
    a["layout"]["entities"][4][10] = json!(["iron-plate"]);
    let unchanged = regularize(&a, 0).unwrap();
    assert_eq!(unchanged["verified"], true);
    assert_eq!(unchanged["blueprint"], a["blueprint"]);
    let changed = regularize(&a, 3).unwrap();
    assert_eq!(changed["verified"], false);
    assert!(changed.get("measurement").is_none());
    assert_eq!(
        changed["layout"]["entities"][4][10],
        a["layout"]["entities"][4][10]
    );
    assert_eq!(changed["metrics"]["beacon_touching"], 1);
    assert_eq!(changed["normalization"]["before"]["beacon_stagger"], 1);
    assert_eq!(changed["normalization"]["after"]["beacon_stagger"], 0);
    let raw = exchange::decode(changed["blueprint"].as_str().unwrap()).unwrap();
    let b = board(&raw).unwrap();
    assert_eq!(raw["blueprint"]["label"], "test");
    for e in &b.entities[..2] {
        assert_eq!(fields(&b)[&e.pos].machines, vec![3]);
    }
    assert_eq!(regularize(&raw, 3).unwrap()["normalization"]["moved"], 0);
}

#[test]
fn wired_and_unpowered_sites_are_fixed() {
    let mut doc = sample();
    doc["blueprint"]["wires"] = json!([[1, 1, 21, 1]]);
    assert_eq!(regularize(&doc, 3).unwrap()["normalization"]["moved"], 0);
    doc["blueprint"]["wires"] = json!([]);
    doc["blueprint"]["entities"]
        .as_array_mut()
        .unwrap()
        .remove(2);
    assert_eq!(regularize(&doc, 3).unwrap()["normalization"]["moved"], 0);
    let platform = json!({"surface":"space-platform","blueprint":exchange::encode(&doc)});
    let moved = regularize(&platform, 3).unwrap();
    assert_eq!(moved["metrics"]["beacon_touching"], 1);
    assert_eq!(moved["metrics"]["construction_missing"], 0);
    assert!(regularize(&json!({"blueprint_book":{}}), 3).is_err());
}

#[test]
fn outlets_remain_bound_to_the_declared_products() {
    let mut doc = sample();
    doc["blueprint"]["entities"].as_array_mut().unwrap().push(
        json!({"entity_number":51,"position":{"x":13.5,"y":7.5},"name":LOAD,"type":"input","direction":4})
    );
    let a = json!({"blueprint":exchange::encode(&doc),"verified":true,"verification":{"passed":true},
        "ports":[{"x":11.5,"y":6.5,"role":"output","item":"iron-gear-wheel"}]});
    let result = regularize(&a, 3).unwrap();
    assert!(result["normalization"]["moved"].as_u64().unwrap() > 0);
    assert_eq!(result["ports"], a["ports"]);
    assert_eq!(result["verified"], false);
    assert!(result.get("verification").is_none());
}

#[test]
fn odd_and_even_supply_squares_preserve_all_grid_contacts() {
    for (pole, quality, x, y, low, high) in [
        ("small-electric-pole", "normal", 7.5, 4.5, 3, 3),
        ("medium-electric-pole", "rare", 7.5, 4.5, 6, 6),
        ("big-electric-pole", "epic", 7., 3., 6, 5),
        (POLE, "normal", 7., 2., 10, 9),
        (POLE, "legendary", 7., 2., 15, 14),
    ] {
        let mut doc = sample();
        doc["blueprint"]["entities"][2] =
            json!({"entity_number":5,"name":pole,"quality":quality,"position":{"x":x,"y":y}});
        let b = board(&doc).unwrap();
        let f = fields(&b);
        let q = b.entities[2].pos;
        for dx in -low - 1..=high + 1 {
            assert_eq!(
                f.get(&(q + P(dx, 0))).is_some_and(|v| !v.grids.is_empty()),
                (-low..=high).contains(&dx)
            );
        }
        let out = regularize(&doc, 3).unwrap();
        let after = board(&exchange::decode(out["blueprint"].as_str().unwrap()).unwrap()).unwrap();
        for (old, new) in b.entities.iter().zip(after.entities).take(2) {
            assert!(f[&old.pos] == f[&new.pos]);
        }
        assert_eq!(out["normalization"]["after"]["beacon_stagger"], 0);
    }
}

#[test]
fn copper_connectivity_and_heat_contacts_limit_site_exchanges() {
    let mut doc = sample();
    let rows = doc["blueprint"]["entities"].as_array_mut().unwrap();
    rows.push(
        json!({"entity_number":44,"name":"small-electric-pole","position":{"x":3.5,"y":5.5}}),
    );
    rows.push(json!({"entity_number":45,"name":HEAT,"position":{"x":5.5,"y":7.5}}));
    let b = board(&doc).unwrap();
    let f = fields(&b);
    assert_eq!(f[&P(5, 5)].grids.len(), 2);
    assert_eq!(f[&P(5, 5)].heat.len(), 1);
    assert_eq!(f[&P(3, 5)].heat.len(), 1);
    assert!(choices(&b, 3, false)[0]
        .options
        .iter()
        .all(|p| f[p] == f[&P(5, 5)]));
    doc["blueprint"]["wires"] = json!([[44, 5, 5, 5]]);
    let shared = board(&doc).unwrap();
    assert_eq!(fields(&shared)[&P(5, 5)].grids.len(), 1);
}

#[test]
fn keeps_original_surface_obstruction() {
    let mut doc = sample();
    let rows = doc["blueprint"]["entities"].as_array_mut().unwrap();
    for (i, y, side) in [(10, 3.5, "input"), (11, 7.5, "output")] {
        rows.push(json!({"entity_number":i,"name":"underground-belt","position":{"x":4.5,"y":y},"direction":8,"type":side}));
    }
    let changed = regularize(&doc, 3).unwrap();
    let raw = exchange::decode(changed["blueprint"].as_str().unwrap()).unwrap();
    let b = board(&raw).unwrap();
    assert!(b.tunnels[0]
        .inside()
        .any(|t| b.get(t).is_some_and(|e| e.name == BEACON)));
}

#[test]
fn generated_rows_straighten_redundant_beacon_offsets() {
    let job = r#"{
        "per_min":{"automation-science-pack":14400},
        "raw":["iron-gear-wheel","copper-plate"],
        "design":{"shared":true},"attempts":1,"seed":0
    }"#;
    let result: Value = serde_json::from_str(&crate::generate(job).unwrap()).unwrap();
    let m = &result["metrics"];
    assert_eq!(m["beacon_stagger"], 0);
    assert!(m["beacon_joins"].as_u64().unwrap() >= 18);
    assert!(m["area"].as_u64().unwrap() <= 49 * 13);
    assert!(m["beacons"].as_u64().unwrap() <= 24);
}

#[test]
fn replay_applies_beacon_passes_before_scoring() {
    let job = r#"{
        "per_min":{"automation-science-pack":28800},
        "raw":["iron-gear-wheel","copper-plate"],
        "design":{"shared":true},"attempts":1,"seed":7
    }"#;
    let original: Value = serde_json::from_str(&crate::generate(job).unwrap()).unwrap();
    let regular = regularize(&original, 3).unwrap();
    assert!(regular["normalization"]["moved"].as_u64().unwrap() > 0);
    assert!(
        regular["metrics"]["beacon_run_score"].as_u64()
            >= original["metrics"]["beacon_run_score"].as_u64()
    );
    let replay = &regular["search"]["replay"];
    assert_eq!(replay["beacon_passes"], json!([3]));
    let mut order: Value = serde_json::from_str(job).unwrap();
    order
        .as_object_mut()
        .unwrap()
        .extend(replay.as_object().unwrap().clone());
    order["constraints"] = json!({"min_beacon_joins": regular["metrics"]["beacon_joins"]});
    let result: Value =
        serde_json::from_str(&crate::generate(&order.to_string()).unwrap()).unwrap();
    assert!(result["blueprint"] == regular["blueprint"]);
    assert_eq!(result["metrics"], regular["metrics"]);
    assert_eq!(result["search"]["replay"], *replay);
    assert_eq!(
        regularize(&regular, 0).unwrap()["search"]["replay"],
        *replay
    );
    order["beacon_passes"] = json!([17]);
    assert!(crate::generate(&order.to_string()).is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn matched_choices_preserve_the_envelope_and_electrical_service() {
    let mut doc=sample();
    let m=beacon_choices(&doc).unwrap();
    assert_eq!(m["original"]["beacon_stagger"],1);
    assert!(m["alternatives"].as_array().unwrap().iter().any(|v|
        v["metrics"]["beacon_order"]==100. && v["metrics"]["beacon_stagger"]==0));
    doc["blueprint"]["entities"].as_array_mut().unwrap().remove(2);
    assert_eq!(beacon_choices(&doc).unwrap()["alternatives"],json!([]));
}

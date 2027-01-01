use super::*;

fn two_products() -> Value {
    json!({
      "per_min":{"automation-science-pack":360, "logistic-science-pack":240},
      "raw":["iron-plate","copper-plate"], "attempts":1, "seed":8,
      "floor":{"regions":{"count":4,"span":76,"trial":0,"utilization":1,"aisle":5}},
      "constraints":{"minimum_input_belts":true,"construction":"connected"}
    })
}

fn generate(source: &Value) -> Value {
    serde_json::from_str(&crate::generate(&source.to_string()).unwrap()).unwrap()
}

#[test]
fn geometry_is_chosen_from_the_plan_and_respects_explicit_floors() {
    let mut source = two_products();
    source.as_object_mut().unwrap().remove("floor");
    let job = Job::parse(&source.to_string()).unwrap();
    let mut plan = crate::plan::for_layout(&job).unwrap();
    assert!(!use_regions(&job, &plan, 0));
    let op = &mut plan.processes[0];
    op.runs_s = op.capacity(job.towers) * fabric::GRID_TILES as f64 / 20.;
    assert!(use_regions(&job, &plan, 0));
    let a = propose(&job, &plan, 0);
    let z = propose(&job, &plan, 1);
    assert!(a.count >= 2 && a.count % 2 == 0 && z.count != a.count);
    let panel = divide(&plan, a.count);
    for (op, scaled) in plan.processes.iter().zip(&panel.processes) {
        assert!((op.runs_s - scaled.runs_s * f64::from(a.count)).abs() < 1e-8);
        assert_eq!(op.machine, scaled.machine);
    }
    let mut fixed = job.clone();
    fixed.floor.insert("gap".into(), json!(3));
    assert!(!use_regions(&fixed, &plan, 0));
    let mut narrow = job;
    narrow.max_interface = Some(1);
    assert!(!use_regions(&narrow, &plan, 0));
}

#[test]
fn constrained_search_explains_the_panel_budget() {
    let mut source = two_products();
    source["constraints"]["max_interface_width"] = json!(41);
    source["floor"]["regions"]["span"] = json!(9);
    let job = Job::parse(&source.to_string()).unwrap();
    let plan = crate::plan::for_layout(&job).unwrap();
    let err = build(&job, &plan, 0, |_, _, _| Err("route failure".into()))
        .err()
        .unwrap();
    for part in ["41 格", "4 区", "9 格", "route failure", "最大宽度"] {
        assert!(err.contains(part), "{err}");
    }
}

#[test]
fn fluid_feeds_leave_splitter_input_clearances_unoccupied() {
    let mut source = two_products();
    source["per_min"] = json!({"plastic-bar":600});
    source["raw"] = json!(["coal", "petroleum-gas"]);
    let output = generate(&source);
    let ports = output["ports"].as_array().unwrap();
    let fluids = ports
        .iter()
        .filter(|p| p["item"] == "petroleum-gas")
        .count();
    assert_eq!(fluids, 1);
    assert_eq!(output["metrics"]["input_belts"], 1);
}

#[test]
fn assembled_bounds_and_replay_are_whole_plant_constraints() {
    let mut source = two_products();
    source["floor"]["regions"]["count"] = json!(6);
    let original = generate(&source);
    assert_eq!(
        original["search"]["replay"]["floor"]["regions"]["transverse"],
        true
    );
    let m = &original["metrics"];
    let ports = original["ports"].as_array().unwrap();
    assert_eq!(m["input_belts"], 2);
    assert_eq!(ports.len(), 4);
    assert_eq!(original["outputs_s"]["automation-science-pack"], 6.);
    assert_eq!(original["outputs_s"]["logistic-science-pack"], 4.);
    assert!(m["roboports"].as_u64().unwrap() > 1);
    for load in original["loads"].as_array().unwrap() {
        assert_eq!(load["machines"].as_u64().unwrap() % 6, 0);
    }
    for (k, v) in original["search"]["replay"].as_object().unwrap() {
        source[k] = v.clone();
    }
    assert_eq!(generate(&source)["blueprint"], original["blueprint"]);
    for (name, metric) in [
        ("max_interface_width", "height"),
        ("max_depth", "width"),
        ("max_area", "area"),
    ] {
        let mut limited = source.clone();
        limited["best_effort"] = json!(false);
        limited["constraints"][name] = json!(m[metric].as_u64().unwrap() - 1);
        assert!(crate::generate(&limited.to_string()).is_err(), "{name}");
    }
}

#[test]
fn invalid_partition_bounds_are_rejected_before_placement() {
    for (name, bad) in [
        ("count", json!(3)),
        ("count", json!(0)),
        ("count", json!(1000000)),
        ("span", json!(1)),
        ("aisle", json!(0)),
        ("guide", json!(2)),
        ("utilization", json!(0)),
    ] {
        let mut source = two_products();
        source["floor"]["regions"][name] = bad;
        let job = Job::parse(&source.to_string()).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        assert!(build(&job, &plan, 0, |_, _, _| panic!(
            "invalid partition reached solver"
        ))
        .is_err());
    }
}

#[test]
fn outlet_capacity_is_checked_per_side_of_each_merge() {
    let source = two_products();
    let job = Job::parse(&source.to_string()).unwrap();
    let mut plan = crate::plan::for_layout(&job).unwrap();
    let mut b = Board::default();
    b.belt(P(2, 1), E).unwrap();
    b.belt(P(7, 10), E).unwrap();
    b.port(P(0, 1), "iron-plate", false).unwrap();
    for (i, k) in plan.outputs_s.keys().enumerate() {
        b.port(P(8, 3 + 3 * i as i32), k, true).unwrap();
    }
    let part = tile(b).unwrap();
    for v in plan.outputs_s.values_mut() {
        *v = 360.;
    }
    let runs = collect::Runs::new(&part, &plan, 4).unwrap();
    let size = P(part.size.0 + runs.room(), 4 * 12);
    let mut board = Board::default();
    runs.build(&mut board, &part, size, 12, 0).unwrap();
    assert_eq!(board.ports.len(), 4);
    for (p, _, out) in board.ports {
        assert!(out);
        assert_eq!(p.0, size.0 - 1);
    }
    for v in plan.outputs_s.values_mut() {
        *v = 481.;
    }
    assert!(collect::Runs::new(&part, &plan, 4).is_err());
}

#[test]
fn independent_panels_keep_each_feeder_and_meet_the_aggregate_demand() {
    let mut source = two_products();
    source["floor"]["regions"]["independent"] = json!(true);
    let original = generate(&source);
    assert_eq!(original["outputs_s"]["automation-science-pack"], 6.);
    assert_eq!(original["outputs_s"]["logistic-science-pack"], 4.);
    assert_eq!(original["metrics"]["input_belts"], 8);
    assert!(original["metrics"]["connected_supply"].as_f64().is_some_and(|q| q + crate::plan::EPS >= 1.));
    assert!(original["search"]["violations"].as_array().unwrap().iter().any(|v|v["key"]=="minimum_input_belts"));
    source.as_object_mut().unwrap().extend(original["search"]["replay"].as_object().unwrap().clone());
    let replay = generate(&source);
    assert_eq!(replay["blueprint"], original["blueprint"]);
}

#[test]
fn independent_rows_preserve_panel_settings_in_the_replay() {
    let mut source = two_products();
    source["seed"] = json!(1);
    source["first_route"] = json!("free");
    source["beacons"] = json!(false);
    source["design"] = json!({"shared":false});
    source["floor"]["regions"]["independent"] = json!(true);
    source["floor"]["gap"] = json!(4);
    source["floor"]["aisle"] = json!(4);
    let board = generate(&source);
    let witness = &board["search"]["replay"];
    assert_eq!(witness["design"]["shared"], false);
    assert_eq!(witness["floor"]["gap"], 4);
    source.as_object_mut().unwrap().extend(witness.as_object().unwrap().clone());
    assert_eq!(generate(&source)["blueprint"], board["blueprint"]);
}

#[test]
fn partitioned_parallel_rows_preserve_rates_and_repeatability() {
    let mut source: Value =
        serde_json::from_str(include_str!("../../../examples/rocket-90.json")).unwrap();
    for rate in source["per_min"].as_object_mut().unwrap().values_mut() {
        *rate = json!(rate.as_f64().unwrap() * 1.5);
    }
    source["attempts"] = json!(1);
    source["effort"] = json!("first");
    let board = generate(&source);
    let witness = &board["search"]["replay"];
    let regions = &witness["floor"]["regions"];
    assert_eq!(regions["independent"], true);
    assert_eq!(regions["utilization"], source["utilization"]);
    assert!(witness["floor"]["parallel_rows"].is_object());
    for (item, rate) in source["per_min"].as_object().unwrap() {
        assert!((board["outputs_s"][item].as_f64().unwrap() * 60. - rate.as_f64().unwrap()).abs() < crate::plan::EPS);
    }
    source.as_object_mut().unwrap().extend(witness.as_object().unwrap().clone());
    let rebuilt = generate(&source);
    assert_eq!(rebuilt["blueprint"], board["blueprint"]);
    assert_eq!(rebuilt["construction_blueprint"], board["construction_blueprint"]);
}

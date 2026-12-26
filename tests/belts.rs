//! Belt restrictions apply to each physical component, including paired mouths.
use fbg_core::{exchange, generate, plan};
use serde_json::{json, Value};

fn line() -> Value {
    let mut cfg: Value =
        serde_json::from_str(include_str!("../examples/iron-smelting.json")).unwrap();
    cfg["attempts"] = json!(18);
    cfg
}

fn layout(cfg: &Value) -> Value {
    serde_json::from_str(&generate(&cfg.to_string()).unwrap()).unwrap()
}

fn estimate(cfg: &Value) -> Value {
    serde_json::from_str(&plan(&cfg.to_string()).unwrap()).unwrap()
}

#[test]
fn each_tier_limits_raw_supply_and_materializes_only_matching_parts() {
    for (tier, prefix, capacity) in [
        ("basic", "", 15),
        ("fast", "fast-", 30),
        ("express", "express-", 45),
        ("turbo", "turbo-", 60),
    ] {
        let mut cfg = line();
        cfg["belts"]["allowed"] = json!([tier]);
        let p = estimate(&cfg);
        let ore = &p["summary"]["materials"]["iron-ore"];
        assert_eq!(ore["belt_capacity"], capacity);
        let imports = (60 + capacity - 1) / capacity;
        assert_eq!(ore["minimum_belts"], imports);
        let result = layout(&cfg);
        let m = &result["metrics"];
        assert_eq!(m["input_belts"], imports + 1);
        assert_eq!(result["belts"]["input"]["tier"], tier);
        assert_eq!(result["belts"]["output"]["tier"], tier);
        let bp = exchange::decode(result["blueprint"].as_str().unwrap()).unwrap();
        let entities = bp["blueprint"]["entities"].as_array().unwrap();
        let components = ["transport-belt", "underground-belt", "splitter"]
            .map(|name| format!("{prefix}{name}"));
        for e in entities {
            let name = e["name"].as_str().unwrap();
            if name.ends_with("belt") || name.ends_with("splitter") {
                assert!(components.iter().any(|v| v == name), "{tier} {name}");
            }
            if name == "ee-infinity-loader" && e["type"] == "output" {
                assert_eq!(e["belt_stack_size_override"], 1);
            }
        }
        assert!(entities.iter().any(|e| e["name"] == components[0]));
        let mut replay = cfg.clone();
        replay
            .as_object_mut()
            .unwrap()
            .extend(result["search"]["replay"].as_object().unwrap().clone());
        assert!(layout(&replay)["blueprint"] == result["blueprint"]);
    }
}

#[test]
fn stacked_inlet_and_flat_outlet_are_independent() {
    let mut cfg = line();
    cfg["attempts"] = json!(4);
    cfg["belts"] =
        json!({"input":{"tier":"basic","stacked":true},"output":{"tier":"turbo","stacked":false}});
    cfg["constraints"]["max_input_belts"] = json!(2);
    let result = layout(&cfg);
    let entities = result["layout"]["entities"].as_array().unwrap();
    assert_eq!(result["metrics"]["input_belts"], 2);
    for e in entities.iter().filter(|e| e[5] == "ee-infinity-loader") {
        let out = e[8] == "input";
        let x = e[0].as_f64().unwrap() + if out { -1. } else { 1. };
        let neighbor = entities.iter().find(|v| v[0] == x && v[1] == e[1]).unwrap();
        assert_eq!(
            neighbor[5],
            if out {
                "turbo-transport-belt"
            } else {
                "transport-belt"
            }
        );
    }
    cfg["belts"]["input"]["stacked"] = json!(false);
    assert_eq!(
        estimate(&cfg)["summary"]["materials"]["iron-ore"]["minimum_belts"],
        4
    );
    let flat = layout(&cfg);
    assert_eq!(flat["metrics"]["input_belts"], 5);
    assert_eq!(
        flat["search"]["violations"],
        json!([
            {"key":"max_input_belts","limit":2.0,"actual":5.0,"delta":3.0}
        ])
    );
    cfg["best_effort"] = json!(false);
    assert!(plan(&cfg.to_string()).is_err());
    assert!(generate(&cfg.to_string()).is_err());
}

#[test]
fn output_layers_follow_real_discharge_tools() {
    let mut cfg = line();
    cfg["belts"]["output"]["stacked"] = json!(true);
    assert_eq!(estimate(&cfg)["belts"]["output"]["stacked"], false);
    cfg.as_object_mut().unwrap().remove("inserters");
    cfg["belts"]["output"]["stacked"] = json!(false);
    let result = layout(&cfg);
    assert!(result["layout"]["entities"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e[5] != "stack-inserter"
            || !e[10].as_array().unwrap().contains(&json!("iron-plate"))));
    cfg["inserters"] = json!(["stack-inserter"]);
    assert!(generate(&cfg.to_string()).unwrap_err().contains("单层出料"));
}

#[test]
fn conflicting_or_unrecognized_settings_fail_at_parse_time() {
    for v in [
        json!(null),
        json!({"allowed":[]}),
        json!({"allowed":["basic","basic"]}),
        json!({"allowed":["fast"],"input":{"tier":"basic"}}),
        json!({"output":{"tier":"purple"}}),
        json!({"input":{"stacked":1}}),
        json!({"input":{"stack":true}}),
        json!({"tiers":["fast"]}),
    ] {
        let mut cfg = line();
        cfg["belts"] = v;
        assert!(plan(&cfg.to_string()).unwrap_err().contains("belts"));
    }
    let mut cfg = json!({"game":"base","per_min":{"iron-plate":900},"raw":["iron-ore"]});
    let base = estimate(&cfg);
    assert_eq!(base["belts"]["input"]["tier"], "express");
    assert_eq!(base["belts"]["output"]["stacked"], false);
    cfg["belts"] = json!({"input":{"tier":"turbo"}});
    assert!(plan(&cfg.to_string()).is_err());
    cfg["belts"] = json!({"output":{"stacked":true}});
    assert!(plan(&cfg.to_string()).is_err());
}

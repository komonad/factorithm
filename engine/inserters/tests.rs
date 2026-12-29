use super::*;
use crate::board::{BULK, STACK};
use crate::plan::{self, Job};
use serde_json::{json, Value};

fn solve(config: &Value) -> Value {
    serde_json::from_str(&crate::generate(&config.to_string()).unwrap()).unwrap()
}

fn assert_selection(layout: &Value, allowed: &[&str]) {
    let doc = crate::exchange::decode(layout["blueprint"].as_str().unwrap()).unwrap();
    let mut n = 0;
    for e in doc["blueprint"]["entities"].as_array().unwrap() {
        let name = e["name"].as_str().unwrap();
        if name.ends_with("inserter") {
            n += 1;
            assert!(allowed.contains(&name), "{name} outside {allowed:?}");
            if name != STACK {
                assert!(e.get("override_stack_size").is_none());
            }
        }
    }
    assert!(n > 0);
}

#[test]
fn each_short_arm_can_serve_a_two_ingredient_recipe() {
    for kind in ["inserter", "fast-inserter", BULK, STACK] {
        let layout = solve(
            &json!({"per_min":{"electronic-circuit":1200},"raw":["copper-cable","iron-plate"],"attempts":3,"seed":49,"inserters":[kind]}),
        );
        assert_selection(&layout, &[kind]);
    }
}

#[test]
fn restricting_arms_separates_loader_and_output_bandwidth() {
    let cfg = json!({"per_min":{"iron-gear-wheel":7200},"raw":["iron-plate"],"attempts":3,"seed":49,"inserters":[BULK]});
    let job = Job::parse(&cfg.to_string()).unwrap();
    let plan = plan::for_layout(&job).unwrap();
    let rate = |k: &str| crate::catalog::data().belt_rate(k);
    job.inserters
        .scope(|| {
            supply(&plan, || {
                assert_eq!(rate("iron-plate"), 240.);
                assert_eq!(rate("iron-gear-wheel"), 60.);
                Ok(())
            })
        })
        .unwrap();
    assert_eq!(rate("iron-gear-wheel"), 240.);
    let layout = solve(&cfg);
    assert_selection(&layout, &[BULK]);
    assert_eq!(
        layout["ports"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["role"] == "output")
            .count(),
        2
    );
    let parallel: Value =
        serde_json::from_str(&crate::generate_parallel(&cfg.to_string(), 3).unwrap()).unwrap();
    assert_eq!(parallel["blueprint"], layout["blueprint"]);
}

#[test]
fn enabling_every_kind_matches_omission_and_disabling_long_keeps_short_pickups() {
    let mut cfg = json!({"per_min":{"inserter":480},"raw":["iron-plate","iron-gear-wheel","electronic-circuit"],"buildings":{"inserter":"assembling-machine-3"},"seed":1,"attempts":1,"objective":"cost"});
    let baseline = solve(&cfg);
    let mut individual = cfg.clone();
    individual["joint_search_steps"] = json!(0);
    let private = solve(&individual);
    assert_eq!(private["metrics"]["counts"][LONG], 3);
    assert!(baseline["metrics"]["cost_index"].as_f64() <= private["metrics"]["cost_index"].as_f64());
    assert!(baseline["metrics"]["counts"][LONG].as_u64().is_some_and(|n| n > 0));
    cfg["inserters"] = json!([
        "burner-inserter",
        LONG,
        "inserter",
        "fast-inserter",
        STACK,
        BULK
    ]);
    assert_eq!(solve(&cfg)["blueprint"], baseline["blueprint"]);
    cfg["inserters"] = json!([STACK, BULK]);
    let filtered = solve(&cfg);
    assert_selection(&filtered, &[STACK, BULK]);
    assert_eq!(filtered["metrics"]["counts"][BULK], 3);
}

#[test]
fn auxiliary_arms_alone_cannot_serve_electric_production() {
    for kind in ["burner-inserter", LONG] {
        let cfg = json!({"per_min":{"iron-chest":120},"raw":["iron-plate"],"inserters":[kind]});
        let issue = crate::generate(&cfg.to_string()).unwrap_err();
        assert!(issue.contains("inserters"), "{issue}");
    }
    let cold = json!({"surface":"aquilo","per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"inserters":[BULK,STACK]});
    let issue = crate::generate(&cold.to_string()).unwrap_err();
    assert!(issue.contains("burner-inserter"), "{issue}");
    let fluid = solve(
        &json!({"per_min":{"petroleum-gas":300},"raw":["crude-oil"],"recipes":{"petroleum-gas":"basic-oil-processing"},"inserters":[LONG],"attempts":1}),
    );
    assert_eq!(fluid["metrics"]["arms"], 0);
}

#[test]
fn network_replay_respects_site_specific_arm_choices() {
    let cfg = json!({"inserters":[BULK],"sites":{
        "nauvis":{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"]},
        "vulcanus":{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"inserters":["fast-inserter"]}
    },"routes":[]});
    let result: Value =
        serde_json::from_str(&crate::network(&cfg.to_string(), true).unwrap()).unwrap();
    for (site, kind) in [("nauvis", BULK), ("vulcanus", "fast-inserter")] {
        let row = &result["sites"][site];
        assert_eq!(row["job"]["inserters"], json!([kind]));
        assert_selection(&row["result"], &[kind]);
    }
}

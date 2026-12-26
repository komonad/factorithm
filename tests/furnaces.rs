//! Smelters select a recipe in game. The production plan still needs the
//! recipe identity and burner power to reserve both input streams.

use serde_json::{json, Value};

fn job(machine: &str) -> Value {
    json!({
        "per_min":{"iron-plate":120},
        "raw":["iron-ore","coal"],
        "quality":{"machines":"normal","beacons":"normal","modules":"normal","inserters":"normal"},
        "buildings":{"iron-plate":machine},
        "attempts":1
    })
}

fn plan(cfg: &Value) -> Value {
    serde_json::from_str(&fbg_core::plan(&cfg.to_string()).unwrap()).unwrap()
}

fn generate(cfg: &Value) -> Value {
    serde_json::from_str(&fbg_core::generate(&cfg.to_string()).unwrap()).unwrap()
}

#[test]
fn fuel_tracks_smelting_time_and_machine_speed_in_both_profiles() {
    for game in ["base", "space-age"] {
        for (kind, speed) in [("stone-furnace", 1.), ("steel-furnace", 2.)] {
            let mut cfg = job(kind);
            cfg["game"] = json!(game);
            let result = plan(&cfg);
            let amount = 2. * 3.2 / speed * 90000. / 4_000_000.;
            assert!((result["inputs_s"]["coal"].as_f64().unwrap() - amount).abs() < 1e-12);
            assert_eq!(result["inputs_s"]["iron-ore"], 2.);
            let op = &result["summary"]["operations"]["iron-plate"];
            assert_eq!(op["building"], kind);
            assert_eq!(op["productivity_modules"], 0);
            assert_eq!(op["speed_modules"], 0);
            assert_eq!(op["fuel"]["item"], "coal");
            assert_eq!(op["fuel"]["towers"], 0);
            assert_eq!(op["nominal_crafts_s"], speed / 3.2);
        }
    }
}

#[test]
fn fuel_is_a_material_with_its_own_limits_and_possible_local_supply() {
    let mut cfg = job("stone-furnace");
    cfg["raw"] = json!(["iron-ore", "solid-fuel"]);
    cfg["furnace_fuel"] = json!("solid-fuel");
    cfg["input_limits_s"] = json!({"solid-fuel":"6/125"});
    let p = plan(&cfg);
    assert_eq!(p["inputs_s"]["solid-fuel"], 0.048);
    assert!(p["inputs_s"].get("coal").is_none());
    cfg["input_limits_s"] = json!({"solid-fuel":0.047});
    assert!(fbg_core::plan(&cfg.to_string()).is_err());
    cfg.as_object_mut().unwrap().remove("input_limits_s");
    cfg["raw"] = json!(["iron-ore", "light-oil"]);
    cfg["recipes"] = json!({"solid-fuel":"solid-fuel-from-light-oil"});
    let d = generate(&cfg);
    assert!(d["inputs_s"].get("solid-fuel").is_none());
    assert!(d["inputs_s"]["light-oil"].as_f64().unwrap() > 0.);
    assert!(d["processes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["recipe"] == "solid-fuel-from-light-oil"));
}

#[test]
fn fuel_and_surface_restrictions_follow_the_selected_game() {
    let mut cfg = job("steel-furnace");
    cfg["raw"] = json!(["iron-ore"]);
    assert!(fbg_core::plan(&cfg.to_string())
        .unwrap_err()
        .contains("coal"));
    cfg["raw"] = json!(["iron-ore", "carbon"]);
    cfg["furnace_fuel"] = json!("carbon");
    assert_eq!(plan(&cfg)["inputs_s"]["carbon"], 0.144);
    cfg["game"] = json!("base");
    assert!(fbg_core::plan(&cfg.to_string()).is_err());
    let mut cfg = job("stone-furnace");
    cfg["surface"] = json!("space-platform");
    assert!(fbg_core::plan(&cfg.to_string()).is_err());
    let mut cfg = job("stone-furnace");
    cfg["speed_modules"] = json!({"iron-plate":1});
    assert!(fbg_core::plan(&cfg.to_string()).is_err());
}

#[test]
fn equipment_picker_lists_furnaces_and_the_selected_fuel() {
    let catalog: Value = serde_json::from_str(&fbg_core::catalog()).unwrap();
    assert_eq!(
        catalog["settings"]["furnace_fuels"]["solid-fuel"],
        12_000_000.
    );
    assert_eq!(catalog["settings"]["furnace_fuel"], "coal");
    let mut cfg = job("steel-furnace");
    cfg["raw"] = json!(["iron-ore", "wood"]);
    cfg["furnace_fuel"] = json!("wood");
    let picker: Value =
        serde_json::from_str(&fbg_core::equipment(&cfg.to_string()).unwrap()).unwrap();
    let row = &picker["options"][0];
    for kind in ["stone-furnace", "steel-furnace"] {
        let m = row["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["machine"] == kind)
            .unwrap();
        assert_eq!(m["automatic"], true);
        assert_eq!(m["fuel"], "wood");
        assert_eq!(m["slots"], 0);
        assert_eq!(m["beacons"], false);
    }
}

#[test]
fn network_jobs_keep_global_and_site_specific_fuels() {
    let cfg = json!({
        "furnace_fuel":"wood",
        "sites":{
            "nauvis":{
                "per_min":{"iron-plate":120}, "raw":["iron-ore","wood"],
                "buildings":{"iron-plate":"stone-furnace"}
            },
            "vulcanus":{
                "per_min":{"copper-plate":120}, "raw":["copper-ore","solid-fuel"],
                "buildings":{"copper-plate":"steel-furnace"}, "furnace_fuel":"solid-fuel"
            }
        },
        "routes":[]
    });
    let result: Value =
        serde_json::from_str(&fbg_core::network(&cfg.to_string(), false).unwrap()).unwrap();
    for (name, recipe, fuel) in [
        ("nauvis", "iron-plate", "wood"),
        ("vulcanus", "copper-plate", "solid-fuel"),
    ] {
        let site = &result["sites"][name];
        assert_eq!(site["job"]["furnace_fuel"], fuel);
        let local = plan(&site["job"]);
        assert_eq!(local["summary"]["operations"][recipe]["fuel"]["item"], fuel);
        assert_eq!(local["inputs_s"][fuel], site["purchased_s"][fuel]);
    }
}

fn mixed() -> Value {
    let mut cfg = job("steel-furnace");
    cfg["per_min"] = json!({"iron-plate":240,"copper-plate":240,"stone-brick":180});
    cfg["raw"] = json!(["iron-ore", "copper-ore", "stone", "coal"]);
    cfg["buildings"] = json!({"iron-plate":"steel-furnace","copper-plate":"steel-furnace","stone-brick":"stone-furnace"});
    cfg
}

#[test]
fn automatic_furnaces_keep_recipe_identity_only_in_the_plan() {
    let mut cfg = mixed();
    cfg["beacons"] = json!(false);
    cfg["machine_modules"] = json!(false);
    cfg["inserters"] = json!(["inserter"]);
    let d = generate(&cfg);
    let doc = fbg_core::exchange::decode(d["blueprint"].as_str().unwrap()).unwrap();
    let entities = doc["blueprint"]["entities"].as_array().unwrap();
    for name in ["stone-furnace", "steel-furnace"] {
        assert!(entities.iter().any(|e| e["name"] == name));
        for e in entities.iter().filter(|e| e["name"] == name) {
            assert!(e.get("recipe").is_none() && e.get("recipe_quality").is_none());
            assert!(e.get("items").is_none());
        }
    }
    assert!(!entities.iter().any(|e| e["name"] == "beacon"));
    assert_eq!(d["metrics"]["counts"]["inserter"], d["metrics"]["arms"]);
    assert!(d["ports"]
        .as_array()
        .unwrap()
        .iter()
        .any(|q| q["item"] == "coal" && q["role"] == "input"));
    assert_eq!(d["processes"].as_array().unwrap().len(), 3);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "requires a local Factorio installation and Editor Extensions"]
fn mixed_smelt_delivers_each_request_without_recipe_changes() {
    let result = fbg_core::validation::validate(
        &generate(&mixed()),
        &json!({
            "job":format!("smelting-{}",std::process::id()),
            "native":true,"warmup":360,"seconds":120
        }),
    )
    .unwrap();
    let case = &result["cases"][0];
    assert_eq!(case["delivery"]["passed"], true);
    assert_eq!(case["delivery"]["cycles"], 120);
    let mut recipes = std::collections::BTreeSet::new();
    for m in case["machines"].as_array().unwrap() {
        assert_eq!(m["changes"], 0);
        assert_eq!(m["set_recipe"], false);
        assert_eq!(m["fuel"], "coal");
        let recipe = m["recipe"].as_str().unwrap();
        recipes.insert(recipe);
        assert!(m["completions"]
            .as_object()
            .unwrap()
            .keys()
            .all(|r| r == recipe));
    }
    assert_eq!(
        recipes,
        ["copper-plate", "iron-plate", "stone-brick"].into()
    );
}

fn line() -> Value {
    serde_json::from_str(include_str!("../examples/iron-smelting.json")).unwrap()
}

#[test]
fn opposing_rows_share_both_lanes_and_replay_their_machine_counts() {
    let mut cfg = line();
    cfg["floor"] = json!({"contacts":false});
    cfg["attempts"] = json!(1);
    let first = generate(&cfg);
    cfg["attempts"] = json!(8);
    let result = generate(&cfg);
    let m = &result["metrics"];
    assert!(m["area"].as_u64().unwrap() < first["metrics"]["area"].as_u64().unwrap());
    assert!(m["area"].as_u64().unwrap() <= 1200);
    assert!(m["height"].as_u64().unwrap() <= 11);
    assert_eq!(m["machine_tiles"], 4 * m["machines"].as_u64().unwrap());
    assert!(m["machine_occupancy"].as_f64().unwrap() >= 0.32);
    assert!(m["belt_turns"].as_u64().unwrap() <= 10);
    assert_eq!(m["unpaired_arms"], 0);
    assert_eq!(m["arm_pairs"], m["machines"]);
    assert_eq!(m["input_belts"], 2);
    assert_eq!(result["ports"].as_array().unwrap().len(), 3);
    let doc = fbg_core::exchange::decode(result["blueprint"].as_str().unwrap()).unwrap();
    let entities = doc["blueprint"]["entities"].as_array().unwrap();
    let mut drops = [0usize; 2];
    let mut outlet = None;
    for e in entities {
        let y = e["position"]["y"].as_f64().unwrap();
        if e["name"] == "ee-infinity-loader" {
            if e["type"] == "input" {
                outlet = Some(y);
            } else {
                assert_eq!(e["belt_stack_size_override"], 1);
            }
        }
    }
    let outlet = outlet.unwrap();
    for e in entities
        .iter()
        .filter(|e| e["name"].as_str().unwrap().ends_with("inserter"))
    {
        let dy = e["position"]["y"].as_f64().unwrap() - outlet;
        if dy.abs() == 1. {
            assert_eq!(
                e["direction"].as_u64().unwrap_or(0),
                if dy > 0. { 8 } else { 0 }
            );
            drops[usize::from(dy > 0.)] += 1;
        }
    }
    assert_eq!(drops, [50, 50]);
    cfg.as_object_mut()
        .unwrap()
        .extend(result["search"]["replay"].as_object().unwrap().clone());
    assert!(generate(&cfg)["blueprint"] == result["blueprint"]);
    cfg["floor"]["row_counts"] = json!([40, 40]);
    assert!(fbg_core::generate(&cfg.to_string()).is_err());
}

#[test]
fn row_sharing_applies_to_other_smelting_recipes() {
    let mut cfg = line();
    cfg["raw"] = json!(["copper-ore", "coal"]);
    cfg["equipment"] = json!({"copper-plate":{"steel-furnace":[0]}});
    cfg["per_min"] = json!({"copper-plate":3600});
    cfg["attempts"] = json!(4);
    let result = generate(&cfg);
    assert_eq!(result["metrics"]["unpaired_output_arms"], 0);
    assert_eq!(result["metrics"]["output_arm_pairs"], 48);
    assert!(result["metrics"]["unpaired_arms"].as_u64().unwrap() <= 8);
    assert!(result["metrics"]["area"].as_u64().unwrap() <= 832);
    assert_eq!(result["outputs_s"]["copper-plate"], 60.);
    cfg["floor"] = json!({"contacts":false});
    let ordinary = generate(&cfg);
    assert_eq!(ordinary["metrics"]["unpaired_arms"], 0);
    assert!(ordinary["metrics"]["area"].as_u64().unwrap() <= 1200);
    assert_eq!(ordinary["outputs_s"]["copper-plate"], 60.);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "requires a local Factorio installation and Editor Extensions"]
fn full_single_layer_belt_delivers_every_second() {
    let result = fbg_core::validation::validate(
        &generate(&line()),
        &json!({
            "job":format!("smelting-line-{}",std::process::id()),"native":true,
            "warmup":600,"seconds":600,"period":1
        }),
    )
    .unwrap();
    assert_eq!(result["cases"][0]["delivery"]["passed"], true);
    assert_eq!(result["cases"][0]["delivery"]["cycles"], 600);
}

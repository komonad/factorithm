use super::*;
use crate::catalog;
use crate::linear::{frac, whole};
use num_traits::One;

#[test]
fn research_defaults_follow_enabled_equipment_and_preserve_overrides() {
    let levels = |changes: Value| {
        let mut job = json!({"spm":60});
        job.as_object_mut()
            .unwrap()
            .extend(changes.as_object().unwrap().clone());
        Job::parse(&job.to_string()).unwrap().levels
    };
    let all = levels(json!({}));
    assert_eq!(all.len(), 8);
    assert!(all.values().all(|v| *v == 10));
    assert_eq!(levels(json!({"power":{"quality":"normal"}})), all);
    assert_eq!(
        levels(json!({"beacons":false,"quality":{"beacons":"normal"}})),
        all
    );
    assert_eq!(levels(json!({"modules":{"speed":{"tier":2}}})), all);
    let mixed = job::standard_levels();
    assert_eq!(levels(json!({"quality":{"machines":"normal"}})), mixed);
    assert_eq!(
        levels(json!({"modules":{"beacon":{"quality":"epic"}}})),
        mixed
    );
    assert_eq!(
        levels(json!({"quality":{"burner_inserters":"normal"}})),
        mixed
    );
    let explicit = levels(json!({"levels":{"rocket-fuel":0,"steel-plate":3}}));
    assert_eq!(
        (
            explicit["rocket-fuel"],
            explicit["steel-plate"],
            explicit["processing-unit"]
        ),
        (0, 3, 10)
    );
}

fn plan(spec: Value) -> Plan {
    solve(&Job::parse(&spec.to_string()).unwrap()).unwrap()
}

#[test]
fn vulcanus_from_lava_accounts_for_every_unit_of_copper() {
    let mut spec = json!({"surface":"vulcanus","per_min":{
        "automation-science-pack":14400,"logistic-science-pack":14400,
        "chemical-science-pack":14400,"production-science-pack":14400
    }});
    let automatic = plan(spec.clone());
    spec["raw"] = json!(catalog::VULCANUS_RAW);
    let explicit = plan(spec.clone());
    assert_eq!(automatic.inputs_s, explicit.inputs_s);
    assert!(explicit.layout_limitations.is_empty());
    assert_eq!(explicit.outputs_s.len(), 4);
    assert!(explicit.outputs_s.values().all(|v| *v == 240.));
    assert!(explicit
        .inputs_s
        .keys()
        .all(|k| catalog::VULCANUS_RAW.contains(&k.as_str())));
    assert!(explicit
        .processes
        .iter()
        .any(|p| p.recipe == "simple-coal-liquefaction"));
    let copper: f64 = explicit
        .processes
        .iter()
        .map(|op| {
            (op.outputs.get("molten-copper").copied().unwrap_or(0.)
                - op.inputs.get("molten-copper").copied().unwrap_or(0.))
                * op.runs_s
        })
        .sum();
    assert!(copper > 0. && (copper - explicit.fluid_void_s["molten-copper"]).abs() < EPS);
    assert_eq!(automatic.fluid_void_s, explicit.fluid_void_s);
    spec["molten_copper_overflow"] = json!(0);
    assert!(solve(&Job::parse(&spec.to_string()).unwrap()).is_err());
    spec["raw"].as_array_mut().unwrap().push(json!("stone"));
    assert!(plan(spec.clone()).fluid_void_s.is_empty());
    spec["molten_copper_overflow"] = json!(100);
    assert!(Job::parse(&spec.to_string()).is_err());
}

#[test]
fn vulcanus_recycles_only_the_unconsumed_stone() {
    let mut job = json!({"surface":"vulcanus","per_min":{"metallurgic-science-pack":14400}});
    let base = plan(job.clone());
    assert!(base.layout_limitations.is_empty());
    assert_eq!(base.outputs_s.len(), 1);
    assert_eq!(base.outputs_s["metallurgic-science-pack"], 240.);
    assert_eq!(base.inputs_s.len(), 5);
    let stone = base
        .processes
        .iter()
        .filter_map(|op| op.outputs.get("stone").map(|q| q * op.runs_s))
        .sum::<f64>();
    let pack = base
        .processes
        .iter()
        .find(|op| op.recipe == "landfill")
        .unwrap();
    assert!((stone - pack.inputs["stone"] * pack.runs_s).abs() < EPS);
    assert!((base.recycle_s["landfill"] - stone / 50.).abs() < EPS);
    assert!(base.fluid_void_s.is_empty());
    job["raw"] = json!(catalog::VULCANUS_RAW);
    job["recycle_overflow"] = json!(true);
    assert_eq!(plan(job.clone()).recycle_s, base.recycle_s);
    job["recycle_overflow"] = json!(false);
    job["byproducts"] = json!(true);
    let export = plan(job.clone());
    assert!(export.recycle_s.is_empty());
    assert!((export.outputs_s["stone"] - stone).abs() < EPS);
    job["byproducts"] = json!(false);
    job["recycle"] = json!(["stone"]);
    let direct = plan(job);
    assert!((direct.recycle_s["stone"] - stone).abs() < EPS);
    assert!(!direct.processes.iter().any(|op| op.recipe == "landfill"));
}

fn net(spec: &str) -> Value {
    serde_json::from_str(&network(spec, false).unwrap()).unwrap()
}

#[test]
fn planet_inputs_and_residuals_follow_the_surface() {
    for (surface, recipe, source) in [
        ("aquilo", "cryogenic-science-pack", "holmium-plate"),
        ("fulgora", "electromagnetic-science-pack", "scrap"),
    ] {
        let mut cfg = json!({"surface":surface,"per_min":{(recipe):28800}});
        let p = plan(cfg.clone());
        assert!(p.inputs_s.contains_key(source));
        assert!(!p.recycle_s.is_empty());
        assert!(p.layout_limitations.is_empty());
        cfg["raw"] = json!(catalog::local_inputs(surface).unwrap());
        let explicit = plan(cfg.clone());
        assert_eq!(p.inputs_s, explicit.inputs_s);
        assert_eq!(p.recycle_s, explicit.recycle_s);
        cfg["recycle_overflow"] = json!(false);
        let job = Job::parse(&cfg.to_string()).unwrap();
        assert!(!job.recycle_overflow && job.recycle.is_empty());
    }
}

#[test]
fn exact_and_geometric_rates_use_only_installed_modules() {
    let recipe = "iron-gear-wheel";
    for planner in ["fixed", "auto", "milp"] {
        let job = Job::parse(&json!({
            "planner":planner,"per_min":{recipe:60},"raw":["iron-plate"],
            "beacons":false,"buildings":{recipe:"assembling-machine-3"},
            "productivity_modules":{recipe:1},"speed_modules":{recipe:1},
            "build_prices":{"assembling-machine-3@legendary":7,"speed-module-3@legendary":3,"productivity-module-3@legendary":2}
        }).to_string()).unwrap();
        let p = solve(&job).unwrap();
        let op = &p.processes[0];
        assert_eq!((op.prod, op.speed, job.towers), (1, 1, 0));
        let exact = &p.summary["operations"][recipe];
        assert_eq!(exact["empty_slots"], 2);
        assert_eq!(exact["speed_modules"], 1);
        assert_eq!(p.lower_bound["per_recipe"][recipe]["beacons"], 0);
        assert_eq!(op.capacity(0), op.capacity(8));
        assert!((exact["nominal_crafts_s"].as_f64().unwrap() - op.capacity(8)).abs() < EPS);
        let scope = Scope::new(&job, "nauvis").unwrap();
        assert_eq!(scope.variants(recipe, false, "cost")[0].price, whole(12));
    }
}

#[test]
fn speed_count_narrows_the_equipment_domain_before_material_balance() {
    let recipe = "iron-gear-wheel";
    let mut spec = json!({"per_min":{recipe:60},"raw":["iron-plate"],
        "equipment":{recipe:["assembling-machine-1","assembling-machine-2","assembling-machine-3"]},
        "speed_modules":{recipe:3}});
    let job = Job::parse(&spec.to_string()).unwrap();
    assert_eq!(job.equipment[recipe].len(), 1);
    assert_eq!(job.equipment[recipe]["assembling-machine-3"], [0, 1]);
    for p in layout_candidates(&job, 4).unwrap() {
        let op = &p.processes[0];
        assert_eq!(op.speed, 3);
        assert!(op.prod <= 1);
    }
    spec["productivity_modules"] = json!({recipe:2});
    assert!(Job::parse(&spec.to_string()).is_err());
    spec.as_object_mut().unwrap().remove("equipment");
    spec["buildings"] = json!({recipe:"assembling-machine-3"});
    assert!(solve(&Job::parse(&spec.to_string()).unwrap()).is_err());
    spec["machine_modules"] = json!(false);
    assert!(Job::parse(&spec.to_string()).is_err());
}

#[test]
fn empty_slots_preserve_machine_bonuses_and_optional_beacon_effects() {
    let recipe = "electronic-circuit";
    let mut spec = json!({"per_min":{recipe:60},"raw":["iron-plate","copper-cable"],
        "buildings":{recipe:"electromagnetic-plant"},"machine_modules":false});
    let p = plan(spec.clone());
    let op = &p.processes[0];
    assert_eq!((op.prod, op.speed), (0, 0));
    assert!(op.capacity(1) > op.capacity(0));
    assert_eq!(p.summary["operations"][recipe]["factor"], 1.5);
    spec["machine_modules"] = json!(true);
    spec["speed_modules"] = json!({recipe:0});
    spec["productivity_modules"] = json!({recipe:0});
    assert_eq!(p.summary["operations"], plan(spec).summary["operations"]);
}

#[test]
fn selective_loadouts_leave_unlisted_recipes_and_spare_slots_empty() {
    let mut spec = json!({
        "per_min":{"electronic-circuit":120},
        "raw":["iron-plate","copper-plate"], "beacons":false,
        "buildings":{"electronic-circuit":"assembling-machine-2","copper-cable":"assembling-machine-2"},
        "fill_machine_slots":false, "productivity_modules":{"electronic-circuit":1}
    });
    for planner in ["fixed","auto"] {
        spec["planner"] = json!(planner);
        let p=plan(spec.clone());
        assert_eq!(p.processes.len(),2);
        for step in &p.processes {
            assert_eq!(step.prod,usize::from(step.recipe=="electronic-circuit"));
            assert_eq!(step.speed,0);
        }
    }
    spec["equipment"]=json!({"copper-cable":["assembling-machine-2"]});
    let job=Job::parse(&spec.to_string()).unwrap();
    assert_eq!(job.equipment["copper-cable"]["assembling-machine-2"],[0]);
    spec["equipment"]=json!({"copper-cable":{"assembling-machine-2":[1,2]}});
    spec["speed_modules"]=json!({"electronic-circuit":1});
    let p=plan(spec);
    for step in &p.processes {
        assert!(step.prod>0);
        assert_eq!(step.speed,usize::from(step.recipe=="electronic-circuit"));
    }
}

#[test]
fn network_replay_keeps_disabled_beacons_and_partial_loadouts() {
    let mut graph: Value =
        serde_json::from_str(include_str!("../../examples/network.json")).unwrap();
    graph["beacons"] = json!(false);
    graph["sites"]["fulgora"]["machine_modules"] = json!(false);
    graph["sites"]["vulcanus"]["productivity_modules"] = json!({"tungsten-plate":1});
    graph["sites"]["vulcanus"]["speed_modules"] = json!({"tungsten-plate":0});
    let p = net(&graph.to_string());
    for site in p["sites"].as_object().unwrap().values() {
        let local = plan(site["job"].clone());
        assert_eq!(
            local.summary["operations"],
            site["production"]["operations"]
        );
        assert_eq!(local.summary["beacons"], false);
    }
    assert_eq!(p["sites"]["fulgora"]["job"]["machine_modules"], false);
    assert_eq!(
        p["sites"]["vulcanus"]["job"]["speed_modules"]["tungsten-plate"],
        0
    );
}

#[test]
fn space_age_and_base_have_independent_recipe_inventory() {
    let base = profile("base").unwrap();
    assert_eq!(base.recipes.len(), 217);
    assert_eq!(base.belt_rate("iron-plate"), 45.);
    assert_eq!(data().recipes.len(), 662);
    assert_eq!(data().belt_rate("iron-plate"), 240.);
    let p = plan(json!({"game":"base","per_min":{"iron-gear-wheel":60}}));
    assert!(p.inputs_s.contains_key("iron-ore"));
    assert!(p.levels.is_empty());
    assert_eq!(p.summary["operations"]["iron-gear-wheel"]["factor"], 1.4);
    assert!(p.lower_bound.is_null());
    let query = |spec: Value| -> Value {
        serde_json::from_str(&catalog::recipes(&spec.to_string()).unwrap()).unwrap()
    };
    let row = query(json!({"query":"uranium-processing","game":"base"}));
    assert_eq!(
        row["recipes"]["uranium-processing"]["excluded"],
        json!(["random output"])
    );
    let expected = query(json!({"query":"uranium-processing","expected":true}));
    assert_eq!(
        expected["recipes"]["uranium-processing"]["mean_outputs"]["uranium-235"],
        0.007
    );
    let sites = query(json!({"surface":"auto","produces":"metallurgic-science-pack"}));
    let destinations = &sites["recipes"]["metallurgic-science-pack"]["sites"];
    assert!(destinations.get("vulcanus").is_some());
    assert!(destinations.get("nauvis").is_none());
}

#[test]
fn six_packs_close_exactly_and_count_whole_input_belts() {
    let job = Job::parse(include_str!("../../examples/science.json")).unwrap();
    let p = solve(&job).unwrap();
    assert_eq!(p.summary["materials"]["stone"]["exact"], "5800/3");
    assert_eq!(p.summary["materials"]["stone"]["minimum_belts"], 9);
    assert_eq!(p.summary["materials"]["coal"]["minimum_belts"], 3);
    assert_eq!(p.summary["minimum_machines"], 213);
    assert_eq!(p.lower_bound["area"], 3397);
    let original =
        solve(&Job::parse(include_str!("../../examples/science-compact.json")).unwrap()).unwrap();
    assert_eq!(original.summary["minimum_machines"], 218);
    assert_eq!(original.lower_bound["area"], 3515);
    assert!(p.inputs_s["coal"] < original.inputs_s["coal"]);
    let water = plan(json!({"spm":14400,"oil":"water"}));
    assert!(water.inputs_s["water"] < p.inputs_s["water"]);
    assert!(water.inputs_s["crude-oil"] > p.inputs_s["crude-oil"]);
    for planner in ["fixed", "milp"] {
        let limited = Job::parse(
            &json!({"spm":14400,"planner":planner,"input_limits_s":{"stone":1933}}).to_string(),
        )
        .unwrap();
        assert!(solve(&limited).is_err());
    }
}

#[test]
fn gross_startup_and_net_consumption_are_distinct() {
    for planner in ["fixed", "milp"] {
        let p = plan(json!({"raw":["uranium-238"],"per_min":{"uranium-235":60},"planner":planner}));
        let op = &p.summary["operations"]["kovarex-enrichment-process"];
        assert_eq!(op["crafts_s"], 2. / 3.);
        assert_eq!(op["net_s"], json!({"uranium-235":1.,"uranium-238":-2.}));
        assert_eq!(p.inputs_s["uranium-238"], 2.);
        assert_eq!(
            p.summary["startup_blocked"]["kovarex-enrichment-process"]["uranium-235"],
            40.
        );
        assert!(p.layout_limitations.is_empty());
    }
    let p = plan(
        json!({"raw":["coal","steam"],"per_min":{"heavy-oil":6825,"light-oil":2100,"petroleum-gas":1050}}),
    );
    assert_eq!(
        p.summary["operations"]["coal-liquefaction"]["outputs"]["heavy-oil"],
        138.75
    );
    assert_eq!(
        p.summary["startup_blocked"]["coal-liquefaction"]["heavy-oil"],
        25.
    );
    assert!(!p.layout_limitations.is_empty());
    let p = plan(
        json!({"surface":"aquilo","raw":["ice","lithium-plate","fluoroketone-cold"],"per_min":{"cryogenic-science-pack":1200},"byproducts":true}),
    );
    let op = &p.summary["operations"]["cryogenic-science-pack"];
    assert_eq!(
        op["outputs"]["fluoroketone-hot"].as_f64().unwrap() / op["crafts_s"].as_f64().unwrap(),
        3.
    );
}

#[test]
fn unsupported_cycles_and_random_outputs_stop_before_placement() {
    for text in [
        include_str!("../../examples/asteroids.json"),
        include_str!("../../examples/gleba-plan.json"),
        include_str!("../../examples/scrap.json"),
        include_str!("../../examples/base.json"),
    ] {
        let job = Job::parse(text).unwrap();
        assert!(solve(&job).is_ok());
        assert!(for_layout(&job).is_err());
    }
    let barrels = Job::parse(r#"{"raw":["barrel"],"per_min":{"water":60}}"#).unwrap();
    assert!(solve(&barrels).is_err());
}

#[test]
fn continuous_setup_choices_are_exclusive_and_scale_independent() {
    for (towers, modules) in [(0, 0), (1, 2), (2, 3), (3, 4)] {
        let p = plan(
            json!({"planner":"auto","objective":"machines","towers":towers,
            "per_min":{"automation-science-pack":900},"raw":["iron-gear-wheel","copper-plate"]}),
        );
        assert_eq!(p.processes.len(), 1);
        assert_eq!(p.processes[0].prod, modules);
    }
    for planner in ["auto", "milp"] {
        for price in [1000., 0.1, 1e-6, 1e-12] {
            let p = plan(
                json!({"planner":planner,"objective":"inputs","input_prices":{"molten-iron":price}, "levels":{"steel-plate":6},
                    "per_min":{"steel-plate":1200},"raw":["molten-iron"]}),
            );
            assert_eq!(p.summary["materials"]["molten-iron"]["exact"], "4000/21");
            assert!((p.objective / price - 4000. / 21.).abs() < 1e-8);
        }
    }
    let p = solve(&Job::parse(include_str!("../../examples/mixed-supply.json")).unwrap()).unwrap();
    assert!(p.summary["operations"].get("copper-cable").is_some());
    assert!(p.summary["operations"]
        .get("casting-copper-cable")
        .is_some());
}

#[test]
fn integer_capacity_cost_and_rate_tiebreak() {
    let p = plan(json!({"planner":"milp","objective":"machines","spm":14400,"oil":"water"}));
    assert_eq!(p.solver["value"], 213.);
    assert_eq!(p.solver["bound"], p.solver["value"]);
    for step in p.processes {
        let n = p.solver["counts"][&step.recipe].as_u64().unwrap();
        assert!(step.runs_s <= step.capacity(8) * n as f64 + EPS);
    }
}

#[test]
fn exact_fractions_and_profile_validation() {
    let job =
        Job::parse(r#"{"per_min":{"iron-gear-wheel":"62/3"},"constraints":{"switches":true}}"#)
            .unwrap();
    assert!(job.strict);
    assert_eq!(job.exact_rates["iron-gear-wheel"], frac(31, 90));
    assert_eq!(
        solve(&job).unwrap().summary["materials"]["molten-iron"]["exact"],
        "62/45"
    );
    for cfg in [
        json!({"per_min":{}}),
        json!({"levels":{"steel-plate":31}}),
        json!({"stall":[1,3],"warmup":3}),
        json!({"constraints":{"min_occupancy":1.1}}),
        json!({"constraints":{"min_machine_occupancy":1.1}}),
        json!({"optimize":["area","area"]}),
        json!({"per_min":{"iron-chest":"1/0"}}),
        json!({"raw":["coal","coal"]}),
        json!({"powers":{}}),
    ] {
        assert!(Job::parse(&cfg.to_string()).is_err(), "{cfg}");
    }
}

#[test]
fn every_available_recipe_closes_an_isolated_one_craft_balance() {
    let mut total = 0;
    for game in ["space-age", "base"] {
        for site in &profile(game).unwrap().site_order {
            let job = Job::parse(&json!({"game":game,"surface":site,"expected":true}).to_string())
                .unwrap();
            let options = Scope::new(&job, site).unwrap();
            for (r, setup) in &options.choices {
                let mut request = job.clone();
                request.exact_rates = setup
                    .net
                    .iter()
                    .filter(|(_, q)| *q > &whole(0))
                    .map(|(k, q)| (k.clone(), q.clone()))
                    .collect();
                let inputs: Amounts = setup
                    .net
                    .iter()
                    .filter(|(_, q)| *q < &whole(0))
                    .map(|(k, q)| (k.clone(), -q))
                    .collect();
                let scope = Scope {
                    db: options.db,
                    job: &request,
                    nodes: super::nodes::System::compile(&request,site).unwrap(),
                    raw: inputs.keys().cloned().collect(),
                    options: Map::from([(r.clone(), options.options[r].clone())]),
                    choices: Map::from([(r.clone(), setup.clone())]),
                    excluded: Map::new(),
                };
                let result = scope
                    .solve()
                    .unwrap_or_else(|e| panic!("{game} {site} {r}: {e}"));
                assert_eq!(result.ledger.operations[r].1, linear::Q::one());
                assert_eq!(result.ledger.inputs, inputs);
                total += 1;
            }
        }
    }
    assert_eq!(total, 1952);
}

#[test]
fn automatic_routes_respect_payload_and_can_replay_each_site() {
    let graph = include_str!("../../examples/network.json");
    let p = net(graph);
    assert_eq!(p["launches_per_min"], 6.);
    assert_eq!(p["shipments"][0]["item"], "superconductor");
    assert_eq!(p["shipments"][1]["item"], "tungsten-plate");
    assert_eq!(p["shipments"][0]["exact_per_min"], "1200");
    for site in p["sites"].as_object().unwrap().values() {
        let local = plan(site["job"].clone());
        assert_eq!(
            local.summary["operations"],
            site["production"]["operations"]
        );
        assert_eq!(local.summary["materials"], site["production"]["materials"]);
    }
    let mut cycle: Value = serde_json::from_str(graph).unwrap();
    cycle["routes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from":"aquilo","to":"fulgora","items":["barrel"]}));
    let blocked = net(&cycle.to_string());
    assert_eq!(
        blocked["startup_blocked"]["fulgora"]["light-oil-barrel"]["barrel"],
        1.
    );
    assert_eq!(
        blocked["startup_blocked"]["aquilo"]["empty-light-oil-barrel"]["light-oil-barrel"],
        1.
    );
}

#[test]
fn shipping_limits_drops_and_shelf_life() {
    let q = net(include_str!("../../examples/limited-route.json"));
    assert_eq!(q["launches_per_min"], 0.48);
    assert_eq!(q["shipments"][0]["per_min"], 240.);
    assert_eq!(q["shipments"][1]["per_min"], 240.);
    let drop = net(
        r#"{"sites":{"space-platform":{"raw":["iron-plate"]},"nauvis":{"per_min":{"iron-chest":60}}},"routes":[{"from":"space-platform","to":"nauvis","items":["iron-plate"]}]}"#,
    );
    assert!(drop["shipments"][0]["per_launch"].is_null());
    assert_eq!(drop["launches_per_min"], 0.);
    let mut graph: Value =
        serde_json::from_str(include_str!("../../examples/network.json")).unwrap();
    for item in ["rocket-silo", "water", "agricultural-science-pack"] {
        graph["routes"][0]["items"] = json!([item]);
        graph["routes"][0]["travel_s"] = json!(3599.999);
        assert!(network(&graph.to_string(), false).is_err(), "{item}");
    }
}

#[test]
fn machine_density_uses_the_active_ranking_or_a_lower_bound() -> Answer<()> {
    let mut job = Job::parse(r#"{"spm":60,"objective":"machine_occupancy"}"#)?;
    assert!(job.machine_density());
    job.optimize = vec![json!("area")];
    assert!(!job.machine_density());
    job.optimize.push(json!({"machine_occupancy":0.01}));
    assert!(job.machine_density());
    job.optimize.pop();
    job.constraints
        .insert("min_machine_occupancy".into(), json!(0.28));
    assert!(job.machine_density());
    Ok(())
}

#[test]
fn empty_buffer_sets_in_strip_replays_leave_receiver_defaults_intact() {
    let old = Job::parse(r#"{"per_min":{"iron-plate":60},"design":{"buffers":[]}}"#).unwrap();
    assert!(!old.design.contains_key("buffers"));
    let pinned = Job::parse(r#"{"per_min":{"iron-plate":60},"design":{"buffers":false}}"#).unwrap();
    assert_eq!(pinned.design["buffers"], false);
    assert!(Job::parse(r#"{"per_min":{"iron-plate":60},"design":{"buffers":[1]}}"#).is_err());
}

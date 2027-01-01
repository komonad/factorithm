use super::*;
use crate::board::P;

#[path = "item_contacts.rs"]
mod item_contacts;

#[test]
#[ignore = "imports staged construction blueprints with the official expansion prototypes"]
fn construction_imports() -> Result<()> {
    let path = std::env::var_os("FBG_CONSTRUCTION_LIST").ok_or("缺少施工蓝图清单")?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let cases: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let entries = rows(&cases)?;
    assert!(!entries.is_empty());
    for item in entries {
        let bp=text(&item["text"])?;
        assert_eq!(item["sha"], digest(bp.as_bytes()));
        let body=crate::exchange::decode(bp)?;
        assert!(!rows(&body["blueprint"]["entities"])?.is_empty());
    }
    let suite = Lab::open("construction",lab::Profile::Sockets)?;
    let observed=suite.benchmark(include_str!("lua/construction.lua"), &cases, entries.len() as u64 + 2, true)?;
    assert_eq!(rows(&observed)?.len(), entries.len());
    for (plan, record) in entries.iter().zip(rows(&observed)?) {
        assert_eq!(plan["sha"],record["sha"]);
        assert!(record["fault"].is_null(), "{} · {}", plan["id"],record["fault"]);
        let bp=crate::exchange::decode(text(&plan["text"])?)?;
        assert_eq!(record["entries"],rows(&bp["blueprint"]["entities"])?.len());
        assert_eq!(record["entries"],record["revived"],"{}",plan["id"]);
    }
    Ok(())
}

#[test]
#[ignore = "measures pressure-gated recipe changes with game prototypes"]
fn switch_drain_bench() -> Result<()> {
    let path = std::env::var_os("FBG_DRAIN_LIST").ok_or("缺少流体切换样本")?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let cases: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let suite = Lab::open("switch-drain", lab::Profile::Sockets)?;
    let observed = suite.benchmark(include_str!("lua/drain.lua"), &cases, 3900, true)?;
    assert_eq!(rows(&observed)?.len(), rows(&cases)?.len());
    for row in rows(&observed)? {
        println!("{row}");
        assert_eq!(row["crafts"], 0, "{row}");
        assert_eq!(row["leaked"], 0, "{row}");
    }
    Ok(())
}

#[path = "power_geometry.rs"]
mod power_geometry;

#[test]
fn switching_probe_attributes_shortages_to_the_observed_inventory() -> Result<()> {
    let spec = json!({"guards":[{"consumer":[2.5,3.5],"items":["steel-plate"]}]});
    let mut case = json!({"buffer_checks":[{
        "consumer":[2.5,3.5],"ticks":60,"shortage_ticks":12,
        "empty_ticks":{"steel-plate":0},"lack_ticks":{"steel-plate":0},
        "missing":{"pipe":12}
    }]});
    let faults = checks::buffers(&spec, &case, 1)?;
    assert_eq!(faults.len(), 1);
    let message = checks::buffer_reason(&faults[0]);
    assert!(message.contains("pipe 12"));
    assert!(!message.contains("缓存空置"));
    case["buffer_checks"][0]["empty_ticks"]["steel-plate"] = json!(2);
    let reason = checks::buffer_reason(&checks::buffers(&spec, &case, 1)?[0]);
    assert!(reason.contains("缓存空置 steel-plate 2"));
    assert!(reason.contains("pipe 12"));
    Ok(())
}

#[test]
fn enrichment_stock_is_bound_to_the_placed_centrifuges() -> Result<()> {
    let mut config: Value =
        serde_json::from_str(include_str!("../../examples/kovarex.json")).unwrap();
    config["attempts"] = json!(1);
    let mut layout: Value = serde_json::from_str(&crate::generate(&config.to_string())?).unwrap();
    let spec = Spec::build(&layout, "enrichment")?;
    let machines = layout["metrics"]["machines"].as_u64().unwrap();
    assert!(machines > 0);
    let stock = machines * 40;
    assert_eq!(spec.raw["initial_stock"]["total"], stock);
    for invalid in [json!(stock + 1), json!(stock - 40), json!(0), Value::Null] {
        layout["initial_stock"]["total"] = invalid;
        assert!(Spec::build(&layout, "enrichment").is_err());
    }
    Ok(())
}

#[test]
#[ignore = "runs a seeded enrichment loop through an outlet stall in Factorio"]
fn enrichment_restart() -> Result<()> {
    let mut config: Value =
        serde_json::from_str(include_str!("../../examples/kovarex.json")).unwrap();
    config["attempts"] = json!(1);
    let layout: Value = serde_json::from_str(&crate::generate(&config.to_string())?).unwrap();
    let measurement = validate(
        &layout,
        &json!({"job":"enrichment-restart","copies":1,"native":true,
        "period":1,"warmup":300,"stall":[120,210],"seconds":600}),
    )?;
    assert_eq!(measurement["passed"], true);
    let case = &measurement["cases"][0];
    assert_eq!(
        case["initial_stock"]["total"],
        40 * layout["metrics"]["machines"].as_u64().unwrap()
    );
    assert_eq!(case["outputs"][0]["demand"]["withdrawn"], 600);
    assert!(case["flows"]["uranium-235"]["produced"].as_f64().unwrap() >= 599.);
    Ok(())
}

#[test]
#[ignore = "runs eight minutes on 48 biochambers on Gleba"]
fn gleba_freshness_experiment() -> Result<()> {
    let lab = Lab::new("gleba-freshness")?;
    let raw = lab.benchmark(include_str!("lua/gleba.lua"), &json!({}), 28801, true)?;
    let rows = raw.as_array().ok_or("missing biochamber records")?;
    assert_eq!(rows.len(), 48);
    for row in rows {
        let mean = |i: usize| {
            row["freshness_sum"][i].as_f64().unwrap() / row["counts"][i].as_f64().unwrap()
        };
        let target = 1. - (row["flux"].as_f64().unwrap() + row["egg"].as_f64().unwrap()) / 2.;
        assert!((mean(0) - target).abs() < 0.01, "{row}");
        assert!(row["crafts_after"].as_u64().unwrap() > 0, "{row}");
        match row["stop"].as_str().unwrap() {
            "none" => assert!((mean(1) - target).abs() < 0.01, "{row}"),
            "supply" => {
                let field = if row["drain"] == true {
                    "cleared"
                } else {
                    "remaining"
                };
                assert!(row[field].as_u64().unwrap() > 0, "{row}");
                assert!((mean(2) - target).abs() < 0.01, "{row}");
            }
            "output" => {
                assert_eq!(row["counts"][1], 0);
                assert!(mean(2) < mean(0), "{row}");
                assert!(
                    row["counts"][2].as_u64() > row["crafts_after"].as_u64(),
                    "{row}"
                );
            }
            _ => panic!("unknown pause {row}"),
        }
    }
    Ok(())
}

#[test]
#[ignore = "runs a pickup and ejection matrix in Factorio"]
fn recycler_pickup() -> Result<()> {
    use crate::board::{dimensions, tiles, BULK};
    for mirror in [false, true] {
        let mut poses = vec![];
        for d in 0..4 {
            let body = tiles(P(0, 0), dimensions("recycler", d)).collect::<BTreeSet<_>>();
            let drop = crate::recovery::ejection(P(0, 0), d, mirror);
            for &p in &body {
                for face in 0..4 {
                    if body.contains(&p.step(face, 1)) {
                        continue;
                    }
                    for (arm, reach) in [(BULK, 1), (crate::inserters::LONG, 2)] {
                        let hand = p.step(face, reach);
                        let target = hand.step(face, reach);
                        for outlet in ["arm", "blocked", "chest", "full", "empty"] {
                            if (hand == drop) != (outlet == "arm") {
                                continue;
                            }
                            poses.push(json!({
                            "direction":d, "mirror":mirror,"arm":arm, "facing":face ^ 2, "outlet":outlet,
                            "x":hand.0,"y":hand.1,"tx":target.0,"ty":target.1,
                            "dx":drop.0,"dy":drop.1,
                        }));
                        }
                    }
                }
            }
        }
        let rows = Lab::new(if mirror {
            "mirrored-pickup"
        } else {
            "recycler-pickup"
        })?
        .benchmark(
            include_str!("lua/recycler_pickup.lua"),
            &json!(poses),
            2401,
            true,
        )?;
        let rows = rows.as_array().ok_or("missing pickup records")?;
        assert_eq!(rows.len(), poses.len());
        assert_eq!(rows.len(), 372);
        assert!(rows
            .iter()
            .any(|r| r["outlet"] == "empty" && r["on_ground"].as_u64() > Some(0)));
        for row in rows {
            assert!(row["finished"].as_u64().unwrap() > 0, "{row}");
            // A concurrent pickup can take the first output before it spills.
            if row["outlet"] != "empty" {
                assert_eq!(row["on_ground"], 0, "{row}");
            }
            if row["outlet"] == "chest" {
                assert!(row["by_drop"].as_u64().unwrap() > 0, "{row}");
            } else {
                assert!(row["by_arm"].as_u64().unwrap() > 0, "{row}");
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "verifies both transfer directions of every recycler pair in Factorio"]
fn recycler_pair_geometry() -> Result<()> {
    let poses = crate::recovery::pairs::catalog()
        .iter()
        .map(|p| p.report())
        .collect::<Vec<_>>();
    let lab = Lab::new("pair-geometry")?;
    let raw = lab.benchmark(
        include_str!("lua/pair_geometry.lua"),
        &json!(poses),
        3601,
        true,
    )?;
    let rows = raw.as_array().ok_or("missing transfer records")?;
    assert_eq!(rows.len(), poses.len() * 2);
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row["pose"], index / 2 + 1);
        assert_eq!(row["seed"], index % 2 + 1);
        assert!(
            row["received"].as_u64().unwrap() > 0,
            "{row} {:?}",
            poses[index / 2]
        );
    }
    Ok(())
}

#[test]
#[ignore = "runs a two-minute Factorio experiment on 144 recycler pairs"]
fn recycler_pair_experiment() -> Result<()> {
    let lab = Lab::new("recycler-pairs")?;
    let rows = lab.benchmark(
        include_str!("lua/recycler_pairs.lua"),
        &json!({}),
        7201,
        true,
    )?;
    let rows = rows.as_array().ok_or("missing recycler pair records")?;
    assert_eq!(rows.len(), 144);
    for row in rows {
        assert!(row["withdrawn_30"].as_u64().unwrap() > 0);
        assert!(row["a_30"].as_u64().unwrap() > 0);
        assert!(row["b_120"].as_u64().unwrap() > 0);
    }
    Ok(())
}

fn sample(id: &str, site: &str) -> Spec {
    Spec {
        raw: json!({"id":id,"native":true,"surface":site,"properties":{},"entities":3,"modules":0,
            "width":16,"height":12,"sinks":[{"name":"iron-plate","rate":2.}]}),
        checksum: String::new(),
        startup: 0,
        equipment: json!({}),
        counts: json!({}),
        belts: BTreeSet::new(),
        observed: Default::default(),
    }
}

#[test]
fn strict_delivery_counts_whole_seconds_and_both_lanes() {
    let strict = Options::parse(&json!({})).unwrap().strict;
    assert!(strict);
    let misses = |samples: &[f64], target: f64, strict: bool| {
        checks::failures("iron-plate", target, samples, None, strict).unwrap()
    };
    assert_eq!(misses(&[1., 3.], 2., true), 1);
    assert_eq!(misses(&[1., 3.], 2., false), 0);
    assert_eq!(misses(&[0., 1.], 0.25, true), 1);
    let capacity = data().belt_rate("iron-plate");
    assert_eq!(misses(&[capacity - 4., capacity + 4.], capacity, false), 2);
    assert_eq!(
        checks::failures(
            "iron-plate",
            capacity,
            &[capacity],
            Some(&[capacity, 0.]),
            false
        )
        .unwrap(),
        1
    );
    assert!(checks::values(&json!([1.1]), false).is_err());
    assert_eq!(checks::values(&json!([1.1]), true).unwrap(), [1.1]);
}

#[test]
fn explicit_warmup_is_respected_even_when_shorter_than_the_forecast() {
    let mut s = sample("cold", "aquilo");
    s.startup = 1000;
    let auto = Options::parse(&json!({}))
        .unwrap()
        .window(std::slice::from_ref(&s))
        .unwrap();
    assert_eq!(auto.warmup, 1230);
    let manual = Options::parse(&json!({"warmup":45}))
        .unwrap()
        .window(&[s])
        .unwrap();
    assert_eq!(manual.warmup, 45);
    assert!(Options::parse(&json!({"warmup":0})).is_err());
    assert!(Options::parse(&json!({"seconds":0})).is_err());
}

#[test]
fn each_native_planet_has_private_production_counters() {
    let specs = [
        sample("a", "nauvis"),
        sample("b", "fulgora"),
        sample("c", "nauvis"),
        sample("d", "space-platform"),
        sample("e", "space-platform"),
    ];
    assert_eq!(batches(&specs), [vec![0, 1, 3, 4], vec![2]]);
}

#[test]
fn ground_supply_can_share_the_edge_of_the_measured_power_grid() -> Result<()> {
    let mut config: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/iron-turbo.json")).unwrap();
    config["attempts"] = json!(2);
    let mut layout: Value = serde_json::from_str(&crate::generate(&config.to_string())?).unwrap();
    layout["native"] = json!(true);
    let spec = Spec::build(&layout, "smelting")?;
    let external = &spec.raw["power"]["external"];
    assert_eq!(external["name"], crate::board::POWER);
    assert!(spec.counts.get(crate::board::POWER).is_none());
    assert!(spec.counts.get("medium-electric-pole").is_some());
    let mut case = json!({"properties":spec.raw["properties"],"environment":{
        "kind":"planet","name":"nauvis","external_power":external}});
    checks::environment(&spec.raw, &case)?;
    case["environment"]["external_power"]["position"]["x"] = json!(99);
    assert!(checks::environment(&spec.raw, &case).is_err());
    case["environment"]["external_power"] = Value::Null;
    assert!(checks::environment(&spec.raw, &case).is_err());
    Ok(())
}

#[test]
fn platform_power_is_outside_the_measured_blueprint() -> Result<()> {
    let mut config: Value =
        serde_json::from_str(include_str!("../../examples/platform.json")).unwrap();
    let direct: Value = serde_json::from_str(&crate::generate(&config.to_string())?).unwrap();
    config["surface"] = json!("auto");
    config["power"] = json!({"pole":"small-electric-pole","alignment":"strict"});
    config["constraints"] = json!({"construction":"connected","max_construction_missing":0,
        "max_poles":0,"max_roboports":0});
    let plan: Value = serde_json::from_str(&crate::plan(&config.to_string())?).unwrap();
    let bound = &plan["lower_bound"];
    assert_eq!(plan["surface"], "space-platform");
    assert_eq!(
        bound["area"],
        num(&bound["fractional_production"])?.ceil() as u64 + 1
    );
    let mut layout: Value = serde_json::from_str(&crate::generate(&config.to_string())?).unwrap();
    assert!(direct["blueprint"] == layout["blueprint"]);
    layout["native"] = json!(false);
    let spec = Spec::build(&layout, "orbit")?;
    assert!(native(&spec.raw));
    assert!(spec.counts.get(crate::board::POWER).is_none());
    assert!(spec.raw["power"].get("pole").is_none());
    let external = &spec.raw["power"]["external"];
    assert_eq!(external["name"], crate::board::POWER);
    assert!(num(&external["position"]["x"])? + 1. <= num(&spec.raw["left"])?);
    let mut case = json!({"properties":spec.raw["properties"],"environment":{
        "kind":"platform","orbit":"nauvis","external_power":external}});
    checks::environment(&spec.raw, &case)?;
    case["environment"]["external_power"]["position"]["x"] = spec.raw["left"].clone();
    assert!(checks::environment(&spec.raw, &case).is_err());
    case["environment"]["external_power"] = Value::Null;
    assert!(checks::environment(&spec.raw, &case).is_err());
    Ok(())
}

#[test]
fn platform_routing_ignores_station_reservations() -> Result<()> {
    let mut config: Value =
        serde_json::from_str(include_str!("../../examples/propellants.json")).unwrap();
    config["power"] = json!({"alignment":"strict"});
    config["allocation"] = json!({"reserve_power":64, "reserve_margin":0.2});
    config["constraints"] = json!({"construction":"connected","max_poles":0,"max_roboports":0});
    let layout: Value = serde_json::from_str(&crate::generate(&config.to_string())?).unwrap();
    let spec = Spec::build(&layout, "fluids")?;
    assert!(spec.counts.get(crate::board::POWER).is_none());
    assert_eq!(spec.raw["sinks"].as_array().unwrap().len(), 2);
    assert!(supply::control([&spec.raw]).contains("c.environment.external_power"));
    let ground = Spec::build(&gear_factory(), "ground")?;
    assert!(ground.counts.get(crate::board::POWER).is_none());
    assert_eq!(ground.raw["power"]["external"]["name"], crate::board::POWER);
    assert!(!native(&ground.raw));
    assert!(supply::control([&ground.raw, &spec.raw]).contains("power source count"));
    Ok(())
}

#[test]
fn replica_evidence_is_per_position_and_cannot_pool_outputs() {
    let s = sample("a", "nauvis");
    let w = Window {
        strict: true,
        warmup: 10,
        seconds: 2,
    };
    let mut cfg = replicas::Settings::for_spec(2, &s.raw, w).unwrap();
    cfg.consecutive_s = 2;
    let plot = |x: i32, v: u64| {
        json!({"x":x,"y":0,"environment":{"kind":"planet","name":"nauvis"},
        "properties":{},"errors":[],"entities":3,"modules":0,"outputs":[{"item":"iron-plate","target":2.,"samples":[v,2]}]})
    };
    let mut report = json!({"elapsed":120,"plots":[plot(10,1),plot(30,3)]});
    let tests = replicas::evaluate(&report, &cfg, Some(&s), 10).unwrap();
    assert_eq!(tests["failures"], 1);
    assert_eq!(tests["passed"], false);
    report["plots"][1]["x"] = json!(10);
    assert!(replicas::evaluate(&report, &cfg, Some(&s), 10).is_err());
    cfg.rounds = 0;
    assert!(cfg.schedule(10).is_err());
}

#[test]
fn occupancy_is_bound_to_each_declared_surface_tile() {
    let mut s = sample("a", "nauvis");
    s.belts.extend([P(1, 2), P(2, 2)]);
    let w = Window {
        warmup: 1,
        seconds: 1,
        strict: true,
    };
    let mut c = json!({"snapshots":1,"surface_lanes":[[2.5,2.5,1,1,2,4],[1.5,2.5,1,0,1,0]]});
    observations::lanes(&mut c, &s, w, false, true, &mut Vec::new()).unwrap();
    assert_eq!(c["surface_usage"]["occupied_fraction"], 0.75);
    c["surface_lanes"][0][0] = json!(2.5);
    assert!(observations::lanes(&mut c, &s, w, false, true, &mut Vec::new()).is_err());
}

#[test]
fn coverage_produces_an_offline_draft_without_certifying_it() {
    let opts =
        json!({"surface":"nauvis","offline":true,"attempts":2,"recipes":["iron-gear-wheel"]});
    let result = coverage(&opts).unwrap();
    let r = &result["recipes"]["iron-gear-wheel"];
    assert_eq!(r["status"], "draft");
    assert!(result.get("passed").is_none());
    let mut layout = r["evidence"]["layout"].clone();
    let data = specimen(&layout, "sample").unwrap();
    assert_eq!(data["surface"], "nauvis");
    layout["blueprint_sha256"] = json!("invalid");
    assert!(specimen(&layout, "sample").is_err());
}

#[test]
fn validation_rejects_declared_malformed_meter_or_buffer() {
    let b = crate::board::Board::default();
    for layout in [
        json!({"guards":[{"consumer":[1.5,2.5]}]}),
        json!({"meters":[{"item":"iron-plate","tile":[0,1]}]}),
        json!({"regulators":[{}]}),
    ] {
        assert!(observations::bind(&b, &layout, &mut json!({})).is_err());
    }
}

fn gear_factory() -> Value {
    let cfg = json!({"surface":"nauvis","attempts":2,"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"]});
    let mut result: Value =
        serde_json::from_str(&crate::generate(&cfg.to_string()).unwrap()).unwrap();
    result["id"] = json!("gears");
    result
}

#[test]
fn mixed_modules_bind_machine_and_beacon_inventory_to_the_probe() {
    let job = json!({
        "per_min":{"iron-gear-wheel":1200},"raw":["iron-plate"],
        "buildings":{"iron-gear-wheel":"assembling-machine-3"},
        "productivity_modules":{"iron-gear-wheel":2},
        "modules":{"productivity":{"tier":2,"quality":"rare"},
            "speed":{"tier":1,"quality":"normal"},"beacon":{"quality":"epic"}},
        "attempts":3,"seed":4
    });
    let mut layout: Value =
        serde_json::from_str(&crate::generate(&job.to_string()).unwrap()).unwrap();
    let spec = Spec::build(&layout, "mixed").unwrap();
    let n = layout["metrics"]["beacons"].as_u64().unwrap();
    assert!(n > 0);
    assert_eq!(
        spec.raw["module_qualities"],
        json!({"rare":2,"normal":2,"epic":2*n})
    );
    assert_eq!(spec.raw["module_items"]["speed"]["name"], "speed-module");
    assert_eq!(spec.raw["module_items"]["beacon"]["name"], "speed-module-3");
    let script = supply::control([&spec.raw]);
    assert!(script.contains("ids.productivity"));
    assert!(script.contains("ids.beacon"));
    for (role, key, bad) in [
        ("productivity", "tier", json!(1)),
        ("speed", "quality", json!("rare")),
        ("beacon", "tier", json!(2)),
    ] {
        let slot = &mut layout["modules"][role][key];
        let prev = std::mem::replace(slot, bad);
        assert!(Spec::build(&layout, "mixed").is_err());
        layout["modules"][role][key] = prev;
    }
}

#[test]
fn native_entry_points_reject_incompatible_experiments_before_launch() {
    assert!(measure(&[], &json!({})).is_err());
    let layout = gear_factory();
    let mut variant = layout.clone();
    assert!(measure(&[layout.clone(), variant.clone()], &json!({})).is_err());
    variant["id"] = json!("other");
    variant["outputs_s"]["iron-gear-wheel"] = json!(3.);
    assert!(benchmark(&[layout.clone(), variant], &json!({})).is_err());
    assert!(benchmark(
        std::slice::from_ref(&layout),
        &json!({"cols":2,"rows":3,"copies":8})
    )
    .is_err());
    assert!(validate(&layout, &json!({"levels":{"unavailable":1}})).is_err());
    assert!(validate(&layout, &json!({"seconds":u64::MAX})).is_err());
    assert!(validate(&layout, &json!({"copies":usize::MAX})).is_err());
    assert!(coverage(&json!({"offline":true,"recipes":["not-in-catalog"]})).is_err());
    assert!(verify_network(&json!({}), &json!({})).is_err());
    let mut local = json!({"sites":{"nauvis":{}},"shipments":[]});
    assert_eq!(
        verify_network(&local, &json!({})).unwrap()["status"],
        "local"
    );
    local["startup_blocked"] = json!({"nauvis":{"cycle":{"iron-plate":1}}});
    assert_eq!(
        verify_network(&local, &json!({})).unwrap()["status"],
        "planning-only"
    );
}

#[test]
fn pickup_samples_require_empty_hands_and_matching_time_bounds() {
    let mut hand = json!({"occupied_ticks": 60});
    checks::pickup_wait(&hand, 3).unwrap();
    hand["pickup_wait"] = json!({"stone":{"first_s":1,"last_s":3,"samples":2,"peak_items":32}});
    checks::pickup_wait(&hand, 3).unwrap();
    for (field, v) in [
        ("first_s", 0),
        ("first_s", 3),
        ("last_s", 4),
        ("samples", 1),
        ("samples", 3),
        ("peak_items", 0),
    ] {
        let mut bad = hand.clone();
        bad["pickup_wait"]["stone"][field] = json!(v);
        assert!(checks::pickup_wait(&bad, 3).is_err());
    }
    hand["occupied_ticks"] = json!(61);
    assert!(checks::pickup_wait(&hand, 3).is_err());
}

#[test]
fn inventory_pressure_bounds_include_both_stall_boundaries() {
    let spec = json!({"storage":[{"center":[1.5,2.5],"open":2}]});
    let mut case = json!({
        "storage":[{"center":[1.5,2.5],"open":2,"peak":15,"peak_slots":2,
            "before_stall":3,"at_release":10,"opening":7,"closing":1}],
        "storage_pressure":{"peak":15,"samples":241,"before_stall":3,"at_release":10}
    });
    let w = Window { warmup: 3, seconds: 2, strict: false };
    let check = |v: &Value| observations::storage(&spec, v, w, &[1, 2]);
    check(&case).unwrap();
    for (key, value) in [("samples", 240), ("peak", 11), ("peak", 16), ("at_release", 9)] {
        let mut changed = case.clone();
        changed["storage_pressure"][key] = json!(value);
        assert!(check(&changed).is_err());
    }
    case["storage_pressure"] = Value::Null;
    assert!(check(&case).is_err());
    observations::storage(&spec, &case, w, &[]).unwrap();
}

#[test]
fn invalid_probe_positions_and_overflows_are_rejected() {
    let mut s = sample("sample", "nauvis");
    let p = P(3, 4);
    s.observed.insert(
        p,
        crate::board::Entity::new(crate::board::BULK, p, 0, json!({})),
    );
    let mut case = json!({"arms":1,"no_target":0,"hands":[{"name":"bulk-inserter","quality":"legendary","position":{"x":3.5,"y":4.5}}]});
    observations::positions(&s, &case, true).unwrap();
    case["hands"][0]["position"]["x"] = json!(4.5);
    assert!(observations::positions(&s, &case, true).is_err());
    assert!(sum_counts([json!(1), json!(u64::MAX)].iter()).is_err());
}

#[test]
fn coverage_keeps_distinct_preheating_times_for_the_same_product() {
    let report=coverage(&json!({"surface":"all","recipes":["iron-gear-wheel"],"offline":true,"attempts":3,"evidence":false})).unwrap();
    assert_eq!(report["total"], 6);
    assert_eq!(report["counts"]["draft"], 6);
    assert_eq!(report["warmup_by_surface"]["aquilo"], 660);
    assert_eq!(report["warmup_by_surface"]["nauvis"], 90);
    assert_eq!(report["seconds"], 60);
    assert_eq!(report["strict"], true);
}

#[test]
fn replay_distinguishes_shortfalls_from_changed_evidence() {
    let layout = gear_factory();
    let layouts = std::slice::from_ref(&layout);
    let options = json!({"strict":true,"warmup":1,"seconds":2,"activity":false,"arm_activity":false,"surface_activity":false});
    let cfg = Options::parse(&options).unwrap();
    let (specs, levels) = cfg.inputs(layouts).unwrap();
    let s = &specs[0];
    let window = cfg.window(&specs).unwrap();
    let mut inputs = Vec::new();
    let mut machines = Vec::new();
    let mut arms = 0;
    let mut outputs = Vec::new();
    for e in s.observed.values() {
        let (x, y) = e.center();
        let p = json!({"x":x,"y":y});
        if spec::is_output(e) {
            outputs.push(json!({"position":p,"name":"iron-gear-wheel","target":2,"total":4,"rate":2,"lanes":[4,0],"series":[0,1,3]}));
        } else if e.external() {
            inputs.push(json!({"position":p,"kind":"item","a":"iron-plate","b":"iron-plate"}));
        } else if e.name.ends_with("inserter") {
            arms += 1;
        } else {
            let model = &s.raw["loadouts"][0];
            machines.push(json!({"name":e.name,"position":p,"recipe":"iron-gear-wheel","productivity_modules":model[1],"speed_modules":model[2],"crafts":4,"speed":8,"towers":[]}));
        }
    }
    let n = &s.raw["modules"];
    let module_types = if n == 0 {
        json!({})
    } else {
        json!({"legendary":n})
    };
    let mut c = json!({"id":"gears","surface":"nauvis","properties":s.raw["properties"],"errors":[],
        "environment":{"external_power":s.raw["power"]["external"]},
        "revived":s.raw["entities"],"counts":s.counts,"equipment":s.equipment,"modules":n,"installed":n,
        "module_qualities":module_types,"arms":arms,"no_target":0,"machines":machines,
        "inputs":inputs,"outputs":outputs,"buffer_checks":[],"flows":{"iron-gear-wheel":{"produced":4}}});
    checks::inspect(&mut c, s, window, &cfg, &levels).unwrap();
    assert_eq!(c["errors"], json!([]));
    let script = delivery::instrument(specs.iter().map(|v| &v.raw), &cfg.period);
    let mut report = json!({"seconds":2,"warmup":1,"warmup_policy":1,"strict":true,"copies":1,"levels":levels,
        "activity":false,"arm_activity":false,"surface_activity":false,"stall":[],
        "passed":false,"strict_passed":false,"control_sha256":digest(script.as_bytes()),"cases":[c],
        "version":{"base":data().version,"flib":"0.17.2","EditorExtensions":"2.6.1","science-eda-lab":"0.1.0"},
        "dependencies":{"flib_0.17.2.zip":digest(&[]),"EditorExtensions_2.6.1.zip":digest(&[])}});
    assert_eq!(review(layouts, &report, &options).unwrap()["passed"], false);
    assert!(audit(layouts, &report, &options).is_err());
    report["cases"][0]["outputs"][0]["series"] = json!([0, 2, 2]);
    assert!(review(layouts, &report, &options).is_err());
    checks::inspect(&mut report["cases"][0], s, window, &cfg, &levels).unwrap();
    report["passed"] = json!(true);
    report["strict_passed"] = json!(true);
    assert_eq!(
        audit(layouts, &report, &options).unwrap()["strict_passed"],
        true
    );
    report["control_sha256"] = json!(digest(b"different"));
    assert!(review(layouts, &report, &options).is_err());
}

#[test]
#[ignore = "requires a local Factorio installation"]
fn side_loading_underground_mouths_selects_exactly_one_lane() -> Result<()> {
    let report =
        Lab::new("lane-probe")?.benchmark(include_str!("lua/lanes.lua"), &json!({}), 4801, true)?;
    let rows = report.as_array().unwrap();
    assert_eq!(rows.len(), 36);
    for row in rows {
        let per_lane = match row["prefix"].as_str().unwrap() {
            "" => 450,
            "fast-" => 900,
            "express-" => 1350,
            "turbo-" => 1800,
            _ => unreachable!(),
        };
        let north = row["direction"] == 0;
        let entrance = row["kind"] == "input";
        let both = row["source"] == "double";
        let copper = north == entrance;
        let mut output = [0; 4];
        output[2 * usize::from(!north) + usize::from(copper)] = per_lane;
        assert_eq!(row["a"], json!(output), "{row}");
        assert_eq!(
            row["b"],
            json!([0, 0, if both { per_lane } else { 0 }, 0]),
            "{row}"
        );
        let supply = [
            i32::from(both || !copper) * per_lane,
            i32::from(copper) * per_lane,
        ];
        assert_eq!(row["feed"], json!(supply), "{row}");
    }
    Ok(())
}

#[test]
#[ignore = "runs metered propellant receivers including a commissioning stall in Factorio"]
fn propellants_are_withdrawn_from_both_networks() -> Result<()> {
    let mut job: Value =
        serde_json::from_str(include_str!("../../examples/propellants.json")).unwrap();
    job["attempts"] = json!(3);
    job["placement"] = json!("adaptive");
    let layout: Value = serde_json::from_str(&crate::generate(&job.to_string())?).unwrap();
    let options = json!({"job":"propellant-meter","native":true,"copies":1,"period":1,
        "warmup":120,"stall":[20,60],"seconds":120});
    let r = validate(&layout, &options)?;
    assert_eq!(r["passed"], true);
    for o in r["cases"][0]["outputs"].as_array().unwrap() {
        assert!((o["delivery"]["withdrawn"].as_f64().unwrap() - 72000.).abs() < 1e-4);
        assert!((o["total"].as_f64().unwrap() - 72000.).abs() < 1e-3);
    }
    audit(std::slice::from_ref(&layout), &r, &options)?;
    Ok(())
}

#[test]
#[ignore = "runs continuous feed and drain intervals for every recycler link mode"]
fn recovery_transfer_frontier() -> Result<()> {
    use crate::recovery::pairs::{catalog, Link};
    for (job, arms) in [("recovery-frontier", false), ("recovery-arms", true)] {
        let mut modes = BTreeSet::new();
        let mut options = catalog()
            .iter()
            .filter(|p| p.extracts() == arms)
            .collect::<Vec<_>>();
        options.sort_by_key(|p| (p.size.area(), p.size.1));
        let poses = options
            .into_iter()
            .filter(|p| modes.insert((p.bins(), p.transfer.map(Link::pickup))))
            .map(|p| p.report())
            .collect::<Vec<_>>();
        assert_eq!(poses.len(), if arms { 3 } else { 4 });
        let raw = Lab::new(job)?.benchmark(
            include_str!("lua/recovery_frontier.lua"),
            &json!(poses),
            21601,
            true,
        )?;
        let rows = raw.as_array().ok_or("missing recovery samples")?;
        assert_eq!(rows.len(), poses.len() * 2 * 7 * 6);
        for row in rows {
            assert!(row["120"]["taken"].as_u64() > Some(0), "{row}");
            assert!(row["360"]["remaining"].is_u64(), "{row}");
            if row["ab"] == "bin" || row["ba"] == "bin" {
                assert_eq!(row["360"]["remaining"], 0, "{row}");
            }
        }
    }
    Ok(())
}

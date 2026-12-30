use super::*;
use std::path::Path;

fn parse(line: &str) -> Result<Args> {
    Args::parse(line.split_whitespace().map(str::to_owned).collect())
}

#[test]
fn prototype_export_requires_a_destination_directory() {
    let cmd = parse("prototypes -o extracted --fresh").unwrap();
    assert_eq!(files::directory(&cmd), Some(Path::new("extracted")));
    assert_eq!(cmd.runtime, json!({"fresh": true}));
    assert_eq!(parse("prototypes -o extracted").unwrap().runtime, json!({}));
    for args in [
        "prototypes",
        "prototypes -o -",
        "prototypes -o dump.json",
        "prototypes input -o extracted",
        "prototypes -o extracted --seconds 1",
    ] {
        assert!(parse(args).is_err(), "{args}");
    }
}

#[test]
fn explicit_targets_replace_the_previous_set_without_rounding() {
    let cmd=parse("plan --target steel-plate=1/3 input.json --planner auto --target copper-plate=4.25 --objective inputs").unwrap();
    let mut cfg = json!({"spm":100,"planner":"fixed","objective":"cost"});
    cmd.apply(&mut cfg).unwrap();
    assert_eq!(
        cfg,
        json!({"per_min":{"steel-plate":"1/3","copper-plate":"4.25"},"planner":"auto","objective":"inputs"})
    );
    assert_eq!(cmd.at_most_one().unwrap(), Some(Path::new("input.json")));
    assert!(fbg_core::plan(&cfg.to_string()).is_ok());
    let cmd = parse("generate --spm=10 --no-switches --seed 0").unwrap();
    let mut cfg = json!({"per_min":{"iron-plate":10},"constraints":{"minimum_input_belts":true},"floor":{"seed":42}});
    cmd.apply(&mut cfg).unwrap();
    assert!(cfg.get("per_min").is_none());
    assert_eq!(cfg["spm"], 10.);
    assert_eq!(
        cfg["constraints"],
        json!({"minimum_input_belts":true,"switches":false})
    );
    assert_eq!(cfg["floor"], json!({}));
}

#[test]
fn placement_threads_stay_out_of_layout_and_game_settings() {
    let a = parse("generate --threads=3 --attempts 7 --verify --seconds 20 --progress").unwrap();
    assert!(a.progress);
    assert!(a.config.get("progress").is_none());
    assert!(!parse("generate").unwrap().progress);
    assert_eq!(a.threads, Some(3));
    assert_eq!(a.config, json!({"attempts":7}));
    assert_eq!(a.runtime, json!({"seconds":20}));
    assert_eq!(parse("generate --threads 1").unwrap().threads, Some(1));
    assert_eq!(parse("generate").unwrap().threads, None);
    for bad in [
        "generate --progress=1",
        "plan --progress",
        "generate --threads",
        "generate --threads 0",
        "generate --threads 2.3",
        "generate --threads 2 --threads=3",
        "validate --threads 2",
        "plan --threads 2",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn command_selection_separates_layout_and_simulation() {
    let task=parse("generate - --verify --native --warmup auto --seconds=20 --stall 5 10 --strict --copies 4 -o out").unwrap();
    assert!(task.verify);
    assert_eq!(
        task.runtime,
        json!({"warmup":"auto","native":true,"seconds":20,"stall":[5,10],"strict":true,"copies":4})
    );
    assert_eq!(files::directory(&task), Some(Path::new("out")));
    let feedback = parse("generate --verify --candidates 3 --sample 5 --no-repair").unwrap();
    assert_eq!(feedback.config, json!({"sample":5}));
    assert_eq!(feedback.runtime, json!({"candidates":3,"repair":false}));
    assert!(files::options(&feedback, json!({})).is_ok());
    let planned = parse("network test.json --generate --out output.json").unwrap();
    assert!(planned.generate && !planned.verify);
    assert!(files::directory(&planned).is_none());
    let verified = parse("network test.json --verify").unwrap();
    assert!(verified.generate && verified.verify);
    let replay = parse("review report.json --options params.json layout.json").unwrap();
    assert_eq!(replay.paths.len(), 2);
    assert_eq!(replay.options.as_deref(), Some(Path::new("params.json")));
}

#[test]
fn options_are_typed_and_ambiguous_requests_are_rejected() {
    for bad in [
        "plan --target plate=12 --spm 4",
        "plan --target x=1 --target x=2",
        "plan --unknown 0",
        "plan --objective --planner auto",
        "generate --layout-only --verify",
        "generate --target x=1 --spm=NaN",
        "generate --candidates 5",
        "generate --no-repair",
        "validate --candidates 4",
        "validate x --warmup soon",
        "measure - -",
        "measure - --options -",
        "validate x --mean --strict",
        "benchmark x --stall 1",
        "coverage --recipe iron-plate,iron-plate",
        "recipes --all=false",
        "generate -o a -o b",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    let micro =
        parse("microbenchmark --method direct-fast --method belt-mixed --profiles 0").unwrap();
    assert_eq!(
        micro.runtime,
        json!({"methods":["direct-fast","belt-mixed"],"profiles":0})
    );
    let options = parse("benchmark one two --no-baseline --mean --cols=4 --rows 8").unwrap();
    assert_eq!(
        options.runtime,
        json!({"strict":false,"baseline":false,"cols":4,"rows":8})
    );
    let selected =
        parse("coverage --surface all --offline --recipe iron-plate,copper-plate").unwrap();
    assert_eq!(
        selected.runtime,
        json!({"surface":"all","offline":true,"recipes":["iron-plate","copper-plate"]})
    );
}

#[test]
fn options_override_only_specified_fields() {
    let task = parse("validate layout.json --seconds 90 --mean --no-hands").unwrap();
    let options = files::options(
        &task,
        json!({"seconds":30,"warmup":200,"strict":true,"arm_activity":true}),
    )
    .unwrap();
    assert_eq!(
        options,
        json!({"warmup":200,"seconds":90,"strict":false,"arm_activity":false})
    );
    assert_eq!(
        files::parse("\u{feff}{\"config\":true}").unwrap(),
        json!({"config":true})
    );
    assert_eq!(status(&json!({"passed":true})), ACCEPTED);
    assert_eq!(status(&json!({"passed":false})), SHORTFALL);
    assert_eq!(status(&json!({"status":"planning-only"})), SHORTFALL);
}

#[test]
fn inspection_uses_the_encoded_entities_and_rejects_books() {
    let layout: Value = files::parse(
        &fbg_core::generate(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"]}"#).unwrap(),
    )
    .unwrap();
    let doc = files::blueprint(&layout.to_string()).unwrap();
    let stats = fbg_core::inspect_geometry(&doc["blueprint"]).unwrap();
    for k in [
        "depth",
        "interface_width",
        "area",
        "machines",
        "machine_tiles",
        "machine_occupancy",
        "non_routing_tiles",
        "non_routing_occupancy",
        "manhattan_hull",
    ] {
        assert_eq!(stats[k], layout["metrics"][k], "{k}");
    }
    assert_eq!(stats["beacons"], layout["metrics"]["regularity"]["beacons"]);
    assert_eq!(
        fbg_core::regularity::measure(&doc["blueprint"]).unwrap(),
        layout["metrics"]["regularity"]
    );
    assert_eq!(
        files::blueprint(layout["blueprint"].as_str().unwrap()).unwrap(),
        doc
    );
    assert!(files::blueprint(&fbg_core::exchange::encode(&json!({"blueprint_book":{}}))).is_err());
}

#[test]
fn partial_geometry_does_not_claim_a_complete_footprint() {
    let doc = json!({"entities":[{"entity_number":1,"name":"beacon","position":{"x":1.5,"y":1.5}},
        {"entity_number":2,"name":"transport-belt","position":{"x":1.5,"y":1.5}}]});
    let stats = fbg_core::inspect_geometry(&doc).unwrap();
    assert_eq!(stats["beacons"], 1);
    assert!(stats["footprint_error"].is_string());
    assert!(stats.get("machine_occupancy").is_none());
}

#[test]
fn misspelled_runtime_settings_cannot_revert_to_defaults() {
    let task = parse("validate sample.json").unwrap();
    assert!(files::options(&task, json!({"strcit":false})).is_err());
    assert!(files::options(&task, json!({"repeats":3})).is_err());
    let bench = parse("benchmark a b").unwrap();
    assert!(files::options(&bench, json!({"repeats":3})).is_ok());
}

#[test]
fn archive_sidecars_supersede_prior_inline_evidence() {
    for passed in [true, false] {
        let mut layout = json!({"blueprint":"x","verified":!passed,
            "options":{"seconds":10},"measurement":{"passed":!passed},
            "passed":!passed,"strict_passed":!passed,"verification":{"attempts":3}});
        files::bind_measurement(&mut layout, Some(&json!({"passed":passed})));
        assert_eq!(layout, json!({"blueprint":"x","verified":passed}));
        files::bind_measurement(&mut layout, None);
        assert_eq!(layout["verified"], false);
    }
}

#[test]
fn regularization_and_archive_arguments_have_separate_scopes() {
    let norm = parse("normalize draft --radius 2 --verify --strict --job verify-geometry").unwrap();
    assert_eq!(norm.op, "regularize");
    assert_eq!(norm.config, json!({"radius":2}));
    let settings = files::options(&norm, json!({"period":"auto","seconds":8})).unwrap();
    assert_eq!(
        settings,
        json!({"strict":true,"seconds":8,"job":"verify-geometry"})
    );
    let ranked=parse("rank one two --timing samples --objective time --reference ref.txt --area-slack 0.04 --catalog comparison.html").unwrap();
    assert_eq!(ranked.config["area_slack"], 0.04);
    assert_eq!(ranked.config["timing"], "samples");
    assert_eq!(ranked.paths.len(), 2);
    assert_eq!(ranked.runtime, json!({}));
    let book = parse("book one two --offline --label example -o book.txt").unwrap();
    assert_eq!(book.runtime, json!({"label":"example","offline":true}));
    for bad in [
        "normalize draft --seconds 20",
        "regularize draft --radius -1",
        "regularize draft --verify -o unmeasured.txt",
        "generate --verify -o unmeasured.txt",
        "rank - --timing -",
        "rank one --objective cost --policy another",
        "book one --mean",
        "probe --warmup auto",
        "phase --strict",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn arm_experiments_and_performance_alias_share_runtime_parsing() {
    for op in ["phase", "probe", "relay", "belt-transfer"] {
        let cmd = parse(&format!(
            "{op} --job isolated --fresh --seconds 12 --warmup 60"
        ))
        .unwrap();
        let options = files::options(&cmd, json!({})).unwrap();
        assert_eq!(
            options,
            json!({"job":"isolated","fresh":true,"seconds":12,"warmup":60})
        );
        assert!(files::options(&cmd, json!({"copies":32})).is_err());
    }
    let perf = parse("perf --ticks 900 --repeats 3 --method direct-fast").unwrap();
    assert_eq!(perf.op, "microbenchmark");
    assert_eq!(
        perf.runtime,
        json!({"ticks":900,"repeats":3,"methods":["direct-fast"]})
    );
}

#[test]
fn replay_replaces_stage_settings_and_preserves_the_original_job() {
    let job = json!({"attempts":16,"surface":"nauvis","floor":{"gap":3,"seed":91},"design":{"reserve":true}});
    let layout = json!({"search":{"replay":{"attempts":1,"keep":1,"floor":{"seed":7},"design":{},"allocation":{"lock":true}}}});
    let replay = files::replay(&job, &layout).unwrap().unwrap();
    assert_eq!(
        replay,
        json!({"attempts":1,"keep":1,"surface":"nauvis","floor":{"seed":7},"design":{},"allocation":{"lock":true}})
    );
    assert_eq!(job["floor"]["seed"], 91);
    assert!(files::replay(&job, &json!({})).unwrap().is_none());
}

#[test]
fn catalog_keeps_layout_names_in_the_embedded_json_block() {
    let label = "</script><p>external</p>";
    let html = archive::catalog(&json!({"selected":label}));
    assert!(!html.contains(label));
    let data = html
        .split_once("type=\"application/json\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    assert_eq!(files::parse(data).unwrap()["selected"], label);
}

#[test]
fn archived_sink_rates_match_the_exchange_without_inheriting_acceptance() {
    use sha2::{Digest, Sha256};
    let text = fbg_core::exchange::encode(&json!({"blueprint":{"item":"blueprint","entities":[]}}));
    let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
    let report = json!({"levels":{},"cases":[{"blueprint_sha256":hash,"passed":true,
        "outputs":[{"name":"iron-gear-wheel","target":10,"position":{"y":9.5}},
                   {"name":"iron-gear-wheel","target":6,"position":{"y":4.5}}],
        "pipe_assignments":[[1,1,"water"]]}]});
    let result = files::contract(&text, &report).unwrap();
    assert_eq!(result["outputs_s"]["iron-gear-wheel"], 16.);
    assert_eq!(result["sinks"][0]["rate"], 6.);
    assert_eq!(result["pipes"][0][2], "water");
    assert_eq!(result["verified"], false);
    assert!(result.get("measurement").is_none());
    assert!(files::contract("different", &report).is_err());
}

#[test]
fn external_proposal_program_is_a_native_process_option() {
    let a = parse("generate --solver-worker path/to/worker.py --progress").unwrap();
    assert_eq!(a.worker.unwrap(), std::path::Path::new("path/to/worker.py"));
    assert!(a.config.get("worker").is_none());
    assert!(parse("generate --solver-worker a --solver-worker b").is_err());
    assert!(parse("plan --solver-worker worker").is_err());
    assert!(fbg_core::plan(r#"{"per_min":{"iron-plate":1},"worker":"foo"}"#).is_err());
}

#[test]
fn continuous_withdrawal_and_load_grid_are_explicit_validation_options() {
    let cmd = parse("validate example --loads 0,0.125,1 --period continuous").unwrap();
    assert_eq!(
        cmd.runtime,
        json!({"loads":[0.0,0.125,1.0],"period":"continuous"})
    );
    for invalid in [
        "validate a --loads -0.2",
        "validate a --loads 0,1.1",
        "validate a --loads 0,0",
        "validate a --loads NaN",
        "generate a --loads 0,1",
    ] {
        assert!(parse(invalid).is_err());
    }
}

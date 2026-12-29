//! Paired placement study for the two-stage electronic circuit factory.
use super::{Refinement, Search};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};

fn run(config: &Value, feedback: bool) -> (Option<Value>, usize) {
    let mut search = Search::new(&config.to_string()).unwrap();
    if !feedback {
        search.dependent.fill(false);
    }
    let mut builds = 0;
    for trial in 0..search.steps {
        assert_eq!(search.n, trial);
        if let Some(parent) = search
            .predecessor(trial)
            .and_then(|p| search.pending.get(&p)?.step.as_ref())
        {
            // Each reroute evaluates a changed design and the independent sample.
            assert!(matches!(parent.movement, Refinement::Reroute { .. }));
            super::resolve(&search.job, &parent.replay).unwrap();
            builds += 1;
        }
        search.step();
        builds += 1;
    }
    assert_eq!(search.n, search.steps);
    let best = search
        .best_index()
        .unwrap()
        .map(|i| search.layout(i).unwrap());
    (best, builds)
}

#[test]
#[ignore = "regenerates the paper's paired search data in target/paper"]
fn paired_circuit_search() {
    let base: Value =
        serde_json::from_str(include_str!("../../examples/green-circuits.json")).unwrap();
    let out = Path::new("target/paper");
    fs::create_dir_all(out.join("layouts")).unwrap();
    let mut seen = BTreeSet::new();
    let mut rows = String::from("seed,mode,trials,builds,trial,depth,interface_width,area,used,machines,arms,direct,belt_entities,belt_tiles,turns,sha256\n");
    for seed in 0..64 {
        let mut config = base.clone();
        config["seed"] = seed.into();
        let (best, builds) = run(&config, true);
        let trials = config["attempts"].as_u64().unwrap() as usize;
        let (control, _) = run(&config, false);
        config["attempts"] = builds.into();
        let (matched, _) = run(&config, false);
        for (mode, rounds, budget, layout) in [
            ("independent", trials, trials, control),
            ("matched", builds, builds, matched),
            ("feedback", trials, builds, best),
        ] {
            rows.push_str(&format!("{seed},{mode},{rounds},{budget}"));
            if let Some(v) = layout {
                rows.push_str(&format!(",{}", v["search"]["trial"]));
                for key in [
                    "depth",
                    "interface_width",
                    "area",
                    "used",
                    "machines",
                    "arms",
                    "direct",
                    "belt_entities",
                    "belt_tiles",
                    "turns",
                ] {
                    let value = v["metrics"][key].as_u64().unwrap();
                    rows.push_str(&format!(",{value}"));
                }
                let bp = v["blueprint"].as_str().unwrap();
                let hash = format!("{:x}", Sha256::digest(bp));
                rows.push_str(&format!(",{hash}\n"));
                if seen.insert(hash.clone()) {
                    fs::write(
                        out.join("layouts").join(format!("{hash}.json")),
                        v.to_string(),
                    )
                    .unwrap();
                }
                if seed == base["seed"] {
                    fs::write(out.join(format!("circuits-{mode}.txt")), bp).unwrap();
                }
            } else {
                rows.push_str(",,,,,,,,,,,,\n");
            }
        }
    }
    fs::write(out.join("paper-feedback.csv"), rows).unwrap();
}

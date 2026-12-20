//! End-to-end checks for public task inputs, branch replay and boundary orientation.
use serde_json::{json, Value};

fn solve(task: &Value) -> Value {
    serde_json::from_str(&fbg_core::generate(&task.to_string()).unwrap()).unwrap()
}

fn check(job: &Value, result: &Value) {
    let m = &result["metrics"];
    for k in ["depth", "interface_width"] {
        if let Some(cap) = job["constraints"][format!("max_{k}")].as_u64() {
            assert!(m[k].as_u64().unwrap() <= cap);
        }
    }
    let right = result["layout"]["width"].as_f64().unwrap() - 0.5;
    for p in result["ports"].as_array().unwrap() {
        assert_eq!(
            p["x"].as_f64(),
            Some(if p["role"] == "input" { 0.5 } else { right })
        );
    }
    let mut replay = job.clone();
    replay
        .as_object_mut()
        .unwrap()
        .extend(result["search"]["replay"].as_object().unwrap().clone());
    assert_eq!(replay["attempts"], 1);
    assert!(solve(&replay)["blueprint"] == result["blueprint"]);
}

fn circuits() -> Value {
    let mut j: Value =
        serde_json::from_str(include_str!("../examples/green-circuits.json")).unwrap();
    j["placement"] = json!("adaptive");
    j["constraints"]["max_depth"] = json!(24);
    j["attempts"] = json!(4);
    j
}

#[test]
fn rotated_transfer_preserves_output_edge_and_replay() {
    let job = circuits();
    let result = solve(&job);
    check(&job, &result);
    let m = &result["metrics"];
    assert!(m["direct"].as_u64().unwrap() > 0);
    assert!(m["belt_tiles"].as_u64().unwrap() <= 165);
    assert!(m["area"].as_u64().unwrap() <= 620);
    assert!(result["search"]["replay"]["floor"]["rotations"]
        .as_array()
        .is_some_and(|a| !a.is_empty()));
    let parallel = fbg_core::generate_parallel(&job.to_string(), 3).unwrap();
    assert!(serde_json::from_str::<Value>(&parallel).unwrap()["blueprint"] == result["blueprint"]);
}

#[test]
fn malformed_order_and_pose_are_rejected() {
    let mut job = circuits();
    let result = solve(&job);
    job.as_object_mut()
        .unwrap()
        .extend(result["search"]["replay"].as_object().unwrap().clone());
    let mut bad = job.clone();
    bad["floor"]["sequence"]["forward"] = json!([99999]);
    assert!(fbg_core::generate(&bad.to_string()).is_err());
    job["floor"]["rotations"] = json!([[99999, 1]]);
    assert!(fbg_core::generate(&job.to_string()).is_err());
}

#[test]
#[cfg_attr(debug_assertions, ignore = "full split search")]
fn independent_half_belts_serve_multiple_facing_pairs() {
    let mut job: Value =
        serde_json::from_str(include_str!("../examples/stone-smelting.json")).unwrap();
    job["per_min"]["iron-plate"] = json!(720);
    job["constraints"]["max_depth"] = json!(27);
    job["constraints"]["max_interface_width"] = json!(38);
    job["seed"] = json!(73);
    job["attempts"] = json!(1);
    let result = solve(&job);
    check(&job, &result);
    assert_eq!(result["metrics"]["input_belts"], 2);
    assert_eq!(result["ports"].as_array().unwrap().len(), 3);
    assert!(
        result["search"]["replay"]["floor"]["row_counts"]
            .as_array()
            .unwrap()
            .len()
            >= 4
    );
}

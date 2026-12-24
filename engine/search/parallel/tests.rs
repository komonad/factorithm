use super::*;
use serde_json::{json, Value};

const BASIC: &str = r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"attempts":5}"#;

#[test]
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(debug_assertions, ignore = "builds and replays stacked furnace rows")]
fn a_four_row_split_preserves_its_transposed_two_row_alternative() {
    let mut config: Value =
        serde_json::from_str(include_str!("../../../examples/stone-smelting.json")).unwrap();
    config["constraints"]["max_depth"] = json!(40);
    config["placement"] = json!("adaptive");
    let mut search = Search::new(&config.to_string()).unwrap();
    search.run_serial().unwrap();
    let compact = search.take_best().unwrap().unwrap();
    let cross = search.take_best().unwrap().unwrap();
    assert_eq!(
        compact["search"]["replay"]["floor"]["row_counts"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let replay = &cross["search"]["replay"];
    assert_eq!(replay["floor"]["row_counts"].as_array().unwrap().len(), 2);
    assert!(
        cross["metrics"]["depth"].as_u64().unwrap() < compact["metrics"]["depth"].as_u64().unwrap()
    );
    config
        .as_object_mut()
        .unwrap()
        .extend(replay.as_object().unwrap().clone());
    let rebuilt: Value =
        serde_json::from_str(&crate::generate(&config.to_string()).unwrap()).unwrap();
    assert!(rebuilt["blueprint"] == cross["blueprint"]);
    assert!(search.take_best().unwrap().is_none());
}

fn call(q: &mut Queue, search: &mut Search, slots: usize, answers: Vec<Value>) -> Value {
    let source = json!({"slots":slots,"answers":answers}).to_string();
    serde_json::from_str(&q.dispatch(search, &source).unwrap()).unwrap()
}

fn execute(worker: &Search, task: &Value) -> Value {
    serde_json::from_str(&Queue::default().worker(worker, &task.to_string()).unwrap()).unwrap()
}

#[test]
fn completed_trials_update_the_winner_before_the_first_worker_finishes() {
    let mut search = Search::new(BASIC).unwrap();
    let mut q = Queue::default();
    let batch = call(&mut q, &mut search, 3, vec![]);
    let tasks = batch["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 3);
    assert!(!q.idle());
    let tail = execute(&search, &tasks[2]);
    let first = call(&mut q, &mut search, 0, vec![tail]);
    assert_eq!(first["completed"], 1);
    assert_eq!(first["step"], 1);
    assert_eq!(first["solved"], 1);
    assert_eq!(first["unique"], 1);
    assert_eq!(first["last_improvement"], 1);
    assert_eq!(first["improvements"], 0);
    assert!(first["best_metrics"]["area"].is_number());
    assert_eq!(first["best_trial"], 2);
    assert!(first["tasks"].as_array().unwrap().is_empty());
    let answers = tasks[..2]
        .iter()
        .rev()
        .map(|t| execute(&search, t))
        .collect();
    let next = call(&mut q, &mut search, 3, answers);
    assert_eq!(next["committed"], 3);
    assert_eq!(next["completed"], 3);
    assert_eq!(next["running"], 2);
    let snapshot = search.finish().unwrap();
    assert_eq!(search.n, 3);
    assert_eq!(snapshot, search.finish().unwrap());
    let answers = next["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|t| execute(&search, t))
        .collect();
    let done = call(&mut q, &mut search, 3, answers);
    assert_eq!(done["done"], true);
    assert!(q.idle());
    assert_eq!(search.finish(), crate::generate(BASIC));
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn progress_observes_every_trial_without_changing_selection() {
    let mut events = Vec::new();
    let output = crate::generate_with_progress(BASIC, 3, Some(&mut |e| events.push(e))).unwrap();
    assert_eq!(output, crate::generate_parallel(BASIC, 3).unwrap());
    assert_eq!(events.len(), 5);
    for (i, event) in events.iter().enumerate() {
        assert_eq!(event["step"], i + 1);
        assert_eq!(
            event["exploring"].as_u64().unwrap() + event["refining"].as_u64().unwrap(),
            (i + 1) as u64
        );
        assert!(event["unique"].as_u64() <= event["solved"].as_u64());
        assert_eq!(event["failures"], json!([]));
    }
    let layout: Value = serde_json::from_str(&output).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last["best_trial"], layout["search"]["trial"]);
    assert_eq!(last["best_metrics"]["area"], layout["metrics"]["area"]);
}

#[test]
fn worker_snapshot_uses_the_exact_ticket_and_committed_counts() {
    let mut search = Search::new(BASIC).unwrap();
    let mut q = Queue::default();
    let mut worker = Queue::default();
    let batch = call(&mut q, &mut search, 2, vec![]);
    let work = |worker: &mut Queue, search: &Search, t: &Value| -> Value {
        serde_json::from_str(&worker.worker(search, &t.to_string()).unwrap()).unwrap()
    };
    let answer = work(&mut worker, &search, &batch["tasks"][1]);
    assert_eq!(answer["cached"], true);
    let status = call(&mut q, &mut search, 0, vec![answer]);
    assert_eq!(status["best_id"], batch["tasks"][1]["id"]);
    let query = json!({"id":status["best_id"],"trial":status["best_trial"],"committed":status["committed"],"solved":status["solved"]});
    assert_eq!(
        worker.fetch(&search, &query.to_string()).unwrap(),
        search.finish().unwrap()
    );
    let mut wrong = query.clone();
    wrong["id"] = json!(123);
    let miss = json!({"miss":true}).to_string();
    assert_eq!(worker.fetch(&search, &wrong.to_string()).unwrap(), miss);
    let second = work(&mut worker, &search, &batch["tasks"][0]);
    assert_eq!(second["cached"], true);
    assert_eq!(worker.fetch(&search, &query.to_string()).unwrap(), miss);
    let after = call(&mut q, &mut search, 0, vec![second]);
    assert_eq!(after["solved"], 2);
    let snapshot: Value = serde_json::from_str(&search.finish().unwrap()).unwrap();
    assert_eq!(snapshot["search"]["solved"], 2);
    assert_eq!(snapshot["search"]["trial"], after["best_trial"]);
}

#[test]
fn reverse_completion_keeps_the_best_board_without_metadata_replay() {
    let mut search = Search::new(BASIC).unwrap();
    let mut queue = Queue::default();
    let tasks = queue.issue(&search, search.steps).unwrap();
    for t in tasks.into_iter().rev() {
        let (outcome, board) = evaluate(&search.job, &search.plans, t.trial, None);
        queue
            .receive(&mut search, t.id, t.trial, outcome, board)
            .unwrap();
    }
    let winner = search.best_index().unwrap().unwrap();
    assert_eq!(
        search.cached.as_ref().unwrap().trial,
        search.passes[winner].trial
    );
    assert!(queue.idle());
    assert_eq!(search.finish(), crate::generate(BASIC));
}

fn dependent() -> Outcome {
    Outcome {
        adaptive: None,
        near_miss: None,
        #[cfg(not(target_arch = "wasm32"))]
        alternative: None,
        result: Err("area exceeded".into()),
        next: Some(Pending {
            refit: None,
            area: 140,
            replay: json!({"design":{},"floor":{"gap":5,"seed":9007199254740993_u64},"allocation":{}}),
            movement: Refinement::Contract {
                gap: 4,
                trim: 1,
                price: 0.1,
            },
        }),
    }
}

fn fake(task: &Value, value: Outcome) -> Value {
    json!({"id":task["id"],"trial":task["trial"],"payload":serde_json::to_string(&value).unwrap()})
}

#[test]
fn a_finished_branch_continues_before_other_roots_and_never_repeats_a_trial() {
    let mut cfg: Value =
        serde_json::from_str(include_str!("../../../examples/science-narrow.json")).unwrap();
    cfg["attempts"] = json!(12);
    let mut search = Search::new(&cfg.to_string()).unwrap();
    let mut q = Queue::default();
    let batch = call(&mut q, &mut search, 8, vec![]);
    let roots = batch["tasks"].as_array().unwrap();
    assert_eq!(roots.len(), 4);
    let mut seen = std::collections::BTreeSet::new();
    for root in roots.iter().rev() {
        let mut task = root.clone();
        assert!(task["parent"].is_null());
        loop {
            let n = task["trial"].as_u64().unwrap() as usize;
            assert!(seen.insert(n));
            let outcome = if n == 5 {
                dependent()
            } else {
                Outcome {
                    adaptive: None,
                    near_miss: None,
                    #[cfg(not(target_arch = "wasm32"))]
                    alternative: None,
                    result: Err(format!("failure {n}")),
                    next: None,
                }
            };
            let status = call(&mut q, &mut search, 4, vec![fake(&task, outcome)]);
            assert_eq!(status["evaluated"], seen.len());
            assert_eq!(status["committed"], seen.len());
            assert_eq!(status["done"], seen.len() == 12);
            let children = status["tasks"].as_array().unwrap();
            let Some(next) = search.successor(n).filter(|&k| k < search.steps) else {
                assert!(children.is_empty());
                break;
            };
            assert_eq!(children.len(), 1);
            task = children[0].clone();
            assert_eq!(task["id"], next);
            assert_eq!(task["trial"], next);
            assert_eq!(task["parent"], n);
            assert_eq!(task["refinement"], n == 5);
            if n == 5 {
                let pending: Pending =
                    serde_json::from_str(task["payload"].as_str().unwrap()).unwrap();
                assert_eq!(pending.replay["floor"]["seed"], 9007199254740993_u64);
                assert!(matches!(
                    pending.movement,
                    Refinement::Contract { gap: 4, .. }
                ));
            } else {
                assert_eq!(task["payload"], "null");
            }
        }
    }
    assert_eq!(seen.len(), 12);
    assert_eq!(
        search.errors,
        [
            (0, "failure 0".into()),
            (1, "failure 1".into()),
            (2, "failure 2".into())
        ]
    );
    assert!(q.idle());
    assert!(search.pending.is_empty());
}

#[test]
fn continuation_retains_each_branch_and_its_last_pending_move() {
    let mut cfg: Value =
        serde_json::from_str(include_str!("../../../examples/science-narrow.json")).unwrap();
    cfg["attempts"] = json!(3);
    let mut search = Search::new(&cfg.to_string()).unwrap();
    assert_eq!(search.parallelism(), 1);
    assert_eq!(search.predecessor(1), Some(0));
    assert_eq!(search.predecessor(2), Some(1));
    search.extend(5).unwrap();
    let mut q = Queue::default();
    let mut batch = call(&mut q, &mut search, 8, vec![]);
    while !q.idle() {
        let answers = batch["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .map(|t| fake(t, dependent()))
            .collect();
        batch = call(&mut q, &mut search, 8, answers);
    }
    assert_eq!(
        search.pending.keys().copied().collect::<Vec<_>>(),
        [5, 6, 7]
    );
    search.extend(16).unwrap();
    cfg["attempts"] = json!(24);
    let fresh = Search::new(&cfg.to_string()).unwrap();
    assert_eq!(search.parallelism(), fresh.parallelism());
    for trial in 0..search.steps {
        assert_eq!(search.predecessor(trial), fresh.predecessor(trial));
    }
    let next = call(&mut q, &mut search, 16, vec![]);
    let mut ids = vec![];
    for task in next["tasks"].as_array().unwrap() {
        let id = task["id"].as_u64().unwrap() as usize;
        let prior = search.predecessor(id);
        assert_eq!(task["parent"], json!(prior));
        assert_eq!(task["refinement"], prior.is_some());
        ids.push(id);
    }
    assert_eq!(ids, [8, 9, 10, 11, 12, 17, 23]);
}

#[test]
fn stale_and_malformed_messages_do_not_consume_outstanding_tickets() {
    let mut search = Search::new(BASIC).unwrap();
    let mut q = Queue::default();
    let batch = call(&mut q, &mut search, 2, vec![]);
    let answer = execute(&search, &batch["tasks"][0]);
    let mut incomplete = answer.clone();
    let mut record: Value = serde_json::from_str(answer["payload"].as_str().unwrap()).unwrap();
    record["result"]["Ok"]["metrics"] = json!({});
    incomplete["payload"] = json!(record.to_string());
    for request in [
        json!({"slots":MAX_THREADS+1}),
        json!({"slots":0,"answers":[incomplete]}),
        json!({"slots":2,"answers":[answer,answer]}),
        json!({"slots":2,"answers":[answer,{"id":1,"trial":1,"payload":"{"}]}),
        json!({"slots":0,"answers":[{"id":0,"trial":1,"payload":"null"}]}),
    ] {
        assert!(q.dispatch(&mut search, &request.to_string()).is_err());
        assert_eq!(q.running.len(), 2);
        assert_eq!(search.n, 0);
    }
    call(&mut q, &mut search, 0, vec![answer.clone()]);
    assert!(q
        .dispatch(
            &mut search,
            &json!({"slots":0,"answers":[answer]}).to_string()
        )
        .is_err());
    assert!(Queue::default()
        .worker(&search, r#"{"id":7,"trial":5,"payload":"null"}"#)
        .is_err());
}

fn formulas(steps: usize) -> String {
    json!({"per_min":{"electronic-circuit":3600},"raw":["iron-plate","copper-cable"],
        "equipment":{"electronic-circuit":{"electromagnetic-plant":[0,3,5],"assembling-machine-3":[0,4]}},
        "optimize":[{"area":0.06},"inputs"],"attempts":steps}).to_string()
}

#[test]
fn independent_plans_fill_idle_slots_and_never_borrow_a_move() {
    let mut search = Search::new(&formulas(12)).unwrap();
    assert_eq!(search.plans.len(), 5);
    search.dependent = vec![true, false, true, false, true];
    let mut q = Queue::default();
    let first = call(&mut q, &mut search, 12, vec![]);
    let trials = |status: &Value| {
        status["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["trial"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(trials(&first), [0, 1, 2, 3, 4, 6, 8, 11]);
    assert_eq!(search.parallelism(), trials(&first).len());
    let fail = |task: &Value| {
        fake(
            task,
            Outcome {
                adaptive: None,
                near_miss: None,
                #[cfg(not(target_arch = "wasm32"))]
                alternative: None,
                result: Err("blocked".into()),
                next: None,
            },
        )
    };
    let answers = first["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|t| {
            if t["trial"] == 2 {
                fake(t, dependent())
            } else {
                fail(t)
            }
        })
        .collect();
    let second = call(&mut q, &mut search, 12, answers);
    assert_eq!(trials(&second), [5, 7, 9]);
    for child in second["tasks"].as_array().unwrap() {
        let n = child["trial"].as_u64().unwrap();
        assert_eq!(child["parent"], n - 5);
        assert_eq!(child["refinement"], n == 7);
    }
    let third = call(
        &mut q,
        &mut search,
        12,
        second["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(fail)
            .collect(),
    );
    assert_eq!(trials(&third), [10]);
    let last = call(&mut q, &mut search, 12, vec![fail(&third["tasks"][0])]);
    assert_eq!(last["done"], true);
    assert_eq!(last["evaluated"], 12);
    assert_eq!(
        search.errors,
        [(0, "blocked".into()), (2, "area exceeded".into())]
    );
}

#[test]
fn an_open_pool_reserves_capacity_for_new_plans_and_keeps_serial_chains_bounded() {
    let mut cfg: Value =
        serde_json::from_str(include_str!("../../../examples/science-narrow.json")).unwrap();
    cfg.as_object_mut().unwrap().remove("attempts");
    let mut single = Search::new(&cfg.to_string()).unwrap();
    let start = single.parallelism();
    assert!(start > 0);
    single.extend(16).unwrap();
    assert!(single.parallelism() >= start);
    let mut plans: Value = serde_json::from_str(&formulas(5)).unwrap();
    plans.as_object_mut().unwrap().remove("attempts");
    let mut open = Search::new(&plans.to_string()).unwrap();
    open.dependent.fill(true);
    assert_eq!(open.plans.len(), open.steps);
    assert_eq!(open.parallelism(), MAX_THREADS);
    open.extend(16).unwrap();
    assert!(open.dependent.contains(&false));
    assert_eq!(open.parallelism(), MAX_THREADS);
}

#[test]
fn pause_drains_issued_tickets_and_preserves_ready_children() {
    let mut search = Search::new(BASIC).unwrap();
    search.dependent.fill(true);
    let mut q = Queue::default();
    let batch = call(&mut q, &mut search, 8, vec![]);
    assert_eq!(
        batch["tasks"].as_array().unwrap().len(),
        search.parallelism()
    );
    let answers = batch["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| fake(t, dependent()))
        .collect();
    let paused = call(&mut q, &mut search, 0, answers);
    assert_eq!(paused["running"], 0);
    assert_eq!(paused["done"], false);
    assert!(paused["tasks"].as_array().unwrap().is_empty());
    assert!(!q.idle());
    let resumed = call(&mut q, &mut search, 8, vec![]);
    assert_eq!(resumed["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(resumed["tasks"][0]["parent"], 0);
    let mut result = resumed;
    while !q.idle() {
        let answers = result["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| fake(t, dependent()))
            .collect();
        result = call(&mut q, &mut search, 8, answers);
    }
    assert_eq!(result["done"], true);
    assert_eq!(result["evaluated"], 5);
    assert!(q.idle());
}

#[test]
fn a_resumed_worker_replays_the_same_equipment_enumeration() {
    let mut q = Queue::default();
    let mut search = Search::new(&formulas(2)).unwrap();
    let mut worker = Search::new(&formulas(2)).unwrap();
    for steps in [2, 7] {
        if steps > 2 {
            search.extend(5).unwrap();
            worker.extend(5).unwrap();
        }
        let mut answers = vec![];
        loop {
            let r = call(&mut q, &mut search, 3, answers);
            if r["done"] == true {
                break;
            }
            answers = r["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .map(|v| execute(&worker, v))
                .collect();
            assert!(!answers.is_empty());
        }
        assert_eq!(search.finish(), crate::generate(&formulas(steps)));
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(debug_assertions, ignore = "two orientated production banks")]
fn verification_can_consume_both_rotations_of_one_trial() {
    let mut spec: Value =
        serde_json::from_str(include_str!("../../../examples/science-pair.json")).unwrap();
    spec["placement"] = json!("adaptive");
    spec["constraints"]["max_depth"] = json!(20);
    spec["attempts"] = json!(2);
    spec["seed"] = json!(49);
    let mut search = Search::new(&spec.to_string()).unwrap();
    search.run(2, Default::default()).unwrap();
    assert_eq!(search.solved, 1);
    let a = search.take_best().unwrap().unwrap();
    let b = search.take_best().unwrap().unwrap();
    assert_eq!(a["search"]["trial"], b["search"]["trial"]);
    assert_ne!(
        a["search"]["replay"]["floor"]["transverse"],
        b["search"]["replay"]["floor"]["transverse"]
    );
    assert!(a["blueprint"] != b["blueprint"]);
    for layout in [a, b] {
        let mut replay = spec.clone();
        replay
            .as_object_mut()
            .unwrap()
            .extend(layout["search"]["replay"].as_object().unwrap().clone());
        let out: Value =
            serde_json::from_str(&crate::generate(&replay.to_string()).unwrap()).unwrap();
        assert!(out["blueprint"] == layout["blueprint"]);
    }
    assert!(search.take_best().unwrap().is_none());
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn native_threads_preserve_all_verified_candidate_choices_and_quality() {
    use crate::quality::{active, active_modules};
    let before = (active(), active_modules());
    let mut low: Value = serde_json::from_str(BASIC).unwrap();
    low["quality"] =
        json!({"machines":"normal","modules":"uncommon","beacons":"rare","inserters":"epic"});
    for config in [formulas(6), low.to_string(), BASIC.to_string()] {
        let mut one = Search::new(&config).unwrap();
        let mut many = Search::new(&config).unwrap();
        one.run(1, Default::default()).unwrap();
        many.run(4, Default::default()).unwrap();
        assert_eq!(one.n, many.n);
        assert_eq!(one.errors, many.errors);
        assert_eq!(one.solved, many.solved);
        assert!(one.solved > 0);
        for _ in 0..=one.solved {
            assert_eq!(one.take_best().unwrap(), many.take_best().unwrap());
        }
        assert_eq!((active(), active_modules()), before);
    }
    for bad in [0, MAX_THREADS + 1] {
        assert!(crate::generate_parallel(BASIC, bad).is_err());
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(
    debug_assertions,
    ignore = "Full-size routing runs in the release suite"
)]
fn parallel_search_replays_real_contractions() {
    let config = include_str!("../../../examples/science-narrow.json");
    let mut serial = Search::new(config).unwrap();
    serial.step();
    assert!(!serial.pending.is_empty());
    serial.run(1, Default::default()).unwrap();
    let mut parallel = Search::new(config).unwrap();
    parallel.run(3, Default::default()).unwrap();
    assert_eq!(serial.errors, parallel.errors);
    assert_eq!(serial.solved, parallel.solved);
    assert_eq!(serial.finish().unwrap(), parallel.finish().unwrap());
}

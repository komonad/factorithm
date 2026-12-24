use super::*;
use crate::plan::Job;

fn rows(test: impl Fn(&Plan, &mut Cell)) -> Answer<()> {
    let job=Job::parse(&json!({
        "surface":"nauvis","per_min":{"copper-cable":720},"raw":["copper-plate"],
        "quality":{"machines":"normal","beacons":"normal","modules":"normal","inserters":"normal"},
        "buildings":{"copper-cable":"assembling-machine-2"},
        "machine_modules":false,"beacons":false,"inserters":["inserter","fast-inserter"],
        "belts":{"allowed":["fast"],"input":{"stacked":false},"output":{"stacked":false}},
        "utilization":1.0
    }).to_string())?;
    let plan = crate::plan::for_layout(&job)?;
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            inserters::supply(&plan, || {
                let mut cells = crate::cell::build(&job, &plan, 0)?;
                assert_eq!(cells.len(), 1);
                test(&plan, &mut cells[0]);
                Ok(())
            })
        })
    })
}

#[test]
fn rotations_preserve_the_feed_join_and_filtered_exit() -> Answer<()> {
    rows(|plan, c| {
        for _ in 0..4 {
            let (_, next) = changes(c, plan, Filter::Splitter).unwrap();
            assert_eq!(next.count, c.count);
            assert_eq!(next.required, c.required);
            assert_eq!(next.inputs[0].rate, c.inputs[0].rate);
            assert_eq!(next.outputs[0].rate, c.outputs[0].rate);
            let out = next.outputs[0].pin;
            let b = &next.board;
            let split = b.get(out.before()).unwrap();
            assert!(split.name.ends_with("splitter"));
            assert_eq!(split.attrs["filter"]["name"], next.outputs[0].name);
            let reject = split
                .tiles()
                .find(|&p| p != out.before())
                .unwrap()
                .step(out.d, 1);
            assert!(b.reserved.contains(&reject) && b.get(reject).is_none());
            let input = next.inputs[0].pin;
            let turn = b.get(input.p).unwrap();
            let tee = input.p.step(turn.d, 1);
            assert_eq!(b.get(tee).unwrap().d, out.d);
            assert_eq!(b.get(tee.step(out.d, -1)).unwrap().d, out.d);
            assert!(b.get(out.p).unwrap().cargo == [next.outputs[0].name.as_str()]);
            assert!(b.get(out.next()).is_none());
            assert!(b.get(input.before()).is_none());
            c.board.rotate_cw();
            for f in c.inputs.iter_mut().chain(&mut c.outputs) {
                f.pin = f.pin.rotate_cw();
            }
        }
    })
}

#[test]
fn a_tapped_run_or_oversubscribed_lane_keeps_the_original_cell() -> Answer<()> {
    rows(|plan, c| {
        assert!(changes(c, plan, Filter::Splitter).is_some());
        let mut full = c.clone();
        full.outputs[0].rate = 16.;
        assert!(changes(&full, plan, Filter::Splitter).is_none());
        let mut full = c.clone();
        full.inputs[0].rate = 16.;
        assert!(changes(&full, plan, Filter::Splitter).is_none());
        let p = c.inputs[0].pin.p;
        let mut joint = c.clone();
        joint.board.belt(p.step(N, 1), S).unwrap();
        assert!(changes(&joint, plan, Filter::Splitter).is_none());
        let cells = independent(&[joint.clone(), c.clone()], plan, Filter::Splitter).unwrap();
        assert_eq!(cells[0].board.entities.len(), joint.board.entities.len());
        assert!(cells[1].board.entities.len() < c.board.entities.len());
        assert!(!c
            .board
            .entities
            .iter()
            .any(|e| e.name.ends_with("splitter")));
    })
}

#[test]
fn automatic_furnaces_only_take_ore_from_a_shared_belt() -> Answer<()> {
    let mut job = json!({
        "surface":"nauvis","per_min":{"iron-plate":600},"raw":["iron-ore"],
        "quality":{"machines":"normal","beacons":"normal","modules":"normal","inserters":"normal"},
        "buildings":{"iron-plate":"electric-furnace"},
        "machine_modules":false,"beacons":false,
        "inserters":["inserter","long-handed-inserter","fast-inserter"],
        "belts":{"allowed":["fast"],"input":{"stacked":false},"output":{"stacked":false}},
        "constraints":{"minimum_input_belts":true,"max_splitters":0},
        "objective":"belts","seed":11,"keep":1,"attempts":5
    });
    let solve = |cfg: &Value| -> Answer<Value> {
        serde_json::from_str(&crate::generate(&cfg.to_string())?).map_err(|e| e.to_string())
    };
    let layout = solve(&job)?;
    let metrics = &layout["metrics"];
    assert_eq!(metrics["splitters"], 0);
    assert_eq!(metrics["lane_filters"], 1);
    let doc = crate::exchange::decode(layout["blueprint"].as_str().unwrap())?;
    let entities = doc["blueprint"]["entities"].as_array().unwrap();
    let pickups = entities
        .iter()
        .filter(|e| {
            e["name"].as_str().is_some_and(|k| k.ends_with("inserter")) && e["use_filters"] == true
        })
        .collect::<Vec<_>>();
    assert_eq!(pickups.len() as u64, metrics["machines"].as_u64().unwrap());
    for e in pickups {
        assert_eq!(e["filter_mode"], "whitelist");
        assert_eq!(e["filters"].as_array().unwrap().len(), 1);
        assert_eq!(e["filters"][0]["name"], "iron-ore");
    }
    job["constraints"]["max_underground_pairs"] = json!(0);
    let plain = solve(&job)?;
    assert_eq!(plain["metrics"]["lane_filters"], 0);
    assert_eq!(plain["metrics"]["splitters"], 0);
    assert!(metrics["belt_tiles"].as_u64() < plain["metrics"]["belt_tiles"].as_u64());
    Ok(())
}

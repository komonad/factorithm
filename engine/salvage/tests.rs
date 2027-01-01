use super::*;
use crate::plan::solve;
use serde_json::json;

fn recovery(feed: &str, target: &str, expected: bool) -> Job {
    Job::parse(
        &json!({
            "surface":"fulgora", "per_min":{(target):60}, "raw":[feed],
            "planner":"auto","objective":"inputs","expected":expected,"byproducts":true
        })
        .to_string(),
    )
    .unwrap()
}

#[test]
fn fractional_amounts_contribute_even_with_zero_base_count() {
    for (feed, target, needed) in [
        ("iron-gear-wheel", "iron-plate", 2.0),
        ("advanced-circuit", "plastic-bar", 2.0),
        ("low-density-structure", "plastic-bar", 0.8),
    ] {
        let plan = solve(&recovery(feed, target, true)).unwrap();
        assert!((plan.inputs_s[feed] - needed).abs() < 1e-9);
        assert_eq!(plan.processes.len(), 1);
        assert_eq!(plan.processes[0].machine, "recycler");
        assert!(!plan.layout_limitations.is_empty());
        assert!(solve(&recovery(feed, target, false)).is_err());
    }
}

#[test]
fn recovery_follows_materials_from_the_feed_only() {
    let job = recovery("scrap", "iron-plate", true);
    let rows = recovery_paths(&job, job.rules(), &job.surface);
    assert!(rows.contains("scrap-recycling"));
    assert!(rows.contains("processing-unit-recycling"));
    assert!(rows.contains("electronic-circuit-recycling"));
    assert!(!rows.contains("steel-plate-recycling"));
    assert!(!rows.contains("electromagnetic-science-pack-recycling"));
}

#[test]
fn recovery_research_scales_scrap_draws_and_leaves_other_inputs_unchanged() {
    let rates: Vec<_> = [0, 10, 30]
        .into_iter()
        .map(|level| {
            let mut config: serde_json::Value =
                serde_json::from_str(include_str!("../../examples/planet-fulgora.json")).unwrap();
            config["levels"]["scrap-recycling"] = json!(level);
            let job = Job::parse(&config.to_string()).unwrap();
            let plan = solve(&job).unwrap();
            assert_eq!(plan.inputs_s.len(), 2);
            assert_eq!(plan.outputs_s["electromagnetic-science-pack"], 480.);
            assert!(plan.outputs_s["iron-gear-wheel"] > 0.);
            assert!(!plan.layout_limitations.is_empty());
            let scrap = plan
                .processes
                .iter()
                .find(|op| op.recipe == "scrap-recycling")
                .unwrap();
            let refined: f64 = plan
                .processes
                .iter()
                .map(|op| op.inputs.get("holmium-ore").copied().unwrap_or_default() * op.runs_s)
                .sum();
            assert!((refined - scrap.runs_s * scrap.outputs["holmium-ore"]).abs() < 1e-9);
            (plan.inputs_s["scrap"], plan.inputs_s["heavy-oil"])
        })
        .collect();
    for (k, (feed, oil)) in [1., 2., 4.].into_iter().zip(&rates) {
        assert!((rates[0].0 - k * feed).abs() < 1e-9);
        assert!((rates[0].1 - oil).abs() < 1e-9);
    }
}

#[test]
fn bin_gates_only_the_inlets_and_each_outlet_owns_distinct_items() {
    use crate::board::{Board, P};
    let job = Job::parse(
        r#"{"surface":"fulgora","raw":["scrap"],"per_min":{"holmium-ore":240},
            "recycle_overflow":true,"planner":"auto"}"#,
    )
    .unwrap();
    let plan = solve(&job).unwrap();
    assert!(plan.outputs_s.keys().eq(["holmium-ore"]));
    assert!(plan.recycle_s.contains_key("stone"));
    let op = &plan.processes[0];
    let mut board = Board::default();
    stacks::discharge(&mut board, P(0, 0), op, "scrap", 2, None).unwrap();
    assert_bin_circuits(&board, op, 2, 2, 3);
    assert!(board
        .entities
        .iter()
        .filter(|e| e.name == "recycler")
        .all(|e| e.serialized(0).get("recipe").is_none()));
}

fn assert_bin_circuits(
    board: &crate::board::Board,
    op: &crate::plan::Process,
    sides: usize,
    contacts: i32,
    outlets_per_bin: usize,
) {
    use crate::board::{BULK, P, STACK};
    use crate::inserters::hand_capacity;
    let mut bins = 0;
    let mut outlets = 0;
    let id = |p: P| board.occ[&p] + 1;
    let mut seen = BTreeSet::new();
    let cap = hand_capacity(STACK) as i64;
    for (bin, entity) in board
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == "steel-chest")
    {
        bins += 1;
        let mut group = BTreeSet::from([bin + 1]);
        loop {
            let n = group.len();
            for &[a, wire, b, _] in &board.wires {
                if wire == 1 && (group.contains(&a) || group.contains(&b)) {
                    group.insert(a);
                    group.insert(b);
                }
            }
            if group.len() == n {
                break;
            }
        }
        let mut owned = BTreeSet::new();
        let mut inlets = 0;
        for &i in &group {
            assert!(seen.insert(i));
            let e = &board.entities[i - 1];
            let c = &e.attrs["control_behavior"];
            match e.name.as_str() {
                BULK => {
                    assert_eq!(entity.pos.1.signum(), e.pos.1.signum());
                    assert_eq!(c["circuit_enabled"], true);
                    let condition = &c["circuit_condition"];
                    assert_eq!(condition["first_signal"]["name"], "signal-everything");
                    assert_eq!(condition["comparator"], "<");
                    assert!(condition["constant"].as_i64().unwrap() >= cap);
                    inlets += 1;
                }
                STACK => {
                    assert_eq!(entity.pos, e.pos.step(e.d, 1));
                    assert_eq!(c["circuit_set_filters"], true);
                    assert!(c.get("circuit_enabled").is_none());
                    let bias = board
                        .wires
                        .iter()
                        .find(|w| w[1] == 2 && w[2] == id(e.pos))
                        .unwrap()[0];
                    let filters = &board.entities[bias - 1].attrs["control_behavior"]["sections"]
                        ["sections"][0]["filters"];
                    assert_eq!(filters.as_array().unwrap().len(), op.outputs.len());
                    for f in filters.as_array().unwrap() {
                        let count = f["count"].as_i64().unwrap();
                        if count == 1 - cap {
                            assert!(owned.insert(f["name"].as_str().unwrap().to_owned()));
                        } else {
                            assert!(count < -cap);
                        }
                    }
                }
                _ => assert_eq!(i, bin + 1),
            }
        }
        assert_eq!(inlets, contacts);
        if op.outputs.len() > 1 {
            assert_eq!(owned, op.outputs.keys().cloned().collect());
        }
    }
    assert_eq!(bins, sides);
    for (idx, arm) in board.entities.iter().enumerate() {
        if arm.name == STACK {
            outlets += 1;
            assert_ne!(arm.attrs["control_behavior"]["circuit_enabled"], true);
            assert_eq!(seen.contains(&(idx + 1)), op.outputs.len() > 1);
        }
        if arm.name == BULK {
            assert!(seen.contains(&(idx + 1)));
        }
    }
    assert_eq!(outlets, sides * outlets_per_bin);
}

#[test]
fn secondary_recovery_gates_each_face_independently() {
    use crate::board::{Board, P};
    let job = Job::parse(include_str!("../../examples/fulgora-scrap.json")).unwrap();
    let plan = solve(&job).unwrap();
    let net = production::Network::new(&plan).unwrap();
    job.quality.build(job.modules, || {
        for &(k, op) in &net.branches {
            for load in [1., production::branch_rate(op)] {
                let branch = production::Branch::size(op, load);
                for sign in branch.orientations() {
                    let mut b = Board::default();
                    array::process(&mut b, P(0, 0), op, k, branch, sign, false).unwrap();
                    assert_bin_circuits(&b, op, branch.sides, branch.contacts, 1);
                }
            }
        }
    });
}

#[test]
fn fluid_circuits_can_span_independent_product_lanes() {
    let mut job = Job::parse(include_str!("../../examples/fulgora-scrap.json")).unwrap();
    job.design.insert("towers".into(), json!(5));
    job.design.insert("shared".into(), json!(true));
    let plan = solve(&job).unwrap();
    let net = production::Network::new(&plan).unwrap();
    job.raw = Some(net.factory.inputs_s.keys().cloned().collect());
    job.recycle_overflow = false;
    job.quality.build(job.modules, || {
        let graph = crate::synthesis::unfed(&job, &net.factory, 2).unwrap();
        for (recipe, fluid, count, rows) in [
            ("supercapacitor", "electrolyte", 6, 2),
            ("superconductor", "light-oil", 2, 1),
        ] {
            let banks = graph
                .blocks
                .iter()
                .filter(|b| b.details["recipe"] == recipe)
                .collect::<Vec<_>>();
            assert_eq!(banks.len(), rows);
            for bank in banks {
                let c = &bank.cell;
                assert_eq!(c.count, count);
                let circuits = crate::geometry::circuits(&c.board.entities).unwrap();
                assert!(circuits
                    .iter()
                    .any(|net| net.fluid == fluid && net.machines.len() == count));
                assert_eq!(c.board.faces.iter().filter(|f| f.2 == fluid).count(), 1);
                let [left, right] = c.services.as_slice() else {
                    panic!("expected two service groups")
                };
                assert!(left.centers.iter().all(|p| !right.centers.contains(p)));
                assert_eq!(left.centers.len() + right.centers.len(), count);
                assert_eq!(c.outputs.len(), 2);
                assert_eq!(c.outputs[0].pin.d, c.outputs[1].pin.d ^ 2);
                let op = &net.factory.processes[c.step];
                for (item, n) in &op.inputs {
                    if job.rules().is_fluid(item) {
                        continue;
                    }
                    let actual = c
                        .inputs
                        .iter()
                        .filter(|f| &f.name == item)
                        .map(|f| f.rate)
                        .sum::<f64>();
                    assert!((actual - n * c.required).abs() < 1e-8, "{item}");
                }
                if recipe == "supercapacitor" {
                    let pins = |name| c.inputs.iter().filter(|f| f.name == name).count();
                    assert_eq!(pins("electronic-circuit"), 2);
                    assert_eq!(pins("superconductor"), 1);
                }
            }
        }
        job.design.insert("pair".into(), json!(false));
        let split = crate::synthesis::unfed(&job, &net.factory, 2).unwrap();
        assert!(split
            .blocks
            .iter()
            .filter(|b| b.details["recipe"] == "supercapacitor")
            .all(|b| b.cell.count < 6));
    })
}

#[test]
fn pickup_capacity_tracks_beacon_load_and_available_positions() {
    let job = Job::parse(include_str!("../../examples/fulgora-scrap.json")).unwrap();
    let plan = solve(&job).unwrap();
    let net = production::Network::new(&plan).unwrap();
    job.quality.build(job.modules, || {
        let low = production::pickups(net.root, 0, 3);
        let high = production::pickups(net.root, 2, 3);
        let limited = production::pickups(net.root, 2, 1);
        assert_eq!((low.count, high.count), (1, 2));
        assert_eq!(low.rate, net.root.capacity(0) * 2.);
        assert_eq!(high.rate, net.root.capacity(2) * 2.);
        assert!(limited.rate < high.rate);
        assert_eq!(
            limited.rate,
            2. * crate::inserters::throughput(crate::board::BULK, "feed")
        );
        for (_, op) in &net.branches {
            let rate = production::branch_rate(op);
            assert!(rate > 0. && rate <= production::pickups(op, 0, 2).rate);
        }
    })
}

#[test]
fn secondary_recovery_sizes_inputs_and_products_in_their_own_units() {
    use crate::{
        board::{BULK, STACK},
        inserters::throughput,
    };

    let job = Job::parse(include_str!("../../examples/fulgora-scrap.json")).unwrap();
    let plan = solve(&job).unwrap();
    let net = production::Network::new(&plan).unwrap();
    let gear = net
        .branches
        .iter()
        .find(|(feed, _)| *feed == "iron-gear-wheel")
        .unwrap()
        .1;
    job.quality.build(job.modules, || {
        let pickup = throughput(BULK, "feed").min(throughput(BULK, "feed-running"));
        let discharge = throughput(STACK, "extract");
        let light = production::Branch::size(gear, pickup);
        assert_eq!((light.sides, light.contacts), (1, 1));

        let single = production::Branch::size(gear, discharge + 1.);
        assert_eq!((single.sides, single.contacts), (1, 2));
        assert_eq!(single.orientations().collect::<Vec<_>>(), [-1, 1]);
        assert!(single.rate > discharge);
        assert!(single.rate * gear.outputs["iron-plate"] <= discharge);
        assert!(single.rate <= pickup * single.contacts as f64);

        let pair = production::Branch::size(gear, single.rate + 1.);
        assert_eq!(pair.sides, 2);
        assert_eq!(pair.orientations().count(), 1);
        assert!(pair.rate > single.rate);
        assert!(pair.rate <= job.rules().belt_rate("iron-gear-wheel"));
        assert!(pair.rate <= gear.capacity(0) * 2.);
    })
}

#[test]
fn equal_import_plans_reduce_solid_transfers_before_machine_count() {
    let mut job = Job::parse(include_str!("../../examples/fulgora-scrap.json")).unwrap();
    let closed = solve(&job).unwrap();
    job.recycle_overflow = false;
    job.byproducts = true;
    let exported = solve(&job).unwrap();
    let transfers = |p: &crate::plan::Plan| {
        let db = crate::catalog::data();
        p.processes
            .iter()
            .flat_map(|op| op.inputs.iter().map(move |(k, q)| (k, q * op.runs_s)))
            .filter(|(k, _)| !db.is_fluid(k))
            .map(|(k, q)| q / db.belt_rate(k))
            .sum::<f64>()
    };
    for (input, q) in &exported.inputs_s {
        assert!((q - closed.inputs_s[input]).abs() < 1e-6);
    }
    assert!(transfers(&closed) < transfers(&exported));
}

#[test]
fn adjacent_recycler_pairs_share_a_beacon_row() {
    use crate::board::{Board, BEACON, P};
    let job = Job::parse(include_str!("../../examples/fulgora-scrap.json")).unwrap();
    let plan = solve(&job).unwrap();
    let net = production::Network::new(&plan).unwrap();
    job.quality.build(job.modules, || {
        for count in [0, 2] {
            let mut board = Board::default();
            for y in [-6, 6] {
                stacks::discharge(&mut board, P(17, y), net.root, net.feed, count, None).unwrap();
            }
            stacks::support(&mut board, net.root, count).unwrap();
            let beacons = board
                .entities
                .iter()
                .filter(|e| e.name == BEACON)
                .map(|e| e.pos)
                .collect::<Vec<_>>();
            assert_eq!(beacons.len(), count * 3);
            for machine in board
                .entities
                .iter()
                .filter(|e| e.recipe == net.root.recipe)
            {
                let actual = beacons
                    .iter()
                    .filter(|&&p| {
                        machine
                            .tiles()
                            .any(|q| (q.0 - p.0).abs() <= 4 && (q.1 - p.1).abs() <= 4)
                    })
                    .count();
                assert_eq!(actual, count);
            }
        }
    });
}

#[test]
fn a_collector_cannot_use_material_sent_to_another_bank() -> crate::plan::Answer<()> {
    let mut config: serde_json::Value =
        serde_json::from_str(include_str!("../../examples/fulgora-scrap.json")).unwrap();
    config["per_min"]["electromagnetic-science-pack"] = json!(1440);
    let job = Job::parse(&config.to_string())?;
    let plan = solve(&job)?;
    let net = production::Network::new(&plan)?;
    job.quality.build(job.modules, || {
        let take = net.machine_rate(2);
        let share = net.bank_capacity(take, 1, 2);
        let yield_per_feed = net.root.outputs["stone"];
        assert_eq!(net.input_belts(), 1);
        assert!(yield_per_feed * share < net.factory.inputs_s["stone"]);
        assert!(yield_per_feed * take > net.factory.inputs_s["stone"]);
        let plant = array::Plant::new(&job, net, &Default::default(), 0)?;
        for k in &plant.net.direct {
            let banks = plant.rack.ports[k].len();
            assert!(
                banks as f64 * plant.net.root.outputs[k] * share >= plant.net.factory.inputs_s[k]
            );
        }
        Ok(())
    })
}

#[test]
fn narrow_recovery_floor_keeps_scrap_and_fluid_inputs() -> crate::plan::Answer<()> {
    let mut config: serde_json::Value =
        serde_json::from_str(include_str!("../../examples/fulgora-scrap.json")).unwrap();
    config["per_min"]["electromagnetic-science-pack"] = json!(30);
    config["levels"]["scrap-recycling"] = json!(0);
    config["quality"] =
        json!({"machines":"normal","beacons":"normal","inserters":"normal","modules":"normal"});
    config["constraints"]["max_interface_width"] = json!(28);
    config["placement"] = json!("adaptive");
    config["objective"] = json!("area");
    config["attempts"] = json!(3);
    config.as_object_mut().unwrap().remove("period");
    let result: serde_json::Value =
        serde_json::from_str(&crate::generate(&config.to_string())?).unwrap();
    assert!(result["metrics"]["interface_width"].as_u64().unwrap() <= 28);
    for item in ["scrap", "heavy-oil"] {
        assert!(result["inputs_s"][item].as_f64().unwrap() > 0.);
        assert!(result["ports"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["item"] == item));
    }
    assert_eq!(result["outputs_s"]["electromagnetic-science-pack"], 0.5);
    Ok(())
}

#[test]
fn capacity_owned_by_the_recovery_graph_does_not_create_manufacturing_loads() {
    use crate::board::{Entity, E, P};
    let mut b = crate::synthesis::Block::new("recovery", 0);
    let mut machine = Entity::new("recycler", P(0, 0), E, json!({}));
    machine.recipe = "scrap-recycling".into();
    b.cell.board.insert(machine).unwrap();
    assert!(b.cell.demands().is_empty());
}

#[test]
fn recycling_faces_can_read_inventory_without_a_storage_relay() {
    use crate::board::{Board,P};
    let job=Job::parse(r#"{"surface":"fulgora","raw":["scrap"],"per_min":{"holmium-ore":240},
        "recycle_overflow":true,"planner":"auto"}"#).unwrap();
    let plan=solve(&job).unwrap();
    let op=&plan.processes[0];
    let mut b=Board::default();
    stacks::extract(&mut b,P(0,0),op,"scrap",2,None).unwrap();
    assert!(!b.entities.iter().any(|e|e.name=="steel-chest"));
    let mut faces=0;
    for e in b.entities.iter().filter(|e|e.name=="recycler") {
        let receiver=b.get(e.recycler_drop()).unwrap();
        assert!(receiver.stroke().is_some());
        let db=crate::catalog::data();
        let arms=crate::contacts::recycling::extractions(&b,e,&db.recipes[&e.recipe],None).unwrap();
        assert_eq!(arms.len(),3);
        assert_eq!(arms.iter().map(|a|a.products.len()).sum::<usize>(),op.outputs.len());
        faces+=1;
    }
    assert_eq!(faces,2);
    b.wires.retain(|w|w[1]!=2);
    let e=b.entities.iter().find(|e|e.name=="recycler").unwrap();
    assert!(!crate::contacts::recycling::fixed_contact(&b,e,b.get(e.recycler_drop()).unwrap()));
}

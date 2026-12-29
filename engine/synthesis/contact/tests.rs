use super::*;
use crate::plan::{for_layout, Job};
use std::collections::BTreeMap;

#[test]
fn spans_fit_both_directions_and_expose_contacts() {
    let reach = data().belts["turbo"].reach;
    for (start, stop, d) in [(0, 3 * reach, E), (3 * reach, 0, W)] {
        let mut b = Board::default();
        let contacts = BTreeSet::from([start, reach + 1, 2 * reach + 1, stop]);
        for x in [reach / 2, reach + 3] {
            b.pipe(P(x, 0), "water").unwrap();
        }
        bus(
            &mut b,
            0,
            start,
            stop,
            &contacts,
            &[("iron-plate", 40.)],
            false,
        )
        .unwrap();
        assert!(b.tunnels.len() >= 2);
        for &x in &contacts {
            assert!(b.get(P(x, 0)).unwrap().name.ends_with("belt"))
        }
        for t in &b.tunnels {
            assert_eq!(t.d, d);
            assert!(t.a.distance(t.b) <= reach);
            assert_eq!(t.a.step(d, t.a.distance(t.b)), t.b);
            assert!(t.inside().all(|p| !contacts.contains(&p.0)));
        }
    }
}

fn check(block: &Block, plan: &Plan) {
    let c = &block.cell;
    let mut net = Rates::new();
    let mut inbound = BTreeMap::<P, BTreeSet<String>>::new();
    for arm in c
        .board
        .entities
        .iter()
        .filter(|e| e.name.ends_with("inserter"))
    {
        let a = c.board.get(arm.pos.step(arm.d, 1)).unwrap();
        let z = c.board.get(arm.pos.step(arm.d, -1)).unwrap();
        if !a.recipe.is_empty() && !z.recipe.is_empty() {
            let src = plan
                .processes
                .iter()
                .find(|p| p.recipe == a.recipe)
                .unwrap();
            let dst = plan
                .processes
                .iter()
                .find(|p| p.recipe == z.recipe)
                .unwrap();
            let k = src
                .outputs
                .keys()
                .find(|k| dst.inputs.contains_key(*k))
                .unwrap();
            assert!(arm.cargo.contains(k));
            inbound.entry(z.pos).or_default().insert(k.clone());
        }
    }
    for s in &c.services {
        let op = &plan.processes[s.step];
        assert_eq!(s.centers.len(), 1);
        if s.step == c.step {
            assert_eq!(
                inbound[&s.centers[0]].len(),
                block.details["chain"].as_array().unwrap().len()
            )
        }
        for (k, q) in &op.inputs {
            if data().is_fluid(k) {
                let point = s.centers[0];
                let d = c.board.get(point).unwrap().d;
                let sockets = fluid_sockets(&op.machine, &op.recipe, d).unwrap();
                assert!(sockets.iter().any(|v| v.fluid == *k
                    && v.inlet
                    && c.board.terminals[k].contains(&(point + P(v.dx, v.dy)))));
            } else {
                *net.entry(k.clone()).or_default() -= q * s.required;
            }
        }
        for (k, q) in &op.outputs {
            *net.entry(k.clone()).or_default() += q * s.required;
        }
    }
    for f in &c.inputs {
        *net.entry(f.name.clone()).or_default() += f.rate;
    }
    for f in &c.outputs {
        *net.entry(f.name.clone()).or_default() -= f.rate;
    }
    assert!(net.values().all(|q| q.abs() < EPS), "{net:?}");
    assert!(coverage(block, plan).is_some());
}

#[test]
fn even_sized_receivers_keep_the_external_ingredient_on_a_belt() {
    let mut job = Job::parse(
        &json!({
            "per_min":{"electronic-circuit":14400},
            "raw":["iron-plate","copper-plate"]
        })
        .to_string(),
    )
    .unwrap();
    let plan = for_layout(&job).unwrap();
    assert!(!can_contact(&job, &plan, 0));
    assert!(can_contact(&job, &plan, 1));
    let graph = lower(&job, &plan, 1).unwrap();
    let mut found = 0;
    for block in &graph.blocks {
        if block.details["chain"] != json!(["copper-cable"]) {
            continue;
        }
        check(block, &plan);
        let ports = &block.cell.inputs;
        assert_eq!(ports.len(), 2);
        assert_eq!(ports[0].pin.p, ports[1].pin.p);
        assert_eq!((ports[0].pin.d + 2) % 4, ports[1].pin.d);
        assert!(ports.iter().any(|f| f.name == "iron-plate"));
        assert!(ports.iter().any(|f| f.name == "copper-plate"));
        assert!(block
            .cell
            .services
            .iter()
            .all(|s| data().machines[&plan.processes[s.step].machine].size == 4));
        found += 1;
    }
    assert!(found > 0);
    job.design.insert("side_ports".into(), json!(false));
    assert!(!can_contact(&job, &plan, 1));
}

#[test]
fn opposite_suppliers_share_capacity_and_preserve_a_discharge_tail() {
    let job = Job::parse(include_str!("../../../examples/planet-vulcanus.json")).unwrap();
    let plan = for_layout(&job).unwrap();
    let mut counts = Vec::new();
    for trial in [1, 3] {
        let mut graph = lower(&job, &plan, trial).unwrap();
        let rows = graph
            .blocks
            .iter()
            .filter(|b| b.details["share"].is_boolean())
            .collect::<Vec<_>>();
        assert!(!rows.is_empty());
        counts.push(rows.iter().map(|b| b.cell.count).sum::<usize>());
        for block in rows {
            assert_eq!(block.details["share"], trial == 3);
            check(block, &plan);
        }
        crate::discharge::stage(&mut graph, &job, &plan).unwrap();
        graph.audit(&plan).unwrap();
        for block in graph
            .blocks
            .iter()
            .filter(|b| b.details["share"].is_boolean())
        {
            assert!(block.details["buffer"].is_array());
            assert!(block
                .cell
                .board
                .tunnels
                .iter()
                .all(|t| t.a.distance(t.b) <= data().belts["turbo"].reach));
        }
    }
    assert!(counts[1] < counts[0]);
}

#[test]
fn disabled_pairing_keeps_two_independent_suppliers() {
    let mut job = Job::parse(include_str!("../../../examples/planet-vulcanus.json")).unwrap();
    let plan = for_layout(&job).unwrap();
    job.design.insert("pair".into(), json!(false));
    let g = lower(&job, &plan, 3).unwrap();
    assert!(g.blocks.iter().any(|b| b.details["share"] == false));
    assert!(!g.blocks.iter().any(|b| b.details["share"] == true));
    job.design.insert("direct".into(), json!(false));
    let g = lower(&job, &plan, 3).unwrap();
    assert!(g.blocks.iter().all(|b| b.details["share"].is_null()));
}

#[test]
fn a_continuous_inlet_shares_lane_capacity_across_stations() -> Answer<()> {
    let job = Job::parse(include_str!("../../../examples/circuit-bus.json"))?;
    let plan = for_layout(&job)?;
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::inserters::supply(&plan, || {
                let mut ctrl = Policy::new(&job, 0)?;
                ctrl.independent_feeds = false;
                let item = "electronic-circuit";
                let step = provider(&plan, item).unwrap();
                let build = |policy: &Policy| {
                    adjacent(&plan, policy, step, item, 80., "copper-cable")
                };
                let mut row = build(&ctrl).unwrap();
                check(&row, &plan);
                assert!(row.details["count"].as_u64().unwrap() > 1);
                let ports = &row.cell.inputs;
                assert_eq!(ports.len(), 2);
                assert_eq!(ports[0].pin.p, ports[1].pin.p);
                assert_eq!(ports[0].pin.d, ports[1].pin.d ^ 2);
                assert!((ports.iter().map(|p| p.rate).sum::<f64>() - 70.).abs() < EPS);
                row.cell.board.open_spans()?;
                row.cell.board.check_belt_spans()?;
                ctrl.lane = 32.;
                assert!(build(&ctrl).is_none());
                ctrl.independent_feeds = true;
                assert!(build(&ctrl).unwrap().cell.inputs.len() > ports.len());
                Ok(())
            })
        })
    })
}

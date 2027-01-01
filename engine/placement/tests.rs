use super::*;
use crate::board::{BEACON, E, N, S, STACK};
use crate::synthesis::Block;
use serde_json::{json, Value};

#[test]
fn refitting_translates_only_production_cells_inside_the_declared_sheet() {
    let apply = |moves: Vec<(usize, i32, i32)>| {
        let mut offsets = [P(1, 1), P(2, 3), P(9, 9)];
        let edit = Refit {
            shrink: [0, 1],
            moves,
        };
        let size = edit.apply(P(17, 16), &[0, 1], &mut offsets)?;
        Ok::<_, String>((size, offsets))
    };
    assert_eq!(
        apply(vec![(1, 4, -2)]).unwrap(),
        (P(17, 15), [P(1, 1), P(6, 1), P(9, 9)])
    );
    assert!(apply(vec![(0, 1, 2), (0, -1, -2)]).is_err());
    assert!(apply(vec![(1, i32::MIN, 0)]).is_err());
    assert!(apply(vec![(2, 1, 0)]).is_err());
}

fn two_rows() -> (Job, Plan, Graph) {
    let iron = "iron-plate";
    let product = "iron-gear-wheel";
    let job = Job::parse(
        &json!({
            "per_min":{product:1200},"raw":[iron],
            "floor":{"rows":2,"align":true,"stitch":true,"interlock":true,"anneal":160,"border":5}
        })
        .to_string(),
    )
    .unwrap();
    let mut plan = crate::plan::for_layout(&job).unwrap();
    let step = &mut plan.processes[0];
    let work = (step.capacity(0) + step.capacity(1)) / 2.;
    step.runs_s = 2. * work;
    let input = work * step.inputs[iron];
    let output = work * step.outputs[product];
    plan.inputs_s.insert(iron.into(), 2. * input);
    plan.outputs_s.insert(product.into(), 2. * output);

    let origin = P(0, 0);
    let mut row = Block::new("row", 0);
    row.machine(&plan, 0, origin, N, work).unwrap();
    for (d, name) in [(N, iron), (S, product)] {
        let at = origin.step(d, 3);
        row.cell
            .board
            .add(STACK, origin.step(d, 2), N, json!({}))
            .unwrap();
        row.cell.board.belt(at, E).unwrap();
        if d == N {
            row.inlet(name, input, Pin::new(at, E), true);
        } else {
            row.outlet(name, output, Pin::new(at, E));
        }
    }
    let row = row.finish().unwrap();
    let mut fork = Block::new("fork", usize::MAX);
    fork.cell
        .board
        .add("turbo-splitter", P(0, 1), E, json!({}))
        .unwrap();
    fork.inlet(iron, 2. * input, Pin::new(origin, E), true);
    fork.outlet(iron, input, Pin::new(origin, E));
    fork.outlet(iron, input, Pin::new(P(0, 1), E));
    fork.cell.board.reserved.insert(P(-1, 1));

    let mut join = Block::new("join", usize::MAX);
    join.cell.board.belt(origin, E).unwrap();
    join.inlet(product, output, Pin::new(origin, N), false);
    join.inlet(product, output, Pin::new(origin, S), false);
    join.outlet(product, 2. * output, Pin::new(origin, E));

    let mut goal = Block::new("goal", usize::MAX);
    goal.cell.board.belt(origin, E).unwrap();
    goal.cell.board.belt(P(1, 0), E).unwrap();
    goal.cell.board.port(P(2, 0), product, true).unwrap();
    goal.inlet(product, 2. * output, Pin::new(origin, E), true);

    let e = |owner, port| Endpoint { owner, port };
    let graph = Graph {
        blocks: vec![
            row.clone(),
            row,
            fork.finish().unwrap(),
            join.finish().unwrap(),
            goal.finish().unwrap(),
        ],
        edges: vec![
            (e(2, 0), e(0, 0)),
            (e(2, 1), e(1, 0)),
            (e(0, 0), e(3, 0)),
            (e(1, 0), e(3, 1)),
            (e(3, 0), e(4, 0)),
        ],
        external: vec![e(2, 0)],
        ..Default::default()
    };
    (job, plan, graph)
}

#[test]
fn platform_strips_allow_contact_and_single_tile_lanes() {
    let (mut job, mut plan, g) = two_rows();
    job.surface = "space-platform".into();
    plan.surface = job.surface.clone();
    let gaps = |job: &Job| {
        (0..5)
            .map(|trial| Settings::new(job, &plan, &g, trial).unwrap().gap)
            .collect::<BTreeSet<_>>()
    };
    assert!(gaps(&job).is_superset(&BTreeSet::from([0, 1])));
    job.floor.insert("gap".into(), json!(2));
    assert_eq!(gaps(&job), BTreeSet::from([2]));
}

#[test]
fn adjacent_rows_share_a_beacon_and_retain_all_routable_terminals() {
    let (job, plan, mut g) = two_rows();
    let cells = g.blocks.iter().map(|b| b.cell.clone()).collect::<Vec<_>>();
    let Placement {
        mut b,
        size,
        links,
        offsets,
        rebalanced,
    } = place(&job, &plan, &mut g, 0).unwrap();
    assert!(!rebalanced);
    assert_eq!(links.len(), g.edges.len() + 1);
    assert_eq!(b.ports.len(), 2);
    for (p, _, out) in &b.ports {
        assert_eq!(p.0, if *out { size.0 - 1 } else { 0 });
    }
    assert_eq!(b.entities.iter().filter(|e| e.name == BEACON).count(), 1);
    let (capacity, machines) = crate::towers::capacity(&b, &plan, &cells, &offsets).unwrap();
    assert_eq!(machines["iron-gear-wheel"], 2);
    assert!(capacity["iron-gear-wheel"] >= plan.processes[0].runs_s);
    crate::fabric::route(&mut b, size, &links, 0).unwrap();
    b.open_spans().unwrap();
    crate::power::install(&mut b, size, &job, &plan.surface).unwrap();
    for y in 0..size.1 {
        for x in [0, size.0 - 1] {
            assert!(b.get(P(x, y)).is_none_or(|e| e.external()));
        }
    }
}

#[test]
fn assignment_round_trips_pose_and_rejects_foreign_or_repeated_units() {
    let (job, plan, graph) = two_rows();
    let floor = joint::prepare(&job, &plan, graph.clone(), 0, Sources::default()).unwrap();
    let first = &floor.units[0];
    let p = crate::solver::floor::Proposal {
        size: floor.size,
        changes: vec![crate::solver::floor::Move {
            id: first.id,
            code: 0,
            at: first.at,
        }],
        cost: 0,
        pads: Vec::new(),
    };
    let raw = json!(joint::Assignment::encode(floor.size, &p));
    let run = |v: Value| {
        let mut job = job.clone();
        job.floor.insert("assignment".into(), v);
        joint::prepare(&job, &plan, graph.clone(), 0, Sources::default())
    };
    let restored = run(raw.clone()).unwrap();
    assert_eq!(floor.size, restored.size);
    assert!(restored
        .units
        .iter()
        .zip(&floor.units)
        .all(|(a, b)| a.id == b.id && a.at == b.at));
    let site = &raw["sites"][0];
    for sites in [
        json!([site, site]),
        json!([[2, 0, 2, 2]]),
        json!([[0, 255, 2, 2]]),
        json!([[1, 0, -1, 2]]),
    ] {
        let mut v = raw.clone();
        v["sites"] = sites;
        assert!(run(v).is_err());
    }
    let mut invalid = raw;
    invalid["original"][1] = json!(0);
    assert!(run(invalid).is_err());
}

#[test]
fn independent_assignments_cover_all_physical_units_and_leave_goals_open() {
    let (job, plan, graph) = two_rows();
    let floor = joint::independent(&graph, &plan).unwrap();
    assert_eq!(floor.units.len(), 2);
    let mut stats = crate::solver::domain::Stats::default();
    let offers = floor.pack(&job, 0, &mut stats);
    let mut copy = offers.into_iter().next().unwrap();
    let apply = |p: &crate::solver::floor::Proposal| {
        let mut g = graph.clone();
        let mut offsets = vec![P::default(); g.blocks.len()];
        let mut size = P::default();
        let raw = json!(joint::Assignment::encode(floor.size, p));
        joint::apply(&mut g, &mut size, &mut offsets, &raw)?;
        let mut b = Board::default();
        for site in &p.changes {
            b.append(&g.blocks[site.id].cell.board, offsets[site.id])?;
        }
        assert_eq!(size, p.size);
        assert!(b.occ.keys().all(|p| p.inside(size)));
        Ok::<_, String>(())
    };
    apply(&copy).unwrap();
    copy.changes.pop();
    assert!(apply(&copy).is_err());
}

#[test]
fn a_blocked_terminal_outside_the_grid_does_not_take_a_row() {
    use crate::board::{N,S};
    let mut b=Board::default();
    let size=P(10,6);
    b.belt(P(2,0),N).unwrap();
    b.belt(P(5,5),S).unwrap();
    b.belt(P(3,1),S).unwrap();
    b.reserved.extend([P(2,-1),P(5,6),P(3,2),P(2,1),P(4,6),P(7,-1),P(8,-1)]);
    b.heat_clearance.insert(P(4,6));
    b.tails.push(crate::discharge::Tail{drop:P(8,0),forward:E,toward:N});
    super::clip_stops(&mut b,size);
    assert_eq!(b.reserved,BTreeSet::from([P(2,1),P(3,2),P(4,6),P(7,-1),P(8,-1)]));
}

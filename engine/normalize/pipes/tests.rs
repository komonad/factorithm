use super::*;
use crate::plan::Answer;
use serde_json::json;

fn tube(b: &mut Board, a: P, z: P, d: u8) -> Answer<()> {
    b.underground(a, z, d, 3)?;
    for p in [a, z] {
        b.tag(p, "water");
        b.pipes.entry("water".into()).or_default().push(p);
    }
    Ok(())
}

fn line() -> Answer<Board> {
    let mut b = Board::default();
    b.port(P(0, 2), "water", false)?;
    for x in [1, 6, 10] {
        b.pipe(P(x, 2), "water")?
    }
    tube(&mut b, P(2, 2), P(5, 2), E)?;
    tube(&mut b, P(7, 2), P(9, 2), E)?;
    b.port(P(11, 2), "water", true)?;
    Ok(b)
}

fn check(b: &mut Board) {
    let job = Job::parse(r#"{"spm":60}"#).unwrap();
    compact(b, &job);
    let n = b.entities.len();
    compact(b, &job);
    assert_eq!(b.entities.len(), n);
    assert!(Space::read(b).is_some());
    for points in b.pipes.values().chain(b.terminals.values()) {
        assert!(points.iter().all(|&p| b
            .get(p)
            .is_some_and(|e| matches!(e.name.as_str(), FLUID | "pipe" | END))));
    }
    for (p, k, _) in &b.ports {
        assert!(b.get(*p).unwrap().cargo.contains(k));
    }
}

#[test]
fn occupancy_limits_the_number_of_removed_tiles() -> Answer<()> {
    let mut b = line()?;
    let job = Job::parse(r#"{"spm":60,"constraints":{"min_occupancy":0.6}}"#)?;
    compact(&mut b, &job);
    let m = crate::report::body(&b, &job.build_prices, job.platform());
    assert_eq!(m["used"], 6);
    assert_eq!(m["occupancy"], 0.6);
    Ok(())
}

#[test]
fn adjacent_pairs_collapse_without_changing_a_perpendicular_pair() -> Answer<()> {
    let mut b = line()?;
    tube(&mut b, P(4, 1), P(4, 3), S)?;
    let a = b.add(POLE, P(14, 1), N, json!({}))?;
    let z = b.add(POLE, P(19, 1), N, json!({}))?;
    b.wire(a, z, 5);
    check(&mut b);
    assert_eq!(b.tunnels.len(), 2);
    assert_eq!(b.get(P(1, 2)).unwrap().d, W);
    assert_eq!(b.get(P(10, 2)).unwrap().d, E);
    for p in [P(4, 1), P(4, 3)] {
        assert_eq!(b.get(p).unwrap().name, END);
    }
    assert_eq!(b.entities.len(), 8);
    assert_eq!(b.wires, [[7, 5, 8, 5]]);
    Ok(())
}

#[test]
fn a_rotated_machine_inlet_keeps_its_side_branch() -> Answer<()> {
    for d in [N, E, S, W] {
        let sockets = crate::geometry::fluid_sockets("chemical-plant", "sulfur", d)?;
        let inlet = sockets
            .iter()
            .find(|s| s.fluid == "water" && s.direction == N);
        if let Some(s) = inlet {
            let mut b = line()?;
            let center = P(6, 2) - P(s.dx, s.dy);
            let id = b.add("chemical-plant", center, d, json!({}))?;
            b.entities[id].recipe = "sulfur".into();
            check(&mut b);
            assert_eq!(b.get(P(6, 2)).unwrap().name, "pipe");
            assert_eq!(b.tunnels.len(), 2);
            return Ok(());
        }
    }
    Err("missing water input".into())
}

#[test]
fn a_shifted_inlet_cannot_join_another_fluid() -> Answer<()> {
    let mut b = Board::default();
    b.port(P(0, 1), "water", false)?;
    for y in 1..=4 {
        b.pipe(P(1, y), "water")?;
    }
    b.pipe(P(2, 4), "water")?;
    b.port(P(3, 4), "water", true)?;
    b.port(P(0, 5), "crude-oil", false)?;
    check(&mut b);
    assert_eq!(b.ports[0].0, P(0, 3));
    assert!(b.get(P(0, 4)).is_none());
    Ok(())
}

#[test]
fn moving_both_ends_respects_the_total_reach() -> Answer<()> {
    let mut b = Board::default();
    b.port(P(0, 1), "water", false)?;
    b.pipe(P(1, 1), "water")?;
    tube(&mut b, P(2, 1), P(11, 1), E)?;
    b.pipe(P(12, 1), "water")?;
    b.port(P(13, 1), "water", true)?;
    check(&mut b);
    assert_eq!(b.tunnels.len(), 1);
    assert_eq!(b.tunnels[0].a.distance(b.tunnels[0].b), REACH);
    assert_eq!(b.entities.len(), 5);
    Ok(())
}

#[test]
fn manifold_and_metered_pump_keep_their_connections() -> Answer<()> {
    let mut b = line()?;
    b.pipe(P(6, 3), "water")?;
    b.port(P(6, 4), "water", true)?;
    for x in [4, 8] {
        b.add("medium-electric-pole", P(x, 2), N, json!({}))?;
    }
    let pump = b.add("pump", P(1, 4), N, json!({}))?;
    let tank = b.add("storage-tank", P(11, 4), N, json!({}))?;
    b.wire(pump, tank, 1);
    check(&mut b);
    for x in [1, 6, 10] {
        assert_eq!(b.get(P(x, 2)).unwrap().name, "pipe");
    }
    assert_eq!(b.get(P(6, 3)).unwrap().name, "pipe");
    assert_eq!(b.tunnels.len(), 2);
    let [a, _, z, _] = b.wires[0];
    assert_eq!(b.entities[a - 1].name, "pump");
    assert_eq!(b.entities[z - 1].name, "storage-tank");
    Ok(())
}

#[test]
fn moving_a_source_keeps_its_item_and_the_output_position() -> Answer<()> {
    let mut b = Board::default();
    b.port(P(0, 1), "water", false)?;
    for y in 1..=4 {
        b.pipe(P(1, y), "water")?;
    }
    tube(&mut b, P(2, 4), P(6, 4), E)?;
    b.port(P(7, 4), "water", true)?;
    let old = b.get(P(0, 1)).unwrap().attrs.clone();
    check(&mut b);
    assert_eq!(b.get(P(0, 4)).unwrap().attrs, old);
    assert_eq!(b.ports[1].0, P(7, 4));
    assert_eq!(b.entities.len(), 4);
    Ok(())
}

#[test]
fn a_crossing_belt_keeps_a_real_blocker_on_either_tier() -> Answer<()> {
    for layer in [1, 7] {
        let mut b = line()?;
        b.underground(P(6, 1), P(6, 3), S, layer)?;
        check(&mut b);
        assert!(b.get(P(6, 2)).is_some());
        b.open_spans()?;
        assert!(b.tunnels.iter().any(|t| t.layer == layer));
    }
    Ok(())
}

#[test]
fn an_occupied_underground_axis_blocks_a_parallel_shortcut() -> Answer<()> {
    let mut b = Board::default();
    b.port(P(0, 2), "water", true)?;
    for y in 2..=4 {
        b.pipe(P(1, y), "water")?;
        b.pipe(P(8, y), "water")?;
    }
    tube(&mut b, P(2, 4), P(7, 4), E)?;
    b.port(P(9, 2), "water", true)?;
    let mut blocked = b.clone();
    tube(&mut blocked, P(3, 2), P(6, 2), E)?;
    for y in [3, 4] {
        blocked.add("medium-electric-pole", P(4, y), N, json!({}))?;
    }
    check(&mut b);
    assert_eq!(b.entities.len(), 4);
    check(&mut blocked);
    assert_eq!(blocked.tunnels.len(), 2);
    let net = component(&blocked, P(0, 2));
    assert!(net.contains(&P(9, 2)));
    assert!(!net.contains(&P(3, 2)));
    for x in [3, 6] {
        assert_eq!(blocked.get(P(x, 2)).unwrap().name, END);
    }
    Ok(())
}

#[test]
fn high_draw_mouth_stays_on_its_heated_branch() -> Answer<()> {
    let mut b = Board::default();
    b.port(P(0, 2), "water", false)?;
    b.pipe(P(1, 2), "water")?;
    tube(&mut b, P(2, 2), P(6, 2), E)?;
    b.pipe(P(7, 2), "water")?;
    b.port(P(8, 2), "water", true)?;
    for x in [0, 3, 6] {
        b.add(HEAT, P(x, 3), N, json!({}))?;
    }
    check(&mut b);
    assert_eq!(b.get(P(1, 2)).unwrap().name, "pipe");
    assert_eq!(b.get(P(2, 2)).unwrap().name, END);
    assert_eq!(b.get(P(7, 2)).unwrap().name, END);
    Ok(())
}

// The pipe along y=5 doubles back under the main supply. Moving its tee
// to the right permits a short vertical run to the lower outlet.
fn parallel(pumped: bool) -> Answer<Board> {
    let mut b = Board::default();
    b.port(P(0, 2), "water", false)?;
    for x in 1..=12 {
        if !pumped || !(5..=6).contains(&x) {
            b.pipe(P(x, 2), "water")?;
        }
    }
    if pumped {
        let pump = b.add("pump", P(6, 2), E, json!({}))?;
        let pole = b.add(POLE, P(6, 8), N, json!({}))?;
        b.wire(pump, pole, 1);
    }
    for y in 3..=4 {
        b.pipe(P(3, y), "water")?;
    }
    for x in 3..=12 {
        b.pipe(P(x, 5), "water")?;
    }
    for y in [2, 5] {
        b.port(P(13, y), "water", true)?;
    }
    Ok(b)
}

fn component(b: &Board, first: P) -> BTreeSet<P> {
    let pairs = Space::read(b).unwrap().pairs;
    let mut seen = BTreeSet::new();
    let mut pending = vec![first];
    while let Some(p) = pending.pop() {
        if !seen.insert(p) {
            continue;
        }
        let e = b.get(p).unwrap();
        if let Some(&q) = pairs.get(&p) {
            pending.push(q);
        }
        for d in [N, E, S, W] {
            let q = p.step(d, 1);
            if graph::joins(e, d) && b.get(q).is_some_and(|v| graph::joins(v, (d + 2) % 4)) {
                pending.push(q);
            }
        }
    }
    seen
}

#[test]
fn a_parallel_branch_can_reuse_a_trunk_up_to_its_last_tap() -> Answer<()> {
    let mut b = parallel(false)?;
    let ports = b.ports.clone();
    check(&mut b);
    assert_eq!(b.ports, ports);
    assert!(b.get(P(3, 3)).is_none());
    assert!(b.get(P(12, 3)).is_some());
    let net = component(&b, P(0, 2));
    assert!(net.contains(&P(13, 2)) && net.contains(&P(13, 5)));
    assert_eq!(net.len(), 18);
    Ok(())
}

#[test]
fn an_identical_fluid_on_the_other_side_of_a_pump_is_a_different_domain() -> Answer<()> {
    let mut b = parallel(true)?;
    check(&mut b);
    let net = component(&b, P(0, 2));
    assert!(net.contains(&P(13, 5)) && net.contains(&P(4, 2)));
    assert!(!net.contains(&P(7, 2)) && !net.contains(&P(13, 2)));
    assert!(component(&b, P(7, 2)).contains(&P(13, 2)));
    let [a, _, z, _] = b.wires[0];
    assert_eq!(b.entities[a - 1].pos, P(6, 2));
    assert_eq!(b.entities[z - 1].pos, P(6, 8));
    Ok(())
}

#[test]
fn heated_runs_keep_their_commissioned_touches() -> Answer<()> {
    let mut b = parallel(false)?;
    b.add(HEAT, P(4, 6), N, json!({}))?;
    let old = b.pipes.clone();
    check(&mut b);
    assert_eq!(b.pipes, old);
    let mut b = parallel(false)?;
    b.heat_clearance.insert(P(10, 4));
    check(&mut b);
    assert_eq!(b.pipes, old);
    Ok(())
}

#[test]
fn exposed_belt_span_is_priced_and_reopened_without_changing_its_flow() -> Answer<()> {
    for (layer, name) in [(1, TURBO), (7, EXPRESS)] {
        let mut b = parallel(false)?;
        b.underground(P(6, 3), P(6, 7), S, layer)?;
        let mut costly = b.clone();
        let mut job = Job::parse(r#"{"spm":60}"#)?;
        job.build_prices.insert(name.into(), 100.);
        compact(&mut costly, &job);
        assert!(costly.tunnels.iter().any(|t| t.layer == layer));
        check(&mut b);
        assert!(!b.tunnels.iter().any(|t| t.layer == layer));
        for y in 3..=7 {
            let e = b.get(P(6, y)).unwrap();
            assert_eq!(e.name, name);
            assert_eq!(e.d, S);
        }
    }
    Ok(())
}

#[test]
fn a_side_feed_prevents_opening_a_crossing_belt() -> Answer<()> {
    let mut b = parallel(false)?;
    b.underground(P(6, 3), P(6, 7), S, 1)?;
    b.belt(P(5, 4), E)?;
    check(&mut b);
    let span = b.tunnels.iter().find(|t| t.layer == 1).unwrap();
    assert!(span.inside().any(|p| b.occ.contains_key(&p)));
    assert!(component(&b, P(0, 2)).contains(&P(13, 5)));
    Ok(())
}

#[test]
fn shifting_an_inlet_keeps_grouped_inputs_and_avoids_other_fluids() -> Answer<()> {
    let mut b = Board::default();
    b.port(P(0, 1), "water", false)?;
    for x in 1..=4 {
        b.pipe(P(x, 1), "water")?;
    }
    for y in 2..=5 {
        b.pipe(P(4, y), "water")?;
    }
    for x in 5..=10 {
        b.pipe(P(x, 5), "water")?;
    }
    b.port(P(11, 5), "water", true)?;
    let mut grouped = b.clone();
    grouped.port(P(0, 2), "water", false)?;
    check(&mut grouped);
    assert_eq!(grouped.ports[0].0, P(0, 1));
    assert_eq!(grouped.ports[2].0, P(0, 2));
    let mut adjacent = b.clone();
    adjacent.port(P(0, 4), "crude-oil", false)?;
    check(&mut adjacent);
    let oil = component(&adjacent, P(0, 4));
    assert_eq!(oil, BTreeSet::from([P(0, 4)]));
    check(&mut b);
    assert_eq!(b.ports[0].0, P(0, 5));
    assert_eq!(b.ports[1].0, P(11, 5));
    Ok(())
}

#[test]
fn a_machine_between_two_possible_taps_keeps_its_fluid_socket() -> Answer<()> {
    let mut b = parallel(false)?;
    let contact = P(7, 5);
    let s = crate::geometry::fluid_sockets("chemical-plant", "sulfur", N)?
        .into_iter()
        .find(|s| s.direction == N && s.fluid == "water")
        .unwrap();
    let center = contact - P(s.dx, s.dy);
    let id = b.add("chemical-plant", center, N, json!({}))?;
    b.entities[id].recipe = "sulfur".into();
    check(&mut b);
    assert_eq!(b.get(center).unwrap().recipe, "sulfur");
    let net = component(&b, P(0, 2));
    assert!(net.contains(&contact) && net.contains(&P(13, 5)));
    assert!(graph::joins(b.get(contact).unwrap(), S));
    Ok(())
}

#[test]
fn wide_boards_preserve_the_original_pressure_envelope() -> Answer<()> {
    let mut b = parallel(false)?;
    b.add(POLE, P(crate::pipeline::LIMIT + 4, 12), N, json!({}))?;
    let footprint = crate::report::metrics(&b)["area"].clone();
    check(&mut b);
    crate::pipeline::check(&b, crate::pipeline::LIMIT)?;
    let net = component(&b, P(0, 2));
    assert!(net
        .iter()
        .all(|p| (0..=13).contains(&p.0) && (2..=5).contains(&p.1)));
    assert_eq!(crate::report::metrics(&b)["area"], footprint);
    Ok(())
}

#[test]
fn a_service_pad_can_cover_two_mouths_of_one_pressure_domain() -> Answer<()> {
    let mut b=line()?;
    let ports=b.ports.clone();
    let routes=Detours::new(&b).unwrap();
    let cuts=BTreeSet::from([P(5,2),P(6,2),P(7,2)]);
    assert!(cuts.iter().all(|&p| routes.allows(p)));
    assert_eq!(routes.conflict(&cuts),None);
    routes.apply(&mut b,&cuts)?;
    assert!(cuts.iter().all(|&p| b.get(p).is_none()));
    assert_eq!(b.ports,ports);
    assert!(Space::read(&b).is_some());
    assert_eq!(b.tunnels.len(),1);
    assert_eq!(b.get(P(1,2)).unwrap().d,W);
    assert_eq!(b.get(P(10,2)).unwrap().d,E);
    Ok(())
}

#[test]
fn a_service_pad_cannot_cover_a_fixed_inlet_or_a_pressure_junction() -> Answer<()> {
    let mut b=line()?;
    b.pipe(P(6,3),"water")?;
    b.pipe(P(6,4),"water")?;
    let routes=Detours::new(&b).unwrap();
    assert!(!routes.allows(P(6,2)));
    let cuts=BTreeSet::from([P(1,2)]);
    assert!(routes.conflict(&cuts).is_some());
    let before=b.occ.clone();
    assert!(routes.apply(&mut b,&cuts).is_err());
    assert_eq!(b.occ,before);
    b.heat_clearance.insert(P(6,3));
    assert!(Detours::new(&b).is_none());
    Ok(())
}

#[test]
fn independent_pipe_runs_replan_together_without_mixing_fluids() -> Answer<()> {
    let mut b=Board::default();
    for (y,k) in [(1,"water"),(3,"petroleum-gas")]{
        b.port(P(0,y),k,false)?;
        for x in 1..=9{b.pipe(P(x,y),k)?;}
        b.port(P(10,y),k,true)?;
    }
    let routes=Detours::new(&b).unwrap();
    let cuts=BTreeSet::from([P(5,1),P(5,3)]);
    assert_eq!(routes.conflict(&cuts),None);
    routes.apply(&mut b,&cuts)?;
    assert_eq!(b.tunnels.len(),2);
    for t in &b.tunnels {
        let item=if t.a.1==1{"water"}else{"petroleum-gas"};
        assert_eq!(b.get(t.a).unwrap().cargo,[item]);
        assert_eq!(b.get(t.b).unwrap().cargo,[item]);
    }
    assert!(cuts.iter().all(|&p|b.get(p).is_none()));
    assert!(Space::read(&b).is_some());
    Ok(())
}

#[test]
fn a_routing_terminal_is_not_a_fluid_consumer() -> Answer<()> {
    let mut b = Board::default();
    b.port(P(0,0),"water",false)?;
    for x in 1..=9 {
        b.pipe(P(x,0),"water")?;
        b.pipe(P(x,-1),"water")?;
    }
    b.port(P(10,0),"water",true)?;
    for x in (2..=8).step_by(2) {
        b.pipe(P(x,1),"water")?;
    }
    tube(&mut b,P(4,2),P(4,8),S)?;
    b.pipe(P(4,9),"water")?;
    b.faces.push((P(6,1),N,"water".into()));
    let sink=b.add(POLE,P(8,3),N,json!({}))?;
    b.wire(b.occ[&P(8,1)],sink,1);
    check(&mut b);
    for p in [P(2,1),P(4,1),P(4,2),P(4,8),P(4,9)] {
        assert!(b.get(p).is_none());
    }
    for p in [P(6,1),P(8,1)] {
        assert!(b.get(p).is_some());
    }
    assert!(component(&b,P(0,0)).contains(&P(10,0)));
    assert!(b.tunnels.is_empty());
    Ok(())
}

#[test]
fn occupied_length_and_material_cost_distinguish_open_pipe_runs() -> Answer<()> {
    let job=Job::parse(r#"{"spm":60}"#)?;
    for reach in 2..=REACH {
        let mut b=Board::default();
        b.port(P(0,2),"water",false)?;
        tube(&mut b,P(1,2),P(1+reach,2),E)?;
        b.port(P(2+reach,2),"water",true)?;
        let mut cross=b.clone();
        cross.belt(P(2,2),S)?;
        assert_eq!(expose(&mut cross,&job),0);
        let before=crate::report::metrics(&b);
        assert_eq!(expose(&mut b,&job),1);
        assert_eq!(expose(&mut b,&job),0);
        let after=crate::report::metrics(&b);
        assert_eq!(before["pipe_tiles"],after["pipe_tiles"]);
        assert!(before["cost_index"].as_f64()>after["cost_index"].as_f64());
        assert!(component(&b,P(0,2)).contains(&P(reach+2,2)));
    }
    Ok(())
}

#[test]
fn surface_pipes_cannot_bridge_domains_or_cross_a_valve() -> Answer<()> {
    let mut b=Board::default();
    b.port(P(0,2),"water",false)?;
    tube(&mut b,P(1,2),P(7,2),E)?;
    b.port(P(8,2),"water",true)?;
    let mut job=Job::parse(r#"{"spm":60}"#)?;
    for x in [1,4,7] {
        for k in ["water","petroleum-gas"]{
            let mut other=b.clone();
            other.pipe(P(x,1),k)?;
            assert_eq!(expose(&mut other,&job),0);
        }
    }
    let mut metered=b.clone();
    metered.add("overflow-valve",P(5,3),N,json!({}))?;
    assert_eq!(expose(&mut metered,&job),0);
    job.build_prices.insert("pipe".into(),10.);
    assert_eq!(expose(&mut b,&job),0);
    Ok(())
}

#[test]
fn clearing_a_fluid_leaf_reopens_its_belt_atomically() -> Answer<()> {
    let mut b = line()?;
    b.pipe(P(6, 3), "water")?;
    b.pipe(P(6, 4), "water")?;
    b.underground(P(4, 4), P(8, 4), E, 1)?;
    for p in [P(4, 4), P(8, 4)] {
        b.tag(p, "iron-plate");
    }
    let (next, n) = resolved(&b).unwrap();
    assert_eq!(n, 2);
    assert_eq!(b.get(P(6, 4)).unwrap().name, "pipe");
    for x in 4..=8 {
        let tile = next.get(P(x, 4)).unwrap();
        assert_eq!((tile.name.as_str(), tile.d), (TURBO, E));
        assert_eq!(tile.cargo, ["iron-plate"]);
    }
    assert!(next.get(P(6, 3)).is_none());
    assert!(!next.terminals["water"].contains(&P(6, 4)));
    assert!(resolved(&next).is_none());
    next.check_belt_spans()
}

#[test]
fn deleting_a_crossed_pipe_preserves_an_active_lane_filter() -> Answer<()> {
    let mut b = line()?;
    b.pipe(P(6, 3), "water")?;
    b.underground(P(4, 3), P(8, 3), E, 1)?;
    b.belt(P(4, 4), N)?;
    let (next, n) = resolved(&b).unwrap();
    assert_eq!(n, 1);
    assert!(next.get(P(6, 3)).is_none());
    assert!(next.tunnels.iter().any(|t| t.layer == 1 && next.filters_lanes(t)));
    next.check_belt_spans()
}

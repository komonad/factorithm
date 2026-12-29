use super::*;

const ACID: &str = "sulfuric-acid";

#[test]
fn adjacent_mouths_can_isolate_a_pair_of_side_contacts() -> Answer<()> {
    let mut b = Board::default();
    let ends = [P(1, 1), P(4, 1)];
    for p in ends {
        b.pipe(p, "water")?;
    }
    let size = P(6, 3);
    for p in rect(P(0, 0), size) {
        if p.1 != 1 || p.0 == 0 || p.0 == 5 {
            b.reserved.insert(p);
        }
    }
    let mut dry = b.clone();
    crate::fabric::route(&mut dry, size, &[], 0)?;
    assert!(dry.tunnels.is_empty());
    for x in [2, 3] {
        let p = P(x, 2);
        b.reserved.remove(&p);
        b.pipe(p, "light-oil")?;
    }
    crate::fabric::route(&mut b, size, &[], 0)?;
    assert!(b
        .tunnels
        .iter()
        .any(|t| t.layer == 3 && t.a.distance(t.b) == 1));
    let g = Graph::read(&b)?;
    assert!(g.flood(ends[0], &[]).contains(&ends[1]));
    assert!(!g.flood(ends[0], &[]).contains(&P(2, 2)));
    crate::fabric::check_fluids(&b, size)
}

fn processor(b: &mut Board, p: P, turn: u8, mirror: bool) -> Answer<()> {
    let id = b.add("electromagnetic-plant", p, turn, json!({"mirror": mirror}))?;
    b.entities[id].recipe = "processing-unit".into();
    for s in b.entities[id].sockets()? {
        b.openings.insert(p + P(s.dx, s.dy), s.fluid);
    }
    Ok(())
}

#[test]
fn one_way_alternatives_do_not_join_supply_domains() -> Answer<()> {
    for (name, recipe) in [
        ("cryogenic-plant", "carbon"),
        ("foundry", "tungsten-plate"),
        ("chemical-plant", "carbon"),
    ] {
        let mut b = Board::default();
        let pos = P(10, 10);
        let id = b.add(name, pos, E, json!({"mirror":true}))?;
        b.entities[id].recipe = recipe.into();
        let sockets = b.entities[id].sockets()?;
        assert!(sockets.len() > 1 && sockets.iter().all(|p| p.inlet && !p.bidirectional));
        for s in sockets {
            let p = pos + P(s.dx, s.dy);
            b.openings.insert(p, s.fluid.clone());
            b.pipe(p, &s.fluid)?;
        }
        let g = Graph::read(&b)?;
        assert!(headers(&b)?.is_empty());
        assert_eq!(g.over(0).len(), b.openings.len());
        assert!(!crate::normalize::pipes::trim_leads(&mut b));
    }
    Ok(())
}

#[test]
fn a_shared_one_way_box_can_change_its_only_tap() -> Answer<()> {
    let mut b = Board::default();
    let center = P(10, 10);
    let id = b.add("foundry", center, N, json!({}))?;
    b.entities[id].recipe = "tungsten-plate".into();
    let fluid = "molten-iron";
    let a = P(9, 13);
    let z = P(11, 13);
    let source = P(11, 17);
    for p in [a, z] {
        b.openings.insert(p, fluid.into());
    }
    b.faces.push((a, S, fluid.into()));
    for y in 13..=17 {
        b.pipe(P(9, y), fluid)?;
    }
    for x in 10..=11 {
        b.pipe(P(x, 17), fluid)?;
    }
    b.reserved.insert(source);
    let next = shorten(&b, 1).expect("the closer mouth can replace the original leaf");
    assert!(next.get(a).is_none());
    assert_eq!(next.faces, vec![(z, S, fluid.into())]);
    assert!(Graph::read(&next)?.flood(source, &[]).contains(&z));
    assert_eq!(next.pipes[fluid].len(), 5);
    assert!(headers(&next)?.is_empty());
    b.reserved.insert(z);
    if let Some(other) = shorten(&b, 1) {
        assert!(other.get(z).is_none());
        assert!(Graph::read(&other)?.flood(source, &[]).contains(&a));
    }
    Ok(())
}

#[test]
fn a_shared_box_is_a_header_even_without_a_tunnel() -> Answer<()> {
    let mut b = Board::default();
    processor(&mut b, P(8, 5), E, true)?;
    let [a, z] = [P(8, 2), P(7, 7)];
    b.pipe(a, ACID)?;
    b.pipe(z, ACID)?;
    let groups = headers(&b)?;
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].taps, [z, a]);
    assert!(Graph::read(&b)?.flood(a, &[]).contains(&z));
    assert!(check(&b, 5).is_err());
    let q = P(3, 7);
    b.connect_socket(z, q, W)?;
    assert!(!Graph::read(&b)?.flood(a, &[]).contains(&z));
    assert!(headers(&b)?.is_empty());
    Ok(())
}

#[test]
fn an_end_fed_row_counts_towards_the_network_extent() -> Answer<()> {
    let mut b = Board::default();
    for i in 0..4 {
        processor(&mut b, P(8, 5 + 4 * i), E, i % 2 == 1)?;
    }
    b.pipe(P(7, 2), ACID)?;
    assert!(check(&b, 14).is_err());
    check(&b, 16)
}

#[test]
fn shared_channels_pass_only_between_reciprocal_faces() -> Answer<()> {
    for mirror in [true, false] {
        let mut b = Board::default();
        processor(&mut b, P(8, 5), E, false)?;
        processor(&mut b, P(8, 9), E, mirror)?;
        let z = P(if mirror { 7 } else { 8 }, 11);
        b.pipe(P(7, 2), ACID)?;
        b.pipe(z, ACID)?;
        assert_eq!(Graph::read(&b)?.flood(P(7, 2), &[]).contains(&z), mirror);
    }
    Ok(())
}

#[test]
fn initial_routing_can_join_two_sealed_taps_through_their_boxes() -> Answer<()> {
    let mut b = Board::default();
    processor(&mut b, P(8, 5), E, false)?;
    processor(&mut b, P(8, 15), E, true)?;
    let [a, z] = [P(7, 2), P(7, 17)];
    for p in [a, z] {
        b.pipe(p, ACID)?;
        b.reserved.extend(p.neighbors());
    }
    b.belt(P(8, 10), E)?;
    let size = P(18, 20);
    let mut sealed = b.clone();
    sealed.reserved.insert(P(8, 7));
    assert!(crate::fabric::route(&mut sealed, size, &[], 0).is_err());
    crate::fabric::route(&mut b, size, &[], 0)?;
    assert!(Graph::read(&b)?.flood(a, &[]).contains(&z));
    assert_eq!(b.get(P(8, 7)).map(|v| v.d), Some(N));
    assert_eq!(b.get(P(8, 12)).map(|v| v.d), Some(S));
    assert_eq!(b.get(P(8, 10)).unwrap().name, TURBO);
    assert_eq!(b.pipes[ACID].len(), 4);
    let meter = b.add("constant-combinator", P(5, 2), N, json!({}))?;
    b.wire(b.occ[&a], meter, 1);
    b.faces.push((z, S, ACID.into()));
    assert!(crate::normalize::pipes::trim_leads(&mut b));
    assert!(b.get(a).is_some());
    assert!(b.get(z).is_none());
    assert!(b.faces.is_empty());
    assert_eq!(b.openings.get(&z).map(String::as_str), Some(ACID));
    crate::fabric::check_fluids(&b, size)
}

#[test]
fn a_detour_can_use_unused_mouths_on_both_sides() -> Answer<()> {
    let mut b = Board::default();
    processor(&mut b, P(8, 5), E, false)?;
    processor(&mut b, P(8, 15), E, true)?;
    for y in [2, 17] {
        for x in 1..=7 {
            b.pipe(P(x, y), ACID)?;
        }
    }
    for y in 3..17 {
        b.pipe(P(1, y), ACID)?;
    }
    b.belt(P(8, 10), E)?;
    let reduced = shorten(&b, 2).expect("the two facing ports admit a shorter bore");
    assert_eq!(reduced.pipes[ACID].len(), 4);
    assert!(reduced.get(P(1, 10)).is_none());
    assert_eq!(reduced.get(P(8, 10)).unwrap().name, TURBO);
    assert!(reduced
        .tunnels
        .iter()
        .any(|t| t.layer == 3 && Points::from([t.a, t.b]) == Points::from([P(8, 7), P(8, 12)])));
    assert!(Graph::read(&reduced)?
        .flood(P(7, 2), &[])
        .contains(&P(7, 17)));
    b.reserved.insert(P(8, 7));
    b.heat_clearance.insert(P(8, 12));
    if let Some(other) = shorten(&b, 2) {
        assert!(other.get(P(8, 7)).is_none() && other.get(P(8, 12)).is_none());
    }
    Ok(())
}

fn line(length: i32, d: u8) -> Answer<(Board, Supply)> {
    let mut b = Board::default();
    let first = if matches!(d, W | N) {
        P(0, 0).step(d, 1 - length)
    } else {
        P(0, 0)
    };
    b.port(first, "water", false)?;
    for x in 1..length {
        b.pipe(first.step(d, x), "water")?;
    }
    let last = first.step(d, length - 1);
    Ok((
        b,
        Supply {
            name: "water".into(),
            feeds: Points::from([first]),
            protected: Points::from([first, last]),
            loads: BTreeMap::from([(last, vec![(last, 650.)])]),
        },
    ))
}

#[test]
fn the_inlet_and_buried_distance_count_towards_extent() -> Answer<()> {
    for length in [LIMIT, LIMIT + 1, GAME_LIMIT, GAME_LIMIT + 1] {
        let mut b = Board::default();
        b.port(P(0, 0), "water", false)?;
        let mut x = 1;
        while x + 10 < length {
            b.underground(P(x, 0), P(x + 10, 0), E, 3)?;
            x += 11;
        }
        for i in x..length {
            b.pipe(P(i, 0), "water")?
        }
        assert_eq!(check(&b, LIMIT).is_ok(), length <= LIMIT);
        assert_eq!(check(&b, GAME_LIMIT).is_ok(), length <= GAME_LIMIT);
    }
    let mut b = Board::default();
    assert!(b.underground(P(0, 1), P(11, 1), E, 3).is_err());
    assert!(b.entities.is_empty());
    b.add("pipe-to-ground", P(0, 1), W, json!({}))?;
    b.add("pipe-to-ground", P(11, 1), E, json!({}))?;
    b.tunnels.push(Tunnel {
        a: P(0, 1),
        b: P(11, 1),
        d: E,
        layer: 3,
    });
    assert!(check(&b, LIMIT).is_err());
    Ok(())
}

#[test]
fn direction_follows_the_source_and_wire_ids_survive() -> Answer<()> {
    for d in [N, E, S, W] {
        let (mut b, supply) = line(LIMIT + 1, d)?;
        let a = b.add("constant-combinator", P(350, 5), N, json!({}))?;
        let z = b.add("constant-combinator", P(350, 6), N, json!({}))?;
        b.wire(a, z, 1);
        let g = Graph::read(&b)?;
        let nodes = g.over(LIMIT).pop().unwrap();
        let cut = cuts(&b, &g, &nodes, &supply).remove(0);
        assert_eq!(cut.d, d);
        remove(&mut b, cut.pair);
        pump(&mut b, cut.pair[1], cut.d, &supply.name)?;
        let e = b.entities.last().unwrap();
        assert!(e.attrs.get("quality").is_none());
        assert_eq!(e.tiles().collect::<Points>(), Points::from(cut.pair));
        assert_eq!(b.entities[b.wires[0][0] - 1].pos, P(350, 5));
        assert_eq!(b.entities[b.wires[0][2] - 1].pos, P(350, 6));
        check(&b, LIMIT)?;
    }
    Ok(())
}

#[test]
fn capacity_is_per_machine_even_with_shared_socket_faces() -> Answer<()> {
    let (b, mut supply) = line(LIMIT + 6, E)?;
    let machine = P(LIMIT + 5, 0);
    let g = Graph::read(&b)?;
    let nodes = g.over(LIMIT).pop().unwrap();
    supply.loads.insert(P(LIMIT + 4, 0), vec![(machine, 650.)]);
    assert_eq!(supply.flow(&nodes), 650.);
    supply
        .loads
        .get_mut(&machine)
        .unwrap()
        .push((P(400, 0), 650.));
    assert_eq!(supply.flow(&nodes), 1300.);
    assert!(cuts(&b, &g, &nodes, &supply).is_empty());
    Ok(())
}

#[test]
fn a_short_loop_can_contain_more_than_three_hundred_pipes() -> Answer<()> {
    let mut b = Board::default();
    for x in 0..201 {
        for y in [0, 2] {
            b.pipe(P(x, y), "water")?;
        }
    }
    for x in [0, 200] {
        b.pipe(P(x, 1), "water")?;
    }
    check(&b, LIMIT)
}

#[test]
fn a_shared_inlet_feeds_separate_pressure_domains_in_parallel() -> Answer<()> {
    let (mut b, mut supply) = line(LIMIT + 40, E)?;
    b.port(P(0, 1), "water", false)?;
    supply.feeds.insert(P(0, 1));
    supply.protected.insert(P(0, 1));
    let end = P(LIMIT + 39, 0);
    supply.loads.get_mut(&end).unwrap()[0].1 = 3600.01;
    let job = Job::parse(r#"{"per_min":{"steel-plate":1200}}"#)?;
    let size = P(LIMIT + 41, 12);
    let g = Graph::read(&b)?;
    let group = g.over(LIMIT).pop().unwrap();
    bank::install(&mut b, &g, size, &job, &supply, &group)?;
    let g = Graph::read(&b)?;
    let head = g.flood(P(0, 0), &[]);
    let tail = g.flood(end, &[]);
    assert!(head.is_superset(&supply.feeds));
    assert!(head.is_disjoint(&tail));
    let mut count = 0;
    for e in b.entities.iter().filter(|e| e.name == "pump") {
        count += 1;
        let back = if matches!(e.d, N | W) {
            e.pos
        } else {
            e.pos.step(e.d, -1)
        };
        assert!(head.contains(&back.step(e.d, -1)));
        assert!(tail.contains(&back.step(e.d, 2)));
        assert!(e.attrs.get("quality").is_none());
    }
    assert_eq!(count, 4);
    assert!(b
        .occ
        .keys()
        .all(|q| q.0 > 0 && q.0 < size.0 - 1 || supply.feeds.contains(q)));
    check(&b, LIMIT)
}

#[test]
fn no_cut_on_a_ring_without_a_bridge() -> Answer<()> {
    let (mut b, supply) = line(LIMIT + 3, E)?;
    for x in 0..LIMIT + 3 {
        b.pipe(P(x, 2), "water")?;
    }
    for x in [0, LIMIT + 2] {
        b.pipe(P(x, 1), "water")?;
    }
    let g = Graph::read(&b)?;
    let nodes = g.over(LIMIT).pop().unwrap();
    assert!(cutsets(&b, &g, &nodes, &supply, true).is_empty());
    Ok(())
}

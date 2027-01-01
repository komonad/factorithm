use super::*;

fn fixture() -> Draft {
    let mut b = Board::default();
    let at = P(11, 5);
    for x in 11..=13 {
        b.belt(P(x, 5), E).unwrap();
    }
    b.port(P(14, 5), "iron-plate", true).unwrap();
    let links = ["iron-plate", "copper-plate"]
        .into_iter()
        .zip([S, N])
        .map(|(item, d)| {
            let pos = if d == S { P(0, 2) } else { P(0, 8) };
            b.port(pos, item, false).unwrap();
            Link {
                from: Pin::new(pos, E),
                to: Pin::new(at, d),
                item: item.into(),
                rate: 5.,
            }
        })
        .collect();
    Draft {
        b,
        size: P(15, 11),
        links,
        offsets: vec![],
    }
}

fn with_hands(sides: &[u8]) -> Draft {
    let mut draft = fixture();
    let b = &mut draft.b;
    for x in 3..=6 {
        b.belt(P(x, 5), E).unwrap();
        b.tag(P(x, 5), "iron-plate");
    }
    for (i, &side) in sides.iter().enumerate() {
        b.add(BULK, P(3 + i as i32, 5).step(side, 1), side, json!({}))
            .unwrap();
    }
    draft.links[0].from = Pin::new(P(6, 5), E);
    draft
}

#[test]
fn mixed_row_accepts_an_interior_split_only_when_it_shortens_both_feeds_together() {
    let mut b = Board::default();
    let start = P(3, 6);
    for x in 3..=23 {
        b.belt(P(x, 6), E).unwrap();
        if x % 4 == 0 {
            b.add(BULK, P(x, 7), N, json!({})).unwrap();
        }
    }
    let mut draft = Draft {
        b,
        size: P(28, 12),
        links: Vec::new(),
        offsets: Vec::new(),
    };
    for (item, x, d) in [("iron-plate", 12, S), ("copper-plate", 18, N)] {
        let from = P(x, 1);
        draft.b.belt(from, S).unwrap();
        draft.links.push(Link {
            from: Pin::new(from, S),
            to: Pin::new(start, d),
            item: item.into(),
            rate: 3.,
        });
    }
    let mut candidate = draft.clone();
    let survey = Survey::new(&draft).unwrap();
    let branch = survey.branch(start, [0, 1]).unwrap();
    assert!(branch.install(&mut candidate));
    let length = |d: &Draft| {
        d.links
            .iter()
            .map(|l| l.from.next().distance(l.to.before()))
            .sum::<i32>()
    };
    assert!(length(&candidate) + 3 < length(&draft));
    assert_eq!(candidate.links[0].to.p, candidate.links[1].to.p);
    assert_eq!(candidate.b.get(start).unwrap().d, W);
    assert_eq!(candidate.b.get(P(23, 6)).unwrap().d, E);
    assert_eq!(draft.b.get(start).unwrap().d, E);
    for link in &mut draft.links {
        link.from = Pin::new(link.to.before().step(link.to.d, -1), link.to.d);
    }
    assert!(Survey::new(&draft).unwrap().branch(start, [0, 1]).is_none());
}

#[test]
fn a_mixed_row_can_draw_from_the_far_end_without_a_splitter() {
    let mut b = Board::default();
    let start = P(4, 6);
    for x in 4..=27 {
        b.belt(P(x, 6), E).unwrap();
        if x % 3 == 2 {
            b.add(crate::inserters::LONG, P(x, 8), N, json!({}))
                .unwrap();
        }
        b.belt(P(x, 7), E).unwrap();
    }
    b.reserved.insert(P(28, 6));
    let mut draft = Draft {
        b,
        size: P(36, 12),
        links: vec![],
        offsets: vec![],
    };
    for (item, y, d) in [("iron-plate", 3, S), ("copper-plate", 9, N)] {
        let from = P(32, y);
        draft.b.belt(from, W).unwrap();
        draft.links.push(Link {
            from: Pin::new(from, W),
            to: Pin::new(start, d),
            item: item.into(),
            rate: 0.5,
        });
    }
    let change = Survey::new(&draft).unwrap().branch(start, [0, 1]).unwrap();
    assert!(change.install(&mut draft));
    let receive = draft.links[0].to;
    assert!(receive.p.0 >= 28);
    assert_eq!(draft.links[1].to.p, receive.p);
    assert_eq!(draft.links[1].to.d, receive.d ^ 2);
    assert!((4..=receive.p.0).all(|x| draft.b.get(P(x, 6)).unwrap().d == W));
    assert!(!draft
        .b
        .entities
        .iter()
        .any(|e| e.name.ends_with("splitter")));
    route(&mut draft.b, draft.size, &draft.links, 13).unwrap();
}

#[test]
fn axial_discharges_steer_a_private_feed_into_a_shared_lane() {
    let mut draft = with_hands(&[]);
    let hand = draft.b.add(BULK, P(2, 5), W, json!({})).unwrap();
    let input = draft.links[0].from.p;
    let wanted = Lane::deposited(E, draft.links[0].to.d).unwrap();
    let row = |b: &Board| b.entities[hand].stroke().unwrap().drop.lane(E);
    assert_ne!(row(&draft.b), wanted);
    let mut through = alternatives(&draft, 0).into_iter()
        .find(|d| d.links[0].to.d == E).unwrap();
    assert_eq!(row(&through.b), wanted);
    assert_eq!(through.b.entities[hand].attrs["mirror"], true);
    assert_ne!(row(&draft.b), wanted);
    route(&mut through.b, through.size, &through.links, 5).unwrap();
    assert_eq!(through.b.get(input).unwrap().d, E);
    draft.b.add(BULK, P(4, 6), N, json!({})).unwrap();
    assert!(Survey::new(&draft).unwrap().steer(0, wanted).is_none());
}

#[test]
fn low_rate_does_not_guarantee_a_spare_lane() {
    for draft in [fixture(), with_hands(&[S, N]), with_hands(&[N])] {
        assert!(alternatives(&draft, 0).iter().all(|v| v.links[0].to.d != E));
    }
    let mut over = with_hands(&[S]);
    over.links[1].rate = 200.;
    assert!(alternatives(&over, 0).is_empty());
}

#[test]
fn a_single_lane_can_continue_through_a_perpendicular_merge() {
    let mut draft = with_hands(&[S, S]);
    let mut new = alternatives(&draft, 0)
        .into_iter()
        .find(|d| d.links[0].to.d == E)
        .unwrap();
    assert_eq!(new.links[1].to.d, N);
    assert_eq!(new.links[0].to.arrivals, (1 << S) | (1 << E));
    assert_eq!(new.links[1].to.arrivals, 0);
    assert_eq!(draft.links[0].to.d, S);
    route(&mut draft.b, draft.size, &draft.links, 5).unwrap();
    route(&mut new.b, new.size, &new.links, 5).unwrap();
    let m = crate::report::metrics(&new.b);
    assert_eq!(m["inline_merges"], 1);
    assert_eq!(m["opposed_merges"], 0);
    assert!(m["belt_tiles"].as_u64() < crate::report::metrics(&draft.b)["belt_tiles"].as_u64());
}

#[test]
fn a_side_tap_cannot_truncate_an_existing_underground_pair() {
    let mut draft = fixture();
    let tier = BeltTier::by_name(TURBO).unwrap();
    let outer = Tunnel {
        a: P(2, 5),
        b: P(13, 5),
        d: E,
        layer: tier.layer,
    };
    draft.b.tunnels.push(outer);
    let inner = Tunnel {
        a: P(7, 5),
        b: P(11, 5),
        d: E,
        layer: tier.layer,
    };
    assert!(bridge(&mut draft, 0, &inner).is_none());
    assert_eq!(draft.b.tunnels.len(), 1);
    assert!(draft.b.get(inner.a).is_none());
    assert_eq!(draft.b.get(inner.b).unwrap().name, TURBO);
}

#[test]
fn the_hood_selects_the_incoming_lane_in_each_orientation() {
    for dir in DIRS {
        let left = (dir + 3) % 4;
        let right = (dir + 1) % 4;
        assert_eq!(Lane::admitted(dir, left, true), Some(Lane::Right));
        assert_eq!(Lane::admitted(dir, right, true), Some(Lane::Left));
        assert_eq!(Lane::admitted(dir, left, false), Some(Lane::Left));
        assert_eq!(Lane::admitted(dir, right, false), Some(Lane::Right));
        assert_eq!(Lane::admitted(dir, dir, false), None);
    }
}

#[test]
fn a_filter_pair_crosses_real_equipment_and_keeps_the_two_inputs_separate() {
    let mut draft = fixture();
    draft.b.add("steel-chest", P(9, 5), N, json!({})).unwrap();
    let mut candidate = alternatives(&draft, 0).pop().unwrap();
    assert_eq!(candidate.b.tunnels.len(), 1);
    assert!(candidate.b.tunnels[0].inside().any(|p| p == P(9, 5)));
    route(&mut candidate.b, candidate.size, &candidate.links, 5).unwrap();
    candidate.b.open_spans().unwrap();
    candidate.b.check_belt_spans().unwrap();
    let m = crate::report::metrics(&candidate.b);
    assert_eq!(m["lane_filters"], 2);
    assert_eq!(m["inline_merges"], 0);
    assert!(draft.b.tunnels.is_empty());
    assert_eq!(draft.b.get(P(11, 5)).unwrap().name, TURBO);
}

#[test]
fn only_two_independent_opposed_lanes_can_move_their_merge() {
    let mut d = fixture();
    let list = shareable(&d.b, d.size, &d.links, 2);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].inputs, [2, 3]);
    d.links[1].to.d = d.links[0].to.d;
    assert!(shareable(&d.b, d.size, &d.links, 0).is_empty());
    d.links[1].to.d ^= 2;
    d.links[1].rate = data().belt_rate(&d.links[1].item) * 0.5 + 1.;
    assert!(shareable(&d.b, d.size, &d.links, 0).is_empty());
    d.links[1].rate = 5.;
    d.links[1].item = "a|b".into();
    assert!(shareable(&d.b, d.size, &d.links, 0).is_empty());
}

#[test]
fn an_occupied_side_accepts_a_single_shared_approach() {
    let mut d = fixture();
    d.b.belt(P(11, 4), E).unwrap();
    let sides = d
        .links
        .iter()
        .map(|l| (4 + l.to.d - E) % 4)
        .collect::<Vec<_>>();
    prepare(&mut d);
    assert_eq!(d.links.len(), 3);
    let trunk = &d.links[2];
    assert_eq!(trunk.item, "iron-plate|copper-plate");
    assert_eq!(trunk.to.p, P(11, 5));
    assert_eq!(trunk.to.d, E);
    for (l, side) in d.links[..2].iter().zip(sides) {
        assert_eq!(l.to.p, trunk.from.p);
        assert_eq!((4 + l.to.d - trunk.from.d) % 4, side);
    }
    let options = Rules::new(None, false);
    solve(
        &mut d.b,
        d.size,
        &d.links,
        0,
        &BTreeMap::new(),
        Mode::Flexible(&options),
    )
    .unwrap();
    d.b.check_belt_spans().unwrap();
}

fn westbound_pickups() -> Draft {
    let mut d = fixture();
    d.size = P(36, 16);
    d.b = Board::default();
    for l in &mut d.links {
        l.to.p = P(31, 7);
        l.from.p.1 = if l.to.d == S { 4 } else { 10 };
        d.b.port(l.from.p, &l.item, false).unwrap();
    }
    for x in 10..=31 {
        d.b.belt(P(x, 7), W).unwrap();
    }
    for x in [10, 15, 21, 30] {
        d.b.add("inserter", P(x, 8), N, json!({})).unwrap();
    }
    d.b.reserved.insert(P(9, 7));
    d
}

#[test]
fn upstream_suppliers_feed_the_near_end_of_a_pickup_row() {
    let allowed: crate::inserters::Allowed =
        serde_json::from_value(json!(["inserter", "long-handed-inserter"])).unwrap();
    allowed.scope(|| {
        let mut d = westbound_pickups();
        let mut opts = Rules::new(None, false);
        opts.share = true;
        solve(&mut d.b, d.size, &d.links, 0, &BTreeMap::new(), Mode::Flexible(&opts)).unwrap();
        assert!((10..=31).all(|x| d.b.get(P(x, 7)).unwrap().d == E));
        assert!(d.b.reserved.contains(&P(32, 7)));
        assert!(!d.b.reserved.contains(&P(9, 7)));
        assert!(d
            .b
            .entities
            .iter()
            .any(|e| e.cargo.iter().any(|s| s.contains('|'))));
        d.b.check_belt_spans().unwrap();
    });
}

#[test]
fn a_mixed_row_with_an_injection_or_a_wire_keeps_its_direction() {
    let mut d = westbound_pickups();
    let reversible = |d: &Draft| {
        shareable(&d.b, d.size, &d.links, 0)
            .into_iter()
            .any(|m| m.far.is_some())
    };
    assert!(reversible(&d));
    let hand = d.b.occ[&P(15, 8)];
    d.b.entities[hand].d = S;
    assert!(!reversible(&d));
    d.b.entities[hand].d = N;
    d.b.wire(d.b.occ[&P(24, 7)], hand, 1);
    assert!(!reversible(&d));
}

#[test]
fn lane_order_is_free_only_on_an_unobserved_terminal_row() {
    let mut d = westbound_pickups();
    assert!(can_swap(&d));
    let id = d.b.occ[&P(15, 8)];
    d.b.entities[id].d = S;
    assert!(!can_swap(&d));
    d.b.entities[id].d = N;
    d.b.wire(id, d.b.occ[&P(22, 7)], 1);
    assert!(!can_swap(&d));
}

#[test]
fn shared_trunk_can_turn_into_the_only_open_side() {
    let mut d = fixture();
    let inlet = d.links[0].to.p;
    d.b.reserved.extend([inlet.step(S,1),inlet.step(W,1)]);
    let options = Rules::new(None,false);
    let candidates = entries::junctions::placements(&d,false,4);
    assert!(!candidates.is_empty());
    let mut wired = false;
    for mut v in candidates {
        assert_eq!(v.links.len(),3);
        let trunk=&v.links[2];
        assert_eq!(trunk.to, Pin::new(inlet,E));
        for i in 0..2 {
            let from = d.links[i].to;
            let to = v.links[i].to;
            let face=trunk.from.d;
            assert_eq!(to.p,trunk.from.p);
            assert_eq!(Lane::deposited(E,from.d),Lane::deposited(face,to.d));
        }
        if solve(&mut v.b,v.size,&v.links,0,&BTreeMap::new(),Mode::Flexible(&options)).is_ok(){
            v.b.check_belt_spans().unwrap();
            assert!(v.b.feeds_belt(inlet.step(N,1),S));
            wired=true;
        }
    }
    assert!(wired);
    d.b.reserved.insert(inlet.step(N,1));
    assert!(entries::junctions::placements(&d,false,4).is_empty());
}

#[test]
fn feedback_follows_the_deepest_repeated_failure() {
    let mut evidence = Failures::default();
    for _ in 0..8 {
        evidence.record(Conflict::Access {blocked:P(0,1), endpoint:P(0,2)}, "start".into());
    }
    for x in [1,2,1] {
        evidence.record(Conflict::Path(vec![P(x,1)]), x.to_string());
    }
    assert_eq!(evidence.strongest(),(Conflict::Path(vec![P(1,1)]),"1".into()));
}

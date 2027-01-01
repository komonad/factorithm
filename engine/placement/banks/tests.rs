use super::*;

#[test]
fn reordered_outlets_are_priced_at_their_target_positions() {
    let inlets = BTreeMap::new();
    let balanced = BTreeSet::new();
    let policy = InletPolicy {
        inlets: &inlets,
        balanced: &balanced,
        reserve: None,
        weight: 0.,
        optimize: true,
    };
    let taps = [(P(20, 2), 180.), (P(13, 8), 60.), (P(15, 11), 180.)];
    let supply = Supply::prepare(&taps, 2, true, policy).unwrap();
    assert_ne!(supply.order, vec![0, 1, 2]);
    for (i, &j) in supply.order.iter().enumerate() {
        assert_eq!((supply.points[i], supply.rates[i]), taps[j]);
    }
    let cost: i32 = supply
        .order
        .iter()
        .enumerate()
        .map(|(i, &j)| {
            let (P(_, y), _) = taps[j];
            (y - i as i32 - 5).abs()
        })
        .sum();
    assert_eq!(supply.vertical(5, 0.), f64::from(cost));
    let fixed = Supply::prepare(
        &taps,
        2,
        true,
        InletPolicy {
            optimize: false,
            ..policy
        },
    )
    .unwrap();
    assert_eq!(fixed.order, supply.order);
    assert_eq!(fixed.points, taps.map(|x| x.0));
    assert_ne!(fixed.vertical(5, 0.), supply.vertical(5, 0.));
}

#[test]
fn no_quote_for_a_splitter_bank_without_an_empty_interval() {
    let inlets = BTreeMap::new();
    let balanced = BTreeSet::new();
    let policy = InletPolicy {
        inlets: &inlets,
        balanced: &balanced,
        reserve: None,
        weight: 1.,
        optimize: true,
    };
    let supply = Supply::prepare(&[(P(14, 2), 98.), (P(30, 8), 117.)], 1, false, policy).unwrap();
    let mut board = Board::default();
    let (_, count, peak) = supply.estimate(&board, 10, policy.weight).unwrap();
    assert_eq!(count, 1);
    assert!((peak - 215. / 240.).abs() <= EPS);
    board.reserved.extend((0..10).map(|y| P(1, y)));
    assert!(supply.estimate(&board, 10, policy.weight).is_none());
}

fn feed_group(rates: &[f64]) -> Graph {
    let mut g = Graph::default();
    for (owner, &q) in rates.iter().enumerate() {
        let mut block = crate::synthesis::Block::new("row", 0);
        block.inlet("iron-plate", q, Pin::new(P(0, 0), E), true);
        g.blocks.push(block);
        g.external.push(Endpoint { owner, port: 0 });
    }
    g
}

#[test]
fn frontage_depends_on_the_loader_count_and_fanout() {
    let capacity = data().belt_rate("iron-plate");
    let graph = feed_group(&[capacity * 0.8; 8]);
    assert!(crowded(&graph, 1));
    assert!(!crowded(&graph, 2));
    assert!(!crowded(&feed_group(&[capacity; 8]), 1));
}

#[test]
fn header_depth_is_measured_after_terminal_grouping() {
    let capacity = data().belt_rate("iron-plate");
    let graph = feed_group(&[capacity / 2.; 2]);
    let mut b = Board::default();
    b.belt(P(2, 1), E).unwrap();
    b.belt(P(2, 3), E).unwrap();
    let mut size = P(12, 6);
    let mut offsets = [P(2, 1), P(2, 3)];
    let inputs = BTreeMap::from([("iron-plate".to_owned(), 1)]);
    let policy = InletPolicy {
        inlets: &inputs,
        balanced: &BTreeSet::new(),
        reserve: None,
        weight: 1.,
        optimize: false,
    };
    reserve_frontage(&graph, &mut b, &mut size, &mut offsets, policy).unwrap();
    assert_eq!(size, P(14, 6));
    assert_eq!(offsets, [P(4, 1), P(4, 3)]);
    assert!(offsets.iter().all(|&p| b.get(p).is_some()));
    reserve_frontage(&graph, &mut b, &mut size, &mut offsets, policy).unwrap();
    assert_eq!(size, P(14, 6));
}

#[test]
fn pickup_orientation_follows_bends_and_underground_spans() {
    use crate::board::{BULK, N, S, W};
    let mut graph = feed_group(&[120.]);
    let input = graph.external[0];
    let b = &mut graph.blocks[0].cell.board;
    b.underground(P(0, 0), P(4, 0), E, 1).unwrap();
    b.belt(P(5, 0), S).unwrap();
    b.belt(P(5, 1), S).unwrap();
    b.add(BULK, P(4, 1), E, serde_json::json!({})).unwrap();
    b.add("long-handed-inserter", P(0, 2), N, serde_json::json!({}))
        .unwrap();
    assert_eq!(preferred_lane(&graph, input), Some(true));
    graph.blocks[0]
        .cell
        .board
        .add(BULK, P(6, 1), W, serde_json::json!({}))
        .unwrap();
    assert_eq!(preferred_lane(&graph, input), None);
}

#[test]
fn a_fork_has_one_preferred_lane_only_when_its_consumers_agree() {
    use crate::board::{BULK, S};
    let mut graph = feed_group(&[120., 60., 60.]);
    let root = graph.external[0];
    graph.blocks[0].kind = "fork";
    for owner in 1..=2 {
        graph.blocks[0].outlet("iron-plate", 60., Pin::new(P(0, owner as i32), E));
        let b = &mut graph.blocks[owner].cell.board;
        b.belt(P(0, 0), E).unwrap();
        b.add(BULK, P(0, -1), S, serde_json::json!({})).unwrap();
        graph.edges.push((
            Endpoint {
                owner: 0,
                port: owner - 1,
            },
            graph.external[owner],
        ));
    }
    assert_eq!(preferred_lane(&graph, root), Some(false));
    graph.blocks[1].cell.board.tag(P(0, 0), "copper-plate");
    assert_eq!(preferred_lane(&graph, root), None);
}

#[test]
fn fluid_inlet_can_branch_at_any_mouth() {
    let points = [P(7, 2), P(4, 20), P(19, 14), P(6, 2)];
    for (y, d) in branch_distance(&points, 24).into_iter().enumerate() {
        assert_eq!(d, points.iter().map(|p| p.distance(P(0, y as i32))).min().unwrap());
    }
}

#[test]
fn two_bands_put_the_nearest_intakes_on_opposite_outer_slots() {
    let taps=[P(3,1),P(20,1),P(36,1),P(3,12),P(20,12),P(36,12)];
    let order=fanout(&taps,4);
    assert_eq!(order,[0,1,2,5,4,3]);
    let assigned=order.iter().map(|&i|taps[i]).collect::<Vec<_>>();
    assert!(alignment_cost(&assigned,4,1.)<alignment_cost(&taps,4,1.));
}

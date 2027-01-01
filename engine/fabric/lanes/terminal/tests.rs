use super::*;

fn turnback() -> Answer<Draft> {
    let mut b = Board::default();
    for x in 4..=9 {
        let p = P(x, 9);
        b.belt(p, E)?;
        b.tag(p, "iron-plate");
        if x == 4 || x == 9 {
            b.add(BULK, p.step(N, 1), N, json!({}))?;
        }
    }
    for x in 3..=5 {
        let p = P(x, 2);
        b.belt(p, E)?;
        b.tag(p, "iron-plate");
        b.add(BULK, p.step(S, 1), N, json!({}))?;
    }
    b.reserved.insert(P(6, 2));
    Ok(Draft {
        b,
        size: P(14, 12),
        offsets: vec![],
        links: vec![Link {
            from: Pin::new(P(9, 9), E),
            to: Pin::new(P(3, 2), E),
            item: "iron-plate".into(),
            rate: 5.,
        }],
    })
}

#[test]
fn the_router_receives_the_nearest_collection_endpoint() -> Answer<()> {
    let mut base=turnback()?;
    let to=base.links[0].to;
    assert_eq!(orient_outputs(&mut base,false),1);
    assert_eq!(base.links[0].from,Pin::new(P(4,9),W));
    assert_eq!(base.links[0].to,to);
    assert!((4..=9).all(|x| base.b.get(P(x,9)).unwrap().d==W));
    assert_eq!(orient_outputs(&mut base,false),0);
    let mut shared=turnback()?;
    shared.b.tag(P(6,9),"steel-plate");
    assert_eq!(orient_outputs(&mut shared,true),0);
    Ok(())
}

#[test]
fn a_backtracking_output_can_leave_from_the_first_drop() -> Answer<()> {
    let draft = turnback()?;
    let mut options = choices(&draft);
    assert_eq!(options.changes.len(), 1);
    let end = options.changes.pop().unwrap();
    assert!(end.send.is_some() && end.take.is_none());
    let mut b = draft.b;
    for (p, d) in [(P(10, 9), N), (P(10, 8), N), (P(10, 7), N), (P(10, 6), W)] {
        b.belt(p, d)?;
    }
    b.add("steel-chest", P(6, 6), N, json!({}))?;
    b.underground(P(9, 6), P(3, 6), W, 1)?;
    b.belt(P(2, 6), N)?;
    for y in 3..6 {
        b.belt(P(2, y), N)?;
    }
    b.belt(P(2, 2), E)?;
    apply(&mut b, draft.size, vec![end], &Default::default());
    assert!((4..=9).all(|x| b.get(P(x, 9)).unwrap().d == W));
    assert_eq!(b.get(P(2, 2)).unwrap().d, E);
    assert!(b.tunnels.is_empty());
    assert_eq!(b.entities.iter().filter(|e| e.name == BULK).count(), 5);
    b.check_belt_spans()
}

#[test]
fn circuit_observers_and_mixed_contacts_block_reversal() -> Answer<()> {
    let mut base = turnback()?;
    base.b.tag(P(6, 9), "steel-plate");
    base.b.tag(P(3, 2), "steel-plate");
    assert!(choices(&base).changes.is_empty());
    let mut wired = turnback()?;
    wired
        .b
        .wire(wired.b.occ[&P(4, 9)], wired.b.occ[&P(3, 2)], 1);
    assert!(choices(&wired).changes.is_empty());
    Ok(())
}

#[test]
fn fixed_receiver_preserves_its_arrival_when_the_producer_reverses() -> Answer<()> {
    let mut base = turnback()?;
    base.b.reserved.insert(P(4, 2));
    let end = choices(&base).changes.pop().unwrap();
    assert!(end.send.is_some() && end.take.is_none());
    assert_eq!(end.to.p, P(3, 2));
    assert_eq!(end.to.d, E);
    base.links[0].to.arrivals = 1;
    assert!(choices(&base).changes.is_empty());
    Ok(())
}

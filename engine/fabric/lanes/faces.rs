//! Bind an unbranched pickup line to the other end after the junctions have
//! acquired physical positions. The approach reserve moves with the inlet.
use super::*;

fn reversed(base: &Draft, index: usize) -> Option<Draft> {
    let link = &base.links[index];
    let start = link.to;
    let d = start.d;
    let b = &base.b;
    let tier = BeltTier::by_name(&b.get(start.p)?.name)?;
    if start.arrivals != 0
        || link.item.contains('|')
        || link.from.next() == start.p
        || b.get(start.before()).is_some()
    {
        return None;
    }
    let mut line = BTreeSet::new();
    let mut end = start.p;
    while let Some(e) = b.get(end) {
        if e.name != tier.ground
            || e.d != d
            || e.attrs.get("control_behavior").is_some()
            || e.cargo.iter().any(|k| k != &link.item)
            || DIRS
                .into_iter()
                .any(|side| side != d && access::feeds(b, end.step(side, -1), side))
            || b.reserved.contains(&end)
        {
            return None;
        }
        line.insert(end);
        end = end.step(d, 1);
    }
    if line.len() < 2
        || !end.inside(base.size)
        || end.0 <= 0
        || end.0 >= base.size.0 - 1
        || !b.reserved.contains(&end)
        || b.reserved.contains(&start.before())
        || base.links.iter().enumerate().any(|(i, l)| {
            i != index
                && (line.contains(&l.from.p)
                    || line.contains(&l.to.p)
                    || l.from.next() == end
                    || l.to.before() == end
                    || l.from.next() == start.before())
        })
        || b.tails
            .iter()
            .any(|t| line.contains(&t.drop) || t.channel().any(|p| line.contains(&p)))
        || b.wires.iter().any(|&[a, _, z, _]| {
            [a, z]
                .into_iter()
                .any(|i| b.entities[i - 1].tiles().any(|p| line.contains(&p)))
        })
    {
        return None;
    }
    let mut used = false;
    for h in b.entities.iter().filter(|e| e.name.ends_with("inserter")) {
        let r = if h.name == crate::inserters::LONG {
            2
        } else {
            1
        };
        if line.contains(&h.pos.step(h.d, -r)) {
            return None;
        }
        if line.contains(&h.pos.step(h.d, r)) {
            if h.d % 2 == d % 2 {
                return None;
            }
            used = true;
        }
    }
    if !used {
        return None;
    }
    let mut next = base.clone();
    next.b.reserved.remove(&end);
    next.b.reserved.insert(start.before());
    next.links[index].to = Pin::new(end.step(d, -1), d ^ 2);
    for p in line {
        next.b.entities[next.b.occ[&p]].d = d ^ 2;
    }
    Some(next)
}

pub(crate) fn reconsider(base: &Draft, routed: &Board) -> Option<Draft> {
    let mut runs = Vec::new();
    crate::report::detour::runs(routed, |first, _, extra| {
        if extra >= 12 {
            runs.push((Reverse(extra), first));
        }
    });
    runs.sort_unstable();
    runs.into_iter().find_map(|(_, first)| {
        let id = base.links.iter().position(|l| l.from.next() == first)?;
        reversed(base, id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_unobserved_pickup_lines_can_change_ends() {
        let mut b = Board::default();
        for x in 3..=6 {
            b.belt(P(x, 3), E).unwrap();
        }
        b.reserved.insert(P(7, 3));
        let hand = b.add(BULK, P(4, 4), N, json!({})).unwrap();
        b.belt(P(9, 6), N).unwrap();
        let mut draft = Draft {
            b,
            size: P(12, 9),
            offsets: vec![],
            links: vec![Link {
                from: Pin::new(P(9, 6), N),
                to: Pin::new(P(3, 3), E),
                item: "iron-plate".into(),
                rate: 2.,
            }],
        };
        let flip = reversed(&draft, 0).unwrap();
        assert_eq!(flip.links[0].to.p, P(6, 3));
        assert_eq!(flip.links[0].to.d, W);
        assert!(flip.b.reserved.contains(&P(2, 3)));
        assert!(!flip.b.reserved.contains(&P(7, 3)));
        for x in 3..=6 {
            assert_eq!(flip.b.get(P(x, 3)).unwrap().d, W);
            assert_eq!(draft.b.get(P(x, 3)).unwrap().d, E);
        }
        draft.b.entities[hand].d = S;
        assert!(reversed(&draft, 0).is_none());
        draft.b.entities[hand].d = N;
        draft.b.belt(P(5, 2), S).unwrap();
        assert!(reversed(&draft, 0).is_none());
    }
}

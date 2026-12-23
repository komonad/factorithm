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

/// An adjacent producer already feeds the meter. Its lane passes straight
/// through, leaving exactly one entry face for the other producer.
pub(crate) fn dock(b: &Board, size: P, links: &mut [Link]) {
    let Some(survey) = Survey::read(b, size, links) else {
        return;
    };
    let mut changes = Vec::new();
    for (&p, ids) in &survey.incoming {
        let &[a, z] = ids.as_slice() else { continue };
        let Some(meter) = b.get(p) else { continue };
        let d = meter.d;
        if !meter.name.ends_with("transport-belt")
            || !b
                .get(p.step(d, 1))
                .is_some_and(|e| e.name == LOAD && e.attrs["type"] == "input")
            || links[a].item != links[z].item
            || links[a].item.contains('|')
            || links[a].to.d != (links[z].to.d ^ 2)
            || links[a].to.d % 2 == d % 2
            || [a, z]
                .iter()
                .any(|&i| links[i].rate * 2. > data().belt_rate(&links[i].item) + EPS)
        {
            continue;
        }
        for (i, j) in [(a, z), (z, a)] {
            let direct = &links[i];
            if direct.from.next() != p || direct.from.d != d {
                continue;
            }
            let Some(Supply::Single(lane)) = survey.discharge(direct, true) else {
                continue;
            };
            let side = (d + if lane == Lane::Right { 1 } else { 3 }) % 4;
            let other = Pin::new(p, side);
            let entry = other.before();
            let clear = if links[j].from.next() == p {
                links[j].from.d == side
            } else {
                survey.free(entry)
                    && !links.iter().enumerate().any(|(k, l)| {
                        k != i && k != j && (l.from.next() == entry || l.to.before() == entry)
                    })
            };
            if clear && !survey.protected.contains(&p) {
                changes.push((i, Pin::new(p, d), j, other));
            }
        }
    }
    for (i, first, j, second) in changes {
        links[i].to = first;
        links[j].to = second;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_adjacent_meter_keeps_the_open_lane_for_the_other_source() {
        for hand in [N, S] {
            let mut b = Board::default();
            for x in 5..=11 {
                b.belt(P(x, 5), E).unwrap();
                b.tag(P(x, 5), "iron-plate");
            }
            b.port(P(12, 5), "iron-plate", true).unwrap();
            b.add(STACK, P(6, 5).step(hand, 1), hand, json!({}))
                .unwrap();
            b.belt(P(10, 5).step(hand, -1), hand).unwrap();
            let mut links = [(P(1, 1), N), (P(10, 5), S)].map(|(p, d)| Link {
                from: Pin::new(p, E),
                to: Pin::new(P(11, 5), d),
                item: "iron-plate".into(),
                rate: 4.,
            });
            let old = links.clone();
            dock(&b, P(13, 11), &mut links);
            assert_eq!(links[1].to.d, E);
            assert_eq!(links[0].to.d, hand ^ 2);
            b.add(STACK, P(7, 5).step(hand, -1), hand ^ 2, json!({}))
                .unwrap();
            let mut refused = old;
            dock(&b, P(13, 11), &mut refused);
            assert_eq!(refused[1].to.d, S);
        }
    }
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

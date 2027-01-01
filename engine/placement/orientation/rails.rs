//! Choose the intake end before positioning the junctions. The two lateral
//! feeds of a mixed pickup rail move together, keeping each material on
//! the same physical side of the rail.

use crate::board::{BeltTier, Pin, P};
use crate::cell::Cell;
use crate::placement::{topology::Origin, Answer, Graph, Sources, Topology};
use crate::synthesis::Endpoint;
use std::collections::{BTreeMap, BTreeSet};

type Anchors = BTreeMap<Endpoint, Vec<(P, f64)>>;

/// A paired side load changes ends as a single contact. The material
/// entering from each side stays on that side of the physical line.
pub(crate) fn exchange(c: &Cell) -> Option<Cell> {
    let mut groups = BTreeMap::<P, Vec<usize>>::new();
    for (i, v) in c.inputs.iter().enumerate() {
        groups.entry(v.pin.p).or_default().push(i);
    }
    let mut other = c.clone();
    let mut changed = false;
    for ports in groups.into_values().filter(|v| v.len() == 2) {
        let Some(rail) = Rail::trace(&other, ports) else {
            continue;
        };
        let end = rail.line.last()?.step(rail.direction, 2);
        let targets = &[(end, 1.)];
        // A lateral approach may need a landing beyond the last hand.
        let d = P::default().step(rail.direction, 1);
        other.origin = other.origin + P(d.0.min(0), d.1.min(0));
        other.size = other.size + P(d.0.abs(), d.1.abs());
        let turn = rail.turn(&mut other, &[targets, targets], P::default(), |_| true);
        let (lo, hi) = other.board.bounds();
        other.origin = lo;
        other.size = hi - lo;
        changed |= turn;
    }
    changed.then_some(other)
}

fn anchors(layout: &Topology<'_>, offsets: &[P], size: P, supplies: &Sources) -> Anchors {
    let g = layout.g;
    let mut targets = Anchors::new();
    for path in &layout.paths {
        let points = targets.entry(path.end).or_default();
        match path.start {
            Origin::Local(e) => {
                points.push((g.source(e).pin.next() + offsets[e.owner], path.weight));
            }
            Origin::External(e) => {
                let name = &g.sink(e).name;
                let mut sources = supplies.pins(name, size);
                sources.extend(g.supply.iter().filter_map(|&src| {
                    let f = g.source(src);
                    (f.name == *name).then(|| f.pin.next() + offsets[src.owner])
                }));
                if sources.is_empty() {
                    points.push((
                        P(0, offsets[path.end.owner].1 + g.sink(path.end).pin.p.1),
                        path.weight,
                    ));
                } else {
                    let share = path.weight / sources.len() as f64;
                    points.extend(sources.into_iter().map(|p| (p, share)));
                }
            }
        }
    }
    targets
}

struct Rail {
    line: Vec<P>,
    direction: u8,
    ports: Vec<usize>,
    first_hand: usize,
}

impl Rail {
    fn trace(c: &Cell, ports: Vec<usize>) -> Option<Self> {
        let b = &c.board;
        let first = c.inputs[ports[0]].pin;
        let mut p = first.p;
        let e = b.get(p)?;
        let d = e.d;
        let tier = BeltTier::by_name(&e.name)?;
        let valid = match &ports[..] {
            [_] => first.d == d,
            [_, second] => first.d % 2 != d % 2 && first.d ^ 2 == c.inputs[*second].pin.d,
            _ => false,
        };
        if !valid
            || ports.iter().any(|&i| {
                c.inputs[i].pin.arrivals != 0 || ports.len() > 1 && c.inputs[i].name.contains('|')
            })
        {
            return None;
        }
        let mut line = Vec::new();
        while let Some(e) = b.get(p) {
            if e.name != tier.ground && e.name != tier.underground {
                break;
            }
            if e.d != d
                || e.attrs.get("control_behavior").is_some()
                || b.reserved.contains(&p)
                || e.cargo.iter().any(|k| {
                    !ports.iter().any(|&i| {
                        c.inputs[i].name == *k || c.inputs[i].name.split('|').any(|part| part == k)
                    })
                })
                || (0..4).any(|side| side != d && b.feeds_belt(p.step(side, -1), side))
            {
                return None;
            }
            line.push(p);
            if e.name == tier.underground && e.attrs["type"] == "input" {
                let span = b
                    .tunnels
                    .iter()
                    .find(|t| t.layer != 3 && t.a == p && t.d == d)?;
                if span.b == p || span.b != p.step(d, span.b.distance(p)) {
                    return None;
                }
                p = span.b;
            } else {
                p = p.step(d, 1);
            }
        }
        if line.len() < 2
            || b.get(p).is_some()
            || b.feeds_belt(first.p.step(d, -1), d)
            || c.outputs.iter().any(|out| line.contains(&out.pin.p))
            || c.inputs
                .iter()
                .any(|v| v.pin.p != first.p && line.contains(&v.pin.p))
            || b.tails
                .iter()
                .any(|t| line.contains(&t.drop) || t.channel().any(|p| line.contains(&p)))
            || b.wires.iter().any(|&[a, _, z, _]| {
                [a, z]
                    .iter()
                    .any(|&id| line.contains(&b.entities[id - 1].pos))
            })
        {
            return None;
        }
        let mut first_hand = line.len();
        for e in &b.entities {
            if e.name == "recycler" && line.contains(&e.recycler_drop()) {
                return None;
            }
            if let Some(s) = e.stroke() {
                if line.contains(&s.drop.tile) {
                    return None;
                }
                if let Some(ix) = line.iter().position(|&p| p == s.pickup.tile) {
                    if e.d % 2 == d % 2 {
                        return None;
                    }
                    first_hand = first_hand.min(ix);
                }
            }
        }
        (first_hand < line.len()).then_some(Self {
            line,
            direction: d,
            ports,
            first_hand,
        })
    }

    fn turn(
        &self,
        c: &mut Cell,
        targets: &[&[(P, f64)]],
        offset: P,
        clear: impl Fn(P) -> bool,
    ) -> bool {
        let d = self.direction;
        let old = self.line[0];
        let last = *self.line.last().unwrap();
        let mixed = self.ports.len() == 2;
        let b = &mut c.board;
        let travel = |p: P| {
            self.ports
                .iter()
                .enumerate()
                .map(|(j, &i)| {
                    let dir = c.inputs[i].pin.d;
                    let pin = Pin::new(p, if mixed || p == old { dir } else { dir ^ 2 });
                    targets[j]
                        .iter()
                        .map(|&(q, w)| w * f64::from(q.distance(pin.before() + offset)))
                        .sum::<f64>()
                })
                .sum::<f64>()
        };
        let price = travel(old);
        let tip = last.step(d, 1);
        let free = |q: P| {
            b.get(q).is_none()
                && (q == tip || !b.reserved.contains(&q))
                && clear(q + offset)
                && !c
                    .inputs
                    .iter()
                    .enumerate()
                    .any(|(i, f)| !self.ports.contains(&i) && f.pin.before() == q)
                && !c.outputs.iter().any(|f| f.pin.next() == q)
        };
        let mut extension = Vec::new();
        // A side-loaded pair needs an exposed belt and one approach on
        // each side. A neighbouring rail may end at the same pickup.
        let mut end = last;
        if mixed {
            loop {
                if b.get(end)
                    .is_none_or(|e| e.name.ends_with("transport-belt"))
                    && self
                        .ports
                        .iter()
                        .all(|&i| free(end.step(c.inputs[i].pin.d, -1)))
                {
                    break;
                }
                end = end.step(d, 1);
                if !free(end) || !(end - c.origin).inside(c.size) {
                    return false;
                }
                extension.push(end);
            }
        } else if !free(tip) {
            return false;
        }
        if travel(end) + extension.len() as f64 >= price {
            return false;
        }
        let mut trim = BTreeSet::new();
        for &p in self.line.iter().take(self.first_hand) {
            if !b.get(p).unwrap().name.ends_with("transport-belt") {
                break;
            }
            trim.insert(p);
        }
        let tail = self.line[trim.len()].step(d, -1);
        if !trim.contains(&tail) && (!free(tail) || b.reserved.contains(&tail)) {
            return false;
        }
        let template = b.get(old).unwrap().clone();
        if !extension.is_empty() && !template.name.ends_with("transport-belt") {
            return false;
        }
        crate::fabric::lanes::terminal::turn_line(b, &self.line);
        b.reserved.remove(&tip);
        b.remove_unwired(&trim);
        b.reserved.insert(tail);
        for p in extension {
            let mut e = template.clone();
            e.pos = p;
            e.d = d ^ 2;
            b.insert(e).expect("supply extension has a clear interval");
        }
        for &i in &self.ports {
            let pin = &mut c.inputs[i].pin;
            pin.p = end;
            if !mixed {
                pin.d ^= 2;
            }
        }
        true
    }
}

/// A continuing two-lane belt has one axial connection at its receiving
/// row. Both lanes travel through the same tunnel, so all mouths turn together.
pub(crate) fn retarget(
    c: &mut Cell,
    port: usize,
    source: P,
    offset: P,
    clear: impl Fn(P) -> bool,
) -> bool {
    let Some(rail) = Rail::trace(c, vec![port]) else {
        return false;
    };
    if c.inputs
        .iter()
        .filter(|v| v.pin.p == c.inputs[port].pin.p)
        .count()
        != 1
    {
        return false;
    }
    rail.turn(c, &[&[(source, 1.)]], offset, clear)
}

pub(in crate::placement) fn assign(
    g: &mut Graph,
    offsets: &[P],
    size: P,
    supplies: &Sources,
) -> Answer<()> {
    let layout = Topology::new(g)?;
    let targets = anchors(&layout, offsets, size, supplies);
    let mut blocked = BTreeMap::<P, usize>::new();
    for &i in &layout.shelves {
        let c = &g.blocks[i].cell;
        for &p in c.board.occ.keys().chain(c.board.reserved.iter()) {
            blocked.insert(p + offsets[i], i);
        }
        for p in c
            .inputs
            .iter()
            .map(|v| v.pin.before())
            .chain(c.outputs.iter().map(|v| v.pin.next()))
        {
            blocked.insert(p + offsets[i], i);
        }
    }
    for i in layout.shelves {
        let c = &mut g.blocks[i].cell;
        let mut groups = BTreeMap::<P, Vec<usize>>::new();
        for (j, f) in c.inputs.iter().enumerate() {
            groups.entry(f.pin.p).or_default().push(j);
        }
        // Place the axial approach first; the lateral pair can slide
        // its landing beyond the approach of an adjacent axial rail.
        let mut groups = groups.into_values().collect::<Vec<_>>();
        groups.sort_by_key(Vec::len);
        for ports in groups {
            let Some(rail) = Rail::trace(c, ports) else {
                continue;
            };
            let anchors = rail
                .ports
                .iter()
                .map(|&port| targets.get(&Endpoint { owner: i, port }).map(Vec::as_slice))
                .collect::<Option<Vec<_>>>();
            let Some(anchors) = anchors else {
                continue;
            };
            let clear = |p: P| {
                p.inside(size)
                    && p.0 > 0
                    && p.0 < size.0 - 1
                    && blocked.get(&p).is_none_or(|&a| a == i)
            };
            if rail.turn(c, &anchors, offsets[i], clear) {
                for &j in &rail.ports {
                    blocked.insert(c.inputs[j].pin.before() + offsets[i], i);
                }
                for &p in c.board.occ.keys().chain(c.board.reserved.iter()) {
                    blocked.insert(p + offsets[i], i);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, E, N, S, W};
    use crate::synthesis::Block;
    use serde_json::json;

    fn example() -> Answer<Graph> {
        let mut block = Block::new("node", 0);
        let b = &mut block.cell.board;
        for x in 0..=9 {
            for item in ["iron-plate", "copper-plate"] {
                if b.get(P(x, 0)).is_none() {
                    b.belt(P(x, 0), E)?;
                }
                b.tag(P(x, 0), item);
            }
        }
        for x in [2, 8] {
            b.add(BULK, P(x, 1), N, json!({}))?;
        }
        b.reserved.insert(P(10, 0));
        block.inlet("iron-plate", 4., Pin::new(P(0, 0), S), false);
        block.inlet("copper-plate", 6., Pin::new(P(0, 0), N), false);
        Ok(Graph {
            blocks: vec![block.finish()?],
            external: vec![
                Endpoint { owner: 0, port: 0 },
                Endpoint { owner: 0, port: 1 },
            ],
            ..Graph::default()
        })
    }

    fn run(g: &mut Graph, x: i32) -> Answer<()> {
        let mut r = Sources::default();
        for item in ["iron-plate", "copper-plate"] {
            r.ports.insert(item.into(), vec![Pin::new(P(x - 20, 1), N)]);
        }
        assign(g, &[P(4, 3)], P(20, 8), &r)
    }

    #[test]
    fn an_axial_mixed_receiving_row_can_start_at_a_buried_mouth() -> Answer<()> {
        let mut block = Block::new("row", 0);
        let b = &mut block.cell.board;
        b.belt(P(0, 0), E)?;
        b.belt(P(1, 0), E)?;
        b.underground(P(2, 0), P(8, 0), E, 1)?;
        for x in [0, 1, 2, 8] {
            b.tag(P(x, 0), "iron-plate");
            b.tag(P(x, 0), "copper-plate");
        }
        b.add(BULK, P(1, 1), N, json!({}))?;
        b.add(BULK, P(8, 1), N, json!({}))?;
        b.reserved.insert(P(9, 0));
        block.inlet("copper-plate|iron-plate", 5., Pin::new(P(0, 0), E), true);
        let mut row = block.finish()?.cell;
        let far = P(17, 3);
        assert!(!retarget(&mut row, 0, far, P(3, 3), |p| p != P(12, 3)));
        assert!(retarget(&mut row, 0, far, P(3, 3), |_| true));
        assert_eq!(row.inputs[0].pin, Pin::new(P(8, 0), W));
        assert_eq!(row.board.tunnels[0].a, P(8, 0));
        assert_eq!(row.board.tunnels[0].b, P(2, 0));
        assert_eq!(row.board.get(P(8, 0)).unwrap().attrs["type"], "input");
        assert_eq!(row.board.get(P(1, 0)).unwrap().cargo.len(), 2);
        Ok(())
    }

    #[test]
    fn two_lane_inlets_follow_the_upstream_bank_together() -> Answer<()> {
        let mut g = example()?;
        run(&mut g, 1)?;
        assert_eq!(g.sink(g.external[0]).pin.p, P(0, 0));
        run(&mut g, 18)?;
        let c = &g.blocks[0].cell;
        assert_eq!(c.inputs[0].pin, Pin::new(P(9, 0), S));
        assert_eq!(c.inputs[1].pin, Pin::new(P(9, 0), N));
        for x in 2..=9 {
            assert_eq!(c.board.get(P(x, 0)).unwrap().d, W);
        }
        assert!(c.board.reserved.contains(&P(1, 0)));
        assert!(c.board.get(P(0, 0)).is_none());
        assert!(!c.board.reserved.contains(&P(10, 0)));
        Ok(())
    }

    #[test]
    fn a_shared_line_cannot_move_only_one_side_or_an_observed_tile() -> Answer<()> {
        for mode in 0..3 {
            let mut g = example()?;
            let b = &mut g.blocks[0].cell.board;
            match mode {
                0 => {
                    b.add("steel-chest", P(9, 1), N, json!({}))?;
                }
                1 => b.wire(b.occ[&P(1, 0)], b.occ[&P(2, 0)], 1),
                _ => {
                    b.add(BULK, P(3, 1), S, json!({}))?;
                }
            }
            run(&mut g, 18)?;
            assert_eq!(g.sink(g.external[0]).pin.p, P(0, 0));
            assert_eq!(g.sink(g.external[1]).pin.p, P(0, 0));
            assert_eq!(g.blocks[0].cell.board.get(P(5, 0)).unwrap().d, E);
        }
        Ok(())
    }
}

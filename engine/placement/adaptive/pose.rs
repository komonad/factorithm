//! A pose is local to a production block. The ingress and egress banks remain fixed.
use crate::board::P;
use crate::plan::Answer;
use crate::synthesis::{Block, Graph};

pub(in crate::placement) fn turnable(b: &Block) -> bool {
    let c = &b.cell;
    if !c.board.wires.is_empty() || !c.board.ports.is_empty() {return false}
    if b.kind == "recycle" {
        return c.outputs.is_empty() && !c.inputs.is_empty()
            && c.board.entities.iter().any(|e| e.name == "recycler");
    }
    if b.kind=="node" {
        return c.board.entities.iter().any(|e|e.attrs["tags"]["factorithm_node"].is_string())
            && c.board.entities.iter().all(|e|!matches!(e.name.as_str(),"solar-panel"|"accumulator"|"heat-exchanger"|"boiler"|"steam-engine"|"steam-turbine"))
    }
    matches!(b.kind, "row" | "coupled" | "transfer" | "fluid" | "plane" | "assembly" | "press")
        && !c.services.is_empty()
}

pub(in crate::placement) fn quarter_turn(b: &mut Block) -> Answer<()> {
    let c = &mut b.cell;
    for center in c.services.iter_mut().flat_map(|s| &mut s.centers) {
        // Service indices use machine anchors. Even footprints have their anchor
        // on a grid line and cannot use the half-integer belt tile transform.
        let e = c
            .board
            .get(*center)
            .filter(|e| e.pos == *center)
            .ok_or("单元内机器中心与实体不一致")?;
        *center = P(-center.1 - e.size.1 % 2, center.0);
    }
    for flow in c.inputs.iter_mut().chain(&mut c.outputs) {
        flow.pin = flow.pin.rotate_cw();
    }
    c.board.rotate_cw();
    let (lo, hi) = c.board.bounds();
    c.origin = lo;
    c.size = hi - lo;
    b.quarter_turns = (b.quarter_turns + 1) % 4;
    Ok(())
}

pub(in crate::placement) fn apply(graph: &mut Graph, rotations: &[(usize, u8)]) -> Answer<()> {
    for &(id, turns) in rotations {
        let b = graph
            .blocks
            .get_mut(id)
            .filter(|b| turnable(b) && b.quarter_turns == 0 && (1..=3).contains(&turns))
            .ok_or("单元方向与当前生产图不相容")?;
        for _ in 0..turns {
            quarter_turn(b)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Flow, Pin, E, S};
    use crate::cell::Service;
    use serde_json::json;

    #[test]
    fn closed_recycling_pairs_turn_with_their_pickup_and_inlet() -> Answer<()> {
        use crate::board::N;
        let mut block = Block::new("recycle", 0);
        let b = &mut block.cell.board;
        b.add("recycler", P(0, 0), S, json!({}))?;
        b.add("recycler", P(0, 4), N, json!({}))?;
        b.add("bulk-inserter", P(-1, -3), N, json!({}))?;
        b.belt(P(-1, -4), E)?;
        block.inlet("landfill", 1., Pin::new(P(-1, -4), E), false);
        let mut block = block.finish()?;
        assert!(turnable(&block));
        for i in 1..=4 {
            quarter_turn(&mut block)?;
            let b = &block.cell.board;
            for (a, z) in [(0, 1), (1, 0)] {
                assert_eq!(b.occ[&b.entities[a].recycler_drop()], z);
            }
            let hand = b.entities[2].stroke().unwrap();
            assert_eq!(hand.pickup.tile, block.cell.inputs[0].pin.p);
            assert_eq!(b.occ[&hand.drop.tile], 0);
            let size = b.entities[0].size;
            assert_eq!(size.0 > size.1, i % 2 == 1);
        }
        Ok(())
    }

    #[test]
    fn full_turn_preserves_odd_and_even_machine_anchors_and_lane_masks() -> Answer<()> {
        let mut b = Block::new("row", 0);
        let c = &mut b.cell;
        for (i, (name, p)) in [
            ("assembling-machine-2", P(2, 2)),
            ("electromagnetic-plant", P(8, 3)),
        ]
        .into_iter()
        .enumerate()
        {
            c.board.add(name, p, E, json!({}))?;
            c.services.push(Service {
                step: i,
                centers: vec![p],
                required: 1.,
            });
        }
        c.board.belt(P(0, 0), E)?;
        c.board.belt(P(10, 1), E)?;
        let mut f = Flow::new("iron-plate", 5., P(0, 0), E);
        f.pin.arrivals = 0b1001;
        c.inputs.push(f);
        c.outputs
            .push(Flow::new("electronic-circuit", 3., P(10, 1), E));
        c.board.reserved.insert(P(10, 0));
        let mut b = b.finish()?;
        let before = b.cell.clone();
        for n in 1..=4 {
            quarter_turn(&mut b)?;
            let c = &b.cell;
            if n == 1 {
                assert_eq!(c.size, P(before.size.1, before.size.0));
                assert_eq!(c.inputs[0].pin.d, S);
                assert_eq!(c.inputs[0].pin.arrivals, 0b0011);
                assert_eq!(c.services[0].centers, [P(-3, 2)]);
                assert_eq!(c.services[1].centers, [P(-3, 8)]);
            }
            for s in &c.services {
                for &p in &s.centers {
                    assert_eq!(c.board.get(p).unwrap().pos, p);
                }
            }
            for pin in c.inputs.iter().chain(&c.outputs).map(|f| f.pin) {
                assert_eq!(c.board.get(pin.p).unwrap().d, pin.d);
            }
        }
        assert_eq!(b.quarter_turns, 0);
        assert_eq!(b.cell.board.occ, before.board.occ);
        assert_eq!(b.cell.board.reserved, before.board.reserved);
        assert_eq!(b.cell.origin, before.origin);
        assert_eq!(b.cell.inputs[0].pin.arrivals, 0b1001);
        assert_eq!(b.cell.outputs[0].pin.p, Pin::new(P(10, 1), E).p);
        Ok(())
    }
}

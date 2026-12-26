//! A pose is local to a production block. The ingress and egress banks remain fixed.
use crate::board::P;
use crate::plan::Answer;
use crate::synthesis::{Block, Graph};

pub(in crate::placement) fn turnable(b: &Block) -> bool {
    let c = &b.cell;
    matches!(b.kind, "row" | "coupled" | "transfer")
        && !c.services.is_empty()
        && c.board.wires.is_empty()
        && c.board.ports.is_empty()
        && c.board.pipes.is_empty()
        && c.board.terminals.is_empty()
        && c.board.faces.is_empty()
        && c.board.openings.is_empty()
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

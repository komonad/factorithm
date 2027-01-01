//! A complete bank with boundary-facing ports can sit against the interface.
//! No aisle is needed when every pin can be extended on its own row.
use super::*;
use crate::board::{Pin, E};
use std::collections::BTreeMap;

pub(crate) fn fit(g: &Graph, plan: &Plan, clearance: i32) -> Option<Placement> {
    let mut banks = g
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, u)| u.kind != "goal");
    let (i, unit) = banks.next()?;
    let cell = &unit.cell;
    if banks.next().is_some()
        || !g.supply.is_empty()
        || g.external.is_empty() && g.edges.is_empty() && g.blocks.len() == 1
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
    {
        return None;
    }
    let (lo, hi) = cell.board.bounds();
    let mut offsets = vec![P(0, 0); g.blocks.len()];
    let base = P(1 + clearance - lo.0, -cell.origin.1);
    let mut b = Board::default();
    b.append(&cell.board, base).ok()?;
    offsets[i] = base;
    let mut used = BTreeSet::new();
    let paired = super::lanes::Pair::find(g, plan, &offsets);
    for &ep in &g.external {
        let flow = g.sink(ep);
        let (item, pin, rate) = if let Some(pair) = paired.get(&ep) {
            if ep == pair.right {
                continue;
            }
            (&pair.item, pair.pin, pair.rate)
        } else {
            (&flow.name, flow.pin.shift(base), flow.rate)
        };
        if ep.owner != i
            || pin.d != E
            || rate > plan.belts.input.rate(data(), item) + crate::plan::EPS
        {
            return None;
        }
        let at = pin.p;
        let port = P(0, at.1);
        if !used.insert(port) || b.reserved.contains(&port) {
            return None;
        }
        b.port(port, item, false).ok()?;
        b.feeder_load
            .insert(port, rate * 240. / data().belt_rate(item));
        for x in 1..at.0 {
            let pos = P(x, at.1);
            if b.reserved.contains(&pos) {
                return None;
            }
            b.belt(pos, E).ok()?;
            for k in item.split('|') {
                b.tag(pos, k);
            }
        }
    }
    let mut span = hi.0 + base.0;
    for &(a, z) in &g.edges {
        let m = &g.blocks[z.owner];
        if a.owner != i || m.kind != "goal" || m.cell.inputs.len() != 1 || g.sink(z).pin.d != E {
            return None;
        }
        let pin = g.source(a).pin.shift(base);
        if pin.d != E || pin.next().0 > span {
            return None;
        }
        let goal = Pin::new(P(span, pin.p.1), E);
        for x in pin.p.0 + 1..span {
            let p = P(x, pin.p.1);
            if b.reserved.contains(&p) {
                return None;
            }
            b.belt(p, E).ok()?;
            b.tag(p, &g.source(a).name);
        }
        let shift = goal.p - g.sink(z).pin.p;
        b.append(&m.cell.board, shift).ok()?;
        offsets[z.owner] = shift;
    }
    span = span.max(b.bounds().1 .0 - 1);
    let mut drains = BTreeMap::new();
    for (j, block) in g
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, v)| v.kind == "goal" && v.cell.inputs.is_empty())
    {
        let &[(p, ref k, true)] = block.cell.board.ports.as_slice() else {
            return None;
        };
        drains.insert(k, (j, p));
    }
    for (out, rates) in [(true, &plan.outputs_s), (false, &plan.inputs_s)] {
        for k in rates.keys().filter(|k| data().is_fluid(k)) {
            let x = if out { span } else { 0 };
            let pos = b
                .terminals
                .get(k)?
                .iter()
                .copied()
                .map(|p| P(x, p.1))
                .filter(|p| !used.contains(p) && !b.reserved.contains(p))
                .min()?;
            used.insert(pos);
            if out {
                let &(j, p) = drains.get(k)?;
                offsets[j] = pos - p;
            }
            b.port(pos, k, out).ok()?;
        }
    }
    let size = P(span + 1, cell.size.1);
    if b.occ
        .keys()
        .any(|&p| !p.inside(size) || b.reserved.contains(&p))
        || size.area() as i64 > crate::fabric::GRID_TILES
    {
        return None;
    }
    Some(Placement {
        b,
        size,
        offsets,
        links: Vec::new(),
        rebalanced: false,
    })
}

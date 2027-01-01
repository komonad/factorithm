//! The last row of a folded array can be shorter than the first.
//! Place independently supplied processors there before sizing the
//! production rectangle. Keep their original material and pin identities.
use super::*;
use crate::placement::Sources;
use crate::synthesis::{Block, Endpoint, Graph};

pub(super) struct Fixed {
    blocks: Vec<Block>,
    offsets: Vec<P>,
    source: Vec<Endpoint>,
    sink: Vec<Endpoint>,
}

impl Fixed {
    pub fn install(
        self,
        b: &mut Board,
        graph: &mut Graph,
        pins: &mut Vec<P>,
        shift: P,
    ) -> Answer<()> {
        for (block, offset) in self.blocks.into_iter().zip(self.offsets) {
            b.append(&block.cell.board, offset + shift)?;
            pins.push(offset + shift);
            graph.blocks.push(block);
        }
        graph.supply.extend(self.source);
        graph.external.extend(self.sink);
        Ok(())
    }
}

/// Keep at least one clear approach tile around each service rectangle.
/// A bottom-left corner can be induced by a wall or by two other cells.
fn pack(blocks: &[Block], plant: &Plant<'_>, trial: usize, corner: P, size: P) -> Option<Vec<P>> {
    let mut order = (0..blocks.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| std::cmp::Reverse(blocks[i].cell.size.area()));
    let mut best = None;
    for gap in [3, 2, 1] {
        for flip in 0..4 {
            let mut placed = Vec::<(P, P)>::new();
            let mut offsets = vec![P::default(); blocks.len()];
            let mut cost = 0;
            for &i in &order {
                let c = &blocks[i].cell;
                let mut xs = vec![gap, size.0 - gap - c.size.0];
                let mut ys = vec![gap, size.1 - gap - c.size.1];
                for &(p, z) in &placed {
                    xs.extend([p.0 - gap - c.size.0, z.0 + gap]);
                    ys.extend([p.1 - gap - c.size.1, z.1 + gap]);
                }
                let mut choice = None;
                for &x in &xs {
                    for &y in &ys {
                        let p = P(x, y);
                        let end = p + c.size;
                        if x < gap || y < gap || end.0 + gap > size.0 || end.1 + gap > size.1 {
                            continue;
                        }
                        if placed.iter().any(|&(lo, hi)| {
                            x < hi.0 + gap
                                && y < hi.1 + gap
                                && end.0 + gap > lo.0
                                && end.1 + gap > lo.1
                        }) {
                            continue;
                        }
                        let origin = corner + p - c.origin;
                        let input = c
                            .inputs
                            .iter()
                            .map(|f| {
                                plant
                                    .rack
                                    .ports
                                    .get(&f.name)
                                    .and_then(|v| {
                                        v.iter().map(|q| q.distance(f.pin.p + origin)).min()
                                    })
                                    .unwrap_or(0)
                            })
                            .sum::<i32>();
                        let output = c
                            .outputs
                            .iter()
                            .map(|f| size.0 - (origin + f.pin.p - corner).0)
                            .sum::<i32>();
                        let value = input + output;
                        let xf = if flip & 1 == 0 { x } else { size.0 - end.0 };
                        let yf = if flip & 2 == 0 { y } else { size.1 - end.1 };
                        let key = (xf + yf, xf, value);
                        if choice.is_none_or(|(s, _, _)| key < s) {
                            choice = Some((key, p, value));
                        }
                    }
                }
                let Some((_, at, delta)) = choice else {
                    break;
                };
                offsets[i] = corner + at - c.origin;
                placed.push((at, at + c.size));
                cost += delta;
            }
            if placed.len() == blocks.len() {
                let key = (3 - gap, usize::from(flip != trial % 4), cost);
                if best.as_ref().is_none_or(|(s, _)| key < *s) {
                    best = Some((key, offsets));
                }
            }
        }
    }
    best.map(|(_, v)| v)
}

pub(super) fn fit(
    plant: &Plant<'_>,
    g: &mut Graph,
    sources: &mut Sources,
    job: &Job,
    trial: usize,
) -> Option<Fixed> {
    let (corner, size) = plant.rack.vacancy?;
    if !sources.lateral || job.floor.contains_key("assignment") {
        return None;
    }
    let first = g.blocks.iter().rposition(|e| e.kind != "recovery")? + 1;
    let last = &g.blocks[first..];
    if last.is_empty()
        || g.edges
            .iter()
            .any(|(a, b)| a.owner >= first || b.owner >= first)
    {
        return None;
    }
    let offsets = pack(last, plant, trial, corner, size)?;
    let mut source = Vec::new();
    let mut sink = Vec::new();
    g.external.retain(|&e| {
        if e.owner < first {
            return true;
        }
        sink.push(e);
        false
    });
    g.supply.retain(|&e| {
        if e.owner < first {
            return true;
        }
        source.push(e);
        false
    });
    for &ep in &source {
        let f = g.source(ep);
        let shift = offsets[ep.owner - first] + P(-plant.rack.width - 1, 0);
        sources
            .ports
            .entry(f.name.clone())
            .or_default()
            .push(f.pin.shift(shift));
    }
    Some(Fixed {
        blocks: g.blocks.split_off(first),
        offsets,
        source,
        sink,
    })
}

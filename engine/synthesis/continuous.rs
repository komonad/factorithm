//! A conveyor that continues across a row boundary can make its rows a
//! single placement unit. Keep distinct production services and deliveries
//! so one outlet cannot lend capacity to an unrelated consumer.
use super::*;
use crate::board::{E, W};
use crate::plan::Job;

fn append(left: &Block, right: &Block, ports: (usize, usize), limit: i32) -> Option<Block> {
    let (outlet, inlet) = ports;
    let a = &left.cell;
    let b = &right.cell;
    let feed = &a.outputs[outlet];
    let draw = &b.inputs[inlet];
    let d = feed.pin.d;
    if !feed.name.contains('|')
        || d != draw.pin.d
        || !matches!(d, E | W)
        || !matches!(left.kind, "row" | "assembly")
        || !matches!(right.kind, "row" | "assembly")
        || a.step != b.step
        || a.services.is_empty()
        || b.services.is_empty()
        || !a.board.wires.is_empty()
        || !b.board.wires.is_empty()
        || a.board.get(feed.pin.p)?.d != d
        || b.board.get(draw.pin.p)?.d != d
    {
        return None;
    }
    let by = feed.pin.next() - draw.pin.p;
    let mut v = left.clone();
    v.kind = "assembly";
    v.banks = None;
    v.forms.clear();
    let cell = &mut v.cell;
    cell.board.append(&b.board, by).ok()?;
    if cell
        .board
        .reserved
        .iter()
        .any(|p| cell.board.occ.contains_key(p))
    {
        return None;
    }
    let (lo, hi) = cell.board.bounds();
    if hi.0 - lo.0 > limit {
        return None;
    }
    cell.outputs.remove(outlet);
    let shift = |f: &Flow| {
        let mut f = f.clone();
        f.pin = f.pin.shift(by);
        f
    };
    cell.outputs.extend(b.outputs.iter().map(shift));
    for (i, f) in b.inputs.iter().enumerate() {
        if i == inlet {
            continue;
        }
        if right.full.contains(&i) {
            v.full.insert(cell.inputs.len());
        }
        cell.inputs.push(shift(f));
    }
    for group in &b.services {
        let mut service = group.clone();
        for center in &mut service.centers {
            *center = *center + by;
        }
        cell.services.push(service);
    }
    if cell
        .inputs
        .iter()
        .any(|f| cell.board.occ.contains_key(&f.pin.before()))
        || cell
            .outputs
            .iter()
            .any(|f| cell.board.occ.contains_key(&f.pin.next()))
    {
        return None;
    }
    let segments = |b: &Block| b.details["segments"].as_u64().unwrap_or(1);
    v.details = json!({"segments":segments(left)+segments(right),"trunk":feed.name});
    v.finish().ok()
}

fn contract(g: &mut Graph, id: usize, unit: Block) {
    let (a, z) = g.edges.remove(id);
    let inputs = g.blocks[a.owner].cell.inputs.len();
    let outputs = g.blocks[a.owner].cell.outputs.len() - 1;
    let lift = |q: &mut Endpoint, input: bool| {
        if q.owner == a.owner && !input {
            q.port -= usize::from(q.port > a.port);
        } else if q.owner == z.owner {
            q.owner = a.owner;
            q.port += if input { inputs } else { outputs };
            if input && q.port > inputs + z.port {
                q.port -= 1;
            }
        }
        q.owner -= usize::from(q.owner > z.owner);
    };
    for (src, dst) in &mut g.edges {
        lift(src, false);
        lift(dst, true);
    }
    for src in &mut g.supply {
        lift(src, false);
    }
    for dst in &mut g.external {
        lift(dst, true);
    }
    g.blocks[a.owner] = unit;
    g.blocks.remove(z.owner);
}

pub(super) fn combine(g: &mut Graph, job: &Job) {
    let limit = job.max_depth.unwrap_or(i32::MAX);
    loop {
        let mut best = None;
        for (id, &(a, z)) in g.edges.iter().enumerate() {
            if a.owner == z.owner
                || !g.source(a).name.contains('|')
                || g.edges.iter().any(|&(x, y)| {
                    (x.owner, y.owner) == (z.owner, a.owner)
                        || (x.owner, y.owner) == (a.owner, z.owner) && (x, y) != (a, z)
                })
            {
                continue;
            }
            if let Some(unit) = append(
                &g.blocks[a.owner],
                &g.blocks[z.owner],
                (a.port, z.port),
                limit,
            ) {
                let span = unit.cell.size.0;
                if best.as_ref().is_none_or(|&(_, prev, _)| span < prev) {
                    best = Some((id, span, unit));
                }
            }
        }
        let Some((id, _, unit)) = best else {
            break;
        };
        contract(g, id, unit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(d: u8, rate: f64) -> Answer<Block> {
        let mut block = Block::new("row", 0);
        let start = P(0, 0);
        let first = Pin::new(start, d);
        let last = Pin::new(start.step(d, 3), d);
        for k in 0..=3 {
            let p = start.step(d, k);
            block.cell.board.belt(p, d)?;
            for name in ["copper-plate", "iron-plate"] {
                block.cell.board.tag(p, name);
            }
        }
        block.inlet("copper-plate|iron-plate", rate, first, true);
        block.outlet("copper-plate|iron-plate", rate - 1., last);
        block.cell.services.push(Service {
            step: 0,
            required: 1.,
            centers: vec![P(0, 3)],
        });
        block.finish()
    }
    #[test]
    fn serial_segments_keep_distinct_service_demands_and_lift_endpoint_ids() -> Answer<()> {
        for d in [E, W] {
            let mut g = Graph::default();
            let pin = |owner| Endpoint { owner, port: 0 };
            for rate in [2., 4., 3.] {
                g.blocks.push(segment(d, rate)?);
            }
            g.edges = vec![(pin(1), pin(2)), (pin(2), pin(0))];
            g.external.push(pin(1));
            g.supply.push(pin(0));
            combine(&mut g, &Job::parse(r#"{"per_min":{"iron-plate":1}}"#)?);
            assert_eq!(g.blocks.len(), 1);
            assert!(g.edges.is_empty());
            assert_eq!(g.blocks[0].cell.services.len(), 3);
            assert_eq!(g.sink(g.external[0]).rate, 4.);
            assert_eq!(g.source(g.supply[0]).rate, 1.);
            let inlet = g.sink(g.external[0]).pin;
            assert_eq!(inlet.p.step(d, 11), g.source(g.supply[0]).pin.p);
            assert_eq!(g.blocks[0].full, BTreeSet::from([0]));
        }
        Ok(())
    }
    #[test]
    fn a_mandatory_clearance_prevents_a_shared_seam() -> Answer<()> {
        let mut a = segment(E, 3.)?;
        let z = segment(E, 2.)?;
        assert!(append(&a, &z, (0, 0), 7).is_none());
        a.cell.board.reserved.insert(P(4, 0));
        assert!(append(&a, &z, (0, 0), 8).is_none());
        Ok(())
    }
}

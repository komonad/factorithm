//! Move complete production cells inside the same envelope as the raw
//! material inlets. The occupancy mask tracks solids, approaches and
//! candidate beacon sites separately. A buried link is not a solid cell.
mod bands;
mod contract;
mod distance;
mod refit;

pub(super) struct Pressure {
    pub hot: BTreeSet<P>,
    pub lost: Vec<P>,
}
use super::super::rack::Rack;
use super::*;
use crate::placement::Placement;
use crate::synthesis::Graph;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone, Copy)]
struct Slot {
    solid: i32,
    clear: i32,
    pad: i32,
    fringe: i32,
    liquid: [usize; 4],
}

struct Shape {
    solid: Vec<P>,
    clear: Vec<P>,
    halo: Vec<P>,
    edge: Vec<P>,
    sockets: Vec<(P, u8, usize)>,
    lo: P,
    hi: P,
}

fn frame(points: &[P]) -> (P, P) {
    let mut lo = P(i32::MAX, i32::MAX);
    let mut hi = P(i32::MIN, i32::MIN);
    for &p in points {
        lo.0 = lo.0.min(p.0);
        lo.1 = lo.1.min(p.1);
        hi.0 = hi.0.max(p.0 + 1);
        hi.1 = hi.1.max(p.1 + 1);
    }
    (lo, hi)
}

impl Shape {
    fn new(board: &Board, free: impl Iterator<Item = P>, pads: impl Iterator<Item = P>) -> Self {
        let mut solid = board.occ.keys().copied().collect::<Vec<_>>();
        let (lo, hi) = frame(&solid);
        let mut clear = board.reserved.clone();
        clear.extend(free);
        clear.retain(|q| !board.occ.contains_key(q));
        let mut halo = BTreeSet::new();
        for anchor in pads {
            halo.extend(square(anchor, 3));
        }
        let mut edge = BTreeSet::new();
        for p in &solid {
            for v in p.neighbors() {
                if !board.occ.contains_key(&v) {
                    edge.insert(v);
                }
            }
        }
        // Compare opposing faces. Only the exposed end of a buried pipe
        // participates in the surface network.
        let index = |name: &str| {
            data()
                .fluids
                .keys()
                .position(|k| k == name)
                .map_or(0, |i| i + 1)
        };
        let mut sockets = Vec::new();
        for (fluid, points) in &board.pipes {
            let id = index(fluid);
            for &p in points {
                for d in [N, E, S, W] {
                    if board
                        .get(p)
                        .is_some_and(|e| e.name == "pipe-to-ground" && e.d != d)
                    {
                        continue;
                    }
                    if !board.occ.contains_key(&p.step(d, 1)) {
                        sockets.push((p, d, id));
                    }
                }
            }
        }
        if !board.openings.is_empty() {
            for machine in board.entities.iter().filter(|e| !e.recipe.is_empty()) {
                for port in machine.sockets().unwrap_or_default() {
                    let p = machine.pos + P(port.dx, port.dy);
                    if board.openings.contains_key(&p) && !board.occ.contains_key(&p) {
                        sockets.push((
                            p.step(port.direction, -1),
                            port.direction,
                            index(&port.fluid),
                        ));
                    }
                }
            }
        }
        let end = hi - P(1, 1);
        solid.sort_by_key(|&q| (q.0 - lo.0).min(end.0 - q.0) + (q.1 - lo.1).min(end.1 - q.1));
        Self {
            solid,
            lo,
            hi,
            clear: clear.into_iter().collect(),
            halo: halo.into_iter().collect(),
            edge: edge.into_iter().collect(),
            sockets,
        }
    }
    fn write(&self, grid: &mut [Slot], size: P, off: P, delta: i32) {
        let mut add = |tiles: &[P], f: fn(&mut Slot) -> &mut i32| {
            for &q in tiles {
                let p = q + off;
                if p.inside(size) {
                    *f(&mut grid[p.index(size.0)]) += delta;
                }
            }
        };
        add(&self.solid, |s| &mut s.solid);
        add(&self.clear, |s| &mut s.clear);
        add(&self.halo, |s| &mut s.pad);
        add(&self.edge, |s| &mut s.fringe);
        for &(q, d, id) in &self.sockets {
            let p = q + off;
            if p.inside(size) {
                grid[p.index(size.0)].liquid[d as usize] = if delta > 0 { id } else { 0 };
            }
        }
    }
    fn cost(&self, grid: &[Slot], size: P, off: P, strict: bool) -> Option<i32> {
        let mut border = 0;
        for &q in &self.solid {
            let s = grid[(off + q).index(size.0)];
            if s.solid != 0 || s.clear != 0 || s.pad != 0 {
                return None;
            }
            border += s.fringe;
        }
        for &q in &self.clear {
            let p = q + off;
            if !p.inside(size)
                || grid[p.index(size.0)].solid != 0
                || grid[p.index(size.0)].clear != 0
            {
                return None;
            }
        }
        for &q in &self.halo {
            let p = q + off;
            if !p.inside(size) {
                return None;
            }
            let slot = grid[p.index(size.0)];
            if slot.solid != 0 || slot.clear != 0 && strict {
                return None;
            }
        }
        for &(q, d, id) in &self.sockets {
            let neighbour = (q + off).step(d, 1);
            if !neighbour.inside(size) {
                continue;
            }
            let other = grid[neighbour.index(size.0)].liquid[(d ^ 2) as usize];
            if other != 0 && other != id {
                return None;
            }
        }
        Some(border)
    }
}

struct Net {
    origin: P,
    other: Option<usize>,
    target: P,
}
fn discharge(nets: &mut [Vec<Net>], r: &Rack, shift: P) {
    let first = nets.len() - r.drains.len();
    for (i, d) in r.drains.iter().enumerate() {
        nets[first + i].push(Net {
            origin: d.transfer.to.before(),
            other: None,
            target: d.transfer.from.next() + shift,
        });
    }
}

fn targets(g: &Graph, r: &Rack, shift: P) -> Vec<Vec<Net>> {
    let mut nets: Vec<Vec<Net>> = (0..g.blocks.len()).map(|_| vec![]).collect();
    let mut link = |a: crate::synthesis::Endpoint, z: crate::synthesis::Endpoint| {
        let src = g.source(a).pin.next();
        let dst = g.sink(z).pin.before();
        nets[a.owner].push(Net {
            origin: src,
            other: Some(z.owner),
            target: dst,
        });
        nets[z.owner].push(Net {
            origin: dst,
            other: Some(a.owner),
            target: src,
        });
    };
    for &(a, z) in &g.edges {
        link(a, z);
    }
    for &z in &g.external {
        let input = g.sink(z);
        for &a in &g.supply {
            if input.name == g.source(a).name {
                link(a, z);
            }
        }
    }
    for &z in &g.external {
        let input = g.sink(z);
        if let Some(points) = r.ports.get(&input.name) {
            for &q in points {
                nets[z.owner].push(Net {
                    origin: input.pin.before(),
                    other: None,
                    target: q + shift,
                });
            }
        }
    }
    discharge(&mut nets, r, shift);
    nets
}

pub(super) fn arrange(
    job: &Job,
    plan: &Plan,
    p: &mut Placement,
    g: &mut Graph,
    r: &Rack,
    base: &Board,
    shift: P,
    by: P,
    size: P,
    trial: usize,
    pressure: Option<&Pressure>,
) -> Answer<Option<(Board, P)>> {
    let spatial = job.floor.get("spatial_inputs").is_some_and(|v| v == true);
    let mut owners = BTreeMap::new();
    let mut offsets = p.offsets.iter().map(|&q| q + by).collect::<Vec<_>>();
    let mut population = 0;
    let pads = crate::towers::coverage(job, plan, trial, g, p).pads;
    let mut shapes = Vec::new();
    for (i, block) in g.blocks.iter().enumerate() {
        let c = &block.cell;
        if c.board.occ.is_empty() {
            return Ok(None);
        }
        population += c.board.entities.len();
        let initial = p.offsets[i];
        for &q in c.board.occ.keys() {
            if owners.insert(q + initial, i).is_some() {
                return Ok(None);
            }
        }
        let anchors = pads.iter().map(|&a| a - initial).filter(|&a| {
            c.board.entities.iter().any(|e| {
                e.production_site()
                    && e.tiles().any(|tile| {
                        let delta = tile - a;
                        delta.0.abs().max(delta.1.abs()) <= 4
                    })
            })
        });
        let sink = i
            .checked_sub(g.blocks.len() - r.drains.len())
            .and_then(|j| r.drains.get(j));
        let free = c
            .inputs
            .iter()
            .map(|f| f.pin.before())
            .chain(c.outputs.iter().map(|f| f.pin.next()))
            .chain(sink.into_iter().flat_map(|s| {
                [
                    s.transfer.to.before(),
                    s.transfer.to.p.step(s.transfer.to.d, -2),
                ]
            }))
            .chain(
                c.board
                    .faces
                    .iter()
                    .filter(|_| spatial)
                    .map(|&(p, v, _)| p.step(v, 1)),
            )
            .chain(
                c.board
                    .terminals
                    .values()
                    .filter(|_| spatial)
                    .flatten()
                    .flat_map(|p| p.neighbors()),
            );

        shapes.push(Shape::new(&c.board, free, anchors));
    }
    if population != p.b.entities.len() || owners.len() != p.b.occ.len() {
        return Ok(None);
    }
    let ends = p
        .links
        .iter()
        .map(|l| Some((*owners.get(&l.from.p)?, *owners.get(&l.to.p)?)))
        .collect::<Option<Vec<_>>>();
    let Some(ends) = ends else {
        return Ok(None);
    };
    let mut grid = vec![Slot::default(); size.area() as usize];
    let mouths = r
        .ports
        .values()
        .flatten()
        .map(|q| q.step(E, 1) + shift)
        .chain(r.drains.iter().map(|s| s.transfer.from.next() + shift))
        .chain(
            r.transfers
                .iter()
                .flat_map(|l| [l.from.next() + shift, l.to.before() + shift]),
        );
    Shape::new(base, mouths, std::iter::empty()).write(&mut grid, size, P::default(), 1);
    for (s, &at) in shapes.iter().zip(&offsets) {
        s.write(&mut grid, size, at, 1);
    }
    let mut nets = if spatial {
        Vec::new()
    } else {
        targets(g, r, shift)
    };
    let mut order = (0..shapes.len()).collect::<Vec<_>>();
    let origin = offsets.clone();
    let mut phases = 0;
    let bound = base.bounds().1 .0;
    for round in 0..3 {
        if spatial {
            nets = distance::estimate(g, r, base, shift, &offsets)?;
        }
        let leftward = round < 2;
        order.sort_by_key(|&i| {
            let x = offsets[i].0 + shapes[i].lo.0;
            (
                if round == 0 {
                    usize::from(!matches!(g.blocks[i].kind, "recovery" | "drain"))
                } else {
                    0
                },
                if leftward { x } else { -x },
                offsets[i].1,
            )
        });
        let mut changed = false;
        for &i in &order {
            let s = &shapes[i];
            let old = offsets[i];
            let mut far = bound;
            for &j in &order {
                if i != j {
                    far = far.max(offsets[j].0 + shapes[j].hi.0 + 1);
                }
            }
            let entry = |at: P| -> i32 {
                nets[i]
                    .iter()
                    .map(|v| {
                        let goal = v.target + v.other.map_or(P::default(), |k| offsets[k]);
                        (v.origin + at).distance(goal)
                    })
                    .sum()
            };
            let price = |at: P, penalty: i32| {
                let right = far.max(at.0 + s.hi.0 + 1);
                let moved = at.distance(origin[i]);
                let near = (at.1 - origin[i].1).abs();
                let group = (s.hi.1 - s.lo.1).max(3);
                let scale = if leftward { group / 2 + 2 } else { 1 };
                let wiring = if g.blocks[i].kind == "drain" {
                    entry(at) * group
                } else if spatial {
                    entry(at) * (round + 2)
                } else {
                    entry(at)
                };
                let cost = i64::from(right) * i64::from(size.1)
                    + i64::from(scale * (at.0 + s.lo.0))
                    + i64::from(wiring + penalty * 2 + (near.min(4) + moved.min(3)) * group);
                (cost, near, moved)
            };
            s.write(&mut grid, size, old, -1);
            let mut best = (price(old, 0), old);
            let min_x = 1 - s.lo.0;
            let strict = trial % 3 != 2;
            let max_x = (old.0 + if leftward { 0 } else { 6 }).min(size.0 - 1 - s.hi.0);

            for x in min_x..=max_x {
                for y in 1 - s.lo.1..=size.1 - 1 - s.hi.1 {
                    let at = P(x, y);
                    if at == old {
                        continue;
                    }

                    let Some(border) = s.cost(&grid, size, at, strict) else {
                        continue;
                    };
                    let k = price(at, border);
                    if k < best.0 {
                        best = (k, at);
                    }
                }
            }
            offsets[i] = best.1;
            if best.1 != old {
                changed = true;
                phases += 1;
            }
            s.write(&mut grid, size, best.1, 1);
        }
        if !changed {
            break;
        }
    }
    let bands = job.floor.get("beacon_bands").is_some_and(|v| v == true);
    if bands || pressure.is_some() {
        let mut optimize = |feedback| {
            let local = distance::estimate(g, r, base, shift, &offsets)?;
            Ok::<_, String>(bands::adjust(
                job,
                g,
                &shapes,
                &local,
                base,
                &mut grid,
                size,
                &mut offsets,
                feedback,
            ))
        };
        if bands {
            phases += optimize(None)?;
        }
        if pressure.is_some() {
            phases += optimize(pressure)?;
        }
    }
    if job.floor.get("rematch").is_none_or(|v| v != false) {
        phases += distance::settle(g, r, base, shift, size, &shapes, &mut grid, &mut offsets)?;
    }
    // A compaction can move a consumer across its source. Re-evaluate
    // the actual two ends before materializing the packed cells.
    if job.floor.get("feed_ends").is_none_or(|v| v != false) {
        for (id, &(a, z)) in g.edges.iter().enumerate() {
            let row = &g.blocks[z.owner];
            let src = g.source(a);
            let dst = g.sink(z);
            if !src.name.contains('|') || row.kind != "row" {
                continue;
            }
            let Some(link) = p.links.get_mut(id) else {
                continue;
            };
            if link.from != src.pin.shift(p.offsets[a.owner])
                || link.to != dst.pin.shift(p.offsets[z.owner])
            {
                continue;
            }
            let source = src.pin.next() + offsets[a.owner];
            let target = offsets[z.owner];
            let shape = &mut shapes[z.owner];
            shape.write(&mut grid, size, target, -1);
            let free = |point: P| {
                if !point.inside(size) || point.0 == 0 || point.0 == size.0 - 1 {
                    return false;
                }
                let slot = grid[point.index(size.0)];
                slot.solid == 0 && slot.pad == 0 && slot.clear == 0
            };
            let cell = &mut g.blocks[z.owner].cell;
            if crate::placement::orientation::retarget(cell, z.port, source, target, free) {
                link.to = cell.inputs[z.port].pin.shift(p.offsets[z.owner]);
                let mut fresh = Shape::new(
                    &cell.board,
                    cell.inputs
                        .iter()
                        .map(|f| f.pin.before())
                        .chain(cell.outputs.iter().map(|f| f.pin.next())),
                    std::iter::empty(),
                );
                std::mem::swap(&mut fresh.halo, &mut shape.halo);
                *shape = fresh;
                phases += 1;
            }
            shape.write(&mut grid, size, target, 1);
        }
    }
    let mut tightened = None;
    if let Some(cut) = job
        .floor
        .get("repack_pads")
        .and_then(Value::as_i64)
        .filter(|&n| n > 0)
    {
        let choice = job
            .floor
            .get("repack_choice")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        tightened = refit::tighten(
            job, plan, trial, g,
            p,
            &ends,
            &mut shapes,
            &grid,
            size,
            &mut offsets,
            cut as i32,
            choice,
            job.floor.get("repack_span").and_then(Value::as_i64).unwrap_or(0) as i32,
        );
        phases += usize::from(tightened.is_some());
    }
    if let Some(n) = job
        .floor
        .get("pack_columns")
        .and_then(Value::as_i64)
        .filter(|&n| n > 0 && tightened.is_none())
    {
        let local = distance::estimate(g, r, base, shift, &offsets)?;
        tightened = contract::tighten(
            job,
            plan,
            trial,
            g,
            base,
            p,
            &ends,
            &shapes,
            &grid,
            size,
            &mut offsets,
            &local,
            (n - 1) as i32,
        );
        phases += usize::from(tightened.is_some());
    }
    if phases == 0 {
        return Ok(None);
    }
    let mut b = base.clone();
    for (block, &at) in g.blocks.iter().zip(&offsets) {
        crate::placement::append(&mut b, &block.cell.board, at)?;
    }
    let mut hi = b.bounds().1 + P(1, 1);
    if let Some(limit) = tightened {
        hi.0 = hi.0.max(limit.0);
        hi.1 = hi.1.max(limit.1);
    }
    for (s, &at) in shapes.iter().zip(&offsets) {
        let halo = if tightened.is_some() {
            &[][..]
        } else {
            s.halo.as_slice()
        };
        for q in halo.iter().chain(&s.clear) {
            hi.0 = hi.0.max(at.0 + q.0 + 1);
            hi.1 = hi.1.max(at.1 + q.1 + 1);
        }
    }
    // Column zero and the last column belong to the external ports.
    // A terminal approach needs its own column inside that boundary.
    for (edge, &(i, j)) in p.links.iter().zip(&ends) {
        for (q, t) in [(edge.from.next(), i), (edge.to.before(), j)] {
            let approach = q + offsets[t] - p.offsets[t];
            hi.0 = hi.0.max(approach.0 + 2);
        }
    }
    let size = P(size.0.min(hi.0), size.1.min(hi.1));
    for (l, (i, j)) in p.links.iter_mut().zip(ends) {
        l.from = l.from.shift(offsets[i] - p.offsets[i]);
        l.to = l.to.shift(offsets[j] - p.offsets[j]);
    }
    p.offsets = offsets;
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var_os("FBG_STAGE_TRACE").is_some() {
        eprintln!("shared placement shifts {phases}, size {size:?}");
    }
    Ok(Some((b, size)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn facing_liquids_are_checked_during_movement() -> Answer<()> {
        let size = P(9, 9);
        let mut grid = vec![Slot::default(); 81];
        let mut b = Board::default();
        b.pipe(P(0, 0), "water")?;
        let shape = |b: &Board| Shape::new(b, std::iter::empty(), std::iter::empty());
        let fixed = shape(&b);
        fixed.write(&mut grid, size, P(4, 4), 1);
        assert!(fixed.cost(&grid, size, P(4, 3), true).is_some());
        let mut acid = Board::default();
        acid.pipe(P(0, 0), "sulfuric-acid")?;
        for dir in [N, E, S, W] {
            let pos = P(4, 4).step(dir, 1);
            assert!(shape(&acid).cost(&grid, size, pos, true).is_none());
            let mut buried = acid.clone();
            buried.entities[0].name = "pipe-to-ground".into();
            buried.entities[0].d = dir;
            assert!(shape(&buried).cost(&grid, size, pos, true).is_some());
            buried.entities[0].d = dir ^ 2;
            assert!(shape(&buried).cost(&grid, size, pos, true).is_none());
        }
        fixed.write(&mut grid, size, P(4, 4), -1);
        assert!(shape(&acid).cost(&grid, size, P(4, 3), true).is_some());
        Ok(())
    }
}

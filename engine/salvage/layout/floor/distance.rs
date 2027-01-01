//! Estimate shared networks from current positions. Each fluid site connects
//! to the tree once even if several pipe faces are available on its row.
use super::*;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Point {
    owner: Option<usize>,
    at: P,
}
impl Point {
    fn placed(self, offsets: &[P]) -> P {
        self.at + self.owner.map_or(P::default(), |i| offsets[i])
    }
}

fn pair(nets: &mut [Vec<Net>], a: Point, b: Point) {
    if a.owner == b.owner {
        return;
    }
    for (src, dst) in [(a, b), (b, a)] {
        if let Some(i) = src.owner {
            nets[i].push(Net {
                origin: src.at,
                other: dst.owner,
                target: dst.at,
            });
        }
    }
}

fn pipe_tree(sites: &[Point], offsets: &[P], nets: &mut [Vec<Net>]) {
    let Some(first) = sites.first() else {
        return;
    };
    let distance = |i: usize, j: usize| sites[i].placed(offsets).distance(sites[j].placed(offsets));
    let mut selected = BTreeSet::new();
    let mut closest = vec![(i32::MAX, 0usize); sites.len()];
    let mut owner = first.owner;
    loop {
        selected.insert(owner);
        for (i, p) in sites.iter().enumerate().filter(|(_, p)| p.owner == owner) {
            for (j, q) in sites.iter().enumerate() {
                if p.owner != q.owner {
                    closest[j] = closest[j].min((distance(i, j), i));
                }
            }
        }
        let Some((_, i, j)) = sites
            .iter()
            .enumerate()
            .filter(|(_, p)| !selected.contains(&p.owner))
            .map(|(j, _)| (closest[j].0, closest[j].1, j))
            .min()
        else {
            break;
        };
        pair(nets, sites[i], sites[j]);
        owner = sites[j].owner;
    }
}

pub(super) fn estimate(
    g: &Graph,
    r: &Rack,
    base: &Board,
    shift: P,
    offsets: &[P],
) -> Answer<Vec<Vec<Net>>> {
    let mut nets = (0..g.blocks.len()).map(|_| vec![]).collect::<Vec<_>>();
    let pin = |i, p| Point {
        owner: Some(i),
        at: p,
    };
    for &(a, z) in &g.edges {
        pair(
            &mut nets,
            pin(a.owner, g.source(a).pin.next()),
            pin(z.owner, g.sink(z).pin.before()),
        );
    }
    let mut fluids: BTreeMap<&str, BTreeSet<Point>> = BTreeMap::new();
    let blocks = std::iter::once((None, base)).chain(
        g.blocks
            .iter()
            .enumerate()
            .map(|(i, b)| (Some(i), &b.cell.board)),
    );
    for (owner, b) in blocks {
        for (k, points) in &b.terminals {
            fluids
                .entry(k)
                .or_default()
                .extend(points.iter().map(|&at| Point { owner, at }));
        }
        for (p, dir, k) in &b.faces {
            fluids.entry(k).or_default().insert(Point {
                owner,
                at: p.step(*dir, 1),
            });
        }
        for (p, k, _) in &b.ports {
            if data().is_fluid(k) {
                fluids.entry(k).or_default().insert(Point { owner, at: *p });
            }
        }
    }
    for points in fluids.into_values() {
        pipe_tree(&points.into_iter().collect::<Vec<_>>(), offsets, &mut nets);
    }
    for k in g
        .external
        .iter()
        .map(|&e| g.sink(e).name.as_str())
        .collect::<BTreeSet<_>>()
    {
        let mut src = Vec::new();
        let mut dst = Vec::new();
        let mut sources = Vec::new();
        let mut sinks = Vec::new();
        for &a in &g.supply {
            let mut f = g.source(a).clone();
            if f.name != k {
                continue;
            }
            src.push(pin(a.owner, f.pin.next()));
            f.pin = f.pin.shift(offsets[a.owner]);
            sources.push(f);
        }
        for &z in &g.external {
            let mut f = g.sink(z).clone();
            if f.name != k {
                continue;
            }
            dst.push(pin(z.owner, f.pin.before()));
            f.pin = f.pin.shift(offsets[z.owner]);
            sinks.push(f);
        }
        if let Some(ports) = r.ports.get(k) {
            let amount = sinks.iter().map(|f| f.rate).sum::<f64>()
                - sources.iter().map(|f| f.rate).sum::<f64>();
            for &p in ports {
                let dir = r.board.get(p).ok_or("分拣点缺少输出方向")?.d;
                let f = Flow::new(k, amount / ports.len() as f64, p + shift, dir);
                src.push(Point {
                    owner: None,
                    at: f.pin.next(),
                });
                sources.push(f);
            }
        }
        for (i, j) in flow::shipment_pairs(k, &sources, &sinks)? {
            pair(&mut nets, src[i], dst[j]);
        }
    }
    discharge(&mut nets, r, shift);
    Ok(nets)
}

/// A junction occupies little space but may carry the full flow of its
/// endpoints. After packing the rows, minimize the actual incident distances
/// over all legal positions inside their envelope. Do not extend the envelope.
pub(super) fn settle(
    g: &Graph,
    r: &Rack,
    base: &Board,
    shift: P,
    size: P,
    shapes: &[Shape],
    grid: &mut [Slot],
    offsets: &mut [P],
) -> Answer<usize> {
    let mut movable = g
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(i, b)| matches!(b.kind, "join" | "fork" | "fluid").then_some(i))
        .collect::<Vec<_>>();
    if movable.is_empty() {
        return Ok(0);
    }
    let span = shapes
        .iter()
        .zip(offsets.iter())
        .fold(base.bounds().1, |p, (s, &v)| {
            let edge = v + s.hi;
            P(edge.0.max(p.0), edge.1.max(p.1))
        });
    let mut moves = 0;
    for _ in 0..3 {
        let nets = estimate(g, r, base, shift, offsets)?;
        // Several sources serving a single pin share their last trunk.
        // Charge that pin once so a long gathering tree cannot pull the
        // junction away from its downstream consumer.
        let mut contacts = vec![BTreeMap::<P, Vec<(Option<usize>, P)>>::new(); g.blocks.len()];
        for &i in &movable {
            for v in &nets[i] {
                contacts[i]
                    .entry(v.origin)
                    .or_default()
                    .push((v.other, v.target));
            }
        }
        let cost = |i: usize, p: P, positions: &[P]| {
            contacts[i]
                .iter()
                .map(|(port, peers)| {
                    let distance = peers
                        .iter()
                        .map(|&(other, target)| {
                            let dst = target + other.map_or(P::default(), |k| positions[k]);
                            (*port + p).distance(dst)
                        })
                        .sum::<i32>();
                    distance / peers.len() as i32
                })
                .sum::<i32>()
        };
        movable.sort_by_key(|&i| std::cmp::Reverse(cost(i, offsets[i], offsets)));
        let start = moves;
        for &i in &movable {
            if nets[i].len() < 2 {
                continue;
            }
            let shape = &shapes[i];
            let old = offsets[i];
            let mut best = (cost(i, old, offsets), 0, old);
            shape.write(grid, size, old, -1);
            for y in (1 - shape.lo.1)..=span.1.min(size.1 - 1) - shape.hi.1 {
                for x in (1 - shape.lo.0)..=span.0.min(size.0 - 1) - shape.hi.0 {
                    let here = P(x, y);
                    if here == old {
                        continue;
                    }
                    let travel = cost(i, here, offsets);
                    if travel >= best.0 {
                        continue;
                    }
                    let Some(edges) = shape.cost(grid, size, here, true) else {
                        continue;
                    };
                    // Preserve the full approach used by the belt solver.
                    let cell = &g.blocks[i].cell;
                    let mut approaches = cell
                        .inputs
                        .iter()
                        .map(|f| f.pin.p.step(f.pin.d, -2))
                        .chain(cell.outputs.iter().map(|f| f.pin.p.step(f.pin.d, 2)))
                        .chain(cell.board.faces.iter().map(|(p, d, _)| p.step(*d, 1)));
                    if approaches.any(|q| {
                        let p = here + q;
                        !p.inside(size) || grid[p.index(size.0)].solid != 0
                    }) {
                        continue;
                    }
                    let score = (travel + edges * 2, here.distance(old), here);
                    if score < best {
                        best = score;
                    }
                }
            }
            offsets[i] = best.2;
            moves += usize::from(best.2 != old);
            shape.write(grid, size, best.2, 1);
        }
        if moves == start {
            break;
        }
    }
    Ok(moves)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_merge_can_cross_a_row_without_displacing_production() -> Answer<()> {
        use crate::synthesis::{Block, Endpoint};
        let mut g = Graph::default();
        let size = P(82, 34);
        let mut shapes = Vec::new();
        let mut grid = vec![Slot::default(); size.area() as usize];
        let mut offsets = [P(70, 8), P(4, 28), P(10, 15), P(77, 15)];
        for (i, at) in offsets.iter().enumerate() {
            let mut block = Block::new(if i == 2 { "join" } else { "row" }, 0);
            block.cell.board.belt(P::default(), E)?;
            let pin = |dir| Pin::new(P::default(), dir);
            if i == 2 {
                block.inlet("iron-plate", 10., pin(S), false);
                block.inlet("iron-plate", 10., pin(N), false);
            } else if i == 3 {
                block.inlet("iron-plate", 20., pin(E), false);
            }
            if i < 3 {
                block.outlet("iron-plate", if i < 2 { 10. } else { 20. }, pin(E));
            }
            let tile = Shape::new(&block.cell.board, std::iter::empty(), std::iter::empty());
            tile.write(&mut grid, size, *at, 1);
            shapes.push(tile);
            g.blocks.push(block);
        }
        let edge = |owner, port| Endpoint { owner, port };
        g.edges = vec![
            (edge(0, 0), edge(2, 0)),
            (edge(1, 0), edge(2, 1)),
            (edge(2, 0), edge(3, 0)),
        ];
        let fixed = offsets;
        settle(
            &g,
            &Rack::default(),
            &Board::default(),
            P::default(),
            size,
            &shapes,
            &mut grid,
            &mut offsets,
        )?;
        assert!(offsets[2].0 >= 69);
        for i in [0, 1, 3] {
            assert_eq!(fixed[i], offsets[i]);
        }
        Ok(())
    }

    #[test]
    fn pipe_tree_uses_the_closest_socket_of_each_block() {
        let points = [(None, 0), (Some(0), 4), (Some(0), 15), (Some(1), 8)]
            .map(|(owner, x)| Point { owner, at: P(x, 5) });
        let mut nets = vec![vec![], vec![]];
        pipe_tree(&points, &[P(0, 0), P(9, 0)], &mut nets);
        assert_eq!(nets[0].len(), 2);
        assert_eq!(nets[1].len(), 1);
        assert_eq!(nets[1][0].target, P(15, 5));
        assert_eq!(nets[0][0].other, None);
    }
}

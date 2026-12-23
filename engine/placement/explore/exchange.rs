//! Rotate a solid producer and two of its fluid suppliers through one
//! another's footprints. Keep inserter positions, sockets and belt leads
//! rigid. Prices come from the last fully routed floor.
use crate::board::{Board, BEACON, P};
use crate::placement::{self, Outline, Settings, Topology};
use crate::plan::{Answer, Job, Plan};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type Moves = Vec<(usize, i32, i32)>;

#[derive(Default)]
struct Space {
    size: P,
    points: BTreeMap<usize, Vec<P>>,
    owner: BTreeMap<P, usize>,
    shared: BTreeSet<usize>,
    occupied: BTreeMap<P, i32>,
    nets: Vec<(P, P, bool)>,
}

fn tree(list: &[P]) -> Vec<(P, P)> {
    let mut points = list.iter().copied().collect::<BTreeSet<_>>();
    let Some(mut last) = points.pop_last() else {
        return vec![];
    };
    let mut arcs = Vec::new();
    let mut closest = BTreeMap::new();
    while !points.is_empty() {
        for &q in &points {
            let pair = (last.distance(q), last);
            let best = closest.entry(q).or_insert(pair);
            *best = (*best).min(pair);
        }
        let &q = points.iter().min_by_key(|&&p| (closest[&p].0, p)).unwrap();
        arcs.push((closest[&q].1, q));
        points.remove(&q);
        last = q;
    }
    arcs
}

fn span(d: P, edge: bool) -> i32 {
    d.0.abs() + if edge { 0 } else { d.1.abs() }
}

impl Space {
    fn insert(&mut self, id: usize, c: &crate::cell::Cell, off: P) {
        let shape = c
            .board
            .occ
            .keys()
            .copied()
            .chain(c.board.reserved.iter().copied())
            .chain(c.inputs.iter().map(|f| f.pin.before()))
            .chain(c.outputs.iter().map(|f| f.pin.next()))
            .map(|p| p + off)
            .collect::<BTreeSet<_>>();
        for &p in &shape {
            if let Some(other) = self.owner.insert(p, id) {
                self.shared.extend([other, id]);
            }
        }
        self.points.insert(id, shape.into_iter().collect());
    }
    fn observe(&mut self, b: &Board, placed: &placement::Placement) {
        let origin = |board: &Board| {
            board
                .entities
                .iter()
                .filter(|e| !e.recipe.is_empty())
                .map(|e| e.pos)
                .min()
        };
        let offset = P(self.size.0 - placed.size.0, 0);
        let delta = origin(&placed.b).unwrap_or_default() - origin(b).unwrap_or_default() + offset;
        for e in &b.entities {
            if e.external() {
                continue;
            }
            let price = if matches!(e.name.as_str(), BEACON | "substation" | "roboport") {
                3
            } else {
                1
            };
            for q in e.tiles() {
                let p = q + delta;
                if !self.owner.contains_key(&p) {
                    self.occupied.insert(p, price);
                }
            }
        }
        let outline = |q: P| P((q.0 + offset.0).max(0), q.1);
        let edges = placed
            .links
            .iter()
            .map(|l| (l.from.p, l.to.p))
            .chain(placed.b.terminals.values().flat_map(|points| tree(points)));
        for (a, z) in edges {
            let (a, z) = (outline(a), outline(z));
            if self.owner.get(&a) == self.owner.get(&z) {
                continue;
            }
            let edge = [a, z]
                .iter()
                .any(|p| !self.owner.contains_key(p) && (p.0 < 4 || p.0 > self.size.0 - 5));
            self.nets.push((a, z, edge));
        }
    }
    fn seat(&self, i: usize, j: usize) -> Option<(P, i32)> {
        let from = &self.points[&i];
        // Every replacement overlaps at least one tile of the vacated site.
        let deltas = from
            .iter()
            .flat_map(|&p| self.points[&j].iter().map(move |&q| q - p))
            .collect::<BTreeSet<_>>();
        let edges = self
            .nets
            .iter()
            .filter_map(|&(a, z, edge)| {
                if self.owner.get(&a) == Some(&i) {
                    Some((a - z, edge))
                } else if self.owner.get(&z) == Some(&i) {
                    Some((z - a, edge))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        deltas
            .into_iter()
            .filter_map(|d| {
                let mut displaced = 0;
                for &p in from {
                    let q = p + d;
                    if !q.inside(self.size)
                        || q.0 <= 0
                        || q.0 >= self.size.0 - 1
                        || self.owner.get(&q).is_some_and(|&k| k != i && k != j)
                    {
                        return None;
                    }
                    displaced += self.occupied.get(&q).copied().unwrap_or_default();
                }
                let wire = edges
                    .iter()
                    .map(|&(p, edge)| span(p + d, edge) - span(p, edge))
                    .sum::<i32>();
                Some((
                    25 * (wire + displaced) + d.distance(P::default()),
                    d.1,
                    d.0,
                    displaced,
                ))
            })
            .min()
            .map(|(_, y, x, cost)| (P(x, y), cost))
    }
    fn score(&self, moves: &[(usize, P, i32); 3]) -> Option<i32> {
        let mut claimed = BTreeSet::new();
        let mut price = 0;
        for &(i, delta, displaced) in moves {
            for &p in &self.points[&i] {
                if !claimed.insert(p + delta) {
                    return None;
                }
            }
            price += 5 * displaced + 2 * delta.distance(P::default());
        }
        let shifted = |p: P| {
            self.owner
                .get(&p)
                .and_then(|id| moves.iter().find(|a| a.0 == *id))
                .map_or(p, |&(_, d, _)| p + d)
        };
        let change = self
            .nets
            .iter()
            .map(|&(a, z, edge)| span(shifted(a) - shifted(z), edge) - span(a - z, edge))
            .sum::<i32>();
        let score = 50 * change + price;
        (score < 0).then_some(score)
    }
}

fn search(job: &Job, plan: &Plan, trial: usize, b: &Board) -> Answer<Option<Moves>> {
    let mut g = crate::synthesis::lower(job, plan, trial)?;
    crate::discharge::stage(&mut g, job, plan)?;
    placement::adaptive::apply(job, &mut g)?;
    let frame = Outline::prepare(job, plan, &mut g, trial)?;
    let f = Settings::new(job, plan, &g, trial)?;
    let mut topo = Topology::new(&g)?;
    topo.shelves.clone_from(&frame.order);
    let (size, offsets) = frame.positions(&topo, job, plan, &f)?;
    let mut space = Space {
        size,
        ..Space::default()
    };
    let mut consumers = vec![];
    let mut suppliers = vec![];
    for &i in &frame.order {
        let c = &g.blocks[i].cell;
        space.insert(i, c, offsets[i]);
        let [service] = c.services.as_slice() else {
            continue;
        };
        if service.centers.len() != 1 || c.board.terminals.is_empty() {
            continue;
        }
        let op = &plan.processes[service.step];
        if c.outputs.is_empty() {
            suppliers.push((i, op));
        } else {
            consumers.push((i, op));
        }
    }
    let mut cycles = Vec::new();
    for (a, consumer) in consumers {
        for &(z, middle) in &suppliers {
            if !middle
                .outputs
                .keys()
                .any(|k| consumer.inputs.contains_key(k))
            {
                continue;
            }
            for &(c, start) in &suppliers {
                if c == z
                    || [a, z, c].iter().any(|i| space.shared.contains(i))
                    || !start.outputs.keys().any(|k| middle.inputs.contains_key(k))
                {
                    continue;
                }
                cycles.push((middle.outputs.len() + start.outputs.len(), [a, z, c]));
            }
        }
    }
    if cycles.is_empty() {
        return Ok(None);
    }
    let placed = placement::mount(job, plan, &mut g, trial, &frame)?;
    space.observe(b, &placed);
    let mut seats = BTreeMap::new();
    let mut best = None;
    for (products, indices) in cycles {
        let mut moves = [(0, P::default(), 0); 3];
        for (n, &a) in indices.iter().enumerate() {
            let z = indices[(n + 1) % 3];
            let slot = *seats.entry((a, z)).or_insert_with(|| space.seat(a, z));
            let Some((delta, cost)) = slot else { break };
            moves[n] = (a, delta, cost);
        }
        if moves.iter().any(|t| t.1 == P::default()) {
            continue;
        }
        let Some(score) = space.score(&moves) else {
            continue;
        };
        let key = (products, score, indices);
        if best.as_ref().is_none_or(|(old, _)| key < *old) {
            best = Some((key, moves.map(|(i, d, _)| (i, d.0, d.1)).to_vec()));
        }
    }
    Ok(best.map(|(_, moves)| moves))
}

pub(crate) fn propose(job: &Job, plan: &Plan, board: &Board) -> Option<Moves> {
    let variant = job.floor.get("variant")?.as_u64()? as usize;
    if !job.floor.contains_key("crop")
        || ["rotations", "sequence", "transverse", "refit", "compaction"]
            .iter()
            .any(|&s| job.floor.contains_key(s))
    {
        return None;
    }
    job.inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::supply(plan, || {
                    search(job, &crate::search::design_plan(job, plan), variant, board)
                })
            })
        })
        .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_tree_is_independent_of_order_and_duplicate_taps() {
        let p = [P(0, 0), P(2, 0), P(2, 3)];
        let arcs = tree(&p);
        assert_eq!(arcs, tree(&[p[2], p[1], p[0], p[2]]));
        assert_eq!(arcs.len(), 2);
        assert_eq!(arcs.iter().map(|(a, b)| a.distance(*b)).sum::<i32>(), 5);
        assert!(tree(&[]).is_empty());
    }

    fn strip(points: &[&[i32]]) -> Space {
        let mut s = Space {
            size: P(14, 2),
            ..Space::default()
        };
        for (i, xs) in points.iter().enumerate() {
            for &x in *xs {
                let p = P(x, 0);
                s.points.entry(i).or_default().push(p);
                s.owner.insert(p, i);
            }
        }
        s
    }

    #[test]
    fn seat_respects_fixed_neighbors_and_prices_reroutable_space() {
        let mut s = strip(&[&[2, 3], &[8], &[7]]);
        s.nets.push((P(2, 0), P(1, 0), false));
        s.occupied.insert(P(9, 0), 3);
        assert_eq!(s.seat(0, 1), Some((P(6, 0), 3)));
        s.owner.insert(P(9, 0), 2);
        assert_eq!(s.seat(0, 1), None);
        let border = strip(&[&[2, 3], &[12], &[11]]);
        assert_eq!(border.seat(0, 1), None);
    }

    #[test]
    fn cycle_scores_endpoints_together_and_rejects_overlapping_claims() {
        let mut s = strip(&[&[2], &[5], &[10]]);
        s.nets.push((P(2, 0), P(10, 0), false));
        let mut moves = [(0, P(3, 0), 0), (1, P(5, 0), 0), (2, P(-8, 0), 0)];
        assert_eq!(s.score(&moves), Some(-218));
        moves[2].1 = P(-5, 0);
        assert_eq!(s.score(&moves), None);
    }
}

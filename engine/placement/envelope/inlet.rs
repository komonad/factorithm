//! A group of inbound belts is a routing problem with a movable source
//! boundary. Its load pattern translates as a unit. The receiving tangent,
//! lane assignment, first metered segment and all machine contacts stay put.
use super::*;
use crate::fabric::{self, Link};

struct Feed {
    port: usize,
    end: P,
    rate: f64,
    remove: Vec<P>,
}

fn trace(b: &Board, port: usize, fixed: &BTreeSet<P>, limit: i32) -> Option<Feed> {
    let (start, item, out) = &b.ports[port];
    if *out
        || start.0 != 0
        || item.contains('|')
        || b.get(*start)?.name != LOAD
        || fixed.contains(start)
    {
        return None;
    }
    let mut p = start.step(E, 1);
    let mut remove = Vec::new();
    let mut end = None;
    let mut seen = BTreeSet::new();
    while p.0 < limit && seen.insert(p) && !fixed.contains(&p) {
        let e = b.get(p)?;
        if !e.name.ends_with("belt")
            || e.attrs.get("control_behavior").is_some()
            || e.cargo.iter().any(|k| k != item)
        {
            break;
        }
        remove.push(p);
        if e.attrs["type"] == "input" {
            let t = b.tunnels.iter().find(|t| t.a == p && t.layer != 3)?;
            if t.b.0 >= limit || fixed.contains(&t.b) {
                break;
            }
            p = t.b;
            remove.push(p);
        }
        p = p.step(e.d, 1);
        if e.d == E {
            end = Some((p, remove.len()));
        }
    }
    let (end, n) = end?;
    if end.0 < 3 || !b.occ.contains_key(&end) {
        return None;
    }
    remove.truncate(n);
    let rate = b
        .feeder_load
        .get(start)
        .copied()
        .unwrap_or_else(|| data().belt_rate(item));
    Some(Feed {
        port,
        end,
        rate,
        remove,
    })
}

/// A buried inlet keeps its far mouth and the same surface direction.
/// Only a straight, unobserved prefix may move with the external port.
fn trim_fluid(
    b: &Board,
    start: P,
    name: &str,
    cut: i32,
    removed: &mut BTreeSet<P>,
    moved: &mut BTreeMap<P, P>,
) -> Option<()> {
    let target = start.step(E, cut + 1);
    for x in 1..=cut + 1 {
        let a = start.step(E, x);
        let pipe = b.get(a)?;
        if pipe.cargo.iter().any(|k| k != name) {
            return None;
        }
        let mouth = pipe.name == "pipe-to-ground" && pipe.d == W;
        if a == target {
            return (mouth || pipe.name == "pipe").then_some(());
        }
        if pipe.attrs.get("control_behavior").is_some()
            || b.openings.contains_key(&a)
            || b.faces.iter().any(|f| f.0 == a)
        {
            return None;
        }
        if mouth {
            let far = b.tunnels.iter().find_map(|t| {
                if t.layer != 3 {
                    return None;
                }
                if t.a == a && t.d == E {
                    Some(t.b)
                } else if t.b == a && t.d == W {
                    Some(t.a)
                } else {
                    None
                }
            })?;
            if far.0 <= target.0 || b.reserved.contains(&target) {
                return None;
            }
            moved.insert(a, target);
            return Some(());
        }
        if pipe.name != "pipe"
            || [N, S].into_iter().any(|d| {
                b.get(a.step(d, 1))
                    .is_some_and(|e| e.name.starts_with("pipe") || e.production_site())
            })
        {
            return None;
        }
        removed.insert(a);
    }
    None
}

fn draft(b: &Board, feeds: &[Feed], cut: i32, delta: i32) -> Option<(Board, Vec<Link>)> {
    let mut removed = feeds
        .iter()
        .flat_map(|f| f.remove.iter().copied())
        .collect::<BTreeSet<_>>();
    let mut layout = b.clone();
    let mut moved = BTreeMap::new();
    let mut links = Vec::new();
    let offset = P(cut, 0);
    let height = b.bounds().1 .1;
    for (id, (p, name, out)) in b.ports.iter().enumerate() {
        if *out {
            continue;
        }
        let entity = *b.occ.get(p)?;
        if p.0 != 0
            || b.wires
                .iter()
                .any(|w| w[0] == entity + 1 || w[2] == entity + 1)
        {
            return None;
        }
        let q = if data().is_fluid(name) {
            trim_fluid(b, *p, name, cut, &mut removed, &mut moved)?;
            *p + offset
        } else {
            let feed = feeds.iter().find(|f| f.port == id)?;
            let q = *p + offset + P(0, delta);
            if q.1 < 0 || q.1 >= height || feed.end.0 <= cut + 1 {
                return None;
            }
            links.push(Link {
                from: Pin::new(q - offset, E),
                to: Pin::new(feed.end - offset, E),
                item: name.clone(),
                rate: feed.rate,
            });
            q
        };
        layout.ports[id].0 = q;
        moved.insert(*p, q);
    }
    if b.wires.iter().any(|&[a, _, z, _]| {
        [a, z].iter().any(|&id| {
            let p = b.entities[id - 1].pos;
            removed.contains(&p) || moved.contains_key(&p)
        })
    }) {
        return None;
    }
    if b.tunnels
        .iter()
        .any(|t| removed.contains(&t.a) != removed.contains(&t.b))
    {
        return None;
    }
    layout.tunnels.retain(|t| !removed.contains(&t.a));
    layout.remove_unwired(&removed);
    // Entry cells can replace one of the removed tiles. Retire the
    // original segments before assigning coordinates to the port entities.
    for (&old, &new) in &moved {
        layout.entities[layout.occ[&old]].pos = new;
    }
    if layout
        .entities
        .iter()
        .any(|e| !e.external() && e.tiles().any(|p| p.0 <= cut))
    {
        return None;
    }
    let remap = |p: P| moved.get(&p).copied().unwrap_or(p);
    for t in &mut layout.tunnels {
        t.a = remap(t.a);
        t.b = remap(t.b);
    }
    layout.feeder_load = b.feeder_load.iter().map(|(&p, &v)| (remap(p), v)).collect();
    for points in layout
        .pipes
        .values_mut()
        .chain(layout.terminals.values_mut())
    {
        points.retain(|p| !removed.contains(p));
        for p in points {
            *p = remap(*p);
        }
    }
    let mut next = Board::default();
    next.append(&layout, P::default() - offset).ok()?;
    let size = next.bounds().1;
    next.reserved.retain(|p| p.inside(size));
    next.power_reserve.retain(|p| p.inside(size));
    Some((next, links))
}

/// Equal-rate ports carrying the same material can exchange destinations.
/// Order-preserving assignments minimize the sum of vertical distances.
fn ordered(board: &Board, links: &[Link]) -> Option<Vec<Link>> {
    let mut groups = BTreeMap::new();
    for (id, link) in links.iter().enumerate() {
        let loader = board.get(link.from.p)?;
        let key = (&link.item, link.rate.to_bits(), loader.attrs.to_string());
        groups.entry(key).or_insert_with(Vec::new).push(id);
    }
    let mut next = links.to_vec();
    let mut changed = false;
    for group in groups.values_mut().filter(|g| g.len() > 1) {
        group.sort_by_key(|&i| links[i].from.p.1);
        let mut sinks = group.iter().map(|&i| links[i].to).collect::<Vec<_>>();
        sinks.sort_by_key(|s| s.p.1);
        for (&id, sink) in group.iter().zip(sinks) {
            changed |= sink != next[id].to;
            next[id].to = sink;
        }
    }
    changed.then_some(next)
}

fn connect(board: &Board, size: P, links: &[Link], job: &Job, plan: &Plan) -> Option<Board> {
    let mut b = board.clone();
    // The fixed core already contains a closed fluid network. Its
    // terminals and the machine hands are not free routing variables.
    let terminals = std::mem::take(&mut b.terminals);
    let hands = std::mem::take(&mut b.hands);
    let tails = std::mem::take(&mut b.tails);
    fabric::negotiated(&mut b, size, links, job.seed, &BTreeMap::new(), job).ok()?;
    b.terminals = terminals;
    b.hands = hands;
    b.tails = tails;
    b.open_spans().ok()?;
    if b.bounds() != (P::default(), size) {
        return None;
    }
    crate::import::check_edges(&b).ok()?;
    crate::power::supply_moves(&b, job, &plan.surface)
}

pub(super) fn solve(
    job: &Job,
    plan: &Plan,
    board: &Board,
    mut check: impl FnMut(Board) -> Option<Candidate>,
) -> Option<Candidate> {
    let (lo, hi) = board.bounds();
    let count = board
        .ports
        .iter()
        .filter(|(_, k, z)| !z && !data().is_fluid(k))
        .count();
    if lo != P::default() || count < 2 || !board.tunnel_barriers.is_empty() {
        return None;
    }
    let limit = board
        .entities
        .iter()
        .filter(|e| {
            !e.external()
                && !e.name.ends_with("belt")
                && !matches!(e.name.as_str(), "pipe" | "pipe-to-ground")
        })
        .flat_map(Entity::tiles)
        .map(|p| p.0)
        .min()?;
    if limit < 2 {
        return None;
    }
    let fixed = fabric::access::protected(board);
    let feeds = (0..board.ports.len())
        .filter_map(|i| trace(board, i, &fixed, limit + count as i32))
        .collect::<Vec<_>>();
    if feeds.len() != count {
        return None;
    }
    let mut travel = feeds
        .iter()
        .map(|f| f.end.1 - board.ports[f.port].0 .1)
        .collect::<Vec<_>>();
    travel.sort_unstable();
    let center = travel[count / 2];
    let mut offsets = vec![0, center, center - 1, center + 1];
    offsets.sort_by_key(|&dy| {
        (
            travel
                .iter()
                .map(|&v| i64::from((v - dy).abs()))
                .sum::<i64>(),
            dy.abs(),
        )
    });
    offsets.dedup();
    let extent = (limit - 1).min(count as i32);
    for cut in (1..=extent).rev() {
        crate::progress::step("重排进料带", (extent - cut + 1) as usize, extent as usize);
        for &dy in &offsets {
            let Some((b, links)) = draft(board, &feeds, cut, dy) else {
                continue;
            };
            let size = hi - P(cut, 0);
            let aligned = ordered(&b, &links);
            let mut best: Option<Candidate> = None;
            for routes in [links.as_slice()].into_iter().chain(aligned.as_deref()) {
                if let Some(next) = connect(&b, size, routes, job, plan).and_then(&mut check) {
                    if best.as_ref().is_none_or(|prev| {
                        crate::search::select_metrics(job, &[&prev.metrics, &next.metrics]).ok()
                            == Some(Some(1))
                    }) {
                        best = Some(next);
                    }
                }
            }
            if best.is_some() {
                return best;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn strip() -> crate::plan::Answer<Board> {
        let mut b = Board::default();
        for row in [1, 3] {
            let port = P(0, row);
            b.port(port, "iron-plate", false)?;
            b.feeder_load.insert(port, 24.);
            for x in 1..=7 {
                b.belt(P(x, row), E)?;
                b.tag(P(x, row), "iron-plate");
            }
            b.port(P(8, row), "iron-plate", true)?;
            b.reserved.insert(P(6, row));
        }
        b.port(P(0, 5), "water", false)?;
        for x in 1..=7 {
            b.pipe(P(x, 5), "water")?;
        }
        b.port(P(8, 5), "water", true)?;
        Ok(b)
    }

    #[test]
    fn a_boundary_move_preserves_tangents_and_fluid_terminals() -> crate::plan::Answer<()> {
        let b = strip()?;
        let fixed = fabric::access::protected(&b);
        let feeds = [0, 2].map(|id| trace(&b, id, &fixed, 7).unwrap());
        assert_eq!(feeds[0].end, P(6, 1));
        let (next, links) = draft(&b, &feeds, 2, 1).unwrap();
        assert_eq!(next.bounds(), (P(0, 1), P(7, 6)));
        assert_eq!(links[0].from, Pin::new(P(0, 2), E));
        assert_eq!(links[0].to, Pin::new(P(4, 1), E));
        assert_eq!(links[1].to, Pin::new(P(4, 3), E));
        assert_eq!(next.feeder_load[&P(0, 4)], 24.);
        assert_eq!(next.get(P(0, 4)).unwrap().name, LOAD);
        assert_eq!(next.get(P(0, 5)).unwrap().name, FLUID);
        assert_eq!(next.pipes["water"].len(), 7);
        assert_eq!(next.terminals["water"], next.pipes["water"]);
        assert!(next.terminals["water"].contains(&P(0, 5)));
        assert!(next.terminals["water"].contains(&P(6, 5)));
        assert_eq!(b.feeder_load[&P(0, 3)], 24.);
        assert!(draft(&b, &feeds, 2, 2).is_none());
        Ok(())
    }

    #[test]
    fn a_buried_feed_shortens_from_either_tunnel_orientation() -> crate::plan::Answer<()> {
        for reverse in [false, true] {
            let mut b = Board::default();
            b.port(P(0, 0), "water", false)?;
            b.pipe(P(1, 0), "water")?;
            let a = P(2, 0);
            let z = P(8, 0);
            if reverse {
                b.underground(z, a, W, 3)?;
            } else {
                b.underground(a, z, E, 3)?;
            }
            for p in [a, z] {
                b.tag(p, "water");
                b.pipes.get_mut("water").unwrap().push(p);
            }
            b.port(P(9, 0), "water", true)?;
            let (next, links) = draft(&b, &[], 3, 0).unwrap();
            assert!(links.is_empty());
            let t = &next.tunnels[0];
            assert_eq!(t.a.distance(t.b), 4);
            assert_eq!(next.get(P(1, 0)).unwrap().d, W);
            assert_eq!(next.get(P(5, 0)).unwrap().d, E);
            assert!(next.pipes["water"].contains(&P(1, 0)));
            assert!(draft(&b, &[], 7, 0).is_none());
            b.pipe(P(1, 1), "water")?;
            assert!(draft(&b, &[], 3, 0).is_none());
        }
        Ok(())
    }

    #[test]
    fn reordering_preserves_distinct_feeder_rates() -> crate::plan::Answer<()> {
        let b = strip()?;
        let mut links = [1, 3].map(|y| Link {
            from: Pin::new(P(0, y), E),
            to: Pin::new(P(6, 4 - y), E),
            item: "iron-plate".into(),
            rate: 24.,
        });
        let sorted = ordered(&b, &links).unwrap();
        assert_eq!(sorted[0].to, links[1].to);
        assert_eq!(sorted[1].to, links[0].to);
        links[1].rate *= 2.;
        assert!(ordered(&b, &links).is_none());
        Ok(())
    }

    #[test]
    fn contracted_paths_reconnect_to_their_original_belts() -> crate::plan::Answer<()> {
        let b = strip()?;
        let fixed = fabric::access::protected(&b);
        let feeds = [0, 2].map(|i| trace(&b, i, &fixed, 7).unwrap());
        let (mut next, links) = draft(&b, &feeds, 2, 0).unwrap();
        let job = Job::parse(r#"{"per_min":{"iron-plate":120}}"#)?;
        let size = next.bounds().1;
        let terminals = std::mem::take(&mut next.terminals);
        fabric::negotiated(&mut next, size, &links, 0, &BTreeMap::new(), &job)?;
        next.terminals = terminals;
        next.open_spans()?;
        next.check_belt_spans()?;
        for y in [1, 3] {
            assert!((0..6).all(|x| next.feeds_belt(P(x, y), E)));
        }
        Ok(())
    }

    #[test]
    fn a_watched_prefix_keeps_its_original_run() -> crate::plan::Answer<()> {
        let mut b = strip()?;
        let id = b.occ[&P(5, 1)];
        b.entities[id].attrs["control_behavior"] = json!({"circuit_read_hand_contents":true});
        let fixed = fabric::access::protected(&b);
        assert!(trace(&b, 0, &fixed, 7).is_none());
        assert!(trace(&b, 2, &fixed, 7).is_some());
        Ok(())
    }
}

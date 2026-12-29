//! Directional A* with a single best label per (position, incoming direction).
//! A step adds a surface pipe or both mouths. Its successor is the next socket.
use super::*;
use std::collections::{BinaryHeap, HashMap};

type Key = (P, u8);
struct Node {
    cost: Cost,
    prev: Option<Key>,
}

fn direction(a: P, b: P) -> Option<u8> {
    [N, E, S, W].into_iter().find(|&d| a.step(d, 1) == b)
}

fn trace(seen: &HashMap<Key, Node>, mut key: Key) -> Option<Route> {
    let outlet = key.0;
    let cost = seen[&key].cost;
    let mut tiles = BTreeMap::new();
    let mut tubes = Vec::new();
    let mut spans = BTreeSet::new();
    while let Some(prev) = seen[&key].prev {
        let a = prev.0;
        let d = key.1;
        let z = key.0.step(d, -1);
        if a == z {
            if tiles.insert(a, None).is_some() {
                return None;
            }
        } else {
            if tiles.insert(a, Some((d + 2) % 4)).is_some() || tiles.insert(z, Some(d)).is_some() {
                return None;
            }
            let t = Tunnel {
                a,
                b: z,
                d,
                layer: 3,
            };
            if t.inside().chain([a, z]).any(|p| !spans.insert((p, d % 2))) {
                return None;
            }
            tubes.push(t);
        }
        key = prev;
    }
    // Nonconsecutive mouths may be perpendicular neighbors. Only a pair of
    // exposed faces creates an additional (unplanned) hydraulic connection.
    let mut links = tubes.len();
    for (&p, &side) in &tiles {
        for d in [E, S] {
            if side.is_none_or(|x| x == d)
                && tiles
                    .get(&p.step(d, 1))
                    .is_some_and(|end| end.is_none_or(|x| x == (d + 2) % 4))
            {
                links += 1;
            }
        }
    }
    if links + 1 != tiles.len() || tiles.len() != cost.pieces {
        return None;
    }
    Some(Route {
        tiles,
        tubes,
        inlet: key.0.step(key.1, -1),
        outlet,
        cost,
    })
}

pub(super) fn solve(
    r: &Region,
    path: &[P],
    old: Cost,
    shift: bool,
    budget: usize,
    retired: &BTreeSet<P>,
) -> Option<Route> {
    let start = path[0];
    let first = path[1];
    let goal = path[path.len() - 2];
    let end = path[path.len() - 1];
    let enter = direction(start, first)?;
    let exit = direction(goal, end)?;
    // A destination is the first fixed tile after the last new pipe. The
    // direction mask preserves the selected face of a machine or pump.
    let mut destinations = HashMap::<P, u8>::new();
    destinations.insert(end, 1 << exit);
    let (mut lo, mut hi) = (end, end);
    for (q, d) in r.starts(end, first, old, retired) {
        let p = q.step(d, -1);
        *destinations.entry(p).or_default() |= 1 << ((d + 2) % 4);
        lo = P(lo.0.min(p.0), lo.1.min(p.1));
        hi = P(hi.0.max(p.0), hi.1.max(p.1));
    }
    let valid = |p: P, d: u8| {
        destinations
            .get(&p)
            .is_some_and(|mask| mask & (1 << d) != 0)
    };
    let mut seen = HashMap::new();
    let mut queue = BinaryHeap::new();
    let offer = |p: P,
                 d: u8,
                 c: Cost,
                 prev: Option<Key>,
                 seen: &mut HashMap<Key, Node>,
                 queue: &mut BinaryHeap<_>| {
        let left = p.distance(P(p.0.clamp(lo.0, hi.0), p.1.clamp(lo.1, hi.1))) as usize;
        let score = c.score() + 3 * left;
        if score >= old.score()
            || !c.fits(old)
            || c.length + left > old.length
            || !(r.free(p) || left == 0 && valid(p, d))
        {
            return;
        }
        let key = (p, d);
        if seen.get(&key).is_some_and(|v| v.cost.score() <= c.score()) {
            return;
        }
        seen.insert(key, Node { cost: c, prev });
        queue.push(Reverse((score, c, key)));
    };
    offer(first, enter, Cost::default(), None, &mut seen, &mut queue);
    if shift {
        for y in r.lo.1..r.hi.1 {
            let port = P(0, y);
            if port != start && r.source_open(port, start) {
                offer(
                    port.step(E, 1),
                    E,
                    Cost::default(),
                    None,
                    &mut seen,
                    &mut queue,
                );
            }
        }
    } else {
        for (p, d) in r.starts(start, goal, old, retired) {
            offer(p, d, Cost::default(), None, &mut seen, &mut queue);
        }
    }
    while let Some(Reverse((_, cost, key @ (p, incoming)))) = queue.pop() {
        if cost != seen[&key].cost {
            continue;
        }
        if valid(p, incoming) {
            if old.pieces.saturating_sub(cost.pieces) > budget {
                return None;
            }
            return trace(&seen, key);
        }
        let mask = r.adjacent(p, (cost.length == 0).then_some(p.step(incoming, -1)));
        if mask.count_ones() <= 1 {
            for d in [N, E, S, W] {
                if d == (incoming + 2) % 4 {
                    continue;
                }
                let q = p.step(d, 1);
                if mask != 0 && (mask != 1 << d || !valid(q, d)) {
                    continue;
                }
                let c = Cost {
                    pieces: cost.pieces + 1,
                    bends: cost.bends + usize::from(d != incoming),
                    length: cost.length + 1,
                    ..cost
                };
                offer(q, d, c, Some(key), &mut seen, &mut queue);
            }
        }
        let d = incoming;
        if cost.pairs == old.pairs || !r.clear(p, d) {
            continue;
        }
        let mut bare = true;
        for dist in 1..=REACH {
            let z = p.step(d, dist);
            if !r.clear(z, d) {
                break;
            }
            let uncovered = bare;
            let tile = r.field.read(z);
            bare &= !tile.occupied || tile.stamp == r.field.stamp || retired.contains(&z);
            if dist == 1 || (uncovered && cost.bare == old.bare) || !r.free(z) {
                continue;
            }
            let q = z.step(d, 1);

            let c = Cost {
                pieces: cost.pieces + 2,
                pairs: cost.pairs + 1,
                length: cost.length + dist as usize + 1,
                bare: cost.bare + usize::from(uncovered),
                ..cost
            };
            offer(q, d, c, Some(key), &mut seen, &mut queue);
        }
    }
    None
}

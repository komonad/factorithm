//! A remote tower contributes sustained heat only after the supply path
//! from a working fuel maker has thawed. Start with the real inventories,
//! then propagate heat and unlock additional pickups to a fixed point.
use super::network::Network;
use super::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[derive(Clone, Copy)]
struct Label {
    distance: usize,
    prev: P,
}

type Distances = BTreeMap<P, Label>;

fn routes(b: &Board, net: &Network, active: &BTreeSet<P>, extend: Option<&Crossings>) -> Distances {
    let (lo, hi) = b.bounds();
    let mut paths = Distances::new();
    let mut queue = BinaryHeap::new();
    for &p in active {
        paths.insert(
            p,
            Label {
                distance: 0,
                prev: p,
            },
        );
        queue.push(Reverse((0usize, 0usize, p)));
    }
    while let Some(Reverse((d, cost, p))) = queue.pop() {
        let mut push = |q: P| {
            let entry = paths.entry(q);
            if let std::collections::btree_map::Entry::Vacant(v) = entry {
                v.insert(Label {
                    distance: d + 1,
                    prev: p,
                });
                let added = usize::from(!net.distance.contains_key(&q));
                queue.push(Reverse((d + 1, cost + added, q)));
            }
        };
        for &q in net.neighbors.get(&p).into_iter().flatten() {
            push(q);
        }
        let Some(options) = extend else {
            continue;
        };
        let mut step = |q: P| {
            if !(q - lo).inside(hi - lo) {
                return;
            }
            match b.get(q) {
                None => push(q),
                Some(e) if e.name == HEAT || options.allows(q) => push(q),
                Some(e)
                    if e.name == TOWER
                        && crate::geometry::heating_sockets()
                            .any(|(x, y, _)| e.pos + P(x, y) == p) =>
                {
                    push(e.pos)
                }
                _ => (),
            }
        };
        if net.towers.contains_key(&p) {
            for (x, y, _) in crate::geometry::heating_sockets() {
                step(p + P(x, y));
            }
        } else {
            for q in p.neighbors() {
                step(q);
            }
        }
    }
    paths
}

fn contacts(b: &Board, e: &Entity, d: &Distances) -> Option<(usize, P)> {
    e.contact()
        .filter_map(|q| {
            let q = b.get(q).map_or(q, |t| t.pos);
            d.get(&q).map(|v| (v.distance, q))
        })
        .min()
}

fn taps(b: &Board, d: &Distances) -> Option<BTreeMap<P, bootstrap::Chain>> {
    bootstrap::deliveries(b, |e| {
        if data().heat_watts.get(&e.name).is_none_or(|&w| w <= 0.) {
            return 0;
        }
        contacts(b, e, d).map_or(usize::MAX, |v| v.0)
    })
}

fn reached(b: &Board, graph: &Network, mut active: BTreeSet<P>, budget: usize) -> BTreeSet<P> {
    while !active.is_empty() && active.len() < graph.towers.len() {
        let d = routes(b, graph, &active, None);
        let Some(ready) = taps(b, &d) else {
            break;
        };
        let before = active.len();
        active.extend(
            ready
                .iter()
                .filter_map(|(&t, v)| (v.depth <= budget).then_some(t)),
        );
        if before == active.len() {
            break;
        }
    }
    active
}

fn path(
    b: &Board,
    h: &Value,
    active: &BTreeSet<P>,
    budget: usize,
) -> Option<(usize, Board, Value)> {
    let graph = Network::trace(b).ok()?;
    let installed = routes(b, &graph, active, None);
    let mut options = Crossings::new(b, &BTreeSet::new());
    let mut reserved = BTreeSet::new();
    for _ in 0..=b.tunnels.len() {
        let reachable = routes(b, &graph, active, Some(&options));
        let mut cells = BTreeSet::new();
        let choices = taps(b, &reachable)?;
        let (_, target) = choices
            .iter()
            .filter(|(t, v)| !active.contains(t) && v.depth <= budget)
            .min_by_key(|(_, v)| v.depth)?;
        for &i in &target.devices {
            let e = &b.entities[i];
            if data().heat_watts.get(&e.name).is_none_or(|&w| w <= 0.) {
                continue;
            }
            if contacts(b, e, &installed).is_some_and(|(d, _)| d <= target.depth) {
                continue;
            }
            let (_, mut p) = contacts(b, e, &reachable)?;
            while reachable[&p].prev != p {
                if !graph.distance.contains_key(&p) {
                    cells.insert(p);
                }
                p = reachable[&p].prev;
            }
        }
        if cells.is_empty() {
            return None;
        }
        let conflicts = options.conflicts(&cells);
        if conflicts.is_empty() {
            let mut next = b.clone();
            super::install(&mut next, &cells, &options).ok()?;
            next.open_spans().ok()?;
            let new = super::self_fueled::finish(&mut next).ok()?;
            if new["networks"] != h["networks"] {
                return None;
            }
            return Some((target.depth, next, new));
        }
        let n = reserved.len();
        reserved.extend(conflicts);
        if reserved.len() == n {
            break;
        }
        options = Crossings::new(b, &reserved);
    }
    None
}

/// The middle tap on a tower face blocks a heat socket. When a refill
/// depends on that crossing, either neighboring pickup on the same belt
/// is a candidate. Rebuild the exposure graph for each legal assignment.
fn link(b: &Board, h: &Value, active: &BTreeSet<P>, budget: usize) -> Option<(Board, Value)> {
    let mut best = path(b, h, active, budget);
    for (id, arm) in b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == "burner-inserter")
    {
        let tower = b.get(arm.pos.step(arm.d, -1))?;
        let pickup = arm.pos.step(arm.d, 1);
        let Some(belt) = b.get(pickup) else {
            continue;
        };
        if tower.name != TOWER
            || tower.pos.step(arm.d, 2) != arm.pos
            || !belt.name.ends_with("-belt")
            || (belt.d ^ arm.d) & 1 == 0
        {
            continue;
        }
        for side in [belt.d, belt.d ^ 2] {
            let at = arm.pos.step(side, 1);
            if b.occ.contains_key(&at) || b.reserved.contains(&at) {
                continue;
            }
            let Some(next) = b
                .get(pickup.step(side, 1))
                .filter(|e| e.name.ends_with("-belt") && e.d == belt.d)
            else {
                continue;
            };
            let (first, second) = if side == belt.d {
                (belt, next)
            } else {
                (next, belt)
            };
            if first.attrs["type"] == "input" || second.attrs["type"] == "output" {
                continue;
            }
            let mut option = b.clone();
            option.occ.remove(&arm.pos);
            option.occ.insert(at, id);
            option.entities[id].pos = at;
            if let Some(v) = path(&option, h, active, budget) {
                if best.as_ref().is_none_or(|old| v.0 < old.0) {
                    best = Some(v);
                }
            }
        }
    }
    best.map(|(_, b, h)| (b, h))
}

pub(super) fn connect(
    b: &mut Board,
    h: &mut Value,
    plan: &Plan,
) -> Option<(usize, bootstrap::Start)> {
    let evaluate = |b: &Board, h: &Value| {
        let graph = Network::trace(b).ok()?;
        let initial = bootstrap::starting(b, &graph, h, plan)?;
        // Use the same loaded gradient as the tower controller. One
        // degree per edge assumes that there is no downstream draw.
        let head = (h["setpoint_c"].as_f64()? - data().thermal.freezing).max(0.);
        let peak = h["watts"].as_f64()? / graph.towers.len() as f64;
        let budget = (head / super::charge::gradient(peak)).floor() as usize;
        let active = reached(b, &graph, initial.active.clone(), budget);
        Some((
            graph.towers.len().saturating_sub(active.len()),
            active,
            initial,
            budget,
        ))
    };
    let mut state = evaluate(b, h)?;
    while state.0 > 0 && !state.1.is_empty() {
        let Some((next, heat)) = link(b, h, &state.1, state.3) else {
            break;
        };
        let Some(updated) = evaluate(&next, &heat) else {
            break;
        };
        if updated.0 >= state.0 {
            break;
        }
        *b = next;
        *h = heat;
        state = updated;
    }
    Some((state.0, state.2))
}

/// Keep a full surface tile at slow pickups when the following tunnel
/// can start later. Its new mouth needs its own heated contact.
pub(super) fn expose(b: &mut Board) -> Answer<usize> {
    let pickups = b
        .entities
        .iter()
        .filter(|e| {
            e.name == "burner-inserter"
                && b.get(e.pos.step(e.d, -1)).is_some_and(|v| v.name == TOWER)
        })
        .map(|e| e.pos.step(e.d, 1))
        .collect::<BTreeSet<_>>();
    let mut changed = 0;
    for j in 0..b.tunnels.len() {
        let t = &b.tunnels[j];
        if t.layer == 3 || !pickups.contains(&t.a) || t.a.distance(t.b) < 3 {
            continue;
        }
        let at = t.a;
        let d = t.d;
        let p = at.step(d, 1);
        let Some(tier) = BeltTier::by_layer(t.layer) else {
            continue;
        };
        if b.occ.contains_key(&p)
            || b.reserved.contains(&p)
            || crossings::sidefeed(b, p, d)
            || b.filters_lanes(t)
            || !square(p, 3).any(|q| {
                b.get(q)
                    .is_some_and(|v| matches!(v.name.as_str(), HEAT | TOWER))
            })
        {
            continue;
        }
        if !t.inside().any(|q| b.occ.contains_key(&q)) {
            continue;
        }
        let id = b.occ[&at];
        if !b.entities[id].attrs["control_behavior"].is_null()
            || b.wires.iter().any(|w| w[0] == id + 1 || w[2] == id + 1)
        {
            continue;
        }
        let mut mouth = b.entities[id].clone();
        mouth.pos = p;
        b.insert(mouth)?;
        b.entities[id].name = tier.ground.into();
        b.entities[id].attrs.as_object_mut().unwrap().remove("type");
        b.tunnels[j].a = p;
        changed += 1;
    }
    b.check_belt_spans()?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pickup() -> Answer<Board> {
        let mut b = Board::default();
        self_fueled::install(&mut b, P(4, 4), N, 0, "solid-fuel", 100)?;
        b.underground(P(4, 1), P(9, 1), E, 1)?;
        b.add(HEAT, P(6, 1), N, json!({}))?;
        Ok(b)
    }

    #[test]
    fn a_moving_feed_shares_the_start_charge_once() -> Answer<()> {
        let mut b = pickup()?;
        let arm = P(4, 2);
        let tower = P(4, 4);
        let reader =
            |b: &Board, p| self_fueled::seed_count(&b.get(p).unwrap().attrs["items"], "solid-fuel");
        assert_eq!(expose(&mut b)?, 1);
        assert_eq!(b.tunnels[0].a, P(5, 1));
        assert_eq!(b.get(P(4, 1)).unwrap().name, TURBO);
        assert_eq!(b.get(P(5, 1)).unwrap().attrs["type"], "input");
        self_fueled::prime_hands(&mut b, tower_watts() * 0.5)?;
        assert_eq!(reader(&b, tower)?, 100);
        assert_eq!(reader(&b, arm)?, 0);
        self_fueled::prime_hands(&mut b, tower_watts())?;
        self_fueled::prime_hands(&mut b, tower_watts())?;
        assert_eq!(reader(&b, arm)?, 1);
        assert_eq!(reader(&b, tower)? + reader(&b, arm)?, 100);
        assert_eq!(b.wires.len(), 1);
        b.check_belt_spans()
    }

    #[test]
    fn a_blocked_mouth_keeps_the_original_pickup() -> Answer<()> {
        let mut b = pickup()?;
        b.add(HEAT, P(5, 1), N, json!({}))?;
        let before = b.clone();
        assert_eq!(expose(&mut b)?, 0);
        assert!(b == before);
        Ok(())
    }
}

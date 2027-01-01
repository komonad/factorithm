//! A corridor has two physical connections at every editable tile.
//! Machine, pump and tank sockets terminate a corridor.
use super::*;

pub(super) fn outlets(b: &Board) -> BTreeMap<P, u8> {
    let mut faces = BTreeMap::new();
    let mut tip = |p: P, from: u8| *faces.entry(p).or_insert(0) |= 1 << ((from + 2) % 4);
    for &(p, d, _) in &b.faces {
        tip(p, d);
    }
    for e in &b.entities {
        match e.name.as_str() {
            "pump" => {
                let back = if matches!(e.d, N | W) {
                    e.pos
                } else {
                    e.pos.step(e.d, -1)
                };
                tip(back.step(e.d, -1), (e.d + 2) % 4);
                tip(back.step(e.d, 2), e.d);
            }
            "storage-tank" => {
                for q in crate::heat::regulator::sockets(e.pos, e.d) {
                    let d = match q - e.pos {
                        P(2, _) => E,
                        P(-2, _) => W,
                        P(_, 2) => S,
                        _ => N,
                    };
                    tip(q, d);
                }
            }
            _ if !e.recipe.is_empty() => {
                for s in e.sockets().unwrap_or_default() {
                    tip(e.pos + P(s.dx, s.dy), s.direction);
                }
            }
            _ => (),
        }
    }
    faces
}

pub(super) fn joins(e: &Entity, side: u8) -> bool {
    match e.name.as_str() {
        "pipe" | FLUID => true,
        END => e.d == side,
        name if name.ends_with("-valve") => e.d % 2 == side % 2,
        _ => false,
    }
}

/// A surface pipe next to a single machine face has no service role when
/// the same box already connects through another live mouth.
fn idle_taps(b:&Board,pins:&BTreeMap<P,u8>)->BTreeSet<P>{
    let mut idle=BTreeSet::new();
    let shared=b.entities.iter().filter(|e|!e.recipe.is_empty() &&
        crate::catalog::data().recipes.get(&e.recipe).is_some_and(|r|r.shared_sockets.contains_key(&e.name)));
    let Ok(circuits)=crate::geometry::circuits(shared) else {return idle;};
    let linked=|p:P|[N,E,S,W].into_iter().any(|d|b.get(p.step(d,1)).is_some_and(|e|joins(e,d^2)));
    for c in circuits.into_iter().filter(|c|c.relays()){
        let active=c.mouths.iter().any(|m|m.bidirectional && b.get(m.tile).is_some_and(|e|
            crate::pipeline::faces(e,m.direction^2) && (e.name==FLUID || e.name==END || linked(m.tile))));
        if !active {continue;}
        for m in c.mouths{
            let p=m.tile;
            if m.bidirectional && b.get(p).is_some_and(|e|e.name=="pipe" && e.cargo.contains(&c.fluid))
                && pins.get(&p)==Some(&(1<<(m.direction^2)))
                && !linked(p) && !b.reserved.contains(&p) && !b.ports.iter().any(|v|v.0==p) {
                idle.insert(p);
            }
        }
    }
    idle
}

/// A pipe placed as a routing terminal can lose its last consumer when
/// another path reaches the same junction. Only physical contacts count.
/// Remove underground mouths as a pair, preserving occupied belt crossings.
pub(super) fn unused_branches(
    b: &Board,
    space: &Space,
    pins: &BTreeMap<P, u8>,
    budget: usize,
    reopen_belts: bool,
) -> BTreeSet<P> {
    let idle=idle_taps(b,pins);
    let mut fixed: BTreeSet<_> = b.wires.iter().flat_map(|w| [w[0], w[2]]).collect();
    for (i, e) in b.entities.iter().enumerate() {
        if matches!(e.name.as_str(), "pipe" | END)
            && ((pins.contains_key(&e.pos) || b.openings.contains_key(&e.pos)) && !idle.contains(&e.pos)
                || b.heat_clearance.contains(&e.pos)
                || b.ports.iter().any(|v| v.0 == e.pos)
                || e.cargo.len() != 1
                || e.attrs.get("control_behavior").is_some()
                || e.attrs["quality"].as_str().is_some_and(|q| q != "normal"))
        {
            fixed.insert(i + 1);
        }
    }
    let mut pending: Vec<P> = b
        .entities
        .iter()
        .filter(|e| matches!(e.name.as_str(), "pipe" | END))
        .map(|e| e.pos)
        .collect();
    let mut removed = BTreeSet::new();
    while let Some(p) = pending.pop() {
        if removed.len() >= budget {
            break;
        }
        let mate = space.pairs.get(&p).copied();
        let group = || std::iter::once(p).chain(mate);
        if removed.contains(&p)
            || removed.len() + group().count() > budget
            || group().any(|q| fixed.contains(&(b.occ[&q] + 1)))
        {
            continue;
        }
        let mut contacts = group()
            .flat_map(|q| {
                let e = b.get(q).unwrap();
                [N, E, S, W].into_iter().filter_map(move |d| {
                    let r = q.step(d, 1);
                    (joins(e, d) && b.get(r).is_some_and(|o| joins(o, d ^ 2))).then_some(r)
                })
            })
            .filter(|r| !removed.contains(r));
        let link = match (contacts.next(), contacts.next()) {
            (Some(link), None) => Some(link),
            (None, None) if reopen_belts || idle.contains(&p) => None,
            _ => continue,
        };
        if !reopen_belts && group()
            .flat_map(|q| space.belts.get(&q).into_iter().flatten())
            .any(|&i| {
                !b.tunnels[i].inside().any(|r| {
                    b.occ.contains_key(&r) && !removed.contains(&r) && !group().any(|q| q == r)
                })
            })
        {
            continue;
        }
        removed.extend(group());
        if let Some(link)=link.filter(|&q|b.get(q).is_some_and(|e| matches!(e.name.as_str(), "pipe" | END))) {
            pending.push(link);
        }
    }
    removed
}

pub(super) fn paths(b: &Board, pairs: &BTreeMap<P, P>, pins: &BTreeMap<P, u8>) -> Vec<Vec<P>> {
    let fixed: BTreeSet<_> = b.wires.iter().flat_map(|w| [w[0], w[2]]).collect();
    let mut nodes = BTreeMap::new();
    for (id, e) in b.entities.iter().enumerate() {
        if !matches!(e.name.as_str(), "pipe" | END)
            || e.cargo.len() != 1
            || fixed.contains(&(id + 1))
            || b.heat_clearance.contains(&e.pos)
            || (b.openings.contains_key(&e.pos) && !pins.contains_key(&e.pos))
        {
            continue;
        }
        let p = e.pos;
        let mut next =
            pairs
                .get(&p)
                .copied()
                .into_iter()
                .chain([N, E, S, W].into_iter().filter_map(|d| {
                    let q = p.step(d, 1);
                    (joins(e, d)
                        && (pins.get(&p).is_some_and(|&m| m & (1 << d) != 0)
                            || b.get(q).is_some_and(|other| joins(other, (d + 2) % 4))))
                    .then_some(q)
                }));
        if let (Some(a), Some(z), None) = (next.next(), next.next(), next.next()) {
            nodes.insert(p, [a, z]);
        }
    }
    let mut paths = Vec::new();
    let mut seen = BTreeSet::new();
    for (&start, ends) in &nodes {
        let Some(&first) = ends.iter().find(|p| !nodes.contains_key(p)) else {
            continue;
        };
        if seen.contains(&start) {
            continue;
        }
        let (mut prev, mut p) = (first, start);
        let mut path = vec![first];
        while let Some(&[a, z]) = nodes.get(&p) {
            if (a != prev && z != prev) || !seen.insert(p) {
                break;
            }
            path.push(p);
            (prev, p) = (p, if prev == a { z } else { a });
        }
        if nodes.contains_key(&p) {
            continue;
        }
        if !path[1..]
            .iter()
            .all(|&q| b.get(q).unwrap().cargo == b.get(start).unwrap().cargo)
        {
            continue;
        }
        path.push(p);
        if source(b, p) {
            path.reverse()
        }
        paths.push(path);
    }
    paths
}

// An underground mouth draws substantially more heat than a surface pipe.
// Keep this draw within the same connected heater component.
pub(super) fn heaters(b: &Board) -> BTreeMap<P, usize> {
    let mut zones = BTreeMap::new();
    for (i, e) in b.entities.iter().enumerate() {
        if e.name == TOWER {
            zones.extend(e.tiles().map(|p| (p, i)));
        }
        if e.name != HEAT || zones.contains_key(&e.pos) {
            continue;
        }
        let mut stack = vec![e.pos];
        while let Some(p) = stack.pop() {
            if zones.insert(p, i).is_some() {
                continue;
            }
            stack.extend(
                p.neighbors()
                    .into_iter()
                    .filter(|&q| b.get(q).is_some_and(|n| n.name == HEAT)),
            );
        }
    }
    zones
}

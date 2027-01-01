//! Contract a common output boundary. A terminal run ends at the last
//! material contact or branch. Its meter moves with the loader and retains
//! its belt tier. Consecutive, independent outputs may share a column.
use super::*;
use crate::board::Entity;

#[derive(Clone)]
struct Tail {
    port: usize,
    loader: Entity,
    meter: Entity,
    origin: P,
    removed: Vec<P>,
}

fn incoming(b: &Board, p: P) -> Option<P> {
    let mut feeds_from = DIRS.iter().filter_map(|&d| {
        let q = p.step(d, -1);
        feeds(b, q, d).then_some(q)
    });
    let head = feeds_from.next()?;
    feeds_from.next().is_none().then_some(head)
}

fn trace(b: &Board, fixed: &BTreeSet<P>, id: usize) -> Option<Tail> {
    let (port, item, out) = &b.ports[id];
    let loader = b.get(*port)?;
    if !out
        || loader.name != LOAD
        || loader.d != E
        || fixed.contains(port)
        || loader.attrs.get("control_behavior").is_some()
    {
        return None;
    }
    let mut p = port.step(W, 1);
    let meter = b.get(p)?;
    if !meter.name.ends_with("transport-belt") || meter.d != E {
        return None;
    }
    let mut cut = None;
    let mut removed = vec![*port];
    let mut seen = BTreeSet::new();
    while seen.insert(p) {
        let Some(e) = b.get(p) else { break };
        if e.d == E && removed.len() > 1 {
            cut = Some((p, removed.len()));
        }
        if !e.name.ends_with("transport-belt")
            || fixed.contains(&p)
            || e.cargo.iter().any(|v| v != item)
            || e.attrs.get("control_behavior").is_some()
            || e.attrs.get("quality").is_some_and(|v| v != "normal")
        {
            break;
        }
        let Some(prev) = incoming(b, p) else {
            break;
        };
        removed.push(p);
        p = prev;
    }
    let (origin, n) = cut?;
    removed.truncate(n);
    Some(Tail {
        port: id,
        loader: loader.clone(),
        meter: meter.clone(),
        origin,
        removed,
    })
}

/// Clear a belt tile by matching its discharger to another column of
/// the same machine. A pickup can trade places with the discharger when
/// its input belt can extend to the vacated column.
fn release(b: &Board, land: P, splitter: P) -> Option<Board> {
    let mut hands = b.entities.iter().enumerate().filter_map(|(i, e)| {
        let swing = e.stroke()?;
        (swing.drop.tile == land).then_some((i, swing.pickup.tile))
    });
    let (i, from) = hands.next()?;
    if hands.next().is_some() {
        return None;
    }
    let machine = *b.occ.get(&from)?;
    let host = &b.entities[machine];
    let arm = &b.entities[i];
    if host.recipe.is_empty() || !arm.d.is_multiple_of(2) {
        return None;
    }
    let p = arm.pos;
    let wired = |id: usize| {
        b.wires
            .iter()
            .any(|&[a, _, z, _]| a == id + 1 || z == id + 1)
    };
    if wired(i) || wired(*b.occ.get(&land)?) || b.reserved.contains(&land) {
        return None;
    }
    for dx in 1..host.size.0 {
        let q = p.step(W, dx);
        let to = land.step(W, dx);
        if b.occ.get(&from.step(W, dx)) != Some(&machine) {
            break;
        }
        if b.get(to)
            .is_none_or(|e| e.name != b.get(land).unwrap().name || e.d != E)
        {
            break;
        }
        let Some(&j) = b.occ.get(&q) else { continue };
        let Some(stroke) = b.entities[j].stroke() else {
            continue;
        };
        if wired(j)
            || b.occ.get(&stroke.drop.tile) != Some(&machine)
            || b.occ.get(&stroke.drop.tile.step(E, dx)) != Some(&machine)
        {
            continue;
        }
        let src = stroke.pickup.tile;
        let Some(track) = b.get(src) else { continue };
        if !track.name.ends_with("transport-belt")
            || track.d != E
            || track.attrs.get("control_behavior").is_some()
            || wired(b.occ[&src])
        {
            continue;
        }
        let dst = src.step(E, dx);
        let Some(unit) = b.get(to) else { continue };
        if incoming(b, to) != Some(to.step(W, 1)) || unit.attrs.get("control_behavior").is_some() {
            continue;
        }
        let mut next = b.clone();
        let fits = (1..=dx).all(|d| {
            let tile = src.step(E, d);
            if let Some(e) = b.get(tile) {
                return e.name == track.name && e.d == E && e.cargo == track.cargo;
            }
            if b.reserved.contains(&tile)
                || [N, S].into_iter().any(|v| feeds(b, tile.step(v, 1), v ^ 2))
            {
                return false;
            }
            let mut extension = track.clone();
            extension.pos = tile;
            next.insert(extension).is_ok()
        });
        if !fits
            || b.get(dst.step(E, 1))
                .is_some_and(|e| e.pos != splitter && BeltTier::component(&e.name).is_some())
        {
            continue;
        }
        next.occ.insert(p, j);
        next.occ.insert(q, i);
        next.entities[i].pos = q;
        next.entities[j].pos = p;
        next.move_anchors(&BTreeMap::from([(p, q), (q, p)]));
        if Contacts::new(&next).fixed.contains(&land) {
            continue;
        }
        return Some(next);
    }
    None
}

fn split(b: &mut Board, tails: &mut [Tail], fixed: &BTreeSet<P>) {
    let mut pairs = BTreeMap::<P, Vec<usize>>::new();
    for (i, tail) in tails.iter().enumerate() {
        if let Some(s) = b.get(tail.origin).filter(|e| {
            e.name.ends_with("splitter")
                && e.d == E
                && e.attrs.get("filter").is_some()
                && e.tiles().all(|p| !fixed.contains(&p))
        }) {
            pairs.entry(s.pos).or_default().push(i);
        }
    }
    for (old, indices) in pairs {
        let &[a, z] = indices.as_slice() else {
            continue;
        };
        let Some(entity) = b.get(old).cloned() else {
            continue;
        };
        let mut upstream = entity.tiles().filter(|&p| feeds(b, p.step(W, 1), E));
        let Some(entry) = upstream.next() else {
            continue;
        };
        if upstream.next().is_some() {
            continue;
        }
        let prev = entry.step(W, 1);
        if !b.get(prev).is_some_and(|e| {
            e.name.ends_with("transport-belt")
                && e.d == E
                && e.attrs.get("control_behavior").is_none()
        }) || incoming(b, prev) != Some(prev.step(W, 1))
        {
            continue;
        }
        let changed = if fixed.contains(&prev) {
            let Some(trial) = release(b, prev, old) else {
                continue;
            };
            Some(trial)
        } else {
            None
        };
        let trial = changed.as_ref().unwrap_or(b);
        for d in [N, S] {
            let other = prev.step(d, 1);
            if trial.get(other).is_some()
                || fixed.contains(&other)
                || feeds(trial, other.step(W, 1), E)
            {
                continue;
            }
            let pos = P(prev.0, prev.1.max(other.1));
            let delta = pos - old;
            if [a, z].iter().any(|&j| {
                let p = (tails[j].origin + delta).step(E, 1);
                (b.get(p).is_some_and(|e| e.pos != old)) || fixed.contains(&p)
            }) {
                continue;
            }
            let mut moved = entity.clone();
            moved.pos = pos;
            let mut next = trial.clone();
            next.remove_unwired(&BTreeSet::from([prev, old]));
            if next.insert(moved).is_err() {
                continue;
            }
            *b = next;
            tails[a].origin = tails[a].origin + delta;
            tails[z].origin = tails[z].origin + delta;
            break;
        }
    }
}

fn build(
    base: &Board,
    tails: &[Tail],
    edge: i32,
    protected: &BTreeSet<P>,
    powered: bool,
) -> Option<Board> {
    let mut b = base.clone();
    for t in tails {
        let port = P(edge, t.origin.1);
        let item = b.ports[t.port].1.clone();
        if !feeds(&b, t.origin, E) {
            return None;
        }
        for x in t.origin.0 + 1..edge {
            let p = P(x, port.1);
            if protected.contains(&p) || [N, S].iter().any(|&d| feeds(&b, p.step(d, 1), d ^ 2)) {
                return None;
            }
            let mut belt = t.meter.clone();
            belt.pos = p;
            if x < edge - 1 {
                if let Some(tier) = BeltTier::by_name(&b.get(t.origin)?.name) {
                    belt.name = tier.ground.into();
                }
            }
            b.insert(belt).ok()?;
        }
        if protected.contains(&port) {
            return None;
        }
        let mut loader = t.loader.clone();
        loader.pos = port;
        b.insert(loader).ok()?;
        if let Some(v) = b.feeder_load.remove(&t.loader.pos) {
            b.feeder_load.insert(port, v);
        }
        b.ports[t.port] = (port, item, true);
    }
    if ports::curved_meter(&b).is_some()
        || b.check_belt_pairs().is_err()
        || powered && b.check_belt_spans().is_err()
        || crate::import::check_edges(&b).is_err()
    {
        return None;
    }
    if powered
        && !b.entities.iter().any(|e| e.name == POWER)
        && !b.generates_power() && crate::power::external_source(&b).is_none()
    {
        return None;
    }
    Some(b)
}

pub(crate) fn contract(b: &Board) -> Option<Board> {
    shorten(b, true)
}

/// Rebuild both boundaries against the same service envelope. All circuit
/// connections and non-pole devices remain on their original tiles.
pub(crate) fn contract_grid(b: &Board, job: &crate::plan::Job, surface: &str) -> Option<Board> {
    if job.platform()
        || job.power.get("alignment").is_some_and(|v| v == "strict")
        || data().heating.iter().any(|v|v==surface)
        || data().lightning.contains_key(surface)
    {
        return None;
    }
    let (_, hi) = b.bounds();
    let column = hi.0 - 2;
    if !b
        .entities
        .iter()
        .any(|e| e.is_pole() && e.tiles().any(|q| q.0 >= column - 1))
        || b.occ.iter().any(|(q, &i)| {
            let e = &b.entities[i];
            q.0 == column && !e.is_pole() && !e.name.ends_with("-belt") && e.name != POWER
        })
    {
        return None;
    }
    let draft = crate::power::without_service_grid(b)?;
    let contracted = shorten(&draft, false)?;
    let (lo, hi) = contracted.bounds();
    let mut next = Board::default();
    next.append(&contracted, P::default() - lo).ok()?;
    crate::power::install(&mut next, hi - lo, job, surface).ok()?;
    if next.check_belt_spans().is_err() {
        next.open_spans().ok()?;
    }
    next.check_belt_spans().ok()?;
    crate::import::check_edges(&next).ok()?;
    Some(next)
}

fn shorten(b: &Board, powered: bool) -> Option<Board> {
    let (lo, hi) = b.bounds();
    let mut fixed = Contacts::new(b).fixed;
    // A change of belt tier at the final meter is part of the interface.
    // Other contacts retain the original physical endpoint.
    let mut watched = BTreeSet::new();
    for &[a, _, z, _] in &b.wires {
        for id in [a, z] {
            watched.extend(b.entities[id - 1].tiles());
        }
    }
    for e in &b.entities {
        if let Some(stroke) = e.stroke() {
            watched.extend([stroke.pickup.tile, stroke.drop.tile]);
        }
        if let Some(drop) = e.ejection() {
            watched.insert(drop.tile);
        }
    }
    for &(p, _, out) in &b.ports {
        if !out {
            continue;
        }
        let prior = p.step(W, 2);
        if !watched.contains(&prior)
            && b.get(prior).is_some_and(|e| {
                e.name.ends_with("transport-belt")
                    && e.d == E
                    && e.attrs.get("control_behavior").is_none()
            })
            && b.get(p.step(W, 1)).is_some_and(|e| {
                e.name.ends_with("transport-belt")
                    && e.d == E
                    && e.name != b.get(prior).unwrap().name
            })
        {
            fixed.remove(&prior);
        }
    }
    let mut tails = Vec::new();
    for (i, (p, _, out)) in b.ports.iter().enumerate() {
        if !out {
            continue;
        }
        if p.0 != hi.0 - 1 {
            return None;
        }
        tails.push(trace(b, &fixed, i)?);
    }
    if tails.is_empty() {
        return None;
    }
    let dead = tails
        .iter()
        .flat_map(|t| t.removed.iter().copied())
        .collect::<BTreeSet<_>>();
    if dead.len() != tails.iter().map(|t| t.removed.len()).sum::<usize>() {
        return None;
    }
    let mut base = b.clone();
    base.remove_unwired(&dead);
    loop {
        let before = tails.iter().map(|t| t.origin).collect::<Vec<_>>();
        split(&mut base, &mut tails, &fixed);
        if tails.iter().map(|t| t.origin).eq(before) {
            break;
        }
        fixed = Contacts::new(&base).fixed;
    }
    let edge = base
        .bounds()
        .1
         .0
        .max(tails.iter().map(|t| t.origin.0 + 2).max()?);
    if edge <= lo.0 + 1 || edge >= hi.0 - 1 {
        return None;
    }
    let proposal = build(&base, &tails, edge, &watched, powered)?;
    (proposal.entities.len() <= b.entities.len()).then_some(proposal)
}

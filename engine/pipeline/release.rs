//! A translated floor can use a different tree for the same set of sockets.
//! A fluid with several pressure domains cannot be rerouted as one net.
use super::*;

pub(crate) fn disconnect(b: &mut Board) -> Option<()> {
    let nodes = Graph::read(b).ok()?;
    let mut fluids = BTreeSet::new();
    for group in nodes.over(0) {
        let mut names = BTreeSet::new();
        for p in group {
            let e = b.get(p)?;
            let [name] = e.cargo.as_slice() else {
                return None;
            };
            names.insert(name.as_str());
        }
        if names.len() != 1 || !fluids.insert(names.pop_first()?) {
            return None;
        }
    }
    if fluids.is_empty() {
        return None;
    }
    let mut keep = BTreeMap::new();
    let mut cleared = Points::new();
    for e in &b.entities {
        match e.name.as_str() {
            "pump" | "storage-tank" => return None,
            n if n.ends_with("-valve") => return None,
            "pipe" | END => {
                if e.attrs.get("control_behavior").is_some()
                    || e.attrs["quality"].as_str().is_some_and(|q| q != "normal")
                {
                    return None;
                }
                cleared.insert(e.pos);
            }
            FLUID => {
                keep.insert(e.pos, e.cargo.first()?.clone());
            }
            _ if !e.recipe.is_empty() => {
                for s in e.sockets().ok()? {
                    let p = e.pos + P(s.dx, s.dy);
                    let Some(other) = b.get(p).filter(|v| faces(v, s.direction ^ 2)) else {
                        continue;
                    };
                    if other.cargo != [s.fluid.as_str()] {
                        return None;
                    }
                    keep.insert(p, s.fluid);
                }
            }
            _ => (),
        }
    }
    if b.wires
        .iter()
        .flat_map(|w| [w[0], w[2]])
        .any(|id| cleared.contains(&b.entities[id - 1].pos))
    {
        return None;
    }
    b.tunnels.retain(|t| t.layer != 3);
    b.remove_unwired(&cleared);
    b.pipes.clear();
    b.terminals.clear();
    b.faces.retain(|(p, _, k)| keep.get(p) == Some(k));
    for (p, name) in keep {
        if b.occ.contains_key(&p) {
            b.pipes.entry(name.clone()).or_default().push(p);
            b.terminals.entry(name).or_default().push(p);
        } else {
            b.pipe(p, &name).ok()?;
        }
    }
    b.open_spans().ok()?;
    Some(())
}

/// Parallel rows with open tap lines share one straight supply column.
/// The inlet can move along the west boundary without moving any socket.
pub(crate) fn parallel(b: &Board) -> Option<Board> {
    if b.pipes.len() != 1 {
        return None;
    }
    let (fluid, points) = b.pipes.first_key_value()?;
    let mut feeds = b.ports.iter().filter(|(_, k, _)| k == fluid);
    let &(origin, _, false) = feeds.next()? else {
        return None;
    };
    if feeds.next().is_some() || origin.0 != 0 {
        return None;
    }
    let mut rows = BTreeMap::<i32, (i32, i32)>::new();
    for &P(x, y) in points {
        if x == 0 {
            continue;
        }
        let (l, r) = rows.entry(y).or_insert((x, x));
        *l = (*l).min(x);
        *r = (*r).max(x);
    }
    let top = *rows.first_key_value()?.0;
    let bottom = *rows.last_key_value()?.0;
    let free = |p: P| {
        b.get(p)
            .is_none_or(|e| e.name == "pipe" && e.cargo == [fluid.as_str()])
    };
    let limit = rows.values().map(|v| v.1).max()?;
    let mut choices = vec![];
    for x in 1..=limit {
        if !(top..=bottom).all(|y| free(P(x, y))) {
            continue;
        }
        for &inlet in rows.keys() {
            let mut length = bottom - top;
            if rows.iter().all(|(&y, &(l, r))| {
                let a = if y == inlet { 1 } else { l.min(x) };
                let z = r.max(x);
                length += z - a;
                (a..=z).all(|u| free(P(u, y)))
            }) {
                choices.push((length, (origin.1 - inlet).abs(), x, inlet));
            }
        }
    }
    let (_, _, x, inlet) = choices.into_iter().min()?;
    let mut next = b.clone();
    let left = b
        .occ
        .keys()
        .filter(|&&p| p != origin)
        .map(|p| p.0)
        .min()?
        .min(x)
        .max(1);
    if origin.1 != inlet || left > 1 {
        let at = P(left - 1, inlet);
        let idx = next.occ.remove(&origin)?;
        if next.occ.insert(at, idx).is_some() {
            return None;
        }
        next.entities[idx].pos = at;
        for (p, _, _) in &mut next.ports {
            if *p == origin {
                *p = at;
            }
        }
        for pts in next.pipes.values_mut().chain(next.terminals.values_mut()) {
            for p in pts {
                if *p == origin {
                    *p = at;
                }
            }
        }
    }
    for y in top..=bottom {
        next.pipe(P(x, y), fluid).ok()?;
    }
    for (y, (l, r)) in rows {
        let a = if y == inlet { left } else { x.min(l) };
        for u in a..=x.max(r) {
            next.pipe(P(u, y), fluid).ok()?;
        }
    }
    Some(next)
}

//! A drill can fill a compatible input inventory through any reachable edge.
//! The same slot assignment works across repeated consumers and rotated footprints.
use super::*;

pub(super) fn receivers(units: &mut [Block], source: &Node, trial: usize) -> bool {
    if !source.inputs_s.is_empty()
        || source.outputs_s.len() != 1
        || !data().drills.contains_key(&source.entity)
    {
        return false;
    }
    let Some((item, &q)) = source.outputs_s.first_key_value() else {
        return false;
    };
    let mut targets = Vec::new();
    let mut total = 0.;
    for (i, g) in units.iter().enumerate() {
        for (j, port) in g.cell.inputs.iter().enumerate() {
            if port.name == *item {
                targets.push((i, j));
                total += port.rate;
            }
        }
    }
    if targets.is_empty() || (total - q).abs() > EPS {
        return false;
    }
    let mut changes = Vec::new();
    for (i, j) in targets {
        let g = &units[i];
        let count = (g.cell.inputs[j].rate / q * f64::from(source.count)).round() as usize;
        if count == 0
            || (g.cell.inputs[j].rate - q * count as f64 / f64::from(source.count)).abs() > EPS
            || changes.iter().any(|(owner, _)| *owner == i)
        {
            return false;
        }
        let Some(g) = supply(g, j, source, count, trial) else {
            return false;
        };
        changes.push((i, g));
    }
    for (i, g) in changes {
        units[i] = g
    }
    true
}

fn supply(block: &Block, port: usize, source: &Node, count: usize, trial: usize) -> Option<Block> {
    let mut result = block.clone();
    let cell = &mut result.cell;
    let flow = cell.inputs.remove(port);
    let b = &mut cell.board;
    let mut erase = BTreeSet::new();
    let mut p = flow.pin.p;
    while let Some(e) = b.get(p) {
        if !e.name.ends_with("transport-belt")
            || e.cargo != [flow.name.as_str()]
            || !erase.insert(p)
        {
            break;
        }
        p = p.step(e.d, 1);
    }
    if erase.is_empty()
        || cell
            .inputs
            .iter()
            .chain(&cell.outputs)
            .any(|f| erase.contains(&f.pin.p))
        || b.ports.iter().any(|(p, _, _)| erase.contains(p))
        || b.tunnels
            .iter()
            .any(|t| erase.contains(&t.a) || erase.contains(&t.b))
    {
        return None;
    }
    let mut owners = BTreeSet::new();
    let mut hands = Vec::new();
    for e in &b.entities {
        let Some(s) = e.stroke().filter(|s| erase.contains(&s.pickup.tile)) else {
            continue;
        };
        let receiver = b.get(s.drop.tile)?;
        if !receiver.attrs["tags"]["factorithm_node"].is_string() && receiver.recipe.is_empty() {
            return None;
        }
        if b.wires
            .iter()
            .any(|w| w[0] == b.occ[&e.pos] + 1 || w[2] == b.occ[&e.pos] + 1)
        {
            return None;
        }
        owners.insert(receiver.pos);
        hands.push(e.pos);
    }
    if owners.is_empty() || !count.is_multiple_of(owners.len()) {
        return None;
    }
    erase.extend(hands);
    b.remove_unwired(&erase);
    let per = count / owners.len();
    for _ in 0..per {
        for &owner in &owners {
            let receiver = b.get(owner)?;
            let mut candidates = Vec::new();
            let (lo, hi) = b.bounds();
            for d in [N, E, S, W] {
                let probe = Entity::new(&source.entity, P(0, 0), d, json!({}));
                let target = probe.ejection()?.tile;
                for edge in receiver
                    .tiles()
                    .filter(|&p| !receiver.tiles().any(|q| q == p.step(d, -1)))
                {
                    let at = edge - target;
                    if tiles(at, probe.size)
                        .any(|p| b.occ.contains_key(&p) || b.reserved.contains(&p))
                    {
                        continue;
                    }
                    let min = at - P(probe.size.0 / 2, probe.size.1 / 2);
                    let end = min + probe.size;
                    let width = hi.0.max(end.0) - lo.0.min(min.0);
                    let height = hi.1.max(end.1) - lo.1.min(min.1);
                    let offset = if d % 2 == 0 {
                        (at.0 - owner.0).abs()
                    } else {
                        (at.1 - owner.1).abs()
                    };
                    let cost = width * height + (width - height).abs() * (trial % 3) as i32;
                    candidates.push((cost, offset, d, at));
                }
            }
            let (_, _, d, p) = candidates.into_iter().min()?;
            put(b, source, p, d).ok()?;
        }
    }
    result.full = std::mem::take(&mut result.full)
        .into_iter()
        .filter(|&k| k != port)
        .map(|k| if k > port { k - 1 } else { k })
        .collect();
    result.finish().ok()
}

/// A recipe block can own previously wired inputs. Removing one service
/// port shifts every subsequent sink index while producer indices stay put.
pub(super) fn attach(b: &mut Builder, source: &Node, trial: usize) -> bool {
    let Some((item, &rate)) = source.outputs_s.first_key_value() else {
        return false;
    };
    if !data().drills.contains_key(&source.entity) {
        return false;
    }
    let Some(targets) = b.pending.get(item) else {
        return false;
    };
    if targets.is_empty() || (b.sum(targets) - rate).abs() > EPS {
        return false;
    }
    let mut edits = BTreeMap::new();
    let mut remaining = source.count as usize;
    let peak = rate * source.capacity_s / source.rate_s;
    for &ep in targets {
        let block = &b.g.blocks[ep.owner];
        let qty = b.g.sink(ep).rate;
        let need = (qty / peak - EPS).ceil().max(1.) as usize;
        if need > remaining
            || edits.contains_key(&ep.owner)
            || !block.forms.is_empty()
            || block.cell.services.is_empty()
        {
            return false;
        }
        let Some(unit) = supply(block, ep.port, source, need, trial) else {
            return false;
        };
        edits.insert(ep.owner, (ep.port, unit));
        remaining -= need;
    }
    if remaining != 0 {
        return false;
    }
    b.pending.remove(item);
    let renumber = |z: &mut Endpoint| {
        if let Some(&(removed, _)) = edits.get(&z.owner) {
            debug_assert_ne!(z.port, removed);
            if z.port > removed {
                z.port -= 1;
            }
        }
    };
    for (_, z) in &mut b.g.edges {
        renumber(z)
    }
    for z in b.pending.values_mut().flatten().chain(&mut b.g.external) {
        renumber(z)
    }
    for (i, (_, g)) in edits {
        b.g.blocks[i] = g;
    }
    true
}

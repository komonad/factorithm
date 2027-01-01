//! Stop a shared raw feed when the launchers already hold the cargo.
//! A belt is gated before its first pickup. The circuit tree can reuse
//! idle signal connectors without joining inventory or selection networks.
use super::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

pub(super) fn target(plan: &Plan) -> Option<(&str, &str, u64)> {
    let mut cargos = plan.nodes.iter().filter_map(|node| {
        if node.entity != crate::contacts::warehouse::SILO {
            return None;
        }
        let cargo = node.details.get("cargo")?.as_object()?;
        if cargo.len() != 1 {
            return None;
        }
        let (k, n) = cargo.iter().next()?;
        Some((node.id.as_str(), k.as_str(), n.as_u64()?))
    });
    let first = cargos.next()?;
    (cargos.next().is_none() && first.2 > 0).then_some(first)
}

fn entry(b: &Board, source: P) -> Option<usize> {
    let mut tile = source.step(E, 1);
    let mut seen = BTreeSet::new();
    while seen.insert(tile) {
        let id = *b.occ.get(&tile)?;
        let e = &b.entities[id];
        if ground(e) {
            return Some(id);
        }
        if !e.name.ends_with("underground-belt") || e.attrs["type"] != "input" {
            return None;
        }
        let tunnel = b
            .tunnels
            .iter()
            .find(|t| t.a == tile && t.d == e.d && t.layer != 3)?;
        tile = tunnel.b.step(e.d, 1);
    }
    None
}

fn connect(
    b: &Board,
    required: &BTreeSet<usize>,
    color: usize,
) -> Option<(Vec<(usize, usize)>, Vec<usize>)> {
    let mut busy = BTreeSet::new();
    for &[a, i, z, j] in &b.wires {
        for (id, connector) in [(a - 1, i), (z - 1, j)] {
            if connector == color || !b.entities[id].is_pole() {
                busy.insert(id);
            }
        }
    }
    if !busy.is_disjoint(required) {
        return None;
    }
    let mut ranges = vec![0.; b.entities.len()];
    let mut bins = BTreeMap::<(i32, i32), Vec<usize>>::new();
    let mut extra = BTreeSet::new();
    let step = BELT_REACH as i32;
    let sector = |p: P| (p.0.div_euclid(step), p.1.div_euclid(step));
    for (i, e) in b.entities.iter().enumerate() {
        if busy.contains(&i) {
            continue;
        }
        if required.contains(&i) {
            ranges[i] = BELT_REACH;
        } else if e.is_pole() {
            ranges[i] = crate::power::wire_reach(e)?;
        } else if (ground(e) || e.name.ends_with("inserter"))
            && e.attrs.get("control_behavior").is_none()
        {
            ranges[i] = BELT_REACH;
            extra.insert(i);
        } else {
            continue;
        }
        bins.entry(sector(e.pos)).or_default().push(i);
    }
    let mut connected = BTreeSet::from([*required.first()?]);
    let mut edges = Vec::new();
    while !required.is_subset(&connected) {
        let mut pending = BinaryHeap::new();
        for &i in &connected {
            pending.push(Reverse((0usize, i, i)));
        }
        let mut parent = vec![usize::MAX; b.entities.len()];
        let mut found = loop {
            let Reverse((cost, id, prev)) = pending.pop()?;
            if parent[id] != usize::MAX {
                continue;
            }
            parent[id] = prev;
            if required.contains(&id) && !connected.contains(&id) {
                break id;
            }
            let e = &b.entities[id];
            let (x, y) = sector(e.pos);
            let span = ((ranges[id] + 1.) / BELT_REACH).ceil() as i32;
            for dx in -span..=span {
                for dy in -span..=span {
                    if let Some(neighbors) = bins.get(&(x + dx, y + dy)) {
                        for &j in neighbors {
                            if parent[j] != usize::MAX || connected.contains(&j) {
                                continue;
                            }
                            let gap = distance(e, &b.entities[j]);
                            if gap > ranges[id].min(ranges[j]) {
                                continue;
                            }
                            let toll = if extra.contains(&j) { 200 } else { 25 };
                            pending.push(Reverse((cost + toll + gap.ceil() as usize, j, id)));
                        }
                    }
                }
            }
        };
        while connected.insert(found) {
            let next = parent[found];
            edges.push((next, found));
            found = next;
        }
    }
    Some((edges, connected.intersection(&extra).copied().collect()))
}

pub(super) fn install(b: &mut Board, plan: &Plan) -> Answer<Value> {
    let (node, product, batch) = target(plan).ok_or("需要独立的轨道交付目标")?;
    let sensors = b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.attrs["tags"]["factorithm_node"] == node)
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let mut gates = Vec::new();
    let mut inputs = BTreeSet::new();
    for (at, name, out) in &b.ports {
        if *out || data().is_fluid(name) {
            continue;
        }
        let inlet = entry(b, *at).ok_or_else(|| format!("进料端 {at:?} 没有可控带段"))?;
        gates.push(inlet);
        inputs.insert(name.clone());
    }
    if inputs.len() != 1 || gates.is_empty() || sensors.is_empty() {
        return Err("货物控制需要一个固体原料种类和发射井".into());
    }
    let required = sensors.iter().chain(&gates).copied().collect();
    let (color, (edges, relay)) = [2, 1]
        .into_iter()
        .find_map(|k| connect(b, &required, k).map(|r| (k, r)))
        .ok_or("发射井到进料口缺少连贯的信号线路")?;
    let full = cargo_cutoff(sensors.len(), batch);
    for &i in &sensors {
        b.entities[i].attrs["control_behavior"] = json!({"read_contents":true});
    }
    for &i in &gates {
        b.entities[i].attrs["control_behavior"] = json!({"circuit_enabled":true,
            "circuit_condition":{"first_signal":{"name":product},"comparator":"<","constant":full}});
    }
    for &i in &relay {
        b.entities[i].attrs["control_behavior"] =
            json!({"circuit_enabled":false,"circuit_read_hand_contents":false});
    }
    for &(from, to) in &edges {
        b.wire(from, to, color);
    }
    let positions = |ids: &[usize]| {
        ids.iter()
            .map(|&i| b.entities[i].center())
            .collect::<Vec<_>>()
    };
    Ok(
        json!({"installed":true,"product":product,"feed":inputs.first(),"threshold":full,
        "gates":positions(&gates),"sensors":positions(&sensors),"wire_count":edges.len(),
        "wire":if color==2{"green"}else{"red"}}),
    )
}

// The last half load can arrive from the material already in flight.
fn cargo_cutoff(count: usize, batch: u64) -> u64 {
    (count as u64)
        .saturating_mul(batch)
        .saturating_sub(batch / 2)
        .clamp(1, i32::MAX as u64)
}

//! Trace a fluid through surface faces, paired underground pipes and shared
//! equipment boxes. A device label alone does not establish a connection.
use super::*;
use crate::board::{Board, Entity, E, FLUID, N, P, S, W};
use std::collections::BTreeMap;

pub(super) fn check(b: &Board, plan: &crate::plan::Plan) -> Answer<()> {
    let mut fluids = BTreeSet::new();
    for n in &plan.nodes {
        fluids.extend(
            n.inputs_s
                .keys()
                .chain(n.outputs_s.keys())
                .filter(|k| crate::catalog::data().is_fluid(k)),
        );
    }
    for fluid in fluids {
        trace(b, &plan.nodes, fluid)?;
    }
    Ok(())
}

fn trace(b: &Board, nodes: &[Node], fluid: &str) -> Answer<()> {
    let mut faces = BTreeMap::new();
    let mut outputs = BTreeSet::new();
    let mut inputs = BTreeSet::new();
    let mut checked = BTreeSet::new();
    for (i, e) in b.entities.iter().enumerate() {
        let mut terminal = |out: bool| {
            if out {
                outputs.insert(i);
            } else {
                inputs.insert(i);
            }
        };
        if let Some(node) = nodes
            .iter()
            .find(|n| e.attrs["tags"]["factorithm_node"] == n.id)
        {
            if !node.inputs_s.contains_key(fluid) && !node.outputs_s.contains_key(fluid) {
                continue;
            }
            checked.insert(i);
            terminal(node.outputs_s.contains_key(fluid));
            for (tile, d, k) in node.ports(e) {
                if k == fluid {
                    faces.insert((tile.step(d, -1), d), i);
                }
            }
        } else if !e.recipe.is_empty() {
            for s in e.sockets()?.into_iter().filter(|s| s.fluid == fluid) {
                terminal(!s.inlet);
                let d = s.direction;
                faces.insert(((e.pos + P(s.dx, s.dy)).step(d, -1), d), i);
            }
        } else if matches!(e.name.as_str(), "pipe" | "pipe-to-ground" | FLUID) {
            if e.name == FLUID {
                if e.attrs["infinity_settings"]["name"] != fluid {
                    continue;
                }
                terminal(e.attrs["infinity_settings"]["mode"] != "at-most");
            }
            for d in [N, E, S, W] {
                if crate::pipeline::faces(e, d) {
                    faces.insert((e.pos, d), i);
                }
            }
        } else if e.name == "pump" {
            let back = if matches!(e.d, N | W) {
                e.pos
            } else {
                e.pos.step(e.d, -1)
            };
            faces.insert((back, e.d ^ 2), i);
            faces.insert((back.step(e.d, 1), e.d), i);
        } else if e.name == "storage-tank" {
            for tile in crate::heat::regulator::sockets(e.pos, e.d) {
                let d = match tile - e.pos {
                    P(2, _) => E,
                    P(-2, _) => W,
                    P(_, 2) => S,
                    _ => N,
                };
                faces.insert((tile.step(d, -1), d), i);
            }
        }
    }
    let mut edges = vec![Vec::new(); b.entities.len()];
    for (&(p, d), &index) in &faces {
        if let Some(&other) = faces.get(&(p.step(d, 1), d ^ 2)) {
            edges[index].push(other);
        }
    }
    for t in b.tunnels.iter().filter(|t| t.layer == 3) {
        if let (Some(&i), Some(&j)) = (b.occ.get(&t.a), b.occ.get(&t.b)) {
            edges[i].push(j);
            edges[j].push(i);
        }
    }
    let mut seen = BTreeSet::new();
    let name = |e: &Entity| format!("{} {:?}", e.name, e.pos);
    for i in checked {
        if seen.contains(&i) {
            continue;
        }
        let mut pending = vec![i];
        let mut supplied = false;
        let mut consumed = false;
        while let Some(j) = pending.pop() {
            if !seen.insert(j) {
                continue;
            }
            supplied |= outputs.contains(&j);
            consumed |= inputs.contains(&j);
            pending.extend(edges[j].iter().copied());
        }
        if !supplied || !consumed {
            return Err(format!(
                "{} 的 {fluid} 管网缺少{}",
                name(&b.entities[i]),
                if supplied { "接收端" } else { "供应端" }
            ));
        }
    }
    Ok(())
}

pub(crate) fn heat_ports(e: &Entity) -> Vec<(P, u8)> {
    let Some(ports) = data()
        .power
        .get(&e.name)
        .and_then(|t| t["connections"].as_array())
    else {
        return vec![];
    };
    let (cx, cy) = e.center();
    ports
        .iter()
        .map(|p| {
            let mut x = p["position"][0].as_f64().unwrap();
            let mut y = p["position"][1].as_f64().unwrap();
            for _ in 0..e.d {
                (x, y) = (-y, x)
            }
            let d = (p["direction"].as_u64().unwrap() as u8 / 4 + e.d) % 4;
            (P((cx + x).floor() as i32, (cy + y).floor() as i32), d)
        })
        .collect()
}

pub(crate) fn heat_network(b: &Board) -> Answer<()> {
    let mut faces = BTreeMap::new();
    let mut hot = BTreeSet::new();
    let mut cold = BTreeSet::new();
    for (i, e) in b.entities.iter().enumerate() {
        if e.name != crate::board::HEAT && !e.attrs["tags"]["factorithm_node"].is_string() {
            continue;
        }
        let ports = heat_ports(e);
        if ports.is_empty() {
            continue;
        }
        for p in ports {
            faces.insert(p, i);
        }
        match e.name.as_str() {
            "heat-exchanger" => {
                cold.insert(i);
            }
            "nuclear-reactor" | "heating-tower" => {
                hot.insert(i);
            }
            _ => (),
        }
    }
    if cold.is_empty() && hot.is_empty() {
        return Ok(());
    }
    let mut adj = BTreeMap::<usize, Vec<usize>>::new();
    for (&(p, d), &i) in &faces {
        if let Some(&j) = faces.get(&(p.step(d, 1), d ^ 2)) {
            adj.entry(i).or_default().push(j);
        }
    }
    let mut seen = BTreeSet::new();
    for &i in cold.iter().chain(&hot) {
        if seen.contains(&i) {
            continue;
        }
        let mut stack = vec![i];
        let mut source = false;
        let mut sink = false;
        while let Some(j) = stack.pop() {
            if !seen.insert(j) {
                continue;
            }
            source |= hot.contains(&j);
            sink |= cold.contains(&j);
            stack.extend(adj.get(&j).into_iter().flatten().copied());
        }
        if !source || !sink {
            let e = &b.entities[i];
            return Err(format!(
                "{} {:?} 的热网缺少{}",
                e.name,
                e.pos,
                if source { "换热器" } else { "热源" }
            ));
        }
    }
    Ok(())
}

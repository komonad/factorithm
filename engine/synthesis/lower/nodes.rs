//! Compile material and utility ports from the same device populations used by the balance.
use super::*;
use crate::plan::nodes::{self as rules, Node};

mod consumers;
mod contact;
mod electric;
mod mining;

#[derive(Default)]
pub(super) struct Local {
    ready: BTreeMap<String, Vec<Endpoint>>,
    drills: Vec<Node>,
}

pub(super) fn place(b: &mut Builder, job: &Job, plan: &Plan, trial: usize) -> Answer<Local> {
    let mut supplies = Local::default();
    if plan.nodes.is_empty() {
        return Ok(supplies);
    }
    let mut units = Vec::new();
    let mut power = Vec::new();
    let mut solar = Vec::new();
    let mut pumps = Vec::new();
    let mut disposal = Vec::new();
    let mut drills = Vec::new();
    for n in &plan.nodes {
        if i64::from(n.count) > crate::fabric::GRID_TILES {
            return Err(format!("{} 数量超出单区容量", n.entity));
        }
        let d = &rules::data().devices[&n.entity];
        match d.kind.as_str() {
            "mining-drill" => drills.push(n),
            "offshore-pump" => pumps.push(n),
            "lab" | "rocket-silo" => consumers::groups(&mut units, job, plan, n, trial)?,
            "inserter" => disposal.push(n),
            "generator" | "boiler" | "reactor" => power.push(n),
            "solar-panel" | "accumulator" => solar.push(n),
            _ => return Err(format!("{} 缺少空间端口", n.entity)),
        }
    }
    let intake = if pumps.len() == 1
        && pumps[0].count == 1
        && pumps[0].outputs_s.contains_key("water")
        && power.iter().any(|n| n.inputs_s.contains_key("water"))
        && !plan.outputs_s.contains_key("water")
        && !plan
            .processes
            .iter()
            .any(|op| op.inputs.contains_key("water"))
    {
        pumps.pop()
    } else {
        None
    };
    for pump in pumps {
        mining::pumps(&mut units, pump)?;
    }
    for n in disposal {
        if trial % 4 != 3 && consumers::shore(&mut units, plan, n, trial)? {
            continue;
        }
        consumers::lava(&mut units, n)?;
    }
    if !power.is_empty() {
        electric::steam(&mut units, job, &power, intake, trial)?;
    }
    for n in drills {
        if trial % 4 != 3 && contact::receivers(&mut units, n, trial) {
            continue;
        }
        if n.inputs_s.is_empty()
            && n.outputs_s.len() == 1
            && n.outputs_s.keys().all(|k| !data().is_fluid(k))
        {
            supplies.drills.push(n.clone());
        } else {
            mining::drills(&mut units, job, n, trial)?;
        }
    }
    if !solar.is_empty() {
        electric::solar(&mut units, job, &solar, trial)?;
    }
    for mut block in units {
        // A shore tile is part of the cell's placement envelope even though
        // the construction string only contains its neighbouring device.
        for &p in &block.cell.board.reserved {
            let end = block.cell.origin + block.cell.size;
            block.cell.origin = P(block.cell.origin.0.min(p.0), block.cell.origin.1.min(p.1));
            block.cell.size = P(end.0.max(p.0 + 1), end.1.max(p.1 + 1)) - block.cell.origin;
        }
        let owner = b.add(block, true);
        for (port, f) in b.g.blocks[owner].cell.outputs.iter().enumerate() {
            supplies
                .ready
                .entry(f.name.clone())
                .or_default()
                .push(Endpoint { owner, port });
        }
    }
    Ok(supplies)
}

pub(super) fn distribute(b: &mut Builder, mut local: Local, job: &Job, trial: usize) -> Answer<()> {
    for n in local.drills {
        if trial % 4 != 3 && contact::attach(b, &n, trial) {
            continue;
        }
        let mut blocks = Vec::new();
        mining::drills(&mut blocks, job, &n, trial)?;
        for block in blocks {
            let owner = b.add(block, false);
            for (port, f) in b.g.blocks[owner].cell.outputs.iter().enumerate() {
                local
                    .ready
                    .entry(f.name.clone())
                    .or_default()
                    .push(Endpoint { owner, port });
            }
        }
    }
    for (k, sources) in local.ready {
        let requests = b
            .pending
            .remove(&k)
            .ok_or_else(|| format!("{k} 缺少接收口"))?;
        allocate(b, &k, sources, requests)?;
    }
    Ok(())
}

// Match whole receiver branches to a drill bank first. Only a branch
// straddling two supply budgets needs a merge. All edges stay internal.
fn allocate(
    b: &mut Builder,
    k: &str,
    mut sources: Vec<Endpoint>,
    mut requests: Vec<Endpoint>,
) -> Answer<()> {
    let draw = b.sum(&requests);
    let supply = sources.iter().map(|&e| b.g.source(e).rate).sum::<f64>();
    if (supply - draw).abs() > EPS {
        return Err(format!("{k} 图内供需不平衡 · {supply} / {draw}"));
    }
    let peak = |src: Endpoint| {
        let cell = &b.g.blocks[src.owner].cell;
        let nominal = b.g.source(src).rate;
        let capacity = cell
            .board
            .entities
            .iter()
            .filter_map(|e| e.attrs["tags"]["output_per_second"].as_f64())
            .sum::<f64>();
        nominal.max(capacity.min(data().belt_rate(k) * 0.5))
    };
    sources.sort_by(|&a, &z| peak(a).total_cmp(&peak(z)));
    let mut limits = sources.iter().map(|&p| peak(p)).collect::<Vec<_>>();
    requests.sort_by(|&a, &z| b.g.sink(z).rate.total_cmp(&b.g.sink(a).rate));
    let mut groups = vec![Vec::new(); sources.len()];
    let mut matched = true;
    for &request in &requests {
        let q = b.g.sink(request).rate;
        let Some((i, _)) = limits
            .iter()
            .enumerate()
            .filter(|&(_, &v)| v + EPS >= q)
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
        else {
            matched = false;
            break;
        };
        groups[i].push(request);
        limits[i] -= q;
    }
    if matched && groups.iter().all(|v| !v.is_empty()) {
        for (src, group) in sources.into_iter().zip(groups) {
            let amount = b.sum(&group);
            let cell = &mut b.g.blocks[src.owner].cell;
            cell.outputs[src.port].rate = amount;
            let count = cell
                .board
                .entities
                .iter()
                .filter(|e| e.attrs["tags"]["product"] == k)
                .count();
            for e in &mut cell.board.entities {
                if e.attrs["tags"]["product"] == k && count > 0 {
                    e.attrs["tags"]["assigned_share"] = json!(amount / draw / count as f64);
                }
            }
            b.split_to(src, &group)?;
        }
        return Ok(());
    }
    for src in sources {
        let mut budget = b.g.source(src).rate;
        let mut assigned = Vec::new();
        while budget > EPS {
            let index = requests
                .iter()
                .position(|&z| b.g.sink(z).rate <= budget + EPS)
                .unwrap_or(0);
            if requests.is_empty() {
                return Err(format!("{k} 缺少内部分配目标"));
            }
            let dst = requests.remove(index);
            let q = b.g.sink(dst).rate;
            if q <= budget + EPS {
                assigned.push(dst);
                budget -= q;
            } else {
                let mut block = junction(k, &[budget, q - budget], false)?;
                // Pool two feeds before a side load can select just one lane.
                block.details["provider"] = json!(usize::from(budget < q - budget));
                let owner = b.add(block, false);
                b.g.edges.push((Endpoint { owner, port: 0 }, dst));
                assigned.push(Endpoint { owner, port: 0 });
                requests.push(Endpoint { owner, port: 1 });
                budget = 0.;
            }
        }
        if assigned.is_empty() {
            return Err(format!("{k} 供给口没有去向"));
        }
        b.split_to(src, &assigned)?;
    }
    if !requests.is_empty() {
        return Err(format!("{k} 存在未分配支路"));
    }
    Ok(())
}

fn put(b: &mut Board, n: &Node, p: P, d: u8) -> Answer<usize> {
    let mut attrs = json!({"tags":{"factorithm_node":n.id}});
    let device = &rules::data().devices[&n.entity];
    if device.kind == "mining-drill" {
        if let Some((item, &rate)) = n.outputs_s.first_key_value() {
            attrs["tags"]["product"] = json!(item);
            attrs["tags"]["output_per_second"] = json!(rate / n.rate_s * n.capacity_s);
        }
    }
    if device.burner && matches!(device.kind.as_str(), "reactor" | "boiler") {
        if let Some((k, &rate)) = n
            .inputs_s
            .iter()
            .find(|(k, _)| !data().is_fluid(k) && !rules::utility(k))
        {
            // Cover a cold feeder's first swing and one mining cycle.
            let seed =
                ((rate * 4. / f64::from(n.count)).ceil().max(1.) as usize).min(data().stack(k));
            attrs["items"] = json!([{"id":{"name":k,"quality":"normal"},"items":{"in_inventory":[{"inventory":1,"stack":0,"count":seed}]}}]);
        }
    }
    let total = n.productivity_modules + n.speed_modules;
    if total > 0 {
        let inventory = rules::data().devices[&n.entity]
            .module_inventory
            .ok_or_else(|| format!("{} 没有插件库存", n.entity))?;
        attrs["items"] = json!(modules(n.productivity_modules, total, inventory));
    }
    let index = b.add(&n.entity, p, d, attrs)?;
    b.entities[index].attrs["quality"] = json!(n.quality);
    if n.details["tile"].is_string() {
        let wet = n.terrain(&b.entities[index]);
        if let Some(shore) = rules::data()
            .shore
            .values()
            .find(|v| n.details["tile"] == v.tile)
        {
            let mask = shore.blocked_layers();
            if mask != 0 {
                b.tunnel_barriers.extend(wet.iter().map(|&p| (p, mask)));
            }
        }
        b.reserved.extend(wet);
    }
    for (pos, dir, fluid) in n.ports(&b.entities[index]) {
        b.openings.insert(pos, fluid.clone());
        b.faces.push((pos, dir, fluid));
    }
    Ok(index)
}

fn hand(job: &Job, k: &str, rate: f64, feed: bool) -> Answer<&'static str> {
    ["inserter", "fast-inserter", BULK]
        .into_iter()
        .filter(|a| job.inserters.contains(a))
        .find(|a| {
            let batch = crate::inserters::hand_capacity(a).min(data().stack(k));
            crate::inserters::belt_service_at(a, false, feed, batch) * 0.95 >= rate
        })
        .ok_or_else(|| format!("没有可搬运 {k} {rate:.3}/s 的机械臂"))
}

/// Eastbound supply tracks end at the last pickup after solving the
/// contact positions. The entrance remains available to the global router.
fn finish_bank(mut group: Block) -> Answer<Block> {
    let b = &mut group.cell.board;
    crate::inserters::bank(b);
    let last = b
        .entities
        .iter()
        .filter_map(|e| e.stroke().map(|s| s.pickup.tile))
        .fold(BTreeMap::<i32, i32>::new(), |mut map, p| {
            map.entry(p.1)
                .and_modify(|x| *x = (*x).max(p.0))
                .or_insert(p.0);
            map
        });
    let mut remove = BTreeSet::new();
    for f in &group.cell.inputs {
        let P(start, y) = f.pin.p;
        let Some(&end) = last.get(&y) else { continue };
        let mut at = P(end.max(start) + 1, y);
        while b.get(at).is_some_and(|e| {
            e.d == E && e.cargo.contains(&f.name) && BeltTier::by_name(&e.name).is_some()
        }) {
            remove.insert(at);
            at = at.step(E, 1);
        }
    }
    b.remove_unwired(&remove);
    group.finish()
}

fn straight(b: &mut Board, k: &str, x0: i32, x1: i32, y: i32) -> Answer<Pin> {
    for x in x0..=x1 {
        b.belt(P(x, y), E)?;
        b.tag(P(x, y), k);
    }
    Ok(Pin::new(P(x0, y), E))
}

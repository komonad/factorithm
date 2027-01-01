//! Place closed processes on the faces of the receiving inventory.
//! A transfer occupies a contact on each body. The assembly signal
//! originates at the consumers, separate from the stock used for sorting.
use super::*;
use crate::inserters::{hand_capacity, throughput};
use crate::salvage::overflow::stock::{self as planner, Form, Group, Port, Program};
use crate::salvage::{dispatch::Intake, Role};
use std::sync::Arc;

pub(super) fn bias(b: &mut Board, p: P, offset: impl IntoIterator<Item = (String, i32)>) -> Answer<usize> {
    let filters=offset.into_iter().enumerate().map(|(i,(item,count))|
        json!({"index":i+1,"name":item,"quality":"normal","comparator":"=","count":count})).collect::<Vec<_>>();
    b.add(
        "constant-combinator",
        p,
        N,
        json!({"control_behavior":{"sections":{"sections":[{"index":1,"filters":filters}]}}}),
    )
}

fn pass(
    b: &mut Board,
    id: usize,
    flows: &Rates,
    demand: &Rates,
    stop: &str,
    steady: &Rates,
) -> Answer<()> {
    let hand = hand_capacity(STACK);
    let supply = throughput(STACK, "direct");
    let db = crate::catalog::data();
    let mut heavy = flows
        .iter()
        .filter(|(k, q)| {
            !demand.contains_key(*k)
                && **q > supply / hand as f64
                && db
                    .cargo
                    .get(*k)
                    .is_some_and(|c| c.weight * hand as f64 > db.rocket.weight as f64 / 100.)
        })
        .map(|(k, q)| (k, db.cargo.get(k).map_or(0., |v| v.weight) * q))
        .collect::<Vec<_>>();
    heavy.sort_by(|a, b| b.1.total_cmp(&a.1));
    let total = flows.values().sum::<f64>();
    if total > 9. * supply + EPS {
        return Err("共用库存之间的流量超出可用边长".into());
    }
    let active = (total / supply).ceil() as usize;
    heavy.truncate(9usize.saturating_sub(active));
    let offsets = || {
        flows
            .keys()
            .map(|k| {
                let batch = if !steady.contains_key(k) {
                    3 * hand_capacity(BULK)
                } else if let Some(q)=demand.get(k).filter(|q|**q>supply/2.) {
                    // A group of parallel intakes can arrive in the same
                    // tick. Protect a single simultaneous pickup from spills.
                    hand*(*q/(0.9*supply)).ceil() as usize
                } else if demand.contains_key(k) {
                    hand_capacity(BULK)
                } else {
                    (hand / 2).saturating_sub(1)
                };
                (k.clone(), -(batch as i32))
            })
            .chain(std::iter::once((stop.to_string(), -i32::MAX)))
    };
    for (rows, site) in [(-4..1, -5), (1..5, 5)] {
        let mask = bias(b, P(5, site), offsets())?;
        for y in rows {
            let at = P(5, y);
            if let Some((item, _)) = heavy.get((y + 4) as usize) {
                b.add(STACK, at, W, filter(item))?;
                b.tag(at, item);
            } else {
                let arm = b.add(
                    STACK,
                    at,
                    W,
                    json!({"use_filters":true,"control_behavior":{"circuit_set_filters":true}}),
                )?;
                b.wire(id, arm, 1);
                b.wire(mask, arm, 2);
                for k in flows.keys() {
                    b.tag(at, k);
                }
            }
        }
    }
    Ok(())
}

/// Stop the raw intakes before a blocked residue path fills the common
/// stock. The red input carries demand at the production face. The green
/// input samples the residual stock and independent return-bin alarms.
fn interlock(
    b: &mut Board,
    primary: usize,
    secondary: usize,
    stop: &str,
    peak: &Rates,
) -> Answer<()> {
    let enable = json!({"type":"virtual","name":"signal-check"});
    let red = json!({"red":true,"green":false});
    let green = json!({"red":false,"green":true});
    let mut conditions = vec![
        json!({"first_signal":{"name":stop},"constant":hand_capacity(STACK),
        "comparator":"<","compare_type":"and","first_signal_networks":red}),
        json!({"first_signal":{"type":"virtual","name":"signal-red"},"constant":0,
        "comparator":"=","compare_type":"and","first_signal_networks":green}),
    ];
    let db = crate::catalog::data();
    for (k, q) in peak {
        let Some(item) = db.cargo.get(k) else {
            continue;
        };
        let cycle = hand_capacity(STACK) as f64 / throughput(STACK, "direct");
        let transit = 2. * hand_capacity(STACK) as f64 + q * cycle * 3.;
        let stock = (0.4 * db.rocket.weight as f64 / item.weight).floor();
        let cap = transit.floor().min(stock).max(hand_capacity(STACK) as f64);
        conditions.push(json!({"first_signal":{"name":k},"constant":cap as usize,
            "comparator":"<","compare_type":"and","first_signal_networks":green}));
    }
    let id=b.add("decider-combinator",P(5,7),N,json!({"control_behavior":{"decider_conditions":{
        "conditions":conditions,"outputs":[{"signal":enable,"copy_count_from_input":false,"constant":1}]}}}))?;
    b.wire(primary, id, 1);
    b.wire(secondary, id, 2);
    b.wires.push([id + 1, 3, primary + 1, 1]);
    for e in &mut b.entities {
        let test = &e.attrs["control_behavior"]["circuit_condition"];
        if e.name == BULK && test["first_signal"]["name"] == stop && test["comparator"] == "<" {
            e.attrs["control_behavior"]["circuit_condition"] =
                json!({"first_signal":enable,"constant":0,"comparator":">"});
        }
    }
    Ok(())
}

fn connect(b: &mut Board, mut ids: Vec<usize>) -> Answer<()> {
    let Some(first) = ids.pop() else {
        return Ok(());
    };
    let mut tree = vec![first];
    while !ids.is_empty() {
        let (dist, u, j) = tree
            .iter()
            .flat_map(|&u| ids.iter().enumerate().map(move |(j, &v)| (u, j, v)))
            .map(|(u, j, v)| (b.entities[u].pos.square(b.entities[v].pos), u, j))
            .min()
            .unwrap();
        if dist > 81 {
            return Err("共用库存的合成机信号距离超限".into());
        }
        let v = ids.remove(j);
        b.wire(u, v, 1);
        tree.push(v);
    }
    Ok(())
}

fn receive(b: &mut Board, op: &Form, slot: usize) -> Answer<()> {
    let x = if slot == 0 { -3 } else { 4 };
    let mut e = Entity::new(
        &op.machine,
        P(x, 7),
        N,
        json!({"control_behavior":{"read_contents":true,"include_in_crafting":false}}),
    );
    e.recovery = Some(op.dispatch());
    e.recipe = op.recipe.clone();
    e.cargo.push(op.contract.product.clone());
    if op.speed > 0 {
        e.attrs["items"] = json!(modules(0, op.speed, 4));
    }
    b.insert(e)?;
    let arm = if slot == 0 { BULK } else { STACK };
    for i in (x - 1).max(-4)..=(x + 1).min(4) {
        b.add(arm, P(i, 5), N, json!({}))?;
        for k in op.contract.fresh_s.keys() {
            b.tag(P(i, 5), k);
        }
    }
    let (p, d) = if slot == 0 {
        (P(-1, 6), W)
    } else {
        (P(2, 7), E)
    };
    b.add(BULK, p, d, json!({}))?;
    b.tag(p, &op.contract.product);
    Ok(())
}

fn draw(b: &mut Board, x: i32, spec: &Port, settings: &Map<usize>, overflow: bool) -> Answer<()> {
    let filters = spec
        .items
        .iter()
        .enumerate()
        .map(|(i, k)| json!({"index":i+1,"name":k,"quality":"normal","comparator":"="}))
        .collect::<Vec<_>>();
    let p = P(x, 5);
    let mut attrs = json!({"use_filters":true,"filters":filters});
    let k = &spec.items[0];
    if let Some(&batch) = settings.get(k) {
        if spec.items.len() != 1 {
            return Err("库存信号控制需要独立的物料取料臂".into());
        }
        let threshold = if overflow { hand_capacity(BULK) } else { batch };
        attrs["control_behavior"] = json!({"circuit_enabled":true,"circuit_condition":{"first_signal":{"name":k},"comparator":">","constant":threshold}});
    }
    b.add(spec.arm, p, N, attrs)?;
    for k in &spec.items {
        b.tag(p, k);
    }
    Ok(())
}

pub(super) fn reactor(b: &mut Board, p: P, d: u8, mirrored: bool, slots: usize) -> Answer<usize> {
    Machine {
        pos: p,
        direction: d,
        mirrored,
    }
    .install(b, slots)
}

/// The two fresh intakes use separate drop tiles. The receiver ejects
/// into a short return path that remains operable without a fresh supply.
fn terminal(b: &mut Board, x: i32, g: &Group, settings: &Map<usize>, slots: usize) -> Answer<()> {
    for j in [1, 3] {
        let id = reactor(b, P(x + j, 8), S, j == 3, slots)?;
        let count = g.ports[(j - 1) as usize..=j as usize]
            .iter()
            .flatten()
            .count();
        if count > 0 {
            let feed = g.rate * count as f64 / g.arms as f64;
            b.entities[id].recovery = Some(Arc::new(Role::Intake(Intake {
                feed_s: feed,
                peak_s: feed,
                arms: count as i32,
                hand_s: g.capacity,
            })));
        }
    }
    reactor(b, P(x + 3, 11), W, false, slots)?;
    let stock = crate::contacts::storage::working_stock(
        g.returning
            .iter()
            .map(|k| (k.as_str(), 2 * hand_capacity(STACK))),
    );
    let bin = b.add("steel-chest", P(x, 11), N, stock)?;
    if g.stacked {
        let arm = b.add(
            STACK,
            P(x, 10),
            S,
            json!({"use_filters":true,"control_behavior":{"circuit_set_filters":true}}),
        )?;
        let mask = bias(
            b,
            P(x, 5),
            g.returning
                .iter()
                .map(|k| (k.clone(), 1 - hand_capacity(STACK) as i32)),
        )?;
        b.wire(bin, arm, 1);
        b.wire(mask, arm, 2);
    } else {
        b.add(BULK, P(x, 10), S, json!({}))?;
    }
    for (j, port) in g.ports.iter().enumerate() {
        let Some(port) = port else { continue };
        if !(-4..=4).contains(&(x + j as i32)) {
            return Err("回收机取料位置超出库存范围".into());
        }
        draw(
            b,
            x + j as i32,
            port,
            settings,
            j < 2 && g.separate.is_some(),
        )?;
    }
    Ok(())
}

fn rotate(b: &mut Board, turns: u8) -> P {
    let mut origin = P::default();
    for _ in 0..turns {
        b.rotate_cw();
        origin = origin.rotate_cw();
    }
    P::default() - origin
}

fn place_returns(b: &mut Board, hub: usize, program: &Program, job: &Job) -> Answer<()> {
    let center = b.entities[hub].pos;
    let mut signal = Vec::new();
    if !program.forms.is_empty() {
        let mut work = Board::default();
        reactor(&mut work, P(1, 7), N, false, program.reverse_slots)?;
        for (i, f) in program.forms.iter().enumerate() {
            receive(&mut work, f, i)?;
        }
        for x in [-4, -1, 2] {
            work.beacon(P(x, 10))?;
        }
        let off = rotate(&mut work, 2);
        let lo = b.entities.len();
        b.append(&work, center + off)?;
        signal.extend((lo..b.entities.len()).filter(|&i| !b.entities[i].recipe.is_empty()));
    }
    let slots = job.rules().machines["recycler"].slots;
    for (j, groups) in program.groups.chunks(2).enumerate() {
        let mut side = Board::default();
        let separate = groups.iter().find_map(|g| g.separate.as_ref());
        if let Some(port) = separate {
            if groups.iter().filter(|g| g.separate.is_some()).count() != 1 {
                return Err("库存回流端面宽度不足".into());
            }
            reactor(&mut side, P(0, 8), S, false, slots)?;
            reactor(&mut side, P(0, 12), N, false, slots)?;
            draw(&mut side, -1, port, &program.guards, false)?;
        }
        let left = if separate.is_some() { -6 } else { -4 };
        let mut spill = None;
        let mut alerts = Vec::new();
        for (g, x) in groups.iter().zip([left, 1]) {
            terminal(&mut side, x, g, &program.guards, slots)?;
            if g.stacked && x == left {
                let receiver = side.occ[&P(x, 11)];
                let burst=g.returning.iter().filter_map(|k|job.rules().inventory_stack(k)).min().unwrap_or(hand_capacity(STACK));
                let alarm=side.add("decider-combinator",P(x+4,8),N,json!({
                    "control_behavior":{"decider_conditions":{
                        "conditions":[{"first_signal":{"type":"virtual","name":"signal-anything"},
                            "constant":burst*2,"comparator":">","compare_type":"and"}],
                        "outputs":[{"signal":{"type":"virtual","name":"signal-red"},"copy_count_from_input":false}]
                    }}}))?;
                side.wire(receiver, alarm, 1);
                alerts.push(alarm);
            }
            if g.separate.is_some() {
                spill = Some(side.occ[&P(x + 1, 5)]);
            }
        }
        if separate.is_some() {
            for x in [-5, 3, 6] {
                side.beacon(P(x, 13))?;
            }
            side.beacon(P(-1, 15))?;
        } else {
            for x in [-3, 0, 3] {
                side.beacon(P(x, 13))?;
            }
        }
        let offset = rotate(&mut side, if j == 0 { 0 } else { 3 });
        let first = b.entities.len();
        b.append(&side, center + offset)?;
        for i in alerts {
            b.wires.push([first + i + 1, 4, hub + 1, 2]);
        }
        for i in first..b.entities.len() {
            if b.entities[i].attrs["control_behavior"]["circuit_enabled"] != true {
                continue;
            }
            if spill == Some(i - first) {
                b.wire(hub, i, 1);
            } else {
                signal.push(i);
            }
        }
    }
    connect(b, signal)?;
    Ok(())
}

pub(super) fn bank(
    job: &Job,
    net: &Network<'_>,
    n: usize,
    draws: &Rates,
    phase: usize,
) -> Answer<Cell> {
    let rate = job.rules().belt_rate(net.feed);
    let (nominal, stop) = sort::limiting(net, draws, n)?;
    let mix = |q: f64| {
        net.root
            .outputs
            .iter()
            .filter_map(|(k, &v)| {
                let excess = q * v - draws.get(k).copied().unwrap_or(0.);
                (k != &stop && excess > EPS).then(|| (k.clone(), excess))
            })
            .collect::<Rates>()
    };
    let peak = mix(rate * face::RAW.len() as f64);
    let steady = mix(nominal);
    let program = planner::plan(job, &peak, &steady)?;
    let mut block = Block::default();
    let b = &mut block.board;
    let source = b.insert(stock::silo(P::default()))?;
    face::feed(b, source, net, &stop)?;
    let hub = b.insert(stock::silo(P(10, 0)))?;
    pass(b, source, &peak, draws, &stop, &steady)?;
    place_returns(b, hub, &program, job)?;
    interlock(b, source, hub, &stop, &peak)?;
    let mut core = Board::default();
    let mut pins = Map::new();
    expose(&mut core, draws, net, phase, &mut pins)?;
    let off = rotate(&mut core, 1);
    b.append(&core, off)?;
    for (k, v) in pins {
        block.exits.insert(k, v.rotate_cw() + off);
    }
    let clear = block
        .exits
        .values()
        .map(|p| p.step(S, 1))
        .collect::<BTreeSet<_>>();
    for x in [17, 20] {
        for y in [-10, -7, 8, 11] {
            let p = P(x, y);
            if square(p, 3).all(|v| !b.occ.contains_key(&v)) {
                b.beacon(p)?;
            }
        }
    }
    let capacity = face::cover(b, net, rate, &clear)?;
    if capacity + EPS < nominal {
        return Err(format!("库存直供废料回收能力不足 · {capacity:.2}/s"));
    }
    let (lo, hi) = b.bounds();
    Ok(Cell {
        drains:vec![],
        block,
        transfers: vec![],
        pitch: hi.1 - lo.1,
    })
}

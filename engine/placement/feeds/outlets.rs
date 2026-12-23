//! Partition a row by the loads on its two outgoing branches. Each machine
//! and every hand serving it belong to exactly one side of the cut.
use super::*;
use crate::board::{TURBO, W};
use crate::inserters;
use crate::plan::Plan;

struct Cut {
    ends: [Pin; 2],
    split: i32,
    span: [i32; 2],
    targets: [Endpoint; 2],
}

fn cut(
    g: &Graph,
    plan: &Plan,
    offsets: &[P],
    src: Endpoint,
    targets: [Endpoint; 2],
    hand_use: f64,
    margin: f64,
) -> Option<Cut> {
    let row = &g.blocks[src.owner];
    let cell = &row.cell;
    let b = &cell.board;
    let out = cell.outputs.get(src.port)?;
    if cell
        .outputs
        .iter()
        .enumerate()
        .any(|(i, other)| i != src.port && (other.name == out.name || other.pin.p.1 == out.pin.p.1))
    {
        return None;
    }
    let [service] = cell.services.as_slice() else {
        return None;
    };
    if row.kind != "row"
        || row.quarter_turns != 0
        || !b.wires.is_empty()
        || !b.tails.is_empty()
        || !matches!(out.pin.d, E | W)
        || service.centers.len() < 2
        || cell.inputs.iter().any(|v| v.pin.p.1 == out.pin.p.1)
        || targets.iter().any(|&t| {
            junction(g.blocks[t.owner].kind)
                || g.sink(t).name != out.name
                || g.sink(t).rate * 2. > data().belt_rate(&out.name) + EPS
        })
    {
        return None;
    }
    let op = &plan.processes[service.step];
    if op.beacons || op.outputs.len() != 1 {
        return None;
    }
    let unit = op.capacity(0) * op.outputs.get(&out.name)?;
    let y = out.pin.p.1;
    let mut x0 = out.pin.p.0;
    let mut x1 = x0;
    let mut capacity = BTreeMap::new();
    let mut drops = BTreeSet::new();
    for &p in &service.centers {
        let e = b.get(p)?;
        if e.recipe != op.recipe || capacity.insert(p.0, (p, 0.)).is_some() {
            return None;
        }
    }
    for e in &b.entities {
        if e.pos.1 == y && e.name.ends_with("belt") {
            if e.name != TURBO || e.d != out.pin.d || e.attrs.get("control_behavior").is_some() {
                return None;
            }
            x0 = x0.min(e.pos.0);
            x1 = x1.max(e.pos.0);
        }
        if !e.name.ends_with("inserter") {
            continue;
        }
        let n = if e.name == inserters::LONG { 2 } else { 1 };
        let pickup = e.pos.step(e.d, n);
        let drop = e.pos.step(e.d, -n);
        if pickup.1 == y {
            return None;
        }
        if drop.1 != y {
            continue;
        }
        if e.d % 2 != 0 || e.attrs.get("control_behavior").is_some() {
            return None;
        }
        drops.insert(drop.0);
        let machine = b.get(pickup)?;
        let (center, limit) = capacity.get_mut(&machine.pos.0)?;
        if machine.pos != *center {
            return None;
        }
        let batch = inserters::hand_capacity(&e.name)
            .min(data().stack(&out.name))
            .min(e.attrs["override_stack_size"].as_u64().unwrap_or(u64::MAX) as usize);
        *limit += inserters::belt_service(&e.name, &out.name, false, batch) * hand_use;
    }
    if (x0..=x1).any(|x| b.get(P(x, y)).is_none_or(|e| e.name != TURBO)) {
        return None;
    }
    let outer = [Pin::new(P(x0, y), W), Pin::new(P(x1, y), E)];
    let d = if y > service.centers[0].1 { S } else { N };
    let caps = capacity
        .values()
        .map(|&(p, rate)| (p, rate.min(unit / margin)))
        .collect::<Vec<_>>();
    let mut best = None;
    let offset = offsets[src.owner];
    for i in 1..caps.len() {
        let split = caps[i].0 .0 - b.get(caps[i].0)?.size.0 / 2;
        if split <= x0 || split > x1 {
            continue;
        }
        let room = [&caps[..i], &caps[i..]].map(|v| v.iter().map(|s| s.1).sum::<f64>());
        let mut layouts = vec![outer];
        for (side, x) in [split - 1, split].into_iter().enumerate() {
            if !drops.contains(&x) {
                let mut pins = outer;
                pins[side] = Pin::new(P(x, y), d);
                layouts.push(pins);
            }
        }
        for ends in layouts {
            if ends
                .iter()
                .any(|p| b.get(p.next()).is_some() || b.reserved.contains(&p.next()))
            {
                continue;
            }
            for t in [targets, [targets[1], targets[0]]] {
                let rate = t.map(|z| g.sink(z).rate);
                if rate[0] > room[0] + EPS || rate[1] > room[1] + EPS {
                    continue;
                }
                let cost = ends
                    .iter()
                    .zip(t)
                    .map(|(&pin, z)| estimate(pin.shift(offset), real(g, z, false, offsets)))
                    .sum::<i32>();
                let key = (cost, (rate[0] / room[0]).max(rate[1] / room[1]).to_bits());
                if best.as_ref().is_none_or(|(prev, _)| key < *prev) {
                    best = Some((
                        key,
                        Cut {
                            ends,
                            split,
                            span: [x0, x1],
                            targets: t,
                        },
                    ));
                }
            }
        }
    }
    best.map(|t| t.1)
}

pub(in crate::placement) fn separate(
    g: &mut Graph,
    plan: &Plan,
    b: &mut Board,
    offsets: &mut Vec<P>,
    hand_use: f64,
    reserve: f64,
) -> Answer<()> {
    let mut removed = BTreeMap::new();
    let mut add = vec![];
    for &(src, fork) in &g.edges {
        let i = fork.owner;
        let f = &g.blocks[i];
        if f.kind != "fork" || f.cell.inputs.len() != 1 || f.cell.outputs.len() != 2 {
            continue;
        }
        let targets = g
            .edges
            .iter()
            .filter_map(|(a, z)| (a.owner == i).then_some(*z))
            .collect::<Vec<_>>();
        let [a, z] = targets[..] else {
            continue;
        };
        let Some(Cut {
            ends,
            split,
            span: [x0, x1],
            targets,
        }) = cut(g, plan, offsets, src, [a, z], hand_use, 1. + reserve)
        else {
            continue;
        };
        let shift = offsets[src.owner];
        if (x0..=x1).any(|x| {
            b.get(P(x, ends[0].p.1) + shift)
                .is_none_or(|e| e.name != TURBO || e.d != g.source(src).pin.d)
        }) || ends
            .iter()
            .any(|p| b.get(p.next() + shift).is_some() || b.reserved.contains(&(p.next() + shift)))
        {
            continue;
        }
        let mut flows = targets.map(|z| g.sink(z).clone());
        let row = &mut g.blocks[src.owner];
        let c = &mut row.cell;
        for x in x0..=x1 {
            let p = P(x, ends[0].p.1);
            let end = ends[usize::from(x >= split)];
            let d = if x == end.p.0 {
                end.d
            } else if x < end.p.0 {
                E
            } else {
                W
            };
            c.board.entities[c.board.occ[&p]].d = d;
            b.entities[b.occ[&(p + shift)]].d = d;
        }
        for pin in ends.iter().filter(|p| p.d % 2 == 0) {
            for (board, delta) in [(&mut c.board, P::default()), (&mut *b, shift)] {
                for (fixed, slots) in &mut board.hands {
                    slots.retain(|&pos| {
                        fixed.contains(&pos)
                            || (pos != pin.before() + delta && pos != pin.p.step(pin.d, -2) + delta)
                    });
                }
            }
        }
        let ports = [src.port, c.outputs.len()];
        for (j, pin) in ends.into_iter().enumerate() {
            flows[j].pin = pin;
            add.push((at(src.owner, ports[j]), targets[j]));
        }
        let [first, second] = flows;
        c.outputs[src.port] = first;
        c.outputs.push(second);
        removed.insert(i, src);
    }
    if removed.is_empty() {
        return Err("没有能独立供给两条支路的生产排".into());
    }
    g.edges
        .retain(|(a, z)| !removed.contains_key(&a.owner) && !removed.contains_key(&z.owner));
    g.edges.extend(add);
    discard(g, offsets, &removed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Job;

    #[test]
    fn each_side_must_supply_its_own_demand() {
        let mut job = Job::parse(include_str!("../../../research/lowtech/plates.json")).unwrap();
        for key in [
            "shared",
            "fold",
            "pair_bus",
            "independent_feeds",
            "pool_capacity",
            "facing_suppliers",
        ] {
            job.design.insert(key.into(), json!(true));
        }
        job.design.insert("hand_use".into(), json!(0.72));
        job.design.insert("reserve".into(), json!(0.04));
        let plan = crate::plan::for_layout(&job).unwrap();
        job.inserters
            .scope(|| {
                job.quality.build(job.modules, || {
                    inserters::supply(&plan, || {
                        let mut g = crate::synthesis::lower(&job, &plan, 5)?;
                        let &(src, fork) = g
                            .edges
                            .iter()
                            .find(|&&(a, z)| {
                                g.source(a).name == "plastic-bar"
                                    && g.blocks[z.owner].kind == "fork"
                                    && g.blocks[a.owner].kind == "row"
                            })
                            .expect("two loads on a production collector");
                        let mut offsets = vec![P::default(); g.blocks.len()];
                        let mut b = g.blocks[src.owner].cell.board.clone();
                        let original = g.source(src).rate;
                        let count = g.blocks.len();
                        let dest = g
                            .edges
                            .iter()
                            .filter(|(a, _)| a.owner == fork.owner)
                            .map(|(_, z)| *z)
                            .collect::<Vec<_>>();
                        let targets = [dest[0], dest[1]];
                        assert!(cut(&g, &plan, &offsets, src, targets, 0.01, 1.04).is_none());
                        assert!(cut(&g, &plan, &offsets, src, targets, 0.72, 2.0).is_none());
                        separate(&mut g, &plan, &mut b, &mut offsets, 0.72, 0.04)?;
                        g.audit(&plan)?;
                        assert_eq!(count - 1, g.blocks.len());
                        assert_eq!(offsets.len(), g.blocks.len());
                        let flows = g
                            .edges
                            .iter()
                            .filter_map(|(a, _)| {
                                (g.source(*a).name == "plastic-bar").then_some(g.source(*a))
                            })
                            .collect::<Vec<_>>();
                        assert_eq!(flows.len(), 2);
                        assert!((flows.iter().map(|f| f.rate).sum::<f64>() - original).abs() < EPS);
                        assert_ne!(flows[0].pin.p, flows[1].pin.p);
                        Ok(())
                    })
                })
            })
            .unwrap();
    }
}

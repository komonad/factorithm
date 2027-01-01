//! Inventory-facing recycler pairs can share a feed even when their
//! individual beacon coverage differs. Size each belt by the sum of its
//! two reachable machine capacities.
use super::*;
use crate::recovery::pairs::Machine;
use std::collections::BTreeSet;

pub(super) const RAW: [i32; 3] = [-14, -6, 4];
pub(super) const LEFT: i32 = -14;

pub(super) fn feed(b: &mut Board, stock: usize, net: &Network<'_>, stop: &str) -> Answer<()> {
    let material = net.feed;
    let mut gates = Vec::new();
    let hand = crate::inserters::hand_capacity(STACK);
    let mut gate = |b: &mut Board, p: P, d| {
        let i = b.add(
            BULK,
            p,
            d,
            json!({"control_behavior":{"circuit_enabled":true,
             "circuit_condition":{"first_signal":{"name":stop},"comparator":"<","constant":hand}}}),
        )?;
        b.tag(p, material);
        gates.push(i);
        Ok::<_, String>(())
    };
    let processor = |b: &mut Board, center, dir| {
        let pose = Machine::outlets(center, dir)
            .find(|m| b.get(m.drop_tile()).is_some_and(|e| e.storage_silo()))
            .ok_or("回收机出料口没有对准货舱")?;
        pose.process(b, net.root)?;
        Ok::<_, String>(())
    };
    let belt = |b: &mut Board, p: P, d| {
        b.belt(p, d)?;
        b.tag(p, material);
        Ok::<_, String>(())
    };
    let reach = super::super::super::production::pickups(net.root, 5, 3).count;
    for sign in [-1, 1] {
        let limit = if sign < 0 { -RAW[1] } else { RAW[2] };
        for n in [1, 3] {
            processor(b, P(-6, sign * n + i32::from(sign > 0)), E)?;
            for j in n..=n + 1 {
                gate(b, P(-9, j * sign), W)?;
            }
        }
        for x in LEFT..-10 {
            belt(b, P(x, sign * limit), E)?;
        }
        for k in 1..=limit {
            belt(b, P(-10, k * sign), if sign < 0 { S } else { N })?;
        }
        processor(b, P(if sign < 0 { -2 } else { 3 }, -6), S)?;
        for y in -8..-8+reach {
            gate(b, P(sign, y), if sign > 0 { W } else { E })?;
        }
    }
    for x in LEFT..0 {
        belt(b, P(x, RAW[0]), E)?;
    }
    belt(b, P(0, RAW[0]), S)?;
    let a = P(0, RAW[0] + 1);
    let z = P(0, -8);
    b.underground(a, z, S, 1)?;
    b.tag(a, material);
    b.tag(z, material);
    for y in -7..-8+reach {
        belt(b, P(0, y), S)?;
    }
    // Route the read signal through the nearest existing hand. The
    // arms are passive readers, so no additional signal reaches the net.
    let mut connected = vec![stock];
    while !gates.is_empty() {
        let (_, i, source) = gates
            .iter()
            .enumerate()
            .flat_map(|(i, &g)| connected.iter().map(move |&s| (i, g, s)))
            .map(|(i, g, s)| {
                let P(x, y) = b.entities[g].pos - b.entities[s].pos;
                (x * x + y * y, i, s)
            })
            .min()
            .unwrap();
        b.wire(source, gates.remove(i), 1);
        connected.push(b.wires.last().unwrap()[2] - 1);
    }
    Ok(())
}

fn occupied(b: &Board, center: P, clear: &BTreeSet<P>) -> bool {
    square(center, 3).any(|p| b.get(p).is_some() || b.reserved.contains(&p) || clear.contains(&p))
}

pub(super) fn cover(
    b: &mut Board,
    net: &Network<'_>,
    target: f64,
    clear: &BTreeSet<P>,
) -> Answer<f64> {
    let sources = b
        .entities
        .iter()
        .filter(|e| e.recipe == net.root.recipe)
        .map(|e| e.tiles().collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mut menu = Vec::new();
    for x in LEFT + 1..=6 {
        for y in RAW[0] + 2..=7 {
            let p = P(x, y);
            if occupied(b, p, clear) {
                continue;
            }
            let mask = sources
                .iter()
                .enumerate()
                .filter(|(_, cells)| {
                    cells.iter().any(|&q| {
                        let v = q - p;
                        v.0.abs().max(v.1.abs()) <= 4
                    })
                })
                .fold(0u32, |bits, (i, _)| bits | (1 << i));
            if mask > 0 {
                menu.push((p, mask));
            }
        }
    }
    let rate = (0..=12).map(|i| net.root.capacity(i)).collect::<Vec<_>>();
    let score = |counts: &[usize]| {
        // Each side contributes two west-fed machines and one north-fed machine.
        [(0, 1), (3, 4), (2, 5)]
            .into_iter()
            .map(|(i, j)| (rate[counts[i].min(12)] + rate[counts[j].min(12)]).min(target))
            .sum::<f64>()
    };
    // Sweep the conflict graph in coordinate order. Sites in the past
    // affect future choices only through their exclusion mask. Within
    // one mask a dominated coverage vector can never improve a belt.
    let existing = b
        .entities
        .iter()
        .filter(|e| e.recipe == net.root.recipe)
        .map(|e| crate::towers::coverage_on(b, e.pos, e.size))
        .collect::<Vec<_>>();
    let present: [usize; 6] = existing.try_into().map_err(|_| "库存回收面缺少设备")?;
    let chosen = skyline(&menu, present, |totals| score(totals))?;
    let capacity = score(&chosen.coverage);
    let placed = menu
        .iter()
        .enumerate()
        .filter_map(|(i, (p, _))| (chosen.bits & (1 << i) != 0).then_some(*p));
    for p in placed {
        b.beacon(p)?;
    }
    Ok(capacity)
}

#[derive(Clone, Copy)]
struct Cover {
    coverage: [usize; 6],
    bits: u128,
}

fn skyline(
    menu: &[(P, u32)],
    initial: [usize; 6],
    score: impl Fn(&[usize; 6]) -> f64,
) -> Answer<Cover> {
    use std::collections::BTreeMap;
    if menu.len() > 128 {
        return Err("回收塔位数量超出当前端面范围".into());
    }
    fn insert(out: &mut Vec<Cover>, v: Cover) {
        let dominates =
            |a: &Cover, b: &Cover| a.coverage.iter().zip(b.coverage).all(|(x, y)| *x >= y);
        if out.iter().any(|u| dominates(u, &v)) {
            return;
        }
        out.retain(|u| !dominates(&v, u));
        out.push(v);
    }
    let mut layer = BTreeMap::from([(
        0u128,
        vec![Cover {
            coverage: initial,
            bits: 0,
        }],
    )]);
    for (i, &(p, impact)) in menu.iter().enumerate() {
        let conflict = menu
            .iter()
            .enumerate()
            .skip(i + 1)
            .filter(|(_, (q, _))| {
                let delta = *q - p;
                delta.0.abs().max(delta.1.abs()) < 3
            })
            .fold(0u128, |mask, (j, _)| mask | (1 << j));
        let bit = 1u128 << i;
        let mut next = BTreeMap::new();
        for (key, list) in layer {
            for v in list {
                insert(next.entry(key & !bit).or_default(), v);
                if key & bit != 0 {
                    continue;
                }
                let mut child = v;
                child.bits |= bit;
                for (j, count) in child.coverage.iter_mut().enumerate() {
                    *count += usize::from(impact & (1 << j) != 0);
                }
                insert(next.entry(key | conflict).or_default(), child);
            }
        }
        layer = next;
    }
    layer
        .into_values()
        .flatten()
        .max_by(|a, b| {
            score(&a.coverage)
                .total_cmp(&score(&b.coverage))
                .then_with(|| b.bits.count_ones().cmp(&a.bits.count_ones()))
        })
        .ok_or("缺少可用回收塔位".to_owned())
}

// All incoming signals describe item counts. Multiplying each by its
// prototype mass and reducing to one signal gives the payload in grams.
// The output can use the same wire as the inventory: the table has no W.
pub(super) fn weigh(b:&mut Board,hub:usize,net:&Network<'_>,stop:&str)->Answer<()>{
    let db=crate::catalog::data();
    let weights=net.root.outputs.keys().map(|k|{
        db.cargo.get(k).map(|item|(k.clone(),item.weight.ceil() as i32))
            .ok_or_else(||format!("缺少 {k} 的单件重量"))
    }).collect::<Answer<Vec<_>>>()?;
    let each=json!({"type":"virtual","name":"signal-each"});
    let weight=json!({"type":"virtual","name":"signal-W"});
    let filter=super::circulation::bias(b,P(1,-5),weights)?;
    let meter=b.add("arithmetic-combinator",P(0,-5),E,json!({"control_behavior":{
        "arithmetic_conditions":{"first_signal":each,"second_signal":each,
         "first_signal_networks":{"red":true,"green":false},
         "second_signal_networks":{"red":false,"green":true},
         "operation":"*","output_signal":weight}}}))?;
    b.wire(hub,meter,1);
    b.wire(filter,meter,2);
    b.wires.push([meter+1,3,hub+1,1]);
    // A gate cannot recall the material in transit to the six chutes.
    let capacity=db.rocket.weight as f64;
    let hand=crate::inserters::hand_capacity(BULK) as f64;
    let per_item=net.root.outputs.iter().map(|(k,&q)|q*db.cargo[k].weight).sum::<f64>();
    let machines=b.entities.iter().filter(|e|e.recipe==net.root.recipe).count();
    let margin=(2.*machines as f64*hand*per_item).ceil();
    let threshold=(capacity-margin).clamp(0.4*capacity,0.85*capacity).floor() as i32;
    for e in &mut b.entities{
        let cond=&e.attrs["control_behavior"]["circuit_condition"];
        if e.name==BULK && cond["first_signal"]["name"]==stop && cond["comparator"]=="<"{
            e.attrs["control_behavior"]["circuit_condition"]=json!({"first_signal":weight,"comparator":"<","constant":threshold});
        }
    }
    Ok(())
}

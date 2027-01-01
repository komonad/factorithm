//! Inventory-controlled extraction of complete stacks from mixed products.

use super::junction::east;
use crate::{
    board::*,
    catalog::{data,Map},
    inserters::hand_capacity,
    plan::{Answer, Process},
};
use serde_json::{json, Value};

pub(super) const SPLIT_END: i32 = 14;

/// Partition material names by traffic. One selector owns each item so that
/// simultaneous swings cannot consume the same inventory reservation.
fn owners(op: &Process) -> Map<usize> {
    let mut order = op.outputs.iter().collect::<Vec<_>>();
    order.sort_by(|a, b| b.1.total_cmp(a.1));
    let mut load = [0.0f64; 3];
    let mut owners = Map::new();
    for (k, &q) in order {
        let i = (0..3).min_by(|&a, &b| load[a].total_cmp(&load[b])).unwrap();
        load[i] += q;
        owners.insert(k.clone(), i);
    }
    owners
}

fn selectors(owners: &Map<usize>) -> [Value; 3] {
    let ready = 1 - hand_capacity(STACK) as i32;
    [0, 1, 2].map(|i| {
        let filters = owners
            .iter()
            .enumerate()
            .map(|(idx, (k, &owner))| {
                let count = if owner == i { ready } else { -i32::MAX };
                json!({"index":idx+1,"name":k,"quality":"normal","comparator":"=","count":count})
            })
            .collect::<Vec<_>>();
        json!({"control_behavior":{"sections":{"sections":[{"index":1,"filters":filters}]}}})
    })
}

pub(super) fn bias(op: &Process) -> Value {
    let names = op.outputs.keys().map(|k| (k.clone(), 0)).collect();
    selectors(&names).into_iter().next().unwrap()
}

/// Place a beacon row through the common service interval of successive
/// machines. A machine tile can be three tiles beyond the beacon footprint.
pub(super) fn support(b: &mut Board, op: &Process, count: usize) -> Answer<()> {
    if count == 0 {
        return Ok(());
    }
    let mut machines = b
        .entities
        .iter()
        .filter(|e| e.recipe == op.recipe)
        .peekable();
    let first = machines.peek().ok_or("回收列缺少工作面")?;
    let left = first.pos.0 - first.size.0 / 2;
    let common = machines
        .clone()
        .map(|e| e.pos.0 - e.size.0 / 2 - 4)
        .max()
        .unwrap_or(left - 1);
    let x0 = (left - 1).max(common);
    let mut faces = machines
        .map(|e| {
            let top = e.pos.1 - e.size.1 / 2;
            (top, top + e.size.1 - 1)
        })
        .collect::<Vec<_>>();
    faces.sort_unstable();
    let cols = (0..count).map(|i| x0 + 3 * i as i32).collect::<Vec<_>>();
    let mut open = faces.as_slice();
    while let Some(&(top, bottom)) = open.first() {
        let (n, y) = (top - 4..=bottom + 4)
            .filter(|&y| {
                cols.iter().all(|&x| {
                    square(P(x, y), 3).all(|p| !b.occ.contains_key(&p) && !b.reserved.contains(&p))
                })
            })
            .map(|y| (open.partition_point(|&(a, _)| a <= y + 4), y))
            .min_by_key(|&(n, y)| (std::cmp::Reverse(n), (2 * y - top - open[n - 1].1).abs(), y))
            .ok_or("回收机工作面没有可用插件塔位置")?;
        for &x in &cols {
            b.beacon(P(x, y))?;
        }
        open = &open[n..];
    }
    Ok(())
}

/// Only the inlet arms observe backpressure. The outlet must remain able
/// to drain the bin while any product exceeds the inventory threshold.
pub(super) fn buffered_intake(
    b: &mut Board,
    op: &Process,
    feed: &str,
    chute: P,
    start: P,
    d: u8,
    contacts: i32,
) -> Answer<usize> {
    // Reserve half the slots for in-flight ingredients, stochastic outputs
    // and partially filled stacks when a downstream belt stops.
    let slots = data().steel_chest_slots / (2 * op.outputs.len().max(1));
    let min_stack = op
        .outputs
        .keys()
        .map(|k| crate::catalog::data().stack(k))
        .min()
        .unwrap_or(0);
    let threshold = (slots * min_stack).min(4 * hand_capacity(STACK));
    if threshold < hand_capacity(STACK) {
        return Err(format!("{} 的分拣缓存无法容纳整手物料", op.recipe));
    }
    let gate = json!({"control_behavior":{"circuit_enabled":true,"circuit_condition":{
        "first_signal":{"type":"virtual","name":"signal-everything"},
        "comparator":"<","constant":threshold
    }}});
    let flight=contacts as usize * hand_capacity(BULK);
    let attrs=crate::contacts::storage::working_stock(op.outputs.keys().map(|k|{
        let peak=data().recipes[&op.recipe].outputs.iter()
            .find(|(name,_)|k==name).map_or(1,|(_,q)|q.ceil() as usize);
        (k.as_str(),threshold+peak.max(1)*(flight+1))
    }));
    let bin=b.add("steel-chest",chute,N,attrs)?;
    let mut prev = bin;
    for x in (0..contacts).rev() {
        let p = start + P(x, 0);
        let pickup = b.add(BULK, p, d, gate.clone())?;
        b.wire(prev, pickup, 1);
        prev = pickup;
        b.tag(p, feed);
    }
    for k in op.outputs.keys() {
        b.tag(chute, k);
    }
    Ok(bin)
}

pub(super) struct Discharge {
    pub end: P,
    pub crossings: Vec<(P, i32)>,
}

/// Select a reachable drop before committing the machine. A closer mouth
/// shortens the side feed and leaves more clearance between successive rows.
pub(super) fn receiver(
    b: &Board,
    center: P,
    facing: u8,
    axis: i32,
    clearance: impl Fn(P) -> bool,
) -> Answer<crate::recovery::pairs::Machine> {
    crate::recovery::pairs::Machine::outlets(center, facing)
        .filter(|m| {
            let p = m.drop_tile();
            b.get(p).is_none() && !b.reserved.contains(&p) && clearance(p)
        })
        .min_by_key(|m| (m.drop_tile().1 - axis).abs())
        .ok_or_else(|| format!("回收机缺少可达出料点 · {center:?}"))
}

fn collector(b: &Board, center: P, facing: u8, axis: i32, d: u8) -> Answer<crate::recovery::pairs::Machine> {
    receiver(b, center, facing, axis, |p| {
        (1..(p.1 - axis).abs()).all(|i| {
            let at = p.step(d, i);
            b.get(at).is_none() && !b.reserved.contains(&at)
        })
    })
}

/// Opposite approaches side-load different lanes of the common return belt.
pub(super) fn single_layer(
    b: &mut Board,
    base: P,
    op: &Process,
    feed: &str,
    contacts: i32,
    sides: usize,
    first: i32,
) -> Answer<P> {
    east(b, base.1, base.0, base.0 + 1 + contacts, feed)?;
    let mut merge = base + P(5, 0);
    for side in [first, -first].into_iter().take(sides) {
        let d = if side < 0 { S } else { N };
        let center = base + P(3, if side < 0 { -2 } else { 3 });
        let pose = if sides == 1 {
            receiver(b, center, E, base.1, |p| b.get(p.step(E, 1)).is_none())?
        } else {
            collector(b, center, E, base.1, d)?
        };
        let chute = pose.process(b, op)?;
        for i in 0..contacts {
            let hand = base + P(1 + i, side);
            b.add(BULK, hand, d, json!({}))?;
            b.tag(hand, feed);
        }
        if sides == 1 {
            b.belt(chute, E)?;
            merge = chute;
        } else {
            for n in 0..(chute.1 - base.1).abs() {
                b.belt(chute.step(d, n), d)?;
            }
        }
        for k in op.outputs.keys() {
            b.tag(chute, k);
        }
    }
    if sides == 2 {
        b.belt(merge, E)?;
    }
    for k in op.outputs.keys() {
        b.tag(merge, k);
    }
    Ok(merge.step(E, 1))
}

/// Facing columns use a common mixed belt. The input passes under the
/// chutes and the output passes under the remaining pickups on another tier.
pub(super) fn paired(
    b: &mut Board,
    base: P,
    op: &Process,
    feed: &str,
    beacons: usize,
) -> Answer<Discharge> {
    let contacts = super::production::pickups(op, beacons, 3).count;
    let a = base + P(3, -2);
    let z = base + P(9, -2);
    let front = collector(b, a, E, base.1, S)?.drop_tile().0;
    let back = collector(b, z, W, base.1, S)?.drop_tile().0;
    let west = front - 1;
    let east_end = back + 2;
    let raw_in = P(west, base.1);
    let raw_out = P(east_end, base.1);
    east(b, base.1, base.0, west, feed)?;
    b.underground(raw_in, raw_out, E, 1)?;
    b.tag(raw_in, feed);
    b.tag(raw_out, feed);
    east(b, base.1, east_end + 1, z.0 + 2, feed)?;
    for side in [-1, 1] {
        let d = if side < 0 { S } else { N };
        for (mut center, orientation) in [(a, E), (z, W)] {
            if side > 0 {
                center.1 += 5;
            }
            let chute = collector(b, center, orientation, base.1, d)?.process(b, op)?;
            for i in 0..contacts {
                let x = if orientation == E {
                    center.0 - 2 + i
                } else {
                    center.0 + 1 - i
                };
                let hand = P(x, base.1 + side);
                b.add(BULK, hand, d, json!({}))?;
                b.tag(hand, feed);
            }
            for i in 0..(chute.1 - base.1).abs() {
                b.belt(chute.step(d, i), d)?;
            }
            for k in op.outputs.keys() {
                b.tag(chute, k);
            }
        }
    }
    let inlet = P(back + 1, base.1);
    let outlet = P(z.0 + 2, base.1);
    east(b, base.1, front, inlet.0, "")?;
    b.underground(inlet, outlet, E, 7)?;
    Ok(Discharge {
        end: outlet.step(E, 1),
        crossings: Vec::new(),
    })
}

pub(super) fn discharge(
    b: &mut Board,
    base: P,
    op: &Process,
    feed: &str,
    beacons: usize,
    split: Option<(&Map<usize>, P)>,
) -> Answer<Discharge> {
    let routing = split.map(|(owners, _)| owners);
    let mut crossings = Vec::new();
    let contacts = super::production::pickups(op, beacons, 3).count;
    if super::production::unstacked() {
        if routing.is_some() {
            return Err("单层出料需要共用分拣带".into());
        }
        let end = single_layer(b, base, op, feed, contacts, 2, -1)?;
        return Ok(Discharge { end, crossings });
    }
    // Keeping the pickups at the leading edge minimizes the inlet and
    // leaves adjacent empty cells for a through belt to emerge and dive.
    let first = 2;
    east(b, base.1, base.0, base.0 + first + contacts, feed)?;
    let circuits = selectors(routing.unwrap_or(&owners(op)));
    for s in [-1, 1] {
        let d = if s < 0 { S } else { N };
        let q = base + P(4, if s < 0 { -2 } else { 3 });
        let pose = receiver(b, q, E, base.1, |p| {
            // A riser needs a free first tile before it can go underground.
            let edge = p + P(0, 2 * s);
            if split.is_some_and(|(_, entry)| entry.1 == edge.1
                && (edge.0..=base.0 + SPLIT_END).contains(&entry.0)) {
                return false;
            }
            [E, N, S].into_iter().all(|dir| (1..=2).all(|i| {
                let at = p.step(dir, i);
                b.get(at).is_none() && !b.reserved.contains(&at)
            }))
        })?;
        let chute = pose.process(b, op)?;
        let bin = buffered_intake(b, op, feed, chute, base + P(first, s), d, contacts)?;
        for (i, (p, dir)) in [
            (chute + P(1, 0), W),
            (chute + P(0, s), d),
            (chute - P(0, s), d ^ 2),
        ]
        .into_iter()
        .enumerate()
        {
            let arm = b.add(
                STACK,
                p,
                dir,
                json!({"use_filters":true,"control_behavior":{"circuit_set_filters":true}}),
            )?;
            let at = if i == 2 {
                base + P(7, s)
            } else {
                // Fill the short edge of the machine before using the feed face.
                (1..=3)
                    .map(|offset| base + P(first - 1, offset * s))
                    .chain((first + contacts..6).rev().map(|x| base + P(x, s)))
                    .find(|p| b.get(*p).is_none() && !b.reserved.contains(p))
                    .ok_or("分拣信号没有空闲的接线位置")?
            };
            let bias = b.add("constant-combinator", at, N, circuits[i].clone())?;
            if let Some(choices) = routing {
                for (k, _) in choices.iter().filter(|(_, n)| **n == i) {
                    b.tag(p, k)
                }
            }
            b.wire(bin, arm, 1);
            b.wire(bias, arm, 2);
        }
        for i in 1..=(chute.1 - base.1).abs() - 2 {
            b.belt(P(chute.0, base.1 + s * i), d)?;
        }
        let edge = chute + P(0, 2 * s);
        let split = routing.is_some();
        let end = if split { 13 } else { 8 };
        if split {
            b.belt(edge, E)?;
            let from = edge + P(1, 0);
            crossings.push((from, base.0 + end - from.0));
        } else {
            east(b, edge.1, edge.0, base.0 + end, "")?;
        }
        for i in 1..=(edge.1 - base.1).abs() {
            b.belt(base + P(end, s * i), d)?;
        }
        if split {
            for i in 1..=(chute.1 - base.1).abs() {
                b.belt(base + P(8, s * i), d)?;
            }
        }
    }
    if routing.is_some() {
        b.belt(base + P(6, 0), E)?;
        b.underground(base + P(7, 0), base + P(10, 0), E, 1)?;
        b.belt(base + P(8, 0), E)?;
        east(b, base.1, base.0 + 12, base.0 + SPLIT_END, "")?;
        Ok(Discharge {
            end: base + P(SPLIT_END, 0),
            crossings,
        })
    } else {
        east(b, base.1, base.0 + 6, base.0 + 9, "")?;
        Ok(Discharge {
            end: base + P(9, 0),
            crossings,
        })
    }
}

/// The recycler inventory supplies each selector independently. Three
/// disjoint hands serve the demand, overflow and high-volume collector.
/// Two mirrored faces land on opposite lanes of the same outbound belts.
pub(super) fn extract(
    b:&mut Board, base:P, op:&Process, feed:&str, beacons:usize,
    split:Option<(&Map<usize>,P)>,
) -> Answer<Discharge> {
    let supply = super::production::pickups(op, beacons, 3);
    let ownership = split.map(|(owners,_)| owners.clone()).unwrap_or_else(||owners(op));
    let mut loads = [0.; 3];
    for (item,qty) in &op.outputs {
        let owner=*ownership.get(item).ok_or("回收机直取缺少物料分组")?;
        loads[owner] += supply.rate * qty / 2.;
    }
    if loads.iter().any(|&q|q<=0. || q > crate::inserters::throughput(STACK,"extract") + crate::plan::EPS) {
        return Err("回收机直取流量超出机械臂能力".into());
    }
    let mut circuits=selectors(&ownership);
    for attrs in &mut circuits {
        let filters=attrs["control_behavior"]["sections"]["sections"][0]["filters"].as_array_mut().unwrap();
        filters.push(json!({"index":filters.len()+1,"name":feed,"quality":"normal",
            "comparator":"=","count":-i32::MAX}));
    }
    let mut crossings=Vec::new();
    east(b,base.1,base.0,base.0+4,feed)?;
    for side in [-1,1] {
        let toward=if side<0 {S} else {N};
        let center=base+P(4,if side<0 {-2}else{3});
        let at=|x:i32,y:i32| base+P(x,y*side);
        let pose=receiver(b,center,E,base.1,|p|p==at(6,2) || p==at(6,3))?;
        pose.process(b,op)?;
        let machine=b.occ[&center];
        b.entities[machine].attrs["control_behavior"]=json!({"read_contents":true});
        for x in 4-supply.count..4 {
            let p=at(x,1);
            b.add(BULK,p,toward,json!({}))?;
            b.tag(p,feed);
        }
        for (i,(p,dir,slot)) in [
            (at(6,2),W,at(1,2)),(at(6,3),W,at(1,3)),(at(5,1),toward^2,at(6,1))
        ].into_iter().enumerate(){
            let hand=b.add(STACK,p,dir,json!({"use_filters":true,"control_behavior":{"circuit_set_filters":true}}))?;
            let mask=b.add("constant-combinator",slot,N,circuits[i].clone())?;
            b.wire(machine,hand,1);
            b.wire(mask,hand,2);
            for (k,_) in ownership.iter().filter(|(_,n)|**n==i) {b.tag(p,k);}
        }
        b.belt(at(7,2),E)?;
        b.belt(at(7,3),toward^2)?;
        if let Some((_,entry))=split {
            // The collector needs an exposed approach beyond the turn.
            let depth = if entry.1 == at(7,4).1 { 5 } else { 4 };
            for i in 4..depth { b.belt(at(7,i),toward^2)?; }
            b.belt(at(7,depth),E)?;
            crossings.push((at(8,depth),5));
            for i in 1..=depth {b.belt(at(13,i),toward)?;}
        }else{
            b.belt(at(7,4),E)?;
            b.belt(at(8,4),toward)?;
            b.belt(at(8,3),toward)?;
        }
        for i in 1..=2 {b.belt(at(8,i),toward)?;}
    }
    if split.is_some(){
        east(b,base.1,base.0+5,base.0+7,"")?;
        b.underground(base+P(7,0),base+P(10,0),E,1)?;
        b.belt(base+P(8,0),E)?;
        east(b,base.1,base.0+12,base.0+SPLIT_END,"")?;
    }else{
        east(b,base.1,base.0+5,base.0+9,"")?;
    }
    Ok(Discharge{end:base+P(if split.is_some(){SPLIT_END}else{9},0),crossings})
}

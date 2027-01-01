//! A pump connects two pressure domains. A tank signal identifies the
//! transferred fluid but does not imply equal levels on both sides.
use super::{integer, num, rows, text, Result};
use crate::{board::*, catalog::data, heat::regulator::sockets};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

type Pipes = BTreeMap<P, BTreeSet<P>>;

fn connected(b: &Board, p: P, face: u8) -> bool {
    b.get(p).is_some_and(|e| {
        matches!(e.name.as_str(), FLUID | "pipe") || e.name == "pipe-to-ground" && e.d == face
    })
}

/// A pressure segment is bounded by its physical footprint. Underground
/// connections count their full span even when no surface pipes intervene.
fn segments(b: &Board, edges: &Pipes, bridges: &[(P, P)]) -> Result<()> {
    if bridges.is_empty() {
        if edges.is_empty() {
            return Ok(());
        }
        let (lo, hi) = b.bounds();
        if hi.0 - lo.0 <= 320 && hi.1 - lo.1 <= 320 {
            return Ok(());
        }
    }
    let mut owner = BTreeMap::new();
    for &start in edges.keys() {
        if owner.contains_key(&start) {
            continue;
        }
        let mut todo = vec![start];
        let (mut lo, mut hi) = (start, start);
        while let Some(p) = todo.pop() {
            if owner.insert(p, start).is_some() {
                continue;
            }
            let extent = i32::from(b.get(p).is_some_and(|e| e.name == "storage-tank"));
            lo = P(lo.0.min(p.0 - extent), lo.1.min(p.1 - extent));
            hi = P(hi.0.max(p.0 + extent), hi.1.max(p.1 + extent));
            todo.extend(edges.get(&p).into_iter().flatten().copied());
        }
        let len = (hi.0 - lo.0).max(hi.1 - lo.1) + 1;
        if len > 320 {
            return Err(format!(
                "管网 {lo:?} 至 {hi:?} 跨度 {len} 格，超过 320 格，需要加压泵分段"
            ));
        }
    }
    if bridges.is_empty() {
        return Ok(());
    }
    let segment = |p: P| owner.get(&p).copied().unwrap_or(p);
    let mut feeds = BTreeSet::new();
    let mut drains = BTreeSet::new();
    for e in &b.entities {
        if e.name == FLUID {
            if crate::import::is_output(e) {
                drains.insert(segment(e.pos));
            } else {
                feeds.insert(segment(e.pos));
            }
        } else if !e.recipe.is_empty() && data().machines.contains_key(&e.name) {
            for socket in e.sockets()? {
                if socket.inlet {
                    continue;
                }
                let p = e.pos + P(socket.dx, socket.dy);
                if connected(b, p, socket.direction ^ 2) {
                    feeds.insert(segment(p));
                }
            }
        }
    }
    // Reduce parallel pumps to one edge. A branch supplied only through
    // pumps must be reachable in the forward direction.
    let mut next = BTreeMap::<P, BTreeSet<P>>::new();
    for &(a, z) in bridges {
        let (i, j) = (segment(a), segment(z));
        next.entry(i).or_default().insert(j);
    }
    let mut queue = feeds.iter().copied().collect::<Vec<_>>();
    while let Some(p) = queue.pop() {
        for &q in next.get(&p).into_iter().flatten() {
            if feeds.insert(q) {
                queue.push(q);
            }
        }
    }
    for &(a, z) in bridges {
        let (i, j) = (segment(a), segment(z));
        if !feeds.contains(&i) && feeds.contains(&j) || drains.contains(&i) && !drains.contains(&j)
        {
            return Err(format!("加压泵的流向与供液方向相反 {a:?} → {z:?}"));
        }
    }
    Ok(())
}

fn direct(b: &Board, back: P, d: u8) -> Result<(P, P)> {
    let ports = (back.step(d, -1), back.step(d, 2));
    for (p, face) in [(ports.0, d), (ports.1, d ^ 2)] {
        if !connected(b, p, face) {
            return Err(format!("加压泵没有接通管道 {p:?}"));
        }
    }
    Ok(ports)
}

pub(super) fn bind(
    b: &Board,
    labels: &mut BTreeMap<P, String>,
    edges: &mut Pipes,
    survey: bool,
) -> Result<Vec<Value>> {
    let mut bridges = Vec::new();
    let mut result = Vec::new();
    for pump in b.entities.iter().filter(|e| e.name == "pump") {
        let p = pump.pos;
        let d = pump.d;
        let back = if matches!(d, N | W) { p } else { p.step(d, -1) };
        let a = b.occ[&p] + 1;
        let control = &pump.attrs["control_behavior"];
        if control.is_null() {
            if b.wires.iter().any(|w| w[0] == a || w[2] == a) {
                return Err(format!("加压泵接有未定义用途的电路 {p:?}"));
            }
            if !pump.attrs["filter"].is_null() || !pump.attrs["fluid_filter"].is_null() {
                return Err(format!("加压泵设有流体过滤 {p:?}"));
            }
            bridges.push(direct(b, back, d)?);
            continue;
        }
        let rule = &control["circuit_condition"];
        let material = text(&rule["first_signal"]["name"])?;
        let threshold = integer(&rule["constant"])?;
        if !data().is_fluid(material)
            || rule["first_signal"]["type"] != "fluid"
            || control["circuit_enabled"] != true
            || !(1..25000).contains(&threshold)
        {
            return Err(format!("泵的液位信号或阈值错误 {p:?}"));
        }
        let overflow = match text(&rule["comparator"])? {
            ">" => true,
            "<" => false,
            _ => return Err(format!("泵的液位比较条件错误 {p:?}")),
        };
        let front = back.step(d, 1);
        let (near, outer, flow) = if overflow {
            (back, front, d)
        } else {
            (front, back, (d + 2) % 4)
        };
        let t = b
            .get(near.step(flow, -1))
            .filter(|e| {
                e.name == "storage-tank" && sockets(e.pos, e.d).contains(&near)
                    || (overflow && e.name == "pipe" && threshold < 100)
            })
            .ok_or_else(|| format!("液位信号源与泵未对接 {p:?}"))?;
        let z = b.occ[&t.pos] + 1;
        let mut wires = b
            .wires
            .iter()
            .filter(|w| w[0] == a || w[2] == a || w[0] == z || w[2] == z);
        if !wires
            .next()
            .is_some_and(|w| *w == [a, 1, z, 1] || *w == [z, 1, a, 1])
            || wires.next().is_some()
        {
            return Err(format!("泵与液位计缺少独立回路 {p:?}"));
        }
        let mut contact = |q: P, d: u8, into_machine: Option<bool>| -> Result<bool> {
            let Some(e) = b.get(q) else { return Ok(false) };
            let face = (d + 2) % 4;
            if matches!(e.name.as_str(), FLUID | "pipe")
                || (e.name == "pipe-to-ground" && e.d == face)
            {
                if labels
                    .insert(q, material.into())
                    .is_some_and(|prev| prev != material)
                {
                    return Err(format!("储罐或泵的接管流体冲突 {q:?}"));
                }
                return Ok(true);
            }
            if !data().machines.contains_key(&e.name) || e.recipe.is_empty() {
                return Ok(false);
            }
            for s in e.sockets()? {
                if e.pos + P(s.dx, s.dy) == q.step(face, 1) && s.direction == face {
                    if s.fluid != material
                        || into_machine.is_some_and(|incoming| s.inlet != incoming)
                    {
                        return Err(format!("泵与机器的流向或流体不符 {p:?}"));
                    }
                    return Ok(true);
                }
            }
            Ok(false)
        };
        if !contact(outer.step(flow, 1), flow, Some(overflow))? {
            return Err(format!("泵没有接到对应管道或机器 {p:?}"));
        }
        let mut contacts = 0;
        if t.name == "pipe" {
            if labels
                .insert(t.pos, material.into())
                .is_some_and(|old| old != material)
            {
                return Err("泵的管网信号与液体不符".into());
            }
            let mut rule = json!({"pump":pump.center(),"tank":t.center(),"sensor":"pipe","direction":d*4,
                "fluid":material,"threshold":threshold,"mode":"overflow","pump_quality":pump.attrs["quality"].as_str().unwrap_or("normal")});
            if let Some(machine) = b.get(outer.step(flow, 1))
                .filter(|e| e.attrs["control_behavior"]["set_recipe"] == true) {
                rule["receiver"] = json!({"name":machine.name,"position":machine.center()});
            }
            result.push(rule);
            continue;
        }
        for q in sockets(t.pos, t.d) {
            let dir = match q - t.pos {
                P(2, _) => E,
                P(-2, _) => W,
                P(_, 2) => S,
                _ => N,
            };
            if q != near && contact(q, dir, None)? {
                if connected(b, q, dir ^ 2) {
                    edges.entry(q).or_default().insert(t.pos);
                    edges.entry(t.pos).or_default().insert(q);
                }
                contacts += 1;
            }
        }
        if contacts == 0 {
            return Err(format!("储罐没有接入主管道 {:?}", t.pos));
        }
        result.push(
            json!({"pump":pump.center(),"tank":t.center(),"direction":d*4,
            "fluid":material,"threshold":threshold,"mode":if overflow{"overflow"}else{"top-up"}}),
        );
    }
    if !survey {
        segments(b, edges, &bridges)?;
    }
    // Only the fluid identity propagates through a pump in both directions.
    for (a, z) in bridges {
        edges.entry(a).or_default().insert(z);
        edges.entry(z).or_default().insert(a);
    }
    Ok(result)
}

pub(super) fn verify(spec: &Value, measured: &Value, seconds: u64) -> Result<()> {
    let expected = rows(&spec["liquid_controls"])?;
    let records = rows(&measured["liquid_controls"])?;
    if records.len() != expected.len() {
        return Err("液位泵采样数量错误".into());
    }
    for (rule, r) in expected.iter().zip(records) {
        let low = num(&r["minimum"])?;
        let high = num(&r["maximum"])?;
        let quantity = num(&r["pumped"])?;
        let working = integer(&r["active_ticks"])?;
        let ticks = seconds * 60;
        let multiplier = match rule["pump_quality"].as_str() {
            Some(grade) => 1. + 0.3 * data().levels[grade],
            None => 1.,
        };
        if !super::equivalent(&r["rule"], rule)
            || rule["receiver"].is_object() && r["connected"] != true
            || r["ticks"] != ticks
            || working > ticks
            || low < 0.
            || low > high
            || high
                > if rule["sensor"] == "pipe" {
                    100.01
                } else {
                    25000.01
                }
            || quantity < 0.
            || quantity > 20. * multiplier * working as f64 + 1e-3
            || (quantity > 0.) != (working > 0)
        {
            return Err(format!("液位、泵送量或采样时长与设备不符 {}", rule["pump"]));
        }
    }
    Ok(())
}

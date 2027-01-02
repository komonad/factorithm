//! Reconstruct the heat graph and its burner controls from the exchange string.
//! Device contacts include corners. Pipe and tower connections are orthogonal.

use super::{near, num, Result};
use crate::board::*;
use crate::catalog::data;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A shared fuel line has one upstream path, with no side loads or cycles.
fn fuel_inlet(b: &Board, mut p: P, left: i32) -> Result<&Entity> {
    let mut visited = BTreeSet::new();
    while let Some(belt) = b.get(p).filter(|e| BeltTier::by_name(&e.name).is_some()) {
        if !visited.insert(p) {
            return Err(format!("供热燃料带成环 {p:?}"));
        }
        if belt.name.ends_with("underground-belt") && belt.attrs["type"] == "output" {
            let upstream = (1..=BeltTier::by_name(&belt.name).unwrap().reach()).find_map(|n| {
                b.get(p.step(belt.d, -n))
                    .filter(|e| e.name == belt.name && e.d % 2 == belt.d % 2)
            });
            p = upstream
                .filter(|e| e.d == belt.d && e.attrs["type"] == "input")
                .ok_or_else(|| format!("供热燃料地下带未配对 {p:?}"))?
                .pos;
            continue;
        }
        let mut incoming = p.neighbors().into_iter().filter(|&q| {
            b.get(q).is_some_and(|e| {
                (e.name == LOAD || BeltTier::by_name(&e.name).is_some())
                    && q.step(e.d, 1) == p
                    && e.attrs["type"] != "input"
            })
        });
        let q = incoming
            .next()
            .ok_or_else(|| format!("供热燃料带断开 {p:?}"))?;
        if incoming.next().is_some() || p.step(belt.d, 1) == q {
            return Err(format!("供热燃料带接入错误 {p:?}"));
        }
        p = q;
    }
    b.get(p)
        .filter(|e| {
            e.name == LOAD
                && e.d == E
                && e.pos.0 == left
                && e.attrs["type"] == "output"
                && e.attrs["filter_mode"] == "whitelist"
        })
        .ok_or_else(|| format!("供热塔缺少燃料入口 {p:?}"))
}

fn supply(b: &Board, tower: &Entity, left: i32, target: i64) -> Result<(String, P, bool, u32)> {
    let p = tower.pos;
    let signal = json!({"type":"virtual","name":"signal-T"});
    let control = &tower.attrs["control_behavior"];
    if control["read_temperature"] != true || control["temperature_signal"] != signal {
        return Err(format!("供热塔缺少温度信号 {p:?}"));
    }
    let id = tower.attrs["entity_number"]
        .as_u64()
        .ok_or("供热塔实体编号缺失")? as usize;
    for q in square(p, 5) {
        let Some(arm) = b.get(q).filter(|e| {
            e.name == "burner-inserter" && b.get(q.step(e.d, -1)).is_some_and(|t| t.pos == p)
        }) else {
            continue;
        };
        let pickup = q.step(arm.d, 1);
        let source = fuel_inlet(b, pickup, left)?;
        let filters = source.attrs["filters"]
            .as_array()
            .ok_or("供热燃料过滤条件缺失")?;
        let fuel = filters
            .first()
            .and_then(|f| f["name"].as_str())
            .ok_or("供热燃料缺失")?;
        if filters.len() != 2
            || filters[1]["name"] != fuel
            || !matches!(fuel, "solid-fuel" | "rocket-fuel" | "coal")
        {
            return Err("供热燃料与入口过滤条件不匹配".into());
        }
        let a = arm.attrs["entity_number"]
            .as_u64()
            .ok_or("燃料机械臂实体编号缺失")? as usize;
        let mut wires = b
            .wires
            .iter()
            .filter(|w| [w[0], w[2]].iter().any(|&i| i == id || i == a));
        let condition = json!({"circuit_enabled": true,
            "circuit_condition":{"first_signal": signal,"constant":target,"comparator":"<"}});
        if !wires
            .next()
            .is_some_and(|w| *w == [a, 1, id, 1] || *w == [id, 1, a, 1])
            || wires.next().is_some()
            || arm.attrs["control_behavior"] != condition
        {
            return Err(format!("供热塔温控回路错误 {p:?}"));
        }
        let seed = crate::heat::self_fueled::seed_count(&tower.attrs["items"], fuel)?;
        let adapter = pickup == source.pos.step(E, 1)
            && b.get(pickup).is_some_and(|e| {
                e.d == E && BeltTier::by_name(&e.name).is_some_and(|tier| e.name == tier.ground)
            });
        if seed > 0 && !adapter && crate::heat::buried_supply(b, pickup) != Some(source.pos) {
            return Err(format!("点火塔缺少直连燃料带 {p:?}"));
        }
        return Ok((fuel.to_owned(), source.pos, pickup == source.pos, seed));
    }
    Err(format!("供热塔缺少供料臂 {p:?}"))
}

pub(super) fn check(b: &Board) -> Result<(Value, u64)> {
    if b.entities.iter().any(|e| {
        e.name == "burner-inserter"
            && e.attrs["filters"][0]["name"].is_string()
            && b.get(e.pos.step(e.d, -1)).is_some_and(|v| v.name == TOWER)
    }) {
        let record = crate::heat::self_fueled::inspect(b)?;
        let startup = super::integer(&record["estimated_startup_s"])?;
        return Ok((record, startup));
    }
    let db = data();
    let t = &db.thermal;
    let mut pipes = BTreeSet::new();
    let mut towers = BTreeMap::new();
    let mut roots = BTreeSet::new();
    for e in &b.entities {
        match e.name.as_str() {
            HEAT => {
                pipes.insert(e.pos);
            }
            TOWER => {
                towers.insert(e.pos, e);
                for &(dx, dy, d) in &t.ports {
                    roots.insert((e.pos + P(dx, dy)).step((d / 4) as u8, 1));
                }
            }
            "heat-interface" => return Err("检测到调试热源".into()),
            _ => {}
        }
    }
    let first = towers.keys().next().copied().ok_or("寒冷地表缺少供热塔")?;
    let mut pending = vec![first];
    let mut connected = BTreeSet::from([first]);
    while let Some(p) = pending.pop() {
        if pipes.contains(&p) {
            for q in p.neighbors() {
                let Some(e) = b.get(q) else { continue };
                if (e.name == HEAT
                    || (e.name == TOWER
                        && t.ports
                            .iter()
                            .any(|&(dx, dy, d)| (e.pos + P(dx, dy)).step((d / 4) as u8, 1) == p)))
                    && connected.insert(e.pos)
                {
                    pending.push(e.pos);
                }
            }
            continue;
        }
        for &(dx, dy, d) in &t.ports {
            let q = (p + P(dx, dy)).step((d / 4) as u8, 1);
            let next = if pipes.contains(&q) { q } else { q + P(dx, dy) };
            if (pipes.contains(&q) || towers.contains_key(&next)) && connected.insert(next) {
                pending.push(next);
            }
        }
    }
    if !towers.keys().all(|p| connected.contains(p)) {
        return Err("供热塔之间缺少连通的热接口".into());
    }
    let mut distances = BTreeMap::new();
    let mut queue = VecDeque::new();
    for &p in roots.intersection(&pipes) {
        distances.insert(p, 1usize);
        queue.push_back(p);
    }
    while let Some(p) = queue.pop_front() {
        for q in p.neighbors() {
            if pipes.contains(&q) && !distances.contains_key(&q) {
                distances.insert(q, distances[&p] + 1);
                queue.push_back(q);
            }
        }
    }
    if pipes.len() != distances.len() {
        return Err("存在未接通供热塔的热管".into());
    }
    let mut consumers = 0;
    let mut watts = 0.;
    for e in &b.entities {
        let Some(&load) = db.heat_watts.get(&e.name).filter(|&&v| v > 0.) else {
            continue;
        };
        if !e
            .contact()
            .any(|p| pipes.contains(&p) || b.get(p).is_some_and(|other| other.name == TOWER))
        {
            return Err(format!("设备缺少热源接触 {} {:?}", e.name, e.pos));
        }
        consumers += 1;
        watts += load;
    }
    let capacity = towers.len() as f64 * crate::heat::tower_watts();
    if watts > capacity {
        return Err("供热功率不足".into());
    }
    let longest = distances.values().max().copied().unwrap_or(0);
    let (target, seconds) = crate::heat::profile(b, watts, towers.len(), &distances)?;
    let left = b.bounds().0 .0;
    let mut fuels = BTreeSet::new();
    let mut inlets = BTreeSet::new();
    let mut direct = 0;
    let mut ignition = Vec::new();
    let mut seed = 0u64;
    for e in towers.values() {
        let (fuel, source, starts, count) = supply(b, e, left, target)?;
        seed += u64::from(count);
        ignition.push(json!({"x":e.pos.0,"y":e.pos.1,"count":count}));
        fuels.insert(fuel);
        inlets.insert(source.1);
        direct += usize::from(starts);
    }
    if (direct == 0 && seed == 0)
        || inlets.last().unwrap() - inlets.first().unwrap() + 1 != inlets.len() as i32
    {
        return Err("供热燃料缺少点火入口或同类入口不相邻".into());
    }
    if fuels.len() != 1 {
        return Err("多个供热塔的燃料种类不一致".into());
    }
    let fuel = fuels.into_iter().next().unwrap();
    let joules = t.fuels[&fuel];
    let heat = joules * t.effectivity;
    let mut record = json!({
        "consumers":consumers,"watts":watts,"capacity_watts":capacity,"sources":towers.len(),
        "pipes":pipes.len(),"longest_path":longest,"setpoint_c":target,"fuel":fuel,"fuel_joules":joules,
        "heat_joules":heat,"tower_capacity":t.tower_capacity,"pipe_capacity":t.pipe_capacity,
        "freezing_c":t.freezing,"fuel_per_s":watts/heat,
        "heat_capacity":towers.len() as f64*t.tower_capacity+pipes.len() as f64*t.pipe_capacity
    });
    if seed > 0 {
        record["belt_start"] = json!(true);
        record["seed"] = json!(seed);
        record["ignition"] = json!(ignition);
    }
    Ok((record, seconds))
}

fn same_field(key: &str, expected: &Value, observed: &Value) -> Result<bool> {
    // The Lua JSON encoder represents a table without indexed elements as {}.
    if key == "edge_columns"
        && expected.as_array().is_some_and(Vec::is_empty)
        && observed.as_object().is_some_and(|o| o.is_empty())
    {
        return Ok(true);
    }
    Ok(observed == expected || expected.is_number() && near(num(observed)?, num(expected)?))
}

pub(super) fn verify(
    site: &str,
    expected: &Value,
    h: &Value,
    warmup: u64,
    seconds: u64,
) -> Result<()> {
    if expected.is_null() {
        return Ok(());
    }
    let fields = expected.as_object().ok_or("供热配置错误")?;
    for (key, value) in fields {
        if !same_field(key, value, &h[key])? {
            return Err(format!("供热实测与蓝图参数不一致 · {key}"));
        }
    }
    if expected["self_fueled"] == true || expected["belt_start"] == true {
        super::supply::verify(h)?;
    }
    let freezing = num(&expected["freezing_c"])?;
    let min = num(&h["minimum_c"])?;
    let max = num(&h["maximum_c"])?;
    let fuel = num(&h["fuel_used"])?;
    let net = num(&h["net_watts"])? * seconds as f64 + num(&h["stored_delta_j"])?;
    if h["planet"] != site
        || num(&h["freezable"])? < num(&expected["consumers"])?
        || num(&h["initial_c"])? >= freezing
        || min < freezing
        || min > max
        || max > data().thermal.maximum
        || (num(&h["prototype_watts"])? - num(&expected["watts"])?).abs() > 1.
        || h["checked_ticks"] != seconds * 60
        || h["frozen_ticks"] != 0
        || h["fueled_sources"] != expected["sources"]
        || !h["ready_tick"]
            .as_u64()
            .is_some_and(|tick| tick > 0 && tick <= warmup * 60)
        || fuel < 0.
        || num(&h["startup_fuel"])? <= 0.
        || num(&h["feeder_fuel"])? < 0.
        || (net - fuel * num(&expected["heat_joules"])?).abs() > 1.
    {
        return Err(format!("供热、冻结或能量平衡校验失败 · {site}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distributed() -> Board {
        let mut b = Board::default();
        let job = crate::plan::Job::parse(
            r#"{"surface":"aquilo","per_min":{"iron-gear-wheel":60},"raw":["iron-plate"]}"#,
        )
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let size = P(120, 100);
        for y in 0..6 {
            for x in 0..32 {
                b.beacon(P(11 + 3 * x, 9 + 4 * y)).unwrap();
            }
        }
        crate::heat::reserve(&mut b, size, &plan, 0, &job).unwrap();
        crate::heat::grow(&mut b, size, &[], &[]).unwrap();
        crate::heat::finish(&mut b).unwrap();
        for (i, e) in b.entities.iter_mut().enumerate() {
            e.attrs["entity_number"] = json!(i + 1)
        }
        b
    }

    #[test]
    fn shared_fuel_requires_an_unbroken_path_and_a_real_bridge() {
        let quality = crate::quality::Quality {
            heating_towers: crate::quality::Grade::Normal,
            ..Default::default()
        };
        quality.build(Default::default(), || {
            let b = distributed();
            let (record, _) = check(&b).unwrap();
            assert!(record["sources"].as_u64().unwrap() > 2);
            let mut bad = b.clone();
            let line = bad.occ[&P(5, 0)];
            bad.entities[line].d = W;
            assert!(check(&bad).is_err());
            let mut broken = b;
            let bridge = broken.occ[&P(5, 1)];
            broken.entities[bridge].name = "pipe".into();
            assert!(check(&broken).is_err());
        });
    }

    #[test]
    fn a_frozen_pickup_needs_a_valid_preloaded_tower() -> Result<()> {
        let mut b = Board::default();
        b.port(P(0, 2), "solid-fuel", false)?;
        b.belt(P(1, 2), E)?;
        let tower = b.add(TOWER, P(4, 2), N, json!({
            "control_behavior":{"read_temperature":true,"temperature_signal":{"type":"virtual","name":"signal-T"}}
        }))?;
        let arm = b.add("burner-inserter", P(2, 2), W, json!({}))?;
        b.wire(tower, arm, 1);
        b.add(HEAT, P(4, 0), N, json!({}))?;
        for x in 1..4 {
            b.add(HEAT, P(x, 0), N, json!({}))?;
        }
        b.add(HEAT, P(1, 1), N, json!({}))?;
        for (i, e) in b.entities.iter_mut().enumerate() {
            e.attrs["entity_number"] = json!(i + 1);
        }
        crate::heat::finish(&mut b)?;
        assert!(check(&b).is_err());
        b.entities[tower].attrs["items"] = crate::heat::self_fueled::requests("solid-fuel", 12)?;
        let (data, _) = check(&b)?;
        assert_eq!(data["belt_start"], true);
        assert_eq!(data["seed"], 12);
        b.entities[tower].attrs["items"][0]["id"]["name"] = json!("coal");
        assert!(check(&b).is_err());
        Ok(())
    }

    #[test]
    fn empty_heat_contacts_roundtrip_as_an_empty_lua_table() -> Result<()> {
        assert!(same_field("edge_columns", &json!([]), &json!({}))?);
        assert!(!same_field("edge_columns", &json!([3]), &json!({}))?);
        assert!(!same_field("edge_columns", &json!([]), &json!({"x":3}))?);
        assert!(!same_field("edge_columns", &json!([]), &Value::Null)?);
        assert!(!same_field("ignition", &json!([]), &json!({}))?);
        Ok(())
    }

    #[test]
    fn feeder_underpasses_end_at_the_first_matching_mouth() {
        let mut b = Board::default();
        b.port(P(0, 4), "solid-fuel", false).unwrap();
        b.belt(P(1, 4), E).unwrap();
        b.underground(P(2, 4), P(7, 4), E, 1).unwrap();
        b.belt(P(8, 4), E).unwrap();
        assert_eq!(fuel_inlet(&b, P(8, 4), 0).unwrap().pos, P(0, 4));
        b.add(
            "turbo-underground-belt",
            P(5, 4),
            W,
            json!({"type":"input"}),
        )
        .unwrap();
        assert!(fuel_inlet(&b, P(8, 4), 0).is_err());
    }
}

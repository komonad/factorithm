//! Starting inventory belongs to real fuel slots. The blueprint has no
//! continuing source of tower fuel other than the factory's own production.
use super::{network::Network, startup, Board, HEAT, LOAD, N, P, TOWER};
use crate::{catalog::data, plan::Answer};
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn stack_size(fuel: &str) -> Answer<u32> {
    match fuel {
        "solid-fuel" => Ok(50),
        "rocket-fuel" => Ok(20),
        _ => Err("自供热塔需要固体燃料或火箭燃料".into()),
    }
}

pub(crate) fn sensor() -> Value {
    json!({"read_temperature":true,"temperature_signal":{"type":"virtual","name":"signal-T"}})
}

pub(crate) fn control(target: i64) -> Value {
    json!({"circuit_enabled":true,"circuit_condition":{"first_signal":{"type":"virtual","name":"signal-T"},"constant":target,"comparator":"<"}})
}

fn filters(fuel: &str) -> Value {
    json!([{"index":1,"name":fuel,"quality":"normal","comparator":"="}])
}

pub(crate) fn requests(fuel: &str, seed: u32) -> Answer<Value> {
    let db = data();
    let size = db
        .inventory_stack(fuel)
        .filter(|&n| n > 0 && db.thermal.fuels.contains_key(fuel))
        .ok_or("缺少供热燃料的堆叠上限")? as u32;
    if seed > 2 * size {
        return Err(format!("供热塔最多预置 {} 件 {fuel}", 2 * size));
    }
    let slots = (0..seed.div_ceil(size))
        .map(|i| json!({"inventory":1,"stack":i,"count":size.min(seed-i*size)}))
        .collect::<Vec<_>>();
    Ok(json!([{"id":{"name":fuel,"quality":"normal"},"items":{"in_inventory":slots}}]))
}

/// The arm faces the pickup. Positive offsets move clockwise along the tower.
pub(crate) fn install(
    b: &mut Board,
    center: P,
    toward: u8,
    offset: i32,
    fuel: &str,
    seed: u32,
) -> Answer<()> {
    if toward >= 4 || !(-1..=1).contains(&offset) {
        return Err("供热塔投料方向或偏移无效".into());
    }
    let hand = center.step(toward, 2).step(toward + 1, offset);
    if b.get(hand).is_some() || crate::board::square(center, 3).any(|p| b.get(p).is_some()) {
        return Err(format!("供热塔或供料机械臂重叠 {center:?}"));
    }
    stack_size(fuel)?;
    let mut attrs = json!({"control_behavior":sensor()});
    let seed_items = requests(fuel, seed)?;
    if seed > 0 {
        attrs["items"] = seed_items;
    }
    let tower = b.add(TOWER, center, N, attrs)?;
    let arm = b.add(
        "burner-inserter",
        hand,
        toward,
        json!({"filter_mode":"whitelist","filters":filters(fuel),"control_behavior":control(60)}),
    )?;
    b.tag(hand, fuel);
    b.wire(tower, arm, 1);
    Ok(())
}

pub(crate) fn seed_count(items: &Value, fuel: &str) -> Answer<u32> {
    if items.is_null() {
        return Ok(0);
    }
    let slots = items[0]["items"]["in_inventory"]
        .as_array()
        .ok_or("供热塔缺少启动库存槽")?;
    let n = slots
        .iter()
        .try_fold(0u64, |n, e| n.checked_add(e["count"].as_u64()?))
        .and_then(|v| u32::try_from(v).ok())
        .ok_or("供热塔启动库存数量无效")?;
    if n == 0 || *items != requests(fuel, n)? {
        return Err("供热塔启动库存物品、品质或槽位错误".into());
    }
    Ok(n)
}

/// A burner hand can exhaust its initial energy chasing a moving stack.
/// Keep the full charge in the towers when the material balance cannot
/// replace fuel at the combined burn rate during initial warmup.
pub(super) fn prime_hands(b: &mut Board, available_watts: f64) -> Answer<()> {
    let peak = b.entities.iter().filter(|e| e.name == TOWER).count() as f64 * super::tower_watts();
    if available_watts < peak {
        return Ok(());
    }
    for i in 0..b.entities.len() {
        let e = &b.entities[i];
        if e.name != "burner-inserter" || !e.attrs["items"].is_null() {
            continue;
        }
        let Some(k) = e.attrs["filters"][0]["name"].as_str() else {
            continue;
        };
        let Some(port) = b
            .get(e.pos.step(e.d, 1))
            .filter(|v| v.name.ends_with("-belt"))
        else {
            continue;
        };
        if port.attrs["type"] != "input"
            && !b
                .get(port.pos.step(port.d, 1))
                .is_some_and(|v| v.name.ends_with("-belt"))
        {
            continue;
        }
        let Some(&j) = b.occ.get(&e.pos.step(e.d, -1)) else {
            continue;
        };
        let tower = &b.entities[j];
        if tower.name != TOWER {
            continue;
        }
        let seed = seed_count(&tower.attrs["items"], k)?;
        if seed < 2 {
            continue;
        }
        let (charge, first) = (requests(k, seed - 1)?, requests(k, 1)?);
        b.entities[j].attrs["items"] = charge;
        b.entities[i].attrs["items"] = first;
    }
    Ok(())
}

type BurnerSettings = Vec<(usize, i64)>;

fn report(b: &Board, audit: bool) -> Answer<(Value, BurnerSettings)> {
    let db = data();
    let t = &db.thermal;
    for e in &b.entities {
        match e.name.as_str() {
            LOAD if e.attrs["type"] == "output"
                && e.attrs["filters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|f| matches!(f["name"].as_str(), Some("solid-fuel" | "rocket-fuel"))) =>
            {
                return Err("厂内供热不能使用永续燃料入口".into())
            }
            "heat-interface" => return Err("供热网络不能使用调试热源".into()),
            _ => {}
        }
    }
    let Network {
        towers,
        pipes,
        neighbors,
        groups,
        counts,
        distance,
    } = Network::trace(b)?;
    let mut watts = 0.;
    let mut consumers = 0;
    let mut mandatory = vec![0.; counts.len()];
    for e in &b.entities {
        let Some(&load) = db.heat_watts.get(&e.name).filter(|&&q| q > 0.) else {
            continue;
        };
        let zones = e
            .contact()
            .filter_map(|p| b.get(p))
            .filter(|other| matches!(other.name.as_str(), HEAT | TOWER))
            .map(|other| groups[&other.pos])
            .collect::<BTreeSet<_>>();
        if zones.is_empty() {
            return Err(format!("{} {:?} 缺少供热接触", e.name, e.pos));
        }
        if zones.len() == 1 {
            mandatory[*zones.first().unwrap()] += load;
        }
        consumers += 1;
        watts += load;
    }
    let n = towers.len();
    if watts > n as f64 * super::tower_watts()
        || counts
            .iter()
            .zip(&mandatory)
            .any(|(&count, &q)| q > count as f64 * super::tower_watts())
    {
        return Err("局部热网供热能力不足".into());
    }
    let longest = *distance.values().max().unwrap();
    let peak = mandatory
        .iter()
        .zip(&counts)
        .map(|(&w, &k)| w / k as f64)
        .fold(watts / n as f64, f64::max);
    let target = 10
        * ((t.freezing + 30. + longest as f64 * super::charge::gradient(peak)) / 10.).ceil() as i64;
    if target as f64 >= t.maximum {
        return Err("局部热网最远距离超过热源温差上限".into());
    }
    // Propagate the deepest terminal back along every shortest path.
    // A tied terminal contributes to the required reach of both towers.
    let mut reach = distance.clone();
    let mut order = distance.keys().copied().collect::<Vec<_>>();
    order.sort_unstable_by_key(|p| std::cmp::Reverse(distance[p]));
    for p in order {
        let d = reach[&p];
        for &q in neighbors.get(&p).into_iter().flatten() {
            if distance[&q] + 1 == distance[&p] {
                reach.insert(q, reach[&q].max(d));
            }
        }
    }
    let gates = super::ignition::inspect(b)?;
    let mut arms = Vec::new();
    let mut ignition = Vec::new();
    let mut fuel = None;
    let mut seed = 0u64;
    for (&center, &ix) in &towers {
        let tower = &b.entities[ix];
        if tower.attrs["control_behavior"] != sensor() {
            return Err(format!("供热塔温度信号不匹配 {center:?}"));
        }
        let id = tower.attrs["entity_number"]
            .as_u64()
            .unwrap_or(ix as u64 + 1) as usize;
        let mut connected = b.wires.iter().filter(|w| w[0] == id || w[2] == id);
        let &[a, ka, z, kz] = connected.next().ok_or("供热塔缺少温控回路")?;
        let other = if a == id { z } else { a };
        if ka != 1
            || kz != 1
            || connected.next().is_some()
            || b.wires
                .iter()
                .filter(|w| w[0] == other || w[2] == other)
                .count()
                != 1
        {
            return Err("每座塔需要独立的温控回路".into());
        }
        let (arm_id, arm) = b
            .entities
            .iter()
            .enumerate()
            .find(|(i, e)| {
                e.attrs["entity_number"].as_u64().unwrap_or((*i + 1) as u64) == other as u64
            })
            .ok_or("供热塔投料臂缺失")?;
        let k = arm.attrs["filters"][0]["name"]
            .as_str()
            .ok_or("燃料投料臂缺少过滤条件")?;
        stack_size(k)?;
        if arm.name != "burner-inserter"
            || b.get(arm.pos.step(arm.d, -1))
                .is_none_or(|e| e.pos != center)
            || arm.attrs["filter_mode"] != "whitelist"
            || arm.attrs["filters"] != filters(k)
        {
            return Err(format!("供热塔温控或过滤条件无效 {center:?}"));
        }
        let src = b
            .get(arm.pos.step(arm.d, 1))
            .ok_or_else(|| format!("供热塔缺少燃料取货点 {center:?}"))?;
        let made = |r: &str| {
            db.recipes
                .get(r)
                .is_some_and(|r| r.outputs.iter().any(|(name, _)| name == k))
        };
        if !(src.name.ends_with("belt")
            || src.name.ends_with("splitter")
            || src.name.ends_with("-chest")
            || made(&src.recipe))
        {
            return Err(format!("供热塔取货点不提供厂内燃料 {center:?}"));
        }
        if fuel.replace(k).is_some_and(|f| f != k) {
            return Err("供热塔燃料类型不一致".into());
        }
        let amount = seed_count(&tower.attrs["items"], k)?;
        let pickup = arm.pos.step(arm.d, 1);
        // Once the delivery line is warm, the main towers can back-feed
        // a relay. Its own target only needs to cover its local branch.
        let backup = gates.iter().any(|pin| {
            made(&src.recipe)
                || (counts[groups[&center]] > 1
                    && pickup.step(pin.d, pickup.distance(pin.p)) == pin.p)
        });
        let setpoint = if backup {
            10 * ((t.freezing + 30. + reach[&center] as f64 * super::charge::gradient(peak)) / 10.)
                .ceil() as i64
        } else {
            target
        };
        if audit && arm.attrs["control_behavior"] != control(setpoint) {
            return Err(format!("供热塔温控阈值与热网不符 {center:?}"));
        }
        let feeder = seed_count(&arm.attrs["items"], k)?;
        if feeder > 1 {
            return Err("点火机械臂预装超过一件燃料".into());
        }
        seed += u64::from(amount) + u64::from(feeder);
        ignition.push(json!({"x":center.0,"y":center.1,"count":amount,"network":groups[&center],"arm":[arm.pos.0,arm.pos.1]}));
        if feeder > 0 {
            ignition.last_mut().unwrap()["feeder_seed"] = json!(feeder);
        }
        if !gates.is_empty() {
            ignition.last_mut().unwrap()["setpoint_c"] = json!(setpoint);
        }
        arms.push((arm_id, setpoint));
    }
    let fuel = fuel.unwrap();
    if seed == 0 {
        return Err("厂内燃料生产线需要启动库存".into());
    }
    if audit
        && !b.entities.iter().any(|e| {
            db.recipes
                .get(&e.recipe)
                .is_some_and(|r| r.outputs.iter().any(|(name, _)| name == fuel))
        })
    {
        return Err("没有生产供热燃料的设备".into());
    }
    let joules = t.fuels[fuel];
    let heat = joules * t.effectivity;
    // Feeders start in parallel. The capacity denominator covers the whole
    // factory while the temperature gradient belongs to a single feed.
    let paths = pipes.iter().map(|p| distance[p]);
    let estimated = if gates.len() > 1 {
        super::compact::startup_gradient(
            watts * 0.75,
            n,
            paths,
            1. + watts / gates.len() as f64 / 15e6,
        )
    } else {
        startup(watts, n, paths)
    };
    Ok((
        json!({"self_fueled":true,"ignition":ignition,"seed":seed,"networks":counts.len(),"edge_columns":super::network::columns(b),
        "consumers":consumers,"watts":watts,"capacity_watts":n as f64*super::tower_watts(),"sources":n,
        "pipes":pipes.len(),"longest_path":longest,"setpoint_c":target,"fuel":fuel,"fuel_joules":joules,
        "heat_joules":heat,"tower_capacity":t.tower_capacity,"pipe_capacity":t.pipe_capacity,
        "freezing_c":t.freezing,"fuel_per_s":watts/heat,"estimated_startup_s":estimated,
        "heat_capacity":n as f64*t.tower_capacity+pipes.len() as f64*t.pipe_capacity}),
        arms,
    ))
}

const FEED_PHASE: usize = 4;

/// Compare a full-power start against charging the whole grid under
/// steady demand. Refilling a fluid-fed machine also depends on competing
/// input inventories, so neither estimate determines a precise thaw time.
pub(super) fn charge_budget(
    heat: &Value,
    loads: &Value,
    plan: &crate::plan::Plan,
) -> Option<(f64, Option<u64>)> {
    if heat["self_fueled"] != true {
        return None;
    }
    let item = heat["fuel"].as_str()?;
    let energy = heat["heat_joules"].as_f64()?;
    let rated = heat["capacity_watts"].as_f64()?;
    let stock = heat["seed"].as_f64()? * energy;
    let startup = heat["estimated_startup_s"].as_f64()?;
    if stock >= startup * rated || rated <= 0. {
        return None;
    }
    let production = loads
        .as_array()?
        .iter()
        .filter_map(|row| {
            let recipe = row["recipe"].as_str()?;
            let process = plan.processes.iter().find(|op| op.recipe == recipe)?;
            Some(row["capacity_s"].as_f64()? * process.outputs.get(item)?)
        })
        .sum::<f64>();
    let supply = production * energy;
    if supply <= 0. || supply >= rated {
        return None;
    }
    let draw = heat["watts"].as_f64()?;
    let total =
        heat["heat_capacity"].as_f64()? * (heat["setpoint_c"].as_f64()? - super::charge::AMBIENT);
    let seed_s = stock / rated;
    let deficit = (total - seed_s * (rated - draw)).max(0.);
    let seconds = if supply > draw {
        seed_s + deficit / (supply - draw)
    } else {
        f64::INFINITY
    };
    Some((
        supply,
        seconds
            .is_finite()
            .then(|| seconds.max(startup).ceil() as u64),
    ))
}

pub(crate) fn record_budget(m: &mut Value, heat: &Value, loads: &Value, plan: &crate::plan::Plan) {
    if let Some((supply, seconds)) = charge_budget(heat, loads, plan) {
        m["fuel_power_watts"] = json!(supply);
        m["grid_charge_s"] = json!(seconds);
    }
}

/// A missing full-charge time leaves an open interval when production
/// cannot fill the network while serving its steady heat load.
pub(crate) fn warmup(m: &Value) -> Option<(u64, u64)> {
    let nominal = m["estimated_startup_s"].as_u64()?;
    let charge = match m["grid_charge_s"].as_u64() {
        Some(t) => t.max(nominal),
        None if m["fuel_power_watts"].is_number() => u64::MAX,
        None => nominal,
    };
    Some((nominal, charge))
}

pub(crate) fn exceeds_warmup(job: &crate::plan::Job, m: &Value) -> bool {
    job.warmup
        .as_u64()
        .filter(|&n| n > 0)
        .zip(warmup(m))
        .is_some_and(|(target, (nominal, charge))| nominal == charge && nominal > target)
}

pub(crate) fn startup_alternative(
    candidate: &crate::report::Candidate,
    plan: &crate::plan::Plan,
    trial: usize,
) -> Option<usize> {
    charge_budget(&candidate.heating, &candidate.loads, plan).map(|_| trial ^ FEED_PHASE)
}

/// Advancing a full period retains the feeder density while changing
/// the supply placement and the routing seed.
pub(crate) fn next_feed_layout(trial: usize) -> Option<usize> {
    trial.checked_add(2 * FEED_PHASE)
}

/// Alternate coverage of the returning coolant bays with a design sized
/// for steady-state heat demand as the search advances through sections.
pub(crate) fn distributed(job: &crate::plan::Job, trial: usize) -> bool {
    let economical =
        matches!(job.objective.as_str(), "cost" | "cost_index") || job.max_cost.is_some();
    (trial / FEED_PHASE).is_multiple_of(2) != economical
}

/// Opposing taps keep both thermal approaches open during material routing.
/// A tap off the ignition path can retire when the backbone supplies its
/// contacts and every remaining network fits within its own thermal budget.
pub(super) fn consolidate(b: &Board, base: &Board, size: P) -> Option<Board> {
    let removable = |p: P| {
        !crate::geometry::heating_sockets()
            .any(|(x, y, _)| base.get(p + P(x, y)).is_some_and(|e| e.name == HEAT))
    };
    let mut removed = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut active = b.entities.iter().filter(|e| e.name == TOWER).count();
    let minimum = (super::heating(b) / super::tower_watts()).ceil() as usize;
    for (i, hand) in b.entities.iter().enumerate() {
        if active <= minimum {
            break;
        }
        if hand.name != "burner-inserter" {
            continue;
        }
        let Some(source) = b.get(hand.pos.step(hand.d, -1)) else {
            continue;
        };
        if source.name != TOWER || source.attrs["items"].is_array() || !removable(source.pos) {
            continue;
        }
        let pair = [i + 1, b.occ[&source.pos] + 1];
        if b.wires
            .iter()
            .any(|[a, _, z, _]| pair.contains(a) != pair.contains(z))
        {
            continue;
        }
        active -= 1;
        removed.extend([source.pos, hand.pos]);
        ids.extend(pair);
    }
    if removed.is_empty() {
        return None;
    }

    let mut candidate = b.clone();
    for e in &b.entities {
        if e.name == HEAT && base.get(e.pos).is_none_or(|t| t.name != HEAT) {
            removed.insert(e.pos);
        }
    }
    candidate.wires.retain(|w| !ids.contains(&w[0]));
    candidate.remove_unwired(&removed);
    super::grow(&mut candidate, size, &[], &[]).ok()?;
    candidate.open_spans().ok()?;
    super::forest::refine(&mut candidate, base, size).ok()?;
    super::prime::connect(&mut candidate).ok()?;
    super::ignition::monitor(&mut candidate).ok()?;
    report(&candidate, false).ok()?;
    Some(candidate)
}

/// Prime the final set of burners after routing proves that the fuel line can
/// thaw from its own producer. Storage on a relay only covers a short transient.
pub(crate) fn commission(b: &mut Board, fuel: &str, job: &crate::plan::Job) -> Answer<Value> {
    let stock = requests(fuel, 2 * stack_size(fuel)?)?;
    for tower in b.entities.iter_mut().filter(|e| e.name == TOWER) {
        tower.attrs["items"] = stock.clone();
    }
    if job.constraints.contains_key("heat_network") {
        super::connect(b, job)?;
        return finish(b);
    }
    let mut shared = b.clone();
    if let Ok(report) = super::connect(&mut shared, job).and_then(|()| finish(&mut shared)) {
        *b = shared;
        return Ok(report);
    }
    finish(b)
}

pub(crate) fn finish(b: &mut Board) -> Answer<Value> {
    let (h, arms) = report(b, false)?;
    for (arm, threshold) in arms {
        b.entities[arm].attrs["control_behavior"] = control(threshold);
    }
    Ok(h)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn inspect(b: &Board) -> Answer<Value> {
    report(b, true).map(|v| v.0)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::board::{E, S, W};
    #[test]
    fn real_fuel_inventory_has_two_quality_specific_slots() -> Answer<()> {
        let mut b = Board::default();
        for (fuel, amount) in [("solid-fuel", 101), ("rocket-fuel", 41), ("coal", 1)] {
            assert!(install(&mut b, P(0, 0), S, 0, fuel, amount).is_err());
        }
        assert!(b.occ.is_empty());
        install(&mut b, P(0, 0), S, -1, "solid-fuel", 51)?;
        let items = &b.get(P(0, 0)).unwrap().attrs["items"];
        assert_eq!(items[0]["id"]["quality"], "normal");
        assert_eq!(
            items[0]["items"]["in_inventory"],
            json!([
          {"inventory":1,"stack":0,"count":50},{"inventory":1,"stack":1,"count":1}])
        );
        let arm = b.get(P(1, 2)).unwrap();
        assert_eq!(arm.d, S);
        assert_eq!(arm.attrs["filters"], filters("solid-fuel"));
        assert!(install(&mut b, P(1, 4), N, 0, "rocket-fuel", 10).is_err());
        assert_eq!(b.entities.len(), 2);
        let mut invalid = requests("rocket-fuel", 40)?;
        invalid[0]["items"]["in_inventory"][1]["stack"] = json!(2);
        assert!(seed_count(&invalid, "rocket-fuel").is_err());
        Ok(())
    }
    #[test]
    fn one_seed_can_supply_distinct_heat_networks() -> Answer<()> {
        let (mut b, last) = crate::heat::ignition::cell(16)?;
        let p = last.p + P(1, 3);
        install(&mut b, p, N, -1, "solid-fuel", 0)?;
        assert!(b.get(p).unwrap().attrs["items"].is_null());
        b.add(HEAT, P(12, 1), N, json!({}))?;
        b.belt(P(12, 0), E)?;
        let result = finish(&mut b)?;
        assert_eq!(result["sources"], 2);
        assert_eq!(result["networks"], 2);
        assert_eq!(result["seed"], 16);
        assert_eq!(result, inspect(&b)?);
        let full = commission(&mut b, "solid-fuel", &crate::plan::Job::parse("{}")?)?;
        assert_eq!(full["seed"], 200);
        assert_eq!(full, inspect(&b)?);
        for (before, after) in result["ignition"]
            .as_array()
            .unwrap()
            .iter()
            .zip(full["ignition"].as_array().unwrap())
        {
            assert_eq!(before["setpoint_c"], after["setpoint_c"]);
        }
        let mut detached = b.clone();
        detached.add(HEAT, P(13, 0), N, json!({}))?;
        assert!(finish(&mut detached).is_err());
        let mut bad = b.clone();
        bad.wires.pop();
        assert!(inspect(&bad).is_err());
        let mut wrong = b.clone();
        let id = wrong.occ[&P(11, 1)];
        wrong.entities[id].attrs["filters"] = filters("rocket-fuel");
        assert!(inspect(&wrong).is_err());
        for name in ["solid-fuel", "rocket-fuel"] {
            let mut external = b.clone();
            external.port(P(0, 5), name, false)?;
            assert!(inspect(&external).is_err());
        }
        b.add("heat-interface", P(0, 5), W, json!({}))?;
        assert!(inspect(&b).is_err());
        Ok(())
    }
    #[test]
    fn neighboring_towers_must_share_opposing_heat_sockets() -> Answer<()> {
        let (mut b, _) = crate::heat::ignition::cell(18)?;
        for x in [12, 15] {
            install(&mut b, P(x, 3), N, -1, "solid-fuel", 0)?;
            for dx in 0..=1 {
                b.add(HEAT, P(x + dx, 1), N, json!({}))?;
            }
            for dx in 0..3 {
                b.belt(P(x + dx, 0), E)?;
            }
        }
        let result = finish(&mut b)?;
        assert_eq!(result["sources"], 3);
        assert_eq!(result["networks"], 2);
        assert_eq!(result, inspect(&b)?);
        Ok(())
    }
}

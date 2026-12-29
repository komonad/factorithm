//! Tie each probe to an entity before commissioning. Coordinates reported by
//! Lua are blueprint centres, while belt taps use tile coordinates.
use super::{array, equivalent, integer, num, rows, text, Result, Spec, Window};
use crate::{
    board::{Board, Entity, P},
    catalog::data,
};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn pickups(src: Cow<'_, str>, enabled: bool) -> Cow<'_, str> {
    if !enabled {
        return src;
    }
    let inspect = "local function inspect(c,at_start)";
    let tracked = "if cfg.arm_activity then track_hands(c) end";
    Cow::Owned(super::supply::apply(src.into_owned(), [
        (inspect, format!("{}\n{inspect}", include_str!("lua/pickups.lua"))),
        ("  return machines", "  if at_start then watch_pickups(c) end\n  return machines".into()),
        (tracked, format!("{tracked}\n      if event.tick%60==0 then sample_pickups(c,event.tick/60-cfg.warmup) end")),
    ]))
}

pub(super) fn shortages(src: Cow<'_, str>, enabled: bool) -> Cow<'_, str> {
    if !enabled {
        return src;
    }
    let inspect = "local function inspect(c,at_start)";
    let load = "      local fixed=e.get_recipe()";
    let status = "    ref.states[state]=(ref.states[state] or 0)+1";
    let record = "        states=ref.states,lacking=ref.lacking,";
    Cow::Owned(super::supply::apply(
        src.into_owned(),
        [
            (
                inspect,
                format!("{}\n{inspect}", include_str!("lua/shortages.lua")),
            ),
            (load, format!("{load}\n      watch_shortages(ref,fixed)")),
            (status, format!("{status}\n    trace_shortage(c,ref,code)")),
            (record, format!("{record}shortages=ref.starved,")),
            ("  local networks={}\n  for _,t in ipairs(c.spec.pipes or {}) do", "  local networks,segments={},{}\n  for j,t in ipairs(c.spec.pipes or {}) do\n    segments[j]=0".into()),
            ("local id=tostring(e.get_fluid_segment_id(1))","local id=tostring(e.get_fluid_segment_id(1))\n      segments[j]=tonumber(id)".into()),
            ("fluid_segments=networks,", "fluid_segments=networks,pipe_segments=segments,".into()),
            (
                "lanes=cfg.activity and c.spec.meters or nil,",
                "shortage_probe=true,lanes=cfg.activity and c.spec.meters or nil,".into(),
            ),
        ],
    ))
}

fn at<'a>(b: &'a Board, point: &Value, center: bool) -> Result<&'a Entity> {
    let x = num(&point[0])?;
    let y = num(&point[1])?;
    let pos = P(x.floor() as i32, y.floor() as i32);
    let e = b
        .get(pos)
        .ok_or_else(|| format!("探针位置没有设备 · {point}"))?;
    if e.pos != pos
        || center && e.center() != (x, y)
        || !center && (x.fract() != 0. || y.fract() != 0.)
    {
        return Err(format!("探针坐标与设备不符 · {point}"));
    }
    Ok(e)
}

fn regulators(b: &Board) -> Result<Vec<Value>> {
    let by_number = b
        .entities
        .iter()
        .map(|e| Ok((integer(&e.attrs["entity_number"])? as usize, e)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut out = Vec::new();
    for e in &b.entities {
        let control = &e.attrs["control_behavior"];
        if !e.name.ends_with("transport-belt")
            || control["circuit_condition"]["first_signal"]
                != json!({"name":"signal-T","type":"virtual"})
        {
            continue;
        }
        let n = integer(&e.attrs["entity_number"])? as usize;
        let mut ports = BTreeMap::new();
        for &[i, a, j, z] in &b.wires {
            let (pin, id) = if (n, 2) == (i, a) {
                (z, j)
            } else if (n, 2) == (j, z) {
                (a, i)
            } else {
                continue;
            };
            if ports.insert(pin, by_number[&id]).is_some() {
                return Err("供给计量电路端口重复".into());
            }
        }
        let debit = &ports.get(&2).ok_or("缺少供给扣减器")?.attrs["control_behavior"]
            ["arithmetic_conditions"];
        let timer =
            &ports.get(&4).ok_or("缺少供给时钟")?.attrs["control_behavior"]["decider_conditions"];
        let step = integer(&timer["outputs"][1]["constant"])?;
        let cost = debit["second_constant"]
            .as_i64()
            .filter(|&n| n < 0)
            .ok_or("扣减器常数错误")?
            .unsigned_abs();
        let item = text(&debit["first_signal"]["name"])?;
        if step == 0
            || control["circuit_read_hand_contents"] != true
            || control["circuit_contents_read_mode"] != 0
            || debit["operation"] != "*"
            || cost.checked_mul(32) != Some(integer(&timer["conditions"][0]["constant"])?)
        {
            return Err("供给计量电路无效".into());
        }
        out.push(
            json!({"tile":[e.pos.0,e.pos.1],"item":item,"step":step,"cost":cost,"belt":e.name}),
        );
    }
    Ok(out)
}

pub(super) fn bind(b: &Board, layout: &Value, spec: &mut Value) -> Result<()> {
    if b.entities.iter().any(|e|e.name=="steel-chest" && e.attrs.get("bar").is_some()) {
        let mut arms=BTreeMap::<P,Vec<Value>>::new();
        let mut chutes=BTreeSet::new();
        for e in &b.entities {
            if let Some(port)=e.ejection(){chutes.insert(port.tile);}
            let Some(stroke)=e.stroke()else{continue};
            for (p,into) in [(stroke.pickup.tile,false),(stroke.drop.tile,true)]{
                if b.get(p).is_some_and(|t|t.name=="steel-chest"){
                    let (x,y)=e.center();
                    arms.entry(p).or_default().push(json!([e.name,x,y,into]));
                }
            }
        }
        let mut bins=vec![];
        for e in b.entities.iter().filter(|e|e.name=="steel-chest"){
            let n=e.open_slots().ok_or("钢箱开放格数超出原型容量")?;
            let mut v=json!({"center":e.center(),"open":n});
            if !chutes.contains(&e.pos) {
                if let Some(edges)=arms.remove(&e.pos){v["arms"]=json!(edges);}
            }
            bins.push(v);
        }
        spec["storage"]=json!(bins);
    }
    let gates = json!(regulators(b)?);
    if layout
        .get("regulators")
        .is_some_and(|r| !equivalent(r, &gates))
    {
        return Err("计量电路声明与蓝图不符".into());
    }
    spec["regulators"] = gates;
    let mut consumers = BTreeSet::new();
    for g in rows(&layout["guards"])? {
        let e = at(b, &g["consumer"], true)?;
        let recipe = data()
            .recipes
            .get(&e.recipe)
            .ok_or("缓存下游缺少固定配方")?;
        if !consumers.insert(e.pos) {
            return Err("缓存下游重复".into());
        }
        let mut bins = BTreeSet::new();
        for bin in rows(&g["bins"])? {
            let chest = at(b, bin, true)?;
            if chest.name != "steel-chest" || !bins.insert(chest.pos) {
                return Err("缓存箱缺失或重复".into());
            }
        }
        let mut items = BTreeSet::new();
        for v in rows(&g["items"])? {
            let k = text(v)?;
            if data().is_fluid(k)
                || !recipe.inputs.iter().any(|(name, _)| name == k)
                || !items.insert(k)
            {
                return Err(format!("缓存物料与下游配方不匹配 · {k}"));
            }
        }
        if bins.is_empty() || items.is_empty() {
            return Err("缺少缓存箱或物料".into());
        }
    }
    for m in rows(&layout["meters"])? {
        let e = at(b, &m["tile"], false)?;
        if !e.name.ends_with("transport-belt")
            || m["belt"] != e.name
            || text(&m["item"])?.split('|').any(str::is_empty)
        {
            return Err("车道观测点与传送带不符".into());
        }
    }
    for key in ["guards", "meters"] {
        if let Some(value) = layout.get(key) {
            spec[key] = value.clone();
        }
    }
    Ok(())
}

fn lane_count(left: u64, right: u64, a: u64, b: u64, n: u64) -> Result<usize> {
    if left > n
        || right > n
        || a < left
        || b < right
        || (left == 0) != (a == 0)
        || (right == 0) != (b == 0)
    {
        return Err("车道占用计数无效".into());
    }
    Ok(usize::from(left > 0) + usize::from(right > 0))
}

fn surface(case: &mut Value, spec: &Spec, samples: u64) -> Result<()> {
    if integer(&case["snapshots"])? != samples || samples == 0 {
        return Err("全图传送带采样次数不符".into());
    }
    let mut remaining = spec.belts.clone();
    let mut counts = [0usize; 3];
    let mut used = 0;
    let belts = array(&mut case["surface_lanes"])?;
    for r in belts.iter() {
        let x = num(&r[0])?;
        let y = num(&r[1])?;
        let p = P(x.floor() as i32, y.floor() as i32);
        if rows(r)?.len() != 6
            || x != p.0 as f64 + 0.5
            || y != p.1 as f64 + 0.5
            || !remaining.remove(&p)
        {
            return Err("全图传送带观测位置重复或错误".into());
        }
        let (a, b) = (integer(&r[2])?, integer(&r[3])?);
        counts[lane_count(a, b, integer(&r[4])?, integer(&r[5])?, samples)?] += 1;
        used += a + b;
    }
    if !remaining.is_empty() {
        return Err("缺少全图传送带观测".into());
    }
    belts.sort_by(|a, b| {
        a[1].as_f64()
            .partial_cmp(&b[1].as_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a[0].as_f64()
                    .partial_cmp(&b[0].as_f64())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    let n = belts.len();
    case["surface_usage"] = json!({"tiles":n,"snapshots":samples,"idle":counts[0],"one_lane":counts[1],"both_lanes":counts[2],
        "occupied_fraction":used as f64/(2.*samples as f64*n.max(1) as f64)});
    Ok(())
}

pub(super) fn lanes(
    case: &mut Value,
    spec: &Spec,
    w: Window,
    activity: bool,
    surface_activity: bool,
    faults: &mut Vec<Value>,
) -> Result<()> {
    // The probe samples on global ticks divisible by 53, excluding warmup.
    let samples = (w.warmup + w.seconds) * 60 / 53 - w.warmup * 60 / 53;
    if surface_activity {
        surface(case, spec, samples)?;
    }
    if !activity || spec.raw["meters"].is_null() {
        return Ok(());
    }
    let expected = rows(&spec.raw["meters"])?;
    let measured = array(&mut case["lanes"])?;
    if expected.len() != measured.len() {
        return Err("车道探针数量不符".into());
    }
    let mut counts = [0usize; 3];
    for (a, m) in expected.iter().zip(measured) {
        if integer(&m["samples"])? != samples
            || !a
                .as_object()
                .ok_or("缺少车道探针配置")?
                .iter()
                .all(|(k, v)| equivalent(v, &m[k]))
        {
            return Err("车道探针配置不一致".into());
        }
        let seen = rows(&m["seen"])?;
        let items = rows(&m["items"])?;
        let materials = rows(&m["materials"])?;
        if seen.len() != 2 || items.len() != 2 || materials.len() != 2 {
            return Err("缺少车道记录".into());
        }
        let left = integer(&seen[0])?;
        let right = integer(&seen[1])?;
        counts[lane_count(
            left,
            right,
            integer(&items[0])?,
            integer(&items[1])?,
            samples,
        )?] += 1;
        let allowed = text(&a["item"])?.split('|').collect::<BTreeSet<_>>();
        for (lane, n) in materials.iter().zip([left, right]) {
            let observed = lane.as_object().ok_or("车道物料格式错误")?;
            if (n == 0) != observed.is_empty() {
                return Err("车道物料与占用不符".into());
            }
            for k in observed.keys().filter(|k| !allowed.contains(k.as_str())) {
                faults.push(json!(format!("车道 {} 混入 {k}", m["tile"])));
            }
        }
    }
    case["lane_usage"] = json!({"probes":expected.len(),"idle":counts[0],"one_lane":counts[1],"both_lanes":counts[2]});
    Ok(())
}

/// A total count cannot distinguish a missing probe from a duplicated one.
/// Match every measured centre, endpoint role and filter to its decoded entity.
pub(super) fn storage(spec: &Value, case: &Value, window: Window, stall: &[u64]) -> Result<()> {
    let pressure = &case["storage_pressure"];
    let Some(expected) = spec["storage"].as_array() else {
        return if pressure.is_null() { Ok(()) } else { Err("蓝图没有对应的钢箱".into()) };
    };
    let actual = rows(&case["storage"])?;
    if actual.len() != expected.len() {
        return Err("钢箱样本数量与蓝图不符".into());
    }
    if let [start, _] = stall {
        // Both the tick disabling the receivers and the last delivery tick are sampled.
        let samples = window.warmup.checked_sub(*start)
            .and_then(|t| t.checked_add(window.seconds))
            .and_then(|t| t.checked_mul(60))
            .and_then(|ticks| ticks.checked_add(1))
            .ok_or("钢箱观测窗口超出范围")?;
        if !pressure.is_object() || integer(&pressure["samples"])? != samples {
            return Err("钢箱库存观测未覆盖完整的堵塞与恢复窗口".into());
        }
    } else if !pressure.is_null() {
        return Err("钢箱观测与堵塞窗口不符".into());
    }
    let (mut lower, mut upper) = (0, 0u128);
    let mut totals = [0u64; 4];
    for (bin,record) in expected.iter().zip(actual) {
        if !equivalent(&bin["center"],&record["center"]) || bin["open"]!=record["open"] {
            return Err("钢箱位置或开放格数与蓝图不符".into());
        }
        let start=integer(&record["opening"])?;
        let end=integer(&record["closing"])?;
        if pressure.is_object() {
            let high = integer(&record["peak"])?;
            lower = lower.max(high);
            upper += u128::from(high);
            let slots = integer(&record["peak_slots"])?;
            if slots > integer(&record["open"])? || slots > high || (high == 0) != (slots == 0) {
                return Err(format!("钢箱占用与库存上限不符 · {}", bin["center"]));
            }
            for (total, field) in totals.iter_mut().zip(["before_stall", "at_release", "opening", "closing"]) {
                let count = integer(&record[field])?;
                if count > high {
                    return Err(format!("钢箱库存超过观测峰值 · {}", bin["center"]));
                }
                *total = total.checked_add(count).ok_or("钢箱库存总量超出范围")?;
            }
        }
        if bin.get("arms").is_some() {
            let supply=integer(&record["received"])?;
            let used=integer(&record["withdrawn"])?;
            if u128::from(start)+u128::from(supply)!=u128::from(end)+u128::from(used){
                return Err(format!("钢箱进出量与库存差不符 · {}",bin["center"]));
            }
        }
    }
    if pressure.is_object() {
        let peak = integer(&pressure["peak"])?;
        if peak < lower || u128::from(peak) > upper
            || integer(&pressure["before_stall"])? != totals[0]
            || integer(&pressure["at_release"])? != totals[1]
            || totals.iter().any(|&n| n > peak)
        {
            return Err("钢箱堵塞观测与各箱库存不符".into());
        }
    }
    Ok(())
}

pub(super) fn positions(spec: &Spec, case: &Value, hands: bool) -> Result<()> {
    let mut seen = BTreeSet::new();
    let expected = spec
        .observed
        .values()
        .filter(|e| e.name.ends_with("inserter"))
        .count();
    if case["arms"] != expected || integer(&case["no_target"])? > expected as u64 {
        return Err("机械臂数量或未连接计数与蓝图不符".into());
    }
    for group in ["machines", "hands", "inputs", "outputs"] {
        if group == "hands" && !hands {
            continue;
        }
        for record in rows(&case[group])? {
            let p = &record["position"];
            let (x, y) = (num(&p["x"])?, num(&p["y"])?);
            let pos = P(x.floor() as i32, y.floor() as i32);
            let e = spec
                .observed
                .get(&pos)
                .filter(|e| e.center() == (x, y) && seen.insert(pos))
                .ok_or_else(|| format!("重复或未知的设备测点 {pos:?}"))?;
            let valid = match group {
                "machines" => {
                    data().machines.contains_key(&e.name)
                        && record["name"] == e.name
                        && (e.recipe.is_empty()
                            || record["set_recipe"] == true
                            || record["recipe"] == e.recipe)
                }
                "hands" => {
                    e.name.ends_with("inserter")
                        && record["name"] == e.name
                        && record["quality"] == e.attrs["quality"]
                }
                "inputs" => {
                    e.external()
                        && !super::spec::is_output(e)
                        && if e.name == crate::board::LOAD {
                            record["kind"] == "item"
                                && record["a"] == e.attrs["filters"][0]["name"]
                                && record["b"] == e.attrs["filters"][1]["name"]
                        } else {
                            record["kind"] == "fluid"
                                && record["filter"]["name"] == e.attrs["infinity_settings"]["name"]
                        }
                }
                _ => e.external() && super::spec::is_output(e),
            };
            if !valid {
                return Err(format!("设备测点与蓝图实体不符 {pos:?}"));
            }
        }
    }
    if seen.len() + if hands { 0 } else { expected } != spec.observed.len() {
        return Err("缺少机器、机械臂或端口观测".into());
    }
    Ok(())
}

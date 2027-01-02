//! Bind probe positions, product identities and module requests to the decoded exchange string.

use super::{lab::digest, num, text, thermal, Result};
use crate::board::*;
use crate::catalog::{data, Map};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Spec {
    pub raw: Value,
    pub checksum: String,
    pub startup: u64,
    pub equipment: Value,
    pub counts: Value,
    pub belts: BTreeSet<P>,
    pub observed: BTreeMap<P, Entity>,
}

use crate::import::check_edges;
pub(super) use crate::import::is_output;

fn outlet_rates(layout: &Value) -> Result<Vec<(String, f64)>> {
    if let Some(ports) = layout["sinks"].as_array() {
        return ports
            .iter()
            .map(|v| Ok((text(&v["name"])?.to_string(), num(&v["rate"])?)))
            .collect();
    }
    let entries = layout["ports"].as_array().ok_or("缺少输出端口表")?;
    let mut ports = Vec::new();
    let mut counts = Map::<usize>::new();
    for p in entries.iter().filter(|p| p["role"] == "output") {
        let name = text(&p["item"])?;
        *counts.entry(name.into()).or_default() += 1;
        ports.push((num(&p["y"])?, name));
    }
    let targets = layout["outputs_s"].as_object().ok_or("缺少目标速率")?;
    if targets.len() != counts.len() {
        return Err("产物与端口数量不符".into());
    }
    ports.sort_by(|a, b| a.0.total_cmp(&b.0));
    ports
        .into_iter()
        .map(|(_, k)| {
            Ok((
                k.to_owned(),
                num(&layout["outputs_s"][k])? / counts[k] as f64,
            ))
        })
        .collect()
}

fn outlets(layout: &Value, b: &Board, active: &BTreeSet<&str>) -> Result<Vec<Value>> {
    let db = data();
    let mut config = crate::belts::Belts::parse(layout.get("belts"), db)?;
    if let Some(limit) = layout.get("belt_stack_size") {
        let n = limit
            .as_u64()
            .filter(|n| (1..=4).contains(n))
            .ok_or("belt_stack_size 需要 1 至 4 的整数")? as u8;
        config.input.max_layers = n;
        config.output.max_layers = n;
    }
    config.allowed.check(b)?;
    for e in b
        .entities
        .iter()
        .filter(|e| e.name == LOAD && !is_output(e))
    {
        if !config.input.stacked && e.attrs["belt_stack_size_override"] != 1 {
            return Err(format!("单层进料口没有限制堆叠高度 {:?}", e.pos));
        }
        if config.input.tier != config.allowed.primary().key
            && !crate::belts::matches_tier(b,e.pos,config.input.belt())
        {
            return Err(format!("入口传送带等级不符 {:?}", e.pos));
        }
    }
    let rates = outlet_rates(layout)?;
    let mut physical = b
        .entities
        .iter()
        .filter(|e| is_output(e))
        .collect::<Vec<_>>();
    physical.sort_by_key(|e| e.pos.1);
    if physical.len() != rates.len() || (rates.is_empty() && !layout["nodes"].is_array()) {
        return Err("输出端口与蓝图不一致".into());
    }
    let mut liquids = BTreeSet::new();
    let mut result = Vec::new();
    for ((item, rate), e) in rates.into_iter().zip(physical) {
        if rate <= 0. {
            return Err("出口目标必须为正数".into());
        }
        let mut port = json!({"name":item,"rate":rate});
        if db.is_fluid(&item) {
            let settings = &e.attrs["infinity_settings"];
            if e.name != FLUID
                || settings["name"] != item
                || num(&settings["percentage"])? != 0.
                || !liquids.insert(item.clone())
            {
                return Err(format!("流体出口不匹配或重复 · {item}"));
            }
            if b.entities.iter().any(|q| {
                q.name == FLUID && !is_output(q) && q.attrs["infinity_settings"]["name"] == item
            }) {
                return Err(format!("流体出口与外部输入重叠 · {item}"));
            }
            let mut products = Map::new();
            for &k in active {
                let r = &db.recipes[k];
                if r.inputs.iter().any(|(name, _)| name == &item) {
                    return Err(format!("流体出口另有内部消耗 · {item}"));
                }
                if let Some((_, amount)) = r.outputs.iter().find(|(name, _)| name == &item) {
                    let exempt = r.ignored_by_productivity.get(&item).copied().unwrap_or(0.);
                    products.insert(
                        k.into(),
                        json!({"amount":amount,"exempt":exempt,"limit":r.limit}),
                    );
                }
            }
            let device=layout["nodes"].as_array().is_some_and(|v|v.iter().any(|n|n["outputs_s"].get(&item).is_some()));
            if device{port["device"]=json!(true);}
            if products.is_empty() && !device {
                return Err(format!("找不到流体生产设备 · {item}"));
            }
            port["fluid_products"] = json!(products);
        } else {
            let meter = b.get(e.pos.step(W, 1)).ok_or("出口缺少测量带")?;
            let tier = BeltTier::by_name(&meter.name).ok_or("出口测量带等级未知")?;
            if layout.get("belts").is_some() && config.output.tier != tier.key {
                return Err(format!("出口传送带等级不符 · {item}"));
            }
            let side = crate::belts::Side {
                tier: tier.key,
                ..config.output
            };
            if e.name != LOAD || rate > side.rate(db, &item) + 1e-7 {
                return Err(format!("物品出口类型或速率不符 · {item}"));
            }
            if tier.key != "turbo" || !side.stacked || side.max_layers < 4 {
                port["belt"] = json!(meter.name);
                port["layers"] = json!(side.layers(db, &item));
            }
        }
        result.push(port);
    }
    Ok(result)
}

fn lightning(b: &Board, surface: &str) -> Result<Value> {
    let Some(&radius) = data().lightning.get(surface) else {
        return Ok(Value::Null);
    };
    let rods = b
        .entities
        .iter()
        .filter(|e| e.name == "lightning-rod")
        .map(Entity::center)
        .collect::<Vec<_>>();
    if rods.is_empty() {
        return Err("缺少避雷针".into());
    }
    let mut farthest = 0f64;
    for e in &b.entities {
        let (x, y) = e.center();
        let d = rods
            .iter()
            .map(|&(u, v)| (x - u).hypot(y - v))
            .fold(f64::INFINITY, f64::min);
        if d > radius {
            return Err(format!("设备超出避雷针范围 {:?}", e.pos));
        }
        farthest = farthest.max(d);
    }
    Ok(json!({"rods":rods.len(),"radius":radius,"farthest":farthest}))
}

fn power(b: &Board) -> Result<Value> {
    let poles: Value = serde_json::from_str(include_str!("../../resources/poles.json"))
        .map_err(|e| e.to_string())?;
    let kinds = b
        .entities
        .iter()
        .filter(|e| poles.get(&e.name).is_some())
        .map(|e| {
            (
                e.name.as_str(),
                e.attrs["quality"].as_str().unwrap_or("normal"),
            )
        })
        .collect::<BTreeSet<_>>();
    if kinds.len()>1 {
        let qualities=kinds.iter().map(|q|q.1).collect::<BTreeSet<_>>();
        if qualities.len()!=1{return Err("供电设施品质不一致".into());}
        let quality=*qualities.first().unwrap();
        let mut devices=Vec::new();
        for e in b.entities.iter().filter(|e|e.is_pole()){
            let spec=&poles[&e.name][quality];
            if !spec["size"].is_number(){return Err(format!("未知供电设备 {} / {quality}",e.name));}
            let (x,y)=e.center();
            devices.push(json!({"name":e.name,"x":x,"y":y}));
        }
        return Ok(json!({"quality":quality,"devices":devices,"aligned":false,"alignment":"free"}));
    }
    let (name, quality) = kinds.into_iter().next().unwrap_or((POLE, "normal"));
    let grid = &poles[name][quality];
    Ok(
        json!({"pole":name,"quality":quality,"supply":(2.*num(&grid["supply"] )?)as u64,
        "aligned":false,"alignment":"free","size":grid["size"],"reach":grid["reach"]}),
    )
}

struct Connections {
    meters: Vec<Value>,
    controls: Vec<Value>,
    diagnostics: Value,
}

fn pipe_network(b: &Board, anchors: &Value, survey: bool) -> Result<Connections> {
    let mut open_spans = Vec::new();
    let db = data();
    let mut edges = BTreeMap::<P, BTreeSet<P>>::new();
    let pipe = |e: &Entity| {
        matches!(e.name.as_str(), FLUID | "pipe" | "pipe-to-ground") || e.name.ends_with("-valve")
    };
    let face = |e: &Entity, d: u8| match e.name.as_str() {
        "pipe-to-ground" => e.d == d,
        n if n.ends_with("-valve") => e.d % 2 == d % 2,
        _ => true,
    };
    let mut paired = BTreeSet::new();
    let mut fluids = BTreeMap::<P, String>::new();
    for e in &b.entities {
        let p = e.pos;
        if pipe(e) {
            for d in [N, E, S, W] {
                let q = p.step(d, 1);
                if face(e, d)
                    && b.get(q)
                        .is_some_and(|next| pipe(next) && face(next, (d + 2) % 4))
                {
                    edges.entry(p).or_default().insert(q);
                }
            }
            if e.name == FLUID {
                fluids.insert(p, text(&e.attrs["infinity_settings"]["name"])?.into());
            }
        }
        let under = e.name == "pipe-to-ground";
        if !under && !e.name.ends_with("underground-belt") {
            continue;
        }
        if under && !matches!(e.d, N | W) || !under && e.attrs["type"] != "input" {
            continue;
        }
        let d = if under { (e.d + 2) % 4 } else { e.d };
        let reach = if under {
            db.pipe_reach
        } else {
            let tier = e.name.strip_suffix("-underground-belt").unwrap_or("basic");
            db.belts.get(tier).ok_or("未知地下带等级")?.reach
        };
        let end = (1..=reach)
            .map(|i| p.step(d, i))
            .find(|&q| {
                b.get(q).is_some_and(|other| {
                    other.name == e.name && (other.d == d || under && other.d == (d ^ 2))
                })
            })
            .filter(|q| {
                b.get(*q)
                    .is_some_and(|e| e.d == d && (under || e.attrs["type"] == "output"))
            });
        let Some(end) = end else {
            if survey {
                continue;
            }
            return Err(format!("地下连接没有对应出口 {p:?}"));
        };
        if !paired.insert(p) || !paired.insert(end) {
            return Err(format!("地下连接配对重复 {end:?}"));
        }
        if under {
            edges.entry(p).or_default().insert(end);
            edges.entry(end).or_default().insert(p);
        } else if !b.isolates_lanes(p,end,d)
            && !(1..p.distance(end)).any(|i| b.occ.contains_key(&p.step(d, i))) {
            open_spans.push(p);
        }
    }
    let mut unpaired_belts = Vec::new();
    let mut unpaired_pipes = 0;
    for e in &b.entities {
        if paired.contains(&e.pos) {
            continue;
        }
        if e.name == "pipe-to-ground" {
            unpaired_pipes += 1;
        } else if e.name.ends_with("underground-belt") {
            let (x, y) = e.center();
            unpaired_belts.push(format!("underground {} ({x},{y})", e.name));
        }
    }
    if !survey {
        if unpaired_pipes > 0 || !unpaired_belts.is_empty() {
            return Err("地下连接不完整".into());
        }
        if let Some(p) = open_spans.first() {
            return Err(format!("空跨地下带 {p:?}"));
        }
    }
    let controls = super::liquids::bind(b, &mut fluids, &mut edges, survey)?;
    for a in anchors.as_array().into_iter().flatten() {
        let coord = |v: &Value| {
            v.as_i64()
                .and_then(|i| i32::try_from(i).ok())
                .ok_or("管道坐标错误")
        };
        let p = P(coord(&a[0])?, coord(&a[1])?);
        let k = text(&a[2])?;
        if !db.is_fluid(k)
            || !b.get(p).is_some_and(pipe)
            || fluids.insert(p, k.into()).is_some_and(|old| old != k)
        {
            return Err(format!("流体探针位置或物料不符 {p:?}"));
        }
    }
    let mut pending = fluids.keys().copied().collect::<Vec<_>>();
    while let Some(p) = pending.pop() {
        for &q in edges.get(&p).into_iter().flatten() {
            if let Some(k) = fluids.get(&q) {
                if k != &fluids[&p] {
                    return Err(format!("流体混接 {p:?} {q:?}"));
                }
            } else {
                fluids.insert(q, fluids[&p].clone());
                pending.push(q);
            }
        }
    }
    let mut meters = Vec::new();
    let mut unmetered = 0;
    for (&p, &i) in &b.occ {
        let e = &b.entities[i];
        if !pipe(e) || e.name.ends_with("-valve") {
            continue;
        }
        let Some(name) = fluids.get(&p) else {
            if survey && anchors.is_null() {
                unmetered += 1;
                continue;
            }
            return Err(format!("未标识的管道网段 {p:?}"));
        };
        meters.push(json!([p.0, p.1, name]));
    }
    Ok(Connections {
        meters,
        controls,
        diagnostics: json!({
            "open_underground_pairs":open_spans.len(),
            "unpaired_belts":unpaired_belts,
            "unpaired_pipe_ends":unpaired_pipes,
            "unmetered_pipe_tiles":unmetered,
        }),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Acceptance,
    Benchmark,
}

/// Commissioning appends measuring devices outside the imported build. The
/// deployed entities remain an exact prefix, including their tile positions.
fn construction_area(layout: &Value, doc: &Value, site: &str) -> Result<Option<Value>> {
    let Some(source) = layout.get("commissioned_blueprint") else {
        return Ok(None);
    };
    let source = text(source)?;
    if layout["construction_sha256"] != digest(source.as_bytes()) {
        return Err("施工图与测试输入的摘要不一致".into());
    }
    let build = crate::exchange::decode(source)?;
    let fixed = build["blueprint"]["entities"].as_array().ok_or("施工图缺少实体")?;
    let all = doc["blueprint"]["entities"].as_array().ok_or("实测图缺少实体")?;
    let extra = all.strip_prefix(fixed.as_slice()).ok_or("实测图改变了施工实体")?;
    if fixed.is_empty() || extra.is_empty()
        || extra.iter().any(|e| !matches!(e["name"].as_str(), Some(LOAD | FLUID | POWER | "lightning-rod")))
    {
        return Err("测试设备范围无效".into());
    }
    let b = crate::import::read_board(&build["blueprint"], Some(site))?;
    if b.occ.is_empty() || b.entities.iter().any(|e| e.external() || e.name == POWER) {
        return Err("施工范围必须由常规实体组成".into());
    }
    let (lo, hi) = b.bounds();
    let size = hi - lo;
    Ok(Some(json!({"left":lo.0, "top":lo.1, "width":size.0, "height":size.1})))
}

impl Spec {
    pub fn build(layout: &Value, id: &str) -> Result<Self> {
        Self::prepare(layout, id, Mode::Acceptance)
    }

    /// Measure the supplied exchange string intact. Open spans affect material
    /// usage and tick cost but do not prevent a legal tunnel from operating.
    pub(crate) fn benchmark(layout: &Value, id: &str) -> Result<Self> {
        Self::prepare(layout, id, Mode::Benchmark)
    }

    fn prepare(layout: &Value, id: &str, mode: Mode) -> Result<Self> {
        let db = data();
        let site = layout["surface"].as_str().unwrap_or("nauvis");
        let properties = db
            .surfaces
            .get(site)
            .ok_or_else(|| format!("未知地表 {site}"))?;
        let encoded = text(layout.get("blueprint").unwrap_or(&layout["text"]))?.trim();
        let doc = crate::exchange::decode(encoded)?;
        let mut b = crate::import::read_board(&doc["blueprint"], Some(site))?;
        // Deciding whether one crossing can be opened also requires the
        // other tunnel pairs under its adjacent pickup tiles.
        crate::import::annotate_tunnels(&mut b);
        check_edges(&b)?;
        let (lo, hi) = b.bounds();
        let size = hi - lo;
        let active = b
            .entities
            .iter()
            .filter_map(|e| {
                db.recipes
                    .contains_key(&e.recipe)
                    .then_some(e.recipe.as_str())
            })
            .collect::<BTreeSet<_>>();
        let mut hidden = Map::new();
        let mut limits = Map::new();
        for &k in &active {
            let r = &db.recipes[k];
            if !r.ignored_by_stats.is_empty() {
                hidden.insert(k.into(), &r.ignored_by_stats);
            }
            if r.prod && (!r.ignored_by_stats.is_empty() || !r.input_ignored_by_stats.is_empty()) {
                limits.insert(k.into(), r.limit);
            }
        }
        let mut power = power(&b)?;
        let devices=super::nodes::bind(layout,&b)?;
        let isolated=devices.is_some()&&(layout["power"].is_object() || !b.entities.iter().any(Entity::electrical));
        let external = !b.entities.iter().any(|e| e.name == POWER);
        if external && site == "space-platform" {
            if !b.entities.iter().any(|e| e.is_pole()) {
                power = json!({});
            }
            power["external"] = json!({"name":POWER, "position":{"x":lo.0-2,"y":lo.1+1}});
        } else if external && !isolated {
            let p = crate::power::validation_source(&b, site).ok_or("厂外没有同时满足供电和避雷条件的测试电源位置")?;
            power["external"] = json!({"name":POWER,"position":{"x":p.0,"y":p.1}});
        }
        let mut quality: crate::quality::Quality =
            serde_json::from_value(layout.get("quality").cloned().unwrap_or_else(|| json!({})))
                .map_err(|e| format!("设备品质无效 · {e}"))?;
        // Layouts without a separate heater grade encode normal burners.
        if layout["quality"].get("heating_towers").is_none() {
            quality.heating_towers = crate::quality::Grade::Normal;
        }
        let settings = crate::quality::Modules::parse(layout.get("modules"), quality.modules)?;
        let mut module_qualities = BTreeMap::<&str, u64>::new();
        let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
        let mut equipment = Map::<usize>::new();
        let mut counts = Map::<usize>::new();
        let mut loadouts = BTreeMap::<(&str, u64, u64), usize>::new();
        let mut modules = 0u64;
        let mut circulation = 0u64;
        for e in &b.entities {
            let (x, y) = e.center();
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            let machine = db.machines.contains_key(&e.name);
            let node=super::nodes::member(layout,e);
            let expected = if let Some(n)=node{
                text(&n["quality"])?
            }else if e.name == "pump"
                && e.attrs["quality"].is_string()
                && e.attrs["control_behavior"]["circuit_enabled"] == true
            {
                quality.machines.name()
            } else if let Some(grade) = quality.entity(&e.name, db) {
                grade.name()
            } else if e.is_pole() {
                text(&power["quality"])?
            } else {
                "normal"
            };
            let grade = e.attrs["quality"].as_str().unwrap_or("normal");
            if grade != expected {
                return Err(format!("设备品质错误 {} {:?}", e.name, e.pos));
            }
            *equipment.entry(grade.into()).or_default() += 1;
            *counts.entry(e.name.clone()).or_default() += 1;
            if (e.name == TOWER
                || e.name == "burner-inserter"
                    && b.get(e.pos.step(e.d, -1)).is_some_and(|v| v.name == TOWER))
                && db.heating.iter().any(|k| k == site)
            {
                continue;
            }
            let (mut prod, mut speed) = (0, 0);
            for entry in e.attrs["items"].as_array().into_iter().flatten() {
                if node.is_some() && entry["items"]["in_inventory"][0]["inventory"]==1{
                    continue;
                }
                let mut total = 0u64;
                for slot in entry["items"]["in_inventory"]
                    .as_array()
                    .ok_or("插件槽位缺失")?
                {
                    total += slot
                        .get("count")
                        .map_or(Some(1), Value::as_u64)
                        .filter(|&n| n <= 100)
                        .ok_or("插件数量错误")?;
                }
                let name = text(&entry["id"]["name"])?;
                let grade = if (machine||node.is_some()) && name == settings.productivity_id() {
                    prod += total;
                    settings.productivity.quality
                } else if (machine||node.is_some()) && name == settings.speed_id() {
                    speed += total;
                    settings.speed.quality
                } else if e.name == BEACON && name == settings.beacon_id() {
                    settings.beacon.quality
                } else {
                    return Err(format!("插件类型或等级错误 {name} {:?}", e.pos));
                };
                if entry["id"]["quality"].as_str().unwrap_or("normal") != grade.name() {
                    return Err(format!("插件品质错误 {name} {:?}", e.pos));
                }
                *module_qualities.entry(grade.name()).or_default() += total;
                modules += total;
            }
            if e.recipe == crate::catalyst::RECIPE && e.name == "centrifuge" {
                let towers = crate::towers::coverage_at(&b, e.pos, 3);
                let gain = db.transmission(towers, quality.beacons);
                let speed_factor = settings.speed_factor(db, prod as usize, speed as usize, gain);
                let speed =
                    quality.machines.multiplier(db) * db.machines[&e.name].speed * speed_factor;
                let yield_each = 1. + prod as f64 * settings.productivity_bonus(db);
                // The first charge also has to build the next batch and the
                // inventory in transit before the export gate can open.
                let stock = crate::catalyst::SEED + crate::inserters::hand_capacity(BULK) + 2;
                let cycles = (stock as f64 / yield_each).ceil();
                circulation =
                    circulation.max((cycles * db.recipes[&e.recipe].time / speed).ceil() as u64);
            }
            if let Some(node)=node{
                if node["productivity_modules"]!=prod || node["speed_modules"]!=speed {
                    return Err(format!("{} 插件与设备计划不符",e.name))
                }
            }
            if machine {
                *loadouts.entry((&e.name, prod, speed)).or_default() += 1;
            }
        }
        let loadouts = loadouts
            .into_iter()
            .map(|((k, p, s), n)| json!([k, p, s, n]))
            .collect::<Vec<_>>();
        let (heat, startup) = if db.heating.iter().any(|k| k == site) {
            quality.build(settings, || thermal::check(&b))?
        } else {
            (Value::Null, 0)
        };
        let Connections {
            meters: pipes,
            controls,
            diagnostics,
        } = pipe_network(&b, &layout["pipes"], mode == Mode::Benchmark)?;
        let mut raw = json!({
            "id":id,"surface":site,"properties":properties,"text":encoded,"width":size.0,"height":size.1,
            "left":lo.0,"top":lo.1,"min_x":min_x,"min_y":min_y,"entities":b.entities.len(),
            "modules":modules,"quality":quality,"loadouts":loadouts,"power":power,"clean_edges":true,
            "heat_border":!heat.is_null() && crate::heat::perimeter::connected(&b),
            "sinks":outlets(layout,&b,&active)?,"heating":heat,"lightning":lightning(&b,site)?,
            "bonuses":db.bonus,"catalyst_limits":limits,"hidden_products":hidden,"regulators":[]
        });
        if let Some((lo, hi)) = b.body_bounds() {
            raw["body_area"] = json!((hi - lo).area());
        }
        if layout["metrics"]["roboports"].as_u64().unwrap_or(0) > 0
            && layout["metrics"]["logistics_missing"].as_u64() == Some(0) {
            raw["logistics_required"] = json!(true);
        }
        if let Some(area) = construction_area(layout, &doc, site)? {
            raw["construction_area"] = area;
        }
        if let Some(value) = layout.get("inserter_capacity_level") {
            let level = value
                .as_u64()
                .and_then(|v| u8::try_from(v).ok())
                .ok_or("inserter_capacity_level 需要 0 至 7 的整数")?;
            let layers = layout["belt_stack_size"].as_u64().unwrap_or(1) as u8;
            let (hand, bulk) = crate::inserters::capacities(level, layers)?;
            raw["hand_limits"] = json!({"level":level,"ordinary":hand,"bulk":bulk,"layers":layers});
        }
        let initial_stock = crate::catalyst::initial_stock(&b);
        if layout.get("initial_stock").filter(|v| !v.is_null()) != initial_stock.as_ref() {
            return Err("铀浓缩启动库存与蓝图中的离心机数量不一致".into());
        }
        if let Some(stock) = initial_stock {
            raw["initial_stock"] = stock;
        }
        if settings != crate::quality::Modules::uniform(quality.modules) {
            raw["module_settings"] = json!(settings);
            raw["module_qualities"] = json!(module_qualities);
            raw["module_items"] = json!({
                "productivity":{"name":settings.productivity_id(), "quality":settings.productivity.quality},
                "speed":{"name":settings.speed_id(), "quality":settings.speed.quality},
                "beacon":{"name":settings.beacon_id(), "quality":settings.beacon.quality}
            });
        }
        if mode == Mode::Benchmark {
            raw["transport_survey"] = diagnostics;
        }
        if !controls.is_empty() {
            raw["liquid_controls"] = json!(controls);
        }
        if !pipes.is_empty() {
            raw["pipes"] = json!(pipes);
        }
        super::observations::bind(&b, layout, &mut raw)?;
        if layout["recovery"].is_object() && counts.contains_key("recycler") {
            raw["recovery"] = super::recovery::bind(&b, &layout["recovery"])?;
        }
        for key in ["native", "orbit", "clear_asteroids"] {
            if let Some(value) = layout.get(key) {
                raw[key] = value.clone();
            }
        }
        if external && site == "space-platform" {
            raw["native"] = json!(true);
        }
        let mut lanes=Vec::new();
        for e in b.entities.iter().filter(|e|e.name==LOAD&&!is_output(e)){
            let filters=&e.attrs["filters"];
            let a=text(&filters[0]["name"])?;
            let z=text(&filters[1]["name"])?;
            if a!=z{
                let (x,y)=e.center();
                lanes.push(json!({"x":x,"y":y,"left":a,"right":z}));
            }
        }
        if !lanes.is_empty(){raw["lane_inputs"]=json!(lanes)}
        let mut startup=startup.max(circulation);
        if let Some(devices)=devices{
            let result=raw.as_object_mut().unwrap();
            result.extend(devices);
            startup=startup.max(super::nodes::startup(&raw));
        }
        let checksum = digest(encoded.as_bytes());
        if layout
            .get("blueprint_sha256")
            .is_some_and(|v| v != &checksum)
        {
            return Err("蓝图摘要与探针记录不符".into());
        }
        Ok(Self {
            raw,
            checksum,
            startup,
            equipment: json!(equipment),
            counts: json!(counts),
            belts: b
                .entities
                .iter()
                .filter(|e| e.name.ends_with("transport-belt"))
                .map(|e| e.pos)
                .collect(),
            observed: b
                .entities
                .into_iter()
                .filter(|e| {
                    e.external()
                        || e.name.ends_with("inserter")
                        || db.machines.contains_key(&e.name)
                })
                .map(|e| (e.pos, e))
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commissioning_checks_only_the_verified_build_footprint() -> Result<()> {
        let entity = |id: u32, name: &str, x: f64| {
            json!({"entity_number":id,"name":name,"position":{"x":x,"y":1.5}})
        };
        let part = entity(1, "transport-belt", 2.5);
        let raw = crate::exchange::encode(&json!({"blueprint":{"entities":[part]}}));
        let mut layout = json!({"commissioned_blueprint":raw,"construction_sha256":digest(raw.as_bytes())});
        let mut doc = json!({"blueprint":{"entities":[part,entity(2, LOAD, 1.5)]}});
        let area = construction_area(&layout, &doc, "nauvis")?.unwrap();
        assert_eq!(area, json!({"left":2,"top":1,"width":1,"height":1}));
        doc["blueprint"]["entities"][1]["name"] = json!("transport-belt");
        assert!(construction_area(&layout, &doc, "nauvis").is_err());
        doc["blueprint"]["entities"][1]["name"] = json!(LOAD);
        doc["blueprint"]["entities"][0]["position"]["x"] = json!(3.5);
        assert!(construction_area(&layout, &doc, "nauvis").is_err());
        doc["blueprint"]["entities"][0] = part;
        layout["construction_sha256"] = json!("");
        assert!(construction_area(&layout, &doc, "nauvis").is_err());
        Ok(())
    }

    #[test]
    fn only_discharge_mouths_facing_the_sink_are_output_meters() -> Result<()> {
        let mut b = Board::default();
        let source = P(0, 2);
        let sink = P(5, 2);
        let mouth = sink.step(W, 1);
        b.port(source, "iron-plate", false)?;
        b.underground(source.step(E, 1), mouth, E, 1)?;
        b.port(sink, "iron-plate", true)?;
        check_edges(&b)?;
        let id = b.occ[&mouth];
        b.entities[id].d = N;
        assert!(check_edges(&b).is_err());
        b.entities[id].d = E;
        b.entities[id].attrs["type"] = json!("input");
        assert!(check_edges(&b).is_err());
        Ok(())
    }

    #[test]
    fn pipe_survey_pairs_only_the_nearest_aligned_mouth() -> Result<()> {
        for d in [E, S] {
            let mut b = Board::default();
            let at = |n| P(4, 8).step(d, n);
            b.underground(at(3), at(10), d, 3)?;
            b.add("pipe-to-ground", at(0), d ^ 2, json!({}))?;
            b.port(at(2), "water", false)?;
            let survey = pipe_network(&b, &Value::Null, true)?;
            assert_eq!(survey.meters.len(), 3);
            assert_eq!(survey.diagnostics["unpaired_pipe_ends"], 1);
            assert!(pipe_network(&b, &Value::Null, false).is_err());

            let mut b = Board::default();
            b.underground(at(0), at(10), d, 3)?;
            let across = d ^ 1;
            b.underground(at(3), at(3).step(across, 10), across, 3)?;
            b.port(at(-1), "water", false)?;
            b.port(at(3).step(across, -1), "steam", false)?;
            assert_eq!(pipe_network(&b, &Value::Null, false)?.meters.len(), 6);
        }
        Ok(())
    }

    #[test]
    fn pressure_limit_counts_the_footprint_including_buried_spans() {
        for d in [N, E, S, W] {
            let mut b = Board::default();
            let p = P(4, 7);
            b.port(p, "water", false).unwrap();
            for offset in (1..318).step_by(11) {
                b.underground(p.step(d, offset), p.step(d, offset + 10), d, 3)
                    .unwrap();
            }
            let full = pipe_network(&b, &Value::Null, false).unwrap();
            assert_eq!(full.meters.len(), 59);
            b.pipe(p.step(d, 320), "water").unwrap();
            assert!(matches!(pipe_network(&b,&Value::Null,false),Err(e) if e.contains("321")));
        }
    }

    #[test]
    fn a_pump_separates_pressure_but_preserves_fluid_identity() {
        for d in [N, E, S, W] {
            let mut b = Board::default();
            let p = P(12, 4);
            b.port(p, "water", false).unwrap();
            let back = p.step(d, 1);
            let pump = if matches!(d, N | W) {
                back
            } else {
                back.step(d, 1)
            };
            b.add("pump", pump, d, json!({})).unwrap();
            assert!(pipe_network(&b, &Value::Null, false).is_err());
            b.underground(p.step(d, 3), p.step(d, 13), d, 3).unwrap();
            for offset in 14..323 {
                b.pipe(p.step(d, offset), "water").unwrap();
            }
            let observed = pipe_network(&b, &Value::Null, false).unwrap();
            assert!(observed.controls.is_empty());
            assert_eq!(observed.meters.len(), 312);
            assert!(observed.meters.iter().all(|v| v[2] == "water"));
            let P(x, y) = p.step(d, 322);
            assert!(pipe_network(&b, &json!([[x, y, "steam"]]), false).is_err());
            b.entities[b.occ[&pump]].d = d ^ 2;
            assert!(matches!(pipe_network(&b,&Value::Null,false),Err(e) if e.contains("流向")));
        }
    }

    #[test]
    fn a_straight_pump_needs_open_faces_and_no_control_wires() {
        let mut b = Board::default();
        let first = b.port(P(0, 0), "water", false).unwrap();
        let pump = b.add("pump", P(2, 0), E, json!({})).unwrap();
        b.underground(P(3, 0), P(3, 5), S, 3).unwrap();
        assert!(matches!(pipe_network(&b,&Value::Null,false),Err(e) if e.contains("没有接通")));
        b.wire(first, pump, 1);
        assert!(matches!(pipe_network(&b,&Value::Null,false),Err(e) if e.contains("电路")));
    }

    #[test]
    fn a_tank_pump_keeps_an_independent_level_meter() {
        use crate::heat::regulator::{self, Mode};
        for mode in [Mode::Overflow, Mode::TopUp] {
            let mut b = Board::default();
            let (inlet, outlet) =
                regulator::install(&mut b, P(8, 7), E, 1, "water", mode, 2500).unwrap();
            b.port(inlet, "water", false).unwrap();
            b.pipe(outlet, "water").unwrap();
            let observed = pipe_network(&b, &Value::Null, false).unwrap();
            assert_eq!(observed.controls.len(), 1);
            assert_eq!(observed.controls[0]["threshold"], 2500);
            assert_eq!(observed.meters.len(), 2);
            b.wires.clear();
            assert!(pipe_network(&b, &Value::Null, false).is_err());
        }
    }

    #[test]
    fn parallel_pumps_share_pressure_segments_on_both_sides() {
        let mut b = Board::default();
        b.port(P(0, 0), "water", false).unwrap();
        for y in 0..3 {
            b.pipe(P(1, y), "water").unwrap();
            b.add("pump", P(3, y), E, json!({})).unwrap();
            b.pipe(P(4, y), "water").unwrap();
        }
        b.port(P(5, 1), "water", true).unwrap();
        let observed = pipe_network(&b, &Value::Null, false).unwrap();
        assert!(observed.controls.is_empty());
        assert_eq!(observed.meters.len(), 8);
    }

    #[test]
    fn survey_distinguishes_open_pairs_from_unpaired_filter_ends() {
        let mut b = Board::default();
        b.underground(P(0, 0), P(4, 0), E, 1).unwrap();
        assert!(pipe_network(&b, &Value::Null, false).is_err());
        let observed = pipe_network(&b, &Value::Null, true).unwrap();
        assert_eq!(observed.diagnostics["open_underground_pairs"], 1);
        assert_eq!(observed.diagnostics["unpaired_belts"], json!([]));
        b.belt(P(2, 0), N).unwrap();
        assert!(pipe_network(&b, &Value::Null, false).is_ok());
        b.add(
            "turbo-underground-belt",
            P(-1, 0),
            E,
            json!({"type":"input"}),
        )
        .unwrap();
        let observed = pipe_network(&b, &Value::Null, true).unwrap();
        assert_eq!(observed.diagnostics["open_underground_pairs"], 0);
        assert_eq!(
            observed.diagnostics["unpaired_belts"],
            json!(["underground turbo-underground-belt (-0.5,0.5)"])
        );
        assert!(pipe_network(&b, &Value::Null, false).is_err());
    }

    #[test]
    fn an_unlabelled_import_never_overrides_explicit_pipe_assignments() {
        let mut b = Board::default();
        b.add("pipe", P(1, 1), N, json!({})).unwrap();
        let observed = pipe_network(&b, &Value::Null, true).unwrap();
        assert_eq!(observed.diagnostics["unmetered_pipe_tiles"], 1);
        assert!(pipe_network(&b, &json!([]), true).is_err());
        assert!(pipe_network(&b, &Value::Null, false).is_err());
        assert!(pipe_network(&b, &json!([[1, 1, "water"], [1, 1, "steam"]]), true).is_err());
    }
}

//! Bind each automatic recipe to its ejection belt, chest or downstream recycler.
//! Every transfer crossing a measured inventory boundary has a unique counter.

use super::{integer, num, rows, text, Result};
use crate::board::{Board, P};
use crate::catalog::{data, Map, Rates};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn control(script: String) -> String {
    super::supply::apply(script, [
        ("local function commission(i,spec)",
            format!("{}\nlocal function commission(i,spec)",include_str!("lua/recovery.lua"))),
        ("  c.stats=force.get_item_production_statistics(surface)",
            "  bind_recovery(c)\n  c.stats=force.get_item_production_statistics(surface)".into()),
        ("      ref.start=e.products_finished",
            "      if ref.recovery then recovery_snapshot(ref.recovery,true) end\n      ref.start=e.products_finished".into()),
        ("      if active and done>ref.count then",
            "      if ref.recovery then active=recovery_tick(c,ref,active,done-ref.count) end\n      if active and done>ref.count then".into()),
        (r#"if ref.changes>0 then fail(c,"multiple furnace recipes ""#,
            r#"if ref.changes>0 and (not ref.recovery or ref.recovery.fixed) then fail(c,"multiple furnace recipes ""#.into()),
        ("        set_recipe=ref.set_recipe,changes=ref.changes,",
            "        recovery=ref.recovery and recovery_snapshot(ref.recovery,false),\n        set_recipe=ref.set_recipe,changes=ref.changes,".into()),
    ])
}

pub(super) fn with_return_chests(source: String) -> String {
    super::supply::apply(source, [
        ("local function bind_recovery(c)", format!("{}\nlocal function bind_recovery(c)",include_str!("lua/recovery_chests.lua"))),
        ("    elseif r.fixed then\n      local belt=at(entry.belt,entry.drop)",
         "    elseif entry.arms then bind_recovery_arms(r,entry,at)\n    elseif r.fixed then\n      local belt=at(entry.belt,entry.drop)".into()),
        ("      r.held=r.stack.valid_for_read and r.stack.count or 0",
         "      if r.arms then sample_recovery_arms(r,true)\n      else r.held=r.stack.valid_for_read and r.stack.count or 0 end".into()),
        ("    opening=r.initial,closing=",
         "    arm_counts=r.counts,opening=r.initial,closing=".into()),
        ("    recovery_lines(r)\n    return active",
         "    if r.arms then sample_recovery_arms(r,false) else recovery_lines(r) end\n    return active".into()),
    ])
}

pub(super) fn with_direct(source: String) -> String {
    let bind = "local function bind_recovery(c)";
    let tick = "  r.pending=ref.e.is_crafting() and active";
    let arm = "      r.bin=at(\"steel-chest\",entry.drop).get_inventory(defines.inventory.chest)";
    // The fixed-recipe chest extension has its own arm binder.
    super::supply::apply(source, [
        (bind, format!("{}\n{bind}", include_str!("lua/recovery_direct.lua"))),
        ("    else\n      r.bin=at(\"steel-chest\",entry.drop).get_inventory(defines.inventory.chest)",
          format!("    elseif entry.receiver then bind_direct(r,entry,at,refs)\n    else\n{arm}")),
        ("  inventory(r.out)", "  inventory(r.out)\n  if r.direct then return direct_snapshot(r,start,inventory) end".into()),
        (tick, format!("{tick}\n  if r.direct then direct_tick(c,r,completed,count) return completed end")),
    ])
}

pub(super) fn bind(b: &Board, recovery: &Value) -> Result<Value> {
    let db = data();
    let feed = text(&recovery["feed"])?;
    let mut fixed = BTreeMap::new();
    for rule in rows(&recovery["fixed"])? {
        let (x, y) = (num(&rule["x"])?, num(&rule["y"])?);
        let p = P(x as i32, y as i32);
        let name = text(&rule["recipe"])?;
        let r = db.recipes.get(name).ok_or("回收机配方不存在")?;
        if !matches!(&r.inputs[..], [(k, q)] if name == format!("{k}-recycling") && *q == 1.)
            || !db.options(r, None).contains(&"recycler")
            || !b
                .get(p)
                .is_some_and(|e| e.name == "recycler" && e.center() == (x, y))
            || fixed.insert(p, name).is_some()
        {
            return Err(format!("回收机位置、配方错误或重复 · {p:?}"));
        }
    }
    let source = format!("{feed}-recycling");
    if !fixed.values().any(|&k| k == source) {
        return Err("回收原料缺少固定进料设备".into());
    }
    let mut receiving = BTreeMap::new();
    if let Some(list) = recovery.get("receivers") {
        for row in rows(list)? {
            let (x, y, k): (i32, i32, String) =
                serde_json::from_value(row.clone()).map_err(|_| "回收接收设备记录无效")?;
            let at = P(x, y);
            let m = b
                .get(at)
                .filter(|m| m.pos == at)
                .ok_or("回收接收设备位置无效")?;
            let recipe = db.recipes.get(&k).ok_or("回收接收配方不存在")?;
            if !(m.recipe == k
                || m.recipe.is_empty() && db.machines.get(&m.name).is_some_and(|m| m.automatic))
                || !db.options(recipe, None).contains(&m.name.as_str())
                || receiving.insert(at, k).is_some()
            {
                return Err(format!("自动出料接收配方与设备不符 · {at:?}"));
            }
        }
    }
    let mut consumers = BTreeSet::new();
    let mut destinations = BTreeSet::new();
    let mut transfers = BTreeSet::new();
    let mut pickups = BTreeMap::<P, Vec<_>>::new();
    let mut inbound = BTreeMap::<P, Vec<Value>>::new();
    for e in b.entities.iter().filter(|e| e.name.ends_with("inserter")) {
        let stroke = e
            .stroke()
            .ok_or_else(|| format!("机械臂缺少取放坐标 · {}", e.name))?;
        let from = stroke.pickup.tile;
        let to = stroke.drop.tile;
        destinations.insert(to);
        if let Some(m) = b
            .get(to)
            .filter(|m| m.name == "recycler" || receiving.contains_key(&m.pos))
        {
            inbound
                .entry(m.pos)
                .or_default()
                .push(json!({"inserter":e.name,"center":e.center()}));
        }
        if let (Some(source), Some(target)) = (b.get(from), b.get(to)) {
            transfers.insert((source.pos, target.pos));
        }
        pickups.entry(from).or_default().push((e, to));
    }
    let mut machines = Vec::new();
    let mut inventories=BTreeMap::<P,Vec<usize>>::new();
    let mut meters = BTreeSet::new();
    let mut direct_receivers = BTreeMap::new();
    let mut return_graph = BTreeMap::new();
    let mut junctions=BTreeMap::<P,Vec<(P,usize)>>::new();
    for e in b.entities.iter().filter(|e| e.name == "recycler") {
        let p = e.pos;
        let drop = e.recycler_drop();
        let target = b
            .get(drop)
            .ok_or_else(|| format!("回收机缺少出料落点 · {drop:?}"))?;
        let lane = e.ejection().and_then(|p| p.landing(b, target)).map(|side| {
            if side == crate::contacts::Lane::Left {
                1
            } else {
                2
            }
        });
        if !meters.insert((drop, lane)) {
            return Err(format!("回收机出料测点重复 · {drop:?} {lane:?}"));
        }
        let fixed_recipe = fixed.get(&p).copied();
        let mut extractors = Vec::new();
        if let Some(key) = fixed_recipe {
            let recipe = &db.recipes[key];
            let sink = receiving.get(&target.pos).map(|k| &db.recipes[k]);
            if sink.is_some() || crate::contacts::recycling::covers_chute(target) {
                let chosen = crate::contacts::recycling::extractions(b, e, recipe, sink)
                    .ok_or_else(|| format!("回收机出料分配不完整或重复 · {p:?}"))?;
                for tap in chosen {
                    extractors.push(json!({"center":tap.arm.center(),"inserter":tap.arm.name,
                        "destination":tap.destination.name,"target":tap.destination.center(),
                        "items":tap.products}));
                }
            } else if e.tiles().any(|tile| pickups.contains_key(&tile)) {
                return Err(format!("自动出料与侧臂没有独立的取料集合 · {p:?}"));
            }
        }
        let mut record = if fixed_recipe.is_some()
            && crate::contacts::recycling::covers_chute(target)
        {
            json!({"center":e.center(),"recipe":fixed_recipe})
        } else if target.shared_inventory() {
            let keys=crate::contacts::recycling::inventory_recipes(b,e,target,fixed_recipe)
                .ok_or_else(||format!("共用库存缺少接收槽位或取料路径 · {p:?}"))?;
            inventories.entry(target.pos).or_default().push(machines.len());
            let contents=keys.iter().flat_map(|key|db.recipes[key].outputs.iter().map(|(k,_)|(k,0))).collect::<BTreeMap<_,_>>();
            let mut routes=Vec::new();
            let mut incoming=Vec::new();
            let mut stop_mass=None;
            for arm in &b.entities {
                let Some(stroke)=arm.stroke() else {continue;};
                if b.get(stroke.drop.tile).is_some_and(|m|m.pos==p) {
                    let gate=&arm.attrs["control_behavior"]["circuit_condition"];
                    if gate["first_signal"]["name"]=="signal-W" && gate["comparator"]=="<" {
                        stop_mass=gate["constant"].as_u64();
                    }
                }
                if b.get(stroke.pickup.tile).is_some_and(|m|m.pos==target.pos){
                    routes.push(json!({"center":arm.center(),"inserter":arm.name}));
                }
                if b.get(stroke.drop.tile).is_some_and(|m|m.pos==target.pos){
                    incoming.push(json!({"center":arm.center(),"inserter":arm.name}));
                }
            }
            json!({"center":e.center(),"recipe":fixed_recipe,"accepted":keys,"inventory":{"shared":true,"center":target.center(),
                "name":target.name,"quality":target.attrs["recipe_quality"],"items":target.attrs["inventory"],
                "inputs":contents,"inbound":incoming,"outbound":routes,"stop_mass":stop_mass}})
        } else if let Some((arm, receiver)) = crate::recovery::pickup_receiver(b, e) {
            if fixed_recipe.is_some()
                || fixed.contains_key(&receiver.pos)
                || !transfers.contains(&(p, receiver.pos))
                || direct_receivers.insert(receiver.pos, p).is_some()
            {
                return Err(format!("回收机直取测点不唯一或连接固定配方 · {p:?}"));
            }
            return_graph.insert(p, receiver.pos);
            json!({"center":e.center(),"pickup":arm.center(),"inserter":arm.name,
                   "from_output":true, "destination":receiver.center()})
        } else if let Some(name) = receiving.get(&target.pos) {
            let recipe = fixed_recipe.ok_or("非固定回收机不能使用固定配方出料计量")?;
            let source = &db.recipes[recipe];
            let sink = &db.recipes[name];
            let items = crate::contacts::accepted_products(source, sink)
                .map(|k| {
                    let amount = sink.inputs.iter().find(|(input, _)| input == k).unwrap().1;
                    (k, amount)
                })
                .collect::<BTreeMap<_, _>>();
            if items.is_empty() || target.attrs["control_behavior"]["set_recipe"] == true {
                return Err(format!("回收产物与接收配方不符 · {p:?}"));
            }
            let arms = inbound
                .get(&target.pos)
                .map(Vec::as_slice)
                .unwrap_or_default();
            consumers.insert(target.pos);
            json!({"center":e.center(),"recipe":recipe,
                "inventory":{"center":target.center(),"name":target.name,"recipe":name,
                    "limit":sink.limit,"inputs":items,"inbound":arms}})
        } else if target.name == "recycler" {
            if fixed_recipe.is_some()
                || fixed.contains_key(&target.pos)
                || p == target.pos
            {
                return Err(format!("混合回收机直送测点不唯一或连接固定配方 · {p:?}"));
            }
            junctions.entry(target.pos).or_default().push((p,machines.len()));
            return_graph.insert(p, target.pos);
            let arms = inbound
                .get(&target.pos)
                .map(Vec::as_slice)
                .unwrap_or_default();
            json!({"center":e.center(),"receiver":target.center(),"inbound":arms})
        } else if let Some(lane) = lane {
            let recipe = fixed_recipe.ok_or_else(|| format!("回收带缺少固定配方 · {p:?}"))?;
            json!({"center":e.center(),"recipe":recipe,"belt":target.name,
                   "drop":target.center(),"lane":lane})
        } else {
            let arms = pickups.get(&drop).map(Vec::as_slice).unwrap_or_default();
            if target.name != "steel-chest"
                || target.open_slots().is_none_or(|n| n == 0)
                || arms.is_empty()
                || destinations.contains(&drop)
            {
                return Err(format!("回收需要独立出料箱和取料臂 · {p:?}"));
            }
            let mut outbound = Vec::new();
            for &(arm, to) in arms {
                let dest = b
                    .get(to)
                    .ok_or_else(|| format!("取料臂缺少目标 · {:?}", arm.pos))?;
                if let Some(key) = fixed_recipe {
                    if !dest.name.ends_with("transport-belt")
                        && !dest.name.ends_with("underground-belt")
                        && !dest.name.ends_with("splitter")
                    {
                        let r = &db.recipes[key];
                        let forward = db
                            .recipes
                            .get(&dest.recipe)
                            .ok_or_else(|| format!("回流臂缺少生产配方 · {:?}", arm.pos))?;
                        let product =
                            matches!(&forward.outputs[..],[(product,_)] if product==&r.inputs[0].0);
                        let reclaim = r
                            .outputs
                            .iter()
                            .all(|(item, _)| forward.inputs.iter().any(|(k, _)| k == item));
                        let returns = transfers.contains(&(dest.pos, p));
                        if !reclaim
                            || (returns != product)
                            || (returns && arms.len() != 1)
                            || dest.attrs["control_behavior"]["set_recipe"] == true
                            || r.outputs
                                .iter()
                                .any(|(k, _)| !crate::inserters::accepts(arm, k))
                        {
                            return Err(format!("回收出料箱与取料配方不符 · {:?}", arm.pos));
                        }
                    }
                } else if dest.name != "recycler" || arms.len() != 1 {
                    return Err(format!("混料回流臂未接通唯一回收机 · {:?}", arm.pos));
                }
                outbound.push(json!({"pickup":arm.center(),"inserter":arm.name}));
            }
            if let Some(key) = fixed_recipe {
                json!({"center":e.center(),"drop":target.center(),"recipe":key,"arms":outbound})
            } else {
                let (arm, to) = arms[0];
                return_graph.insert(p, b.get(to).ok_or("回收目标不存在")?.pos);
                json!({"center":e.center(),"drop":target.center(),"pickup":arm.center(),"inserter":arm.name})
            }
        };
        if !extractors.is_empty() {
            record["extractors"] = json!(extractors);
        }
        if e.attrs["mirror"] == true {
            record["mirror"] = json!(true);
        }
        machines.push(record);
    }
    for group in inventories.values() {
        shared_products(&mut machines,group)?;
    }
    if consumers.len() != receiving.len() {
        return Err("回收接收设备没有对应的出料口".into());
    }
    for (dest,group) in junctions {
        if direct_receivers.contains_key(&dest)||!group.iter().any(|(p,_)|return_graph.get(&dest)==Some(p)){
            return Err(format!("直送回收机缺少反向回流 · {dest:?}"));
        }
        if group.len()>1{
            for (_,i) in group{machines[i]["junction"]=json!(true);}
        }
    }
    for (p, source) in direct_receivers {
        if return_graph.get(&p) != Some(&source) {
            return Err(format!("直送回收机缺少反向回流 · {p:?}"));
        }
    }
    let returns = db
        .recipes
        .iter()
        .filter_map(|(k, r)| {
            let [(item, _)] = &r.outputs[..] else {
                return None;
            };
            (k.ends_with("-recycling") && r.ignored_by_stats.contains_key(item))
                .then(|| (k.clone(), item))
        })
        .collect::<Map<_>>();
    Ok(json!({"feed":feed,"machines":machines,"returns":returns}))
}

fn storage_report(profile:&Value,sink:&Value,n:u64,grams:f64,peak:f64)->Result<Value> {
    let ticks=integer(&profile["ticks"])?;
    let mut items=profile["items"].clone();
    if let Some(rows)=items.as_object_mut() {
        for (name,row) in rows{
            if row.get("opening").is_none(){continue;}
            let opening=integer(&row["opening"])?;
            let closing=integer(&row["closing"])?;
            let out=integer(&row["taken"])?;
            let arrivals=closing.checked_add(out).and_then(|q|q.checked_sub(opening))
                .ok_or_else(||format!("库存收发计数不符 · {name}"))?;
            let accumulated=integer(&row["total"])?;
            if accumulated as u128 > n as u128*integer(&row["max"])? as u128 {
                return Err(format!("库存采样超过峰值 · {name}"));
            }
            row["received"]=json!(arrivals);
            row["in_s"]=json!(arrivals as f64*60./ticks as f64);
            row["out_s"]=json!(out as f64*60./ticks as f64);
            if out>0 {
                // Little's law estimates residence time only at steady flow.
                row["stock_seconds"]=json!(accumulated as f64/n as f64 * ticks as f64/(60.*out as f64));
            }
        }
    }
    let mut summary=json!({"center":sink["center"],"name":sink["name"],"samples":n,
        "mean_kg":grams/1000./n as f64,"peak_kg":peak/1000.,"items":items,
        "enabled_samples":profile["enabled"],"return_alarm_samples":profile["returns"]});
    if let Some(limit)=sink["stop_mass"].as_u64(){
        let closed=integer(&profile["closed"])?;
        let longest=integer(&profile["longest"])?;
        if longest>closed || closed>n{return Err("进料限流采样超出范围".into());}
        summary["gate"]=json!({"threshold_g":limit,"closed_fraction":closed as f64/n as f64,
            "longest_s":longest as f64*ticks as f64/(60.*n as f64)});
    }
    Ok(summary)
}

// One transfer counter covers the inventory and every chute entering it.
// Recipe bounds remain local to each source until all counters are summed.
fn shared_products(machines: &mut [Value], group: &[usize])->Result<()> {
    let mut products=serde_json::Map::new();
    for &i in group {
        let cols=machines[i]["inventory"]["inputs"].as_object().ok_or("共用库存缺少物料清单")?;
        products.extend(cols.clone());
    }
    for &i in group {
        machines[i]["inventory"]["inputs"]=Value::Object(products.clone());
    }
    Ok(())
}

// At a shared chute the receiver identifies the product but not which
// of its upstream machines supplied it. Track ordinary and self-return
// yields separately because native statistics omit successful survivors.
#[derive(Default)]
struct Junction {
    low:u64,
    high:u64,
    survivors:u64,
    received:u64,
}

#[derive(Default)]
pub(super) struct Meter<'a> {
    feed: &'a str,
    machines: BTreeMap<P, &'a Value>,
    direct: usize,
    inventory_samples: Vec<Value>,
    joins:BTreeMap<(P,String),Junction>,
    delivered: BTreeMap<(P, String), (u64, u64, u64)>,
    outlets: usize,
    extracted: usize,
    extracted_items: u64,
    outlet_arms: usize,
    outlet_picks: Map<u64>,
    received: u64,
    buffered: usize,
    arms: usize,
    picked: u64,
    initial: u64,
    final_stock: u64,
    fixed: usize,
    sources: usize,
    mixed: usize,
    active: usize,
    opening: u64,
    closing: u64,
    changes: u64,
    sorted: Map<u64>,
    recipes: Map<u64>,
}

impl<'a> Meter<'a> {
    pub fn new(spec: &'a Value) -> Result<Self> {
        let mut meter = Self::default();
        if spec.is_object() {
            meter.feed = text(&spec["feed"])?;
            for entry in rows(&spec["machines"])? {
                let p = &entry["center"];
                meter
                    .machines
                    .insert(P(num(&p[0])? as i32, num(&p[1])? as i32), entry);
            }
        }
        Ok(meter)
    }

    pub fn record(
        &mut self,
        m: &Value,
        completions: &Map<u64>,
        reported: &mut Rates,
        adjustments: &mut Map<Rates>,
    ) -> Result<()> {
        let position = &m["position"];
        let p = P(num(&position["x"])? as i32, num(&position["y"])? as i32);
        let entry = self
            .machines
            .remove(&p)
            .ok_or_else(|| format!("未知回收机测点 · {p:?}"))?;
        let fixed = entry["recipe"].as_str();
        let record = &m["recovery"];
        let changes = integer(&m["changes"])?;
        if let Some(recipe) = fixed {
            if changes > 0
                || m["recipe"].as_str().is_some_and(|k| k != recipe)
                || completions.keys().any(|k| k != recipe)
            {
                return Err(format!("固定回收机原料混入 · {p:?}"));
            }
            self.sources += usize::from(recipe.strip_suffix("-recycling") == Some(self.feed));
            self.fixed += 1;
        } else {
            self.mixed += 1;
            self.active += usize::from(!completions.is_empty());
            self.changes += changes;
            self.opening += integer(&record["opening"])?;
            self.closing += integer(&record["closing"])?;
        }
        let mut permitted = Map::<(u64, u64)>::new();
        let mut ignored=Map::<u64>::new();
        let db = data();
        for (k, &n) in completions {
            let r = db
                .recipes
                .get(k)
                .ok_or_else(|| format!("回收记录配方不存在 · {k}"))?;
            if !k.ends_with("-recycling") || !db.options(r, None).contains(&"recycler") {
                return Err(format!("回收机观测到非回收配方 · {k}"));
            }
            if entry["accepted"].as_array().is_some_and(|a|!a.iter().any(|v|v==k)){
                return Err(format!("共用库存的上游配方不符 · {k}"));
            }
            let totals = if fixed.is_some() {
                &mut self.sorted
            } else {
                &mut self.recipes
            };
            let count = totals.entry(k.clone()).or_default();
            *count = count.checked_add(n).ok_or("回收完成次数超出范围")?;
            for (item, amount) in &r.outputs {
                let extra = r
                    .extra_count_fraction
                    .as_ref()
                    .and_then(|v| v[item].as_f64())
                    .unwrap_or_default();
                let random = r
                    .shared_probability
                    .as_ref()
                    .is_some_and(|v| v.contains_key(item))
                    || r.independent_probability
                        .as_ref()
                        .is_some_and(|v| v.contains_key(item));
                let lower = if random { 0 } else { *amount as u64 };
                let upper = (amount + extra).ceil() as u64;
                if entry["junction"] == true && r.ignored_by_stats.contains_key(item) {
                    let v=ignored.entry(item.clone()).or_default();
                    *v=v.checked_add(n).ok_or("回流次数超出范围")?;
                    continue;
                }
                let (min, max) = permitted.entry(item.clone()).or_default();
                for (bound, each) in [(min, lower), (max, upper)] {
                    *bound = each
                        .checked_mul(n)
                        .and_then(|q| q.checked_add(*bound))
                        .ok_or("回收产量超出范围")?;
                }
            }
        }
        let observed = record["produced"].as_object().ok_or("回收机出料计数缺失")?;
        if let Some(arms) = entry["extractors"].as_array() {
            let ledger = &record["extraction"];
            let counts = rows(&ledger["counts"])?;
            if counts.len() != arms.len()
                || !record["returned"].as_object().is_some_and(|m| m.is_empty())
            {
                return Err(format!("回收机直取臂计数与配置不符 · {p:?}"));
            }
            if let Some(data) = ledger.get("activity") {
                let activity = rows(data)?;
                let ticks = integer(&ledger["ticks"])?;
                let span = integer(&ledger["samples"])?;
                if activity.len() != arms.len() || ticks == 0 || span != ticks / 60 {
                    return Err(format!("回收机直取臂采样长度不符 · {p:?}"));
                }
                if let Some(states) = m["states"].as_object() {
                    if ticks != super::sum_counts(states.values())? {
                        return Err(format!("回收机与出料臂观测时段不符 · {p:?}"));
                    }
                }
                for (sample, arm) in activity.iter().zip(arms) {
                    if sample.get("center").is_some_and(|p| p != &arm["center"]) {
                        return Err(format!("回收机直取臂采样位置不符 · {p:?}"));
                    }
                    let states = sample["states"]
                        .as_object()
                        .ok_or("缺少回收机直取臂工作记录")?;
                    let peak = integer(&sample["stock_max"])?;
                    let total = integer(&sample["stock_sum"])?;
                    let occupied = integer(&sample["backlog"])?;
                    if super::sum_counts(states.values())? != ticks
                        || integer(&sample["pickups"])? > ticks
                        || occupied > span
                        || peak > total
                        || total < occupied
                        || u128::from(peak) * u128::from(occupied) < u128::from(total)
                    {
                        return Err(format!("回收机直取臂状态或积压量异常 · {p:?}"));
                    }
                }
            }
            let mut keys = BTreeSet::new();
            self.outlet_arms += arms.len();
            for (arm, tally) in arms.iter().zip(counts) {
                let names = rows(&arm["items"])?;
                let actual = tally.as_object().ok_or("缺少回收机直取明细")?;
                if actual.keys().any(|k| !names.iter().any(|n| n == k)) {
                    return Err(format!("回收机直取物品超出取料范围 · {p:?}"));
                }
                for name in names {
                    let k = text(name)?;
                    if !keys.insert(k) {
                        return Err(format!("回收机直取物品重复 · {p:?} {k}"));
                    }
                    let open = integer(&ledger["opening"][k])?;
                    let close = integer(&ledger["closing"][k])?;
                    let taken = actual.get(k).map(integer).transpose()?.unwrap_or_default();
                    let made = observed
                        .get(k)
                        .map(integer)
                        .transpose()?
                        .unwrap_or_default();
                    if u128::from(open) + u128::from(made) != u128::from(close) + u128::from(taken)
                    {
                        return Err(format!("回收机直取与输出库存不符 · {p:?} {k}"));
                    }
                    let picked = self.outlet_picks.entry(k.to_owned()).or_default();
                    *picked = picked.checked_add(taken).ok_or("直取计数超出范围")?;
                }
            }
            for field in ["opening", "closing"] {
                let stock = ledger[field].as_object().ok_or("缺少回收机待取库存")?;
                if stock.len() != keys.len() || stock.keys().any(|k| !keys.contains(k.as_str())) {
                    return Err(format!("回收机待取库存物品与配置不符 · {p:?}"));
                }
            }
        } else if record["extraction"].is_object() {
            return Err(format!("回收机缺少直取臂配置 · {p:?}"));
        }
        if entry["from_output"] == true {
            let taken = integer(&record["taken"])?;
            let begin = integer(&record["opening"])?;
            let end = integer(&record["closing"])?;
            let made = super::sum_counts(observed.values())?;
            if u128::from(begin) + u128::from(made) != u128::from(end) + u128::from(taken) {
                return Err(format!("回收机直取与输出库存不符 · {p:?}"));
            }
            self.extracted += 1;
            self.extracted_items = self
                .extracted_items
                .checked_add(taken)
                .ok_or("直取计数超出范围")?;
        }
        if entry["receiver"].is_array() {
            let taken = integer(&record["received"])?;
            let provided = integer(&record["inserted"])?;
            let made = super::sum_counts(observed.values())?;
            let begin = integer(&record["opening"])?;
            let end = integer(&record["closing"])?;
            if u128::from(begin) + u128::from(made) + u128::from(provided)
                != u128::from(end) + u128::from(taken)
            {
                return Err(format!("回收直送与下游取料计数不符 · {p:?}"));
            }
            self.direct += 1;
            self.received = self
                .received
                .checked_add(taken)
                .ok_or("回收直送计数超出范围")?;
        }
        if let Some(arms) = entry["arms"].as_array() {
            let counts = rows(&record["arm_counts"])?;
            let taken = super::sum_counts(counts.iter())?;
            let start = integer(&record["opening"])?;
            let end = integer(&record["closing"])?;
            let produced = super::sum_counts(observed.values())?;
            if counts.len() != arms.len()
                || start as u128 + produced as u128 != end as u128 + taken as u128
            {
                return Err(format!("回收出料箱与取料计数不符 · {p:?}"));
            }
            self.buffered += 1;
            self.arms += arms.len();
            self.picked = self.picked.checked_add(taken).ok_or("取料计数超出范围")?;
            self.initial = self.initial.checked_add(start).ok_or("期初库存超出范围")?;
            self.final_stock = self
                .final_stock
                .checked_add(end)
                .ok_or("期末库存超出范围")?;
        }
        let survivors = record["returned"].as_object().ok_or("回收机返回计数缺失")?;
        if entry["junction"]==true {
            let target=&entry["receiver"];
            let dest=P(num(&target[0])? as i32,num(&target[1])? as i32);
            if !survivors.is_empty(){return Err("共用回收口的回流记录重复".into());}
            for (item,(lo,hi)) in permitted {
                let j=self.joins.entry((dest,item)).or_default();
                j.low=j.low.checked_add(lo).ok_or("汇流产量下界超出范围")?;
                j.high=j.high.checked_add(hi).ok_or("汇流产量上界超出范围")?;
            }
            for (item,n) in ignored {
                let j=self.joins.entry((dest,item)).or_default();
                j.survivors=j.survivors.checked_add(n).ok_or("汇流回流量超出范围")?;
            }
            for (item,v) in observed{
                let j=self.joins.entry((dest,item.clone())).or_default();
                j.received=j.received.checked_add(integer(v)?).ok_or("汇流交付量超出范围")?;
            }
            return Ok(());
        }
        if let Some(sink) = entry.get("inventory") {
            let xy = &sink["center"];
            let dest = P(num(&xy[0])? as i32, num(&xy[1])? as i32);
            self.outlets += 1;
            if let Some(profile)=record.get("storage"){
                let n=integer(&profile["samples"])?;
                if sink["shared"]!=true || n==0 || n!=integer(&profile["ticks"])?/20 {
                    return Err(format!("库存记录与测量时长不符 · {p:?}"));
                }
                let grams=num(&profile["grams"])?;
                let peak=num(&profile["peak_grams"])?;
                if grams<peak || grams>n as f64*peak+1.{
                    return Err(format!("库存重量超出采样范围 · {p:?}"));
                }
                self.inventory_samples.push(storage_report(profile,sink,n,grams,peak)?);
            }
            if !survivors.is_empty() {
                return Err("生产设备接收的回收物不能重复记作自回流".into());
            }
            for (item, count) in observed {
                if sink["inputs"].get(item).is_none()
                    && !permitted.contains_key(item)
                    && integer(count)? != 0
                {
                    return Err(format!("侧臂记录的产物缺少对应回收次数 · {p:?} {item}"));
                }
            }
            // A shared input inventory only identifies aggregate transfers.
            // Accumulate the recipe bounds before checking that inventory.
            for (item, (lo, hi)) in permitted {
                if sink["inputs"].get(&item).is_none() {
                    let count = observed
                        .get(&item)
                        .map(integer)
                        .transpose()?
                        .unwrap_or_default();
                    if !(lo..=hi).contains(&count) {
                        return Err(format!("回收机侧臂出料不符合配方数量 · {p:?} {item}"));
                    }
                    *reported.entry(item).or_default() += count as f64;
                    continue;
                }
                let sum = self.delivered.entry((dest, item.clone())).or_default();
                sum.0 = sum.0.checked_add(lo).ok_or("回收产量下界超出范围")?;
                sum.1 = sum.1.checked_add(hi).ok_or("回收产量上界超出范围")?;
            }
            for (item, v) in observed {
                if sink["inputs"].get(item).is_none() {
                    if !entry["extractors"].as_array().is_some_and(|arms| {
                        arms.iter().any(|a| {
                            a["items"]
                                .as_array()
                                .is_some_and(|ks| ks.iter().any(|k| k == item))
                        })
                    }) {
                        return Err(format!("回收机出料缺少去向 · {p:?} {item}"));
                    }
                    continue;
                }
                let n = integer(v)?;
                let sum = self.delivered.entry((dest, item.clone())).or_default();
                sum.2 = sum.2.checked_add(n).ok_or("回收交付量超出范围")?;
                *reported.entry(item.clone()).or_default() += n as f64;
            }
            return Ok(());
        }
        for (item, v) in observed {
            let n = integer(v)?;
            let (lo, hi) = permitted.remove(item).unwrap_or_default();
            if !(lo..=hi).contains(&n) {
                return Err(format!("回收出料不符合配方数量 · {p:?} {item} {n}"));
            }
            *reported.entry(item.clone()).or_default() += n as f64;
        }
        for (item, (lo, _)) in permitted {
            if lo > 0 {
                return Err(format!("回收出料缺少确定产物 · {p:?} {item}"));
            }
            reported.entry(item).or_default();
        }
        // A successful self-return is absent from both native counters.
        // The independently metered physical output still contains the item.
        for (item, v) in survivors {
            let recipe = format!("{item}-recycling");
            let n = integer(v)?;
            if n > integer(&record["produced"][item])?
                || completions.get(&recipe).is_none_or(|q| *q < n)
                || !db.recipes[&recipe].ignored_by_stats.contains_key(item)
            {
                return Err(format!("回收返回计数与配方不符 · {p:?} {item} {n}"));
            }
            *reported.entry(item.clone()).or_default() -= n as f64;
            for field in ["produced", "used"] {
                *adjustments
                    .entry(item.clone())
                    .or_default()
                    .entry(field.into())
                    .or_default() += n as f64;
            }
        }
        Ok(())
    }

    pub fn settle(&self,flows:&Value,reported:&mut Rates,adjustments:&mut Map<Rates>)->Result<()>{
        let mut bounds=Map::<(u128,u128,u128)>::new();
        for ((p,k),j) in &self.joins{
            let n=u128::from(j.received);
            let low=n.saturating_sub(u128::from(j.high));
            let high=n.checked_sub(u128::from(j.low)).ok_or_else(||format!("共用回收口产量低于配方下界 · {p:?} {k}"))?.min(u128::from(j.survivors));
            if low>high{return Err(format!("共用回收口产量超出配方范围 · {p:?} {k}"));}
            let v=bounds.entry(k.clone()).or_default();
            v.0+=low;
            v.1+=high;
            v.2+=n;
        }
        for (k,(low,high,received))in bounds{
            let count=reported.entry(k.clone()).or_default();
            // Only the ambiguous portion uses the native net counter.
            // A deterministic output or a pure self-return remains exact.
            let omitted=if low==high{low as f64}else{
                let difference=*count+received as f64-num(&flows[&k]["produced"])?;
                if difference.fract()!=0. || !(low as f64..=high as f64).contains(&difference){
                    return Err(format!("共用回收口与物料统计不符 · {k}"));
                }
                difference
            };
            *count+=received as f64-omitted;
            if omitted>0.{
                for key in ["produced","used"]{
                    *adjustments.entry(k.clone()).or_default().entry(key.into()).or_default()+=omitted;
                }
            }
        }
        Ok(())
    }

    pub fn summary(self, flows: &Value, levels: &Value, seconds: u64) -> Result<Value> {
        if !self.machines.is_empty() || self.sources == 0 {
            return Err("缺少回收机测点".into());
        }
        let db = data();
        let source = format!("{}-recycling", self.feed);
        let draws = self.sorted.get(&source).copied().unwrap_or_default();
        let consumed = integer(&flows[self.feed]["used"])?;
        let bonus = db.bonus.get(&source).map_or(0., |(tech, q)| {
            levels[tech].as_f64().unwrap_or_default() * q
        });
        let factor = 1. + bonus.min(db.recipes[&source].limit);
        // Each source can straddle the sampling boundaries with a work item
        // and a partially filled productivity bar.
        if (draws as f64 / factor - consumed as f64).abs() > 2. * self.sources as f64 {
            return Err(format!(
                "原料实耗与回收次数不符 · {} {consumed} / {draws}",
                self.feed
            ));
        }
        let mut stats = json!({"feed":self.feed,"consumed":consumed,"feed_s":consumed as f64/seconds as f64,
            "fixed":self.fixed,"mixed":self.mixed,"mixed_active":self.active,"changes":self.changes,
            "opening":self.opening,"closing":self.closing,"fixed_crafts":self.sorted,"mixed_crafts":self.recipes});
        if !self.inventory_samples.is_empty(){stats["shared_inventories"]=json!(self.inventory_samples);}
        if self.outlets > 0 {
            let mut items = Map::<u64>::new();
            for ((pos, k), (lo, hi, n)) in self.delivered {
                if !(lo..=hi).contains(&n) {
                    return Err(format!("回收直送量与配方不符 · {pos:?} {k} {n}"));
                }
                let v = items.entry(k).or_default();
                *v = v.checked_add(n).ok_or("回收交付总量超出范围")?;
            }
            stats["machine_outputs"] = json!({"chutes":self.outlets,"produced":items});
        }
        if self.direct > 0 {
            stats["direct_returns"] = json!({"links":self.direct,"receiver_crafts":self.received});
        }
        if self.outlet_arms > 0 {
            stats["output_pickups"] = json!({"arms":self.outlet_arms,"picked":self.outlet_picks});
        }
        if self.extracted > 0 {
            stats["pickup_returns"] = json!({"arms":self.extracted,"picked":self.extracted_items});
        }
        if self.buffered > 0 {
            stats["fixed_buffers"] = json!({"count":self.buffered,"arms":self.arms,"picked":self.picked,
                "opening":self.initial,"closing":self.final_stock});
        }
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, E, N, S, W};

    fn pair() -> Result<(Board, Value)> {
        let mut b = Board::default();
        b.add("recycler", P(0, 0), E, json!({}))?;
        b.belt(P(2, -1), E)?;
        b.add("recycler", P(8, 0), E, json!({}))?;
        b.add("steel-chest", P(10, -1), N, json!({}))?;
        b.add(BULK, P(10, 0), N, json!({}))?;
        b.add("recycler", P(9, 2), W, json!({}))?;
        b.add("steel-chest", P(6, 2), N, json!({}))?;
        b.add(BULK, P(6, 1), S, json!({}))?;
        Ok((
            b,
            json!({"feed":"scrap","fixed":[{"x":0,"y":0,"recipe":"scrap-recycling"}]}),
        ))
    }

    #[test]
    fn inventory_turnover_and_longest_pause_use_the_sample_period() -> Result<()> {
        let mut sample=json!({"ticks":120,"closed":4,"longest":3,"items":{
            "iron-plate":{"opening":3,"closing":5,"total":18,"max":6,"taken":12},
            "steel-plate":{"opening":9,"closing":9,"total":54,"max":9,"taken":0}
        }});
        let inventory=json!({"center":[6,7],"name":"rocket-silo","stop_mass":500000});
        let row=storage_report(&sample,&inventory,6,300.,75.)?;
        assert_eq!(row["gate"]["longest_s"],1.);
        assert_eq!(row["items"]["iron-plate"]["in_s"],7.);
        assert_eq!(row["items"]["iron-plate"]["out_s"],6.);
        assert_eq!(row["items"]["iron-plate"]["stock_seconds"],0.5);
        assert!(row["items"]["steel-plate"].get("stock_seconds").is_none());
        sample["items"]["iron-plate"]["opening"]=json!(20);
        assert!(storage_report(&sample,&inventory,6,300.,75.).is_err());
        Ok(())
    }

    #[test]
    fn shared_chutes_meter_the_union_of_products_but_retain_recipe_bounds() -> Result<()> {
        let mut probes = [
            json!({"accepted":["wire"],"inventory":{"inputs":{"copper-plate":0}}}),
            json!({"accepted":["gear"],"inventory":{"inputs":{"iron-plate":0}}}),
            json!({"accepted":["gear"],"inventory":{"inputs":{"iron-plate":0}}}),
        ];
        shared_products(&mut probes,&[0,1])?;
        assert_eq!(probes[0]["inventory"]["inputs"],json!({"copper-plate":0,"iron-plate":0}));
        assert_eq!(probes[1]["inventory"],probes[0]["inventory"]);
        assert_eq!(probes[1]["accepted"],json!(["gear"]));
        assert_eq!(probes[2]["inventory"]["inputs"],json!({"iron-plate":0}));
        Ok(())
    }

    #[test]
    fn a_shared_drop_tile_requires_distinct_lanes() -> Result<()> {
        let mut b = Board::default();
        b.add("recycler", P(0, 0), E, json!({"mirror":true}))?;
        b.add("recycler", P(5, 0), W, json!({}))?;
        let belt = b.belt(P(2, 0), S)?;
        let plan = json!({"feed":"scrap","fixed":[
            {"x":0,"y":0,"recipe":"scrap-recycling"},
            {"x":5,"y":0,"recipe":"scrap-recycling"}]});
        let spec = bind(&b, &plan)?;
        assert_eq!(spec["machines"][0]["lane"], 2);
        assert_eq!(spec["machines"][1]["lane"], 1);
        assert_eq!(spec["machines"][0]["drop"], spec["machines"][1]["drop"]);
        b.entities[belt].d = E;
        assert!(bind(&b, &plan).is_err());
        Ok(())
    }

    #[test]
    fn an_occupied_chute_needs_a_complete_partition_of_the_output() -> Result<()> {
        let mut b = Board::default();
        b.add("recycler", P(0, 0), E, json!({}))?;
        let spec = json!({"feed":"processing-unit","fixed":[
            {"x":0,"y":0,"recipe":"processing-unit-recycling"}]});
        let filter = |k: &str| json!({"use_filters":true,"filters":[{"name":k,"index":1}]});
        let x = b.add(BULK, P(2, -1), W, filter("advanced-circuit"))?;
        b.belt(P(3, -1), E)?;
        assert!(bind(&b, &spec).is_err());
        let y = b.add(BULK, P(0, 1), N, filter("electronic-circuit"))?;
        b.belt(P(0, 2), S)?;
        let valid = bind(&b, &spec)?;
        assert_eq!(
            valid["machines"][0]["extractors"].as_array().unwrap().len(),
            2
        );
        b.entities[y].attrs = json!({});
        assert!(bind(&b, &spec).is_err());
        b.entities[y].attrs = filter("electronic-circuit");
        b.entities[x].d = N;
        assert!(bind(&b, &spec).is_err());
        let mut sample = json!({"position":{"x":0,"y":0},"changes":0,"recovery":{
            "returned":{},"produced":{"electronic-circuit":15,"advanced-circuit":1},
            "extraction":{"opening":{"electronic-circuit":0,"advanced-circuit":1},
                "closing":{"electronic-circuit":3,"advanced-circuit":0},
                "counts":[{"advanced-circuit":2},{"electronic-circuit":12}]}}});
        let observe = |m: &Value| -> Result<Value> {
            let mut meter = Meter::new(&valid)?;
            meter.record(
                m,
                &Map::from([("processing-unit-recycling".into(), 3)]),
                &mut Rates::new(),
                &mut Map::new(),
            )?;
            meter.summary(&json!({"processing-unit":{"used":3}}), &json!({}), 1)
        };
        assert_eq!(
            observe(&sample)?["output_pickups"]["picked"]["electronic-circuit"],
            12
        );
        sample["recovery"]["extraction"]["counts"][0]["advanced-circuit"] = json!(1);
        assert!(observe(&sample).is_err());
        sample["recovery"]["extraction"]["counts"] =
            json!([{"electronic-circuit":12},{"advanced-circuit":2}]);
        assert!(observe(&sample).is_err());
        Ok(())
    }

    #[test]
    fn a_partial_inventory_receiver_requires_an_independent_drain() -> Result<()> {
        let mut b = Board::default();
        b.add("recycler", P(0, 0), E, json!({}))?;
        let receiver = b.add("electromagnetic-plant", P(4, 0), N, json!({}))?;
        b.entities[receiver].recipe = "supercapacitor".into();
        let spec = json!({"feed":"processing-unit","fixed":[
            {"x":0,"y":0,"recipe":"processing-unit-recycling"}],
            "receivers":[[4,0,"supercapacitor"]]});
        assert!(bind(&b, &spec).is_err());
        let arm = b.add(
            BULK,
            P(0, 1),
            N,
            json!({"use_filters":true,
            "filters":[{"name":"advanced-circuit","index":1}]}),
        )?;
        b.belt(P(0, 2), S)?;
        let bound = bind(&b, &spec)?;
        let entry = &bound["machines"][0];
        assert_eq!(entry["inventory"]["inputs"]["electronic-circuit"], 4.);
        assert_eq!(entry["extractors"][0]["items"], json!(["advanced-circuit"]));
        let mut sample = json!({"position":{"x":0,"y":0},"changes":0,"recovery":{
            "returned":{},"produced":{"advanced-circuit":0},
            "extraction":{"opening":{"advanced-circuit":1},"closing":{"advanced-circuit":0},
                "counts":[{"advanced-circuit":1}]}}});
        let idle = |s: &Value| {
            Meter::new(&bound)?.record(s, &Map::new(), &mut Rates::new(), &mut Map::new())
        };
        idle(&sample)?;
        sample["recovery"]["produced"]["advanced-circuit"] = json!(1);
        sample["recovery"]["extraction"]["counts"][0]["advanced-circuit"] = json!(2);
        assert!(idle(&sample).is_err());
        b.entities[arm].attrs = json!({});
        assert!(bind(&b, &spec).is_err());
        Ok(())
    }

    #[test]
    fn direct_links_count_external_inserts_and_require_a_closed_pair() -> Result<()> {
        let mut b = Board::default();
        b.add("recycler", P(0, 0), E, json!({}))?;
        b.belt(P(2, -1), E)?;
        let plan = json!({"feed":"scrap","fixed":[{"x":0,"y":0,"recipe":"scrap-recycling"}]});
        b.add("recycler", P(10, 0), E, json!({}))?;
        b.add("recycler", P(14, 0), W, json!({}))?;
        b.add(BULK, P(10, -2), N, json!({}))?;
        let spec = bind(&b, &plan)?;
        let links = rows(&spec["machines"])?;
        assert_eq!(links[1]["receiver"], json!([14.0, 0.0]));
        assert_eq!(links[2]["inbound"][0]["center"], json!([10.5, -1.5]));
        let mut measure = json!({"position":{"x":14,"y":0},"changes":0,"recovery":{
            "opening":1,"closing":2,"received":6,"inserted":5,
            "returned":{"stone":2},"produced":{"stone":2}}});
        let tally = Map::from([("stone-recycling".into(), 9)]);
        let observe =
            |s: &Value| Meter::new(&spec)?.record(s, &tally, &mut Rates::new(), &mut Map::new());
        observe(&measure)?;
        measure["recovery"]["inserted"] = json!(4);
        assert!(observe(&measure).is_err());
        b.entities[b.occ[&P(14, 0)]].d = E;
        b.belt(P(16, -1), E)?;
        assert!(bind(&b, &plan).is_err());
        Ok(())
    }

    #[test]
    fn mixer_assignment_requires_the_chest_and_return_path() -> Result<()> {
        let (mut b, mut plan) = pair()?;
        let spec = bind(&b, &plan)?;
        assert_eq!(rows(&spec["machines"])?.len(), 3);
        assert_eq!(spec["machines"][0]["recipe"], "scrap-recycling");
        assert_eq!(spec["machines"][1]["pickup"], json!([10.5, 0.5]));
        plan["fixed"][0]["x"] = json!(8);
        assert!(bind(&b, &plan).is_err());
        plan["fixed"][0]["x"] = json!(0);
        let arm = b.occ[&P(6, 1)];
        b.entities[arm].d = N;
        assert!(bind(&b, &plan).is_err());
        Ok(())
    }

    #[test]
    fn counted_chest_accounts_for_each_pickup_and_inventory_change() -> Result<()> {
        let mut b = Board::default();
        b.add("recycler", P(0, 0), E, json!({}))?;
        b.add("steel-chest", P(2, -1), N, json!({}))?;
        b.add(crate::board::STACK, P(3, -1), W, json!({}))?;
        b.belt(P(4, -1), E)?;
        b.add(crate::board::STACK, P(2, 0), N, json!({}))?;
        b.belt(P(2, 1), S)?;
        let plan = json!({"feed":"scrap","fixed":[{"x":0,"y":0,"recipe":"scrap-recycling"}]});
        let spec = bind(&b, &plan)?;
        assert_eq!(rows(&spec["machines"][0]["arms"])?.len(), 2);
        let mut sample = json!({"position":{"x":0,"y":0},"recipe":"scrap-recycling","changes":0,
            "recovery":{"produced":{"stone":44},"returned":{},"opening":10,"closing":6,"arm_counts":[16,32]}});
        let tally = Map::from([("scrap-recycling".into(), 100)]);
        let observe = |m: &Value| -> Result<Value> {
            let mut meter = Meter::new(&spec)?;
            meter.record(m, &tally, &mut Rates::new(), &mut Map::new())?;
            meter.summary(&json!({"scrap":{"used":100}}), &json!({}), 1)
        };
        assert_eq!(observe(&sample)?["fixed_buffers"]["picked"], 48);
        sample["recovery"]["closing"] = json!(7);
        assert!(observe(&sample).is_err());
        sample["recovery"]["closing"] = json!(6);
        sample["recovery"]["arm_counts"] = json!([48]);
        assert!(observe(&sample).is_err());
        b.add(BULK, P(2, -2), N, json!({}))?;
        assert!(bind(&b, &plan).is_err());
        Ok(())
    }

    #[test]
    fn fixed_return_requires_both_transfers_and_inverse_recipes() -> Result<()> {
        let (mut b, mut plan) = pair()?;
        let m = b.add("assembling-machine-1", P(21, 2), N, json!({}))?;
        b.entities[m].recipe = "steel-chest".into();
        b.add("recycler", P(25, 4), N, json!({}))?;
        b.add("steel-chest", P(24, 1), N, json!({}))?;
        b.add(BULK, P(23, 1), E, json!({}))?;
        plan["fixed"]
            .as_array_mut()
            .unwrap()
            .push(json!({"x":25,"y":4,"recipe":"steel-chest-recycling"}));
        assert!(bind(&b, &plan).is_err());
        b.add(BULK, P(23, 2), W, json!({}))?;
        assert!(bind(&b, &plan).is_ok());
        b.entities[m].recipe = "iron-chest".into();
        assert!(bind(&b, &plan).is_err());
        b.entities[m].recipe = "recycler".into();
        plan["fixed"][1]["recipe"] = json!("recycler-recycling");
        assert!(bind(&b, &plan).is_ok());
        plan["fixed"][1]["recipe"] = json!("roboport-recycling");
        assert!(bind(&b, &plan).is_err());
        Ok(())
    }

    #[test]
    fn measured_returns_are_excluded_from_native_output_and_use() -> Result<()> {
        let (b, plan) = pair()?;
        let spec = bind(&b, &plan)?;
        let mut meter = Meter::new(&spec)?;
        let mut reported = Rates::new();
        let mut adjustments = Map::new();
        let source = json!({"position":{"x":0,"y":0},"recipe":"scrap-recycling","changes":0,
            "recovery":{"produced":{"stone":2},"returned":{}}});
        meter.record(
            &source,
            &Map::from([("scrap-recycling".into(), 10)]),
            &mut reported,
            &mut adjustments,
        )?;
        let mixed = json!({"position":{"x":8,"y":0},"changes":1,"recovery":{"opening":1,
            "closing":0,"produced":{"stone":1,"electronic-circuit":5},"returned":{"stone":1}}});
        let tally = Map::from([
            ("stone-recycling".into(), 2),
            ("processing-unit-recycling".into(), 1),
        ]);
        meter.record(&mixed, &tally, &mut reported, &mut adjustments)?;
        let idle = json!({"position":{"x":9,"y":2},"changes":0,"recovery":{"opening":0,
            "closing":0,"produced":{},"returned":{}}});
        meter.record(&idle, &Map::new(), &mut reported, &mut adjustments)?;
        let stats = meter.summary(
            &json!({"scrap":{"used":5}}),
            &json!({"scrap-recycling":10}),
            2,
        )?;
        assert_eq!(reported["stone"], 2.);
        assert_eq!(adjustments["stone"]["used"], 1.);
        assert_eq!(adjustments["stone"]["produced"], 1.);
        assert_eq!(stats["feed_s"], 2.5);
        assert_eq!(stats["mixed_active"], 1);

        let mut missing = mixed.clone();
        missing["recovery"]["produced"]["electronic-circuit"] = json!(4);
        assert!(Meter::new(&spec)?
            .record(&missing, &tally, &mut reported, &mut adjustments)
            .is_err());
        assert!(Meter::new(&spec)?
            .record(&source, &tally, &mut reported, &mut adjustments)
            .is_err());
        Ok(())
    }
}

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
        ("    if r.fixed then\n      local belt=at(entry.belt,entry.drop)",
         "    if entry.arms then bind_recovery_arms(r,entry,at)\n    elseif r.fixed then\n      local belt=at(entry.belt,entry.drop)".into()),
        ("      r.held=r.stack.valid_for_read and r.stack.count or 0",
         "      if r.arms then sample_recovery_arms(r,true)\n      else r.held=r.stack.valid_for_read and r.stack.count or 0 end".into()),
        ("  return {produced=r.produced,returned=r.returned,",
         "  return {produced=r.produced,returned=r.returned,arm_counts=r.counts,".into()),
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
    let mut destinations = BTreeSet::new();
    let mut transfers = BTreeSet::new();
    let mut pickups = BTreeMap::<P, Vec<_>>::new();
    let mut inbound = BTreeMap::<P, Vec<Value>>::new();
    for e in b.entities.iter().filter(|e| e.name.ends_with("inserter")) {
        let distance = if e.name == crate::inserters::LONG {
            2
        } else {
            1
        };
        let from = e.pos.step(e.d, distance);
        let to = e.pos.step(e.d, -distance);
        destinations.insert(to);
        if let Some(m) = b.get(to).filter(|m| m.name == "recycler") {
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
    let mut meters = BTreeSet::new();
    let mut direct_receivers = BTreeMap::new();
    let mut return_graph = BTreeMap::new();
    for e in b.entities.iter().filter(|e| e.name == "recycler") {
        let p = e.pos;
        let drop = crate::recovery::ejection(p, e.d);
        let target = b
            .get(drop)
            .ok_or_else(|| format!("回收机缺少出料落点 · {drop:?}"))?;
        if !meters.insert(drop) {
            return Err(format!("回收机出料测点重复 · {drop:?}"));
        }
        let fixed_recipe = fixed.get(&p).copied();
        let record = if target.name == "recycler" {
            if fixed_recipe.is_some()
                || fixed.contains_key(&target.pos)
                || p == target.pos
                || direct_receivers.insert(target.pos, p).is_some()
            {
                return Err(format!("混合回收机直送测点不唯一或连接固定配方 · {p:?}"));
            }
            return_graph.insert(p, target.pos);
            let arms = inbound
                .get(&target.pos)
                .map(Vec::as_slice)
                .unwrap_or_default();
            json!({"center":e.center(),"receiver":target.center(),"inbound":arms})
        } else if crate::recovery::belt_drop(target, e.d) {
            let recipe = fixed_recipe.ok_or_else(|| format!("回收带缺少固定配方 · {p:?}"))?;
            json!({"center":e.center(),"recipe":recipe,"belt":target.name,"drop":target.center()})
        } else {
            let arms = pickups.get(&drop).map(Vec::as_slice).unwrap_or_default();
            if target.name != "steel-chest" || arms.is_empty() || destinations.contains(&drop) {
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
                        if arms.len() != 1 || !product || !reclaim {
                            return Err(format!("回流臂与回收配方不符 · {:?}", arm.pos));
                        }
                        if !transfers.contains(&(dest.pos, p)) {
                            return Err(format!("回收机缺少配对进料臂 · {p:?}"));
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
        machines.push(record);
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

#[derive(Default)]
pub(super) struct Meter<'a> {
    feed: &'a str,
    machines: BTreeMap<P, &'a Value>,
    direct: usize,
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
        let db = data();
        for (k, &n) in completions {
            let r = db
                .recipes
                .get(k)
                .ok_or_else(|| format!("回收记录配方不存在 · {k}"))?;
            if !k.ends_with("-recycling") || !db.options(r, None).contains(&"recycler") {
                return Err(format!("回收机观测到非回收配方 · {k}"));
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
        if self.direct > 0 {
            stats["direct_returns"] = json!({"links":self.direct,"receiver_crafts":self.received});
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

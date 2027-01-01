//! Capture steady resource rules and the timing limits of non-recipe devices.
use super::{extract, lab, map, num, read, rows, sockets, text, version, Lab, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const CONTROL: &str = include_str!("nodes.lua");

fn probe(cfg: &Value, release: &str, refresh: bool) -> Result<Value> {
    let root = lab::job_root("node-rates")?;
    let data = root.join("script-output/results.json");
    if !refresh && data.is_file() {
        let _lock = lab::lock(&root)?;
        let script = root.join("mods").join(format!("{}_0.1.0", lab::PROBE));
        if sockets::same_probe(&script, cfg, CONTROL)
            && version(&root.join("benchmark.log"))? == release
        {
            return read(&data);
        }
    }
    let env = Lab::open("node-rates", lab::Profile::Sockets)?;
    env.benchmark(CONTROL, cfg, super::super::integer(&cfg["stop"])? + 1, true)
}

pub(super) fn export(raw: &Value, rules: &Value, release: &str, refresh: bool) -> Result<Value> {
    let mut types = BTreeMap::new();
    for kind in [
        "offshore-pump",
        "rocket-silo",
        "lab",
        "boiler",
        "generator",
        "mining-drill",
        "reactor",
        "fusion-reactor",
        "fusion-generator",
        "solar-panel",
        "accumulator",
        "beacon",
        "roboport",
        "pump",
        "assembling-machine",
        "furnace",
        "inserter",
    ] {
        for name in map(&raw[kind])?.keys() {
            if matches!(kind, "assembling-machine" | "furnace" | "inserter")
                && rules["machines"].get(name).is_none()
                && rules["inserters"].get(name).is_none()
            {
                continue;
            }
            types.insert(name, kind);
        }
    }
    let grades = map(&rules["levels"])?.keys().collect::<Vec<_>>();
    let jobs = json!({"qualities":grades,"devices":types.keys().collect::<Vec<_>>(),"stop":5200});
    let measured = probe(&jobs, release, refresh)?;
    if measured["version"] != release {
        return Err("设备测量的游戏版本与原型不一致".into());
    }
    let mut output = json!({"version":release,"day":measured["day"],"launch_ticks":{},"cargo_closed_ticks":{},
        "resource_drain":{},"shore":{},"research_speed":[],"power":{},"deposits":{},"devices":{},"technologies":{}});
    output["footprints"] = json!(map(&measured["footprints"])?
        .iter()
        .collect::<BTreeMap<_, _>>());
    for q in &grades {
        output["launch_ticks"][*q] = json!(num(&measured["launch_ticks"][*q])? as u64);
        output["cargo_closed_ticks"][*q] = json!(num(&measured["cargo_closed_ticks"][*q])? as u64);
        output["resource_drain"][*q] = measured["quality"][*q]["resource_drain"].clone();
    }
    for (key, p) in map(&raw["planet"])? {
        let settings = &p["map_gen_settings"]["autoplace_settings"];
        for tile in map(&settings["tile"]["settings"])?.keys() {
            let proto = &raw["tile"][tile];
            if let Some(fluid) = proto["fluid"].as_str() {
                let place = &mut output["shore"][key];
                if !place.is_null() && place["fluid"] != fluid {
                    return Err(format!("地表 {key} 需要选择取液地块"));
                }
                if place.is_null() || tile.len() < text(&place["tile"])?.len() {
                    let terrain = &proto["collision_mask"]["layers"];
                    let mut blocked = BTreeSet::new();
                    for (name, belt) in map(&raw["underground-belt"])? {
                        if let Some(mask) = belt["underground_collision_mask"]["layers"].as_object()
                        {
                            if mask.keys().any(|layer| terrain[layer] == true) {
                                blocked.insert(name);
                            }
                        }
                    }
                    for (name, pipe) in map(&raw["pipe-to-ground"])? {
                        for connection in rows(&pipe["fluid_box"]["pipe_connections"])? {
                            if let Some(mask) =
                                connection["underground_collision_mask"]["layers"].as_object()
                            {
                                if mask.keys().any(|layer| terrain[layer] == true) {
                                    blocked.insert(name);
                                }
                            }
                        }
                    }
                    *place = json!({"tile":tile,"fluid":fluid,"destroy":proto["destroys_dropped_items"]==true,
                        "blocked_underground":blocked});
                }
            }
        }
    }
    for (name, r) in map(&raw["resource"])? {
        let sites = map(&raw["planet"])?
            .iter()
            .filter_map(|(site, p)| {
                p["map_gen_settings"]["autoplace_settings"]["entity"]["settings"]
                    .get(name)
                    .map(|_| site)
            })
            .collect::<BTreeSet<_>>();
        let mine = &r["minable"];
        let (product, amount) = if let Some(item) = mine["result"].as_str() {
            (item, 1.)
        } else {
            let [row] = rows(&mine["results"])? else {
                return Err(format!("矿床 {name} 的产物不唯一"));
            };
            (text(&row["name"])?, num(&row["amount"])?)
        };
        let mut rec = json!({"sites":sites,"category":r["category"].as_str().unwrap_or("basic-solid"),
            "time":mine["mining_time"],"product":product,"amount":amount});
        if let Some(input) = mine["required_fluid"].as_str() {
            // Fluid cost is expressed per ten mining cycles.
            rec["fluid"] = json!([input, num(&mine["fluid_amount"])? / 10.]);
        }
        if r["infinite"] == true {
            rec["normal"] = r["normal"].clone();
            rec["minimum"] = r["minimum"].clone();
        }
        output["deposits"][name] = rec;
    }
    for (name, kind) in types {
        let source = &raw[kind][name];
        let mut stats = measured["devices"][name]["normal"].clone();
        if !stats.is_object() {
            return Err(format!("未返回设备属性 {name}"));
        }
        let stats_map = stats.as_object_mut().unwrap();
        for field in [
            "speed",
            "watts",
            "output_w",
            "fluid_s",
            "buffer_j",
            "mining_radius",
        ] {
            if stats_map.remove(field).is_some() {
                stats_map.insert(
                    field.to_owned(),
                    json!(grades
                        .iter()
                        .map(|q| (*q, &measured["devices"][name][*q][field]))
                        .collect::<BTreeMap<_, _>>()),
                );
            }
        }
        stats["kind"] = json!(kind);
        if kind == "offshore-pump" {
            let mut wet = BTreeSet::new();
            for rule in rows(&source["tile_buildability_rules"])? {
                if rule["required_tiles"]["layers"]["water_tile"] != true {
                    continue;
                }
                let area = &rule["area"];
                let axis = |i: usize| -> Result<_> {
                    let low = (num(&area[0][i])? + 0.5).floor() as i32;
                    let high = (num(&area[1][i])? + 0.5).ceil() as i32;
                    Ok(low..high)
                };
                for dx in axis(0)? {
                    for dy in axis(1)? {
                        wet.insert([dx, dy]);
                    }
                }
            }
            if wet.is_empty() {
                return Err("近海泵缺少岸线约束".into());
            }
            stats["collision_box"] = source["collision_box"].clone();
            stats["shore_tiles"] = json!(wet);
            let pump: crate::plan::nodes::Device =
                serde_json::from_value(stats.clone()).map_err(|e| e.to_string())?;
            let cases = rows(&measured["pump_spacing"])?;
            if cases.len() != 320 {
                return Err("近海泵间距测量不完整".into());
            }
            for row in cases {
                let p = crate::board::P(num(&row[0])? as i32, num(&row[1])? as i32);
                let d = num(&row[2])? as u8;
                if row[3] != pump.compatible(p, d) {
                    return Err(format!("近海泵建造条件与游戏不符 {p:?} / {d}"));
                }
            }
            stats["fluid_source_offset"] = source["fluid_source_offset"].clone();
        }
        if matches!(
            kind,
            "mining-drill" | "offshore-pump" | "generator" | "boiler"
        ) {
            let mut ports = Vec::new();
            for key in ["fluid_box", "input_fluid_box", "output_fluid_box"] {
                let Some(v) = source.get(key) else { continue };
                for pipe in rows(&v["pipe_connections"])? {
                    let p = pipe.get("position").unwrap_or(&pipe["positions"][0]);
                    let direction = num(&pipe["direction"])? as u8;
                    if !direction.is_multiple_of(4) || direction >= 16 {
                        return Err(format!("非正交管口 {name}"));
                    }
                    ports.push(
                        json!({"x":num(&p[0])?,"y":num(&p[1])?,"d":direction/4,"fluid":v["filter"],
                         "output":key=="output_fluid_box"||v["production_type"]=="output"}),
                    );
                }
            }
            stats["ports"] = json!(ports);
        }
        for field in [
            "resource_categories",
            "target_temperature",
            "maximum_temperature",
            "minimum_input_temperature",
            "surface_conditions",
            "inputs",
        ] {
            if let Some(v) = source.get(field) {
                stats[field] = v.clone();
            }
        }
        if let Some(w) = source
            .get("consumption")
            .or_else(|| source.get("energy_usage"))
        {
            if w.is_string() {
                stats["active_w"] = json!(extract::energy(w)?);
            }
        }
        if source["energy_source"]["type"] == "burner" {
            stats["burner"] = json!(true);
            stats["effectivity"] = json!(source["energy_source"]["effectivity"]
                .as_f64()
                .unwrap_or(1.));
        }
        output["devices"][name] = stats;
    }
    for key in ["water", "steam"] {
        let fluid = &raw["fluid"][key];
        output["power"][key] = json!({"temperature":fluid["default_temperature"],"joules_per_degree":extract::energy(&fluid["heat_capacity"])?});
    }
    for (class, name, slot) in [
        ("reactor", "nuclear-reactor", "heat_buffer"),
        ("reactor", "heating-tower", "heat_buffer"),
        ("heat-pipe", "heat-pipe", "heat_buffer"),
        ("boiler", "heat-exchanger", "energy_source"),
    ] {
        let heat = &raw[class][name][slot];
        output["power"][name] = json!({"joules_per_degree":extract::energy(&heat["specific_heat"])?,
            "maximum":heat["max_temperature"],"minimum":heat["min_working_temperature"],"connections":rows(&heat["connections"])?,

            "start":heat["default_temperature"].as_f64().unwrap_or(15.)});
    }
    for name in ["uranium-fuel-cell", "fusion-power-cell"] {
        output["power"][name] = json!(extract::energy(&raw["item"][name]["fuel_value"])?);
    }
    let mut speeds = BTreeMap::new();
    for (name, r) in map(&raw["technology"])? {
        if let Some(effect) = r["effects"]
            .as_array()
            .and_then(|list| list.iter().find(|e| e["type"] == "laboratory-speed"))
        {
            let n = name
                .rsplit('-')
                .next()
                .and_then(|k| k.parse::<u32>().ok())
                .ok_or("未找到研究速度等级")?;
            speeds.insert(n, num(&effect["modifier"])?);
        }
        let Some(unit) = r.get("unit") else { continue };
        let mut t = json!({"time":unit["time"],"packs":{}});
        for i in rows(&unit["ingredients"])? {
            t["packs"][text(&i[0])?] = i[1].clone();
        }
        for k in ["count", "count_formula"] {
            if let Some(v) = unit.get(k) {
                t[k] = v.clone();
            }
        }
        output["technologies"][name] = t;
    }
    for (kind, key) in [
        ("laboratory-productivity", "research_productivity"),
        ("mining-drill-productivity-bonus", "mining_productivity"),
    ] {
        let mut field = map(&raw["technology"])?
            .values()
            .flat_map(|t| t["effects"].as_array().into_iter().flatten())
            .filter(|e| e["type"] == kind)
            .map(|e| num(&e["modifier"]));
        let first = field
            .next()
            .ok_or_else(|| format!("缺少科技增益 {kind}"))??;
        if field.any(|v| v != Ok(first)) {
            return Err(format!("科技增益不恒定 {kind}"));
        }
        output[key] = json!(first);
    }
    output["research_speed"] = json!(speeds.into_values().collect::<Vec<_>>());
    Ok(output)
}

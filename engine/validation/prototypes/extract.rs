//! Reduce a vanilla prototype dump to the numeric fields the planner uses.
use super::{map, num, rows, text, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

type Fuels<'a> = BTreeMap<&'a str, Vec<(&'a str, u64)>>;

// Power and storage values in the dump are decimal SI literals.
pub(super) fn energy(v: &Value) -> Result<u64> {
    let s = text(v)?;
    let bad = || format!("无法读取能量或功率 {s}");
    let stripped = s.strip_suffix(['J', 'W']).ok_or_else(bad)?;
    let (digits, multiplier) = match stripped.as_bytes().last() {
        Some(b'k') => (&stripped[..stripped.len() - 1], 1_000u64),
        Some(b'M') => (&stripped[..stripped.len() - 1], 1_000_000),
        Some(b'G') => (&stripped[..stripped.len() - 1], 1_000_000_000),
        Some(b'T') => (&stripped[..stripped.len() - 1], 1_000_000_000_000),
        _ => (stripped, 1),
    };
    let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let mantissa = format!("{whole}{frac}").parse::<u64>().map_err(|_| bad())?;
    let divisor = 10u64.checked_pow(frac.len() as u32).ok_or_else(bad)?;
    Ok(mantissa.checked_mul(multiplier).ok_or_else(bad)? / divisor)
}

fn field(object: &Value, key: &str, default: Value) -> Value {
    object.get(key).cloned().unwrap_or(default)
}

fn recipe(r: &Value) -> Result<Value> {
    let mut out = json!({
        "time":field(r,"energy_required",json!(0.5)),
        "prod":field(r,"allow_productivity",json!(false)),
        "limit":field(r,"maximum_productivity",json!(3)),
        "categories":field(r,"categories",json!(["crafting"]))
    });
    for k in ["parameter", "hidden", "surface_conditions", "main_product"] {
        if let Some(x) = r.get(k) {
            out[k] = x.clone();
        }
    }
    for (list, side, prefix) in [
        ("ingredients", "inputs", "input_"),
        ("results", "outputs", ""),
    ] {
        out[side] = json!({});
        for part in rows(&r[list])? {
            let name = text(&part["name"])?;
            if out[side].get(name).is_some() {
                return Err(format!("重复物料 {} · {side}/{name}", r["name"]));
            }
            num(&part["amount"])?;
            out[side][name] = part["amount"].clone();
            for (k, v) in map(part)? {
                if !matches!(
                    k.as_str(),
                    "type" | "name" | "amount" | "show_details_in_recipe_tooltip"
                ) {
                    // Keep per-ingredient exemptions distinct from product exemptions.
                    out[format!("{prefix}{k}")][name] = v.clone();
                }
            }
        }
    }
    Ok(out)
}

fn machine(m: &Value, fuels: &Fuels, smelter: bool) -> Result<Value> {
    let energy_source = &m["energy_source"];
    let mut out = json!({});
    if smelter {
        out["automatic"] = json!(true);
    }
    if energy_source["type"] != "electric" {
        let mut choices = Vec::new();
        for category in rows(&energy_source["fuel_categories"])? {
            if let Some(group) = fuels.get(text(category)?) {
                choices.extend_from_slice(group);
            }
        }
        let (item, joules) = match choices.as_slice() {
            [only] => *only,
            _ if smelter => choices
                .iter()
                .copied()
                .find(|&(k, _)| k == "coal")
                .ok_or_else(|| format!("{} 缺少默认燃料", m["name"]))?,
            _ => return Err(format!("设备 {} 的燃料选择不唯一", m["name"])),
        };
        out["burner"] = json!({
            "item":item,"joules":joules,"watts":energy(&m["energy_usage"])?,
            "effectivity":field(energy_source,"effectivity",json!(1))
        });
    }
    let size = |i: usize| -> Result<i64> {
        Ok((num(&m["collision_box"][1][i])? * 2. + 0.2).round_ties_even() as i64)
    };
    let (w, h) = (size(0)?, size(1)?);
    let slots = m["module_slots"].as_u64().unwrap_or(0);
    if w != h || (!smelter && out.get("burner").is_some() && slots == 0) {
        out["planning_only"] = json!(true);
        out["footprint"] = json!([w, h]);
    }
    if let Some(v) = m.get("vector_to_place_result") {
        num(&v[0])?;
        num(&v[1])?;
        out["vector_to_place_result"] = v.clone();
    }
    if m["use_mirroring"] == true {
        out["use_mirroring"] = json!(true);
    }
    out["size"] = json!(w);
    out["slots"] = json!(slots);
    out["speed"] = m["crafting_speed"].clone();
    out["categories"] = m["crafting_categories"].clone();
    let recv = &m["effect_receiver"];
    out["prod"] = field(&recv["base_effect"], "productivity", json!(0));
    out["surface_conditions"] = field(m, "surface_conditions", json!([]));
    out["beacons"] = json!(
        recv["uses_beacon_effects"] != false
            && (m.get("allowed_effects").is_none()
                || rows(&m["allowed_effects"])?.iter().any(|v| v == "speed"))
    );
    let mut ports = Vec::new();
    let mut bidirectional = Vec::new();
    for fluid in rows(&m["fluid_boxes"])? {
        for conn in rows(&fluid["pipe_connections"])? {
            let p = &conn["position"];
            if conn["flow_direction"] == "input-output" {
                bidirectional.push(ports.len());
            }
            ports.push(json!([
                fluid["production_type"],
                conn["direction"],
                p[0],
                p[1]
            ]));
        }
    }
    out["fluid_ports"] = json!(ports);
    if !bidirectional.is_empty() {
        out["bidirectional_ports"] = json!(bidirectional);
    }
    Ok(out)
}

fn expansion(raw: &Value, fuels: &Fuels, rules: &mut Value) -> Result<()> {
    let constants = &raw["utility-constants"]["default"];
    let tower = &raw["reactor"]["heating-tower"];
    let heat = &tower["heat_buffer"];
    let source = &tower["energy_source"];
    let burner = &raw["inserter"]["burner-inserter"]["energy_source"];
    let accepts = rows(&burner["fuel_categories"])?;
    let mut common = BTreeSet::new();
    for cat in rows(&source["fuel_categories"])? {
        if accepts.contains(cat) {
            common.insert(text(cat)?);
        }
    }
    let mut allowed = json!({});
    for cat in common {
        for &(name, joules) in fuels
            .get(cat)
            .ok_or_else(|| format!("缺少燃料分类 {cat}"))?
        {
            allowed[name] = json!(joules);
        }
    }
    let ports = rows(&heat["connections"])?
        .iter()
        .map(|c| json!([c["position"][0], c["position"][1], c["direction"]]))
        .collect::<Vec<_>>();
    rules["thermal"] = json!({
        "freezing":constants["freezing_temperature"],"maximum":heat["max_temperature"],
        "watts":energy(&tower["consumption"])?,"effectivity":source["effectivity"],
        "tower_capacity":energy(&heat["specific_heat"])?,
        "pipe_capacity":energy(&raw["heat-pipe"]["heat-pipe"]["heat_buffer"]["specific_heat"])?,
        "ports":ports,"fuels":allowed
    });
    rules["lightning"] = json!({});
    for (name, planet) in map(&raw["planet"])? {
        if planet["lightning_properties"]["lightnings_per_chunk_per_tick"]
            .as_f64()
            .unwrap_or(0.)
            > 0.
        {
            rules["lightning"][name] =
                raw["lightning-attractor"]["lightning-rod"]["range_elongation"].clone();
        }
    }
    rules["rocket"] = json!({
        "weight":constants["default_rocket_lift_weight"],
        "slots":raw["rocket-silo-rocket"]["rocket-silo-rocket"]["inventory_size"]
    });
    Ok(())
}

fn surfaces(raw: &Value) -> Result<Value> {
    let mut defaults = Map::new();
    for (k, p) in map(&raw["surface-property"])? {
        defaults.insert(k.clone(), p["default_value"].clone());
    }
    let mut surfaces = json!({});
    for table in ["planet", "surface"] {
        if let Some(group) = raw[table].as_object() {
            for (k, p) in group {
                let mut values = defaults.clone();
                if let Some(m) = p["surface_properties"].as_object() {
                    values.extend(m.clone());
                }
                surfaces[k] = Value::Object(values);
            }
        }
    }
    Ok(surfaces)
}

fn devices(raw: &Value, rules: &mut Value) -> Result<()> {
    let beacon = &raw["beacon"]["beacon"];
    let mut profile = Vec::new();
    for v in rows(&beacon["profile"])?.iter().take(24) {
        profile.push(if v.is_f64() {
            json!((num(v)? * 1e6).round_ties_even() / 1e6)
        } else {
            v.clone()
        });
    }
    let chest=&raw["container"]["steel-chest"];
    let bounds=&chest["collision_box"];
    if !(0..2).all(|axis|bounds[0][axis].as_f64().is_some_and(|x|x>=-0.5)
        && bounds[1][axis].as_f64().is_some_and(|x|x<=0.5)) {
        return Err("钢箱占地需要一格".into());
    }
    rules["steel_chest_slots"]=chest["inventory_size"].clone();
    rules["drills"] = json!({});
    for (name, drill) in map(&raw["mining-drill"])? {
        let Some(vector) = drill.get("vector_to_place_result") else { continue };
        if num(&vector[0])? == 0. && num(&vector[1])? == 0. {
            continue;
        }
        let size = |axis: usize| -> Result<i64> {
            let bounds = &drill["collision_box"];
            Ok((num(&bounds[1][axis])? - num(&bounds[0][axis])?).ceil() as i64)
        };
        rules["drills"][name] = json!({
            "footprint":[size(0)?,size(1)?],
            "vector_to_place_result":vector,
            "use_mirroring":drill["use_mirroring"] == true,
            "burner":drill["energy_source"]["type"] == "burner"
        });
    }
    rules["inserters"] = json!({});
    for (name, hand) in map(&raw["inserter"])? {
        let vector =
            |key: &str| -> Result<[f64; 2]> { Ok([num(&hand[key][0])?, num(&hand[key][1])?]) };
        rules["inserters"][name] = json!({
            "use_mirroring":field(hand,"use_mirroring",json!(true)),
            "pickup":vector("pickup_position")?,
            "insert":vector("insert_position")?,
            "filters":field(hand,"filter_count",json!(0)),
            "wait_for_full_hand":hand["wait_for_full_hand"]==true,
            "belt_layers":field(hand,"max_belt_stack_size",json!(1)),
            "burner":hand["energy_source"]["type"]=="burner"
        });
    }
    let underground =
        rows(&raw["pipe-to-ground"]["pipe-to-ground"]["fluid_box"]["pipe_connections"])?
            .iter()
            .find(|port| port["connection_type"] == "underground")
            .ok_or("地下管缺少连接口")?;
    rules["pipe_reach"] = underground["max_underground_distance"].clone();
    rules["beacon"] = json!({
        "reach":beacon["supply_area_distance"],
        "base":beacon["distribution_effectivity"],
        "per_quality":beacon["distribution_effectivity_bonus_per_quality_level"],
        "profile":profile,"slots":beacon["module_slots"]
    });
    rules["levels"] = json!({});
    for (k, p) in map(&raw["quality"])? {
        if k != "quality-unknown" {
            rules["levels"][k] = p["level"].clone();
        }
    }
    use crate::quality::modules::{PRODUCTIVITY, SPEED};
    for k in PRODUCTIVITY.into_iter().chain(SPEED) {
        rules["modules"][k] = raw["module"][k]["effect"].clone();
    }
    for (name, prefix) in [
        ("turbo", "turbo-"),
        ("express", "express-"),
        ("fast", "fast-"),
        ("basic", ""),
    ] {
        if let Some(b) = raw["transport-belt"].get(format!("{prefix}transport-belt")) {
            rules["belts"][name] = json!({
                "speed":b["speed"],
                "reach":raw["underground-belt"][format!("{prefix}underground-belt")]["max_distance"]
            });
        }
    }
    Ok(())
}

pub(super) fn rules(raw: &Value, game: &str, version: &str) -> Result<Value> {
    let mut fuels = Fuels::new();
    let mut heat = json!({});
    let mut stacks = json!({});
    let mut spoil = json!({});
    for group in map(raw)?.values() {
        for (name, x) in map(group)? {
            if let Some(v) = x.get("fuel_value") {
                for category in rows(&x["fuel_categories"])? {
                    fuels
                        .entry(text(category)?)
                        .or_default()
                        .push((name, energy(v)?));
                }
            }
            if let Some(v) = x.get("heating_energy") {
                heat[name] = json!(energy(v)?);
            }
            if x["stack_size"].as_u64().is_some_and(|n| n > 0) {
                stacks[name] = x["stack_size"].clone();
            }
            if x["spoil_ticks"].as_u64().is_some_and(|n| n > 0) {
                spoil[name] = x["spoil_ticks"].clone();
            }
        }
    }
    let heating = map(&raw["planet"])?
        .iter()
        .filter_map(|(k, v)| (v["entities_require_heating"] == true).then_some(k))
        .collect::<Vec<_>>();
    let mut rules = json!({"game":game,"version":version,"surfaces":surfaces(raw)?,
        "heating":heating,"heat_watts":heat,"entity_conditions":{},"fluids":{},
        "stack_sizes":stacks,"spoil_ticks":spoil,"machines":{},"bonus":{}});
    for kind in [
        "roboport",
        "lightning-attractor",
        "beacon",
        "inserter",
        "electric-pole",
        "transport-belt",
        "splitter",
        "underground-belt",
        "pipe",
        "pipe-to-ground",
        "pump",
        "storage-tank",
    ] {
        if let Some(group) = raw[kind].as_object() {
            for (k, v) in group {
                if !rows(&v["surface_conditions"])?.is_empty() {
                    rules["entity_conditions"][k] = v["surface_conditions"].clone();
                }
            }
        }
    }
    for (k, f) in map(&raw["fluid"])? {
        if f["parameter"] != true && k != "fluid-unknown" {
            rules["fluids"][k] = f["default_temperature"].clone();
        }
    }
    for kind in ["assembling-machine", "furnace"] {
        for (k, m) in map(&raw[kind])? {
            let src = &m["energy_source"];
            let smelter = kind == "furnace"
                && rows(&m["crafting_categories"])?
                    .iter()
                    .any(|c| c == "smelting");
            if smelter && src["type"] == "burner" {
                let mut allowed = BTreeMap::new();
                for category in rows(&src["fuel_categories"])? {
                    let group = fuels
                        .get(text(category)?)
                        .ok_or_else(|| format!("未知燃料分类 {category}"))?;
                    allowed.extend(group.iter().copied());
                }
                let options = json!(allowed);
                if let Some(old) = rules.get("furnace_fuels") {
                    if old != &options {
                        return Err(format!("熔炉 {k} 燃料分类不一致"));
                    }
                } else {
                    rules["furnace_fuels"] = options;
                }
            }
            if smelter
                || src["type"] == "electric"
                || matches!(src["burner_usage"].as_str(), Some("nutrients" | "food"))
            {
                rules["machines"][k] = machine(m, &fuels, smelter)?;
            }
        }
    }
    for (k, t) in map(&raw["technology"])? {
        for e in rows(&t["effects"])? {
            if e["type"] == "change-recipe-productivity" {
                rules["bonus"][text(&e["recipe"])?] =
                    json!([k.strip_suffix("-productivity").unwrap_or(k), e["change"]]);
            }
        }
    }
    if game == "space-age" {
        expansion(raw, &fuels, &mut rules)?;
    }
    devices(raw, &mut rules)?;
    let ingredients = map(&raw["recipe"])?;
    let mut names = ingredients.keys().collect::<Vec<_>>();
    names.sort_unstable();
    for k in names {
        rules["recipes"][k] = recipe(&ingredients[k]).map_err(|e| format!("{k} · {e}"))?;
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_and_heat_use_si_units() {
        for (s, n) in [
            ("250kJ", 250_000),
            ("1.21GJ", 1_210_000_000),
            ("3MW", 3_000_000),
            ("7W", 7),
        ] {
            assert_eq!(energy(&json!(s)).unwrap(), n);
        }
        for s in ["12", "2.3.4W", "9PJ", "8MJ/s", "10 kW"] {
            assert!(energy(&json!(s)).is_err());
        }
    }

    #[test]
    fn smelting_keeps_the_chemical_choices_and_automatic_recipe() -> Result<()> {
        let proto = json!({
            "name":"stone-furnace", "collision_box":[[-0.7,-0.7],[0.7,0.7]],
            "crafting_categories":["smelting"],"crafting_speed":1,
            "energy_source":{"type":"burner","fuel_categories":["chemical"]},
            "energy_usage":"90kW","effect_receiver":{"uses_beacon_effects":false}
        });
        let fuels = BTreeMap::from([("chemical", vec![("wood", 2_000_000), ("coal", 4_000_000)])]);
        let furnace = machine(&proto, &fuels, true)?;
        assert_eq!(furnace["automatic"], true);
        assert_eq!(furnace["size"], 2);
        assert_eq!(furnace["slots"], 0);
        assert_eq!(furnace["beacons"], false);
        assert_eq!(furnace["burner"]["item"], "coal");
        assert_eq!(furnace["burner"]["watts"], 90000);
        assert!(furnace.get("planning_only").is_none());
        Ok(())
    }

    #[test]
    fn recipe_preserves_both_sides_of_a_catalyst_and_random_output() {
        let mut r = json!({"name":"example","ingredients":[{"name":"seed","amount":4,"ignored_by_stats":2}],
            "results":[{"name":"seed","amount":8,"ignored_by_productivity":4,"independent_probability":0.4}]});
        let v = recipe(&r).unwrap();
        assert_eq!(v["input_ignored_by_stats"]["seed"], 2);
        assert_eq!(v["ignored_by_productivity"]["seed"], 4);
        assert_eq!(v["independent_probability"]["seed"], 0.4);
        assert_eq!(v["categories"], json!(["crafting"]));

        r["results"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"seed","amount":1}));
        assert!(recipe(&r).is_err());
    }
}

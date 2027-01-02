//! Read one physical blueprint without assuming dense entity numbers.
use crate::{board::*, catalog::data, plan::Answer, report};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn stock_orientation(raw:&Value)->Answer<u8>{
    let turns=raw["orientation"].as_f64().unwrap_or_default()*4.;
    if !(0.0..4.).contains(&turns)||turns.fract()!=0. {
        return Err("货车需要水平或竖直的直线轨道".into());
    }
    Ok(turns as u8)
}

pub(crate) fn read_board(doc: &Value, site: Option<&str>) -> Answer<Board> {
    let mut b = Board::default();
    let mut numbers = BTreeMap::new();
    let entries = doc["entities"]
        .as_array()
        .filter(|e| !e.is_empty())
        .ok_or("蓝图中没有设备")?;
    let mut underlays=std::collections::BTreeSet::new();
    for car in entries.iter().filter(|r|r["name"]=="cargo-wagon") {
        let axis=stock_orientation(car)?;
        let pos=&car["position"];
        if let (Some(x),Some(y))=(pos["x"].as_f64(),pos["y"].as_f64()) {
            let center=P(x as i32,y as i32);
            for side in [-1,1] {underlays.insert((center.step(axis,side),axis%2));}
        }
    }
    for raw in entries {
        let number = raw["entity_number"]
            .as_u64()
            .filter(|&n| n > 0)
            .ok_or("设备编号缺失")?;
        if numbers.insert(number, b.entities.len() + 1).is_some() {
            return Err(format!("重复的设备编号 {number}"));
        }
        let name = raw["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("缺少设备名称")?;
        if let Some(site) = site {
            if !data().allowed(name, site) {
                return Err(format!("{site} 无法放置 {name}"));
            }
            if name == "heat-interface" {
                return Err("检测到调试热源".into());
            }
        }
        let direction = if name=="cargo-wagon" {stock_orientation(raw)?} else {match raw.get("direction") {
            Some(d) => {
                d.as_u64()
                    .filter(|n| n % 4 == 0 && *n < 16)
                    .ok_or("设备朝向无效")? as u8
                    / 4
            }
            None => N,
        }};
        let p = &raw["position"];
        let x = p["x"].as_f64().ok_or("缺少横坐标")?;
        let y = p["y"].as_f64().ok_or("缺少纵坐标")?;
        if x.abs() > 1e6 || y.abs() > 1e6 {
            return Err("蓝图坐标超出范围".into());
        }
        let pos = P(x.floor() as i32, y.floor() as i32);
        let size = if name=="straight-rail" && underlays.remove(&(pos,direction%2)) {
            // The stationary wagon owns the complete solid footprint.
            P(0,0)
        } else {dimensions(name, direction)};
        let mut e = Entity {
            pos,
            size,
            d: direction,
            name: name.into(),
            attrs: raw.clone(),
            recipe: raw["recipe"].as_str().unwrap_or_default().into(),
            cargo: vec![],
            recovery: None,
        };
        if e.storage_silo() {e.recipe.clear();}
        if e.center() != (x, y) {
            return Err(format!("设备网格错位 {name} {pos:?}"));
        }
        b.insert(e)?;
    }
    if site.is_some() && !underlays.is_empty(){return Err("静止货车的直轨不完整".into());}
    if site.is_some() && crate::contacts::warehouse::rail_phase(&b)?!=P::default() {
        return Err("直轨落点与货车位置不在同一建造网格".into());
    }
    if let Some(wires) = doc.get("wires") {
        let lines: Vec<[u64; 4]> =
            serde_json::from_value(wires.clone()).map_err(|e| format!("电路连线不可读 · {e}"))?;
        for [a, k, z, j] in lines {
            let index = |n| numbers.get(&n).copied().ok_or("电路连线指向不存在的设备");
            let connector = |n| usize::try_from(n).map_err(|_| "端口编号超出范围");
            b.wires
                .push([index(a)?, connector(k)?, index(z)?, connector(j)?]);
        }
    }
    Ok(b)
}

pub(crate) fn check_edges(b: &Board) -> Answer<()> {
    let (lo, hi) = b.bounds();
    let border = crate::heat::perimeter::connected(b);
    let nodes=b.entities.iter().any(|e|e.attrs["tags"]["factorithm_node"].is_string());
    let left=!nodes || b.entities.iter().any(|e|e.external()&&!is_output(e));
    let right=!nodes || b.entities.iter().any(is_output);
    for (&p, &i) in &b.occ {
        let e = &b.entities[i];
        if (left && p.0 == lo.0) || (right && p.0 == hi.0 - 1) {
            if !(border && matches!(e.name.as_str(), HEAT | TOWER)) && (!e.external() || is_output(e) != (p.0 == hi.0 - 1)) {
                return Err(format!("接口列被占用 {p:?}"));
            }
        } else if e.external() {
            return Err(format!("输入输出端口偏离边界 {p:?}"));
        }
        if e.name == LOAD {
            if e.attrs
                .get("belt_stack_size_override")
                .is_some_and(|v| !matches!(v.as_u64(), Some(1..=4)))
            {
                return Err(format!("接口堆叠高度无效 {p:?}"));
            }
            if e.d!=E {
                return Err(format!("接口朝向错误 {p:?}"));
            }
            if is_output(e) {
                if !b.get(p.step(W, 1)).is_some_and(|q| {
                    q.d == E
                        && BeltTier::by_name(&q.name).is_some_and(|tier| {
                            q.name == tier.ground || q.attrs["type"] == "output"
                        })
                }) {
                    return Err(format!("出口缺少直行测量带 {p:?}"));
                }
            } else {
                let filters = &e.attrs["filters"];
                filters[0]["name"].as_str().ok_or("入口缺少物品过滤器")?;
            }
        }
    }
    Ok(())
}

pub(crate) fn is_output(e: &Entity) -> bool {
    (e.name == LOAD && e.attrs["type"] == "input")
        || (e.name == FLUID && e.attrs["infinity_settings"]["mode"] == "at-most")
}

pub(crate) fn annotate(b: &mut Board) {
    for e in &mut b.entities {
        if !e.external() {
            continue;
        }
        let k = if e.name == FLUID {
            &e.attrs["infinity_settings"]["name"]
        } else {
            &e.attrs["filters"][0]["name"]
        };
        let key = k.as_str().unwrap_or_default().to_owned();
        if !key.is_empty() {
            e.cargo.push(key.clone());
        }
        b.ports.push((e.pos, key, is_output(e)));
    }
    annotate_tunnels(b);
}

pub(crate) fn annotate_tunnels(b: &mut Board) {
    b.tunnels.clear();
    for e in &b.entities {
        let pipe = e.name == "pipe-to-ground";
        let (layer, range) = if pipe {
            (3, data().pipe_reach)
        } else {
            let Some(tier) = BeltTier::by_name(&e.name).filter(|t| e.name == t.underground) else {
                continue;
            };
            (tier.layer, tier.reach())
        };
        if !pipe && e.attrs["type"] != "input" {
            continue;
        }
        let d = if pipe { (e.d + 2) % 4 } else { e.d };
        if pipe && d >= 2 {
            continue;
        }
        for n in 1..=range {
            let p = e.pos.step(d, n);
            let Some(q) = b.get(p).filter(|a| a.name == e.name && a.d % 2 == d % 2) else {
                continue;
            };
            if q.d == d && (pipe || q.attrs["type"] == "output") {
                b.tunnels.push(Tunnel {
                    a: e.pos,
                    b: p,
                    d,
                    layer,
                });
                break;
            }
            // A nearer collinear pipe mouth blocks the bore even when it
            // faces away. A perpendicular mouth belongs to the other axis.
            if pipe || q.d == d {
                break;
            }
        }
    }
}

pub(crate) fn preview_board(bp: &Value) -> Answer<Board> {
    let b = read_board(bp, None)?;
    if !b.entities.iter().any(|e| !e.external() && e.name != POWER) {
        return Err("蓝图中缺少厂内设备".into());
    }
    let (lo, hi) = b.bounds();
    let w = hi.0 - lo.0;
    let h = hi.1 - lo.1;
    if w > 16384 || h > 16384 || i64::from(w) * i64::from(h) > 8_000_000 {
        return Err("蓝图外框超过预览范围".into());
    }
    Ok(b)
}

/// Regularity can be computed from a subset of entities even when the
/// entire blueprint cannot be represented on the production grid.
#[cfg(not(target_arch = "wasm32"))]
pub fn inspect_geometry(blueprint: &Value) -> Answer<Value> {
    let mut geometry = crate::regularity::measure(blueprint)?;
    match preview_board(blueprint) {
        Ok(mut b) => {
            annotate(&mut b);
            geometry["belt_spans"] = report::density::belt_spans(&b);
            let metrics = report::metrics(&b);
            report::pattern::annotate(&b, &mut geometry);
            let (lo, hi) = b.body_bounds().unwrap_or_else(|| b.bounds());
            geometry["edge_recess_rows"] = json!(report::proximity::edge_rows(&b, lo, hi));
            for k in [
                "width",
                "height",
                "depth",
                "belt_tiles",
                "pipe_tiles",
                "surface_belts",
                "surface_belt_tiles",
                "surface_pipe_tiles",
                "input_breaks",
                "input_gaps",
                "input_gather_length",
                "empty_tiles",
                "open_area",
                "receiver_gap_tiles",
                "open_area_2",
                "open_area_3",
                "pipe_entities",
                "direct",
                "arms",
                "splitters",
                "beacon_supported",
                "beacon_stagger",
                "beacon_joins",
                "beacon_periodic_sites",
                "beacons_in_rows",
                "beacon_disorder",
                "beacon_disorder_area",
                "production_gap",
                "edge_recess_tiles",
                "edge_recess_by_side",
                "detached_site_tiles",
                "row_mismatch_tiles",
                "row_detail_tiles",
                "cohesion_cost",
                "ups",
                "ups_entities",
                "belt_hand_contacts",
                "largest_equipment_gap",
                "equipment_gaps",
                "beacon_order",
                "pattern_score",
                "repeat_score",
                "repeat_pitch",
                "repeat_layers",
                "repeat_loss",
                "mirror_axis",
                "mirror_score",
                "mirror_layers",
                "mirror_loss",
                "axis_coverage",
                "pattern_opportunity",
                "pattern_loss",
                "remote_tiles",
                "remote_depth",
                "largest_remote_area",
                "remote_rectangle",
                "process_span",
                "mean_process_gap",
                "max_process_gap",
                "distant_processes",
                "balanced_terms",
                "logistics_tiles",
                "cost_index",
                "mirrored_arms",
                "adjacent_arms",
                "arm_symmetry",
                "pattern_coverage",
                "pattern_alignment",
                "pattern_detail",
                "interface_width",
                "area",
                "machines",
                "machine_tiles",
                "machine_occupancy",
                "non_routing_tiles",
                "non_routing_occupancy",
                "manhattan_hull",
                "routing_tiles",
            ] {
                geometry[k] = metrics[k].clone();
            }
        }
        Err(reason) => geometry["footprint_error"] = json!(reason),
    }
    Ok(geometry)
}

pub(crate) fn inspect(text: &str) -> Answer<Value> {
    let raw = crate::exchange::decode(text)?;
    let bp = raw.get("blueprint").ok_or("请选择一个单独的蓝图")?;
    let mut b = preview_board(bp)?;
    annotate(&mut b);
    // Imported blueprints carry recipe identifiers but no material flow plan.
    let mut recipes = BTreeMap::new();
    for entity in &b.entities {
        if let Some(recipe) = data().recipes.get(&entity.recipe) {
            recipes.entry(&entity.recipe).or_insert_with(|| {
                let names = |rows: &[(String, f64)]| {
                    rows.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>()
                };
                json!({"inputs":names(&recipe.inputs), "outputs":names(&recipe.outputs)})
            });
        }
    }
    Ok(
        json!({"blueprint":text.trim(),"label":bp["label"],"source":"import","verified":false,
              "recipe_materials":recipes,"metrics":report::metrics(&b),"ports":report::ports(&b),"layout":report::preview(&b)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pipe_pairs_use_the_first_collinear_mouth_within_ten_tiles() -> Answer<()> {
        for d in [E, N, W, S] {
            let at = |n| P(0, 0).step(d, n);
            for (middle, distance, expected) in [
                (d, 10, Some((0, 3))),
                (d ^ 2, 10, Some((3, 10))),
                (d ^ 1, 10, Some((0, 10))),
                (d ^ 1, 11, None),
            ] {
                let mut b = Board::default();
                for (n, face) in [(0, d ^ 2), (3, middle), (distance, d)] {
                    b.add("pipe-to-ground", at(n), face, json!({}))?;
                }
                annotate(&mut b);
                let ranges = b
                    .tunnels
                    .iter()
                    .map(|t| {
                        let a = t.a.distance(at(0));
                        let z = t.b.distance(at(0));
                        (a.min(z), a.max(z))
                    })
                    .collect::<Vec<_>>();
                assert_eq!(ranges.as_slice(), expected.as_slice());
            }
        }
        Ok(())
    }

    #[test]
    fn count_only_matched_underground_pairs() {
        let mut b = Board::default();
        b.underground(P(0, 0), P(9, 0), E, 7).unwrap();
        b.add(
            "express-underground-belt",
            P(-1, 0),
            E,
            json!({"type":"input"}),
        )
        .unwrap();
        b.add(
            "turbo-underground-belt",
            P(4, 2),
            S,
            json!({"type":"output"}),
        )
        .unwrap();
        b.tunnels.clear();
        annotate(&mut b);
        let m = report::metrics(&b);
        assert_eq!(m["underground_pairs"], 1);
        assert_eq!(m["underground_ends"], 4);
    }
    #[test]
    fn imported_recipes_keep_material_ids_for_trace_and_display() {
        let entities = json!([{"entity_number":1,"name":"foundry","recipe":"casting-steel","position":{"x":2.5,"y":2.5}}]);
        let text = crate::exchange::encode(&json!({"blueprint":{"entities":entities}}));
        let doc = inspect(&text).unwrap();
        let flow = &doc["recipe_materials"]["casting-steel"];
        assert_eq!(flow["outputs"], json!(["steel-plate"]));
        assert_eq!(flow["inputs"], json!(["molten-iron"]));
    }

    #[test]
    fn references_use_local_wire_indices() {
        let bp = json!({"entities":[{"entity_number":99,"name":"substation","position":{"x":3,"y":1}},{"entity_number":4,"name":"substation","position":{"x":3,"y":5}}],"wires":[[4,5,99,5]]});
        let b = read_board(&bp, None).unwrap();
        assert_eq!(b.wires, [[2, 5, 1, 5]]);
        let mut bad = bp;
        bad["wires"][0][0] = json!(0);
        assert!(read_board(&bad, None).is_err());
    }
    #[test]
    fn archive_geometry_excludes_border_utilities() {
        let v = inspect(include_str!("../docs/figures/compact.txt")).unwrap();
        let m = &v["metrics"];
        assert_eq!(m["beacons"], 411);
        assert_eq!(m["input_belts"], 12);
        assert_eq!(v["ports"].as_array().unwrap().len(), 22);
        assert_eq!(v["source"], "import");
        assert_eq!(v["verified"], false);
        assert_eq!(v["layout"]["links"].as_array().unwrap().len(), 767);
    }
}

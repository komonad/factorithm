//! Bind internal device groups to blueprint entities and audit the delivered service.
use super::{integer, num, rows, text, Result, Window};
use crate::board::{Board, Entity, P, POWER};
use crate::plan::nodes as rules;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn member<'a>(layout: &'a Value, e: &Entity) -> Option<&'a Value> {
    let id = e.attrs["tags"]["factorithm_node"].as_str()?;
    layout["nodes"].as_array()?.iter().find(|n| n["id"] == id)
}

pub(super) fn bind(layout: &Value, b: &Board) -> Result<Option<Map<String, Value>>> {
    let Some(nodes) = layout.get("nodes") else {
        if b.entities
            .iter()
            .any(|e| e.attrs["tags"]["factorithm_node"].is_string())
        {
            return Err("蓝图含图内设备，缺少供需计划".into());
        }
        return Ok(None);
    };
    rules::check_shores(b)?;
    rules::heat_network(b)?;
    let expected = layout["inputs_s"]
        .as_object()
        .ok_or("缺少外部供料计划")?
        .keys()
        .map(String::as_str)
        .collect();
    if rules::inlet_materials(b) != expected {
        return Err("实际输入口与图内供需计划不符".into());
    }
    let mut groups = BTreeMap::new();
    let mut wet = BTreeSet::new();
    let mut places = Vec::new();
    let mut left = f64::INFINITY;
    let mut top = f64::INFINITY;
    let mut seed = 0;
    let mut input = false;
    let mut output = false;
    for n in rows(nodes)? {
        let id = text(&n["id"])?;
        if groups.insert(id, 0u64).is_some()
            || integer(&n["count"])? == 0
            || num(&n["rate_s"])? <= 0.
        {
            return Err(format!("图内设备组无效 {id}"));
        }
    }
    if groups.is_empty() {
        return Err("图内设备列表为空".into());
    }
    for e in &b.entities {
        let (x, y) = e.center();
        if !matches!(e.name.as_str(), "offshore-pump" | "pumpjack") {
            left = left.min(x);
            top = top.min(y);
        }
        if e.external() {
            if crate::import::is_output(e) {
                output = true
            } else {
                input = true
            }
        }
        if e.name == POWER {
            return Err("图内设备测量禁止内置测试电源".into());
        }
        let Some(id) = e.attrs["tags"]["factorithm_node"].as_str() else {
            continue;
        };
        let n = member(layout, e).ok_or_else(|| format!("未知图内设备组 {id}"))?;
        let d = rules::data().devices.get(&e.name).ok_or("设备原型不存在")?;
        if e.name != n["entity"] {
            return Err(format!("{id} 蓝图设备与计划不符"));
        }
        *groups.get_mut(id).unwrap() += 1;
        if n["details"]["tile"].is_string() {
            if e.name == "offshore-pump" {
                for &[mut dx, mut dy] in &d.shore_tiles {
                    for _ in 0..e.d {
                        (dx, dy) = (-dy, dx)
                    }
                    wet.insert(e.pos + P(dx, dy));
                }
            } else {
                let q = e.stroke().ok_or("投放设备缺少机械臂")?.drop.tile;
                if b.get(q).is_some() {
                    return Err("岩浆投放格被占用".into());
                }
                wet.insert(q);
            }
        }
        let mut fuel = None;
        for item in e.attrs["items"].as_array().into_iter().flatten() {
            let name = text(&item["id"]["name"])?;
            for slot in rows(&item["items"]["in_inventory"])? {
                let index = integer(&slot["inventory"])?;
                if index == 1 && d.burner && n["inputs_s"].get(name).is_some() {
                    let count = integer(&slot["count"])?;
                    if count > crate::catalog::data().stack(name) as u64 || fuel.is_some() {
                        return Err("无效的启动燃料".into());
                    }
                    seed += count;
                    fuel = Some(json!({"item":name,"count":count}));
                } else if Some(index as i32) != d.module_inventory {
                    return Err(format!("{} 插槽编号错误", e.name));
                }
            }
        }
        places.push(
            json!({"id":id,"name":e.name,"quality":n["quality"],"x":x,"y":y,"direction":4*e.d,
            "kind":d.kind,"fuel":fuel,"electrical":e.electrical()}),
        );
    }
    for n in rows(nodes)? {
        if groups[text(&n["id"])?] != n["count"] {
            return Err(format!("图内设备数量不符 {}", n["entity"]));
        }
    }
    let fields = rules::fields::allocate(b, |e| member(layout, e)?["details"]["deposit"].as_str())?;
    let mut mines = BTreeSet::new();
    for t in rows(&layout["terrain"])? {
        let p = P(num(&t["x"])? as i32, num(&t["y"])? as i32);
        if t["tile"].is_string() {
            let site = text(&layout["surface"])?;
            let mask = rules::data()
                .shore
                .get(site)
                .map_or(0, |s| s.blocked_layers());
            if b.tunnels
                .iter()
                .any(|s| mask & (1 << s.layer) != 0 && s.inside().any(|q| q == p))
            {
                return Err(format!("地下线路被地形阻断 {p:?}"));
            }
            if !wet.remove(&p)
                || rules::data()
                    .shore
                    .get(site)
                    .is_none_or(|s| t["tile"] != s.tile)
            {
                return Err(format!("不匹配的液面地块 {p:?}"));
            }
        } else {
            let e = b.get(p).ok_or("矿点偏离矿机")?;
            let n = member(layout, e).ok_or("未识别矿机")?;
            if fields.deposits.get(&e.pos) != Some(&p)
                || !t["deposit"].is_string()
                || t["deposit"] != n["details"]["deposit"]
                || t["amount"] != n["details"]["resource_amount"]
                || !mines.insert(p)
            {
                return Err("矿点原型或储量与计划不符".into());
            }
        }
    }
    if !wet.is_empty()
        || mines.len()
            != places
                .iter()
                .filter(|e| e["kind"] == "mining-drill")
                .count()
    {
        return Err("蓝图所需的地形条件不完整".into());
    }
    if b.generates_power() != layout["power"].is_object() {
        return Err("发电设施与净功率记录不符".into());
    }
    let products = layout["processes"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|p| p["outputs"].as_object().into_iter().flat_map(|a| a.keys()))
        .filter(|k| layout["inputs_s"].get(*k).is_none())
        .collect::<BTreeSet<_>>();
    let isolated_surplus = rows(nodes)?
        .iter()
        .filter(|n| n["details"]["overflow"] == true)
        .filter_map(|n| n["inputs_s"].as_object()?.keys().next())
        .filter(|k| {
            layout["outputs_s"].get(*k).is_none()
                && products.contains(k)
                && rows(nodes).is_ok_and(|ns| {
                    ns.iter()
                        .filter(|n| n["inputs_s"].get(*k).is_some())
                        .count()
                        == 1
                })
        })
        .collect::<BTreeSet<_>>();
    let mut fields = json!({"local_products":products,"surplus_only":isolated_surplus,"nodes":nodes,"terrain":layout["terrain"],"foundation":{"x":left,"y":top},
        "equipment_sites":places,"ignition_items":seed,"grid":layout["power"],"native":true,
        "inlet_edge":input,"outlet_edge":output,
        "mining_effect":rules::data().mining_productivity,"lab_effect":rules::data().research_productivity,
        "lab_speed":rules::data().research_speed});
    Ok(fields.as_object_mut().map(std::mem::take))
}

pub(super) fn window(spec: &Value) -> u64 {
    let day = spec["grid"]["cycle_s"].as_f64().unwrap_or_default();
    let mut seconds = day.ceil() as u64;
    for n in spec["nodes"].as_array().into_iter().flatten() {
        if n["entity"] == "rocket-silo" {
            let rate = n["rate_s"].as_f64().unwrap_or(1.);
            if n["details"]["cargo"]
                .as_object()
                .is_some_and(|v| !v.is_empty())
            {
                seconds =
                    seconds.max((3. * n["count"].as_f64().unwrap_or(1.) / rate).ceil() as u64);
            }
            seconds = seconds.max((3. / rate).ceil() as u64);
        }
    }
    seconds
}

pub(super) fn startup(spec: &Value) -> u64 {
    let mut seconds = 0;
    for n in spec["nodes"].as_array().into_iter().flatten() {
        if n["entity"] == "nuclear-reactor" || n["entity"] == "heating-tower" {
            seconds = seconds.max(650)
        }
        if n["entity"] == "rocket-silo" {
            seconds = seconds.max(
                (1.5 * n["count"].as_f64().unwrap_or(1.) / n["rate_s"].as_f64().unwrap_or(1.))
                    .ceil() as u64,
            )
        }
    }
    seconds
}

pub(super) fn instrument(script: String) -> String {
    let supply = r#"c.counts["ee-infinity-accumulator-primary-output"]~=1"#;
    let mut script=super::supply::apply(script,[
        ("local function commission(i,spec)",format!("{}\n{}\n{}\n{}\nlocal function commission(i,spec)",
            include_str!("lua/terrain.lua"),include_str!("lua/grid_load.lua"),include_str!("lua/orbit.lua"),include_str!("lua/nodes.lua"))),
        ("  local ghosts=surface.find_entities_filtered{type=\"entity-ghost\",area=area}",
            "  prepare_sites(surface,bp,spec,position,area)\n  local ghosts=surface.find_entities_filtered{type=\"entity-ghost\",area=area}".into()),
        ("c.modules=c.modules+(pos.count or 1)",r#"if spec.nodes and pos.inventory==defines.inventory.fuel and target.type~="beacon" then
            c.primed=(c.primed or 0)+(pos.count or 1)
          else c.modules=c.modules+(pos.count or 1) end"#.into()),
        ("if q~=expected then fail(c,\"quality \"",r#"if spec.nodes then
        for _,p in ipairs(spec.equipment_sites) do
          if e.name==p.name and e.position.x==p.x+c.dx and e.position.y==p.y+c.dy then expected=p.quality break end
        end
      end
      if q~=expected then fail(c,"quality ""#.into()),
        (supply,format!("not spec.nodes and {supply}")),
        ("  assert(#c.sinks==#spec.sinks", "  start_nodes(c)\n  assert(#c.sinks==#spec.sinks".into()),
        ("      if #t.producers==0 then",r#"      if spec.sinks[k].device then
        t.device_flow=0
        t.e.disabled_by_script=true
        if not t.demand then
          local drain=t.e
          drain.set_infinity_pipe_filter(nil)
        end
      elseif #t.producers==0 then"#.into()),
        ("local function count_fluid(c,t,elapsed)", "local function count_fluid(c,t,elapsed)\n  if t.device_flow then return metered_fluid(t,elapsed) end".into()),
        ("    if is_machine(e) or e.type==\"beacon\" then\n      local inv=",r#"    if is_machine(e) or e.type=="beacon" or e.type=="mining-drill" or e.type=="lab" or e.type=="rocket-silo" then
      local inv="#.into()),
        ("      if is_machine(e) or e.type==\"beacon\" or e.type==\"inserter\" or e.type==\"pump\" or",
            r#"      if is_machine(e) or e.type=="beacon" or e.type=="inserter" or e.type=="pump" or
          e.type=="mining-drill" or e.type=="lab" or e.type=="rocket-silo" or"#.into()),
        ("  if installed~=c.modules then", "  device_network(c,network)\n  if installed~=c.modules then".into()),
        ("    if not a or not b then idle=idle+1 end",
            "    if not a or (not b and not (c.disposal and c.disposal[e.unit_number])) then idle=idle+1 end".into()),
        ("    local limits=reference and reference.hand_limits","    configure_nodes(reference)\n    local limits=reference and reference.hand_limits".into()),
        ("    measure(c,event.tick)",r#"    tick_nodes(c,event.tick)
    for _,t in ipairs(c.sinks) do
      if t.device_flow and not t.demand and not (cfg.stall and event.tick>cfg.stall[1]*60 and event.tick<=cfg.stall[2]*60) then
        local removed=t.e.remove_fluid(1,1e8)
        if removed and removed.name~=t.name then fail(c,"fluid at device outlet") end
        t.device_flow=t.device_flow+(removed and removed.amount or 0)
      end
    end
    measure(c,event.tick)"#.into()),
        ("construction=reach,errors=c.errors","construction=reach,device_observations=c.observation,errors=c.errors".into()),
    ]);
    if script.contains("d.withdrawn=d.withdrawn+k") {
        script=super::supply::apply(script,[("d.withdrawn=d.withdrawn+k",
            "d.withdrawn=d.withdrawn+k\n    if t.device_flow then t.device_flow=t.device_flow+k end".into())]);
    }
    script
}

pub(super) fn review(
    spec: &Value,
    case: &mut Value,
    w: Window,
    faults: &mut Vec<Value>,
) -> Result<()> {
    if !spec["nodes"].is_array() {
        return Ok(());
    }
    let obs = &case["device_observations"];
    if obs["initial_fuel"] != spec["ignition_items"] {
        faults.push(json!("启动燃料与蓝图不符"));
    }
    let actual = rows(&obs["devices"])?;
    let sites = rows(&spec["equipment_sites"])?;
    if actual.len() != sites.len() {
        return Err("图内设备测点数量不符".into());
    }
    let ticks = w.seconds * 60;
    let seconds = w.seconds as f64;
    let mut delivered = BTreeMap::<String, f64>::new();
    let mut measured = Vec::new();
    for (m, p) in actual.iter().zip(sites) {
        if m["name"] != p["name"]
            || m["id"] != p["id"]
            || m["quality"] != p["quality"]
            || !super::near(num(&m["position"]["x"])?, num(&p["x"])?)
            || !super::near(num(&m["position"]["y"])?, num(&p["y"])?)
            || integer(&m["ticks"])? != ticks
            || super::sum_counts(m["states"].as_object().ok_or("缺少设备状态")?.values())? != ticks
        {
            return Err("图内设备身份或状态采样不符".into());
        }
        let id = text(&m["id"])?;
        if let Some(k) = m["outlet"].as_str() {
            if !rows(&spec["nodes"])?
                .iter()
                .any(|n| n["id"] == id && n["outputs_s"].get(k).is_some())
            {
                return Err(format!("图内设备未声明流体 {k}"));
            }
        }
        if m["launches"].is_number() || m["dropped"].is_number() {
            let q = m.get("launches").unwrap_or(&m["dropped"]);
            *delivered.entry(id.into()).or_default() += integer(q)? as f64;
        }
    }
    let mut labs = 0.;
    let mut exports = BTreeMap::<String, f64>::new();
    for n in rows(&spec["nodes"])? {
        if n["role"] != "sink" {
            continue;
        }
        let id = text(&n["id"])?;
        let target = num(&n["rate_s"])?;
        for (item, q) in n["details"]["cargo"].as_object().into_iter().flatten() {
            *exports.entry(item.clone()).or_default() += target * num(q)?;
        }
        if n["unit"] == "research-units/s" {
            if n["details"]["technology"] != obs["research"]["technology"] {
                return Err("实测研究科技与计划不符".into());
            }
            labs += target;
            continue;
        }
        let total = delivered.get(id).copied().ok_or("缺少消费端计数")?;
        if n["details"]["overflow"] == true {
            let item = n["inputs_s"]
                .as_object()
                .and_then(|a| a.keys().next())
                .ok_or("缺少余料品种")?;
            let before = obs["surplus"][item]["start"].as_u64().unwrap_or_default();
            let after = integer(&obs["surplus"][item]["finish"])?;
            let stock_change = after as f64 - before as f64;
            let flow = &case["flows"][item];
            let surplus = num(&flow["produced"])? - num(&flow["used"])?;
            if spec["surplus_only"]
                .as_array()
                .is_some_and(|v| v.iter().any(|k| k == item))
                && (surplus - total - stock_change).abs() > 1e-6
            {
                faults.push(json!(format!(
                    "{item} 余料收支不符 · 净产 {surplus}，销毁 {total}，库存变化 {stock_change}"
                )));
            }
            if total == 0. && surplus > 0. {
                faults.push(json!(format!("{id} 未处理 {item} 余料")))
            }
            measured.push(
                json!({"id":id,"unit":n["unit"],"rate_s":total/seconds,"design_s":target,
                "total":total,"item":item,"surplus":surplus,"stock_change":stock_change,
                "balance_residual":surplus-total-stock_change}),
            );
            continue;
        }
        let due = (target * seconds + 1e-8).floor();
        if total < due || total == 0. {
            faults.push(json!(format!("{id} 完成 {total}，需求 {due}")))
        }
        measured.push(json!({"id":id,"unit":n["unit"],"rate_s":total/seconds,"target_s":target,"total":total}));
    }
    if !exports.is_empty() {
        let orbit = &obs["orbit"];
        if orbit["planet"] != spec["surface"] {
            return Err("轨道平台未驻留在指定星球".into());
        }
        let intake = &orbit["capacity"];
        let silos = rows(&spec["nodes"])?
            .iter()
            .filter(|n| {
                n["details"]["cargo"]
                    .as_object()
                    .is_some_and(|o| !o.is_empty())
            })
            .filter_map(|n| n["count"].as_u64())
            .sum::<u64>();
        if integer(&intake["silos"])? != silos
            || integer(&intake["observed_ticks"])? != ticks
            || integer(&intake["hatches"])? < 3 * silos
            || integer(&intake["slots"])? == 0
        {
            return Err("轨道接收能力采样不完整".into());
        }
        if integer(&intake["blocked_ticks"])? != 0 || integer(&intake["full_ticks"])? != 0 {
            faults.push(json!("轨道接收平台舱口或库存饱和"));
        }
        if let Some(stall) = orbit.get("stall") {
            let duration = integer(&stall["finish_tick"])?.checked_sub(integer(&stall["start_tick"])?);
            if duration != Some(integer(&stall["disabled_ticks"])?)
                || duration == Some(0) || stall["restart_ticks"].as_u64().is_none_or(|n| n==0) {
                faults.push(json!("轨道请求暂停或恢复记录不完整"));
            }
        }
        for (item, rate) in exports {
            let loaded = integer(&orbit["loaded"][&item])?;
            let received = integer(&orbit["received"][&item])?;
            let minimum = integer(&orbit["requested"][&item]["minimum"])?;
            if minimum == 0 {
                return Err("每次发射的货量须为正数".into());
            }
            let batches = (rate * seconds / minimum as f64 + 1e-8).floor().max(1.) as u64;
            let mut manufactured = None;
            if spec["local_products"]
                .as_array()
                .is_some_and(|v| v.iter().any(|k| k == &item))
            {
                let counts = &case["flows"][&item];
                let net = num(&counts["produced"])? - num(&counts["used"])?;
                let need = (rate * seconds + 1e-8).floor();
                if net + 1e-8 < need {
                    faults.push(json!(format!(
                        "{item} 图内净产量不足 · 新产 {net} 件，目标 {need} 件"
                    )));
                }
                manufactured = Some(net);
            }
            let sum = actual
                .iter()
                .map(|e| e["cargo"][&item].as_u64().unwrap_or_default())
                .sum::<u64>();
            if loaded != sum {
                return Err(format!("{item} 火箭货物计数不符"));
            }
            if received < minimum * batches || loaded < minimum * batches {
                faults.push(json!(format!(
                    "{item} 轨道交付不足 · 装载 {loaded} 件，平台收货 {received} 件，目标 {} 件",
                    minimum * batches
                )));
            }
            let mut service=json!({"id":"orbit","item":item,"unit":"items/s","target_s":rate,"rate_s":received as f64/seconds,"loaded":loaded,"received":received,"net_produced":manufactured,"receiver":intake,"arrivals":orbit["arrivals"]});
            if let Some(stall) = orbit.get("stall") {
                service["stall"]=stall.clone();
            }
            measured.push(service);
        }
    }
    if labs > 0. {
        let total = num(&obs["research"]["units"])?;
        let rate = total / seconds;
        if total <= 0. || total + labs / 60. + 1e-5 < labs * seconds {
            faults.push(json!(format!(
                "研究速度不足 · 实测 {:.4} / 目标 {:.4} 单位/分",
                rate * 60.,
                labs * 60.
            )))
        }
        measured.push(json!({"id":"research","unit":"research-units/s","rate_s":rate,"target_s":labs,"total":total}));
    }
    if let Some(target) = spec["grid"]["target_mw"].as_f64().filter(|v| *v > 0.) {
        let power = &obs["electricity"];
        let actual = num(&power["delivered_j"])? / 1e6 / seconds;
        if !super::near(num(&power["target_mw"])?, target)
            || integer(&power["ticks"])? != ticks
            || num(&power["output_limit"])? != 0.
            || num(&power["minimum_mw"])? > target + 1e-6
            || actual > target + 1e-6
            || num(&power["storage_max_j"])? > num(&spec["grid"]["storage_mj"])? * 1e6 + 1.
        {
            return Err("电力负载或储能记录不符".into());
        }
        let missed = integer(&power["short_ticks"])?;
        if missed != 0 || actual + 1e-6 < target || num(&power["minimum_mw"])? + 1e-6 < target {
            faults.push(json!(format!(
                "净供电不足 · {actual:.6} MW / {target} MW · 缺电 {missed} 刻"
            )))
        }
        measured.push(json!({"id":"electricity","unit":"MW","actual_mw":actual,"target_mw":target,"short_ticks":missed}));
    }
    case["services"] = json!(measured);
    Ok(())
}

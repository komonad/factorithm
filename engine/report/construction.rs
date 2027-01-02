//! A thermal crossing supplies its own physical connection. Other interfaces
//! use surface adapters. Construction omits test supplies and test power.
use super::*;

fn physical_name(e: &Entity, plan: &Plan) -> Option<&'static str> {
    match e.name.as_str() {
        FLUID => Some("pipe"),
        LOAD if e.attrs["type"] == "output" => Some(plan.belts.input.belt().ground),
        LOAD if e.attrs["type"] == "input" => Some(plan.belts.output.belt().ground),
        _ => None,
    }
}

fn prime(doc: &mut Value, b: &Board, plan: &Plan) -> Option<()> {
    if !data().heating.contains(&plan.surface)
        || b.entities.iter().any(|e| e.name == TOWER && !e.attrs["items"].is_null())
    {
        return Some(());
    }
    let mut built = b.clone();
    let crossing = crate::heat::coupling::outline(b).is_some();
    for e in built
        .entities
        .iter_mut()
        .filter(|e| !crossing && e.external())
    {
        e.name = physical_name(e, plan)?.to_owned();
    }
    let heat = crate::heat::finish(&mut built).ok()?;
    let fuel = heat["fuel"].as_str()?;
    let requests = crate::heat::ignition_load(b, fuel).ok()?;
    let entities = doc["blueprint"]["entities"].as_array_mut()?;
    let mut total = 0;
    for (i, n) in requests {
        entities[i]["items"] = crate::heat::self_fueled::requests(fuel, n).ok()?;
        total += n;
    }
    // The ordinary boundary belts and pipes draw heat even when idle.
    for (raw, e) in entities.iter_mut().zip(&built.entities) {
        if e.name == "burner-inserter" && built.get(e.pos.step(e.d, -1)).is_some_and(|t| t.name == TOWER) {
            raw["control_behavior"] = e.attrs["control_behavior"].clone();
        }
    }
    let note = doc["blueprint"]["description"].as_str().unwrap_or_default();
    doc["blueprint"]["description"] =
        json!(format!("供热塔点火备料  [item={fuel}] × {total}，由建造机器人装入燃料槽。\n{note}"));
    Some(())
}

pub(super) fn rolling_stock(doc: &mut Value) {
    let connections=doc["blueprint"]["entities"].as_array().into_iter().flatten()
        .filter(|e|e["name"]=="cargo-wagon")
        .map(|e|json!({"stock":e["entity_number"]})).collect::<Vec<_>>();
    if !connections.is_empty(){doc["blueprint"]["stock_connections"]=json!(connections);}
}

fn adapters(doc: &mut Value, b: &Board, plan: &Plan) -> Option<()> {
    let entities = doc["blueprint"]["entities"].as_array_mut()?;
    if entities.len() != b.entities.len() {
        return None;
    }
    let crossing = crate::heat::coupling::outline(b).is_some();
    let mut indices = vec![0usize; entities.len() + 1];
    let mut count = 0;
    for (i, (raw, e)) in entities.iter_mut().zip(&b.entities).enumerate() {
        if e.name == POWER || crossing && e.external() {
            *raw = Value::Null;
            continue;
        }
        if e.name.ends_with("-valve") {
            return None;
        }
        count += 1;
        indices[i + 1] = count;
        if e.external() {
            let name = physical_name(e, plan)?;
            let position = raw["position"].take();
            *raw = json!({"name":name,"position":position});
            if e.name == LOAD {
                raw["direction"] = json!(4 * e.d);
            }
        }
        raw["entity_number"] = json!(count);
    }
    entities.retain(|e| !e.is_null());
    let mut wires = Vec::new();
    for &[left, a, right, z] in &b.wires {
        let x = *indices.get(left)?;
        let y = *indices.get(right)?;
        if x == 0 || y == 0 {
            if a != 5 || z != 5 {
                return None;
            }
            continue;
        }
        wires.push([x, a, y, z]);
    }
    doc["blueprint"]["wires"] = json!(wires);
    rolling_stock(doc);
    Some(())
}

pub(super) fn encode(mut doc: Value, b: &Board, plan: &Plan) -> Option<String> {
    plan.quality.build(plan.modules, || prime(&mut doc, b, plan))?;
    adapters(&mut doc, b, plan)?;
    let mut lines=vec![if let Some(grid)=&plan.power {
        format!("稳定净供电 {} MW，内用预留 {:.3} MW。",grid.target_mw,grid.internal_mw)
    }else{"接入外部电网，入口与出口按从上到下排列。".to_owned()}];
    if b.entities.iter().any(|e|e.storage_silo()) {
        lines.push("分拣井使用优质火箭部件配方，普通物品存入货舱。".to_owned());
    }
    for node in &plan.nodes{
        if let Some(resource)=node.details["deposit"].as_str(){
            lines.push(format!("{} × {}  置于 {} 矿床。",label(&node.entity),node.count,label(resource)));
        }else if let Some(tile)=node.details["tile"].as_str(){
            lines.push(format!("{} × {}  取液或投放位置需为 [tile={tile}]。",label(&node.entity),node.count));
        }else if let Some(tech)=node.details["technology"].as_str(){
            lines.push(format!("[technology={tech}]  {:.3} 研究单位/分。",node.rate_s*60.));
        }else if node.entity=="rocket-silo"{
            if let Some(manifest)=node.details["cargo"].as_object().filter(|v|!v.is_empty()){
                let load=manifest.iter().map(|(item,q)|format!("[item={item}] × {q}")).collect::<Vec<_>>().join("、");
                lines.push(format!("在轨道平台设置从 [planet={}] 进口，单次最小请求量 {load}。地面发射井由机械臂装货，关闭自动物流请求。",plan.surface));
            }else{
                lines.push(format!("发射上限 {:.3} 次/分，需外部平台请求或手动发射。",node.rate_s*60.));
            }
        }else if node.role=="storage"{
            lines.push(format!("蓄电器 × {}，白天并网充电。",node.count));
        }
    }
    let mut ignition=std::collections::BTreeMap::new();
    for e in b.entities.iter().filter(|e|e.attrs["tags"]["factorithm_node"].is_string()){
        for item in e.attrs["items"].as_array().into_iter().flatten(){
            if item["items"]["in_inventory"][0]["inventory"]==1{
                let fuel=item["id"]["name"].as_str()?;
                *ignition.entry(fuel).or_insert(0)+=item["items"]["in_inventory"][0]["count"].as_u64()?;
            }
        }
    }
    for (fuel,count) in ignition{
        lines.push(format!("冷启动燃料  [item={fuel}] × {count}，由建造机器人预装。"));
    }
    for (role, title) in [(false, "左侧进料"), (true, "右侧出货")] {
        let mut ports = b
            .ports
            .iter()
            .filter(|(_, _, out)| *out == role)
            .collect::<Vec<_>>();
        ports.sort_by_key(|(p, _, _)| (p.1, p.0));
        let items = ports
            .iter()
            .map(|(p, k, _)| {
                if let Some(e)=b.get(*p).filter(|e|e.name==LOAD && !role){
                    if let Some(right)=e.attrs["filters"][1]["name"].as_str().filter(|&name|name!=k){
                        return format!("（左 [item={k}] · 右 [item={right}]）");
                    }
                }
                let kind = if data().is_fluid(k) { "fluid" } else { "item" };
                format!("[{kind}={k}]")
            })
            .collect::<String>();
        if !items.is_empty() {
            lines.push(format!("{title}  {items}"));
        }
    }
    if data().heating.contains(&plan.surface) {
        lines.push("铺设混凝土，延伸带口和管口时同步接续热管。".into());
    }
    let mut notes=std::collections::BTreeSet::new();
    for (_, (fluid, limit)) in crate::synthesis::overflow::drains(b) {
        if fluid!="molten-copper" {
            notes.insert(format!("[fluid={fluid}] 管道读数超过 {limit} 时启泵。切配方销液设备请勿接入固体原料。"));
        }
    }
    lines.extend(notes);
    if let Some(note) = doc["blueprint"]["description"].as_str() {
        lines.push(note.to_owned());
    }
    doc["blueprint"]["description"] = json!(lines.join("\n"));
    Some(exchange::encode(&doc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_ports_keep_heading_and_wire_indices() -> Answer<()> {
        let job = Job::parse(
            r#"{"per_min":{"iron-gear-wheel":60},"raw":["iron-plate"],"belts":{"input":{"tier":"fast"},"output":{"tier":"basic"}}}"#,
        )?;
        let plan = crate::plan::for_layout(&job)?;
        let mut b = Board::default();
        let a = b.add(POLE, P(3, 4), N, json!({}))?;
        b.port(P(0, 0), "iron-plate", false)?;
        b.add(POWER, P(0, 7), N, json!({}))?;
        let z = b.add(POLE, P(8, 4), N, json!({}))?;
        b.port(P(0, 2), "water", false)?;
        b.port(P(10, 0), "iron-gear-wheel", true)?;
        b.wire(a, z, 5);
        let entities = b
            .entities
            .iter()
            .enumerate()
            .map(|(i, e)| e.serialized(i))
            .collect::<Vec<_>>();
        let mut doc = json!({"blueprint":{"entities":entities,"wires":b.wires}});
        adapters(&mut doc, &b, &plan).unwrap();
        let rows = doc["blueprint"]["entities"].as_array().unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[1]["name"], "fast-transport-belt");
        assert_eq!(rows[3]["name"], "pipe");
        assert_eq!(rows[4]["name"], "transport-belt");
        assert_eq!(rows[4]["direction"], 4);
        assert!(rows[1].get("filters").is_none());
        assert!(rows[3].get("infinity_settings").is_none());
        assert_eq!(doc["blueprint"]["wires"], json!([[1, 5, 3, 5]]));
        assert!(rows
            .iter()
            .enumerate()
            .all(|(i, e)| e["entity_number"] == i + 1));
        Ok(())
    }
}

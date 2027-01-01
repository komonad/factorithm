//! Inspect the finite domains and the first physical probes without
//! routing every candidate to completion.
use super::*;

fn xy(p: P) -> [i32; 2] {
    [p.0, p.1]
}

fn shapes(unit:&crate::solver::floor::Unit)->Value {
    let contacts=|pins:&[crate::board::Pin]|pins.iter().map(|p|json!([p.p.0,p.p.1,p.d])).collect::<Vec<_>>();
    let points=|cells:&[P]|cells.iter().copied().map(xy).collect::<Vec<_>>();
    json!(unit.shapes.iter().map(|s|json!({
        "code":s.code,"size":xy(s.size),"cost":s.local_cost,"body":points(&s.body),
        "pickup_rows":s.pickup_rows.iter().map(|r|points(r)).collect::<Vec<_>>(),
        "clear":points(&s.clear),"inputs":contacts(&s.inputs),"outputs":contacts(&s.outputs),
        "pipes":points(&s.pipes),"beacons":points(&s.beacons),
        "requirements":s.beacon_load.iter().map(|&(p,w,n)|(xy(p),w,n)).collect::<Vec<_>>()
    })).collect::<Vec<_>>())
}

fn sample(model: &Problem, p: &Proposal, trace: bool) -> Answer<Value> {
    let job = model.assignment(p);
    let (demand, graph, m, offset) = model.mount(&job)?;
    let links = m
        .links
        .iter()
        .map(|l| json!([l.item, xy(l.from.p), l.from.d, xy(l.to.p), l.to.d]))
        .collect::<Vec<_>>();
    let mut conflict = fabric::Conflict::default();
    let seed = job.floor.get("seed").and_then(Value::as_u64)
        .unwrap_or(job.seed.into()) as u32;
    let mut routes = match fabric::survey(&m.b, m.size, &m.links, seed, &job, &mut conflict) {
        Ok(r) => {
            json!({"hot":r.hot.into_iter().map(xy).collect::<Vec<_>>(),"belts":r.belts,"pipes":r.pipe_tiles})
        }
        Err(reason) => json!({"error":reason}),
    };
    if trace {
        let mut draft=crate::floor::Draft{b:m.b.clone(),size:m.size,links:m.links.clone(),offsets:vec![]};
        let mut variants = fabric::lanes::approaches(&draft, model.variant, &job);
        let transfers=fabric::lanes::handoffs(&draft,&job);
        let hands=draft.b.entities.iter().filter(|e|e.name.ends_with("inserter")).count();
        routes["handoffs"]=json!(transfers.len());
        variants.extend(transfers);
        variants.push(draft.clone());
        fabric::lanes::prepare(&mut draft);
        variants.insert(0,draft);
        routes["variants"]=json!(variants.iter().map(|d|{
            let mut conflict=fabric::Conflict::default();
            let mut v=json!({"links":d.links.len(),
                "extra_arms":d.b.entities.iter().filter(|e|e.name.ends_with("inserter")).count()-hands});
            match fabric::probe(&d.b,d.size,&d.links,seed,&job,&mut conflict){
                Ok(summary)=>v["conflicts"]=json!(summary.hot.len()),
                Err(reason)=>v["error"]=json!(reason),
            }
            v
        }).collect::<Vec<_>>());
    }
    let coverage = if job.beacons {
        crate::towers::quote(&job, &demand, model.variant, &graph, &m)
    } else {
        Value::Null
    };
    Ok(
        json!({"size":xy(m.size),"shift":xy(offset),"cost":p.cost,"links":links,
        "routes":routes,"coverage":coverage,"assignment":job.floor["assignment"],
        "arrivals":m.links.iter().map(|l|l.to.arrivals).collect::<Vec<_>>(),
        "origin":xy(m.b.bounds().0),
        "reserved":m.b.reserved.iter().copied().map(xy).collect::<Vec<_>>(),
        "layout":crate::report::preview(&m.b)}),
    )
}

/// Test external pad assignments on the exact production layout of a replay.
/// Positions refer to tile anchors in the exported preview.
pub fn survey_grid(request: &str) -> Answer<String> {
    let req: Value = serde_json::from_str(request).map_err(|e| e.to_string())?;
    let job = Job::parse(&req["job"].to_string())?;
    let plan = crate::plan::for_layout(&job)?;
    if let Some(text)=req["blueprint"].as_str() {
        let mut b=crate::normalize::board(&crate::exchange::decode(text)?)?;
        if req["capacity"]==true {
            crate::normalize::restore_outlets(&mut b,&req);
            if b.ports.iter().any(|(_,name,out)|*out && name.is_empty()){
                return Err("出口缺少产物标记".into());
            }
            let (origin,_)=b.bounds();
            // Automatic recipes are absent from the exchange format. Bind
            // them by equipment and location when multiple recipes are active.
            let mut labelled=BTreeMap::new();
            for record in req["entities"].as_array().into_iter().flatten(){
                if let (Some(x),Some(y),Some(name),Some(k))=(record[0].as_f64(),record[1].as_f64(),record[5].as_str(),record[6].as_str()){
                    labelled.insert((origin+P(x.floor()as i32,y.floor()as i32),name),k);
                }
            }
            for row in req["recovery"]["manufacturing"].as_array().into_iter().flatten() {
                let (Some(x),Some(y))=(row["x"].as_f64(),row["y"].as_f64()) else{continue};
                let p=origin+P(x.floor()as i32,y.floor()as i32);
                let id=*b.occ.get(&p).ok_or("余料处理设备位置无效")?;
                let e=&mut b.entities[id];
                if e.pos!=p || row["recipe"]!=e.recipe || row["machine"]!=e.name {
                    return Err("余料处理设备与蓝图不符".into());
                }
                let stage=serde_json::from_value(row.clone()).map_err(|e|format!("余料处理参数无效 · {e}"))?;
                e.recovery=Some(std::sync::Arc::new(crate::salvage::Role::Assembly(stage)));
            }
            for e in &mut b.entities {
                if !e.recipe.is_empty() || !(e.name=="recycler" ||
                    crate::catalog::data().machines.get(&e.name).is_some_and(|m|m.automatic)) {continue;}
                if let Some(&key)=labelled.get(&(e.pos,e.name.as_str())){
                    if !key.is_empty() && plan.processes.iter().any(|op|op.machine==e.name && op.recipe==key){
                        e.recipe=key.to_owned();
                    }
                    continue;
                }
                let mut ops=plan.processes.iter().filter(|op|op.machine==e.name);
                match (ops.next(),ops.next()){
                    (Some(op),None)=>e.recipe=op.recipe.clone(),
                    (_,Some(_))=>return Err("自动配方有多个候选，需提供布局中的实体标记".into()),
                    _=>{}
                }
            }
            return job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(&job,&plan,||{
                let mut result=crate::placement::adaptive::supply::transport(&b,&plan);
                result["outlets"]=json!(crate::contacts::paths::Paths::new(&b).outlets(&plan));
                Ok(result.to_string())
            })));
        }
        // Blueprint strings omit fluid labels on ordinary pipes. Only use
        // matching preview records for the pressure-domain routing census.
        let (origin,_)=b.bounds();
        for record in req["entities"].as_array().into_iter().flatten(){
            let (Some(x),Some(y),Some(name),Some(cargo))=(record[0].as_f64(),record[1].as_f64(),record[5].as_str(),record[10].as_array())else{continue;};
            if !matches!(name,"pipe"|"pipe-to-ground") || cargo.len()!=1{continue;}
            let Some(k)=cargo[0].as_str().filter(|k|crate::catalog::data().is_fluid(k))else{continue;};
            let p=origin+P(x.floor()as i32,y.floor()as i32);
            if b.get(p).is_some_and(|e|e.name==name) {
                b.tag(p,k);
            }
        }
        return Ok(crate::power::census(&b,&job,&plan.surface,req["positions"]==true)?.to_string());
    }
    if req["census"]!=true && (crate::catalog::data().lightning.contains_key(&plan.surface)
        || crate::catalog::data().heating.contains(&plan.surface)
        || job.platform())
    {
        return Err("选址实验需要常温、无雷击的地面环境".into());
    }
    let mut result = super::super::attempt(&job, &plan, 0)?;
    if req["census"]==true {
        return Ok(crate::power::census(&result.b,&job,&plan.surface,req["positions"]==true)?.to_string());
    }
    if let Some(sites) = req.get("sites") {
        let sites: Vec<(i32, i32)> = serde_json::from_value(sites.clone())
            .map_err(|e| format!("电杆坐标无效 {e}"))?;
        let (lo, hi) = result.b.bounds();
        crate::power::regrid(&mut result.b, hi-lo, &job, &sites)?;
        result.b.check_belt_spans()?;
        if !result.b.entities.iter().any(|e| e.name == crate::board::POWER)
            && crate::power::external_source(&result.b).is_none()
        {
            return Err("缺少供电接口".into());
        }
        result.metrics = crate::report::estimate(&result.b,&job,&plan,&result.heating);
        result.replay = Value::Null;
    } else {
        super::super::services(&mut result, &job, &plan);
    }
    result.check(&job, &plan)?;
    Ok(result.report(&plan, 1, 1).to_string())
}

pub fn survey(request: &str) -> Answer<String> {
    let req: Value = serde_json::from_str(request).map_err(|e| e.to_string())?;
    let mut job = Job::parse(&req["job"].to_string())?;
    let mounted = req["mounted"] == true;
    let one_tile=req["one_tile"]==true;
    let shift=req.get("shrink").map(|v|serde_json::from_value::<[i32;2]>(v.clone()).map_err(|e|e.to_string())).transpose()?;
    let incumbent = (mounted || one_tile || shift.is_some() || req["frontier"]==true || req["revisit"] == true).then(||Assignment::incumbent(&job)).flatten();
    if (mounted || one_tile || shift.is_some()) && incumbent.is_none() {
        return Err("缺少可回放的生产区赋值".into());
    }
    let free=placement::joint::free(&job);
    let lateral=job.floor.get("assignment").and_then(|a|a["lateral"].as_bool()).unwrap_or(false);
    if incumbent.is_some(){job.floor.remove("assignment");}
    let plan = crate::plan::for_layout(&job)?;
    let round = req["trial"]
        .as_u64()
        .unwrap_or_default()
        .min(u32::MAX as u64) as usize;
    let limit=if (one_tile || shift.is_some()) && req["placements_only"]==true{8192}else{128};
    let count = req["count"].as_u64().unwrap_or(4).min(limit) as usize;
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(&job,&plan,||{
        let mut model=if incumbent.is_some() || req["independent"]==true{
            assemble(job.clone(),&plan,super::super::variant(&job,0)?,lateral,Some(free || req["independent"]==true),round)?
        }else{problem(&job,&plan,round,None)?};
        if let Some(lateral)=req["lateral"].as_bool().filter(|_|job.recycle_overflow){
            model.lateral=Some(lateral);
            if model.floor.size!=P::default(){
                model.floor=crate::salvage::decision_floor(&model.job,&plan,model.variant,lateral)?;
            }
        }
        if req["movable_inlets"]==true {
            if let Some(other)=model.floor.with_movable_inlets(&model.job) {
                model.floor=other;
            }
        }
        if req["frontier"]==true{
            let seed=incumbent.as_ref().ok_or("没有可回放的赋值")?;
            let target=req["area"].as_i64().unwrap_or(i64::from((seed.size.0-2)*seed.size.1));
            let (trace,offers)=model.frontier(seed,target);
            let unique=offers.len();
            let chosen=super::portfolio::prioritize(offers,count).into_iter().take(count).map(|o|
                json!({"size":xy(o.size),"assignment":o.job.floor["assignment"],"source_capacity":o.job.floor.get("source_capacity"),
                       "source_saving":o.job.floor.get("source_saving"),"wire":o.wire,"conflicts":o.congestion,"extension":o.extension})
            ).collect::<Vec<_>>();
            return Ok(json!({"domains":trace,"priced":unique,"samples":chosen}).to_string());
        }
        let mut survey=Survey::default();
        let f=&model.floor;
        let mut moves=Value::Null;
        let mut region=Value::Null;
        let choices=if let Some([dx,dy])=shift{
            use crate::solver::displacement::{Rigid,Window};
            let seed=incumbent.as_ref().ok_or("没有可回放的赋值")?;
            let [sx,sy]=req.get("drift").map(|v|serde_json::from_value::<[i32;2]>(v.clone()).map_err(|e|e.to_string())).transpose()?.unwrap_or_default();
            let window=Window{shrink:P(dx,dy),drift:P(sx,sy),movement:req["movement"].as_u64().unwrap_or(1).min(128)as i32};
            if !window.valid() {return Err("位移域需为每个单元提供 1 至 64 个候选".into());}
            let model=Rigid::new(f,seed).filter(|_|free).ok_or("矩形位移需要无固定塔位的独立排布")?;
            let budget=req["nodes"].as_u64().unwrap_or(100000).min(1000000)as usize;
            let (stats,items)=model.solve(&job,window,count,budget);
            region=json!(stats);
            items
        }else if one_tile {
            let seed=incumbent.as_ref().ok_or("没有可回放的赋值")?;
            if !free || !seed.pads.is_empty(){return Err("单位平移需要无固定塔位的独立排布".into());}
            let (stats,proposals)=f.translations(seed,count.min(4096));
            moves=json!(stats);
            proposals
        }else if req["supply_layouts"]==true {
            let start=incumbent.as_ref().ok_or("缺少生产区赋值")?;
            crate::solver::assembly::supply_layouts(f,start,round,count)
        }else if mounted{
            incumbent.into_iter().collect()
        }else if let Some(area)=req["area_bound"].as_i64(){
            if req["unanchored"]==true {
                crate::solver::assembly::unanchored(f,&model.job,area,round,count)
            } else {
                crate::solver::assembly::distribute(f,&model.job,area,round,count)
            }
        }else if req["geometry_only"]==true{Vec::new()}else if let Some(seed)=&incumbent{
            let random=req["seed"].as_u64().map_or(job.seed,|n|n as u32);
            let mut proposals=f.refit(&model.job,seed,random,&mut survey.stats);
            if free{proposals.extend(f.revisit(seed,random,1));}
            proposals
        }else {model.choices(round,&mut survey)};
        let units=f.units.iter().map(|u|{
            let s=&u.shapes[0];
            let forms=u.shapes.iter().map(|s|s.code/synthesis::forms::STRIDE).collect::<BTreeSet<_>>();
            let mut value=json!({"id":u.id,"size":xy(s.size),"at":xy(u.at),"poses":u.shapes.len(),"forms":forms,
                "body":s.body.len(),"ports":s.inputs.len()+s.outputs.len(),"pipes":s.pipes.len(),
                "requirements":s.beacon_load.iter().map(|&(p,w,n)|(xy(p),w,n)).collect::<Vec<_>>()});
            if req["shapes"]==true{value["shapes"]=shapes(u);}
            value
        }).collect::<Vec<_>>();
        let views=choices.iter().take(count).map(|p|{
            let mut v=if req["placements_only"]==true{json!({})}else{sample(&model,p,req["trace_approaches"]==true).unwrap_or_else(|reason|json!({"error":reason}))};
            v["assignment"]=model.assignment(p).floor["assignment"].clone();
            v["cost"]=json!(p.cost);
            v
        }).collect::<Vec<_>>();
        Ok(json!({"original":xy(f.size),"units":units,"one_tile":moves,"window":region,"proposals":choices.len(),"pads":survey.anchors.len(),"supported":survey.supported,"samples":views}).to_string())
    })))
}

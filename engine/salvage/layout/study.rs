//! Evaluate floor edits under one material balance. Ordering and intake
//! retries mutate a rack, so every proposal starts from its initial state.
use super::*;
use crate::placement::joint::free;

pub fn sweep(request:&str)->Answer<String>{
    let req:Value=serde_json::from_str(request).map_err(|e|e.to_string())?;
    let job=Job::parse(&req["job"].to_string())?;
    if !job.recycle_overflow{return Err("需要回收余料的工厂".into())}
    let trial=job.floor.get("variant").and_then(Value::as_u64).unwrap_or(0) as usize;
    let floors=req["floors"].as_array().ok_or("缺少候选布局")?;
    let plan=crate::plan::for_layout(&job)?;
    let job=&*job.for_surface(&plan.surface);
    let run=||->Answer<String>{
        let (mut local,graph,mut plant)=assembly(job,&plan,trial,free(job))?;
        let origin=plant.feed_state();
        let mut results=Vec::new();
        for delta in floors {
            let mut evaluate=||->Answer<Value>{
                let mut params=req["job"].clone();
                if params["floor"].is_null(){params["floor"]=json!({});}
                for (key,value) in delta.as_object().ok_or("无效的排布参数")? {
                    if matches!(key.as_str(),"recovery_supply"|"recovery_contacts"|"recovery_storage"|"recovery_sort"|"recovery_faces"|"recovery_links"|"recovery_capacity"|"recovery_rows"|"recovery_columns"|"variant"){
                        return Err("回收支路和生产任务应在批次开始时确定".into())
                    }
                    params["floor"][key]=value.clone();
                }
                let edited=Job::parse(&params.to_string())?;
                if free(&edited)!=free(job){return Err("回收机组的装配方式不匹配".into())}
                local.floor.clone_from(&edited.floor);
                let mut candidate=job.clone();
                candidate.floor.clone_from(&edited.floor);
                plant.reset_feed(&origin);
                plant.choose_band(&candidate)?;
                if req["probe"]==true{
                    let lateral=candidate.floor.get("recovery_lateral").and_then(Value::as_bool)
                        .or_else(||candidate.floor.get("assignment").and_then(|a|a["lateral"].as_bool())).unwrap_or(false);
                    let (g,p,_)=mount(&local,&mut plant,graph.clone(),trial,lateral)?;
                    if req["contacts"] == true {
                        let xy=|p:P|[p.0,p.1];
                        let mut blocked=Vec::new();
                        for link in &p.links {
                            if link.from.next()==link.to.p {continue}
                            for x in [link.from.next(),link.to.before()] {
                                if let Some(e)=p.b.get(x){
                                    blocked.push(json!({"from":xy(link.from.p),"to":xy(link.to.p),
                                        "item":link.item,"rate":link.rate,"at":xy(x),"type":e.name,"cargo":e.cargo}));
                                }
                            }
                        }
                        return Ok(json!({"size":xy(p.size),"blocked":blocked,
                            "links":p.links.iter().map(|v|json!({"from":xy(v.from.p),"to":xy(v.to.p),
                                "dirs":[v.from.d,v.to.d],"rate":v.rate,"item":v.item})).collect::<Vec<_>>(),
                            "blocks":g.blocks.iter().zip(&p.offsets).map(|(block,&pos)|json!({
                                "kind":block.kind,"origin":xy(pos+block.cell.origin),
                                "size":xy(block.cell.size),"details":block.details,
                                "contacts":if req["shapes"]==true {
                                    let c=&block.cell;
                                    json!({"entities":c.board.entities.iter().map(|e|(e.name.as_str(),xy(e.pos-c.origin),xy(e.size))).collect::<Vec<_>>(),
                                        "pins":c.inputs.iter().map(|f|(f.name.as_str(),xy(f.pin.before()-c.origin))).chain(c.outputs.iter().map(|f|(f.name.as_str(),xy(f.pin.next()-c.origin)))).collect::<Vec<_>>(),
                                        "faces":c.board.faces.iter().map(|(q,v,k)|(k,xy(*q-c.origin),*v)).collect::<Vec<_>>(),
                                        "reserved":c.board.reserved.iter().map(|q|xy(*q-c.origin)).collect::<Vec<_>>()})
                                }else{Value::Null}})).collect::<Vec<_>>() }));
                    }
                    let probe=crate::towers::project(&local,&plant.net.factory,trial,&g,&p)?;
                    let hull=crate::report::hull::projected(&p.b,p.size,&probe.routes.occupied,&probe.cover.pads);
                    let mut base=json!({});
                    crate::report::physical::transport(&p.b,&mut base);
                    let length=probe.routes.belts.iter().map(|r|r[0]).sum::<usize>()+probe.routes.pipe_tiles;
                    return Ok(json!({"size":[p.size.0,p.size.1],"initial":probe.initial,"served":probe.cover.minimum,
                        "hull":hull,"hot":probe.routes.hot.len(),"lost":probe.lost.len(),
                        "length":length+base["routing_tiles"].as_u64().unwrap_or_default() as usize}))
                }
                let raw=place_family(&candidate,&plan,trial,&local,&graph,&mut plant)?;
                let result=crate::search::finalize(&candidate,&plan,raw)?;
                result.check(&candidate,&plan)?;
                Ok(result.metrics)
            };
            results.push(evaluate().unwrap_or_else(|e|json!({"error":e})));
        }
        Ok(json!({"pitch":plant.pitch,"rows":plant.rows,"results":results}).to_string())
    };
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(job,&plan,run)))
}

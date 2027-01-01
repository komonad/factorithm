//! Pressure-gated fluid removal. Both recipes are missing at least one
//! ingredient. The controller switches recipes without ever finishing a craft.
use super::*;
use crate::plan::Job;

pub(super) fn controller(b:&mut Board, machine:&str, at:P, side:P, names:[&str;2]) -> Answer<()> {
    let id=b.add(machine,at,N,json!({"control_behavior":{"set_recipe":true}}))?;
    b.entities[id].recipe=names[0].into();
    let filters=names.into_iter().enumerate().map(|(i,name)|
        json!({"index":i+1,"type":"recipe","name":name,"quality":"normal","comparator":"=","count":1})).collect::<Vec<_>>();
    let signals=b.add("constant-combinator",side.step(N,1),N,json!({
        "control_behavior":{"sections":{"sections":[{"index":1,"filters":filters}]}}
    }))?;
    let selector=b.add("selector-combinator",side.step(S,1),N,json!({
        "control_behavior":{"operation":"random","random_update_interval":1}
    }))?;
    b.wire(signals,selector,1);
    b.wires.push([selector+1,3,id+1,1]);
    Ok(())
}

struct Outlet<'a> {
    primary:&'a str,
    dry:&'a str,
    machine:&'a str,
    dx:i32,
    volume:f64,
}

fn outlets<'a>(job:&'a Job, site:&str, fluid:&str) -> Vec<Outlet<'a>> {
    let db=job.rules();
    let mut options=Vec::new();
    for (recipe,r) in &db.recipes {
        let Some(&(_, volume)) = r.inputs.iter().find(|(k,_)| k == fluid) else { continue };
        if !r.inputs.iter().any(|(k,_)| !db.is_fluid(k)) { continue; }
        let choices=db.options(r,Some(site));
        if !db.exclusion(r,Some(site),false,&choices).is_empty(){continue;}
        for machine in choices {
            if db.machines[machine].size!=3 || db.machines[machine].burner.is_some()
                || job.buildings.get(recipe).is_some_and(|required|required!=machine) { continue; }
            let Some(dry)=["iron-gear-wheel","copper-cable","ice-melting"].into_iter().find(|key|{
                db.recipes.get(*key).is_some_and(|q| {
                    let list=db.options(q,Some(site));
                    list.contains(&machine) && db.exclusion(q,Some(site),false,&list).is_empty()
                        && !q.inputs.is_empty() && q.inputs.iter().all(|(k,_)|!db.is_fluid(k))
                })
            }) else {continue;};
            let Ok(ports)=crate::geometry::fluid_sockets(machine,recipe,N) else {continue;};
            for p in ports.iter().filter(|p|p.inlet && p.primary && p.direction==N && p.fluid==fluid && p.dy== -2){
                options.push(Outlet{primary:recipe.as_str(),dry,machine,dx:p.dx,volume});
            }
        }
    }
    options
}

fn discover<'a>(job:&'a Job, site:&str, fluid:&str) -> Option<Outlet<'a>> {
    outlets(job,site,fluid).into_iter().min_by_key(|o|(o.dx.abs(),std::cmp::Reverse(o.volume as u32),o.machine,o.primary))
}

/// The pump touches the input socket. The side tile stays available to the
/// pipe router even if a different recipe temporarily closes the socket.
pub(crate) fn install(b:&mut Board,job:&Job,site:&str,fluid:&str,level:u8,at:P,side:i32)->Answer<P>{
    let outlet=discover(job,site,fluid).ok_or_else(||format!("{fluid} 缺少可切换的配方与取液口"))?;
    mount(b,job,fluid,level,at,side,&outlet)
}

fn mount(b:&mut Board,job:&Job,fluid:&str,level:u8,at:P,side:i32,outlet:&Outlet<'_>)->Answer<P>{
    let control=at+P(2*side,0);
    controller(b,outlet.machine,at,control,[outlet.primary,outlet.dry])?;
    let socket=at+P(outlet.dx,-2);
    let q=socket.step(N,2);
    b.pipe(q,fluid)?;
    let pump=b.add("pump",socket,S,json!({"quality":job.quality.machines,"control_behavior":{
        "circuit_enabled":true,"circuit_condition":{"first_signal":{"type":"fluid","name":fluid},
        "constant":level,"comparator":">"}
    }}))?;
    b.tag(socket,fluid);
    b.wire(b.occ[&q],pump,1);
    for s in crate::geometry::fluid_sockets(outlet.machine,outlet.primary,N)? {
        b.openings.insert(at+P(s.dx,s.dy),s.fluid);
    }
    Ok(q)
}

pub(crate) fn orientations(job:&Job,site:&str,fluid:&str,level:u8,rate:f64)->Answer<Vec<Board>> {
    let mut layouts=Vec::new();
    let mut seen=std::collections::BTreeSet::new();
    for outlet in outlets(job,site,fluid) {
        if rate>(outlet.volume*10.).min(240.)+EPS {continue}
        if !seen.insert((outlet.machine,outlet.dx)) {continue}
        for side in [-1,1] {
            let mut local=Board::default();
            mount(&mut local,job,fluid,level,P(0,0),side,&outlet)?;
            for _ in 0..4 {
                layouts.push(local.clone());
                local.rotate_cw();
            }
        }
    }
    Ok(layouts)
}

pub(super) fn sinks(job:&Job,plan:&Plan)->Answer<Vec<Block>> {
    let mut units=vec![];
    for (k,&rate) in &plan.fluid_void_s {
        let level=job.fluid_overflow[k];
        let port=discover(job,&plan.surface,k).ok_or_else(||format!("{k} 缺少可切换的销液配方"))?;
        let capacity=(port.volume*10.).min(240.);
        let count=(rate/capacity).ceil() as usize;
        if count>1024{return Err(format!("{k} 销液规模超出单张布局上限"));}
        let mut unit=Block::new("overflow",0);
        let b=&mut unit.cell.board;
        let q=install(b,job,&plan.surface,k,level,P(0,0),-1)?;
        let tap=q.step(N,1);
        b.terminals.get_mut(k).unwrap().retain(|&p|p!=q);
        b.pipe(tap,k)?;
        b.faces.push((tap,N,k.clone()));
        let unit=unit.finish()?;
        units.extend(std::iter::repeat_n(unit,count));
    }
    Ok(units)
}

pub(crate) fn drains(b: &Board) -> std::collections::BTreeMap<usize, (String,u8)> {
    let mut out=std::collections::BTreeMap::new();
    for e in &b.entities {
        if e.name!="pump" {continue;}
        let control=&e.attrs["control_behavior"]["circuit_condition"];
        let Some(fluid)=control["first_signal"]["name"].as_str() else {continue};
        if control["comparator"]!=">" || !data().is_fluid(fluid) {continue;}
        let end=e.pos.step(e.d, if matches!(e.d,N|W) {2}else{1});
        let Some(&id)=b.occ.get(&end) else {continue};
        if b.entities[id].attrs["control_behavior"]["set_recipe"]==true {
            out.insert(id,(fluid.into(),control["constant"].as_u64().unwrap_or_default() as u8));
        }
    }
    out
}

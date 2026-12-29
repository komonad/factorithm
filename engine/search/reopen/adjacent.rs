//! A completed placement exposes four neighboring rectangles. Assignments
//! are fixed before routing. A failed probe cannot eliminate a rectangle.
use super::*;
use crate::placement::joint::Assignment;

fn work(job:&Job, plan:&Plan, replay:&Value, before:&Value, round:usize, budget:usize)->Answer<(Value,Vec<Candidate>)> {
    let mut settings=resolve(job,replay)?;
    let mut start=Assignment::incumbent(&settings).ok_or("缺少布局赋值")?;
    let lateral=settings.floor["assignment"]["lateral"].as_bool().unwrap_or(false);
    let anchored=settings.floor["assignment"]["free"]==false;
    if !anchored {settings.floor.remove("assignment");}
    if !job.floor.contains_key("pickup_routes"){settings.floor.remove("pickup_routes");}
    let trial=super::super::variant(&settings,0)?;
    let mut problem=assemble(settings,plan,trial,lateral,Some(!anchored),round)?;
    let pads=std::mem::take(&mut start.pads);
    if anchored {
        if !problem.floor.global_window() || problem.floor.size!=start.size {return Err("生产单元域与已布置范围不一致".into());}
        // The mounted graph already carries rotations and contact substitutions.
        // Translation in this frame preserves every pose, including implicit ones.
        start.changes=problem.floor.units.iter().map(|u|crate::solver::floor::Move{
            id:u.id,code:0,at:u.at,
        }).collect();
        problem.floor.size=P::default();
    }
    if problem.floor.size!=P::default() {return Err("缺少独立几何域".into());}
    let mut stats=Stats::default();
    let mut visited=BTreeSet::new();
    let mut alternatives=Vec::new();
    let mut counts=BTreeMap::new();
    let mut generated=0;
    let unconstrained=problem.floor.with_movable_inlets(&problem.job);
    let mut flexible=0;
    // Phase changes both the displacement prices and the spatial tie-break.
    // Sample a different release order at the same depth on later rounds.
    for phase in [round+1,round+2,round] {
        let mut candidates=problem.floor.adjacent_envelopes(&problem.job,&start,phase,&mut stats);
        if let Some(variant)=&unconstrained {
            let other=variant.adjacent_envelopes(&problem.job,&start,phase,&mut stats);
            flexible+=other.len();
            candidates.extend(other);
        }
        if phase==round+1 && problem.job.design.contains_key("assembly"){
            candidates.extend(problem.floor.reconnect(&problem.job,&start,&mut stats));
            if let Some(variant)=&unconstrained {
                let local=variant.reconnect(&problem.job,&start,&mut stats);
                flexible+=local.len();
                candidates.extend(local);
            }
        }
        generated+=candidates.len();
        candidates.sort_by_key(|v|v.cost);
        for p in candidates {
            if !visited.insert((p.size,p.changes.clone())) {continue;}
            let index=counts.entry(p.size).or_insert(0usize);
            alternatives.push((*index,p));
            *index+=1;
        }
        if !counts.is_empty() && counts.values().all(|&n| n>=budget) {break;}
    }
    let (translations,mut shifts)=problem.floor.translations(&start,1024);
    generated+=shifts.len();
    shifts.sort_by_key(|p|p.cost);
    for p in shifts {
        if !visited.insert((p.size,p.changes.clone())) {continue;}
        let index=counts.entry(p.size).or_insert(0usize);
        alternatives.push((*index,p));
        *index+=1;
    }
    let mut windows=Vec::new();
    if problem.job.design.contains_key("assembly") && problem.floor.global_window(){
        use crate::solver::displacement::{Rigid,Window};
        if let Some(model)=Rigid::new(&problem.floor,&start){
            let movement=if round.is_multiple_of(2){1}else{4};
            let depth=2+(round%2) as i32;
            for (shrink,drift) in [
                (P(depth,0),P(0,0)),(P(0,depth),P(0,0)),(P(1,1),P(0,0)),
                (P(1,0),P(0,1)),(P(0,1),P(1,0))
            ] {
                let (log,choices)=model.solve(&problem.job,Window{shrink,drift,movement},8,512);
                generated+=choices.len();
                let mut fresh=0;
                for p in choices {
                    if !visited.insert((p.size,p.changes.clone())) {continue;}
                    let index=counts.entry(p.size).or_insert(0usize);
                    alternatives.push((*index,p));
                    *index+=1;
                    fresh+=1;
                }
                windows.push(json!({"shrink":[shrink.0,shrink.1],"drift":[drift.0,drift.1],"search":log,"distinct":fresh}));
            }
        }
    }
    let mut trace=json!({"parent_area":before["area"],"released":anchored,"windows":windows,"size":[start.size.0,start.size.1],
        "generated":generated,"one_tile":translations,"movable_inlets":flexible,"distinct":alternatives.len(),"rectangles":counts.len()});
    alternatives.sort_by_key(|(index,p)|(*index,(p.size.0-2)*p.size.1,p.cost));
    let mut next=vec![];
    let mut attempts=vec![];
    let mut invalid=0;
    let mut smaller=0;
    let mut priced=Vec::new();
    if anchored {
        for (_,mut p) in alternatives {
            if p.changes.iter().any(|m|m.code!=0){continue;}
            p.pads=pads.iter().copied().filter(|&q|q.inside(p.size-P(1,1))).collect();
            let Ok(assignment)=Assignment::translated(&problem.job,start.size,&p)else{continue;};
            let mut cfg=problem.job.clone();
            cfg.floor.insert("assignment".into(),json!(assignment));
            let visit=json!({"size":[p.size.0,p.size.1],"geometric_cost":p.cost});
            priced.push((cfg,visit));
        }
    }else if problem.job.design.contains_key("assembly"){
        // Different root neighborhoods produce the same extent. Probe each
        // proposed topology before allocating the full routing budget.
        let mut survey=Survey::default();
        let mut offers=problem.inspect_choices(alternatives.into_iter().map(|(_,p)|p).collect(),&mut survey);
        let target=before["area"].as_i64().unwrap_or_default();
        let improving=offers.iter().filter(|o|!o.unresolved && !o.weak
            && o.congestion==0 && i64::from((o.size.0-2+i32::from(o.extension))*o.size.1)<target).count();
        if improving==0 && problem.floor.global_window(){
            let (stats,complete)=problem.frontier(&start,target);
            trace["frontier"]=stats;
            offers.extend(complete);
        }
        trace["probed"]=json!(survey.inspected);
        trace["mount_failed"]=json!(survey.failed);
        trace["inlet_trials"]=json!(survey.inlet_trials);
        trace["inlet_priced"]=json!(survey.inlet_priced);
            trace["inlet_duplicates"]=json!(survey.inlet_duplicates);
            trace["inlet_rescued"]=json!(survey.inlet_rescued);
        trace["unresolved_probes"]=json!(survey.unresolved);
        for v in super::portfolio::prioritize(offers,budget) {
            let visit=json!({"size":[v.size.0,v.size.1],"estimate":v.rank,"wire":v.wire,
                "source_capacity":v.job.floor.get("source_capacity"),
                "conflicts":v.congestion,"unresolved_probe":v.unresolved});
            priced.push((v.job,visit));
        }
    }else{
        for (_,p) in alternatives {
            let visit=json!({"size":[p.size.0,p.size.1],"geometric_cost":p.cost});
            priced.push((problem.assignment(&p),visit));
        }
    }
    let offers=priced.len();
    trace["offers"]=json!(offers);
    for (assignment,mut visit) in priced.into_iter().take(budget) {
        visit["inlet_run"]=assignment.allocation.get("inlet_run").cloned().unwrap_or(Value::Null);
        match super::super::attempt(&assignment,plan,0) {
            Ok(proposal)=>{
                visit["area"]=proposal.metrics["area"].clone();
                visit["wiring"]=proposal.metrics["routing_tiles"].clone();
                if proposal.metrics["area"].as_u64()<before["area"].as_u64(){
                    smaller+=1;
                }
                next.push(proposal);
            }
            Err(reason)=>{
                invalid+=1;
                visit["reason"]=json!(reason);
            }
        }
        attempts.push(visit);
    }
    trace["not_routed"]=json!(offers-attempts.len());
    trace["routed"]=json!(attempts.len());
    trace["failed"]=json!(invalid);
    trace["smaller"]=json!(smaller);
    trace["feasible"]=json!(next.len());
    trace["visits"]=Value::Array(attempts);
    Ok((trace,next))
}

pub(in crate::search) fn shrink(job:&Job,plan:&Plan,round:usize,replay:&Value,metrics:&Value,budget:usize)->(Value,Vec<Candidate>){
    let run=||work(job,plan,replay,metrics,round,budget);
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(job,plan,run)))
        .unwrap_or_else(|reason|(json!({"reason":reason}),vec![]))
}

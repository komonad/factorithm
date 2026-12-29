//! Choose which placements to route across all sampled terminal contracts.
//! Scores estimate different physical costs and share the same route budget.
use super::*;

pub(super) fn prioritize(mut offers:Vec<Offer>,budget:usize)->Vec<Offer>{
    let mut selected=Vec::<Offer>::new();
    let mut tried=BTreeMap::<P,i64>::new();
    for i in 0..budget.min(offers.len()) {
        let uncertain=i%8==7 && offers.iter().any(|o|o.unresolved);
        let metric=|o:&Offer| {
            let P(w,h)=o.size;
            let area=i64::from((w-2+i32::from(o.extension))*h);
            let detour=i64::from((w+h).max(1));
            let repeat=tried.get(&o.size).copied().unwrap_or(0);
            let pressure=o.congestion*detour;
            let key=match i%4 {
                0=>area+o.wire+pressure/3,
                1=>area+o.wire+pressure*2,
                2=>o.hull+o.wire+pressure/4,
                _=>o.rank/4+repeat*detour,
            };
            let same=selected.iter().any(|other|
                o.job.floor.get("assignment")==other.job.floor.get("assignment")
                    && o.job.design.get("assembly")==other.job.design.get("assembly"));
            let reuse=if same && i%4!=2 {detour}else{0};
            (o.unresolved!=uncertain,o.weak,key+reuse,o.rank)
        };
        let index=offers.iter().enumerate().min_by_key(|(_,o)|metric(o)).unwrap().0;
        let best=offers.remove(index);
        *tried.entry(best.size).or_default()+=1;
        selected.push(best);
    }
    selected.extend(offers);
    selected
}

/// Each branch is lowered independently. Use one queue for the final routing
/// decisions, so an unsupported contact does not consume another branch's turn.
pub(in crate::search) fn redistribute(base:&Job,plan:&Plan,branches:Vec<Job>,round:usize,bound:i64,budget:usize)
    ->Answer<(Value,Vec<Candidate>)>{
    let solve=||->Answer<(Value,Vec<Candidate>)>{
        let mut branches_log=Vec::new();
        let mut offers=vec![];
        let mut visited=BTreeSet::new();
        for (i,mut job) in branches.into_iter().enumerate(){
            for key in ["crop","refit","assignment","sequence","rotations","compaction"]{
                job.floor.remove(key);
            }
            let variant=super::super::variant(&job,0)?;
            let mut timer=super::super::telemetry::Timer::start(round);
            let mut state=json!({"program":job.design.get("assembly"),"choices":job.design.get("choices"),"variant":variant,
                "seed":job.seed,"source":i,"cap":bound});
            let phase=round.wrapping_mul(5).wrapping_add(i);
            let problem=match assemble(job,plan,variant,false,Some(true),phase) {
                Ok(p) if p.floor.size==P::default()=>p,
                Ok(_)=>{state["error"]=json!("缺少独立几何域");branches_log.push(state);continue;}
                Err(e)=>{state["error"]=json!(e);branches_log.push(state);continue;}
            };
            timer.record("assembly_domain");
            let samples=if problem.floor.global_window(){32}else{12};
            let mut proposals=crate::solver::assembly::distribute(&problem.floor,&problem.job,bound,phase,samples);
            timer.record("assembly_banks");
            if budget>1 && problem.floor.global_window() {
                let independent=crate::solver::assembly::unanchored(&problem.floor,&problem.job,bound,phase,budget.min(8));
                state["unanchored"]=json!(independent.len());
                proposals.extend(independent);
            }
            timer.record("assembly_open");
            state["generated"]=json!(proposals.len());
            proposals.retain(|p|visited.insert((i,p.size,p.changes.clone())));
            state["proposed"]=json!(proposals.len());
            let mut stats=Survey::default();
            let mut group=problem.inspect_choices(proposals,&mut stats);
            timer.record("assembly_pricing");
            state["least_wire"]=json!(group.iter().filter(|o|!o.unresolved).map(|o|o.wire).min());
            state["least_conflicts"]=json!(group.iter().filter(|o|!o.unresolved).map(|o|o.congestion).min());
            state["probed"]=json!(stats.inspected);
            state["mount_failed"]=json!(stats.failed);
            state["inlet_trials"]=json!(stats.inlet_trials);
            state["inlet_priced"]=json!(stats.inlet_priced);
            state["inlet_duplicates"]=json!(stats.inlet_duplicates);
            state["inlet_rescued"]=json!(stats.inlet_rescued);
            state["unresolved_probes"]=json!(stats.unresolved);
            state["not_probed"]=json!(stats.pending);
            state["offers"]=json!(group.len());
            offers.append(&mut group);
            branches_log.push(state);
        }
        let mut trace=json!({"branches":branches_log});
        let result=route(base,plan,offers,budget,true,&mut trace);
        if let Err(ref error)=result{trace["reason"]=json!(error);}
        Ok((trace,result.unwrap_or_default()))
    };
    base.inserters.scope(||base.quality.build(base.modules,||
        crate::inserters::dispatch(base,plan,solve)))
}

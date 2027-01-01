//! Each equipment plan and logical branch owns a bounded archive of routed
//! geometries. The next worker receives only replayable construction choices.
//! Width and parent selection depend on branch history, never on wall time.
use super::selection::select_parent;
use super::{attempt,resolve,Candidate,Job,Pending,Plan,Refinement,Score};
use crate::catalog::data;
use serde::{Serialize, Deserialize};
use serde_json::{json,Value};
use std::collections::BTreeSet;

#[derive(Clone,Default,Serialize,Deserialize)]
pub(super) struct Branch {
    #[serde(flatten)]
    pub step:Option<Pending>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pool:Vec<Score>,
    #[serde(default)]
    age:usize,
}

pub(super) fn active_for_design(job:&Job)->bool{
    // Ranking and machine equipment do not constrain which contact graphs
    // can fit. A zero joint budget explicitly disables this search.
    job.joint_search_steps != Some(0) && !job.platform()
}

pub(super) fn active(job:&Job)->bool{
    active_for_design(job)
        && job.layout_search.is_empty() && job.floor.is_empty()
        && job.design.is_empty() && job.allocation.is_empty()
}

pub(super) fn enabled(job:&Job,plan:&Plan)->bool {
    active(job) && plan.processes.len()>1 && !crate::placement::regions::large(job,plan)
}

pub(super) fn dependent(job:&Job,plan:&Plan)->bool {
    enabled(job,plan) || Refinement::enabled(job,plan)
}

fn feature(s:&Score)->(u64,u64,u64,u64,u64){
    let count=|k:&str|s.metrics[k].as_u64().unwrap_or_default();
    (count("machines"),count("direct"),count("machine_lines"),count("depth"),count("interface_width"))
}

impl Branch {
    pub fn empty(&self)->bool{self.step.is_none() && self.pool.is_empty()}

    pub(super) fn recovery_parent(&self)->Option<&Score>{
        let shared=|s:&&Score|s.replay["floor"]["recovery_pack"]==true;
        self.parent().filter(shared).or_else(||self.pool.iter().find(shared))
    }

    pub fn retain<'a>(&mut self,job:&Job,fresh:impl Iterator<Item=&'a Score>){
        self.age+=1;
        let mut seen=BTreeSet::new();
        let mut pool=std::mem::take(&mut self.pool);
        pool.extend(fresh.filter(|s|s.replay["design"]["shared"]==true
            && s.replay["floor"].is_object() && s.replay["allocation"].is_object()).cloned());
        pool.retain(|s|seen.insert(s.fingerprint));
        // An equal score can hide a different terminal position. Keep a
        // separate wiring extreme and a recent alternative before filling by
        // objective with one representative of each distinct production shape.
        let mut families=BTreeSet::new();
        while !pool.is_empty() && self.pool.len()<6 {
            let best=|indices:&[usize]|{
                let metrics=indices.iter().map(|&i|&pool[i].metrics).collect::<Vec<_>>();
                select_parent(job,&metrics).ok().flatten().map(|i|indices[i])
            };
            let mut ids=(0..pool.len()).collect::<Vec<_>>();
            let mut different=ids.iter().copied().filter(|&i|!families.contains(&feature(&pool[i]))).collect::<Vec<_>>();
            if !different.is_empty(){std::mem::swap(&mut ids,&mut different);}
            let take=match self.pool.len(){
                1=>ids.iter().copied().min_by_key(|&i|pool[i].metrics["routing_tiles"].as_u64()),
                2=>ids.iter().copied().max_by_key(|&i|pool[i].trial),
                _=>best(&ids)
            }.unwrap_or(0);
            let parent=pool.remove(take);
            families.insert(feature(&parent));
            // A different boundary assignment on the same production floor
            // can win the final comparison without consuming a second parent.
            if parent.replay["floor"]["assignment"]["free"]==true {
                let key=super::round::placement_key(&parent.replay);
                pool.retain(|other|super::round::placement_key(&other.replay)!=key);
            }
            self.pool.push(parent);
        }
    }

    fn parent(&self)->Option<&Score>{
        if self.pool.is_empty(){return None}
        // Revisit the best at least every other generation. Other slots
        // advance in turn, even when every edit of the leader fails.
        let k=if self.age%2==1 || self.pool.len()==1{0}else{1+(self.age/2-1)%(self.pool.len()-1)};
        self.pool.get(k)
    }
}

fn roots(plan:&Plan)->Vec<String>{
    let mut terms=vec![];
    for op in &plan.processes {
        let Some((item,_))=op.solid_output() else{continue};
        if op.outputs.len()!=1 {continue}
        let mut benefit=0.;
        let mut chute=false;
        for (k,&q) in &op.inputs {
            if data().is_fluid(k)||plan.inputs_s.contains_key(k){continue}
            let Some(parent)=plan.processes.iter().find(|p|p.outputs.len()==1 && p.outputs.contains_key(k)) else{continue};
            chute|=data().machines[&parent.machine].vector_to_place_result.is_some();
            benefit+=q*op.runs_s/data().belt_rate(k);
        }
        if benefit>0.{terms.push((chute,benefit,item.to_owned()));}
    }
    terms.sort_by(|a,b|b.0.cmp(&a.0).then_with(||b.1.total_cmp(&a.1)));
    terms.into_iter().map(|x|x.2).collect()
}

/// A changed set of local machines changes block ids, port counts and
/// supply ownership. Only item-level decisions survive a topology change.
fn compose(base:&Job,plan:&Plan,parent:Option<&Score>,round:usize,index:usize)->Option<Job>{
    if !plan.recycle_s.is_empty() || !plan.fluid_void_s.is_empty(){return None}
    let terms=base.inserters.scope(||base.quality.build(base.modules,||crate::inserters::dispatch(base,plan,||Ok(roots(plan))))).ok()?;
    if terms.is_empty(){return None}
    let turn=round+index;
    let item=&terms[turn%terms.len()];
    let mut cfg=parent.and_then(|s|resolve(base,&s.replay).ok()).unwrap_or_else(||base.clone());
    let trial=super::variant(&cfg,round).ok()?;
    cfg.design.insert("shared".into(),json!(true));
    for k in ["machine_counts","return_lanes"]{cfg.design.remove(k);}
    for key in ["assignment","compaction","refit","sequence","rotations","repair","tighten",
        "inlet_faces","row_counts","route_pressure","contact_rows","regions","transverse","contacts"]{
        cfg.floor.remove(key);
    }
    cfg.floor.insert("variant".into(),json!(trial));
    let choices=cfg.design.entry("choices".into()).or_insert_with(||json!([])).as_array_mut()?;
    let old=choices.iter().find(|c|c[0]==*item && c[1]=="compose").and_then(|v|v[2][1].as_u64());
    choices.retain(|c|c[0]!=*item || !matches!(c[1].as_str(),Some("compose"|"duplex"|"contact"|"island_depth"|"row_limit")));
    let depth=(1+(turn/terms.len()+1).ilog2() as usize).min(plan.processes.len()-1);
    let phase=old.map_or(index as u64,|v|v+1+index as u64);
    choices.push(json!([item,"compose",[depth,phase]]));
    Some(cfg)
}

pub(super) fn explore(base:&Job,plan:&Plan,round:usize,branch:Option<&Branch>,current:Option<&Candidate>)->(Value,Vec<Candidate>){
    let parent=branch.and_then(Branch::parent);
    let local=current.filter(|c|c.replay["design"]["shared"]==true)
        .and_then(|c|Score::capture(c,super::telemetry::fingerprint(&c.b)).ok());
    let change_plan=plan.processes.iter().any(|op|data().machines[&op.machine].vector_to_place_result.is_some())
        && plan.recycle_s.is_empty();
    let topology_round=parent.is_none() || round.is_multiple_of(3);
    let global=crate::placement::explore::large(base,plan);
    let seed=match (&local,parent){
        (Some(s),Some(old)) if select_parent(base,&[&s.metrics,&old.metrics]).ok().flatten()==Some(0)=>Some(s),
        (Some(s),None) if !change_plan && (global || s.replay["design"]["dense"]==true || s.replay["floor"]["assignment"]["free"]==true)=>Some(s),
        _=>parent,
    };
    let mut trace=json!({"parents":branch.map_or(0,|p|p.pool.len()),"generation":branch.map_or(0,|p|p.age),
        "parent_trial":seed.map(|p|p.trial),"routed":0,"moves":[]});
    let mut full=vec![];
    let free=seed.is_some_and(|s|s.replay["floor"]["assignment"]["free"]==true);
    let budget=base.joint_search_steps.unwrap_or(if free{4}else{1});
    let mut remaining=budget;
    let reserve=usize::from(!global && !free && topology_round && plan.recycle_s.is_empty()
        && seed.is_none_or(|s|s.replay["design"]["dense"]!=true));
    let regional_budget=budget.saturating_sub(reserve);
    if let Some(seed)=seed.filter(|_|regional_budget>0) {
        if let Some((info,mut children))=super::reopen::descend(base,plan,round,seed,regional_budget){
            let n=info["routed"].as_u64().unwrap_or(0)as usize;
            remaining=remaining.saturating_sub(n);
            trace["region"]=info;
            full.append(&mut children);
        }
    }
    let spent=budget-remaining;
    if global && base.joint_search_steps.is_none() && seed.is_some(){remaining=0;}
    for i in 0..remaining{
        let Some(cfg)=compose(base,plan,parent,round,i)else{break};
        let mut movement=json!({"choice":cfg.design["choices"].as_array().and_then(|v|v.last())});
        match attempt(&cfg,plan,0){
            Ok(mut child)=>{
                if cfg.seed!=base.seed && child.replay.is_object(){ child.replay["seed"]=json!(cfg.seed); }
                movement["area"]=child.metrics["area"].clone();
                full.push(child);
            }
            Err(reason)=>movement["reason"]=json!(reason),
        }
        trace["moves"].as_array_mut().unwrap().push(movement);
    }
    let used=trace["moves"].as_array().unwrap().len()+spent;
    trace["routed"]=json!(used);
    trace["completed"]=json!(full.len());
    trace["baseline"]=json!(current.map(|v|&v.metrics["area"]));
    (trace,full)
}

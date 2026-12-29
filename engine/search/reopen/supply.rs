//! A distribution candidate owns both the service geometry and the supply
//! trees. Retain alternatives for each envelope until the full router runs.
use super::*;
use crate::solver::floor::{Move,Target};

fn siblings(floor:&Floor,p:&Proposal)->Vec<Proposal>{
    let mut banks=BTreeMap::<usize,BTreeSet<usize>>::new();
    for n in &floor.nets{
        if let Target::Peer(z)=n.to{
            banks.entry(z.0).or_default().insert(n.start.0);
        }
    }
    let select=|i:usize|{
        let u=&floor.units[i];
        let old=p.changes.iter().position(|m|m.id==u.id)?;
        let site=&p.changes[old];
        let s=u.shapes.iter().find(|q|q.code==site.code)?;
        let alternatives=u.shapes.iter().filter(|q|{
            q.size==s.size && q.outputs.iter().map(|q|q.d).eq(s.outputs.iter().map(|q|q.d))
                && q.inputs.iter().map(|q|q.p).eq(s.inputs.iter().map(|q|q.p))
        }).map(|q|q.code).collect::<Vec<_>>();
        Some((old,alternatives))
    };
    let mut variants=Vec::new();
    let mut seen=BTreeSet::new();
    for group in banks.values().filter(|b|b.len()>=2){
        let alternatives=group.iter().filter_map(|&i|select(i)).collect::<Vec<_>>();
        for (i,(left,a)) in alternatives.iter().enumerate(){
            for (right,b) in &alternatives[i+1..]{
                if a.len()==1 && b.len()==1{continue;}
                for &code_a in a{
                    for &code_b in b{
                        for shift in [P::default(),P(-1,0),P(1,0),P(0,-1),P(0,1)]{
                            for k in [*left,*right]{
                                let mut q=p.clone();
                                q.changes[*left].code=code_a;
                                q.changes[*right].code=code_b;
                                let m=&mut q.changes[k];
                                m.at=m.at+shift;
                                if q.changes!=p.changes && seen.insert(q.changes.clone()){variants.push(q);}
                                if shift==P::default(){break;}
                            }
                        }
                    }
                }
            }
        }
    }
    variants
}

struct Estimate {
    score:i64,
    conflicts:usize,
    length:i64,
    forks:usize,
    p:Proposal,
    job:Job,
}

#[derive(Default)]
struct Trials {
    seen:BTreeSet<(P,Vec<Move>,usize)>,
    mounted:usize,
    routes:Vec<Estimate>,
}

impl Trials{
    fn visit(&mut self,model:&Problem,p:Proposal,policy:usize){
        if !self.seen.insert((p.size,p.changes.clone(),policy)){return;}
        let mut cfg=model.assignment(&p);
        cfg.floor.insert("pickup_routes".into(),json!(policy));
        let Ok((_,_,layout,_))=model.mount(&cfg)else{return;};
        self.mounted+=1;
        let mut conflict=fabric::Conflict::default();
        let Ok(view)=fabric::survey(&layout.b,layout.size,&layout.links,cfg.seed,&cfg,&mut conflict)else{return;};
        let conflicts=view.hot.len();
        let mut base=json!({});
        crate::report::physical::transport(&layout.b,&mut base);
        let fixed=base["belt_tiles"].as_i64().unwrap_or_default();
        let length=fixed+layout.links.iter().map(|l|i64::from((l.from.p.distance(l.to.p)-1).max(0))).sum::<i64>();
        let forks=layout.b.entities.iter().filter(|e|e.name.ends_with("splitter")).count();
        let cost=i64::from((p.size.0-2)*p.size.1)+length+conflicts as i64*i64::from(p.size.1);
        self.routes.push(Estimate{score:cost,conflicts,length,forks,p,job:cfg});
    }

    fn distinct(&mut self,count:usize)->Vec<usize>{
        self.routes.sort_by_key(|r|(r.score,r.conflicts,r.forks));
        let mut sizes=BTreeSet::new();
        let mut results=Vec::new();
        for (i,e) in self.routes.iter().enumerate(){
            if sizes.insert(e.p.size){
                results.push(i);
                if results.len()>=count{break;}
            }
        }
        results
    }
}

fn search(job:&Job,plan:&Plan,parent:&Candidate,round:usize)->Answer<(Value,Vec<Candidate>)>{
    let mut cfg=resolve(job,&parent.replay)?;
    let start=Assignment::incumbent(&cfg).ok_or("缺少生产区坐标")?;
    let trial=super::super::variant(&cfg,0)?;
    cfg.floor.remove("assignment");
    cfg.allocation.remove("inlet_run");
    for key in ["movable_inputs","inventory_contacts"]{
        cfg.allocation.insert(key.into(),json!(true));
    }
    for key in ["early_bend","bend_price"]{
        cfg.allocation.insert(key.into(),json!(crate::router::SURFACE_STEP));
    }
    let model=assemble(cfg,plan,trial,false,Some(true),round)?;
    let f=&model.floor;
    if !f.global_window() || !f.units.iter().flat_map(|u|&u.shapes).any(|s|!s.pickup_rows.is_empty()){
        return Ok((Value::Null,vec![]));
    }
    let budget=job.joint_search_steps.unwrap_or(8).min(12);
    let width=(budget*12).min(128);
    let mut trials=Trials::default();
    let mut seen=BTreeSet::new();
    for phase in [1,round%4]{
        for p in crate::solver::assembly::supply_layouts(f,&start,phase,width) {
            if seen.insert(p.changes.clone()){trials.visit(&model,p,3);}
        }
    }
    let direct=trials.routes.len();
    let initial=trials.distinct(2).into_iter().map(|i|trials.routes[i].p.clone()).collect::<Vec<_>>();
    for p in &initial{
        for policy in [1,2,4]{trials.visit(&model,p.clone(),policy);}
        for variant in siblings(f,p).into_iter().take(width){
            trials.visit(&model,variant,3);
        }
    }
    let mut trace=json!({"layouts":seen.len(),"estimated":direct,"examined":trials.seen.len(),
        "mounted":trials.mounted,"routable":trials.routes.len()});
    let mut selected=trials.distinct(budget.min(3));
    let mut used=selected.iter().map(|&i|trials.routes[i].p.changes.clone()).collect::<BTreeSet<_>>();
    for (i,r) in trials.routes.iter().enumerate(){
        if selected.len()==budget{break;}
        if used.insert(r.p.changes.clone()){selected.push(i);}
    }
    let mut complete=Vec::new();
    let mut results=Vec::new();
    for i in selected{
        let e=&trials.routes[i];
        let mut entry=json!({"size":[e.p.size.0,e.p.size.1],"pressure":e.conflicts,"estimate":e.length,
            "supply_policy":e.job.floor.get("pickup_routes")});
        match super::super::attempt(&e.job,plan,0){
            Ok(candidate)=>{
                for k in ["area","routing_tiles","underground_pairs","splitters","input_belts"]{
                    entry[k]=candidate.metrics[k].clone();
                }
                complete.push(candidate);
            }
            Err(reason)=>entry["reason"]=json!(reason),
        }
        results.push(entry);
    }
    trace["visits"]=json!(results);
    Ok((trace,complete))
}

pub(in crate::search) fn distribute(job:&Job,plan:&Plan,parent:&Candidate,round:usize)->Option<(Value,Vec<Candidate>)>{
    if !super::super::population::active(job) || job.recycle_overflow || !plan.recycle_s.is_empty()
        || parent.replay["floor"]["assignment"]["free"]!=true || parent.replay["floor"]["spatial_inputs"]!=true
        || parent.replay["design"]["shared"]!=true || job.constraints.get("minimum_input_belts")!=Some(&json!(true))
        || plan.inputs_s.keys().any(|k|crate::catalog::data().is_fluid(k)){return None;}
    let run=||search(job,plan,parent,round);
    let result=job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(job,plan,run))).ok()?;
    (!result.0.is_null()).then_some(result)
}

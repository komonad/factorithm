//! Equal-height production rows can share a strip of beacons. Partition
//! the row widths first, then order each shelf by raw supply and local
//! material dependencies. The contact graph determines the actual gaps.
use super::*;
use crate::board::{dimensions,BEACON,E,N,P};
use crate::placement::{self,joint::Assignment};
use crate::solver::floor::{Move,Proposal};
use crate::synthesis::Graph;
use std::collections::{BTreeSet,BTreeMap};

pub(in crate::search) mod fitting;

fn contact(plan:&Plan)->Option<(&str,&str,&str,usize)> {
    let db=data();
    let finals=plan.outputs_s.keys().filter(|s|!db.is_fluid(s)).count();
    if finals<2{return None;}
    let wet=plan.processes.iter().filter(|op|op.inputs.keys().any(|k|db.is_fluid(k))
        && op.solid_output().is_some_and(|(k,_)|plan.outputs_s.contains_key(k)))
        .max_by_key(|op|op.inputs.len())?;
    let mut choices=Vec::new();
    for target in &plan.processes{
        let Some((product,_))=target.solid_output()else{continue;};
        if !wet.inputs.contains_key(product) || !target.beacons {continue;}
        for (item,&rate) in &target.inputs{
            if db.is_fluid(item) || plan.inputs_s.contains_key(item) || plan.outputs_s.contains_key(item){continue;}
            if plan.processes.iter().any(|source|source.outputs.len()==1 && source.outputs.contains_key(item)
                && source.inputs.len()==1 && source.inputs.keys().all(|k|plan.inputs_s.contains_key(k)&& !db.is_fluid(k))) {
                choices.push((rate*target.runs_s,product,item.as_str()));
            }
        }
    }
    let (_,product,source)=choices.into_iter().max_by(|a,b|a.0.total_cmp(&b.0))?;
    Some((wet.solid_output()?.0,product,source,db.machines[&wet.machine].size as usize))
}

#[derive(Clone)]
struct Row {
    id:usize,
    width:i32,
    raw:usize,
    face:bool,
    step:usize,
}

fn layouts(g:&Graph,plan:&Plan)->Answer<Vec<Proposal>>{
    let floor=placement::joint::independent(g,plan)?;
    let count=floor.units.len();
    if !(3..=10).contains(&count) {return Ok(Vec::new());}
    let band=dimensions(BEACON,N).0;
    let height=floor.units[0].shapes[0].size.1;
    let mut parts=Vec::new();
    for u in &floor.units {
        let s=&u.shapes[0];
        if s.code!=0 || s.size.1!=height || s.size.0<height/2{return Ok(Vec::new());}
        let raw=g.external.iter().filter(|e|e.owner==u.id).count();
        let face=s.inputs.iter().any(|p|p.d==E && p.p.0==0);
        parts.push(Row{id:u.id,width:s.size.0,raw,face,step:g.blocks[u.id].cell.step});
    }
    let width=parts.iter().map(|p|p.width).sum::<i32>();
    let mut stages=Vec::new();
    for mask in 1usize..(1<<(count-1)){
        let occupied=parts.iter().enumerate().filter(|(i,_)|mask&(1<<i)!=0).map(|(_,p)|p.width).sum::<i32>();
        let diff=(2*occupied-width).abs();
        stages.push((diff,mask));
    }
    stages.sort_unstable();
    let bound=stages[0].0+band;
    let mut seen=BTreeSet::new();
    let mut result=Vec::new();
    for (_,mask) in stages.into_iter().take_while(|(d,_)|*d<=bound).take(12){
        let mut rows=[Vec::new(),Vec::new()];
        for (i,r) in parts.iter().enumerate(){rows[usize::from(mask&(1<<i)==0)].push(r);}
        for reverse in [false,true]{
            for row in &mut rows{
                row.sort_by_key(|p|(std::cmp::Reverse(p.raw),p.width*if reverse && p.raw>1{-1}else{1},p.id));
            }
            for swap in [0,1]{
                for spacing in 0..=2{
                    let mut changes=Vec::new();
                    let mut right=0;
                    for r in 0..2{
                        let y=band+(height+band)*r;
                        let mut x=1+band;
                        let mut last=None;
                        for part in &rows[(r as usize)^swap]{
                            if let Some(step)=last{
                                x+=match spacing{
                                    0=>1,
                                    1=>if part.face{2}else{i32::from(part.step==step)},
                                    _=>if part.face{band}else if part.step==step{band-1}else{0},
                                };
                            }
                            changes.push(Move{id:part.id,code:0,at:P(x,y)});
                            last=Some(part.step);
                            x+=part.width;
                        }
                        right=right.max(x);
                    }
                    let size=P(right+band+1,2*height+3*band);
                    changes.sort_by_key(|m|m.id);
                    if !seen.insert(changes.clone()){continue;}
                    result.push(Proposal{size,changes,pads:Vec::new(),cost:0});
                }
            }
        }
    }
    Ok(result)
}

fn screen(cfg:&Job,plan:&Plan,g:&Graph,round:usize,proposal:&Proposal,seen:Option<&mut BTreeSet<u64>>)->Option<(i64,Job)>{
    use std::hash::{DefaultHasher,Hash,Hasher};
    let mut graph=g.clone();
    let mut j=cfg.clone();
    let a=Assignment::encode(P::default(),proposal);
    j.floor.insert("assignment".into(),json!(a));
    let p=placement::layout(&j,plan,&mut graph,round).ok()?;
    if let Some(seen)=seen{
        let mut key=DefaultHasher::new();
        let pin=|p:crate::board::Pin|(p.p,p.d,p.arrivals);
        p.size.hash(&mut key);
        crate::search::telemetry::fingerprint(&p.b).hash(&mut key);
        for l in &p.links{
            (pin(l.from),pin(l.to),&l.item,l.rate.to_bits()).hash(&mut key);
        }
        if !seen.insert(key.finish()){return None;}
    }
    let cover=crate::towers::estimated_coverage(&j,plan,round,&graph,&p);
    let probe=crate::fabric::survey(&p.b,p.size,&p.links,j.seed,&j,&mut Default::default()).ok()?;
    let installed=p.b.entities.iter().filter(|e|e.name.ends_with("belt") || e.name.ends_with("splitter")).count();
    let wire=installed+probe.pipe_tiles+probe.belts.iter().map(|v|v[0]).sum::<usize>();
    let area=i64::from((p.size.0-2)*p.size.1);
    let risk=((1.-cover).max(0.)*area as f64).ceil() as i64;
    let key=area+wire as i64+probe.hot.len()as i64*p.size.1 as i64+12*risk;
    Some((key,j))
}

fn seeded(base:&Job,round:usize,chain:Option<(&str,&str,&str,usize)>,pair:bool)->Job{
    let mut cfg=base.clone();
    cfg.design.insert("shared".into(),json!(true));
    cfg.design.insert("pair".into(),json!(pair));
    cfg.design.insert("reserve".into(),json!((1./base.utilization-1.).max(0.08)));
    cfg.design.insert("feed_mode".into(),json!("forward"));
    if let Some((wet,receiver,source,seed))=chain{
        cfg.design.insert("choices".into(),json!([[wet,"seed",seed],
            [receiver,"independent_feeds",false],[receiver,"contact",source]]));
    }
    cfg.floor.insert("variant".into(),json!(round));
    cfg.floor.insert("spatial_inputs".into(),json!(true));
    cfg.floor.insert("paired_feeds".into(),json!(true));
    cfg
}

pub(in crate::search) fn offers(job:&Job,plan:&Plan,round:usize)->Option<(Vec<Job>,usize)>{
    if !super::super::population::active(job) || job.recycle_overflow || !job.beacons ||
        !plan.recycle_s.is_empty() || data().heating.contains(&plan.surface){return None;}
    let (wet,receiver,source,period)=contact(plan)?;
    let base=job.for_surface(&plan.surface);
    let solve=||->Answer<(Vec<Job>,usize)>{
        let mut tested=0;
        let mut distinct=BTreeSet::new();
        let mut groups=BTreeMap::<_,Vec<_>>::new();
        for seed in [crate::weave::Front::MOST_JOINED,period]{
            let cfg=seeded(&base,round,Some((wet,receiver,source,seed)),true);
            let demand=design_plan(&cfg,plan);
            let Ok(mut g)=synthesis::lower(&cfg,&demand,round)else{continue;};
            crate::discharge::stage(&mut g,&cfg,&demand)?;
            placement::adaptive::apply(&cfg,&mut g)?;
            for p in layouts(&g,&demand)?{
                if job.max_depth.is_some_and(|cap|p.size.0-2>cap+dimensions(BEACON,N).0*2)
                    || job.max_interface.is_some_and(|cap|p.size.1>cap+dimensions(BEACON,N).0*2){continue;}
                if !distinct.insert((seed,p.changes.clone())){continue;}
                tested+=1;
                if let Some(q)=screen(&cfg,&demand,&g,round,&p,None){
                    groups.entry(seed).or_default().push(q);
                }
            }
        }
        let mut winners=Vec::new();
        for (_,mut entries) in groups{
            entries.sort_by_key(|p|p.0);
            winners.extend(entries.into_iter().take(3));
        }
        winners.sort_by_key(|p|p.0);
        winners.truncate(job.joint_search_steps.unwrap_or(6));
        Ok((winners.into_iter().map(|v|v.1).collect(),tested))
    };
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(job,plan,solve))).ok()
}

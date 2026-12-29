//! Rebuild a connected production floor with multiple simultaneous edits.
//! Every projected score is discarded when the actual route is available.
use super::{attempt, design_plan, resolve, Answer, Candidate, Job, Plan};
use crate::board::{P,BEACON};
use crate::placement::{self, joint::Assignment};
use crate::{fabric, report, synthesis};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};
mod islands;

#[derive(Default)]
struct Stats {
    proposals:usize,
    screened:usize,
    feasible:usize,
    routed:usize,
    failures:BTreeMap<String,usize>,
}

impl Stats {
    fn failed(&mut self,reason:String){
        let reason=reason.split(['·','，']).next().unwrap_or_default().chars().take(64).collect();
        *self.failures.entry(reason).or_default()+=1;
    }
}

struct Offer {
    layout:Job,
    rank:i64,
    outline:P,
    weak:bool,
    family:&'static str,
}

fn screen(job:Job,demand:&Plan,g:&synthesis::Graph,trial:usize,family:&'static str)->Answer<Offer> {
    let mut graph=g.clone();
    let p=placement::layout(&job,demand,&mut graph,trial)?;
    let seed=job.floor.get("seed").and_then(Value::as_u64).map_or(job.seed,|x|x as u32);
    let (view,pads,shortage,displaced)=if job.beacons {
        let trial=crate::towers::project(&job,demand,trial,&graph,&p)?;
        let cover=trial.cover;
        (trial.routes,cover.pads,(1.-cover.minimum.min(trial.initial)).max(0.),trial.lost.len())
    } else {
        let view=fabric::probe(&p.b,p.size,&p.links,seed,&job,&mut fabric::Conflict::default())?;
        (view,vec![],0.,0)
    };
    let hull=report::hull::projected(&p.b,p.size,&view.occupied,&pads);
    let width=p.size.0-2;
    let height=p.size.1;
    let area=i64::from(width)*i64::from(height);
    let excess=job.max_depth.map_or(0,|n|(width-n).max(0)*height)
        +job.max_interface.map_or(0,|n|(height-n).max(0)*width);
    let length=view.belts.iter().map(|p|p[0] as i64).sum::<i64>()+view.pipe_tiles as i64;
    let weak=shortage>crate::plan::EPS;
    let missing=(shortage*area as f64).ceil() as i64;
    let rank=2*area+2*hull+length+32*view.hot.len() as i64+16*missing+12*i64::from(excess)+4*displaced as i64;
    Ok(Offer{layout:job,rank,outline:p.size,weak,family})
}

fn route_prices(job:&mut Job,base:&Job,pressure:u8) {
    job.allocation.entry("hull_price".into()).or_insert(json!(pressure));
    for key in ["bend_price","early_bend"] {
        if !base.allocation.contains_key(key) && !base.layout_search.contains_key(key) {
            job.allocation.insert(key.into(),json!(0));
        }
    }
}

fn ranked(base:&Job,plan:&Plan,seed:&Candidate,round:usize,budget:usize,stats:&mut Stats)->Answer<Vec<Offer>> {
    let job=resolve(base,&seed.replay)?;
    let trial=super::variant(&job,0)?;
    let job=&*job.for_surface(&plan.surface);
    let demand=design_plan(job,plan);
    let mut g=synthesis::lower(job,&demand,trial)?;
    crate::discharge::stage(&mut g,job,&demand)?;
    placement::adaptive::apply(job,&mut g)?;
    let field=placement::joint::prepare(job,&demand,g.clone(),trial,Default::default())?;
    let sites=seed.compaction_sites.as_ref().map(|v|v.iter().map(|&[x,y]|P(x,y)).collect::<Vec<_>>())
        .unwrap_or_else(||seed.b.entities.iter().filter(|e|e.name==BEACON).map(|e|e.pos).collect());
    let mut options=placement::envelope::proposals(&field,&sites,round);
    stats.proposals=options.len();
    // Round-robin over outlines before evaluating a second embedding in one box.
    options.sort_by_key(|p|i64::from(p.size.area())*6+p.cost);
    let mut counts=BTreeMap::<P,usize>::new();
    let mut spread=vec![];
    for p in options.drain(..) {
        let v=counts.entry(p.size).or_default();
        spread.push((*v,p));
        *v+=1;
    }
    spread.sort_by_key(|p|p.0);
    let mut list=Vec::new();
    for (_,p) in spread.into_iter().take((budget*4).clamp(6,24)) {
        stats.screened+=1;
        let mut trial_job=job.clone();
        let assign=Assignment::translated(job,field.size,&p)?;
        trial_job.floor.insert("assignment".into(),json!(assign));
        match screen(trial_job,&demand,&g,trial,"placement") {
            Ok(offer)=>{
                stats.feasible+=usize::from(!offer.weak);
                list.push(offer);
            }
            Err(e)=>stats.failed(e),
        }
    }
    if field.units.len()>=6 {
        if let Ok(linked)=placement::joint::matched(job,&demand,g.clone(),trial) {
            if !job.beacons && g.blocks.len()<=192 {
                let banks=placement::adaptive::grouped(job,&g,&linked,round,(2*budget).clamp(4,12));
                stats.proposals+=banks.len();
                for bank in banks {
                    let Ok(assignment)=Assignment::translated(job,linked.size,&bank) else {continue};
                    let mut proposed=job.clone();
                    proposed.floor.insert("assignment".into(),json!(assignment));
                    stats.screened+=1;
                    match screen(proposed,&demand,&g,trial,"banks") {
                        Ok(offer)=>{stats.feasible+=usize::from(!offer.weak);list.push(offer);}
                        Err(e)=>stats.failed(e),
                    }
                }
            }
            let offers=Assignment::permutations(job,&linked,&sites,round);
            stats.proposals+=offers.len();
            for (assignment,_,_) in offers.into_iter().take((2*budget).clamp(3,8)) {
                let mut proposed=job.clone();
                proposed.floor.insert("assignment".into(),json!(assignment));
                stats.screened+=1;
                match screen(proposed,&demand,&g,trial,"exchange") {
                    Ok(offer)=>{stats.feasible+=usize::from(!offer.weak);list.push(offer);}
                    Err(e)=>stats.failed(e),
                }
            }
        }
    }
    if budget>1 || stats.feasible==0 {
        let mut priced=job.clone();
        route_prices(&mut priced,base,if round.is_multiple_of(2){5}else{14});
        if priced.allocation!=job.allocation {
            stats.proposals+=1;
            stats.screened+=1;
            match screen(priced,&demand,&g,trial,"routing") {
                Ok(offer)=>{stats.feasible+=usize::from(!offer.weak);list.push(offer);}
                Err(e)=>stats.failed(e)
            }
        }
    }
    if (seed.b.entities.len()<3000 || round.is_multiple_of(3)) && g.blocks.len()<=192 {
        for mut config in islands::offer(job,&demand,trial,seed,round) {
            stats.proposals+=1;
            let build=|| {
                let mut form=synthesis::lower(&config,&demand,trial)?;
                crate::discharge::stage(&mut form,&config,&demand)?;
                route_prices(&mut config,base,5);
                stats.screened+=1;
                screen(config,&demand,&form,trial,"island")
            };
            match build() {
                Ok(offer)=>{stats.feasible+=usize::from(!offer.weak);list.push(offer);}
                Err(e)=>stats.failed(e)
            }
        }
    }
    list.sort_by_key(|v|(v.weak,v.rank));
    let mut seen=BTreeSet::new();
    let mut families=BTreeSet::new();
    let mut ordered=list.into_iter().map(|v|((v.weak,!families.insert(v.family),!seen.insert(v.outline)),v)).collect::<Vec<_>>();
    ordered.sort_by_key(|v|v.0);
    Ok(ordered.into_iter().map(|(_,offer)|offer).collect())
}

pub(super) fn explore(base:&Job,plan:&Plan,round:usize,seed:Option<&Candidate>)->Option<(Value,Vec<Candidate>)> {
    let seed=seed?;
    let automatic=base.design.is_empty() && base.floor.is_empty() && base.allocation.is_empty();
    let budget=base.joint_search_steps.unwrap_or(if automatic {
        if seed.b.entities.len()>3000 {1} else {3}
    }else{0});
    if budget==0 || base.platform() || base.recycle_overflow
        || !plan.recycle_s.is_empty() || !plan.fluid_void_s.is_empty()
        || crate::catalog::data().heating.contains(&plan.surface)
        || crate::catalog::data().lightning.contains_key(&plan.surface)
        || seed.replay["design"]["shared"]!=true
        || seed.replay["floor"]["assignment"]["free"]==true
        || ["transverse","regions","contacts"].iter().any(|k|seed.replay["floor"].get(*k).is_some())
    {return None}
    let mut stats=Stats::default();
    let choices=base.inserters.scope(||base.quality.build(base.modules,||{
        crate::inserters::supply(plan,||ranked(base,plan,seed,round,budget,&mut stats))
    }));
    let mut complete=vec![];
    let mut visits=vec![];
    match choices {
        Ok(choices)=>{
            for mut offer in choices.into_iter().take(budget) {
                if offer.family=="placement" && stats.routed%3==2 {
                    route_prices(&mut offer.layout,base,6);
                }
                stats.routed+=1;
                let mut check=json!({"kind":offer.family,"size":[offer.outline.0,offer.outline.1]});
                match attempt(&offer.layout,plan,0) {
                    Ok(mut v)=>{
                        if offer.layout.seed!=base.seed {v.replay["seed"]=json!(offer.layout.seed);}
                        check["hull"]=v.metrics["manhattan_hull"].clone();
                        check["occupancy"]=v.metrics["non_routing_occupancy"].clone();
                        check["wire"]=v.metrics["routing_tiles"].clone();
                        complete.push(v);
                    }
                    Err(e)=>stats.failed(e)
                }
                visits.push(check);
            }
        }
        Err(e)=>stats.failed(e)
    }
    Some((json!({"proposed":stats.proposals,"inspected":stats.screened,"covered":stats.feasible,
            "routed":stats.routed,"completed":complete.len(),"visits":visits,"failures":stats.failures}),complete))
}

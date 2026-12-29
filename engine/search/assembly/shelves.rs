//! Sample terminal designs and outline margins independently. The selected
//! margin and routing effort travel with the replay. A failed estimate stays
//! eligible for full routing in a later phase of the same population.
use super::*;
use crate::plan::{Answer,EPS};
use crate::{discharge,fabric,inserters,placement,synthesis};

pub(super) fn schedule(job:&Job,plan:&Plan,round:usize,index:usize,budget:usize,trace:&mut Value)->Answer<Job>{
    let inspect=||->Answer<Job>{
        let job=&*job.for_surface(&plan.surface);
        let trial=super::super::variant(job,0)?;
        let demand=super::super::design_plan(job,plan);
        let mut graph=synthesis::lower(job,&demand,trial)?;
        discharge::stage(&mut graph,job,&demand)?;
        placement::adaptive::apply(job,&mut graph)?;
        let frame=placement::Outline::prepare(job,&demand,&mut graph,trial)?;
        let mut margins=frame.margins(job,&demand,&graph,trial)?;
        margins.push([0;4]);
        let mut offers=Vec::new();
        let mut error=None;
        let mut stats=Vec::new();
        for crop in margins {
            let mut cfg=job.clone();
            cfg.floor.insert("crop".into(),json!(crop));
            let mut g=graph.clone();
            let p=match placement::mount(&cfg,&demand,&mut g,trial,&frame){
                Ok(value)=>value,
                Err(e)=>{
                    stats.push(json!({"crop":crop,"mount_error":e}));
                    error=Some(e);
                    continue;
                }
            };
            let seed=cfg.floor.get("seed").and_then(Value::as_u64).unwrap_or(cfg.seed.into()) as u32;
            let probe=fabric::probe(&p.b,p.size,&p.links,seed,&cfg,&mut fabric::Conflict::default());
            let capacity=if cfg.beacons{
                crate::towers::coverage(&cfg,&demand,trial,&g,&p).minimum
            }else{1.};
            let conflicts=probe.as_ref().map_or(0,|p|p.hot.len());
            let area=(p.size.0-2)*p.size.1;
            let excess=cfg.max_depth.map_or(0,|v|(p.size.0-2-v).max(0))
                +cfg.max_interface.map_or(0,|v|(p.size.1-v).max(0));
            let headroom=if probe.is_err() || capacity<1.-EPS {
                -(capacity.clamp(0.,2.)*1_000_000.).round() as i64
            }else{0};
            let key=(excess,capacity<1.-EPS,probe.is_err(),headroom,i64::from(area)+4*conflicts as i64,crop);
            stats.push(json!({"crop":crop,"area":area,"conflicts":conflicts,
                "unresolved":probe.is_err(),"coverage":capacity,"excess":excess}));
            offers.push((key,cfg));
        }
        trace["margins"]=Value::Array(stats);
        if offers.is_empty(){return Err(error.unwrap_or_else(||"生产区没有可用边界".into()));}
        offers.sort_by_key(|v|v.0);
        let cycle=round.wrapping_add(index);
        let pick=if cycle%3==2{cycle/3%offers.len()}else{0};
        let (_,mut chosen)=offers.swap_remove(pick);
        chosen.allocation.insert("arrival_limit".into(),json!(budget));
        trace["crop"]=chosen.floor["crop"].clone();
        trace["arrival_limit"]=json!(budget);
        Ok(chosen)
    };
    if crate::catalog::data().heating.contains(&plan.surface){return Ok(job.clone());}
    job.inserters.scope(||job.quality.build(job.modules,||inserters::dispatch(job,plan,inspect)))
}

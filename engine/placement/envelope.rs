//! Joint translations of machines and transport networks on the routed board.
use crate::{
    board::*,
    catalog::data,
    plan::{Job,Plan},
    report::{self,Candidate},
    solver::shift::{Axis,Cut}
};
use std::collections::{BTreeMap,BTreeSet};
mod contacts;
mod strips;
mod inlet;
pub(crate) use strips::compress;
mod model;
mod services;
pub(crate) use services::embed;
mod profile;
mod rebuild;
mod repeat;
mod repack;
mod finish;
pub(crate) use finish::summary;
pub(crate) use finish::polish;
pub(crate) use repack::proposals;

fn improves(job:&Job,plan:&Plan,source:&Candidate,next:&Candidate)->bool {
    let old=&source.metrics;
    let new=&next.metrics;
    for key in ["area","manhattan_hull","routing_tiles","construction_missing"] {
        if new[key].as_i64()>old[key].as_i64() {return false}
    }
    if old["non_routing_tiles"]!=new["non_routing_tiles"]
        || new["alignment"].as_f64()<old["alignment"].as_f64()
        || new["beacon_run_score"].as_i64()<old["beacon_run_score"].as_i64()
        || new["belt_backtrack"].as_i64()>old["belt_backtrack"].as_i64()
    {return false}
    if next.check_step(source,job,plan).is_err(){return false}
    ["area","manhattan_hull","routing_tiles"].iter().any(|&k|new[k]!=old[k])
        || new["alignment"].as_f64()>old["alignment"].as_f64()
}

pub(crate) fn contract_tracks(job:&Job,plan:&Plan,result:&mut Candidate) {
    if job.joint_compaction==Some(false) || job.platform() || data().heating.contains(&plan.surface)
        || !result.b.heat_clearance.is_empty() || result.b.entities.is_empty(){return}
    for axis in [Axis::Y,Axis::X] {
        while let Some(b)=model::contract_tracks(&result.b,axis) {
            let mut next=Candidate{b,..result.clone()};
            let mut physical=report::estimate(&next.b,job,plan,&next.heating);
            if let (Some(row),Some(values))=(next.metrics.as_object_mut(),physical.as_object_mut()){
                row.append(values);
            }
            if next.metrics["area"].as_i64()>=result.metrics["area"].as_i64()
                || !improves(job,plan,result,&next){break}
            *result=next;
        }
    }
}

pub(crate) fn refine(job:&Job,plan:&Plan,result:&mut Candidate) {
    if job.platform() || data().heating.contains(&plan.surface)
        || result.b.entities.is_empty() {return}
    for _ in 0..3 {
        let mut changed=false;
        enum Step {Slide(Axis),Belts,Pipes}
        for step in [Step::Slide(Axis::X),Step::Slide(Axis::Y),Step::Belts,Step::Pipes] {
            let Some(mut layout)= (match step {
                Step::Slide(axis)=>model::solve(job,&result.b,axis,3),
                Step::Belts=>crate::fabric::access::exchange(&result.b,4),
                Step::Pipes=>crate::pipeline::shorten(&result.b,2),
            }) else {continue};
            let size=layout.bounds().1;
            if crate::power::extend_lightning(&mut layout,size,job,&plan.surface).is_err(){continue;}
            let mut physical=report::estimate(&layout,job,plan,&result.heating);
            let mut next=Candidate {b:layout,..result.clone()};
            if let (Some(row),Some(values))=(next.metrics.as_object_mut(),physical.as_object_mut()) {
                row.append(values);
            }
            if improves(job,plan,result,&next) {
                *result=next;
                changed=true;
            }
        }
        if !changed {break}
    }
}

/// Release the power lattice while optimizing relative hand contacts.
/// The replacement grid and its receivers are verified before comparison.
pub(crate) fn movable(job:&Job,plan:&Plan,result:&mut Candidate) {
    if job.platform() || data().heating.contains(&plan.surface) || result.b.ports.is_empty() {return;}
    for axis in [Axis::X,Axis::Y] {
        let Some(mut free)=crate::power::without_service_grid(&result.b) else {return;};
        if free.open_spans().is_err() {continue;}
        let Some(next)=model::translate(job,&free,axis,3,true) else {continue;};
        let predicted=report::estimate(&next,job,plan,&result.heating);
        if ["area","routing_tiles","manhattan_hull"].into_iter().all(|k|
            predicted[k].as_i64()>=result.metrics[k].as_i64()) {continue;}
        let Some(b)=crate::power::supply_moves(&next,job,&plan.surface) else {continue;};
        let mut updated=report::estimate(&b,job,plan,&result.heating);
        let mut candidate=Candidate{b,..result.clone()};
        if let (Some(row),Some(fields))=(candidate.metrics.as_object_mut(),updated.as_object_mut()) {
            row.append(fields);
        }
        let old=&result.metrics;
        let new=&candidate.metrics;
        if new["area"].as_u64()>old["area"].as_u64()
            || new["routing_tiles"].as_u64()>old["routing_tiles"].as_u64()
            || new["direct"]!=old["direct"] || candidate.check(job,plan).is_err() {
            continue;
        }
        if crate::search::select_metrics(job,&[old,new]).ok()==Some(Some(1)) {
            *result=candidate;
        }
    }
}

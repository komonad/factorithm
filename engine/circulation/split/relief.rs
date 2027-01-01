use super::*;
use std::collections::{BTreeMap, BTreeSet};

struct Mount {
    offset:P,
    layout:usize,
    return_path:usize,
    arm:P,
}

/// Keep one short connection per receiver type, side of the header and
/// controller orientation. A blocked heat contact makes a placement unusable.
pub(super) fn options(line:&Line<'_>, b:&Board, plan:&Plan, job:&Job, level:u8, source:P, size:P, trial:usize) -> Answer<Vec<(Board,P)>> {
    let db=data();
    let spare=line.fuel.runs_s*line.fuel.inputs[line.vapour];
    let relief=crate::synthesis::overflow::orientations(job,&plan.surface,line.vapour,level,spare)?;
    let fuel=crate::heat::tower_watts()*b.entities.iter().filter(|e|e.name==TOWER).count() as f64
        / (db.thermal.fuels[line.combustible]*db.thermal.effectivity);
    let idle=fuel*line.fuel.inputs[line.vapour]/line.fuel.outputs[line.combustible]
        *line.source.outputs[line.solid]/line.source.outputs[line.vapour];
    let paths=crate::recovery::direct(b,source,W,N,line.solid,idle,job)?;
    let mut seen=BTreeSet::new();
    let mut candidates=BTreeMap::new();
    let edge=b.bounds();
    let mut pads=Vec::new();
    for (index,unit) in relief.iter().enumerate(){
        let (lo,hi)=unit.bounds();
        let span=hi-lo;
        let machine=&unit.entities[0];
        let tap=unit.terminals[line.vapour][0];
        for x in 2..=source.0-span.0 {
            for y in 0..=size.1-span.1 {
                let offset=P(x,y)-lo;
                if unit.occ.keys().any(|&p|b.get(p+offset).is_some()) {continue}
                let inlet=tap+offset;
                if inlet.neighbors().into_iter().any(|p|b.get(p).is_some_and(|e|
                    e.name=="pipe" && !e.cargo.iter().any(|k|k==line.vapour))){continue}
                if !inlet.neighbors().into_iter().any(|p|p.0>0 && b.get(p).is_none() && unit.get(p-offset).is_none()){continue}
                let penalty=(edge.0.1-1-y).max(0)+(y+span.1-edge.1.1-1).max(0);
                let distance=b.terminals[line.vapour].iter().map(|&p|p.distance(inlet)).min().unwrap();
                let anchor=machine.pos+offset;
                let band=anchor.1<size.1/2;
                let key=(machine.name.as_str(),band,machine.d);
                pads.push((key,(penalty,distance,anchor),index,offset));
            }
        }
    }
    for (i,path) in paths.iter().enumerate(){
        let extra=&path.entities[b.entities.len()..];
        if extra.iter().flat_map(Entity::tiles).any(|p|p.0<1 || !p.inside(size)) {continue}
        let shape=extra.iter().filter(|e|e.name=="recycler").flat_map(Entity::tiles).collect::<BTreeSet<_>>();
        let Some(arm)=extra.iter().find(|e|e.name.ends_with("inserter")).map(|e|e.pos) else{continue};
        if !seen.insert((arm,shape)) {continue}
        let orient=extra.iter().find(|e|e.name=="recycler").unwrap().d%2;
        for &(key,(penalty,distance,center),layout,offset) in &pads {
            let unit=&relief[layout];
            if extra.iter().flat_map(Entity::tiles).any(|p|unit.get(p-offset).is_some()){continue}
            if unit.entities.iter().filter(|e|db.heat_watts.contains_key(&e.name)).any(|e|{
                !e.contact().any(|p| {
                    let q=p+offset;
                    q.0>0 && q.inside(size) && unit.get(p).is_none() && path.get(q).is_none_or(|t|t.name==HEAT ||t.name==TOWER)
                })
            }) {continue}
            let (lo,hi)=path.bounds();
            let score=(penalty,(hi-lo).1,distance,arm.distance(source),center.distance(source),offset);
            let k=(key,orient,offset.1+unit.bounds().0.1,arm.1);
            let old=candidates.entry(k).or_insert_with(||(score,Mount{offset,layout,return_path:i,arm}));
            if score<old.0 {*old=(score,Mount{offset,layout,return_path:i,arm});}
        }
    }
    let mut ranked=candidates.into_values().collect::<Vec<_>>();
    ranked.sort_by_key(|(score,m)|(*score,relief[m.layout].entities[0].name!="chemical-plant"));
    let mut output=Vec::new();
    let mut selected=BTreeSet::new();
    let per_trial=8;
    let skip=trial/2*per_trial%ranked.len().max(1);
    for (_,m) in ranked.iter().cycle().skip(skip).take(ranked.len()) {
        let part=&relief[m.layout];
        let ctrl=&part.entities[0];
        let zone=(ctrl.pos.1+m.offset.1) < size.1/2;
        if !selected.insert((ctrl.name.as_str(), zone, ctrl.d%2, m.arm.1)){continue}
        if output.len()==per_trial {break}
        let mut next=paths[m.return_path].clone();
        next.append(&relief[m.layout],m.offset)?;
        output.push((next,m.arm));
    }
    Ok(output)
}

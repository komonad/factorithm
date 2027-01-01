//! Search paired production rows with a common upstream face. The recipes
//! define the transfer graph before any conveyor or tower space is reserved.
use super::*;
use chains::Chain;

mod chains;
mod geometry;
mod tracks;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(in crate::synthesis) struct Choice {
    path: usize,
    columns: usize,
    span: usize,
    #[serde(default="single")]
    branch:usize,
    #[serde(default="single")]
    pub(in crate::synthesis) copies:usize,
    space: i32,
    inset: i32,
    #[serde(default)]
    buried:bool,
}

impl Choice {
    pub(in crate::synthesis) fn kind(&self)->(usize,usize){ (self.path,self.branch) }
}
fn single()->usize{1}

const LAYERS:usize=3;
const MAX_COLUMNS:usize=32;

fn block(plan:&Plan,policy:&Policy,path:&Chain,a:&Allocation,choice:Choice) -> Option<Block>{
    let (centers,pitch)=geometry::place(plan,policy,path,a,choice)?;
    let pose=pose::fixed(plan,a,policy,&centers)?;
    let mut b=machines(plan,policy,a,&pose)?;
    b.kind="banks";
    for (offset,d) in [(0,N),(choice.columns,S)] {
        for j in 0..path.path.len() {
            let n=choice.columns/choice.branch;
            let (start,len)=if j==0 {(offset,choice.columns)}
                else {(a.outputs+2*n*(j-1)+offset/choice.branch,n)};
            tracks::feed(&mut b,policy,a,&centers,start,len,d)?;
        }
        tracks::collect(&mut b,plan,policy,a,&centers,offset,d,choice.buried)?;
    }
    ports::fluids(&mut b.cell.board,plan,a,&pose,0)?;
    let u=&a.units[0];
    let steps=path.path.iter().chain(&path.roots).map(|&i|plan.processes[i].recipe.as_str()).collect::<Vec<_>>();
    b.details=json!({"recipes":steps,"item":u.item,"recipe":plan.processes[u.step].recipe,"rate":u.rate*a.outputs as f64,
        "count":a.outputs,"pitch":pitch,"banks":choice,"depth":path.path.len(),"direct":a.edges.len()});
    let b=b.finish().ok()?;
    for tile in b.cell.inputs.iter().map(|f|f.pin.before()).chain(b.cell.outputs.iter().map(|f|f.pin.next())){
        if b.cell.board.get(tile).is_some() || b.cell.board.reserved.contains(&tile) {return None}
    }
    Some(b)
}

fn allowed(policy:&Policy)->bool{
    policy.direct && policy.grouped && policy.shared && policy.side_ports
        && policy.contact.is_none() && policy.compose.is_none() && policy.series.is_none()
        && policy.island_depth==0 && !policy.duplex
}

pub(in crate::synthesis) fn build(plan:&Plan,policy:&Policy,item:&str,qty:f64,choice:Choice)->Option<Block>{
    if !allowed(policy) || !(1..=MAX_COLUMNS).contains(&choice.columns) ||
        !(1..=2).contains(&choice.branch) || !(1..=2).contains(&choice.span) || !(0..=12).contains(&choice.space) || !(0..=3).contains(&choice.inset)
        || qty>data().belt_rate(item)+EPS || qty<=EPS {return None}
    let paths=chains::paths(plan,provider(plan,item)?,LAYERS);
    let path=paths.get(choice.path)?;
    if path.roots.len()>1 && choice.span!=1 {return None}
    let a=path.allocation(plan,qty,choice.columns,choice.span,choice.branch)?;
    block(plan,policy,path,&a,choice)
}

fn cover(b:&Block,plan:&Plan)->Option<usize>{
    let c=&b.cell;
    let (mut board,size,offset)=contact::staging(b)?;
    let count=board.entities.len();
    crate::towers::assign_compact(&mut board,size,&[],plan,std::slice::from_ref(c),&[offset],0).ok()?;
    Some(board.entities.len()-count)
}

pub(in crate::synthesis) fn search(plan:&Plan,policy:&Policy,item:&str,qty:f64)->Vec<(Choice,Block)>{
    let Some(step)=provider(plan,item)else{return vec![]};
    if !allowed(policy) || qty>data().belt_rate(item)+EPS || qty<=EPS {return vec![]}
    let mut result=vec![];
    for (j,path) in chains::paths(plan,step,LAYERS).into_iter().enumerate() {
        let Some(rows)=path.demand(plan,qty*0.5) else{continue};
        for branch in 1..=if path.path.len()>=2 {2}else{1} {
        let columns=rows.iter().enumerate().map(|(j,u)| {
            let count=if j==0 {1}else{branch};
            (u.work*count as f64/plan.processes[u.step].capacity(policy.towers)-EPS).ceil() as usize
        }).max().unwrap_or_default().max(1);
        for span in [2,1] {
            if span>1 && path.roots.len()!=1 {continue}
            if columns>MAX_COLUMNS {continue}
            let begin=columns.next_multiple_of(branch*span);
            if begin>MAX_COLUMNS {continue}
            'counts:for n in (begin..=(begin+4).min(MAX_COLUMNS)).step_by(span*branch) {
                let Some(a)=path.allocation(plan,qty,n,span,branch) else{continue};
                if a.units.iter().any(|u|u.work>plan.processes[u.step].capacity(policy.towers)+EPS){continue}
                for (space,inset) in [(3,0),(0,0),(6,0),(3,1),(0,1)] {
                    if path.roots.len()==2 && space>0 {continue}
                    for buried in [false,true] {
                        let choice=Choice{path:j,columns:n,span,space,inset,branch,copies:1,buried};
                        let Some(mut b)=block(plan,policy,&path,&a,choice) else{continue};
                        let Some(towers)=cover(&b,plan) else{continue};
                        b.details["towers"]=json!(towers);
                        result.push((choice,b));
                        break 'counts;
                    }
                }
            }
        }
    }
    }
    result.sort_by_key(|(_,b)|(crate::report::update_work(&b.cell.board),b.cell.size.area()));
    result
}

#[cfg(test)]
mod tests;

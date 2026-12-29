//! Re-solve a neighborhood in the original graph's coordinates. Every
//! placement is absolute, including previously selected substitutions.
//! Unrelated units are fixed, but there is no move order inside a region.
use super::domain::{anchor,Stats};
use super::finite::WIDTH;
use super::floor::{End,Floor,Placement,Prices,Proposal,Target};
use crate::{board::P,plan::Job};
use std::collections::{BTreeMap,BTreeSet};
mod edge;
mod translations;
pub(crate) mod displacement;

impl Floor {
    pub(super) fn installed(&self,seed:&Proposal)->Option<Vec<Placement>>{
        let mut by_id=seed.changes.iter().map(|m|(m.id,m)).collect::<BTreeMap<_,_>>();
        if by_id.len()!=seed.changes.len(){return None}
        let mut current=Vec::with_capacity(self.units.len());
        for unit in &self.units{
            let p=if let Some(change)=by_id.remove(&unit.id){
                let shape=unit.shapes.iter().position(|s|s.code==change.code)?;
                Placement{shape,at:change.at}
            }else if self.size!=P::default(){
                Placement{shape:0,at:unit.at}
            }else{return None};
            current.push(p);
        }
        by_id.is_empty().then_some(current)
    }

    pub(crate) fn refit(&self,job:&Job,seed:&Proposal,random:u32,stats:&mut Stats)->Vec<Proposal>{
        self.windows(job,seed,random,false,stats)
    }

    /// Every incumbent unit anchors one equal-size neighborhood. Moving
    /// producers across one another can change the ingress directions and
    /// reduce the routed envelope even when the number of rows is fixed.
    pub(crate) fn reconnect(&self,job:&Job,seed:&Proposal,stats:&mut Stats)->Vec<Proposal>{
        self.windows(job,seed,0,true,stats)
    }

    fn windows(&self,job:&Job,seed:&Proposal,random:u32,local_only:bool,stats:&mut Stats)->Vec<Proposal>{
        let Some(current)=self.installed(seed) else{return vec![]};
        if current.is_empty()||crate::fabric::check_grid(seed.size).is_err(){return vec![]}
        let n=current.len();
        let mut nets=vec![vec![];n];
        let mut priority=vec![0i64;n];
        for net in &self.nets {
            let End(i,a)=net.start;
            let from=self.pin(i,current[i],a);
            let dist=match net.to {
                Target::Peer(End(j,b))=>{
                    nets[i].push((a,j,b));
                    nets[j].push((b,i,a));
                    let dist=from.p.distance(self.pin(j,current[j],b).p);
                    priority[j]+=i64::from(dist)*i64::from(net.weight);
                    dist
                }
                Target::Input=>from.p.0,
                Target::Output=>seed.size.0-from.p.0-1,
                Target::Source(p)=>from.p.distance(p),
            };
            priority[i]+=i64::from(dist)*i64::from(net.weight);
        }
        let mut order=(0..n).collect::<Vec<_>>();
        order.sort_by_key(|&i|std::cmp::Reverse(priority[i]));
        let mut result=if !local_only && self.size==P::default() {
            self.boundary(job,seed.size,&current,random,stats)
        }else{vec![]};
        let mut seen=BTreeSet::new();
        let main=if seed.size.0>=seed.size.1 {P(1,0)} else {P(0,1)};
        let other=P(1,1)-main;
        let stretch=if random.is_multiple_of(2){main-other}else{other-main};
        let mut boxes=vec![P::default(),main,other,stretch];
        boxes.push(if random.is_multiple_of(3){P(1,1)}else{main+main});
        if local_only { boxes=vec![P::default();n]; }
        for (pass,cut) in boxes.into_iter().enumerate(){
            let size=seed.size-cut;
            if size.0<4||size.1<3||crate::fabric::check_grid(size).is_err(){continue}
            let offset=(random as usize).wrapping_add(pass);
            let root=order[offset%n];
            let mut open=BTreeSet::from([root]);
            for (i,p) in current.iter().enumerate(){
                let end=p.at+self.units[i].shapes[p.shape].size;
                if end.0>=size.0 || end.1>size.1 {open.insert(i);}
            }
            let starts=open.iter().copied().collect::<Vec<_>>();
            for i in starts{
                for &(_,j,_) in &nets[i]{open.insert(j);}
                // Nearby unrelated machines can block a simultaneous exchange.
                let s=self.units[i].shapes[current[i].shape].size;
                let home=current[i].at;
                let mut near=current.iter().enumerate().filter(|(j,_)|*j!=i)
                    .map(|(j,q)|{
                        let edge=q.at+self.units[j].shapes[q.shape].size;
                        let d=(q.at.0-home.0-s.0).max(home.0-edge.0).max(0)
                            +(q.at.1-home.1-s.1).max(home.1-edge.1).max(0);
                        (d,j)
                    }).collect::<Vec<_>>();
                near.sort_unstable();
                open.extend(near.into_iter().take(3).map(|(_,j)|j));
            }
            let mut options=vec![];
            for (i,&p) in current.iter().enumerate(){
                let u=&self.units[i];
                let old=&u.shapes[p.shape];
                let target=p.at-P(cut.0.max(0).min((p.at.0+old.size.0-size.0+1).max(0)),
                                  cut.1.max(0).min((p.at.1+old.size.1-size.1).max(0)));
                let mut choices=vec![p,Placement{at:target,..p},Placement{at:p.at-cut,..p}];
                if open.contains(&i){
                    let mut shapes=(0..u.shapes.len()).filter(|&j|j!=p.shape).collect::<Vec<_>>();
                    if !shapes.is_empty(){
                        let start=offset%shapes.len();
                        shapes.rotate_left(start);
                    }
                    shapes.insert(0,p.shape);
                    let mut proposals=Vec::new();
                    for shape in shapes {
                        let s=&u.shapes[shape];
                        let here=anchor(target,old.size,s.size);
                        let mut points=BTreeSet::from([here]);
                        for d in 0..4 {
                            for step in 1..=3{points.insert(here.step(d,step));}
                        }
                        for &(pin,j,end) in &nets[i]{
                            let peer=self.pin(j,current[j],end);
                            let origin=s.at(pin,P::default());
                            let touch=peer.p-origin.p;
                            // A direct butt joint and a one-tile connecting run
                            // are different legal contact patterns.
                            for d in [peer.d,peer.d^2,origin.d,origin.d^2]{
                                points.insert(touch.step(d,1));
                                points.insert(touch.step(d,2));
                            }
                            points.insert(P(here.0,touch.1));
                            points.insert(P(touch.0,here.1));
                            points.insert(anchor(current[j].at,self.units[j].shapes[current[j].shape].size,s.size));
                        }
                        for at in points {
                            let end=at+s.size;
                            if at.0<1||at.1<0||end.0>=size.0||end.1>size.1 {continue}
                            let length=nets[i].iter().map(|&(pin,j,q)|
                                s.at(pin,at).p.distance(self.pin(j,current[j],q).p) as i64).sum::<i64>();
                            let price=length*2 + i64::from(at.distance(here)) + i64::from(s.local_cost);
                            proposals.push((price,Placement{at,shape}));
                        }
                    }
                    proposals.sort_unstable();
                    let mut shapes=BTreeSet::new();
                    let mut diverse=Vec::new();
                    for (_,candidate) in proposals {
                        if shapes.insert(candidate.shape){choices.push(candidate)}else{diverse.push(candidate)}
                    }
                    choices.extend(diverse);
                }
                let mut unique=BTreeSet::new();
                choices.retain(|v|unique.insert(*v));
                choices.truncate(WIDTH);
                options.push(choices);
            }
            let prices=Prices{movement:if cut==P::default(){1}else{4},..Prices::new(job)};
            if let Some(region)=self.compile_from(size,options,prices,&[],Some(&current)){
                for p in self.solve_region(job,&region,stats) {
                    if seed.size==p.size && self.installed(&p).as_ref()==Some(&current){continue}
                    if seen.insert((p.size,p.changes.clone())){result.push(p);}
                }
            }
        }
        result
    }
}

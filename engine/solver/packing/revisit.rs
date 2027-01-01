//! Reopen a routed assignment. Rigid translations carry an entire connected
//! region to the new boundary, then sparse shapes interleave at their real
//! ports. A displaced producer can reattach on either side of its consumers.
use super::*;
use crate::solver::floor::Move;
use std::collections::BTreeMap;

struct Sequence(u64);
impl Sequence {
    fn pick(&mut self,n:usize)->usize{
        self.0=self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0>>32) as usize%n.max(1)
    }
}

impl Plane<'_>{
    fn can_place(&self,state:&Partial,size:P,i:usize,p:Placement)->bool{
        let s=&self.floor.units[i].shapes[p.shape];
        let end=p.at+s.size;
        if p.at.0<1 || p.at.1<0 || end.0>=size.0 || end.1>size.1{return false}
        // A raw input may be adjacent to a boundary loader. Its approach
        // cell is reserved even when it falls on the interface itself.
        let legal=|q:P| {
            let at=q+p.at;
            at.inside(size) && state.occupied[at.index(size.0)]==0
        };
        if !s.clear.iter().copied().all(legal)||!s.body.iter().copied().all(legal){return false}
        let cell=&self.cells[i][p.shape];
        !cell.wet || state.placements.iter().enumerate().all(|(j,previous)|{
            previous.is_none_or(|q|{
                let other=&self.cells[j][q.shape];
                !other.wet || !cell.mask.overlaps(&other.mask,q.at-p.at)
            })
        })
    }

    pub(super) fn service(&self,state:&Partial,size:P)->i64{
        let mut risk=0;
        for (i,p) in state.placements.iter().enumerate(){
            let Some(p)=p else{continue};
            let cell=&self.cells[i][p.shape];
            for &(n,ref sites) in &cell.clients {
                let mut seen=vec![];
                let mut free=0usize;
                for &offset in sites{
                    let q=p.at+offset;
                    if !q.inside(size){continue}
                    if state.beacons.contains(&q) {seen.push(q);}
                    else if state.pads[q.index(size.0)]==0 {free+=1;}
                }
                if seen.len()>=n {continue}
                for &offset in sites{
                    let q=p.at+offset;
                    if q.inside(size)&&state.pads[q.index(size.0)]==0
                        && seen.iter().all(|r|(q.0-r.0).abs()>=3||(q.1-r.1).abs()>=3){
                        seen.push(q);
                    }
                    if seen.len()>=n{break}
                }
                // A greedy set of disjoint 3x3 witnesses is only an estimate.
                risk+=i64::from(size.area())*n.saturating_sub(seen.len()) as i64
                    + 8*n.saturating_mul(3).saturating_sub(free) as i64;
            }
        }
        risk
    }

    fn compact_from(&self,current:&[Placement],size:P,shift:P,rng:&mut Sequence)->Option<Proposal>{
        let mut state=self.empty(size);
        let mut order=(0..current.len()).map(|i|{
            let shape=&self.floor.units[i].shapes[current[i].shape];
            let pressure=shape.body.len()+shape.beacon_load.iter().map(|s|s.2*9).sum::<usize>();
            (std::cmp::Reverse(pressure+rng.pick(pressure/2+1)),i)
        }).collect::<Vec<_>>();
        order.sort_unstable();
        let interchangeable:Vec<_>=order.iter().filter(|&&(_,i)|{
            let unit=&self.floor.units[i];
            unit.shapes.iter().any(|s|s.code/8!=unit.shapes[current[i].shape].code/8)
        }).map(|x|x.1).collect();
        let switch=interchangeable.get(rng.pick(interchangeable.len()+1)).copied();
        let mut changes=Vec::new();
        let mut cost=0;
        for (_,i) in order {
            let old=current[i];
            let u=&self.floor.units[i];
            let shape=&u.shapes[old.shape];
            let home=old.at-shift;
            let mut options=vec![];
            let mut forms=vec![old.shape];
            if switch==Some(i) || rng.pick(current.len())<3 {
                let start=rng.pick(u.shapes.len());
                for n in 0..u.shapes.len(){
                    let j=(start+n)%u.shapes.len();
                    if j!=old.shape {forms.push(j);}
                    if forms.len()>=6 {break}
                }
            }
            for &form in &forms {
                let s=&u.shapes[form];
                if s.size.0+2>size.0 ||s.size.1>size.1{continue}
                let target=super::super::domain::anchor(home,shape.size,s.size);
                let target=P(target.0.clamp(1,size.0-s.size.0-1),target.1.clamp(0,size.1-s.size.1));
                let radius=if Some(i)==switch || shape.body.len()<=shape.size.area() as usize/2 {3}else{1};
                for q in crate::board::square(target,2*radius+1){
                    let p=Placement{shape:form,at:q};
                    if !self.can_place(&state,size,i,p){continue}
                    let fee=if form==old.shape && switch==Some(i){60}else{0};
                    let score=self.estimate(&state,size,i,p)+i64::from(q.distance(target))*15+fee;
                    options.push((score,p));
                }
            }
            if options.is_empty() || rng.pick(current.len())==0 {
                // Pins on the other side of a neighboring unit can be far
                // from the projected location, especially across a folded bus.
                for edge in &self.incident[i]{
                    let Target::Peer(end)=edge.peer else{continue};
                    let Some(peer)=state.placements[end.0]else{continue};
                    let q=self.floor.pin(end.0,peer,end.1).p;
                    for &form in &forms {
                        let pin=u.shapes[form].at(edge.port,P::default());
                        for d in 0..4{
                            for gap in [2,4,8]{
                                let p=Placement{at:q.step(d,gap)-pin.p,shape:form};
                                if self.can_place(&state,size,i,p){
                                    options.push((self.estimate(&state,size,i,p),p));
                                }
                            }
                        }
                    }
                }
            }
            options.sort_unstable();
            let (fee,p)=*options.get(rng.pick(options.len().min(3)))?;
            cost+=fee;
            changes.push(Move{id:u.id,at:p.at,code:u.shapes[p.shape].code});
            state=self.extend(&state,size,i,p,cost);
        }
        changes.sort_unstable();
        Some(Proposal{size,changes,cost:cost+self.service(&state,size),pads:vec![]})
    }
}

impl Floor {
    pub(crate) fn revisit(&self,seed:&Proposal,random:u32,limit:usize)->Vec<Proposal>{
        if self.units.is_empty() || limit==0 || crate::fabric::check_grid(seed.size).is_err(){return vec![]}
        let previous=seed.changes.iter().map(|m|(m.id,m)).collect::<BTreeMap<_,_>>();
        let Some(layout)=self.units.iter().map(|u|{
            let m=previous.get(&u.id)?;
            let s=u.shapes.iter().position(|s|s.code==m.code)?;
            Some(Placement{at:m.at,shape:s})
        }).collect::<Option<Vec<_>>>()else{return vec![]};
        let plane=Plane::new(self);
        let left=layout.iter().map(|p|p.at.0-1).min().unwrap().max(0);
        let top=layout.iter().map(|p|p.at.1).min().unwrap().max(0);
        let mass:i32=self.units.iter().map(|u|u.shapes.iter().map(|s|s.body.len() as i32).min().unwrap()).sum();
        let slack=(seed.size.area()-mass).max(0);
        let mut proposals=vec![];
        let mut seen=BTreeSet::new();
        let mut rng=Sequence(u64::from(random)+1);
        for n in 0..limit.saturating_mul(24) {
            let step=1+(n/3)as i32;
            let dx=step%(1+(slack/seed.size.1).min(left+6));
            let dy=step%(1+(slack/seed.size.0).min(top+3));
            let cut=match n%3{0=>P(dx,0),1=>P(0,dy),_=>P(dx,dy)};
            let size=seed.size-cut;
            if size.0<3||size.1<1||size.area()<mass {continue}
            let shift=if n%2==0{P(left,top)}else{P(left.min(cut.0),top.min(cut.1))};
            if let Some(p)=plane.compact_from(&layout,size,shift,&mut rng){
                if seen.insert((size,p.changes.clone())) {proposals.push(p);}
            }
        }
        proposals.sort_by_key(|p|i64::from(p.size.area())*2+p.cost);
        proposals
    }
}

//! Price an additional raw pickup by the extra reach needed from a compatible
//! supply corridor. Contact positions are provisional until the capacity and
//! directed path solvers have selected the complete supply network.
use super::*;
use crate::board::Pin;
use crate::solver::floor::Shape;
use std::collections::BTreeMap;

fn relaxed(floor:&Floor,rows:bool)->Floor {
    let mut other=floor.clone();
    for u in &mut other.units{
        let mut offered=Vec::new();
        for shape in &mut u.shapes{
            let mut guards=shape.fixed_clearances();
            for (p,load) in shape.inputs.iter().zip(&shape.intake){
                if load.is_none() || p.arrivals!=0 || shape.inputs.iter().any(|q|q.p==p.p && q.d==p.d^2){continue;}
                if let Some(i)=guards.iter().position(|&q|q==p.before()){guards.swap_remove(i);}
            }
            shape.clear=guards;
            if rows{
                for contacts in &shape.pickup_rows{
                    let mut rest=shape.clone();
                    rest.clear.extend_from_slice(contacts);
                    rest.local_cost-=2*contacts.len()as i32;
                    offered.push(rest);
                }
            }
        }
        u.shapes.extend(offered);
    }
    other
}

type Taps=BTreeMap<usize,Vec<(P,f64)>>;

fn record(taps:&mut Taps,s:&Shape,at:P){
    for (p,belt) in s.inputs.iter().zip(&s.intake){
        if let Some((item,qty))=*belt {
            taps.entry(item).or_default().push((p.p+at,qty));
        }
    }
}

fn reach(taps:&Taps,s:&Shape,id:usize,at:P)->i32 {
    let p=s.inputs[id].p+at;
    let Some((item,qty))=s.intake[id]else{return p.0;};
    let mut span=p.0;
    let mut consider=|q:P,rate:f64|{
        if qty+rate<=1.+crate::plan::EPS {
            span=span.min((p.0-q.0).max(0)+(p.1-q.1).abs());
        }
    };
    if let Some(existing)=taps.get(&item){for &(q,rate) in existing {consider(q,rate);}}
    for (j,other) in s.intake[..id].iter().enumerate(){
        if let Some((k,r))=*other{
            if item==k{consider(s.inputs[j].p+at,r);}
        }
    }
    span
}

fn connection(a:Pin,b:Pin)->i32 {
    if a.next()==b.p {return i32::from(a.d!=b.d);}
    if a.next()==b.before(){return 1;}
    let length=a.p.distance(b.p);
    (wire(a,b)+3*length)/4
}

impl Model<'_> {
    fn connections(&self,s:&Layout)->Taps {
        let mut taps=BTreeMap::new();
        for (i,p) in s.picks.iter().enumerate(){
            if let Some(pos)=p {record(&mut taps,&self.floor.units[i].shapes[pos.shape],pos.at);}
        }
        taps
    }
    fn planned(&self,i:usize,p:Placement,s:&Layout,taps:&Taps,home:Placement,phase:usize)->i64{
        let shape=&self.floor.units[i].shapes[p.shape];
        let parent=&self.floor.units[i].shapes[home.shape];
        let shift=crate::solver::domain::anchor(home.at,parent.size,shape.size);
        let mass=parent.body.len() as i32;
        let step=(mass/12).clamp(1,4);
        let motion=if phase%3==0 {1} else {step};
        let mut price=shape.local_cost+motion*p.at.distance(shift);
        for (pin,load) in shape.inputs.iter().zip(&shape.intake) {
            if load.is_some() && !(pin.before()+p.at).inside(s.rows.dimensions()) {
                price+=if shape.intake.iter().flatten().count()>1{0}else{4};
            }
        }
        for link in &self.links[i]{
            let pin=shape.at(link.port,p.at);
            let length=match link.peer{
                Target::Input=>match link.port{
                    Port::In(j)=>reach(taps,shape,j,p.at),
                    _=>pin.p.0,
                },
                Target::Source(a)=>a.distance(pin.p),
                Target::Output=>0,
                Target::Peer(z)=>{
                    let Some(other)=s.picks[z.0] else{continue;};
                    let q=self.floor.pin(z.0,other,z.1);
                    let (a,b)=if link.incoming{(q,pin)}else{(pin,q)};
                    let peer=&self.floor.units[z.0].shapes[other.shape];
                    let shared=!link.incoming && peer.inputs.iter().filter(|r|r.p+other.at==q.p).count()>1;
                    if shared{
                        let competition=peer.inputs.iter().filter(|r|r.before()+other.at==b.before()).count();
                        if competition>1 && a.next()==b.before(){price+=12;}
                        let axial=a.p.0==b.p.0 || a.p.1==b.p.1;
                        if !axial{price+=6;}
                        if let Some(r)=peer.inputs.iter().find(|r|r.p+other.at==q.p && r.d!=q.d){
                            let opposite=r.shift(other.at);
                            (a.p.distance(b.p)+connection(a,b).min(connection(a,opposite)))/2
                        }else{connection(a,b)}
                    }else{connection(a,b)}
                }
            };
            let scale=if matches!(link.peer,Target::Input){
                if mass>32{2}else{1}
            }else{3+(phase%2)as i32};
            price+=scale*length;
        }
        s.score+i64::from(price)
    }
    fn core(&self,current:&[Placement],size:P,phase:usize)->Option<Layout>{
        let mut core=Layout{rows:Grid::new(size),picks:vec![None;current.len()],score:0};
        let mut exits=self.exits.clone();
        exits.sort_by_key(|&i|current[i].at.1);
        if phase%4==3{exits.reverse();}
        let mut y=0;
        for (index,i) in exits.into_iter().enumerate(){
            let shape=current[i].shape;
            let s=&self.floor.units[i].shapes[shape];
            let mask=&self.masks[i][shape];
            let edge=s.outputs.iter().map(|p|p.p.0+1).max().unwrap_or(s.size.0);
            let setback=match phase%4{
                0|1=>(s.size.0-edge).min(1),
                2=>0,
                _=>i32::from(index!=0),
            };
            let x=size.0-1-s.size.0-setback;
            let at=P(x,y);
            let mut fits=false;
            mask.positions(&core.rows,false,0,|p|fits|=p==at);
            if !fits{return None;}
            mask.reserve(&mut core.rows,at,false);
            core.picks[i]=Some(Placement{at,shape});
            y+=s.size.1;
        }
        Some(core)
    }

    fn serve(&self,current:&[Placement],size:P,phase:usize,width:usize)->Vec<Proposal>{
        let Some(core)=self.core(current,size,phase)else{return vec![];};
        let mut waiting=(0..current.len()).filter(|&i|core.picks[i].is_none()).collect::<Vec<_>>();
        let mut beam=vec![core];
        let aisle=1;
        while !waiting.is_empty(){
            let key=|i:usize|{
                let shapes=&self.floor.units[i].shapes;
                let joined=self.links[i].iter().filter(|l|matches!(l.peer,Target::Peer(z) if beam[0].picks[z.0].is_some())).count();
                let mass=shapes.iter().map(|s|s.body.len()).min().unwrap_or(0);
                let d=if phase%3==0{4}else{10};
                let service=shapes.iter().flat_map(|s|s.pickup_rows.iter()).map(Vec::len).max().unwrap_or(0);
                mass+d*joined+service*4
            };
            let i=waiting.remove((0..waiting.len()).max_by_key(|&j|key(waiting[j])).unwrap());
            let mut trials=Vec::new();
            for (parent,state) in beam.iter().enumerate(){
                let mut local=Vec::new();
                let taps=self.connections(state);
                for (shape,mask) in self.masks[i].iter().enumerate(){
                    let old=&self.floor.units[i].shapes[current[i].shape];
                    let q=&self.floor.units[i].shapes[shape];
                    let origin=crate::solver::domain::anchor(current[i].at,old.size,q.size);
                    let radius=old.size.0.max(old.size.1);
                    mask.positions(&state.rows,false,aisle,|at|{
                        if at.distance(origin)>radius+2{return;}
                        let p=Placement{at,shape};
                        let score=self.planned(i,p,state,&taps,current[i],phase);
                        local.push((score,parent,p));
                    });
                }
                local.sort_unstable();
                let mut places=BTreeSet::new();
                let mut kept=0;
                for (position,option) in local.into_iter().enumerate(){
                    if !places.insert(option.2.at) && position>2{continue;}
                    trials.push(option);
                    kept+=1;
                    if kept>=width{break;}
                }
            }
            trials.sort_unstable();
            let mut next=Vec::new();
            let mut sites=BTreeMap::new();
            let mut deferred=Vec::new();
            let extend=|score,parent:usize,p:Placement|{
                let mut draft=beam[parent].clone();
                self.masks[i][p.shape].reserve(&mut draft.rows,p.at,false);
                if waiting.iter().any(|&u|!self.masks[u].iter().any(|m|m.fits(&draft.rows,aisle))){return None;}
                draft.picks[i]=Some(p);
                draft.score=score;
                Some(draft)
            };
            for (score,parent,p) in trials{
                let count=sites.entry(p).or_insert(0);
                if *count>=width.isqrt(){deferred.push((score,parent,p));continue;}
                if let Some(choice)=extend(score,parent,p){
                    *count+=1;
                    next.push(choice);
                    if next.len()>=width{break;}
                }
            }
            for (score,parent,p) in deferred{
                if next.len()>=width{break;}
                if let Some(choice)=extend(score,parent,p){next.push(choice);}
            }
            if next.is_empty(){return vec![];}
            next.sort_by_key(|q|q.score);
            beam=next;
        }
        beam.into_iter().map(|state|{
            let changes=state.picks.into_iter().enumerate().map(|(i,p)|{
                let q=p.unwrap();
                let u=&self.floor.units[i];
                Move{id:u.id,code:u.shapes[q.shape].code,at:q.at}
            }).collect();
            Proposal{size,changes,cost:state.score,pads:vec![]}
        }).collect()
    }
}

pub(crate) fn supply_layouts(f:&Floor,start:&Proposal,round:usize,limit:usize)->Vec<Proposal>{
    if !f.global_window() || limit==0 || !start.pads.is_empty()
        || f.units.iter().any(|u|!u.shapes[0].wet.is_empty() || !u.shapes[0].pipes.is_empty()){return vec![];}
    let Some(current)=f.installed(start)else{return vec![];};
    let open=relaxed(f,true);
    let model=Model::new(&open,false);
    if model.exits.is_empty() || model.exits.len()==f.units.len(){return vec![];}
    let height=model.exits.iter().map(|&i|open.units[i].shapes[current[i].shape].size.1).sum::<i32>();
    if height>start.size.1{return vec![];}
    let mut output=Vec::new();
    let mut seen=BTreeSet::new();
    let beam=(512/f.units.len()).clamp(8,64);
    for delta in [1,0,2]{
        let size=P(start.size.0-delta,height);
        if crate::fabric::check_grid(size).is_err(){continue;}
        let mut projected=current.clone();
        if round%4!=3{
            for (i,home) in projected.iter_mut().enumerate(){
                let s=&open.units[i].shapes[home.shape];
                let shift=if round%2==0{1}else{2};
                if home.at.1*2+s.size.1>=start.size.1 || home.at.1>0 && shift==2 {
                    home.at.1-=start.size.1-size.1;
                }
            }
        }
        let mut samples=model.serve(&projected,size,round,beam);
        for (i,p) in samples.drain(..).enumerate(){
            if seen.insert(p.changes.clone()){output.push((i,p));}
        }
    }
    output.sort_by_key(|(i,p)|(*i,p.size.area(),p.cost));
    output.into_iter().take(limit).map(|(_,v)|v).collect()
}

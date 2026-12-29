//! Reopen the transport graph around a production assignment. Units, their
//! port clearances and witnessed beacon sites share one displacement domain.
//! Junctions, source allocation, copper and paths are rebuilt on admission.
use super::*;
use crate::solver::floor::{End, Floor, Move, Port, Proposal, Target};
use super::profile::{Pin as Span, Profile};

#[derive(Clone)]
struct Field<'a> {
    floor:&'a Floor,
    size:P,
    at:Vec<P>,
    pads:Vec<P>,
}

#[derive(Clone, Copy)]
struct Policy {
    radius:i32,
    keep:i32,
    friction:i64,
    boundary:i64,
}

impl<'a> Field<'a> {
    fn new(floor:&'a Floor,pads:&[P])->Self {
        let mut taken=BTreeSet::new();
        for u in &floor.units {
            let s=&u.shapes[0];
            taken.extend(s.body.iter().chain(&s.clear).map(|&p|p+u.at));
        }
        let mut anchors=vec![];
        for &p in pads {
            if square(p,3).all(|q| q.inside(floor.size) && q.0>=1 && q.0<floor.size.0-1 && !taken.contains(&q)) {
                anchors.push(p);
                taken.extend(square(p,3));
            }
        }
        Self { floor, size:floor.size, at:floor.units.iter().map(|v|v.at).collect(), pads:anchors }
    }

    fn point(&self,End(i,port):End)->P {
        let pin=self.floor.units[i].shapes[0].at(port,self.at[i]);
        match port {
            Port::In(_) => pin.before(),
            Port::Out(_) => pin.next(),
            Port::Pipe(_) => pin.p,
        }
    }

    fn lines(&self,g:&mut Cut,axis:Axis,size:P) {
        for n in &self.floor.nets {
            let i=n.start.0;
            let start=self.point(n.start);
            let a=axis.along(start);
            let z=match n.to {
                Target::Peer(end)=>(Some(end.0),axis.along(self.point(end))),
                Target::Input if axis==Axis::X=>(None,1),
                Target::Output if axis==Axis::X=>(None,size.0-2),
                Target::Source(p)=>(None,axis.along(p)),
                _=>continue,
            };
            g.net(&[(Some(i),a),z],i64::from(n.weight.max(1))*4);
        }
    }

    fn coverage(&self,axis:Axis,g:&mut Cut) {
        for (i,u) in self.floor.units.iter().enumerate() {
            for &(center,side,_) in &u.shapes[0].beacon_load {
                let lo=self.at[i]+center-P(side/2+4,side/2+4);
                for (k,&q) in self.pads.iter().enumerate() {
                    if (q-lo).inside(P(side+8,side+8)) {
                        let j=k+self.at.len();
                        let d=axis.along(q-lo);
                        g.separate(i,j,d);
                        g.separate(j,i,side+7-d);
                    }
                }
            }
        }
        let sites=self.pads.iter().enumerate().map(|(i,&p)|(p,i+self.at.len())).collect::<BTreeMap<_,_>>();
        for (&p,&i) in &sites {
            for d in [E,S] {
                if let Some(&j)=sites.get(&p.step(d,3)) {
                    g.net(&[(Some(i),0),(Some(j),0)],18);
                }
            }
        }
    }

    fn shift(&mut self,axis:Axis,shrink:i32,policy:Policy)->Option<()> {
        let size=self.size-axis.delta(shrink);
        let limit=axis.along(size);
        let edge=i32::from(axis==Axis::X);
        let count=self.at.len()+self.pads.len();
        let mut body=vec![vec![];axis.other(size) as usize];
        let mut rows=BTreeMap::<i32,Vec<(i32,usize,bool)>>::new();
        let mut add=|p:P,i:usize,hard:bool| {
            let (x,y)=(axis.along(p),axis.other(p));
            rows.entry(y).or_default().push((x,i,hard));
            if hard {
                body.get_mut(usize::try_from(y).ok()?)?.push(Span{group:i,left:x,right:x});
            }
            Some(())
        };
        for (i,u) in self.floor.units.iter().enumerate() {
            let s=&u.shapes[0];
            for &p in &s.body { add(p+self.at[i],i,true)?; }
            for &q in &s.clear { add(q+self.at[i],i,false)?; }
        }
        for (j,&site) in self.pads.iter().enumerate() {
            for p in square(site,3){add(p,j+self.at.len(),true)?;}
        }
        let profile=Profile::from_rows(body,0);
        let r=policy.radius;
        let mut g=Cut::new(count+profile.variables(),r);
        profile.constrain(&mut g,count,r,false,policy.boundary)?;
        let mut order=BTreeMap::<(usize,usize),i32>::new();
        for row in rows.values_mut() {
            row.sort_unstable();
            row.dedup();
            // Two launch cells can be shared. A body must remain clear of
            // all preceding launch cells until the next solid barrier.
            let mut previous=None;
            let mut clear=Vec::new();
            for &(x,i,hard) in row.iter() {
                let mut price=|(a,j):(i32,usize)| {
                    if i!=j {
                        let gap=x-a-1;
                        if gap>=0 {
                            let keep=if i<self.at.len() && j<self.at.len(){policy.keep.min(gap)}else{0};
                            let slack=order.entry((j,i)).or_insert(i32::MAX);
                            *slack=(*slack).min(gap-keep);
                        }
                    }
                };
                if let Some(last)=previous{price(last)}
                if hard {
                    for q in clear.drain(..){price(q);}
                    previous=Some((x,i));
                } else {
                    clear.push((x,i));
                }
            }
        }
        for ((a,z),gap) in order {g.separate(a,z,gap);}
        for (i,u) in self.floor.units.iter().enumerate() {
            let s=&u.shapes[0];
            let a=axis.along(self.at[i]);
            let z=a+axis.along(s.size);
            let l=(a-edge).max(0);
            let h=(axis.along(self.size)-edge-z).max(0);
            let left=if axis==Axis::X {2} else {1};
            let right=if axis==Axis::X {3} else {1};
            let lo=edge-a+l.min(left.min(policy.keep+1));
            let hi=limit-edge-z-h.min(right.min(policy.keep+1));
            g.restrict(i,lo,hi);
            g.net(&[(Some(i),0),(None,0)],policy.friction);
        }
        for (k,&p) in self.pads.iter().enumerate() {
            let i=k+self.at.len();
            let x=axis.along(p);
            g.restrict(i,edge+1-x,limit-edge-2-x);
            g.net(&[(Some(i),0),(None,0)],1);
        }
        self.coverage(axis,&mut g);
        self.lines(&mut g,axis,size);
        let delta=g.solve()?;
        for (p,d) in self.at.iter_mut().chain(&mut self.pads).zip(delta) {
            *p=*p+axis.delta(d);
        }
        self.size=size;
        Some(())
    }

    fn finish(self)->Proposal {
        let mut cost=0i64;
        for n in &self.floor.nets {
            let a=self.point(n.start);
            let distance=match n.to {
                Target::Peer(z)=>a.distance(self.point(z)),
                Target::Source(z)=>a.distance(z),
                Target::Input=>a.0,
                Target::Output=>self.size.0-a.0,
            };
            cost+=i64::from(distance)*i64::from(n.weight);
        }
        let changes=self.floor.units.iter().zip(self.at).filter_map(|(u,p)|{
            (p!=u.at).then_some(Move{id:u.id,code:0,at:p})
        }).collect();
        Proposal {size:self.size,changes,cost,pads:self.pads}
    }
}

pub(crate) fn proposals(floor:&Floor,pads:&[P],round:usize)->Vec<Proposal> {
    if floor.units.is_empty() || floor.size.0<8 || floor.size.1<6 {return vec![];}
    let template=Field::new(floor,pads);
    let policies=[
        Policy{radius:4,keep:1,friction:40,boundary:3},
        Policy{radius:6,keep:1,friction:12,boundary:8},
        Policy{radius:4,keep:0,friction:80,boundary:1},
        Policy{radius:9,keep:0,friction:8,boundary:4},
    ];
    let mut result=Vec::new();
    let mut seen=BTreeSet::new();
    for (n,policy) in policies.into_iter().enumerate() {
        let steps=if policy.keep==0 {[4,2,1,0]}else{[3,2,1,0]};
        let order=if (n+round).is_multiple_of(2){[Axis::X,Axis::Y]}else{[Axis::Y,Axis::X]};
        for axis in order {
            let mut count=0;
            for step in steps {
                let mut panel=template.clone();
                if panel.shift(axis,step,policy).is_none(){continue}
                let mut retain=|field:Field| {
                    let p=field.finish();
                    if (p.size!=floor.size || !p.changes.is_empty()) && seen.insert((p.size,p.changes.clone())) {
                        result.push(p);
                    }
                };
                retain(panel.clone());
                if count==0 || step==0 {
                    let other=if axis==Axis::X {Axis::Y} else {Axis::X};
                    if panel.shift(other,step.min(1),policy).is_some() {
                        retain(panel);
                    }
                }
                count+=1;
                if count>=2 && step>0 {break}
            }
        }
    }
    result
}

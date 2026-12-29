//! A one-tile contraction assigns each rigid unit to its old site or to
//! the adjacent site. Boundary exclusions are unary clauses and every
//! pairwise collision forbids a pair of choices. Surface launch claims are
//! rebuilt by placement and routing, so a provisional guard is not a body.
use super::*;
use crate::solver::floor::{Footprint,Move};

#[derive(Default,serde::Serialize)]
pub(crate) struct Census {
    units:usize,
    pub count:[usize;2],
    pub truncated:[bool;2],
    pub fixed_conflicts:[usize;2],
}

struct Contraction<'a> {
    floor:&'a Floor,
    current:&'a [Placement],
    sites:Vec<[P;2]>,
    fixed:&'a [Footprint],
    size:P,
    implications:Vec<Vec<usize>>,
}

impl Contraction<'_> {
    fn force(&self, choices:&mut [u8],literal:usize)->bool {
        let mut stack=vec![literal];
        while let Some(v)=stack.pop(){
            let slot=&mut choices[v/2];
            let value=(v%2) as u8;
            if *slot!=2 {
                if *slot!=value {return false;}
                continue;
            }
            *slot=value;
            stack.extend(self.implications[v].iter().copied());
        }
        true
    }

    fn placement(&self,i:usize,bits:&[u8])->Placement{
        Placement{at:self.sites[i][bits[i]as usize],shape:self.current[i].shape}
    }

    fn obstructed(&self,bits:&[u8])->bool {
        for (i,mask) in self.fixed.iter().enumerate() {
            let at=self.placement(i,bits);
            if !mask.fits_boundary(at.at,&self.floor.units[i].shapes[at.shape],self.size){return true;}
            for (j,other) in self.fixed[..i].iter().enumerate(){
                if mask.overlaps(other,self.placement(j,bits).at-at.at){return true;}
            }
        }
        false
    }

    fn result(&self,bits:&[u8])->Proposal{
        let pin=|i,port|self.floor.pin(i,self.placement(i,bits),port).p;
        let mut cost=0;
        for net in &self.floor.nets {
            let End(i,a)=net.start;
            let from=pin(i,a);
            let length=match net.to {
                Target::Peer(End(j,z))=>from.distance(pin(j,z)),
                Target::Input=>from.0,
                Target::Output=>self.size.0-1-from.0,
                Target::Source(p)=>from.distance(p),
            };
            cost+=i64::from(length)*i64::from(net.weight);
        }
        Proposal{size:self.size,cost,changes:self.floor.units.iter().enumerate().map(|(i,u)|{
            let p=self.placement(i,bits);
            Move{id:u.id,code:u.shapes[p.shape].code,at:p.at}
        }).collect(),pads:vec![]}
    }
}

impl Floor {
    pub(crate) fn translations(&self,seed:&Proposal,limit:usize)->(Census,Vec<Proposal>){
        let n=self.units.len();
        let mut log=Census{units:n,..Census::default()};
        let mut out=vec![];
        if self.size!=P::default() || !seed.pads.is_empty() || n==0 {
            return (log,out);
        }
        let Some(base)=self.installed(seed)else{return(log,out)};
        let shapes=base.iter().enumerate().map(|(i,p)|&self.units[i].shapes[p.shape]).collect::<Vec<_>>();
        let masks=shapes.iter().map(|s|Footprint::with_clearances(s,&[])).collect::<Vec<_>>();
        let fixed=shapes.iter().map(|s|Footprint::new(s)).collect::<Vec<_>>();
        'axes: for (axis,step) in [P(1,0),P(0,1)].into_iter().enumerate(){
            let size=seed.size-step;
            if crate::fabric::check_grid(size).is_err(){continue;}
            let mut solver=Contraction{
                floor:self,current:&base,fixed:&fixed,size,implications:vec![vec![];2*n],
                sites:base.iter().map(|p|[p.at,p.at-step]).collect(),
            };
            let mut forced=Vec::new();
            for i in 0..n {
                for a in 0..2 {
                    let p=solver.sites[i][a];
                    let literal=2*i+a;
                    if !masks[i].fits_boundary(p,shapes[i],size) {
                        forced.push(literal^1);
                        continue;
                    }
                    for (j,other) in masks[..i].iter().enumerate(){
                        for b in 0..2 {
                            if masks[i].overlaps(other,solver.sites[j][b]-p) {
                                solver.implications[literal].push((2*j+b)^1);
                                solver.implications[2*j+b].push(literal^1);
                            }
                        }
                    }
                }
            }
            let mut state=vec![2;n];
            for literal in forced {
                if !solver.force(&mut state,literal){continue 'axes;}
            }
            let mut pending=vec![state];
            while let Some(bits)=pending.pop() {
                if let Some(i)=(0..n).filter(|&i|bits[i]==2).max_by_key(|&i|{
                    solver.implications[2*i].len()+solver.implications[2*i+1].len()
                }){
                    for a in [1,0]{
                        let mut child=bits.clone();
                        if solver.force(&mut child,2*i+a){pending.push(child);}
                    }
                }else{
                    if log.count[axis]>=limit {log.truncated[axis]=true;break;}
                    log.count[axis]+=1;
                    log.fixed_conflicts[axis]+=usize::from(solver.obstructed(&bits));
                    out.push(solver.result(&bits));
                }
            }
        }
        (log,out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::floor::{Unit,Shape};

    #[test]
    fn translated_placements_match_direct_tile_enumeration(){
        let size=P(5,4);
        let inside=crate::board::rect(P(1,0),size-P(1,0)).filter(|p|p.1!=2).collect::<Vec<_>>();
        for cells in 1usize..1<<inside.len(){
            let points=inside.iter().enumerate().filter(|(i,_)|cells&(1<<i)!=0).map(|(_,p)|*p).collect::<Vec<_>>();
            let units=points.iter().enumerate().map(|(id,&at)|Unit{
                id,at,shapes:vec![Shape{body:vec![P(0,0)],size:P(1,1),clear:vec![P(0,1)],..Shape::default()}]
            }).collect();
            let floor=Floor{size:P::default(),units,nets:vec![]};
            let changes=points.iter().enumerate().map(|(id,&at)|Move{id,code:0,at}).collect();
            let seed=Proposal{size,cost:0,changes,pads:vec![]};
            let (log,out)=floor.translations(&seed,512);
            assert_eq!(log.truncated,[false,false]);
            let (limited,samples)=floor.translations(&seed,1);
            assert_eq!(limited.truncated,log.count.map(|n|n>1));
            assert_eq!(samples.len(),log.count.map(|n|n.min(1)).iter().sum::<usize>());
            let mut expected=BTreeSet::new();
            for step in [P(1,0),P(0,1)] {
                let limit=size-step;
                for bits in 0..1usize<<points.len() {
                    let positions=points.iter().enumerate().map(|(i,&p)|if bits&(1<<i)==0{p}else{p-step}).collect::<Vec<_>>();
                    if positions.iter().all(|&p|p.inside(limit)&&p.0>0&&p.0<limit.0-1)
                        &&positions.iter().collect::<BTreeSet<_>>().len()==points.len(){
                        expected.insert((limit,positions));
                    }
                }
            }
            let found=out.iter().map(|p|(p.size,p.changes.iter().map(|m|m.at).collect::<Vec<_>>())).collect::<BTreeSet<_>>();
            assert_eq!(found.len(),out.len());
            assert_eq!(found,expected);
        }
    }
}

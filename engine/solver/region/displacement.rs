//! A change in both dimensions is one finite-domain decision. The endpoints
//! can be routed even when no intermediate rectangle admits the same paths.
use super::*;
use crate::solver::floor::Unit;

#[derive(Clone,Copy)]
pub(crate) struct Window {
    pub shrink:P,
    pub drift:P,
    pub movement:i32,
}

impl Window {
    pub fn valid(&self)->bool{
        let axes=[(self.shrink.0,self.drift.0),(self.shrink.1,self.drift.1)];
        if axes.iter().any(|&(d,r)|r<0 || r>=WIDTH as i32 || d.unsigned_abs()>=WIDTH as u32) {return false;}
        axes.iter().map(|&(d,r)|(1+d.abs()+2*r)as usize).product::<usize>()<=WIDTH
    }

    fn choices(&self,home:Placement)->Vec<Placement> {
        let P(x,y)=self.shrink;
        let lo=home.at-P(x.max(0),y.max(0))-self.drift;
        let hi=home.at-P(x.min(0),y.min(0))+self.drift+P(1,1);
        crate::board::rect(lo,hi).map(|at|Placement{shape:0,at}).collect()
    }
}

#[derive(Default,serde::Serialize)]
pub(crate) struct Counts {
    domains:Vec<usize>,
    nodes:usize,
    pruned:usize,
    pub exhausted:bool,
    retained:usize,
    limit:usize,
}

pub(crate) struct Rigid {
    floor:Floor,
    base:Vec<Placement>,
    size:P,
}

impl Rigid {
    pub fn new(floor:&Floor,start:&Proposal)->Option<Self>{
        if floor.size!=P::default() || !start.pads.is_empty() || floor.units.is_empty(){return None;}
        let mut base=floor.installed(start)?;
        let units=floor.units.iter().zip(&mut base).map(|(u,p)|{
            let mut selected=u.shapes[p.shape].clone();
            // Only occupied cells and open pipe contacts are immutable here.
            // The contact router must verify every released approach again.
            selected.clear.clear();
            p.shape=0;
            Unit{id:u.id,at:p.at,shapes:vec![selected]}
        }).collect();
        Some(Self{base,size:start.size,floor:Floor{size:P::default(),units,nets:floor.nets.clone()}})
    }

    pub fn solve(&self,job:&Job,window:Window,count:usize,budget:usize)->(Counts,Vec<Proposal>){
        let mut stats=Counts{limit:count,exhausted:true,..Counts::default()};
        if !window.valid(){return (stats,vec![]);}
        let size=self.size-window.shrink;
        if crate::fabric::check_grid(size).is_err(){return (stats,vec![]);}
        let domains=self.base.iter().map(|&home|window.choices(home)).collect();
        let mut prices=Prices::new(job);
        prices.movement=window.movement;
        let Some(region)=self.floor.compile_from(size,domains,prices,&[],Some(&self.base))else{return (stats,vec![]);};
        stats.domains=region.domains.iter().map(Vec::len).collect();
        let result=region.problem.project(count,budget,region.domains.len());
        stats.nodes=result.visited;
        stats.pruned=result.pruned;
        stats.exhausted=result.exhausted;
        stats.retained=result.ranked.len();
        let proposals=result.ranked.into_iter().map(|s|self.floor.decode(&region,&s.values,s.cost)).collect();
        (stats,proposals)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::solver::floor::{Move,Shape};

    #[test]
    fn coordinated_motion_matches_cartesian_product_on_small_rectangles(){
        let job=Job::parse(r#"{"spm":1}"#).unwrap();
        let positions=[P(1,1),P(3,1),P(4,3)];
        let units=positions.into_iter().enumerate().map(|(id,at)|Unit{
            id,at,shapes:vec![Shape{code:(id+1)as u8,size:P(1,1),body:vec![P(0,0)],clear:vec![P(1,0)],..Shape::default()}]
        }).collect();
        let floor=Floor{size:P::default(),units,nets:vec![]};
        let changes=positions.into_iter().enumerate().map(|(id,at)|Move{id,at,code:(id+1)as u8}).collect();
        let start=Proposal{changes,size:P(6,5),cost:0,pads:vec![]};
        let model=Rigid::new(&floor,&start).unwrap();
        for (shrink,drift) in [(P(1,1),P(0,0)),(P(2,0),P(0,1)),(P(1,-1),P(1,0)),(P(0,2),P(0,0))] {
            let window=Window{shrink,drift,movement:1};
            let (info,proposals)=model.solve(&job,window,4096,100000);
            assert!(info.exhausted);
            let found=proposals.iter().map(|p|p.changes.iter().map(|m|{
                assert_eq!(m.code as usize,m.id+1);
                m.at
            }).collect::<Vec<_>>()).collect::<BTreeSet<_>>();
            let size=start.size-shrink;
            let mut all=vec![vec![]];
            for p in positions {
                let mut next=vec![];
                for q in crate::board::rect(P(1,0),size-P(1,0)){
                    let P(dx,dy)=q-p;
                    if !(-shrink.0.max(0)-drift.0..=-shrink.0.min(0)+drift.0).contains(&dx)
                        || !(-shrink.1.max(0)-drift.1..=-shrink.1.min(0)+drift.1).contains(&dy){continue;}
                    for v in &all{
                        if !v.contains(&q) {let mut u=v.clone();u.push(q);next.push(u);}
                    }
                }
                all=next;
            }
            assert_eq!(found,all.into_iter().collect());
        }
    }

    #[test]
    fn window_reports_domain_overflow_before_compilation(){
        assert!(Window{shrink:P(1,1),drift:P(3,3),movement:0}.valid());
        assert!(!Window{shrink:P(2,1),drift:P(3,3),movement:0}.valid());
        assert!(!Window{shrink:P(i32::MIN,0),drift:P(0,0),movement:0}.valid());
    }
}

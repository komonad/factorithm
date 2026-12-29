//! Release the perimeter occupied by output banks. The height of a feasible
//! envelope bounds each individual footprint, not the sum of their heights.
use super::*;
use crate::fabric::GRID_TILES;

impl Model<'_> {
    fn open_sizes(&self, job:&Job, bound:i64, round:usize, limit:usize)->Vec<P> {
        let mut spans=Vec::new();
        let total=self.masks.iter().map(|poses|poses.iter().map(|m|i64::from(m.body_area)).min().unwrap_or(0)).sum::<i64>();
        if total<=0 || total>bound || total>GRID_TILES || limit==0{return spans;}
        let min_h=self.masks.iter().filter_map(|poses|poses.iter().map(|m|m.size.1).min()).max().unwrap_or(3).max(3);
        let min_w=self.masks.iter().filter_map(|poses|poses.iter().map(|m|m.body_size.0).min()).max().unwrap_or(1).max(1);
        // Once the vertical projections are disjoint, extra empty rows can
        // affect routing but cannot make a missing body placement possible.
        let span:i64=self.masks.iter().map(|poses|i64::from(poses.iter().map(|m|m.size.1).max().unwrap_or(0))).sum();
        let max_h=job.max_interface.unwrap_or(i32::MAX).min(span.min(GRID_TILES) as i32).min((GRID_TILES / (2+i64::from(min_w))).min(bound/i64::from(min_w)) as i32);
        if min_h>max_h{return spans;}
        // A port may occupy either boundary column. A solid cell may not.
        let max_span:i64=self.masks.iter().map(|poses|i64::from(poses.iter().map(|m|m.size.0).max().unwrap_or(0))).sum();
        let width=|h:i32| -> Option<(i32,i32)> {
            let mut lower=(total + h as i64 - 1)/h as i64;
            for shapes in &self.masks {
                let w=shapes.iter().filter(|m|m.size.1<=h).map(|m|m.body_size.0.max(m.size.0-2)).min()?;
                lower=lower.max(i64::from(w));
            }
            let upper=(GRID_TILES/h as i64-2).min(max_span).min(bound/h as i64).min(i64::from(job.max_depth.unwrap_or(i32::MAX)));
            (upper>=lower).then_some((lower as i32,upper as i32))
        };
        let rows=self.exits.iter().filter_map(|&i|self.extent(i)).map(|(_,m)|m.1).sum::<i32>();
        let compact=((total as f64*1.35).sqrt().ceil() as i32).clamp(min_h,max_h);
        let mut seed=mix(job.seed^mix(round as u32));
        for i in 0..limit.saturating_mul(4) {
            let salt=seed;
            seed=mix(seed.wrapping_add(1));
            let r=|lo:i32,hi:i32|lo+(salt%(hi-lo+1)as u32)as i32;
            let h=match i%6{
                0=>rows,
                1=>compact,
                2=>r(min_h,compact),
                3=>min_h,
                4=>r(compact,(2*compact).min(max_h)),
                _=>r(min_h,max_h),
            }.clamp(min_h,max_h);
            let Some((lo,hi))=width(h)else{continue;};
            let nominal=((total*(110+i64::from(seed%47))+i64::from(h)*100-1)/(i64::from(h)*100))as i32;
            let w=if i%6==5 {r(lo,hi)} else {nominal.clamp(lo,hi)};
            let size=P(w+2,h);
            if !spans.contains(&size){spans.push(size);}
            if spans.len()==limit{break;}
        }
        spans
    }
}

pub(crate) fn unanchored(floor:&Floor,job:&Job,bound:i64,round:usize,limit:usize)->Vec<Proposal>{
    if floor.units.is_empty() || bound<=0 || limit==0{return vec![];}
    let m=Model::new(floor,true);
    let spans=m.open_sizes(job,bound,round,limit);
    let mut proposals=Vec::new();
    let width=(112/floor.units.len()).clamp(2,10);
    for (i,size) in spans.into_iter().enumerate(){
        let seed=mix(job.seed.wrapping_add(mix(round as u32)).wrapping_add(i as u32));
        let blank=Layout{rows:Grid::new(size),picks:vec![None;floor.units.len()],score:0};
        let mut poses=m.fill(size,seed,width,false,blank,true);
        poses.sort_by_key(|p|p.cost);
        proposals.extend(poses.into_iter().take(3));
    }
    proposals
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Pin;
    use crate::solver::floor::{End,Net,Shape,Unit};
    #[test]
    fn two_output_banks_can_use_overlapping_ranges_of_rows(){
        let mut f=Floor{size:P(0,0),units:vec![],nets:vec![]};
        for i in 0..2 {
            let shape=Shape{body:vec![P(0,0),P(1,0),P(0,1),P(1,1)],size:P(2,2),
                outputs:vec![Pin::new(P(1,i as i32),E)],clear:vec![P(2,i as i32)],..Shape::default()};
            f.units.push(Unit{id:i,at:P(0,0),shapes:vec![shape]});
            f.nets.push(Net{start:End(i,Port::Out(0)),to:Target::Output,weight:1});
        }
        let job=Job::parse(r#"{"spm":60,"constraints":{"max_interface_width":3}}"#).unwrap();
        let variants=(0..8).flat_map(|round|unanchored(&f,&job,18,round,8)).collect::<Vec<_>>();
        assert!(variants.iter().any(|p|p.size.1==3 && p.changes.len()==2));
        assert!(variants.iter().all(|p|(p.size.0-2)*p.size.1<=18 && p.size.1<=3));
        assert!(unanchored(&f,&job,7,0,8).is_empty());
    }
}

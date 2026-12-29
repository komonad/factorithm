//! One physical base serves at most one transfer. Each selected swing
//! requires a quota of bases with compatible pickup and drop contacts.
//! An alternating path can move any prior hand in the partial placement.
use crate::board::P;
use std::collections::{BTreeMap, BTreeSet};

type Hand=(P,u8,&'static str,usize);

pub(super) struct Choice {
    pub edge:usize,
    pub slots:Vec<P>,
    pub name:&'static str,
    pub d:u8,
    pub need:usize,
}

#[derive(Clone,Default)]
struct Matching<'a>{
    slots: BTreeMap<P,usize>,
    requests:Vec<&'a Choice>,
}

impl<'a> Matching<'a>{
    fn extend(&mut self,id:usize,seen:&mut BTreeSet<P>)->bool {
        let options=&self.requests[id].slots;
        // Keep a compatible partial matching when a free slot is available.
        if let Some(&p)=options.iter().find(|p|!self.slots.contains_key(p)){
            self.slots.insert(p,id);
            return true;
        }
        for &p in options {
            if seen.insert(p) && self.extend(self.slots[&p],seen) {
                self.slots.insert(p,id);
                return true;
            }
        }
        false
    }

    fn add(&mut self,c:&'a Choice)->bool{
        for _ in 0..c.need {
            let id=self.requests.len();
            self.requests.push(c);
            if !self.extend(id,&mut BTreeSet::new()) {return false;}
        }
        true
    }

    fn solve(mut self,mut groups:&'a [Vec<Choice>])->Option<Self>{
        while let Some((options,tail))=groups.split_first(){
            if options.len()==1 {
                if !self.add(&options[0]) {return None;}
                groups=tail;
                continue;
            }
            for option in options {
                let mut next=self.clone();
                if next.add(option) {
                    if let Some(result)=next.solve(tail) {return Some(result);}
                }
            }
            return None;
        }
        Some(self)
    }
}

pub(super) fn assign(groups:&[Vec<Choice>])->Option<Vec<Hand>>{
    let result=Matching::default().solve(groups)?;
    let mut hands=vec![None;result.requests.len()];
    for (point,index) in result.slots {
        let q=result.requests[index];
        hands[index]=Some((point,q.d,q.name,q.edge));
    }
    hands.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn choice(edge:usize,bits:u32,need:usize)->Choice{
        Choice{edge,slots:(0..4).filter(|x|bits&(1<<x)!=0).map(|x|P(x,0)).collect(),
            name:"inserter",d:0,need}
    }
    fn brute(rows:&[u32],used:u32)->bool{
        let Some((&m,tail))=rows.split_first()else{return true;};
        (0..4).any(|i|m&!used&(1<<i)!=0 && brute(tail,used|(1<<i)))
    }

    #[test]
    fn every_incidence_of_three_transfers_on_four_bases(){
        for mask in 0..4096 {
            let names=[mask&15,(mask>>4)&15,mask>>8];
            for need in 1..=2 {
                let groups=(0..3).map(|i|vec![choice(i,names[i],if i==0 {need}else{1})]).collect::<Vec<_>>();
                let witness=assign(&groups);
                let mut rows=names.to_vec();
                if need==2{rows.push(names[0]);}
                assert_eq!(witness.is_some(),brute(&rows,0),"{names:?} {need}");
                if let Some(list)=witness{
                    assert_eq!(list.len(),rows.len());
                    let mut used=BTreeSet::new();
                    for (p,_,_,id) in list{
                        assert!(used.insert(p));
                        assert_ne!(names[id]&(1<<p.0),0);
                    }
                }
            }
        }
    }

    #[test]
    fn a_later_consumer_can_force_another_swing(){
        let mut long=choice(0,12,2);
        long.name="long-handed-inserter";
        let groups=vec![vec![choice(0,1,1),long],vec![choice(1,1,1)]];
        let result=assign(&groups).unwrap();
        assert_eq!(result.len(),3);
        assert_eq!(result[0].2,"long-handed-inserter");
        assert_eq!(result[2].0,P(0,0));
    }
}

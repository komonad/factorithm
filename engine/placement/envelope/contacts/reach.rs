//! A hand can slide along a run of equivalent belt tiles. The endpoints
//! bound the hand even when the run itself moves or loses interior tiles.
use super::*;
use crate::contacts::Station;

pub(super) struct Anchors {
    touch: BTreeMap<P,usize>,
    fixed: BTreeSet<usize>,
}

impl Anchors {
    pub(super) fn new(b:&Board) -> Self {
        let mut touch=BTreeMap::new();
        for e in &b.entities {
            if let Some(s)=e.stroke() {
                for p in [s.pickup.tile,s.drop.tile] {
                    *touch.entry(p).or_default()+=1;
                }
            }
            if let Some(point)=e.ejection() {
                *touch.entry(point.tile).or_default()+=1;
            }
        }
        let fixed=b.wires.iter().flat_map(|&[a,_,z,_]|[a-1,z-1]).collect();
        Self {touch,fixed}
    }

    pub(super) fn preserve_order(&self,b:&Board,axis:Axis,avoid:&mut Vec<(usize,usize,i32)>) {
        let mut lines=BTreeMap::<i32,Vec<(i32,usize)>>::new();
        for (i,e) in b.entities.iter().enumerate(){
            let Some(hand)=e.stroke() else{continue;};
            if axis.along(P::default().step(e.d,1))!=0 {continue;}
            for p in [hand.pickup.tile,hand.drop.tile]{
                if b.get(p).is_some_and(|belt|solid(belt)&&axis.along(P::default().step(belt.d,1))!=0){
                    lines.entry(axis.other(p)).or_default().push((axis.along(p),i));
                }
            }
        }
        for line in lines.values_mut(){
            line.sort_unstable();
            for pair in line.windows(2){
                let [(x,i),(y,j)]=[pair[0],pair[1]];
                if y>x {avoid.push((i,j,y-x-1));}
            }
        }
    }

    pub(super) fn wired(&self,a:usize,z:usize)->bool{
        self.fixed.contains(&a)||self.fixed.contains(&z)
    }

    pub(super) fn slide(&self,b:&Board,i:usize,p:P,axis:Axis,radius:i32)
        ->Option<[(usize,usize,i32);2]>{
        let arm=&b.entities[i];
        if arm.recovery.is_some() || self.fixed.contains(&i) || self.touch.get(&p)!=Some(&1) {
            return None;
        }
        let station=Station::at(b,arm)?;
        let base=b.get(p)?;
        if station.contact(arm.pos)!=p || axis.along(P(0,0).step(base.d,1))==0
            || axis.along(P(0,0).step(arm.d,1))!=0 {return None;}
        let can_reach=|q:P|{
            let Some(&j)=b.occ.get(&q) else{return false;};
            let e=&b.entities[j];
            solid(e) && e.name==base.name && e.d==base.d && e.cargo==base.cargo
                && !self.fixed.contains(&j) && e.recovery.is_none()
                && b.bend(e).is_none() && station.on_track(b,arm.pos+q-p)
                && [1,3].iter().all(|k| {
                    let d=(e.d+k)%4;
                    b.get(q.step(d,1)).is_none_or(|t|!t.emits_belt()||t.d!=d^2)
                })
        };
        if !can_reach(p){return None;}
        let bound=|sign:i32|{
            let mut dist=0;
            for next in 1..=2*radius {
                let q=p+axis.delta(sign*next);
                if self.touch.contains_key(&q)||!can_reach(q){break;}
                dist=next;
            }
            (b.occ[&(p+axis.delta(sign*dist))],dist)
        };
        let (left,before)=bound(-1);
        let (right,after)=bound(1);
        (before+after>0).then_some([(left,i,before),(i,right,after)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn station(direction:u8) -> (Board,usize) {
        let mut b=Board::default();
        let id=b.add("assembling-machine-2",P(4,2),N,json!({})).unwrap();
        b.entities[id].recipe="iron-gear-wheel".into();
        let arm=b.add("inserter",P(4,4),direction,json!({})).unwrap();
        for x in 1..=7 {
            let p=P(x,5);
            b.belt(p,E).unwrap();
            b.tag(p,"iron-gear-wheel");
        }
        (b,arm)
    }

    #[test]
    fn contacts_slide_within_an_uninterrupted_material_run() {
        for direction in [N,S] {
            let (mut b,id)=station(direction);
            let at=P(4,5);
            let span=Anchors::new(&b).slide(&b,id,at,Axis::X,2).unwrap();
            assert_eq!(span,[(b.occ[&P(1,5)],id,3),(id,b.occ[&P(7,5)],3)]);
            b.tag(P(2,5),"copper-plate");
            b.belt(P(6,4),S).unwrap();
            let span=Anchors::new(&b).slide(&b,id,at,Axis::X,2).unwrap();
            assert_eq!(span,[(b.occ[&P(3,5)],id,1),(id,b.occ[&P(5,5)],1)]);
            assert!(Anchors::new(&b).slide(&b,id,at,Axis::Y,2).is_none());
        }
    }

    #[test]
    fn a_shared_contact_and_a_wired_arm_keep_their_anchors() {
        let (mut b,id)=station(N);
        let at=P(4,5);
        b.add("inserter",P(4,6),N,json!({})).unwrap();
        assert!(Anchors::new(&b).slide(&b,id,at,Axis::X,2).is_none());
        b.remove_unwired(&BTreeSet::from([P(4,6)]));
        let chest=b.add("steel-chest",P(2,4),N,json!({})).unwrap();
        b.wire(chest,id,1);
        assert!(Anchors::new(&b).slide(&b,id,at,Axis::X,2).is_none());
    }
}

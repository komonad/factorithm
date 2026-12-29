//! Inverting a swing over every tile of a machine also finds long arms
//! whose near contact is one tile inside the machine footprint. Only the
//! pivot and the two actual contacts consume surface resources.
use crate::board::{tiles,Entity,P};
use crate::catalog::Inserter;
use std::collections::BTreeMap;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Site {
    pub pivot:P,
    pub end:P,
}

impl Inserter {
    pub(crate) fn access(&self, host:&Entity, output:bool)->BTreeMap<(u8,i32),Vec<Site>> {
        let mut lines=BTreeMap::<(u8,i32),Vec<Site>>::new();
        let lo=host.pos-P(host.size.0/2,host.size.1/2);
        let inside=|p:P|(p-lo).inside(host.size);
        for face in 0..4 {
            let direction=if output {face^2}else{face};
            let shot=self.stroke(P::default(),direction);
            let (near,far)=if output {(shot.pickup.tile,shot.drop.tile)}
                else{(shot.drop.tile,shot.pickup.tile)};
            for p in tiles(host.pos,host.size){
                let pivot=p-near;
                let end=pivot+far;
                if inside(pivot) || inside(end) {continue}
                let axis=if face%2==0 {end.1}else{end.0};
                lines.entry((face,axis)).or_default().push(Site{pivot,end});
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E,N,S,W};
    use crate::catalog::data;
    use serde_json::json;
    use std::collections::BTreeSet;

    #[test]
    fn inverse_includes_the_two_distinct_long_swing_depths(){
        let receiver=Entity::new("assembling-machine-3",P(0,0),N,json!({}));
        let hand=&data().inserters[crate::inserters::LONG];
        let lines=hand.access(&receiver,false);
        let positions=|d|lines.iter().filter(|((dir,_),_)|*dir==d)
            .flat_map(|(_,v)|v.iter().map(|s|(s.pivot.1,s.end.1))).collect::<BTreeSet<_>>();
        assert_eq!(positions(S),BTreeSet::from([(2,4),(3,5)]));
        for &d in &[N,E,S,W] {
            assert_eq!(lines.keys().filter(|k|k.0==d).count(),2);
        }
    }

    #[test]
    fn inverse_matches_unrestricted_pivot_enumeration(){
        for host in ["assembling-machine-3","electromagnetic-plant","recycler","steel-chest"] {
            for d in 0..4{
                let m=Entity::new(host,P(-5,-3),d,json!({}));
                let tiles_of_m=m.tiles().collect::<BTreeSet<_>>();
                for proto in data().inserters.values() {
                    for out in [false,true] {
                        let mut expected=BTreeSet::new();
                        for p in tiles(m.pos,m.size+P(10,10)) {
                            if tiles_of_m.contains(&p){continue}
                            for face in 0..4 {
                                let s=proto.stroke(p,if out{face^2}else{face});
                                let (a,z)=if out{(s.pickup.tile,s.drop.tile)}else{(s.drop.tile,s.pickup.tile)};
                                if tiles_of_m.contains(&a) && !tiles_of_m.contains(&z) {
                                    expected.insert((face,p,z));
                                }
                            }
                        }
                        let actual=proto.access(&m,out).into_iter()
                            .flat_map(|((face,_),row)|row.into_iter().map(move |s|(face,s.pivot,s.end)))
                            .collect::<BTreeSet<_>>();
                        assert_eq!(actual,expected);
                    }
                }
            }
        }
    }
}

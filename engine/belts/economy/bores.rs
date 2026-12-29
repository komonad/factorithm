//! A crossing needs to cover its obstacles, not the entire original span.
//! Moving either mouth inward is safe only on a clear, isolated straight.
use super::*;
use crate::board::Tunnel;

fn candidate(b:&Board,t:&Tunnel,tier:BeltTier,forbidden:&BTreeSet<P>,occupied:&BTreeSet<(P,u8)>,boundary:&BTreeSet<P>)->Option<(i32,i32)> {
    let n=t.a.distance(t.b);
    let point=|i|t.a.step(t.d,i);
    let exposed=|i| {
        let p=point(i);
        (i==0 || i==n || b.get(p).is_none() && !forbidden.contains(&p))
            && [(t.d+1)%4,(t.d+3)%4].into_iter().all(|d|!b.feeds_belt(p.step(d,-1),d))
    };
    let axis=t.d%2;
    for length in (2..=n.min(tier.reach())).rev(){
        for left in 0..=n-length {
            let right=left+length;
            if !boundary.contains(&point(left)) && !boundary.contains(&point(right))
                && (0..=left).all(exposed) && (right..=n).all(exposed)
                && (left+1..right).any(|j|b.occ.contains_key(&point(j)))
                && (left..=right).all(|j|!occupied.contains(&(point(j),axis))) {
                return Some((left,right));
            }
        }
    }
    None
}

pub(super) fn resize(b:&mut Board,tier:BeltTier,change:&[bool],fixed:&BTreeSet<P>,boundary:&BTreeSet<P>)->bool {
    let mut forbidden=b.reserved.clone();
    for e in &b.entities {
        if let Some(s)=e.stroke(){forbidden.extend([s.pickup.tile,s.drop.tile]);}
        if let Some(point)=e.ejection(){forbidden.insert(point.tile);}
    }
    for t in &b.tails {forbidden.extend(t.channel());}
    let mut occupied=BTreeSet::new();
    for t in b.tunnels.iter().filter(|t|t.layer==tier.layer) {
        occupied.extend((0..=t.a.distance(t.b)).map(|n|(t.a.step(t.d,n),t.d%2)));
    }
    let db=crate::catalog::data();
    let mut changed=false;
    for i in 0..b.tunnels.len(){
        let t=&b.tunnels[i];
        let Some(from)=BeltTier::by_layer(t.layer)else{continue;};
        if db.belts[from.key].speed<=db.belts[tier.key].speed {continue;}
        let ids=[b.occ[&t.a],b.occ[&t.b]];
        if !ids.iter().all(|&i|{
            let e=&b.entities[i];
            change.get(i)==Some(&true) && !fixed.contains(&e.pos)
                && e.attrs.get("control_behavior").is_none()
        }){continue;}
        let Some((a,z))=candidate(b,t,tier,&forbidden,&occupied,boundary)else{continue;};
        let origin=t.a;
        let d=t.d;
        let n=t.a.distance(t.b);
        let cargo=ids.iter().flat_map(|&id|b.entities[id].cargo.iter().cloned()).collect::<BTreeSet<_>>();
        let point=|k|origin.step(d,k);
        for k in (0..=a).chain(z..=n) {
            let p=point(k);
            let kind=if k==a || k==z {tier.underground} else if boundary.contains(&p){from.ground}else{tier.ground};
            let id=if let Some(&index)=b.occ.get(&p){
                b.entities[index].name=kind.into();
                if let Some(attrs)=b.entities[index].attrs.as_object_mut(){attrs.remove("type");}
                index
            }else{
                let index=b.add(kind,p,d,json!({})).expect("clear mouth extension");
                b.entities[index].cargo=cargo.iter().cloned().collect();
                index
            };
            if k==a || k==z {
                b.entities[id].attrs["type"]=if k==a {json!("input")}else{json!("output")};
            }
        }
        b.tunnels[i]=Tunnel{a:point(a),b:point(z),d,layer:tier.layer};
        occupied.extend((a..=z).map(|k|(point(k),d%2)));
        changed=true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{N,S};
    #[test]
    fn exposed_ends_can_shorten_a_pair_without_changing_the_endpoints(){
        let mut b=Board::default();
        b.underground(P(1,2),P(8,2),E,5).unwrap();
        b.add("steel-chest",P(4,2),N,json!({})).unwrap();
        let tier=BeltTier::by_layer(4).unwrap();
        assert!(resize(&mut b,tier,&[true,true],&BTreeSet::new(),&BTreeSet::new()));
        b.check_belt_spans().unwrap();
        assert_eq!(b.tunnels[0].a.distance(b.tunnels[0].b),tier.reach());
        assert_eq!(b.get(P(1,2)).unwrap().name,tier.underground);
        assert_eq!(b.get(P(8,2)).unwrap().name,tier.ground);
    }
    #[test]
    fn an_inlet_can_keep_a_fast_launch_and_slow_the_crossing(){
        let mut b=Board::default();
        b.port(P(0,1),"steel-plate",false).unwrap();
        b.underground(P(1,1),P(5,1),E,5).unwrap();
        b.add("steel-chest",P(4,1),N,json!({})).unwrap();
        let slow=BeltTier::by_layer(4).unwrap();
        let fast=BeltTier::by_layer(5).unwrap();
        let locked=BTreeSet::from([P(1,1)]);
        assert!(resize(&mut b,slow,&[true,true,true],&BTreeSet::new(),&locked));
        assert_eq!(b.get(P(1,1)).unwrap().name,fast.ground);
        assert_eq!(b.get(P(2,1)).unwrap().name,slow.underground);
        assert!(crate::belts::matches_tier(&b,P(0,1),fast));
        b.check_belt_spans().unwrap();
    }
    #[test]
    fn a_flank_and_an_occupied_tile_can_require_the_longer_tier(){
        let mut b=Board::default();
        b.underground(P(1,2),P(8,2),E,5).unwrap();
        b.add("steel-chest",P(2,2),N,json!({})).unwrap();
        b.belt(P(7,1),S).unwrap();
        assert!(!resize(&mut b,BeltTier::by_layer(4).unwrap(),&[true,true],&BTreeSet::new(),&BTreeSet::new()));
        assert_eq!(b.tunnels[0].layer,5);
    }
}

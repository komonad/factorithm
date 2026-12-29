//! An isolated surface drop has no upstream belt to constrain its heading.
//! Moving the exit cannot change the landing lane of a committed hand.
use super::*;

fn retarget(arm: &Entity, from: u8, to: u8) -> Option<bool> {
    let lane = arm.stroke()?.drop.lane(from);
    data().inserters[&arm.name].aim(arm.pos, arm.d, arm.attrs["mirror"] == true, to, lane)
}

pub(in crate::fabric) fn turn(b: &mut Board, start: P, heading: u8) -> Answer<()> {
    let slot = b.occ[&start];
    let from = b.entities[slot].d;
    if from != heading {
        for arm in &mut b.entities {
            if arm.stroke().is_some_and(|s| s.drop.tile == start) {
                let mirror = retarget(arm, from, heading).ok_or("转向后机械臂无法保持出料道")?;
                arm.set_mirror(mirror);
            }
        }
        b.entities[slot].d = heading;
    }
    Ok(())
}

pub(in crate::fabric) fn headings(b:&Board,size:P,links:&[Link])->Vec<u8>{
    let mut fixed=b.reserved.clone();
    let mut starts=BTreeSet::new();
    for link in links {
        fixed.insert(link.to.p);
        if !starts.insert(link.from.p){fixed.insert(link.from.p);}
    }
    for &[a,_,z,_] in &b.wires {
        for id in [a,z]{fixed.extend(b.entities[id-1].tiles());}
    }
    for tail in &b.tails{
        fixed.insert(tail.drop);
        fixed.extend(tail.channel());
    }
    let mut drops=BTreeMap::<P,Vec<&Entity>>::new();
    for e in &b.entities{
        if let Some(stroke)=e.stroke(){
            fixed.insert(stroke.pickup.tile);
            drops.entry(stroke.drop.tile).or_default().push(e);
        }
        if let Some(point)=e.ejection(){fixed.insert(point.tile);}
    }
    links.iter().map(|l|{
        let p=l.from.p;
        let Some(e)=b.get(p)else{return 0;};
        let Some(incoming)=drops.get(&p)else{return 0;};
        if !e.name.ends_with("transport-belt") || e.d!=l.from.d || l.item.contains('|')
            || e.cargo.iter().any(|k|*k!=l.item)
            || e.attrs.get("control_behavior").is_some()
            || fixed.contains(&p) || l.from.next()==l.to.p
            || DIRS.into_iter().any(|d|b.feeds_belt(p.step(d,-1),d)) {
            return 0;
        }
        let mut mask=1u8<<e.d;
        for d in DIRS{
            let next=p.step(d,1);
            if !next.inside(size) || next.0==0 || next.0==size.0-1 || b.reserved.contains(&next)
                || b.get(next).is_some_and(|v|!v.name.ends_with("inserter")) {continue;}
            if incoming.iter().all(|arm| retarget(arm, e.d, d).is_some()){mask|=1<<d;}
        }
        if mask.count_ones()>1{mask}else{0}
    }).collect()
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn the_first_routed_tile_sets_the_drop_belt_heading(){
        let mut b=Board::default();
        let start=P(2,4);
        let end=P(7,4);
        b.add(BULK,P(2,3),N,json!({})).unwrap();
        b.belt(start,N).unwrap();
        b.belt(end,E).unwrap();
        let link=Link{from:Pin::new(start,N),to:Pin::new(end,E),item:"coal".into(),rate:1.};
        let mut job=crate::plan::Job::parse(r#"{"spm":60}"#).unwrap();
        let run=|b:&mut Board,j:&crate::plan::Job|crate::fabric::negotiated(
            b,P(9,6),std::slice::from_ref(&link),0,&BTreeMap::new(),j);
        assert!(run(&mut b,&job).is_err());
        job.allocation.insert("source_turns".into(),json!(true));
        run(&mut b,&job).unwrap();
        assert_eq!(b.get(start).unwrap().d,E);
        for x in 2..=7 {assert_eq!(b.get(P(x,4)).unwrap().d,E);}
    }

    #[test]
    fn turning_a_perpendicular_drop_inline_retargets_the_same_lane() {
        for facing in DIRS {
            let mut b = Board::default();
            let p = P(4, 4);
            let id = b.add(BULK, p.step(facing, 1), facing, json!({})).unwrap();
            let from = (facing + 3) % 4;
            let h = b.belt(p, from).unwrap();
            let lane = b.entities[id].stroke().unwrap().drop.lane(from);
            let link = Link { from: Pin::new(p, from), to: Pin::new(P(10, 8), E),
                item: "iron-plate".into(), rate: 1. };
            let to = facing ^ 2;
            assert_ne!(headings(&b, P(12, 12), &[link])[0] & (1 << to), 0);
            turn(&mut b, p, to).unwrap();
            assert_eq!(b.entities[h].d, to);
            let drop = b.entities[id].stroke().unwrap().drop;
            assert_eq!(drop.lane(to), lane);
            assert_eq!(b.entities[id].attrs["mirror"] == true, lane == Lane::Left);
        }
    }

    #[test]
    fn the_exit_domain_preserves_every_hand_and_protected_contact(){
        for name in [BULK,crate::inserters::LONG] {
            for d in DIRS {
                let mut b=Board::default();
                let id=b.add(name,P(5,5),d,json!({})).unwrap();
                let point=b.entities[id].stroke().unwrap().drop;
                let q=point.tile;
                b.belt(q,d).unwrap();
                let l=Link{from:Pin::new(q,d),to:Pin::new(P(10,10),E),item:"coal".into(),rate:1.};
                let check=|b:&Board|headings(b,P(12,12),std::slice::from_ref(&l))[0];
                let choices=check(&b);
                assert_ne!(choices,0);
                for exit in DIRS {
                    assert_eq!(choices&(1<<exit)!=0,point.lane(exit)==point.lane(d));
                }
                b.reserved.insert(q);
                assert_eq!(check(&b),0);
                b.reserved.clear();
                let side=(d+1)%4;
                b.belt(q.step(side,1),side^2).unwrap();
                assert_eq!(check(&b),0);
            }
        }
    }
}

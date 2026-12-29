//! Inspect physical lane ownership after the last elbow, underground mouth
//! and arm placement have been chosen. A through leg and a side feed can
//! otherwise contend for one lane while the other stays empty.
use super::*;
use crate::contacts::{paths::Paths, Lane};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Clash {
    trunk: P,
    approach: u8,
}

fn single<'a>(lanes: &[Vec<&'a str>;2]) -> Option<&'a str> {
    let mut items=lanes.iter().flatten();
    let &name=items.next()?;
    items.all(|&v| v==name).then_some(name)
}

fn clashes(b:&Board) -> Vec<Clash> {
    let mut pairs=Vec::new();
    for e in &b.entities {
        if !e.name.ends_with("transport-belt") {continue;}
        let mut names=e.cargo.iter().flat_map(|k|k.split('|'));
        let Some(a)=names.next() else {continue};
        if !names.any(|k| k!=a) {continue;}
        let p=e.pos;
        let d=e.d;
        if !feeds(b,p.step(d,-1),d) {continue;}
        let side=(d+1)%4;
        let enters=|v|feeds(b,p.step(v,-1),v);
        let approach=match (enters(side),enters(side^2)) {
            (true,false)=>side,
            (false,true)=>side^2,
            _=>continue
        };
        pairs.push(Clash{trunk:p,approach});
    }
    if pairs.is_empty() {return pairs;}
    let streams=Paths::new(b).streams();
    pairs.retain(|&Clash{trunk,approach}|{
        let target=&b.entities[b.occ[&trunk]];
        let through=&streams[b.occ[&trunk.step(target.d,-1)]];
        let side=&streams[b.occ[&trunk.step(approach,-1)]];
        let Some((a,z))=single(through).zip(single(side)) else {return false;};
        let lane=Lane::deposited(target.d,approach).unwrap() as usize;
        a!=z && !through[lane].is_empty() && through[lane^1].is_empty()
            && [a,z].iter().all(|&name|target.cargo.iter().flat_map(|k|k.split('|')).any(|k|k==name))
    });
    pairs
}

// Leave all endpoints in place. Divert the last plain segment to the open
// side of the junction, so the two legs enter from opposite directions.
fn opposite(b:&Board, c:Clash, contacts:&Contacts) -> Option<Board> {
    let d=b.get(c.trunk)?.d;
    let p=c.trunk.step(d,-1);
    let start=b.get(p)?;
    if !start.name.ends_with("transport-belt") || contacts.fixed.contains(&p)
        || feeds(b,p.step(c.approach,1),c.approach^2) {
        return None;
    }
    let (lo,hi)=b.production_bounds()?;
    let across=p.step(c.approach,1);
    let inlet=c.trunk.step(c.approach,1);
    for q in [across,inlet] {
        if !(q-lo).inside(hi-lo) || b.occ.contains_key(&q) || contacts.fixed.contains(&q)
            || DIRS.into_iter().any(|v|feeds(b,q.step(v,-1),v)) {
            return None;
        }
    }
    let mut next=b.clone();
    next.entities[b.occ[&p]].d=c.approach;
    for (q,angle) in [(across,d),(inlet,c.approach^2)] {
        let mut e=start.clone();
        e.d=angle;
        e.pos=q;
        next.insert(e).ok()?;
    }
    next.check_belt_spans().ok()?;
    Some(next)
}

pub(crate) fn separate(b:&mut Board) -> (usize,usize) {
    let mut pending=clashes(b);
    let mut changed=0;
    while !pending.is_empty() {
        let contacts=Contacts::new(b);
        let Some((next,remaining))=pending.iter().find_map(|&c| {
            let next=opposite(b,c,&contacts)?;
            let next_clashes=clashes(&next);
            (next_clashes.len()<pending.len() && next_clashes.iter().all(|v|pending.contains(v)))
                .then_some((next,next_clashes))
        }) else {break};
        *b=next;
        pending=remaining;
        changed+=1;
    }
    (changed,pending.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn network(side:u8)->(Board,usize) {
        let mut b=Board::default();
        for (x,k) in [(0,"coal"),(4,"iron-ore")] {
            let p=P(x,3).step(side,-2);
            b.port(p,k,false).unwrap();
            b.belt(p.step(E,1),side).unwrap();
            b.belt(P(x+1,3).step(side,-1),side).unwrap();
            if x==0 {
                b.belt(P(1,3).step(side,1),side^2).unwrap();
                b.belt(P(1,3),E).unwrap();
                for i in 2..5 {b.belt(P(i,3),E).unwrap();}
            }
        }
        let far=P(5,3);
        let dst=b.belt(far,E).unwrap();
        b.tag(far,"coal|iron-ore");
        b.belt(P(6,3),E).unwrap();
        b.add("steel-chest",P(8,3).step(side,2),N,json!({})).unwrap();
        (b,dst)
    }

    #[test]
    fn a_three_way_merge_uses_opposite_sides_in_every_orientation() {
        for d in [N,S] {
            let (mut base,id)=network(d);
            for _ in 0..4 {
                let mut b=base.clone();
                let lanes=Paths::new(&b).streams();
                assert!(lanes[id].iter().any(|v|v.len()==2));
                drop(lanes);
                assert_eq!(separate(&mut b),(1,0));
                assert_eq!(separate(&mut b),(0,0));
                let out=Paths::new(&b).streams();
                assert_eq!(out[id].each_ref().map(Vec::len),[1,1]);
                assert_ne!(out[id][0],out[id][1]);
                assert_eq!(b.production_bounds(),base.production_bounds());
                base.clockwise();
            }
        }
    }

    #[test]
    fn a_reserved_inlet_keeps_the_conflict_visible() {
        let (mut b,_)=network(S);
        b.reserved.insert(P(5,4));
        let count=b.entities.len();
        assert_eq!(separate(&mut b),(0,1));
        assert_eq!(count,b.entities.len());
    }
}

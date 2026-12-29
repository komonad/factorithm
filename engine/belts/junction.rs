//! Slide an opposed belt merge downstream without changing either
//! approach lane. Branches may surrender complete underground pairs.
use crate::board::*;
use serde_json::json;
use std::collections::BTreeSet;

type Tiles=BTreeSet<P>;

fn inputs(b:&Board,p:P)->u8 {
    [N,E,S,W].into_iter().filter(|&d|b.feeds_belt(p.step(d,-1),d))
        .fold(0,|mask,d|mask|(1<<d))
}

fn removable(b:&Board,p:P,locked:&Tiles)->Option<&'static str>{
    if locked.contains(&p){return None;}
    let e=b.get(p)?;
    if e.attrs.as_object()?.keys().any(|k|!matches!(k.as_str(),"type"|"quality"))
        || e.attrs["quality"].as_str().is_some_and(|q|q!="normal"){return None;}
    let tier=BeltTier::by_name(&e.name)?;
    Some(tier.ground)
}

struct Branch{
    corner:P,
    direction:u8,
    cargo:Vec<String>,
}

fn branch(b:&Board,joint:P,d:u8,side:u8,tier:BeltTier,locked:&Tiles,old:&mut Tiles)->Option<Branch>{
    let mut p=joint.step(side,-1);
    loop{
        let e=b.get(p)?;
        if e.d!=side || removable(b,p,locked)?!=tier.ground {return None;}
        old.insert(p);
        if e.name==tier.underground{
            let t=b.tunnels.iter().find(|t|t.layer==tier.layer&&t.b==p&&t.d==side)?;
            if b.filters_lanes(t) || removable(b,t.a,locked)?!=tier.ground{return None;}
            old.insert(t.a);
            p=t.a;
        }else if b.bend(e)==Some(d){
            return Some(Branch{corner:p,direction:side,cargo:e.cargo.clone()});
        }
        if inputs(b,p)!=1<<side{return None;}
        p=p.step(side,-1);
    }
}

fn project(b:&Board,p:P,z:P,tier:BeltTier,d:u8,locked:&Tiles)->Option<Board>{
    let shift=p.distance(z);
    let mut old=Tiles::new();
    for i in 0..shift{old.insert(p.step(d,i));}
    let a=branch(b,p,d,(d+1)%4,tier,locked,&mut old)?;
    let c=branch(b,p,d,(d+3)%4,tier,locked,&mut old)?;
    let pairs=b.tunnels.iter().filter(|t|old.contains(&t.a)).count();
    if pairs==0 || shift>pairs as i32*4{return None;}
    let mut draft=b.clone();
    draft.tunnels.retain(|t|!old.contains(&t.a));
    draft.remove_unwired(&old);
    let mut expected=vec![];
    for arm in [a,c]{
        let start=arm.corner.step(d,shift);
        let vertical=start.distance(z);
        for i in 0..shift+vertical{
            let (tile,heading)=if i<shift {(arm.corner.step(d,i),d)}
                else{(start.step(arm.direction,i-shift),arm.direction)};
            if locked.contains(&tile)||draft.reserved.contains(&tile){return None;}
            let id=draft.add(tier.ground,tile,heading,json!({})).ok()?;
            draft.entities[id].cargo.clone_from(&arm.cargo);
            expected.push((tile,if i<=shift{d}else{arm.direction}));
        }
    }
    if expected.into_iter().any(|(q,heading)|inputs(&draft,q)!=1<<heading)
        || inputs(&draft,z)!=inputs(b,p){return None;}
    draft.check_belt_spans().ok()?;
    Some(draft)
}

fn move_one(b:&Board,out:P,locked:&Tiles)->Option<Board>{
    let d=b.get(out)?.d;
    let end=out.step(d,-1);
    let tier=BeltTier::by_name(&b.get(end)?.name)?;
    let mut p=end;
    loop{
        let e=b.get(p)?;
        if e.d!=d || e.name!=tier.ground || removable(b,p,locked)?!=tier.ground{return None;}
        let incoming=inputs(b,p);
        if incoming!=1<<d{
            let mask=(1<<((d+1)%4))|(1<<((d+3)%4));
            if p==end || incoming!=mask{return None;}
            break;
        }
        p=p.step(d,-1);
    }
    (1..=p.distance(end)).find_map(|n|project(b,p,p.step(d,n),tier,d,locked))
}

pub(crate) fn delay(b:&Board)->Option<Board>{
    let mut locked=b.heat_clearance.clone();
    for e in &b.entities{
        if let Some(arm)=e.stroke(){locked.extend([arm.pickup.tile,arm.drop.tile]);}
        if let Some(lip)=e.ejection(){locked.insert(lip.tile);}
    }
    for &[i,_,j,_] in &b.wires{
        locked.extend([b.entities[i-1].pos,b.entities[j-1].pos]);
    }
    let mut current=None;
    for &(p,_,out) in &b.ports{
        if out&&b.get(p).is_some_and(|e|e.name==LOAD){
            if let Some(next)=move_one(current.as_ref().unwrap_or(b),p,&locked){current=Some(next);}
        }
    }
    current
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::plan::Answer;
    fn pair()->Answer<Board>{
        let mut b=Board::default();
        for (y,d) in [(1,S),(11,N)]{
            for x in 1..=4 { b.belt(P(x,y),E)?; }
            let start=P(5,y);
            b.belt(start,d)?;
            b.underground(start.step(d,1),start.step(d,4),d,1)?;
            b.pipe(start.step(d,2),"water")?;
        }
        for x in 5..=6 {b.belt(P(x,6),E)?;}
        b.port(P(7,6),"iron-plate",true)?;
        Ok(b)
    }
    #[test]
    fn two_collinear_feeds_can_merge_at_the_delivery_tile()->Answer<()>{
        let b=pair()?;
        let next=delay(&b).unwrap();
        assert!(next.tunnels.is_empty());
        assert_eq!(inputs(&next,P(6,6)),(1<<N)|(1<<S));
        for p in [P(5,3),P(5,9)]{assert_eq!(next.get(p).unwrap().name,"pipe");}
        Ok(())
    }
    #[test]
    fn an_obstacle_or_a_working_contact_protects_the_route()->Answer<()>{
        let mut b=pair()?;
        b.pipe(P(6,8),"water")?;
        assert!(delay(&b).is_none());
        let mut b=pair()?;
        b.add(BULK,P(4,7),E,json!({}))?;
        assert!(delay(&b).is_none());
        Ok(())
    }
}

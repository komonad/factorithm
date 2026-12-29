//! A through pickup has an incoming and an outgoing half-edge. The machine
//! inventory and the inserter prototype determine the admissible pivots.
use super::*;

#[derive(Clone,Debug)]
pub(crate) struct Tap{
    pub key:usize,
    pub intake:Pin,
    pub outlet:Pin,
    original:Vec<P>,
    track:Vec<P>,
    moves:Vec<(P,u8)>,
    rail:Vec<P>,
}

impl Tap {
    pub fn held(&self)->impl Iterator<Item=P>+'_ {
        self.track.iter().chain(&self.original).copied()
    }
    pub fn occupied(&self)->impl Iterator<Item=P>+'_ {
        self.moves.iter().map(|&(p,_)|p).chain(self.rail.iter().copied())
    }
    pub fn install(&self,b:&mut Board,offset:P)->Answer<()> {
        let original=b.get(self.track[0]-offset).cloned().ok_or("串联取料缺少传送带")?;
        let mut install=Vec::new();
        for (&old,&(pos,d)) in self.original.iter().zip(&self.moves) {
            let mut arm=b.get(old-offset).cloned().ok_or("串联取料缺少机械臂")?;
            arm.pos=pos-offset;
            arm.d=d;
            install.push(arm);
        }
        for &tile in &self.rail{
            let mut belt=original.clone();
            belt.pos=tile-offset;
            belt.d=if tile==self.outlet.p {self.outlet.d}else{self.intake.d};
            install.push(belt);
        }
        let removed=self.held().map(|p|p-offset).collect::<BTreeSet<_>>();
        b.hands.retain(|(pins,slots)|pins.iter().chain(slots).all(|p|!removed.contains(p)));
        b.remove_unwired(&removed);
        for entity in install{b.insert(entity)?;}
        Ok(())
    }
}

pub(crate) fn alternatives(b:&Board,size:P,links:&[Link],raw:usize)->Vec<Vec<Tap>> {
    let locks=Index::new(b,links);
    let mut key=0;
    links[..raw].iter().map(|link|{
        let mut taps=Vec::new();
        let Some((hands,track))=locks.inventory(b,link,true) else{return taps;};
        let original=hands.iter().map(|&id|b.entities[id].pos).collect::<Vec<_>>();
        if !track.iter().chain(&original).all(|p|!b.reserved.contains(p)){return taps;}
        let mut seen=BTreeSet::new();
        for site in rows::positions(b,Some(size),link,&locks,&hands,&track){
            if !seen.insert((site.arms.clone(),site.track.clone())){continue;}
            let occupied=site.arms.iter().map(|v|v.0).chain(site.track.iter().copied()).collect::<BTreeSet<_>>();
            if occupied.len()!=site.arms.len()+site.track.len(){continue;}
            let open=|q:P| q.inside(size) && q.0>0 && q.0<size.0-1 && !occupied.contains(&q) &&
                (original.contains(&q) || track.contains(&q) || b.get(q).is_none() && !b.reserved.contains(&q)
                    && !locks.fixed.contains(&q) && !locks.incidences.contains_key(&q));
            let singleton=site.track.len()==1;
            for d in [E,S,N,W]{
                if !singleton && d==site.pin.d^2{continue;}
                let outlet=Pin::new(*site.track.last().unwrap(),d);
                if !open(outlet.next()){continue;}
                let incoming=if singleton{d}else{site.pin.d};
                let mut mask=0u8;
                for a in [incoming,(incoming+1)%4,(incoming+3)%4]{
                    let p=site.pin.p.step(a,-1);
                    if open(p) && p!=outlet.next() {mask|=1<<a;}
                }
                if mask==0{continue;}
                let intake=Pin{p:site.pin.p,d:incoming,arrivals:mask};
                taps.push(Tap{key,original:original.clone(),track:track.clone(),
                    moves:site.arms.clone(),rail:site.track.clone(),intake,outlet});
                key+=1;
            }
        }
        taps
    }).collect()
}

/// A common pickup interval can lie beyond the original cell. Its open
/// contact tiles form an optional clearance mask for spatial search.
pub(crate) fn common(cell:&crate::cell::Cell,by:P)->Vec<Vec<P>>{
    let repeated=|s:&Flow|cell.inputs.iter().any(|v|v.name==s.name && v.pin.p!=s.pin.p);
    if !cell.inputs.iter().any(repeated){return vec![];}
    let b=&cell.board;
    let links=cell.inputs.iter().map(|x|Link{
        from:Pin::new(P(i32::MIN/2,i32::MIN/2),E),to:x.pin,item:x.name.clone(),rate:x.rate,
    }).collect::<Vec<_>>();
    let mut locks=Index::new(b,&links);
    locks.fixed.extend(cell.outputs.iter().map(|p|p.pin.p));
    let mut groups=BTreeMap::<&str,Vec<_>>::new();
    for link in &links{
        if let Some((ids,track))=locks.inventory(b,link,true){
            groups.entry(&link.item).or_default().push((ids,track,link));
        }
    }
    let mut best=BTreeMap::<(u8,i32),Vec<P>>::new();
    for (item,parts) in groups{
        if parts.len()<2 || parts.iter().map(|s|s.2.rate).sum::<f64>()>data().belt_rate(item)+crate::plan::EPS{continue;}
        let ids=parts.iter().flat_map(|v|v.0.iter().copied()).collect::<Vec<_>>();
        let track=parts.iter().flat_map(|v|v.1.iter().copied()).collect::<Vec<_>>();
        for candidate in rows::positions(b,None,parts[0].2,&locks,&ids,&track){
            let key=if candidate.pin.d%2==0{(0,candidate.pin.p.0)}else{(1,candidate.pin.p.1)};
            let mut q=candidate.track.into_iter().chain(candidate.arms.into_iter().map(|p|p.0))
                .filter(|p|b.get(*p).is_none()).map(|p|p+by).collect::<Vec<_>>();
            q.sort_unstable();
            if !q.is_empty() && best.get(&key).is_none_or(|r|(r.len(),r)>(q.len(),&q)){best.insert(key,q);}
        }
    }
    best.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reversed_multi_hand_line_still_serves_each_inventory()->Answer<()>{
        let mut board=Board::default();
        let mut machines=BTreeSet::new();
        let item="iron-plate";
        for x in [6,9]{
            let p=P(x,5);
            let id=board.add("assembling-machine-2",p,N,json!({}))?;
            board.entities[id].recipe="iron-gear-wheel".into();
            machines.insert(p);
            board.add("fast-inserter",P(x,7),S,json!({}))?;
        }
        for x in 5..=10{
            board.belt(P(x,8),E)?;
            board.tag(P(x,8),item);
        }
        let links=[Link{from:Pin::new(P(0,8),E),to:Pin::new(P(5,8),E),item:item.to_owned(),rate:2.}];
        let domain=alternatives(&board,P(16,13),&links,1);
        let tap=domain[0].iter().find(|t|t.intake.d==W && t.outlet.d==W && t.intake.p.1==2).unwrap();
        tap.install(&mut board,P::default())?;
        for e in &board.entities {
            if let Some(s)=e.stroke() {
                assert!(machines.remove(&board.get(s.drop.tile).unwrap().pos));
                assert_eq!(board.get(s.pickup.tile).unwrap().d,W);
            }
        }
        assert!(machines.is_empty());
        assert!((5..=10).all(|x|board.get(P(x,8)).is_none()));
        Ok(())
    }
}

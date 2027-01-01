//! The physical target of a single-material transfer is the machine
//! inventory. Its original hand and feed track form one legal binding.
use super::*;
use crate::router::terminals::{Attachment,Domain};
mod rows;
pub(crate) mod pickups;

#[derive(Clone)]
struct Binding {
    pin: Pin,
    arms:Vec<(P,u8)>,
    track:Vec<P>,
    guard:Option<P>,
}

struct Work {
    hands:Vec<P>,
    choices:Vec<Binding>,
}

#[derive(Default)]
pub(super) struct Terminals {
    pub free:BTreeSet<P>,
    entries:BTreeMap<usize,Vec<P>>,
    targets:BTreeMap<usize,Work>,
}

struct Index {
    fixed:BTreeSet<P>,
    pickup:BTreeMap<P,Vec<usize>>,
    incidences:BTreeMap<P,usize>,
}

impl Index {
    fn new(b:&Board,links:&[Link])->Self{
        let mut fixed=BTreeSet::new();
        let mut pickup=BTreeMap::<P,Vec<usize>>::new();
        let mut incidences=BTreeMap::new();
        for link in links {
            for p in [link.from.p,link.to.p] {*incidences.entry(p).or_default()+=1;}
        }
        for (i,e) in b.entities.iter().enumerate(){
            if let Some(stroke)=e.stroke(){
                pickup.entry(stroke.pickup.tile).or_default().push(i);
                fixed.insert(stroke.drop.tile);
            }
            if let Some(drop)=e.ejection(){fixed.insert(drop.tile);}
            if e.recovery.is_some() || e.attrs.get("control_behavior").is_some(){fixed.extend(e.tiles());}
        }
        for &[a,_,z,_] in &b.wires {
            for i in [a,z] {fixed.extend(b.entities[i-1].tiles());}
        }
        for t in &b.tails {
            fixed.extend(t.channel());
            fixed.extend((-2..=0).map(|i|t.drop.step(t.forward,i)));
        }
        Self {fixed,pickup,incidences}
    }

    fn inventory(&self,b:&Board,link:&Link,allow_turn:bool)->Option<(Vec<usize>,Vec<P>)>{
        if link.item.contains('|') || link.to.arrivals!=0 {return None;}
        let pin=link.to;
        let mut p=pin.p;
        let mut hands=Vec::new();
        let mut track=Vec::new();
        let name=&b.get(p)?.name;
        while let Some(e)=b.get(p).filter(|e|BeltTier::component(&e.name).is_some() || e.name==LOAD) {
            if !name.ends_with("transport-belt") || &e.name!=name || e.d!=pin.d && !(allow_turn && e.d!=pin.d^2
                    && b.get(p.step(e.d,1)).is_none_or(|v| !v.name.ends_with("belt") && !v.name.ends_with("splitter") && v.name!=LOAD))
                || self.fixed.contains(&p) || self.incidences.get(&p).copied().unwrap_or(0)!=usize::from(p==pin.p)
                || e.cargo.iter().any(|k|k!=&link.item)
                || [N,E,S,W].into_iter().any(|d| (d!=pin.d || p==pin.p) && b.feeds_belt(p.step(d,-1),d)
                    && p.step(d,-1)!=link.from.p)
            {return None;}
            for &id in self.pickup.get(&p).into_iter().flatten() {
                hands.push(id);
            }
            track.push(p);
            p=p.step(e.d,1);
        }
        if hands.is_empty(){return None;}
        for &id in &hands{
            let e=&b.entities[id];
            if self.fixed.contains(&e.pos) {return None;}
            let m=b.get(e.stroke()?.drop.tile)?;
            if m.recipe.is_empty() || !data().machines.contains_key(&m.name) || m.recovery.is_some(){return None;}
        }
        Some((hands,track))
    }

    fn receive(&self,b:&Board,size:P,link:&Link)->Option<Work> {
        let (ids,track)=self.inventory(b,link,false)?;
        let hands=ids.iter().map(|&i|b.entities[i].pos).collect::<Vec<_>>();
        let mut choices=rows::positions(b,Some(size),link,self,&ids,&track);
        if choices.is_empty(){return None;}
        let arms=ids.iter().map(|&i|(b.entities[i].pos,b.entities[i].d)).collect();
        choices.push(Binding {pin:link.to,arms,track,guard:None});
        Some(Work {hands,choices})
    }
}

impl Terminals {
    pub fn collect(b:&Board,size:P,links:&[Link],entries:bool,hands:bool,grouped:bool)->Self{
        let mut domains=Self::default();
        if links.is_empty() || !entries && !hands {return domains;}
        let index=Index::new(b,links);
        // The interval assignment moves each bank as a whole. A single
        // path negotiation may only move a one-port bank independently.
        let mut counts=BTreeMap::new();
        if entries && grouped {
            for (_,key,output) in &b.ports{
                if !output { *counts.entry(key.as_str()).or_insert(0usize)+=1; }
            }
        }
        let mut loaders=BTreeMap::new();
        for (i,link) in links.iter().enumerate() {
            if hands {
                if let Some(work)=index.receive(b,size,link){
                    let original=work.choices.last().unwrap();
                    domains.free.extend(&work.hands);
                    domains.free.extend(&original.track);
                    domains.targets.insert(i,work);
                }
            }
            let a=link.from;
            if entries && counts.get(link.item.as_str()).copied().unwrap_or(0)<=1 && a.p.0==0 && a.d==E && !index.fixed.contains(&a.p)
                && index.incidences.get(&a.p)==Some(&1)
                && b.get(a.p).is_some_and(|e| e.name==LOAD && e.attrs["type"]=="output")
                && b.ports.iter().any(|(p,k,out)|!out && *p==a.p && *k==link.item)
                && b.get(a.next()).is_none() {
                loaders.insert(a.p,i);
            }
        }
        if !loaders.is_empty(){
            let rows=(0..size.1).map(|y|P(0,y)).filter(|&p| {
                let head=p.step(E,1);
                (b.get(p).is_none() || loaders.contains_key(&p))
                    && b.get(head).is_none() && !b.reserved.contains(&head)
            }).collect::<Vec<_>>();
            if rows.len()>1 {
                for (p,i) in loaders {
                    if rows.contains(&p){domains.entries.insert(i,rows.clone());}
                }
            }
        }
        domains
    }

    pub fn active(&self,i:usize)->bool {
        self.entries.contains_key(&i)||self.targets.contains_key(&i)
    }

    pub fn register(&self,req:&mut router::Request,i:usize,link:&Link,arrive:usize) {
        if !self.active(i){return;}
        let index=|p:P|p.index(req.w as i32);
        let launches=self.entries.get(&i).into_iter().flatten().map(|&p|index(p)).collect();
        let attachment=|to:P,arrival,claims,length|Attachment{
            from:index(link.from.p),departure:link.from.d as usize,to:index(to),arrival,claims,length};
        let (options,original)=if let Some(work)=self.targets.get(&i) {
            let old=work.choices.len()-1;
            let items=work.choices.iter().enumerate().map(|(k,v)| {
                let direction=if k==old {arrive}else{usize::from(v.pin.d)|4|(arrive&8)};
                let claims=v.track.iter().copied().chain(v.arms.iter().map(|v|v.0)).chain(v.guard).map(index).collect();
                attachment(v.pin.p,direction,claims,v.track.len())
            }).collect();
            (items,work.choices[old].track.len())
        } else {
            (vec![attachment(link.to.p,arrive,vec![],0)],0)
        };
        req.domains.push(Domain{net:req.nets.len(),launches,options,original});
    }

    pub fn install(&self,b:&mut Board,links:&mut [Link],choices:&[(usize,usize,usize)],fluid_count:usize,w:i32)->Answer<BTreeSet<P>>{
        let mut moves=BTreeMap::new();
        let mut install=Vec::new();
        let mut remove=BTreeSet::new();
        for &(net,k,source) in choices {
            let i=net-fluid_count;
            let link=&mut links[i];
            if self.entries.contains_key(&i){
                let slot=P(source as i32%w,source as i32/w);
                moves.insert(link.from.p,slot);
                link.from.p=slot;
            }
            if let Some(work)=self.targets.get(&i) {
                if k+1==work.choices.len(){continue;}
                let choice=&work.choices[k];
                let original=work.choices.last().unwrap();
                remove.extend(&original.track);
                remove.extend(&work.hands);
                for (&old,&(pivot,d)) in work.hands.iter().zip(&choice.arms){
                    let mut hand=b.entities[b.occ[&old]].clone();
                    hand.pos=pivot;
                    hand.d=d;
                    install.push(hand);
                }
                for &p in &choice.track {
                    let mut belt=b.entities[b.occ[&link.to.p]].clone();
                    belt.pos=p;
                    belt.d=choice.pin.d;
                    install.push(belt);
                }
                link.to=choice.pin;
            }
        }
        if !moves.is_empty(){
            let mut ports=Vec::new();
            for (&p,&q) in &moves{
                let id=b.occ.remove(&p).ok_or("进料口缺少实体")?;
                ports.push((q,id));
                b.reserved.insert(p);
            }
            for (q,id) in ports{
                b.entities[id].pos=q;
                b.reserved.remove(&q);
                if b.occ.insert(q,id).is_some(){return Err("边界进料位置冲突".into());}
            }
            for (p,_,_) in &mut b.ports{if let Some(&q)=moves.get(p){*p=q;}}
            b.feeder_load=b.feeder_load.iter().map(|(&p,&r)|(moves.get(&p).copied().unwrap_or(p),r)).collect();
        }
        b.hands.retain(|(pins,_)|pins.iter().all(|p|!remove.contains(p)));
        b.remove_unwired(&remove);
        for e in install {b.insert(e)?;}
        Ok(remove)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Job;
    use serde_json::json;

    fn assembly() -> (Board,Link) {
        let mut board=Board::default();
        let recipe=board.add("assembling-machine-2",P(8,4),N,json!({})).unwrap();
        board.entities[recipe].recipe="iron-gear-wheel".into();
        board.add("fast-inserter",P(6,4),W,json!({})).unwrap();
        let from=P(0,5);
        board.port(from,"iron-plate",false).unwrap();
        for p in [P(5,4),P(5,5)] {
            board.belt(p,N).unwrap();
            board.tag(p,"iron-plate");
        }
        let link=Link{from:Pin::new(from,E),to:Pin::new(P(5,5),N),item:"iron-plate".into(),rate:1.};
        (board,link)
    }

    #[test]
    fn the_inventory_and_its_track_are_assigned_by_the_path_search() -> Answer<()> {
        let (mut b,link)=assembly();
        let job=Job::parse(r#"{"allocation":{"inventory_contacts":true}}"#)?;
        let size=P(12,9);
        let links=[link];
        let domain=Terminals::collect(&b,size,&links,false,true,true);
        assert!(domain.targets[&0].choices.iter().any(|v|v.arms[0].0==P(6,5)));
        negotiated(&mut b,size,&links,0,&Default::default(),&job)?;
        let arm=b.get(P(6,5)).unwrap();
        let hit=arm.stroke().unwrap();
        assert_eq!(b.get(hit.drop.tile).unwrap().recipe,"iron-gear-wheel");
        assert_eq!(hit.pickup.tile,P(5,5));
        for x in 1..=5 {assert!(b.feeds_belt(P(x,5),E));}
        assert!(b.get(P(5,4)).is_none());
        assert!(b.get(P(6,4)).is_none());
        Ok(())
    }

    #[test]
    fn observed_tracks_and_multi_item_contacts_keep_their_pins() {
        let (mut b,mut link)=assembly();
        let size=P(12,9);
        let attached=|b:&Board,link:&Link|Terminals::collect(b,size,std::slice::from_ref(link),false,true,true).active(0);
        assert!(attached(&b,&link));
        link.item.push_str("|steel-plate");
        assert!(!attached(&b,&link));
        link.item="iron-plate".into();
        let tap=b.occ[&P(5,4)];
        let arm=b.occ[&P(6,4)];
        b.wire(tap,arm,1);
        assert!(!attached(&b,&link));
    }

    #[test]
    fn independent_loaders_can_use_nonadjacent_rows_of_one_material() -> Answer<()> {
        let mut b=Board::default();
        let mut links=vec![];
        for (y,target) in [(4,1),(5,8)] {
            let p=P(0,y);
            b.port(p,"iron-plate",false)?;
            b.feeder_load.insert(p,y as f64);
            let q=P(9,target);
            b.belt(q,E)?;
            links.push(Link{from:Pin::new(p,E),to:Pin::new(q,E),item:"iron-plate".into(),rate:y as f64});
        }
        let grouped=Job::parse(r#"{"allocation":{"movable_inputs":true}}"#)?;
        let mut contiguous=b.clone();
        negotiated(&mut contiguous,P(11,10),&links,0,&Default::default(),&grouped)?;
        assert_eq!(contiguous.ports,b.ports);
        assert_eq!(contiguous.feeder_load,b.feeder_load);
        let job=Job::parse(r#"{"allocation":{"movable_inputs":true,"group_inputs":false}}"#)?;
        negotiated(&mut b,P(11,10),&links,0,&Default::default(),&job)?;
        assert_eq!(b.ports[0].0,P(0,1));
        assert_eq!(b.ports[1].0,P(0,8));
        assert_eq!(b.feeder_load[&P(0,1)],4.);
        assert_eq!(b.feeder_load[&P(0,8)],5.);
        for y in [1,8]{for x in 1..9 {assert!(b.feeds_belt(P(x,y),E));}}
        Ok(())
    }
}

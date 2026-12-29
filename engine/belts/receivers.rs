//! The last branch of a material path may pass its consumers more than once.
//! Bind pickups to the incoming run, or put a woven lane on a parallel run.
//! No permutation crosses a splitter, circuit reader, side load or discharge.
use super::{economy, tracks};
use crate::board::*;
use crate::catalog::data;
use crate::inserters::{self, LONG};
use crate::plan::{Job, Plan};
use std::collections::{BTreeMap,BTreeSet};
mod pivots;

struct Chain {
    line: Vec<P>,
    start: usize,
    taps: Vec<Tap>,
    items: Vec<String>,
}

struct Tap {
    hand: P,
    target: usize,
}

struct Network {
    back: Vec<Vec<usize>>,
    out: Vec<Vec<usize>>,
    locks: BTreeSet<P>,
    hands: BTreeMap<P, Vec<usize>>,
}

impl Network {
    fn read(b:&Board) -> Self {
        let (out,back)=tracks(b);
        let mut locks=economy::monitored(b,&out,&back);
        let mut hands=BTreeMap::<P,Vec<usize>>::new();
        for (i,e) in b.entities.iter().enumerate() {
            if let Some(s)=e.stroke(){
                locks.insert(s.drop.tile);
                hands.entry(s.pickup.tile).or_default().push(i);
            }
            if let Some(v)=e.ejection() {locks.insert(v.tile);}
        }
        for t in &b.tails {
            locks.extend(t.channel());
            locks.insert(t.drop);
        }
        for &(p,_,output) in &b.ports {
            if !output {locks.insert(p.step(E,1));}
        }
        Self{out,back,locks,hands}
    }

    fn chain(&self, b:&Board, plan:&Plan, end:P)->Option<Chain>{
        let mut i=*b.occ.get(&end)?;
        if !self.out[i].is_empty(){return None;}
        let mut line=Vec::new();
        loop {
            let e=&b.entities[i];
            if self.locks.contains(&e.pos) || BeltTier::by_name(&e.name).is_none(){break;}
            let [j]=self.back[i][..] else{break;};
            if self.out[j].len()!=1{break;}
            line.push(e.pos);
            i=j;
        }
        line.reverse();
        let d=b.get(end)?.d;
        let start=line.iter().rposition(|&p|b.get(p).unwrap().d!=d).map_or(0,|i|i+1);
        let mut taps=vec![];
        let mut seen=BTreeSet::new();
        let mut items=Vec::new();
        for &p in &line[start..] {
            for &id in self.hands.get(&p).into_iter().flatten(){
                let arm=&b.entities[id];
                if self.locks.contains(&arm.pos) || arm.hand_reach()!=Some(1) || arm.d%2==d%2
                    || arm.attrs.get("items").is_some() || arm.attrs.get("use_filters")==Some(&serde_json::Value::Bool(true))
                    || arm.attrs.get("override_stack_size").is_some(){return None;}
                let target=b.occ.get(&arm.stroke()?.drop.tile).copied()?;
                if !seen.insert(target){return None;}
                let machine=&b.entities[target];
                let op=plan.processes.iter().find(|u|u.recipe==machine.recipe)?;
                let mut cargo=arm.cargo.iter().flat_map(|k|k.split('|')).map(str::to_owned).collect::<Vec<_>>();
                cargo.sort();
                cargo.dedup();
                if cargo.is_empty() || cargo.len()>2 || (!items.is_empty() && items!=cargo) {return None;}
                items=cargo;
                let mut rate=0.;
                let towers=if op.beacons {crate::towers::coverage_on(b,machine.pos,machine.size)} else {0};
                for k in &items {rate+=op.inputs.get(k)? * op.capacity(towers);}
                let stack=items.iter().map(|k|data().stack(k)).min()?;
                let utilization=if items.len()>1 {0.7}else{1.};
                if !inserters::long_feed(rate/utilization,stack){return None;}
                taps.push(Tap{hand:arm.pos,target});
            }
        }
        if taps.is_empty(){return None;}
        Some(Chain{line,start,taps,items})
    }
}

#[derive(Clone,Copy)]
struct Slot {
    p:P,
    d:u8,
    index:usize,
}

struct Change {
    slots: Vec<Slot>,
    cut: usize,
    across: Option<u8>,
}

impl Chain {
    fn domains(&self,b:&Board,power:&BTreeSet<P>)->Vec<Vec<Slot>>{
        if self.start==0{return vec![];}
        let ids=self.line[..self.start].iter().enumerate().map(|(i,&p)|(p,i)).collect::<BTreeMap<_,_>>();
        let long=&data().inserters[LONG];
        let mut options=Vec::new();
        for tap in &self.taps {
            let mut slots=vec![];
            for q in b.entities[tap.target].tiles(){
                for d in [N,E,S,W] {
                    let origin=long.stroke(P::default(),d);
                    let p=q-origin.drop.tile;
                    let pickup=p+origin.pickup.tile;
                    let Some(&index)=ids.get(&pickup) else{continue;};
                    let Some(belt)=b.get(pickup) else{continue;};
                    if belt.d%2==d%2 || !belt.name.ends_with("transport-belt") || b.bend(belt).is_some()
                        || b.reserved.contains(&p)
                        || b.get(p).is_some_and(|e|!e.is_pole() && !matches!(e.name.as_str(),"pipe"|"pipe-to-ground")) {continue;}
                    slots.push(Slot{p,d,index});
                }
            }
            if slots.is_empty(){return vec![];}
            slots.sort_by_key(|s|(b.get(s.p).is_some(),!power.contains(&s.p),s.index,s.p));
            options.push(slots);
        }
        options
    }

    fn parallel(&self,b:&Board)->Option<Change>{
        let mut slots=vec![];
        let side=b.get(self.taps[0].hand)?.d;
        let d=b.get(*self.line.last()?)?.d;
        let long=&data().inserters[LONG];
        for t in &self.taps {
            let arm=b.get(t.hand)?;
            let s=long.stroke(t.hand,side);
            if arm.d!=side || b.occ.get(&s.drop.tile)!=Some(&t.target)
                || s.pickup.tile!=arm.stroke()?.pickup.tile.step(side,1){return None;}
            slots.push(Slot{p:t.hand,d:side,index:0});
        }
        let start=self.line[self.start];
        let end=*self.line.last()?;
        let (lo,hi)=b.production_bounds()?;
        let head=start.step(side,1);
        if !b.get(start)?.name.ends_with("-belt") || start.step(d,start.distance(end))!=end
            || !(0..=start.distance(end)).all(|n| {
                let q=head.step(d,n);
                (q-lo).inside(hi-lo) && b.get(q).is_none() && !b.reserved.contains(&q)
            }){return None;}
        Some(Change{cut:self.start,across:Some(side),slots})
    }

    fn build(&self,b:&Board,net:&Network,change:Change)->Option<Board>{
        let old=&self.line[change.cut..];
        let removed=old.iter().copied().collect::<BTreeSet<_>>();
        let mut next=b.clone();
        if change.across.is_none(){
            if removed.iter().any(|p|net.hands.contains_key(p) && !self.line[self.start..].contains(p)) {return None;}
        }
        let anchors=self.taps.iter().map(|t|t.hand).collect::<BTreeSet<_>>();
        next.hands.retain(|(used,_)|used.iter().all(|p|!anchors.contains(p)));
        for (t,s) in self.taps.iter().zip(&change.slots){
            let id=next.occ.remove(&t.hand)?;
            if next.occ.insert(s.p,id).is_some(){return None;}
            let e=&mut next.entities[id];
            e.name=LONG.to_owned();
            e.d=s.d;
            e.pos=s.p;
        }
        if next.tunnels.iter().any(|t|removed.contains(&t.a)!=removed.contains(&t.b)){return None;}
        next.tunnels.retain(|t| !removed.contains(&t.a));
        next.remove_unwired(&removed);
        let mut head=Vec::new();
        let terminal=if let Some(side)=change.across {
            let start=*old.first()?;
            let end=*old.last()?;
            let d=b.get(end)?.d;
            let kind=BeltTier::by_name(&b.get(start)?.name)?.ground;
            let points=std::iter::once((start,side)).chain((0..=start.distance(end)).map(|n|(start.step(side,1).step(d,n),d)));
            for (p,d) in points {
                let id=next.add(kind,p,d,serde_json::json!({})).ok()?;
                next.entities[id].cargo.clone_from(&self.items);
                head.push(p);
            }
            end.step(side,1)
        }else{self.line[change.cut-1]};
        next.open_spans().ok()?;
        let (out,back)=tracks(&next);
        if !out[*next.occ.get(&terminal)?].is_empty(){return None;}
        for (i,&p) in head.iter().enumerate(){
            let id=*next.occ.get(&p)?;
            if back[id].len()!=1 || (i>0 && back[id]!=[next.occ[&head[i-1]]]){return None;}
        }
        for slot in &change.slots{
            let pickup=next.get(slot.p)?.stroke()?.pickup.tile;
            if !next.get(pickup)?.name.ends_with("transport-belt"){return None;}
        }
        next.check_belt_spans().ok()?;
        crate::pipeline::check(&next,crate::pipeline::LIMIT).ok()?;
        if !next.ports.is_empty(){crate::import::check_edges(&next).ok()?;}
        Some(next)
    }
}

fn pairs(b:&Board)->usize {
    b.tunnels.iter().filter(|t|t.layer!=3).count()
}

fn improve(b:&Board,job:&Job,plan:&Plan)->Option<Board>{
    let net=Network::read(b);
    let power=crate::power::supplied_tiles(b,job).ok()?;
    let mut returns=vec![];
    let mut parallels=vec![];
    for &p in net.hands.keys() {
        let Some(chain)=net.chain(b,plan,p) else{continue;};
        let choices=chain.domains(b,&power);
        if !choices.is_empty() {
            returns.push((chain,choices));
        } else {
            parallels.push(chain);
        }
    }
    let mut cleared=None;
    let initial=pairs(b);
    let mut result=None;
    // Removing a return changes the available straight tracks. Compare
    // every receiver on the incoming path before opening the shared weave.
    for (chain,choices) in returns {
        for vacate in [false,true] {
            let source=if vacate {
                if job.power.get("alignment").is_some_and(|v|v=="strict") || data().lightning.contains_key(&plan.surface) {break;}
                let Some(base)=cleared.get_or_insert_with(||crate::power::without_service_grid(b)).as_ref()else{break;};
                base
            }else{b};
            let Some((layout,change))=pivots::solve(source,&choices)else{continue;};
            let connect=change.slots.iter().any(|s|!power.contains(&s.p));
            let saved=chain.line[change.cut-1..].windows(2)
                .map(|p|p[0].distance(p[1])).sum::<i32>();
            if saved<=0 {continue;}
            let Some(mut next)=chain.build(&layout,&net,change)else{continue;};
            if vacate {
                let Some(ready)=crate::power::supply_moves(&next,job,&plan.surface) else{continue;};
                next=ready;
            }else if connect {
                let Some(ready)=crate::power::cover_moves(&next,job,&plan.surface) else{continue;};
                next=ready;
            }
            if pairs(&next)<=initial && result.as_ref().is_none_or(|(n,_)|saved>*n) {
                result=Some((saved,next));
                break;
            }
        }
        parallels.push(chain);
    }
    if let Some((_,v))=result{return Some(v);}
    for chain in parallels {
        if !chain.line[chain.start..].iter().any(|p|b.get(*p).unwrap().attrs["type"]=="input"){continue;}
        let Some(change)=chain.parallel(b) else{continue;};
        let Some(next)=chain.build(b,&net,change) else{continue;};
        let saved=initial.saturating_sub(pairs(&next)) as i32;
        if saved>0 && result.as_ref().is_none_or(|(n,_)| saved>*n) {
            result=Some((saved,next));
        }
    }
    result.map(|(_,v)|v)
}

pub(crate) fn retap(b:&Board,job:&Job,plan:&Plan)->Option<Board>{
    if !inserters::allowed(LONG) || !data().allowed(LONG,&plan.surface) {return None;}
    let mut result=None;
    // Each edit replaces one or more short pickups. A long pickup cannot
    // be a member of a subsequent movable group.
    while let Some(mut next)=improve(result.as_ref().unwrap_or(b),job,plan){
        economy::size(&mut next,plan);
        if next.check_belt_pairs().is_err(){break;}
        result=Some(next);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(returning:bool)->Board{
        let mut b=Board::default();
        let id=b.add("assembling-machine-3",P(6,5),N,json!({})).unwrap();
        b.entities[id].recipe="advanced-circuit".into();
        b.add("inserter",P(6,3),N,json!({})).unwrap();
        for item in ["plastic-bar","electronic-circuit"] { b.tag(P(6,3),item); }
        b.add("steel-chest",P(10,1),N,json!({})).unwrap();
        b.add("medium-electric-pole",P(1,1),N,json!({})).unwrap();
        b.add("medium-electric-pole",P(7,7),N,json!({})).unwrap();
        if returning {
            for x in 3..=10 {b.belt(P(x,9),W).unwrap();}
            for y in 3..=9 {b.belt(P(2,y),N).unwrap();}
        }else{b.belt(P(1,2),E).unwrap();}
        b.belt(P(2,2),E).unwrap();
        b.underground(P(3,2),P(6,2),E,1).unwrap();
        b.underground(P(5,2),P(9,2),E,7).unwrap();
        b
    }

    fn load()->(Job,Plan){
        let j=Job::parse(r#"{"per_min":{"advanced-circuit":10},"raw":["plastic-bar","electronic-circuit","copper-cable"],"buildings":{"advanced-circuit":"assembling-machine-3"},"beacons":false,"machine_modules":false,"power":{"pole":"medium-electric-pole"},"quality":{"machines":"normal","inserters":"normal"}}"#).unwrap();
        let p=crate::plan::for_layout(&j).unwrap();
        (j,p)
    }

    #[test]
    fn a_crossed_run_can_move_to_the_free_side_of_its_pickups(){
        let b=row(false);
        let (j,plan)=load();
        let net=Network::read(&b);
        let chain=net.chain(&b,&plan,P(6,2)).expect("two-level terminal");
        assert!(chain.parallel(&b).is_some());
        let after=retap(&b,&j,&plan).unwrap();
        let arm=after.get(P(6,3)).unwrap();
        assert_eq!(arm.name,LONG);
        assert_eq!(arm.stroke().unwrap().pickup.tile,P(6,1));
        assert_eq!(arm.stroke().unwrap().drop.tile,P(6,5));
        assert!(after.tunnels.is_empty());
        assert_eq!(after.get(P(6,2)).unwrap().name,EXPRESS);
        assert_eq!(b.get(P(6,3)).unwrap().name,"inserter");
    }

    #[test]
    fn an_incoming_run_can_serve_the_same_machine_on_the_opposite_side(){
        let b=row(true);
        let (j,plan)=load();
        let net=Network::read(&b);
        let chain=net.chain(&b,&plan,P(6,2)).expect("two-level terminal");
        assert!(chain.parallel(&b).is_some());
        let after=retap(&b,&j,&plan).unwrap();
        let hand=after.entities.iter().find(|h|h.name==LONG).unwrap();
        let swing=hand.stroke().unwrap();
        assert_eq!(swing.pickup.tile.1,9);
        assert_eq!(after.get(swing.drop.tile).unwrap().recipe,"advanced-circuit");
        assert!(after.get(P(2,5)).is_none());
        assert!(after.get(P(6,3)).is_none());
    }

    #[test]
    fn locked_pickups_and_occupied_second_tracks_stay_fixed(){
        let (j,plan)=load();
        let mut b=row(false);
        b.wires.push([b.occ[&P(6,3)]+1,1,1,1]);
        assert!(retap(&b,&j,&plan).is_none());
        b.wires.clear();
        b.add("pipe",P(4,1),N,json!({})).unwrap();
        assert!(retap(&b,&j,&plan).is_none());
    }
}

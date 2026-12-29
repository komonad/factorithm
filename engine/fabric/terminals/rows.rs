//! Every hand keeps the same inventory and reach. Project the candidate
//! pivots onto each conveyor axis, intersect the available rows, then
//! match hands to distinct pivots inside the proposed pickup interval.
use super::*;

#[derive(Clone, Copy)]
struct Slot {
    arm:P,
    direction:u8,
    pickup:P,
    along:i32,
}

fn match_interval(options:&[Vec<Slot>],start:i32,end:i32)->Option<Vec<Slot>> {
    // A free pivot terminates an alternating path. Updating it backwards
    // preserves the existing matches until the new one is complete.
    let mut owned=BTreeMap::<P,usize>::new();
    let mut slots=vec![None;options.len()];
    for root in 0..options.len() {
        let mut parent=BTreeMap::new();
        let mut pending=vec![root];
        parent.insert(root,None);
        let (mut id,mut pick)='found:loop{
            let i=pending.pop()?;
            for &slot in &options[i]{
                if !(start..=end).contains(&slot.along){continue;}
                let Some(&j)=owned.get(&slot.arm) else{break 'found (i,slot)};
                if let std::collections::btree_map::Entry::Vacant(v)=parent.entry(j) {
                    v.insert(Some((i,slot)));
                    pending.push(j);
                }
            }
        };
        loop {
            owned.insert(pick.arm,id);
            slots[id]=Some(pick);
            let Some(prev)=parent[&id] else{break};
            (id,pick)=prev;
        }
    }
    slots.into_iter().collect()
}

fn project(p:P,d:u8)->i32 {
    match d {E=>p.0,S=>p.1,W=>-p.0,_=>-p.1}
}

pub(super) fn positions(
    b:&Board, size:Option<P>, link:&Link, locks:&Index, ids:&[usize], track:&[P],
)->Vec<Binding>{
    let mut choices=Vec::new();
    let held=ids.iter().map(|&id|b.entities[id].pos).chain(track.iter().copied()).collect::<BTreeSet<_>>();
    let open=|p:P| size.is_none_or(|s|p.inside(s) && p.0>0 && p.0<s.0-1) &&
        (held.contains(&p) || b.get(p).is_none() && !b.reserved.contains(&p)
            && !locks.fixed.contains(&p) && !locks.incidences.contains_key(&p));
    let free_belt=|belt:P|open(belt)&&[N,E,S,W].into_iter().all(|a|{
        let q=belt.step(a,-1);
        !b.feeds_belt(q,a) || held.contains(&q) || q==link.from.p && link.from.d==a
    });
    let mut rows=BTreeMap::new();
    for (i,&id) in ids.iter().enumerate(){
        let e=&b.entities[id];
        let machine=b.get(e.stroke().unwrap().drop.tile).unwrap();
        let mut moved=e.clone();
        moved.pos=P::default();
        for d in [e.d,(e.d+1)%4,(e.d+3)%4,e.d^2] {
            moved.d=d;
            let Some(stroke)=moved.stroke() else{continue;};
            for to in machine.tiles(){
                let arm=to-stroke.drop.tile;
                let belt=arm+stroke.pickup.tile;
                if !open(arm) || !free_belt(belt) {continue;}
                if ids.len()==1 && belt.step(d^2,1)==arm {
                    choices.push(Binding {pin:Pin::new(belt,d^2),arms:vec![(arm,d)],track:vec![belt],guard:None});
                    continue;
                }
                for axis in [(d+1)%4,(d+3)%4] {
                    let key=(axis,project(belt,(axis+1)%4));
                    let options=rows.entry(key).or_insert_with(||vec![Vec::new();ids.len()]);
                    options[i].push(Slot{arm,direction:d,pickup:belt,along:project(belt,axis)});
                }
            }
        }
        rows.retain(|_,v|!v[i].is_empty());
    }
    for ((axis,_),options) in rows{
        if options.iter().any(Vec::is_empty){continue;}
        let min_end=options.iter().map(|v|v.iter().map(|s|s.along).min().unwrap()).max().unwrap();
        let max_start=options.iter().map(|v|v.iter().map(|s|s.along).max().unwrap()).min().unwrap();
        let points=options.iter().flatten().map(|q|q.along).collect::<BTreeSet<_>>();
        for &start in points.range(..=max_start){
            for &end in points.range(min_end.max(start)..){
                let Some(slots)=match_interval(&options,start,end)else{continue;};
                let first=slots.iter().min_by_key(|s|s.along).unwrap();
                let last=slots.iter().max_by_key(|s|s.along).unwrap();
                if first.along!=start || last.along!=end{continue;}
                let line=(0..=end-start).map(|k|first.pickup.step(axis,k)).collect::<Vec<_>>();
                if !line.iter().all(|&p|free_belt(p)){break;}
                let exit=last.pickup.step(axis,1);
                let guard=if size.is_some_and(|s| !exit.inside(s)) || b.get(exit).is_some_and(|e|
                    !held.contains(&exit)&&BeltTier::component(&e.name).is_none()&&e.name!=LOAD) {
                    None
                }else if open(exit){Some(exit)}else{continue;};
                let arms=slots.iter().map(|s|(s.arm,s.direction)).collect::<Vec<_>>();
                choices.push(Binding{pin:Pin::new(first.pickup,axis),arms,track:line,guard});
            }
        }
    }
    choices
}

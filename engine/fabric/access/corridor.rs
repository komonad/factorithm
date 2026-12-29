//! The installed hand positions, lane headings, splitters, readers, and
//! external contacts define the pins of the residual routing problem.
use super::*;
use crate::router::corridor::{self,Wire};
use crate::report::hull;

fn pins(b:&Board) -> Contacts {
    let mut set=Contacts::new(b);
    // A receiver meters both full lanes on its approach tile.
    for e in b.entities.iter().filter(|e|e.name==LOAD && e.attrs["type"]=="input"){
        let p=e.pos.step(e.d,-1);
        set.fixed.insert(p);
        if let Some(&q)=set.mouths.get(&p){set.fixed.insert(q);}
    }
    set
}

pub(crate) fn exchange(b:&Board,passes:usize) -> Option<Board> {
    if b.entities.iter().any(|e|e.name==HEAT || e.name==TOWER) {return None}
    let primary=crate::inserters::tiers().primary();
    let (lo,hi)=b.bounds();
    let size=hi-lo;
    crate::fabric::check_grid(size).ok()?;
    let index=|p:P|(p-lo).index(size.0);
    let point=|i:usize|lo+P(i as i32%size.0,i as i32/size.0);
    let set=pins(b);
    let mut free=BTreeSet::new();
    let mut runs=Vec::new();
    let mut wires=vec![];
    for &start in &set.roots {
        let Some(r)=Segment::trace(b,&set,start) else {continue};
        if r.kind!=primary.ground || !r.freed.is_disjoint(&free) || r.length<2
            || !set.fixed.contains(&r.end.p) && b.get(r.end.p).is_some_and(|e|tier(&e.name).is_some()) {continue}
        let mut p=start.next();
        let mut steps=vec![];
        while p!=r.end.p {
            let e=b.get(p)?;
            let z=if e.name==r.kind {p}else{*set.mouths.get(&p)?};
            steps.push((index(p),index(z),usize::from(e.d)+4*usize::from(p!=z)));
            p=z.step(e.d,1);
        }
        wires.push(Wire{from:(index(start.p),start.d as usize),to:(index(r.end.p),r.end.d as usize),steps});
        free.extend(&r.freed);
        runs.push(r);
    }
    if wires.is_empty(){return None}
    let mut blocked=Vec::new();
    let n=size.area() as usize;
    for (y,(l,r)) in hull::spans(b,lo,hi).into_iter().enumerate(){
        for x in lo.0..hi.0 {
            let p=P(x,lo.1+y as i32);
            if free.contains(&p) {continue}
            if x<l || x>=r || b.occ.contains_key(&p) || set.fixed.contains(&p)
                || DIRS.iter().any(|&d|{let q=p.step(d,-1); !free.contains(&q) && feeds(b,q,d)}) {
                blocked.push(index(p));
            }
        }
    }
    for t in b.tunnels.iter().filter(|t|t.layer==primary.layer && !free.contains(&t.a)) {
        let offset=(1+(t.d%2) as usize)*n;
        blocked.extend([t.a,t.b].into_iter().chain(t.inside()).map(|p|offset+index(p)));
    }
    // An unpaired underground end can capture a passing belt of its tier.
    if b.entities.iter().any(|e|e.name==primary.underground && !set.mouths.contains_key(&e.pos)) {
        return None
    }
    let changed=corridor::exchange(size.0 as usize,size.1 as usize,&blocked,wires,passes)?;
    if changed.is_empty(){return None}
    let mut edits=vec![];
    for (i,steps) in changed {
        let run=runs[i].clone();
        let mut edit=Edit{ground:vec![],bores:vec![],used:BTreeSet::new(),length:0};
        for (x,y,k) in steps {
            let (a,z,d)=(point(x),point(y),(k%4) as u8);
            edit.length+=1+a.distance(z);
            edit.used.extend([a,z]);
            if a==z {edit.ground.push((a,d));} else {
                edit.bores.push(Tunnel{a,b:z,d,layer:primary.layer});
            }
        }
        edits.push((run,edit));
    }
    let mut next=b.clone();
    let saved=install(&mut next,&mut edits,&set);
    if saved<=0 {return None}
    next.check_belt_spans().ok()?;
    crate::pipeline::check(&next,crate::pipeline::LIMIT).ok()?;
    if !next.ports.is_empty(){crate::import::check_edges(&next).ok()?;}
    if curved_meter(&next).is_some() {return None}
    Some(next)
}

// A transverse crossing can rely on the last surface obstruction provided
// by an otherwise unrelated belt. Split a rejected transaction along its
// resource dependencies so all unblocked exchanges can still commit.
fn install(b:&mut Board,edits:&mut [(Segment,Edit)],set:&Contacts)->i32 {
    let saving=edits.iter().map(|(r,e)|r.length-e.length).sum();
    if saving<=0 {return 0}
    if let Some(next)=transaction::rebuild(b,edits,set) {
        *b=next;
        return saving
    }
    if edits.len()<=1 {return 0}
    let mut groups=crate::solver::Components::new(edits.len());
    let mut owners=BTreeMap::new();
    for (i,(r,e)) in edits.iter().enumerate() {
        let mut reserve=|key| {
            if let Some(j)=owners.insert(key,i) {groups.join(i,j);}
        };
        for &p in r.freed.iter().chain(&e.used) {reserve((p,0u8));}
        for t in b.tunnels.iter().filter(|t|t.layer!=3 && r.freed.contains(&t.a)).chain(&e.bores) {
            for p in [t.a,t.b].into_iter().chain(t.inside()) {reserve((p,1+t.d%2));}
        }
    }
    let mut counts=BTreeMap::new();
    for i in 0..edits.len(){*counts.entry(groups.root(i)).or_insert(0usize)+=1;}
    if counts.len()<2 {return 0}
    let mut limit=0;
    let mut first=BTreeSet::new();
    for (&group,&count) in counts.iter().take(counts.len()-1){
        limit+=count;
        first.insert(group);
        if limit*2>=edits.len(){break}
    }
    let mut front=0;
    for i in 0..edits.len(){
        if first.contains(&groups.root(i)){
            edits.swap(front,i);
            front+=1;
        }
    }
    let (a,z)=edits.split_at_mut(front);
    install(b,a,set)+install(b,z,set)
}

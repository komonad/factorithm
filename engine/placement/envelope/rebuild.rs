use super::*;

pub(super) fn translate(b:&Board,by:&[P],removed:&BTreeSet<P>, extend:&BTreeMap<(usize,usize),usize>)->Option<Board> {
    let mut next=b.clone();
    let mut offsets=BTreeMap::new();
    let at=|p:P|b.occ.get(&p).map(|&i|by[i]);
    for (i,e) in b.entities.iter().enumerate().filter(|(_,e)|!e.recipe.is_empty()) {
        for s in e.sockets().ok()? {
            offsets.insert(e.pos+P(s.dx,s.dy),by[i]);
        }
    }
    for &(p,d,_) in &b.faces {
        if let Some(step)=at(p.step(d,-1)) {
            offsets.insert(p,step);
        }
    }
    for tail in &b.tails {
        if let Some(step)=at(tail.drop) {
            offsets.extend(tail.channel().map(|p|(p,step)));
        }
    }
    let shift=|p:P|p+at(p).or_else(||offsets.get(&p).copied()).unwrap_or_default();
    next.remove_unwired(removed);
    for points in next.pipes.values_mut().chain(next.terminals.values_mut()) {
        points.retain(|p|!removed.contains(p));
    }
    next.occ.clear();
    for (i,e) in next.entities.iter_mut().enumerate() {
        e.pos=shift(e.pos);
        for p in e.tiles() {
            if next.occ.insert(p,i).is_some() {return None}
        }
    }
    next.reserved=b.reserved.iter().copied().map(shift).collect();
    next.heat_clearance=b.heat_clearance.iter().copied().map(shift).collect();
    for p in next.power_reserve.iter_mut().chain(next.pipes.values_mut().flatten()).chain(next.terminals.values_mut().flatten()) {
        *p=shift(*p);
    }
    for (pins,pads) in &mut next.hands {
        for p in pins.iter_mut().chain(pads) {*p=shift(*p);}
    }
    next.openings=b.openings.iter().map(|(&p,name)|{
        let q=offsets.get(&p).map_or_else(||shift(p),|&d|p+d);
        (q,name.clone())
    }).collect();
    for (p,_,_) in &mut next.faces {*p=shift(*p);}
    for t in &mut next.tunnels {t.a=shift(t.a);t.b=shift(t.b);}
    for t in &mut next.tails {t.drop=shift(t.drop);}
    for (p,_,_) in &mut next.ports {*p=shift(*p);}
    next.tunnel_barriers=b.tunnel_barriers.iter().map(|(&p,&mask)|(shift(p),mask)).collect();
    next.feeder_load=b.feeder_load.iter().map(|(&p,&q)|(shift(p),q)).collect();
    if next.openings.len()!=b.openings.len() || next.feeder_load.len()!=b.feeder_load.len() {
        return None;
    }
    // The belt on either side of a stretched edge keeps its tangent.
    // A new ground tile cannot take a side feed from a neighbouring line.
    let mut inserted=Vec::new();
    for (&(a,z),&source) in extend {
        let e=&b.entities[source];
        let distance=(b.entities[a].pos+by[a]).distance(b.entities[z].pos+by[z]);
        for step in 1..distance {
            let p=(e.pos+by[source]).step(e.d,step);
            let i=next.add(&e.name,p,e.d,e.attrs.clone()).ok()?;
            next.entities[i].cargo.clone_from(&e.cargo);
            inserted.push((p,e.d));
        }
    }
    for (p,d) in inserted {
        for side in [(d+1)%4,(d+3)%4] {
            if next.feeds_belt(p.step(side,-1),side){return None;}
        }
    }
    for (i,e) in b.entities.iter().enumerate().filter(|(_,e)| e.name.ends_with("inserter")) {
        let Some(station)=crate::contacts::Station::at(b,e) else {continue;};
        let pivot=e.pos+by[i];
        let source=station.contact(e.pos);
        let target=station.contact(pivot);
        if shift(source)==target {continue;}
        if !station.on_track(&next,pivot) || b.get(source)?.cargo!=next.get(target)?.cargo {
            return None;
        }
    }
    next.check_belt_spans().ok()?;
    crate::pipeline::check(&next,crate::pipeline::LIMIT).ok()?;
    if !b.ports.is_empty() { crate::import::check_edges(&next).ok()?; }
    if crate::fabric::access::curved_meter(&next).is_some() {return None}
    Some(next)
}

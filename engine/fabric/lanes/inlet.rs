//! The input tier occupies one full surface tile. Keep this tile in the
//! routing window when every loader has a compatible straight launch.
use super::*;

pub(crate) fn straight(draft:&Draft)->Option<Draft> {
    let mut next=draft.clone();
    let mut changed=false;
    for &(p,ref item,out) in &draft.b.ports {
        if out || draft.b.get(p).is_none_or(|e|e.name!=LOAD) {continue;}
        let at=p.step(E,1);
        if let Some(e)=draft.b.get(at) {
            if e.d!=E || !e.name.ends_with("transport-belt") || e.cargo.len()>1 ||
                e.attrs.get("control_behavior").is_some() {return None;}
            continue;
        }
        if draft.b.reserved.contains(&at) || !at.inside(draft.size) ||
            [N,S].into_iter().any(|d|access::feeds(&draft.b,at.step(d,-1),d)) {
            return None;
        }
        let mut links=next.links.iter_mut().filter(|l|l.from.p==p);
        let l=links.next()?;
        if links.next().is_some() || l.from.d!=E || l.item!=*item {return None;}
        let from=Pin::new(at,E);
        if from.next()!=l.to.p && (draft.b.reserved.contains(&from.next())
            || draft.b.get(from.next()).is_some_and(|e|!e.name.ends_with("inserter"))) {
            return None;
        }
        l.from=from;
        next.b.belt(at,E).ok()?;
        next.b.tag(at,item);
        changed=true;
    }
    changed.then_some(next)
}

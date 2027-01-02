//! Contacts that cannot slide form a rigid component on the active axis.
//! A removable belt tile may coincide with its successor. Its other contact
//! then continues on the same lane at the same tier.
use super::*;
use crate::solver::Components;

pub(super) struct Contacts {
    pub groups:Vec<usize>,
    pub count:usize,
    pub seams:BTreeMap<(usize,usize),usize>,
    pub extend:BTreeMap<(usize,usize),usize>,
    pub avoid:Vec<(usize,usize,i32)>,
}

pub(super) fn carrier(e:&Entity)->bool {
    e.name == LOAD || BeltTier::component(&e.name).is_some()
}

fn liquid(e:&Entity)->bool {
    matches!(e.name.as_str(), "pipe" | "pipe-to-ground" | "pump" | "overflow-valve" | "storage-tank" | FLUID)
}

fn exposed(e:&Entity, d:u8)->bool {
    liquid(e) && (e.name!="pipe-to-ground" || e.d==d)
}

fn solid(e:&Entity)->bool {
    e.name.ends_with("transport-belt") && e.attrs.get("control_behavior").is_none()
}

fn removable(b:&Board,axis:Axis,i:usize,keep:&BTreeSet<P>)->bool {
    let e=&b.entities[i];
    if !solid(e) || axis.other(P(0,0).step(e.d,1))!=0 || keep.contains(&e.pos) {
        return false;
    }
    let Some(tier)=BeltTier::by_name(&e.name)else{return false};
    // A surface segment can abut either mouth without changing lanes.
    // An output feeds its successor and an input accepts its predecessor.
    let inline=|k| b.get(e.pos.step(e.d,k)).is_some_and(|t| {
        t.d==e.d && t.cargo==e.cargo && (t.name==e.name && solid(t)
            || t.name==tier.underground && t.attrs["type"]==if k<0{"output"}else{"input"})
    });
    [-1,1].into_iter().all(inline) &&
        [1,3].into_iter().all(|k| {
            let side=(e.d+k)%4;
            b.get(e.pos.step(side,1)).is_none_or(|a|!carrier(a)||a.d!=side^2||a.attrs["type"]=="input")
        })
}

// The lower coordinate contracts onto its successor. At least the two
// end contacts of each run remain, including any connected pipe socket.
fn inline_pipe(b:&Board, axis:Axis, i:usize, keep:&BTreeSet<P>) -> bool {
    let e=&b.entities[i];
    if e.name!="pipe" || keep.contains(&e.pos) || e.attrs.get("control_behavior").is_some() {
        return false;
    }
    let along=if axis==Axis::X {E} else {S};
    [along,along^2].into_iter().all(|d| b.get(e.pos.step(d,1))
        .is_some_and(|n| n.name=="pipe" && n.cargo==e.cargo))
        && [along^1,along^3].into_iter().all(|d| b.get(e.pos.step(d,1))
            .is_none_or(|n| !exposed(n,d^2)))
}

mod reach;

impl Contacts {
    pub(super) fn read(b:&Board, axis:Axis, radius:i32) -> Option<Self> {
        Self::with_inventory_slack(b,axis,radius,false)
    }

    pub(super) fn with_inventory_slack(b:&Board, axis:Axis, radius:i32, movable:bool) -> Option<Self> {
        Self::build(b, axis, radius, movable, false)
    }

    pub(super) fn build(b:&Board, axis:Axis, radius:i32, movable:bool, tracks:bool) -> Option<Self> {
        Self::components(b, axis, radius, movable, tracks, false)
    }

    /// A service connection has a reach interval along the moving axis.
    /// Preserve every existing construction link. Signal wires may shorten
    /// without relying on prototype-specific connector offsets.
    pub(super) fn components(b:&Board, axis:Axis, radius:i32, movable:bool, tracks:bool, elastic:bool) -> Option<Self> {
        let mut uf=Components::new(b.entities.len());
        let anchors = tracks.then(||reach::Anchors::new(b));
        let mut keep=b.reserved.clone();
        let mut seams=BTreeMap::new();
        let mut extend=BTreeMap::new();
        let mut avoid=vec![];
        if let Some(lock)=&anchors {lock.preserve_order(b,axis,&mut avoid);}
        let mut rovers=vec![];
        let mut loaders=BTreeMap::new();
        if tracks {
            keep.extend(b.openings.keys().copied());
            keep.extend(b.faces.iter().map(|(p,_,_)|*p));
            for e in b.entities.iter().filter(|e|!e.recipe.is_empty()) {
                for s in e.sockets().ok()? {keep.insert(e.pos+P(s.dx,s.dy));}
            }
        }
        for &[a,k,z,_] in &b.wires {
            keep.extend(b.entities[a-1].tiles());
            keep.extend(b.entities[z-1].tiles());
            if k!=5 {
                if elastic {
                    let x=axis.along(b.entities[a-1].pos-b.entities[z-1].pos);
                    if x<0 {avoid.push((a-1,z-1,-x));avoid.push((z-1,a-1,0));}
                    else {avoid.push((z-1,a-1,x));avoid.push((a-1,z-1,0));}
                }else{
                    uf.join(a-1,z-1);
                }
            }
        }
        for tail in &b.tails {
            keep.extend(tail.channel());
            keep.extend((-2..=0).map(|n|tail.drop.step(tail.forward,n)));
        }
        for (i,e) in b.entities.iter().enumerate() {
            if e.recovery.is_some() {
                keep.extend(e.tiles());
            }
            if e.name.ends_with("inserter") {
                let hand=e.stroke()?;
                for p in [hand.pickup.tile,hand.drop.tile] {
                    keep.insert(p);
                    let j=*b.occ.get(&p)?;
                    let device=&b.entities[j];
                    if movable && !device.recipe.is_empty() && data().machines.contains_key(&device.name) {
                        // A hand may move anywhere along a machine inventory.
                        // Keep its actual endpoint inside the translated footprint.
                        let w=axis.along(device.size);
                        let left=axis.along(p-device.pos)+w/2;
                        avoid.push((j,i,left));
                        avoid.push((i,j,w-1-left));
                    } else if let Some(span) = anchors.as_ref()
                        .and_then(|r|r.slide(b,i,p,axis,radius)) {
                        for &(a,z,space) in &span {
                            keep.insert(b.entities[if a==i {z} else {a}].pos);
                            avoid.push((a,z,space));
                        }
                    } else {
                        uf.join(i,j);
                    }
                }
            } else if e.name=="recycler" {
                let p=e.recycler_drop();
                keep.insert(p);
                uf.join(i,*b.occ.get(&p)?);
            } else if e.name=="roboport" {
                rovers.push(i);
            } else if e.name==LOAD && e.attrs["type"]!="input" {
                if let Some(name)=e.attrs["filters"][0]["name"].as_str() {
                    if let Some(prev)=loaders.insert(name,i) { uf.join(i,prev); }
                }
            }
        }
        if elastic {
            let reach=crate::power::ports::LINK;
            for (index,&a) in rovers.iter().enumerate() {
                for &z in &rovers[..index] {
                    let d=b.entities[a].pos-b.entities[z].pos;
                    if d.0.abs().max(d.1.abs())<=reach {
                        let x=axis.along(d);
                        avoid.push((a,z,reach-x));
                        avoid.push((z,a,reach+x));
                    }
                }
            }
        }else{
            uf.merge(&rovers);
        }
        super::repeat::keep_pitch(b,axis,&mut uf);
        for (i,e) in b.entities.iter().enumerate() {
            if e.name == BEACON || !e.recipe.is_empty() {
                for d in [E,S] {
                    let distance=if d==E {e.size.0} else {e.size.1};
                    let target=e.pos.step(d,distance);
                    if let Some(&j)=b.occ.get(&target) {
                        let t=&b.entities[j];
                        if t.name==e.name && t.recipe==e.recipe && t.pos==target {
                            uf.join(i,j);
                        }
                    }
                }
            }
        }
        for t in &b.tunnels {
            if axis.along(t.a)==axis.along(t.b) {
                uf.join(b.occ[&t.a],b.occ[&t.b]);
            }
        }
        if tracks {
            // Contract each straight interior towards its two end contacts.
            // The central seam stays connected through at least one edge.
            let dir=if axis==Axis::X {E} else {S};
            let mut interiors=b.entities.iter().enumerate()
                .filter(|(i,_)|inline_pipe(b,axis,*i,&keep))
                .map(|(i,e)|(axis.other(e.pos),axis.along(e.pos),i)).collect::<Vec<_>>();
            interiors.sort_unstable();
            for run in interiors.chunk_by(|a,b|a.0==b.0 && a.1+1==b.1) {
                let branched=|p:P| [dir^1,dir^3].into_iter().any(|d|
                    b.get(p.step(d,1)).is_some_and(|e|exposed(e,d^2)));
                let left=branched(b.entities[run[0].2].pos.step(dir^2,1));
                let right=branched(b.entities[run.last()?.2].pos.step(dir,1));
                let split=match (left,right) {
                    (true,false)=>0,
                    (false,true)=>run.len(),
                    _=>run.len().div_ceil(2),
                };
                for (n,&(_,_,i)) in run.iter().enumerate(){
                    let p=b.entities[i].pos;
                    let key=if n<split{(b.occ[&p.step(dir^2,1)],i)}
                            else{(i,b.occ[&p.step(dir,1)])};
                    seams.insert(key,i);
                }
            }
        }
        // Preserve empty forward cells and unused fluid sockets against a
        // new carrier arriving from either side in the displacement window.
        let mut exclude = |i:usize,p:P,predicate:&dyn Fn(&Entity)->bool| {
            for dx in -2*radius..=2*radius {
                if dx==0 {continue}
                if let Some(&j)=b.occ.get(&(p+axis.delta(dx))) {
                    if i!=j && predicate(&b.entities[j]) {
                        avoid.push(if dx>0 {(i,j,dx-1)} else {(j,i,-dx-1)});
                    }
                }
            }
        };
        for &(p,d,_) in &b.faces {
            if let Some(&owner)=b.occ.get(&p.step(d,-1)) {
                if let Some(&j)=b.occ.get(&p).filter(|&&j|liquid(&b.entities[j])) {
                    uf.join(owner,j);
                } else {
                    exclude(owner,p,&liquid);
                }
            }
        }
        for (i,e) in b.entities.iter().enumerate() {
            // A valve advances a route launch one tile beyond the actual
            // machine socket. Bind both contacts, including mirrored ports.
            if !e.recipe.is_empty() {
                for s in e.sockets().ok()? {
                    let p=e.pos+P(s.dx,s.dy);
                    if let Some(&j)=b.occ.get(&p).filter(|&&j|liquid(&b.entities[j])) {
                        uf.join(i,j);
                    } else {
                        exclude(i,p,&liquid);
                    }
                }
            }
            if carrier(e) && e.attrs["type"]!="input" {
                for p in e.tiles() {
                    let q=p.step(e.d,1);
                    let Some(&j)=b.occ.get(&q).filter(|&&j|carrier(&b.entities[j])) else {
                        exclude(i,q,&carrier);
                        continue
                    };
                    let key=if axis.along(p)<axis.along(q) {(i,j)} else {(j,i)};
                    let next=&b.entities[j];
                    let open=tracks && solid(e) && solid(next) && axis.along(p)!=axis.along(q)
                        && next.name==e.name && next.d!=e.d^2 && next.cargo==e.cargo
                        && !b.reserved.contains(&p) && !b.reserved.contains(&q)
                        && !anchors.as_ref().unwrap().wired(i,j);
                    if open {extend.insert(key,i);}
                    if removable(b,axis,i,&keep) {
                        seams.insert(key,i);
                    } else if !open { uf.join(i,j); }
                }
            } else if liquid(e) {
                for p in e.tiles() {
                    for d in [N,E,S,W] {
                        if !exposed(e,d) {continue}
                        let q=p.step(d,1);
                        if let Some(&j)=b.occ.get(&q).filter(|&&j|exposed(&b.entities[j],d^2)) {
                            let (a,z)=if axis.along(p)<axis.along(q) {(i,j)} else {(j,i)};
                            if !seams.contains_key(&(a,z)) {uf.join(i,j);}
                        } else {
                            exclude(i,q,&|t|exposed(t,d^2));
                        }
                    }
                }
            }
        }
        if elastic && b.entities.iter().any(|e|e.name==HEAT) {
            for &(a,z) in extend.keys() {
                avoid.push((z,a,0));
            }
            super::services::thermal(b,axis,&mut uf,&mut seams,&mut avoid)?;
        }
        let mut map=vec![usize::MAX;b.entities.len()];
        let mut count=0;
        let groups=(0..b.entities.len()).map(|i|{
            let root=uf.root(i);
            if map[root]==usize::MAX {map[root]=count;count+=1;}
            map[root]
        }).collect();
        Some(Self{groups,count,seams,avoid,extend})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn service_links_slide_within_their_reach() {
        let mut b=Board::default();
        let a=b.add("roboport",P(4,5),N,json!({})).unwrap();
        let z=b.add("roboport",P(53,5),N,json!({})).unwrap();
        let h=b.add("steel-chest",P(2,1),N,json!({})).unwrap();
        let k=b.add("steel-chest",P(9,1),N,json!({})).unwrap();
        b.wire(h,k,1);
        let pins=Contacts::components(&b,Axis::X,3,true,true,true).unwrap();
        assert_ne!(pins.groups[a],pins.groups[z]);
        assert!(pins.avoid.contains(&(z,a,1)));
        assert_ne!(pins.groups[h],pins.groups[k]);
        assert!(pins.avoid.contains(&(k,h,0)));
        assert!(pins.avoid.contains(&(h,k,7)));
        let pins=Contacts::build(&b,Axis::X,3,true,true).unwrap();
        assert_eq!(pins.groups[a],pins.groups[z]);
        assert_eq!(pins.groups[h],pins.groups[k]);
    }

    #[test]
    fn overflow_valve_stays_on_machine_even_when_the_route_starts_at_the_pipe() {
        let mut b=Board::default();
        let plant=b.add("chemical-plant",P(0,0),N,json!({})).unwrap();
        b.entities[plant].recipe="heavy-oil-cracking".into();
        let valve=b.add("overflow-valve",P(1,-2),S,json!({})).unwrap();
        let pipe=b.add("pipe-to-ground",P(1,-3),S,json!({})).unwrap();
        b.faces.push((P(1,-3),N,"heavy-oil".into()));
        for _ in 0..4 {
            for axis in [Axis::X,Axis::Y] {
                let c=Contacts::read(&b,axis,3).unwrap();
                assert_eq!(c.groups[plant],c.groups[valve]);
                assert_eq!(c.groups[valve],c.groups[pipe]);
            }
            b.rotate_cw();
        }
    }
}

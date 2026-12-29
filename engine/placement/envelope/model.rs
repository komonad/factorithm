use super::*;
use super::contacts::Contacts;
use super::profile::Profile;

struct Model<'a> {
    b:&'a Board,
    axis:Axis,
    radius:i32,
    pins:&'a Contacts,
    mobile:bool,
    g:Cut,
}

impl Model<'_> {
    fn separate(&mut self, i:usize,j:usize,room:i32) {
        let (a,b)=(self.pins.groups[i],self.pins.groups[j]);
        if a!=b && room<2*self.radius { self.g.separate(a,b,room); }
    }

    fn order(&mut self) {
        let axis=self.axis;
        let mut rows=BTreeMap::<i32,Vec<(i32,usize)>>::new();
        for (&p,&i) in &self.b.occ {
            rows.entry(axis.other(p)).or_default().push((axis.along(p),i));
        }
        for row in rows.values_mut() {
            row.sort_unstable();
            for window in row.windows(2) {
                let ((x,i),(y,j))=(window[0],window[1]);
                if i==j {continue}
                let free = y-x-1;
                let removable=self.pins.seams.contains_key(&(i,j));
                let can_grow=self.pins.extend.contains_key(&(i,j));
                if removable || can_grow {
                    self.separate(i,j,i32::from(removable));
                    if !can_grow { self.separate(j,i,0); }
                    self.g.price(self.pins.groups[i],-WIRE);
                    self.g.price(self.pins.groups[j],WIRE);
                } else {
                    self.separate(i,j,free);
                }
            }
        }
        for &(a,z,slack) in &self.pins.avoid {self.separate(a,z,slack);}
    }

    fn bores(&mut self) -> Option<()> {
        let b=self.b;
        let axis=self.axis;
        for t in &b.tunnels {
            let mut a=b.occ[&t.a];
            let mut z=b.occ[&t.b];
            let span=t.a.distance(t.b);
            if axis.along(t.a)!=axis.along(t.b) {
                if axis.along(t.a)>axis.along(t.b) {std::mem::swap(&mut a,&mut z);}
                // An unchanged order along a tunnel preserves pairing and
                // the crossing witness. Shortening also preserves reach.
                self.separate(a,z,span-if t.layer==3 {1} else {2});
                let spare=if self.mobile {
                    let reach=if t.layer==3 {data().pipe_reach} else {
                        BeltTier::by_name(&b.entities[a].name)?.reach()
                    };
                    (reach-span).max(0)
                } else {0};
                self.separate(z,a,spare);
                self.g.price(self.pins.groups[a],-WIRE);
                self.g.price(self.pins.groups[z],WIRE);
                continue
            }
            let mut support=None;
            for p in t.inside() {
                if let Some(&k)=b.occ.get(&p) {
                    let e=&b.entities[k];
                    let left=axis.along(e.pos)-axis.along(e.size)/2;
                    let room=axis.along(p)-left;
                    let right=axis.along(e.size)-1-room;
                    let key=(self.pins.groups[k]==self.pins.groups[a],room.min(right),room+right);
                    if support.is_none_or(|(score,_,_,_)|key>score) {
                        support=Some((key,k,room,right));
                    }
                }
                for dx in -2*self.radius..=2*self.radius {
                    if dx==0 { continue }
                    let Some(&j)=b.occ.get(&(p+axis.delta(dx))) else {continue};
                    let e=&b.entities[j];
                    if e.d%2==t.d%2 && e.name==b.entities[a].name {
                        if dx>0 { self.separate(a,j,dx-1); } else { self.separate(j,a,-dx-1); }
                    }
                }
            }
            if t.layer!=3 {
                let (_,k,left,right)=support?;
                self.separate(k,a,left);
                self.separate(a,k,right);
            }
        }
        Some(())
    }

    fn services(&mut self,job:&Job)->Option<()> {
        let (lo,hi,wire)=crate::power::reach(job).ok()?;
        let b=self.b;
        let poles=b.entities.iter().enumerate().filter(|(_,e)|e.is_pole()).collect::<Vec<_>>();
        let beacons=b.entities.iter().enumerate().filter(|(_,e)|e.name==BEACON).collect::<Vec<_>>();
        let axis=self.axis;
        for (i,e) in b.entities.iter().enumerate() {
            let origin=e.pos-P(e.size.0/2,e.size.1/2);
            if e.electrical() && !poles.is_empty() {
                let lower=origin-P(hi-1,hi-1);
                let upper=origin+e.size+P(lo-1,lo-1);
                let (j,l,r)=poles.iter().filter_map(|&(j,p)| {
                    if !(p.pos-lower).inside(upper-lower+P(1,1)) {return None}
                    Some((j,axis.along(p.pos-lower),axis.along(upper-p.pos)))
                }).max_by_key(|&(j,l,r)|(l.min(r),std::cmp::Reverse(j)))?;
                self.separate(i,j,l);
                self.separate(j,i,r);
            }
            if !e.recipe.is_empty() || data().machines.contains_key(&e.name) {
                let lower=origin-P(4,4);
                let upper=origin+e.size+P(3,3);
                for &(j,t) in &beacons {
                    let delta=t.pos-lower;
                    if axis.other(delta)<0 || axis.other(t.pos-upper)>0 {continue}
                    let l=axis.along(delta);
                    let r=axis.along(upper-t.pos);
                    // Preserve the complete incidence matrix. A new hit also
                    // changes productivity timing and inserter demand.
                    if l<0 {self.separate(j,i,-l-1);}
                    else if r<0 {self.separate(i,j,-r-1);}
                    else {
                        self.separate(i,j,l);
                        self.separate(j,i,r);
                    }
                }
            }
        }
        for &[a,k,z,_] in &b.wires {
            if k!=5 { continue }
            let d=b.entities[z-1].pos-b.entities[a-1].pos;
            let distance=wire.powi(2)-f64::from(axis.other(d)).powi(2);
            let cap=if crate::power::strict(job) && axis.other(d)!=0 {0} else {distance.sqrt().floor() as i32};
            let gap=axis.along(d);
            if gap.abs()>cap {return None}
            self.separate(z-1,a-1,cap-gap);
            self.separate(a-1,z-1,cap+gap);
        }
        Some(())
    }

    // A transfer between two unique counterparts has the widest pivot
    // domain when the machine projections coincide. Fan-in and fan-out
    // keep their overlapping windows without a preferred counterpart.
    fn faces(&mut self) {
        let b=self.b;
        let mut peers=BTreeMap::<(usize,bool),BTreeSet<usize>>::new();
        for e in &b.entities{
            let Some(s)=e.stroke()else{continue;};
            if self.axis.along(s.pickup.tile-s.drop.tile)!=0{continue;}
            let (Some(&a),Some(&z))=(b.occ.get(&s.pickup.tile),b.occ.get(&s.drop.tile))else{continue;};
            if b.entities[a].recipe.is_empty()||b.entities[z].recipe.is_empty(){continue;}
            let side=s.pickup.tile<s.drop.tile;
            peers.entry((a,side)).or_default().insert(z);
            peers.entry((z,!side)).or_default().insert(a);
        }
        for (&(a,side),neighbors) in &peers{
            if neighbors.len()!=1 {continue;}
            let z=*neighbors.first().unwrap();
            if a>=z || peers[&(z,!side)].len()!=1{continue;}
            let mark=|id:usize|(Some(self.pins.groups[id]),self.axis.along(b.entities[id].pos));
            self.g.net(&[mark(a),mark(z)],WIRE/2);
        }
        for group in crate::regularity::arms::measure(b).groups{
            let points=group.iter().map(|&id|(Some(self.pins.groups[id]),0)).collect::<Vec<_>>();
            self.g.net(&points,WIRE);
        }
    }

    fn alignment(&mut self) {
        let axis=self.axis;
        let mut rows=BTreeMap::new();
        for (i,e) in self.b.entities.iter().enumerate() {
            if e.name!=BEACON && e.recipe.is_empty() {continue}
            let key=(&e.name,&e.recipe,axis.along(e.pos));
            rows.entry(key).or_insert_with(Vec::new).push((axis.other(e.pos),self.pins.groups[i]));
        }
        for row in rows.values_mut() {
            row.sort_unstable();
            for pair in row.windows(2) {
                let ((l,a),(r,b))=(pair[0],pair[1]);
                if a!=b && r-l<=12 {
                    self.g.net(&[(Some(a),0),(Some(b),0)],16);
                }
            }
        }
    }
}

const WIRE:i64=64;

pub(super) fn solve(job:&Job,b:&Board,axis:Axis,radius:i32) -> Option<Board> {
    translate(job,b,axis,radius,false)
}

pub(super) fn translate(job:&Job,b:&Board,axis:Axis,radius:i32,mobile:bool) -> Option<Board> {
    change(job,b,axis,radius,mobile,false)
}

pub(super) fn change(job:&Job,b:&Board,axis:Axis,radius:i32,mobile:bool,tracks:bool) -> Option<Board> {
    let pins=if tracks {Contacts::build(b,axis,radius,true,true)?}
        else if mobile {Contacts::with_inventory_slack(b,axis,radius,true)?}
        else {Contacts::read(b,axis,radius)?};
    let profile=Profile::new(b,axis,&pins.groups);
    let mut g=Cut::new(pins.count+profile.variables(),radius);
    for i in 0..pins.count {g.net(&[(Some(i),0),(None,0)],1);}
    let density = job.objective == "non_routing_occupancy"
        || job.constraints.contains_key("min_non_routing_occupancy")
        || mobile && job.objective == "area" && job.optimize.is_empty();
    let bounds=profile.constrain(&mut g,pins.count,radius,density,1<<16)?;
    let (low,high)=profile.cross();
    for (i,e) in b.entities.iter().enumerate() {
        let q=pins.groups[i];
        if e.external() && axis==Axis::X {
            let side=if crate::import::is_output(e) {bounds.z} else {bounds.a};
            g.separate(q,side,0);
            g.separate(side,q,0);
        }
        if e.external() || e.name==POWER {
            let l=axis.along(e.pos)-axis.along(e.size)/2;
            let r=l+axis.along(e.size)-1;
            if axis==Axis::Y || e.name==POWER {
                g.separate(bounds.a,q,(l-bounds.l).max(0));
                g.separate(q,bounds.z,(bounds.r-r).max(0));
            }
            if axis==Axis::X && e.name==POWER && (axis.other(e.pos)<low || axis.other(e.pos)>=high) {
                g.restrict(q,0,0);
            }
        }
    }
    let mut model=Model{b,axis,pins:&pins,radius,g,mobile};
    model.order();
    model.bores()?;
    model.services(job)?;
    model.alignment();
    if tracks {model.faces();}
    let solution=model.g.solve()?;
    let delta=pins.groups.iter().map(|&group| axis.delta(solution[group])).collect::<Vec<_>>();
    if delta.iter().all(|&d|d==P(0,0)) { return None }
    let mut removed=BTreeSet::new();
    for ((a,z),victim) in pins.seams {
        if b.entities[a].pos+delta[a] == b.entities[z].pos+delta[z] {
            removed.insert(b.entities[victim].pos);
        }
    }
    super::rebuild::translate(b,&delta,&removed,&pins.extend)
}

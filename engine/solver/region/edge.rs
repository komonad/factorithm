//! Project the incumbent against a boundary, then release complete units
//! that no longer fit. A displaced unit can reach any vacancy, including a
//! pocket across the factory. Its neighbours can vacate their old sites in
//! the same finite-domain solve.
use super::*;
use crate::solver::floor::Footprint;

type Masks=Vec<Vec<Footprint>>;

fn distance(a:P,sa:P,b:P,sb:P)->i32{
    let d=b-a;
    (d.0-sa.0).max(-d.0-sb.0).max(0)+(d.1-sa.1).max(-d.1-sb.1).max(0)
}

struct Edge<'a>{
    floor:&'a Floor,
    masks:&'a Masks,
    size:P,
    // All coordinates in this vector undergo the same translation.
    base:Vec<Placement>,
    victims:Vec<usize>,
    open:BTreeSet<usize>
}

impl Edge<'_>{
    fn fits(&self,i:usize,p:Placement)->bool{
        self.masks[i][p.shape].fits_boundary(p.at,&self.floor.units[i].shapes[p.shape],self.size)
    }

    fn conflict(&self,i:usize,p:Placement,j:usize)->bool{
        let q=self.base[j];
        self.masks[i][p.shape].overlaps(&self.masks[j][q.shape],q.at-p.at)
    }

    fn domain(&self,i:usize,radius:i32,phase:usize)->Vec<Placement>{
        let home=self.base[i];
        if !self.open.contains(&i){return vec![home]}
        let units=&self.floor.units;
        let old=&units[i].shapes[home.shape];
        let displaced=self.victims.contains(&i);
        let mut options=Vec::new();
        for (shape,s) in units[i].shapes.iter().enumerate(){
            let here=anchor(home.at,old.size,s.size);
            let mut lo=P(1,0);
            let mut hi=self.size-s.size+P(0,1);
            if !displaced {
                lo.0=lo.0.max(here.0-radius);
                lo.1=lo.1.max(here.1-radius);
                hi.0=hi.0.min(here.0+radius+1);
                hi.1=hi.1.min(here.1+radius+1);
            }
            for at in crate::board::rect(lo,hi) {
                let p=Placement{at,shape};
                if !self.fits(i,p){continue}
                let mut conflicts=0;
                let mut blocked=false;
                for j in 0..units.len(){
                    if j==i || self.victims.contains(&j) || !self.conflict(i,p,j){continue}
                    if !self.open.contains(&j){blocked=true;break}
                    conflicts+=1;
                }
                if blocked {continue}
                let moved=at.distance(here);
                let shape_changed=i32::from(p.shape!=home.shape);
                let local=s.local_cost+(s.size.area()-old.size.area())/4;
                let rank=2*moved+local+conflicts*(radius+3)+shape_changed*radius;
                options.push((rank,conflicts,p));
            }
        }
        // Retain the closest placement, open sites, and distinct silhouettes.
        // Ties between equally deep cuts are rotated by the generation.
        options.sort_unstable();
        let mut by_shape=BTreeMap::new();
        let mut by_location=BTreeMap::new();
        let mut by_kind=BTreeMap::new();
        let mut queue=options.into_iter().map(|(price,conflicts,p)|{
            let id=units[i].shapes[p.shape].code/crate::synthesis::forms::STRIDE;
            let key=match phase%3{
                0=>p.at,
                1=>P(p.at.0.div_euclid(radius),p.at.1.div_euclid(radius)),
                _=>P(p.at.0.div_euclid(2*radius),p.at.1.div_euclid(2*radius))
            };
            let visits=by_location.entry(key).or_insert(0usize);
            let shape=by_shape.entry(p.shape).or_insert(0usize);
            let kind=by_kind.entry(id).or_insert(0usize);
            let family=if p==home {0}else if *kind==0||*shape==0 && conflicts==0 {1}
                else if *visits==0 && conflicts==0 {2}else{3};
            *visits+=1;*shape+=1;*kind+=1;
            ((family,price,conflicts),p)
        }).collect::<Vec<_>>();
        queue.sort_unstable();
        queue.into_iter().take(WIDTH).map(|t|t.1).collect()
    }

    fn run(&mut self,job:&Job,phase:usize,stats:&mut Stats)->Vec<Proposal> {
        let n=self.base.len();
        self.victims=(0..n).filter(|&i|!self.fits(i,self.base[i])).collect();
        if self.victims.is_empty(){
            let habits=self.base.iter().copied().map(|p|vec![p]).collect();
            return self.floor.compile_from(self.size,habits,Prices::new(job),&[],Some(&self.base))
                .map_or_else(Vec::new,|r|self.floor.solve_region(job,&r,stats));
        }
        let radius=crate::catalog::data().inserters.values().filter_map(|e|e.reach()).max().unwrap_or(1)+1;
        self.open.extend(self.victims.iter().copied());
        for &i in &self.victims {
            let a=self.base[i];
            for (j,&b) in self.base.iter().enumerate() {
                if distance(a.at,self.floor.units[i].shapes[a.shape].size,b.at,self.floor.units[j].shapes[b.shape].size)<=radius {
                    self.open.insert(j);
                }
            }
            for net in &self.floor.nets {
                if let Target::Peer(End(j,_))=net.to {
                    let k=net.start.0;
                    if j==i || k==i{self.open.extend([j,k]);}
                }
            }
        }
        let mut domains=vec![];
        for i in 0..n {
            let d=self.domain(i,radius,phase);
            if d.is_empty(){return vec![]}
            domains.push(d);
        }
        let mut prices=Prices::new(job);
        prices.movement=(phase%3+1) as i32*3;
        let Some(r)=self.floor.compile_from(self.size,domains,prices,&[],Some(&self.base))else{return vec![]};
        self.floor.solve_region(job,&r,stats)
    }
}

impl Floor {
    /// Cut one strip from either end of each axis. A displaced unit and
    /// its incidence neighborhood move together before any new route is priced.
    pub(crate) fn adjacent_envelopes(&self,job:&Job,seed:&Proposal,phase:usize,stats:&mut Stats)->Vec<Proposal>{
        let Some(baseline)=self.installed(seed) else {return vec![]};
        let masks=self.units.iter().map(|u|u.shapes.iter().map(Footprint::new).collect()).collect();
        let mut out=Vec::new();
        for axis in [P(1,0),P(0,1)]{
            let size=seed.size-axis;
            if crate::fabric::check_grid(size).is_err(){continue;}
            for delta in [P::default(),axis] {
                let base=baseline.iter().map(|p| Placement { at:p.at-delta,..*p }).collect();
                let mut edge=Edge {floor:self, masks:&masks, size, base, victims:vec![], open:BTreeSet::new()};
                out.extend(edge.run(job,phase,stats));
            }
        }
        out
    }

    pub(super) fn boundary(&self,job:&Job,size:P,baseline:&[Placement],random:u32,stats:&mut Stats)->Vec<Proposal>{
        let masks=self.units.iter().map(|u|u.shapes.iter().map(Footprint::new).collect()).collect();
        let mut out=vec![];
        let mut low=size;
        let mut high=P::default();
        let mut occupied=0;
        for (i,p)in baseline.iter().enumerate(){
            low.0=low.0.min(p.at.0-1);
            low.1=low.1.min(p.at.1);
            let s=&self.units[i].shapes[p.shape];
            let end=p.at+s.size;
            high.0=high.0.max(end.0+1);
            high.1=high.1.max(end.1);
            occupied+=self.units[i].shapes.iter().map(|s|s.body.len()as i32).min().unwrap_or(0);
        }
        let loose=low+size-high;
        let pitch=crate::catalog::data().inserters.values().filter_map(|h|h.reach()).max().unwrap_or(1);
        for axis in [P(1,0),P(0,1)]{
            let dot=|p:P|p.0*axis.0+p.1*axis.1;
            let vector=|n:i32|P(axis.0*n,axis.1*n);
            let slack=dot(loose).max(0);
            let mut cuts=BTreeSet::from([slack,slack+1,slack+pitch,slack+pitch*2]);
            cuts.remove(&0);
            for cut in cuts {
                let bounds=size-vector(cut);
                if bounds.0<3 ||bounds.1<1 || (bounds.0-2)*bounds.1<occupied {continue}
                // A unit whose short side does not fit cannot be moved out
                // of this floor by reassigning its neighbours.
                if self.units.iter().any(|u|u.shapes.iter().all(|s|s.size.0>bounds.0-2 || s.size.1>bounds.1)){continue}
                let delta=vector(dot(low));
                let base=baseline.iter().map(|p|Placement{at:p.at-delta,..*p}).collect();
                let mut edge=Edge{floor:self,masks:&masks,base,size:bounds,victims:vec![],open:BTreeSet::new()};
                out.extend(edge.run(job,(random as usize).wrapping_add(cut as usize),stats));
            }
        }
        out
    }
}

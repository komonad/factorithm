//! Release entire pin-to-pin connections in a common resource grid. Every
//! displaced connection must reach its own receiver before a move can commit.
use super::{Edge,Grid,Route,Slot,INF};
use std::cmp::Reverse;

pub(crate) type Step = (usize, usize, usize);
pub(crate) struct Wire {
    pub from: (usize,usize),
    pub to: (usize,usize),
    pub steps: Vec<Step>,
}

struct Channel {
    from: (usize,usize),
    to: (usize,usize),
    bound: i32,
    path: Route,
}

#[derive(Default,Debug,Clone,Copy)]
struct Bill {
    length:i32,
    pairs:i32,
    debt:i64,
    worst:i32,
}

impl Bill {
    fn add(&mut self,grid:&Grid,channel:&Channel,r:&Route) -> i32 {
        let length=r.edges.iter().map(|e|1+grid.distance(e.from,e.to)).sum::<i32>();
        let excess=(length-channel.bound).max(0);
        self.length+=length;
        self.pairs+=r.edges.iter().filter(|e|e.kind>=4).count() as i32;
        self.debt+=i64::from((excess-4).max(0)).pow(2)/4;
        self.worst=self.worst.max(excess);
        length
    }

    fn gain(&self,prior:&Self)->i64{
        let saved=prior.length-self.length;
        if saved<=0 || self.worst>prior.worst {return 0}
        i64::from(saved)*10+i64::from(prior.pairs-self.pairs)*16+prior.debt-self.debt
    }
}

struct Draft {
    moves:Vec<(usize,Route)>,
    gain:i64,
}

struct Pool {
    grid:Grid,
    paths:Vec<Channel>,
    owners:Vec<usize>,
}

impl Pool {
    fn propose(&mut self,i:usize,tax:i32,depth:usize)->Option<Draft> {
        let g=&mut self.grid;
        let mut log=Vec::<(usize,Slot)>::new();
        let mut prior=Bill::default();
        let mut after=Bill::default();
        let mut pending=vec![i];
        let mut moves=vec![];
        let draft=(||{
            while moves.len()<pending.len() {
                let j=pending[moves.len()];
                let c=&self.paths[j];
                let original=prior.add(g,c,&c.path);
                for &p in &c.path.resources {
                    if g.slots[p].history==INF {continue}
                    log.push((p,g.slots[p]));
                    g.slots[p].usage-=1;
                }
                g.weight=match moves.len() {
                    0=>tax,
                    n if n < depth => (tax*2+16).min(85),
                    _=> INF,
                };
                let next=g.belt(c.from.0,c.from.1,c.to.0,c.to.1)?;
                if !next.simple() {return None}
                let length=after.add(g,c,&next);
                if moves.is_empty() && length>=original {return None}
                for &p in &next.resources {
                    let old=g.slots[p];
                    if old.history==INF {return None}
                    if old.usage>0 {
                        let owner=self.owners[p];
                        if owner==usize::MAX {return None}
                        if !pending.contains(&owner) {
                            if pending.len()>=10 {return None}
                            pending.push(owner);
                        }
                    }
                    log.push((p,old));
                    g.slots[p].history=INF;
                }
                moves.push((j,next));
            }
            let gain=after.gain(&prior);
            (gain>0).then_some(Draft{moves,gain})
        })();
        for (p,slot) in log.into_iter().rev(){g.slots[p]=slot}
        draft
    }

    fn commit(&mut self,draft:Draft) {
        for (i,_) in &draft.moves {
            for &p in &self.paths[*i].path.resources {
                self.grid.slots[p].usage-=1;
                self.owners[p]=usize::MAX;
            }
        }
        for (i,path) in draft.moves {
            for &p in &path.resources {
                debug_assert_eq!(self.grid.slots[p].usage,0);
                self.grid.slots[p].usage+=1;
                self.owners[p]=i;
            }
            self.paths[i].path=path;
        }
    }

    fn improve(&mut self,passes:usize) {
        for pass in 0..passes {
            let mut order=Vec::new();
            for (i,c) in self.paths.iter().enumerate() {
                let mut cost=Bill::default();
                cost.add(&self.grid,c,&c.path);
                if cost.worst>=2 {order.push((Reverse(cost.worst),i));}
            }
            order.sort_unstable();
            let mut progress=false;
            self.grid.polish=[16,6,28,2][pass%4];
            let taxes=if pass.is_multiple_of(2){[INF,35,12,4]}else{[INF,53,18,1]};
            for (_,i) in order.into_iter().take(128) {
                let best=taxes.into_iter().filter_map(|t|self.propose(i,t,if pass<2{2}else{5})).max_by_key(|d|d.gain);
                if let Some(d)=best {
                    self.commit(d);
                    progress=true;
                }
            }
            if !progress && pass>=3 {break}
        }
    }
}

/// Underground intervals use one layer per axis. The caller supplies a
/// single physical belt tier with the reach of the active primary tier.
pub(crate) fn exchange(w:usize,h:usize,blocked:&[usize],wires:Vec<Wire>,passes:usize)
 -> Option<Vec<(usize,Vec<Step>)>> {
    let mut g=Grid::new(w,h,false);
    // Cancel the default surface heading surcharge. Both straight and curved
    // surface steps advance by one tile.
    g.bend = -6;
    for &p in blocked {g.slots.get_mut(p)?.blocked=true;}
    let mut owners=vec![usize::MAX;g.slots.len()];
    let mut paths=vec![];
    for (i,r) in wires.iter().enumerate() {
        let mut path=Route::default();
        let a=g.step(r.from.0,r.from.1)?;
        let z=g.step(r.to.0,r.to.1^2)?;
        for p in [a,z] {
            let guard=&mut g.guards[p];
            if *guard!=0 && *guard!=r.from.0+1 {return None}
            *guard=r.from.0+1;
        }
        for &(from,to,kind) in &r.steps {
            let edge=Edge{from,to,kind};
            if kind>=4 {
                let (limit,delta)=g.ray(from,kind-4);
                let span=g.distance(from,to);
                if span>limit || from.wrapping_add_signed(delta*span as isize)!=to {return None}
            }
            g.resources(edge,&mut path.resources);
            path.edges.push(edge);
        }
        for &p in &path.resources {
            if g.slots[p].blocked || owners[p]!=usize::MAX {return None}
            g.slots[p].usage=1;
            owners[p]=i;
        }
        paths.push(Channel{from:r.from,to:r.to,bound:g.distance(a,z)+1,path});
    }
    let mut pool=Pool{grid:g,paths,owners};
    pool.improve(passes);
    let mut result=vec![];
    for (i,c) in pool.paths.into_iter().enumerate() {
        let steps=c.path.edges.iter().map(|e|(e.from,e.to,e.kind)).collect::<Vec<_>>();
        if steps!=wires[i].steps {result.push((i,steps));}
    }
    Some(result)
}

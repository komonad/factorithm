//! Partition a material's demand into directed trees. A machine may draw
//! from a trunk, terminate it, or consume part of it before a fork. Each
//! subtree carries the sum of its leaves and all intermediate withdrawals.
use super::*;
use crate::board::W;
use crate::fabric::{terminals::pickups::{self,Tap},Link};
use std::rc::Rc;

#[cfg(test)]
mod tests;

const MAX_STOPS:usize=9;
const LABELS:usize=12;
const FORK:i32=13;

#[derive(Clone)]
struct Pass {
    start:Pin,
    end:Pin,
    capacity:f64,
    change:Option<Rc<Tap>>,
    cost:i32,
}
struct Stop{
    start:Pin,
    rate:f64,
    passes:Vec<Pass>,
}
enum Node {
    End(usize),
    Through(usize,Pass,Rc<Tree>),
    Fork(Rc<Tree>,Rc<Tree>),
}

struct Tree {
    rate:f64,
    head:Pin,
    cost:i32,
    forks:u8,
    claims:Vec<P>,
    node:Node,
}

impl Tree {
    fn advance(&self,pass:&Pass,quotes:&mut Quotes)->Option<i32>{
        if pass.capacity+EPS<self.rate || self.claims.contains(&pass.end.next()) {return None;}
        if let Some(tap)=&pass.change{
            if tap.occupied().any(|p|self.claims.contains(&p)){return None;}
        }
        let src=pass.end;
        let dst=self.head;
        let reverse=(src.p.0-dst.p.0).max(0);
        let cost=if matches!(self.node, Node::Fork(..)) {
            link_cost(src,dst)
        } else {
            let next=match &self.node {Node::Through(_,p,_)=>p.change.as_deref(),_=>None};
            quotes.arc(pass,dst,next)
        };
        Some(self.cost+pass.cost+cost+reverse)
    }

    fn incoming(&self)->i32 {
        let q=self.head;
        self.cost+q.p.0+if accepts(q,E){0}else{2}
    }

    fn root(&self)->usize {
        match &self.node{
            Node::End(i)|Node::Through(i,_,_)=>*i,
            Node::Fork(..)=>MAX_STOPS,
        }
    }
}

type LegKey=(P,u8,Option<usize>,P,u8,u8,Option<usize>);

struct Quotes {
    legs:BTreeMap<LegKey,i32>,
    probe:crate::router::Probe,
}

impl Quotes {
    fn new(b:&Board,size:P)->Self {
        Self{legs:BTreeMap::new(),probe:crate::router::Probe::new(b,size)}
    }
    fn arc(&mut self,pass:&Pass,to:Pin,next:Option<&Tap>)->i32 {
        let from=pass.end;
        let first=pass.change.as_deref();
        let arm=|a:&Tap|a.key;
        let key=(from.p,from.d,first.map(arm),to.p,to.d,to.arrivals,next.map(arm));
        *self.legs.entry(key).or_insert_with(||{
            let sites=[first,next].into_iter().flatten();
            let removed=sites.clone().flat_map(Tap::held).chain([from.next()]);
            let installed=sites.flat_map(Tap::occupied);
            self.probe.service_leg(from,to,removed,installed)
                .unwrap_or_else(||link_cost(from,to)+32)
        })
    }
}

fn accepts(p:Pin,d:u8)->bool {
    if p.arrivals==0{p.d==d}else{p.arrivals&(1<<d)!=0}
}

fn link_cost(a:Pin,b:Pin)->i32 {
    let p=a.next();
    [N,E,S,W].into_iter().filter(|&d|accepts(b,d)).map(|d|{
        let q=b.p.step(d,-1);
        if p==b.p && a.d==d {return 1;}
        let backwards = |a:P,b:P,d| a.step(d,1).distance(b)>a.distance(b);
        let turns=if a.d==d && (p.0==q.0 && d%2==0 || p.1==q.1 && d%2==1) {0}else{1};
        p.distance(q)+2+turns+if p!=q && backwards(p,q,a.d) && backwards(q,p,d^2){2}else{0}
    }).min().unwrap()
}

fn subsets(mask:usize)->impl Iterator<Item=usize> {
    let others=mask&(mask-1);
    let mut left=others;
    std::iter::from_fn(move||{
        let current=left;
        if current==0{return None;}
        left=(left-1)&others;
        Some(current)
    })
}

fn admit(set:&mut Vec<Rc<Tree>>,tree:Tree){
    let key=tree.incoming();
    if set.len()>=LABELS && set.last().unwrap().incoming()<=key{return;}
    let signature=|t:&Tree|{
        let next=match &t.node {
            Node::Through(_,_,child)=>Some((child.head.p,child.head.d)),
            _=>None,
        };
        (t.root(),t.head.p,t.head.d,t.head.arrivals,t.forks,next)
    };
    if let Some(index)=set.iter().position(|t|signature(t)==signature(&tree)){
        if set[index].cost<=tree.cost{return;}
        set.remove(index);
    }
    let id=set.partition_point(|t|t.incoming()<=key);
    set.insert(id,Rc::new(tree));
    set.truncate(LABELS);
}

fn trees(stops:&[Stop],cap:f64,limit:usize,allow_forks:bool,quotes:&mut Quotes)->Vec<Vec<Rc<Tree>>>{
    let n=1<<stops.len();
    let mut table=vec![Vec::<Rc<Tree>>::new();n];
    for mask in 1..n {
        if mask.count_ones()as usize>limit{continue;}
        let includes=|i:usize|mask&(1<<i)!=0;
        let rate=stops.iter().enumerate().filter(|(i,_)|includes(*i)).map(|(_,s)|s.rate).sum::<f64>();
        if rate>cap+EPS{continue;}
        if mask.is_power_of_two(){
            let i=mask.trailing_zeros()as usize;
            table[mask].push(Rc::new(Tree{rate,head:stops[i].start,cost:0,forks:0,claims:vec![],node:Node::End(i)}));
            continue;
        }
        let mut choices=Vec::new();
        for (i,stop) in stops.iter().enumerate().filter(|(i,_)|includes(*i)){
            for pass in &stop.passes{
                if rate>pass.capacity+EPS{continue;}
                for child in &table[mask^(1<<i)] {
                    let Some(cost)=child.advance(pass,quotes)else{continue;};
                    let mut claims=child.claims.clone();
                    if let Some(tap)=&pass.change{claims.extend(tap.occupied());}
                    claims.push(pass.end.next());
                    admit(&mut choices,Tree{rate,head:pass.start,cost,forks:child.forks,claims,
                        node:Node::Through(i,pass.clone(),child.clone())});
                }
            }
        }
        if allow_forks{
            for left in subsets(mask){
                for a in &table[left]{
                    for b in &table[mask^left]{
                        if a.claims.iter().any(|p|b.claims.contains(p)){continue;}
                        let p=a.head.p;
                        let q=b.head.p;
                        let at=P(p.0.min(q.0).max(2)-1,(p.1+q.1)/2);
                        let cost=a.cost+b.cost+p.distance(q)+FORK;
                        let forks=a.forks+b.forks+1;
                        let mut claims=a.claims.clone();
                        claims.extend_from_slice(&b.claims);
                        admit(&mut choices,Tree{rate,head:Pin::new(at,E),cost,forks,claims,node:Node::Fork(a.clone(),b.clone())});
                    }
                }
            }
        }
        table[mask]=choices;
    }
    table
}

#[derive(Default,Clone)]
pub(super) struct Network{
    roots:Vec<Rc<Tree>>,
    price:i32,
}

fn cover(table:&[Vec<Rc<Tree>>],count:usize,sector:&[i32])->Vec<Network>{
    let n=table.len();
    let mut previous=vec![vec![];n];
    previous[0].push(Network::default());
    for k in 1..=count {
        let mut current=vec![vec![];n];
        for mask in 1..n {
            let used=mask.count_ones()as usize;
            if used<k || (n-1).count_ones()as usize-used<count-k || k==count && mask!=n-1{continue;}
            let set=&mut current[mask];
            for remain in std::iter::once(0).chain(subsets(mask)){
                if previous[remain].is_empty(){continue;}
                for tree in &table[mask^remain]{
                    for net in &previous[remain]{
                        let price=net.price+tree.incoming()+sector[mask^remain];
                        let id=set.partition_point(|n:&Network|n.price<=price);
                        if id>=LABELS || net.roots.iter().any(|a|a.claims.iter().any(|p|tree.claims.contains(p))){continue;}
                        let mut roots=net.roots.clone();
                        roots.push(tree.clone());
                        set.insert(id,Network{roots,price});
                        set.truncate(LABELS);
                    }
                }
            }
        }
        previous=current;
    }
    previous.pop().unwrap()
}

fn options(stops:&[Stop],count:usize,cap:f64,policy:usize,quotes:&mut Quotes)->Vec<Network>{
    let limit=stops.len()+1-count;
    let table=trees(stops,cap,limit,policy&1!=0,quotes);
    // A line spanning several inlet rows shares a cut with every other
    // line using the same rows. The sum of interval lengths counts these
    // crossings up to a constant when the group is contiguous.
    let mut sector=vec![0;table.len()];
    if policy&2!=0 && count>1{
        for (mask,price) in sector.iter_mut().enumerate().skip(1){
            let rows=stops.iter().enumerate().filter(|(i,_)|mask&(1<<i)!=0).map(|(_,s)|s.start.p.1);
            *price=(rows.clone().max().unwrap()-rows.min().unwrap())*3;
        }
    }
    let mut result=cover(&table,count,&sector);
    // Legs optimized separately may have used each other's pickup tiles.
    // Quote the complete set of contacts on one routing grid.
    for network in &mut result{
        let mut legs=Vec::new();
        let mut free=Vec::new();
        let mut used=Vec::new();
        let mut pending=network.roots.iter().collect::<Vec<_>>();
        while let Some(t)=pending.pop(){
            match &t.node{
                Node::Through(_,pass,next)=>{
                    if let Some(tap)=&pass.change{
                        free.extend(tap.held());
                        used.extend(tap.occupied());
                    }
                    free.push(pass.end.next());
                    if !matches!(&next.node,Node::Fork(..)){
                        legs.push((pass.end,next.head));
                    }
                    pending.push(next);
                }
                Node::Fork(a,b)=>pending.extend([a,b]),
                Node::End(_)=>{}
            }
        }
        if !legs.is_empty(){
            let bound=legs.iter().map(|(a,z)|a.p.distance(z.p)).sum::<i32>();
            let quote=quotes.probe.service_paths(&mut legs,free.into_iter(),used.into_iter());
            network.price+=quote.map_or(32,|actual|actual-bound);
        }
    }
    result.sort_by_key(|n|n.price);
    result
}

pub(super) fn plan(g:&Graph,space:&Space<'_>,ports:&[Endpoint],count:usize,blocked:&BTreeSet<P>,rank:usize)->Option<Network>{
    if count==0 || count>=ports.len() || ports.len()>MAX_STOPS
        || ports.iter().any(|p|junction(g.blocks[p.owner].kind)){return None;}
    let b=space.board;
    let item=&g.sink(ports[0]).name;
    let cap=data().belt_rate(item);
    let mut links=ports.iter().map(|&z|Link{from:Pin::new(P(-2,-2),E),
        to:real(g,z,false,space.offsets),item:item.clone(),rate:g.sink(z).rate}).collect::<Vec<_>>();
    links.extend(crate::placement::banks::internal(g,space.offsets));
    for &z in &g.external{
        if ports.contains(&z){continue;}
        links.push(Link{from:Pin::new(P(-2,-2),E),to:real(g,z,false,space.offsets),
            item:g.sink(z).name.clone(),rate:g.sink(z).rate});
    }
    let taps=pickups::alternatives(b,space.size,&links,ports.len());
    let mut stops=Vec::new();
    for (i,(&z,sites)) in ports.iter().zip(taps).enumerate(){
        let start=links[i].to;
        let local=&g.blocks[z.owner].cell.board;
        let mut passes=Vec::new();
        if let Some(tail)=space.tail(g,z,true).filter(|t|!blocked.contains(&t.world.next())){
            passes.push(Pass{start,end:tail.world,capacity:tail.capacity,change:None,cost:0});
        }
        for tap in sites{
            if tap.occupied().chain([tap.outlet.next()]).any(|p|blocked.contains(&p)&&p!=start.before())
                || tap.held().any(|p|!local.occ.contains_key(&(p-space.offsets[z.owner]))){continue;}
            let cost=tap.intake.p.distance(tap.outlet.p);
            passes.push(Pass{start:tap.intake,end:tap.outlet,capacity:cap,change:Some(Rc::new(tap)),cost});
        }
        stops.push(Stop{start,rate:links[i].rate,passes});
    }
    if stops.iter().all(|s|s.passes.is_empty()) {return None;}
    let mut nets=options(&stops,count,cap,rank%4,&mut Quotes::new(b,space.size));
    let index=(rank/4)%nets.len().max(1);
    (!nets.is_empty()).then(||nets.swap_remove(index))
}

struct Writing<'a> {
    g:&'a mut Graph,
    b:&'a mut Board,
    offsets:&'a mut Vec<P>,
    blocked:&'a mut BTreeSet<P>,
    ports:&'a[Endpoint],
}

impl Writing<'_>{
    fn add(&mut self,t:&Tree,item:&str,external:bool)->Answer<Endpoint>{
        match &t.node {
            Node::End(i)=>Ok(self.ports[*i]),
            Node::Through(i,pass,next)=>{
                let to=self.add(next,item,false)?;
                let ep=self.ports[*i];
                let offset=self.offsets[ep.owner];
                let block=&mut self.g.blocks[ep.owner];
                let entrance=&mut block.cell.inputs[ep.port];
                if let Some(tap)=&pass.change{
                    tap.install(self.b,P::default())?;
                    tap.install(&mut block.cell.board,offset)?;
                    entrance.pin=tap.intake.shift(P::default()-offset);
                }
                self.b.reserved.remove(&pass.end.next());
                self.blocked.insert(pass.end.next());
                entrance.rate=t.rate;
                let id=block.cell.outputs.len();
                block.outlet(item,next.rate,pass.end.shift(P::default()-offset));
                self.g.edges.push((at(ep.owner,id),to));
                Ok(ep)
            }
            Node::Fork(a,b)=>{
                let to=[self.add(a,item,false)?,self.add(b,item,false)?];
                let id=split(self.g,item,[(item,a.rate),(item,b.rate)],external)?;
                self.offsets.push(P::default());
                for (port,z) in to.into_iter().enumerate(){self.g.edges.push((at(id,port),z));}
                Ok(at(id,0))
            }
        }
    }
}

impl Network{
    pub(super) fn install(self,g:&mut Graph,b:&mut Board,offsets:&mut Vec<P>,ports:&[Endpoint],blocked:&mut BTreeSet<P>)->Answer<()>{
        let item=g.sink(ports[0]).name.clone();
        g.external.retain(|e|!ports.contains(e));
        let mut write=Writing{g,b,offsets,blocked,ports};
        for root in self.roots{
            let z=write.add(&root,&item,true)?;
            write.g.external.push(z);
        }
        Ok(())
    }
}

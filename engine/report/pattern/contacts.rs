//! Compare machine-local interfaces under one common reflection. Arms,
//! belts and pipes each get one vote when present on either machine.
use super::*;
use crate::board::{E,N,S,W};

#[derive(Clone,Copy,Eq,PartialEq,Ord,PartialOrd)]
struct Mark{
    pos:P,
    heading:P,
    form:u8,
}

impl Mark{
    fn reflect(self,sign:P)->Self{
        let apply=|p:P|P(p.0*sign.0,p.1*sign.1);
        Self{pos:apply(self.pos),heading:apply(self.heading),..self}
    }
}

#[derive(Default)]
struct Face([Vec<Mark>;3]);

impl Face{
    fn read(board:&Board,id:usize)->Self{
        let mut result=Self::default();
        let e=&board.entities[id];
        let origin=e.pos-P(e.size.0/2,e.size.1/2);
        let mut sample=|p:P|{
            let Some(part)=board.get(p) else{return;};
            let heading=P::default().step(part.d,1);
            let (channel, form, heading)=match part.name.as_str(){
                "pipe" => (2,0,P::default()),
                "pipe-to-ground" => (2,1,heading),
                name if name.ends_with("transport-belt") => (1,0,heading),
                name if name.ends_with("underground-belt") =>
                    (1,if part.attrs["type"]=="input"{1}else{2},heading),
                name if name.ends_with("splitter") => (1,3,heading),
                _ => {
                    let Some(s)=part.stroke() else{return;};
                    if board.occ.get(&s.pickup.tile)!=Some(&id) && board.occ.get(&s.drop.tile)!=Some(&id){
                        return;
                    }
                    (0,s.pickup.tile.distance(s.drop.tile) as u8,heading)
                }
            };
            result.0[channel].push(Mark{pos:p+p+P(1,1)-center(e),heading,form});
        };
        // Two tiles span the faces of ordinary and long-handed inserters.
        for step in 1..=2 {
            for x in 0..e.size.0 {
                sample((origin+P(x,0)).step(N,step));
                sample((origin+P(x,e.size.1-1)).step(S,step));
            }
            for y in 0..e.size.1 {
                sample((origin+P(0,y)).step(W,step));
                sample((origin+P(e.size.0-1,y)).step(E,step));
            }
        }
        for marks in &mut result.0{marks.sort_unstable();}
        result
    }

    fn similarity(&self,other:&Self)->Option<f64>{
        let active=self.0.iter().zip(&other.0).filter(|(a,b)|!a.is_empty()||!b.is_empty());
        let count=active.clone().count();
        if count==0{return None;}
        let mut best=0.0f64;
        for sign in [P(1,1),P(1,-1),P(-1,1),P(-1,-1)]{
            let sum=active.clone().map(|(a,b)|{
                let matches=a.iter().filter(|mark|b.binary_search(&mark.reflect(sign)).is_ok()).count();
                (2*matches)as f64/(a.len()+b.len())as f64
            }).sum::<f64>();
            best=best.max(sum/count as f64);
            if best==1.{break;}
        }
        Some(best)
    }
}

pub(super) fn matches(board:&Board,links:&[Pair])->Vec<(Pair,f64)> {
    let mut cache=BTreeMap::new();
    let mut next=BTreeMap::new();
    let mut previous=BTreeSet::new();
    for &[a,b] in links{
        let (s,t)=(&board.entities[a],&board.entities[b]);
        if s.name==BEACON || s.name!=t.name || s.recipe!=t.recipe {continue;}
        let vertical=s.pos.0==t.pos.0;
        next.insert((vertical,a),b);
        previous.insert((vertical,b));
        for i in [a,b]{
            cache.entry(i).or_insert_with(||Face::read(board,i));
        }
    }
    let mut out=Vec::new();
    for &key in next.keys().filter(|k|!previous.contains(k)){
        let (vertical,start)=key;
        let mut chain=vec![start];
        while let Some(&v)=next.get(&(vertical,*chain.last().unwrap())){chain.push(v);}
        let links=|stride:usize|{
            chain.iter().zip(chain.iter().skip(stride)).filter_map(|(&a,&b)|
                Some(([a,b],cache[&a].similarity(&cache[&b])?))
            ).collect::<Vec<_>>()
        };
        let mean=|pairs:&[(Pair,f64)]|pairs.iter().map(|v|v.1).sum::<f64>()/pairs.len().max(1) as f64;
        let mut best=links(1);
        // A paired production cell repeats every other machine. Select a
        // single phase for the full run, with at least two complete cells.
        if chain.len()>=4 && mean(&best)<1. {
            let delta=|a:usize,z:usize|board.entities[z].pos-board.entities[a].pos;
            let step=delta(chain[0],chain[2]);
            if chain.windows(3).all(|x|delta(x[0],x[2])==step){
                let alternate=links(2);
                if alternate.len()==chain.len()-2 && mean(&alternate)>mean(&best){best=alternate;}
            }
        }
        out.extend(best);
    }
    out
}

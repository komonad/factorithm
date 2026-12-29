//! Directed reachability before claims on shared tiles are negotiated.
//! Any free surface tile can serve as a tunnel mouth. Omitting the layer
//! conflicts and tier loads makes the field an optimistic route estimate.
use crate::board::{Pin, P};

pub(crate) struct Reach {
    size: P,
    open: Vec<bool>,
    span:i32,
}

pub(crate) struct Field {
    size: P,
    seen: Vec<u8>,
    queue: Vec<Pin>,
}

impl Field {
    pub fn contains(&self, pin:Pin)->bool {
        pin.p.inside(self.size) && self.seen[pin.p.index(self.size.0)] & (1<<pin.d)!=0
    }
    fn push(&mut self,pin:Pin) {
        if !pin.p.inside(self.size) {return;}
        let mask=&mut self.seen[pin.p.index(self.size.0)];
        if *mask&(1<<pin.d)==0 {
            *mask|=1<<pin.d;
            self.queue.push(pin);
        }
    }
    pub fn accepts(&self,end:Pin)->bool{
        self.contains(Pin::new(end.before(),end.d))
    }
}

impl Reach {
    pub fn new(size:P, blocked:impl Iterator<Item=P>)->Self {
        let mut open=vec![true;size.area() as usize];
        for p in blocked.filter(|p|p.inside(size)){open[p.index(size.0)]=false;}
        for y in 0..size.1 {
            open[P(0,y).index(size.0)]=false;
            open[P(size.0-1,y).index(size.0)]=false;
        }
        let tiers=crate::inserters::tiers();
        let span=tiers.primary().reach().max(tiers.secondary().map_or(0, |t|t.reach()));
        Self{size,open,span}
    }
    fn free(&self,p:P)->bool{
        p.inside(self.size) && self.open[p.index(self.size.0)]
    }
    /// A state identifies the tile carrying the belt and its exit heading.
    /// The reverse search starts one tile before a single consumer that
    /// accepts a straight path or either lane-preserving corner.
    fn visit<const REVERSE:bool>(&self,pin:Pin)->Field {
        let mut field=Field{size:self.size,seen:vec![0;self.open.len()],queue:vec![]};
        if REVERSE {
            for d in (0..4u8).filter(|&d|d!=pin.d^2) {
                field.push(Pin::new(pin.p.step(d,-1),d));
            }
        }else{
            field.push(pin);
        }
        let mut i=0;
        while let Some(&at)=field.queue.get(i) {
            i+=1;
            let q=if REVERSE {at.p} else {at.next()};
            if !self.free(q) {continue;}
            for a in [at.d,(at.d+1)%4,(at.d+3)%4] {
                let next=if REVERSE{q.step(a,-1)}else{q};
                field.push(Pin::new(next,a));
            }
            let sign=if REVERSE{-1}else{1};
            for n in 2..=self.span {
                let other=q.step(at.d,sign*n);
                if !other.inside(self.size){break;}
                if self.free(other) {
                    let next=if REVERSE{other.step(at.d,-1)}else{other};
                    field.push(Pin::new(next,at.d));
                }
            }
        }
        field.queue=Vec::new();
        field
    }
    pub fn from(&self, source:Pin)->Field{self.visit::<false>(source)}
    pub fn toward(&self, sink:Pin)->Field{self.visit::<true>(sink)}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E,N};
    #[test]
    fn forward_and_reverse_contacts_are_dual_even_at_blocked_endpoints(){
        let size=P(8,4);
        let from=Pin::new(P(0,1),E);
        for mask in 0..64 {
            let mut blocked=vec![P(6,2)];
            blocked.extend((0..6).filter(|&i|mask&(1<<i)!=0).map(|i|P(1+i,1)));
            let grid=Reach::new(size,blocked.into_iter());
            let field=grid.from(from);
            for d in 0..4u8 {
                let end=Pin::new(P(6,2),d);
                let reverse=grid.toward(end);
                let hit=(0..4u8).any(|v| v!=d^2 && field.accepts(Pin::new(end.p,v)));
                assert_eq!(hit,reverse.contains(from),"{mask} {d}");
            }
        }
        let grid=Reach::new(size,[P(5,2),P(6,2)].into_iter());
        assert!(grid.toward(Pin::new(P(6,2),E)).contains(Pin::new(P(6,3),N)));
        assert!(!grid.toward(Pin::new(P(6,2),E)).contains(Pin::new(P(0,2),N)));
    }
}

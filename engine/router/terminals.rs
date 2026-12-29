//! Optional belt terminals participate in the same capacity negotiation
//! as paths. An assignment owns its surface contacts and its transport
//! resources together, including when recovered from the route archive.
use super::*;

#[derive(Hash,PartialEq,Eq,Clone,Debug)]
pub(crate) struct Attachment {
    pub from:usize,
    pub departure:usize,
    pub to:usize,
    pub arrival:usize,
    pub claims:Vec<usize>,
    pub length:usize,
}

#[derive(Hash,PartialEq,Eq,Debug)]
pub(crate) struct Domain {
    pub net:usize,
    pub launches:Vec<usize>,
    pub options:Vec<Attachment>,
    pub original:usize,
}

impl Domain {
    pub(super) fn bytes(&self)->usize {
        self.options.capacity()*std::mem::size_of::<Attachment>()
            +(self.launches.capacity()+self.options.iter().map(|q|q.claims.capacity()).sum::<usize>())
            *std::mem::size_of::<usize>()
    }
}

impl Grid {
    pub(super) fn connect(&mut self,a:usize,d:usize,z:usize,end:usize,domain:Option<&Domain>)->Option<Route> {
        let Some(group)=domain else{return self.belt(a,d,z,end);};
        let mut best=None;
        let mut bound=INF;
        for (i,t) in group.options.iter().enumerate() {
            self.driver=t.from+1;
            let cost=t.claims.iter().fold(t.length as i32*SURFACE_STEP,|v,&p|v.saturating_add(self.price(p)));
            if cost>=bound {continue;}
            for &p in &t.claims { self.slots[p].blocked=true; }
            let route=self.belt_from(t.from,t.departure,t.to,t.arrival,bound-cost,&group.launches);
            for &p in &t.claims { self.slots[p].blocked=false; }
            let Some(mut route)=route else{continue};
            let score=route.cost+cost;
            if score>=bound {continue;}
            bound=score;
            route.choice=Some((i,route.origin));
            route.resources.extend_from_slice(&t.claims);
            best=Some(route);
        }
        best
    }

    /// Fixed-end refinements use the winning geometry. Contact tiles remain
    /// obstacles even if a path is removed during a later exchange.
    pub(super) fn commit_terminals(&mut self,domains:&[Domain],routes:&mut [Route],nets:&mut [Net])->Vec<(usize,usize,usize)> {
        let mut choices=Vec::with_capacity(domains.len());
        for domain in domains {
            let index=domain.net;
            let path=&mut routes[index];
            let (k,start)=path.choice.expect("a routed terminal owns one placement");
            let t=&domain.options[k];
            nets[index]=Net::Belt(start,t.departure,t.to,t.arrival);
            for &p in &t.claims {
                self.slots[p].blocked=true;
                self.slots[p].usage-=1;
            }
            path.resources.truncate(path.resources.len()-t.claims.len());
            choices.push((index,k,start));
        }
        choices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_source_search_moves_the_inlet_and_the_receiving_hand() {
        let mut g=Grid::new(10,8,false);
        let at=|x:usize,y:usize|y*10+x;
        for i in 0..8 {g.slots[at(0,i)].blocked=true;}
        let candidate=|y|Attachment{from:at(0,4),departure:1,to:at(5,y),arrival:5,
            claims:vec![at(5,y),at(6,y)],length:1};
        let group=Domain{net:0,launches:(1..7).map(|y|at(0,y)).collect(),
            options:vec![candidate(4),candidate(3)],original:1};
        g.slots[at(6,4)].blocked=true;
        let path=g.connect(at(0,4),1,at(5,4),1,Some(&group)).unwrap();
        assert_eq!(path.choice,Some((1,at(0,3))));
        assert_eq!(path.edges.len(),4);
        assert!(path.resources.contains(&at(6,3)));
        assert!(g.slots[at(6,4)].blocked);
        assert!(!g.slots[at(6,3)].blocked);
    }
}

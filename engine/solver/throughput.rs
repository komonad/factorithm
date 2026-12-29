//! Continuous throughput on directed transport arcs. An augmenting path
//! can reroute an earlier allocation across a different branch of a splitter.
use std::collections::VecDeque;

#[derive(Clone)]
struct Arc {
    to:usize,
    residual:f64,
}

#[derive(Default,Clone)]
pub(crate) struct Network {
    edges:Vec<Arc>,
    next:Vec<Vec<usize>>,
}

impl Network {
    pub fn node(&mut self)->usize {
        let id=self.next.len();
        self.next.push(vec![]);
        id
    }

    pub fn connect(&mut self,from:usize,to:usize,capacity:f64) {
        if from==to || capacity<=0. {return;}
        debug_assert!(capacity.is_finite());
        let edge=self.edges.len();
        self.edges.push(Arc{to,residual:capacity});
        self.edges.push(Arc{to:from,residual:0.});
        self.next[from].push(edge);
        self.next[to].push(edge+1);
    }

    /// Maximize the common fraction served at every withdrawal. For a cut
    /// of the residual graph, cancel demands on the source side. All other
    /// withdrawals must fit across its remaining (fixed capacity) arcs.
    pub fn simultaneous(&self,start:usize,needs:&[(usize,f64)],limit:f64)->(f64,Vec<bool>){
        let total=needs.iter().map(|x|x.1).sum::<f64>();
        let mut scale=limit;
        let mut witness=vec![];
        for _ in 0..=needs.len(){
            let mut trial=self.clone();
            let sink=trial.node();
            for &(u,q) in needs {trial.connect(u,sink,scale*q);}
            let demand=scale*total;
            let (flow,cut)=trial.deliver(start,sink,demand);
            if cut.is_empty() || demand-flow<=1e-8 {break;}
            let remote=needs.iter().filter(|(u,_)|!cut[*u]).map(|v|v.1).sum::<f64>();
            if remote<=1e-10{break;}
            let bound=(scale-(demand-flow)/remote).max(0.);
            if bound>=scale {break;}
            scale=bound;
            witness=cut;
            if scale==0. {break;}
        }
        (scale,witness)
    }

    /// Max flow up to the requested demand. The residual reachable set
    /// identifies a minimum cut when the request cannot be met.
    pub fn deliver(&mut self,start:usize,end:usize,demand:f64)->(f64,Vec<bool>) {
        assert_ne!(start,end);
        let n=self.next.len();
        let mut from=vec![usize::MAX;n];
        let mut queue=VecDeque::new();
        let mut total=0.;
        let eps=1e-10;
        while total+eps<demand{
            queue.clear();
            from.fill(usize::MAX);
            queue.push_back(start);
            from[start]=self.edges.len();
            'bfs: while let Some(u)=queue.pop_front(){
                for &e in &self.next[u]{
                    let a=&self.edges[e];
                    if a.residual<=eps || from[a.to]!=usize::MAX {continue;}
                    from[a.to]=e;
                    if a.to==end {break 'bfs;}
                    queue.push_back(a.to);
                }
            }
            if from[end]==usize::MAX{
                return (total,from.into_iter().map(|e|e!=usize::MAX).collect());
            }
            let mut delta=demand-total;
            let mut v=end;
            while v!=start{
                let e=from[v];
                delta=delta.min(self.edges[e].residual);
                v=self.edges[e^1].to;
            }
            v=end;
            while v!=start{
                let e=from[v];
                self.edges[e].residual-=delta;
                self.edges[e^1].residual+=delta;
                v=self.edges[e^1].to;
            }
            total+=delta;
        }
        (total,vec![])
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn all_four_node_graphs_match_direct_minimum_cuts(){
        let arcs=(0..4).flat_map(|a|(0..4).filter(move |&b|a!=b).map(move |b|(a,b))).collect::<Vec<_>>();
        for bits in 0..1usize<<arcs.len(){
            let mut network=Network::default();
            for _ in 0..4 {network.node();}
            let mut input=vec![];
            for (j,&(a,b)) in arcs.iter().enumerate(){
                if bits&(1<<j)!=0{
                    let rate=(1+j%3)as f64/4.;
                    network.connect(a,b,rate);
                    input.push((a,b,rate));
                }
            }
            let sum=|mask:usize|input.iter().filter(|&&(a,b,_)|mask&(1<<a)!=0 && mask&(1<<b)==0)
                .map(|v|v.2).sum::<f64>();
            let best=[1usize,3,5,7].into_iter().map(sum).fold(f64::INFINITY,f64::min);
            let (flow,side)=network.deliver(0,3,5.);
            assert_eq!(flow,best);
            let cut=side.iter().enumerate().filter(|(_,on)|**on).map(|(i,_)|1usize<<i).sum();
            assert_eq!(sum(cut),best);
        }
    }

    #[test]
    fn one_blocked_consumer_cannot_borrow_another_consumers_delivery(){
        let mut n=Network::default();
        let [s,a,b,c]=[();4].map(|_|n.node());
        n.connect(s,a,15.);
        n.connect(a,b,12.);
        n.connect(a,c,3.);
        let (fraction,cut)=n.simultaneous(s,&[(b,10.),(c,8.)],1.25);
        assert!((fraction-3./8.).abs()<1e-8);
        assert!(cut[b] && !cut[c]);
        n.connect(b,c,4.);
        let (fraction,_)=n.simultaneous(s,&[(b,10.),(c,8.)],1.25);
        assert!((fraction-15./18.).abs()<1e-8);
    }

    #[test]
    fn a_long_conveyor_uses_an_iterative_path(){
        let mut graph=Network::default();
        let start=graph.node();
        let mut last=start;
        for _ in 0..8192 {
            let next=graph.node();
            graph.connect(last,next,3.);
            last=next;
        }
        assert_eq!(graph.deliver(start,last,2.).0,2.);
    }
}

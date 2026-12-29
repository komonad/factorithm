//! Order-preserving direct transfers across two faces. Opposite machine
//! intervals intersect at exactly the columns where hands can be installed.
use super::*;

#[derive(Clone,Copy)]
enum Task { Pick, Place, Pass }

#[derive(Clone,Copy)]
struct Arms {
    name: &'static str,
    count: i32,
}

fn serve(item:&str,rate:f64,task:Task,long:bool,room:i32)->Option<Arms>{
    let db=data();
    let mut best=None;
    for name in ["inserter","fast-inserter",BULK,inserters::LONG] {
        if long!=(name==inserters::LONG) || !inserters::allowed(name){continue;}
        let hand=inserters::hand_capacity(name);
        let batch=hand.min(db.stack(item));
        let cap=match task {
            Task::Pick=>inserters::belt_service(name,item,true,batch),
            Task::Place=>inserters::belt_service(name,item,false,batch),
            Task::Pass=>inserters::throughput(name,"direct")*batch as f64/hand as f64,
        };
        if cap<=0. {continue;}
        let count=(rate/(cap*0.93)-EPS).ceil().max(1.) as i32;
        if count<=room && best.is_none_or(|a:Arms|count<a.count){best=Some(Arms{name,count});}
    }
    best
}

#[derive(Clone)]
struct Group {
    // The dense face has n machines and the opposite face has m.
    n:i32,
    m:i32,
    rate:f64,
    shift:Vec<i32>,
    links:Vec<(i32,i32,Arms)>,
}

struct Match<'a> {
    chain:&'a Stages<'a>,
    plan:&'a Plan,
    link:&'a str,
    demand:f64,
    dense:f64,
    sparse:f64,
    upstream:bool,
}

impl<'a> Match<'a> {
    fn read(chain:&'a Stages<'a>, plan:&'a Plan)->Option<Self> {
        let &[a,b]=chain.indices.as_slice() else{return None;};
        let src=&plan.processes[a];
        let dst=&plan.processes[b];
        let (link,q)=src.solid_output()?;
        let a=q*src.capacity(0);
        let b=dst.inputs[link]*dst.capacity(0);
        let upstream=a<=b;
        Some(Self{chain,plan,link,demand:q*src.runs_s,dense:a.min(b),sparse:a.max(b),upstream})
    }

    fn group(&self,n:i32)->Option<Group>{
        let m=(n-1).max(1);
        let rate=(n as f64*self.dense).min(m as f64*self.sparse);
        let side=self.chain.size;
        let mut shift=Vec::new();
        let mut links=Vec::new();
        let mut left=0;
        for j in 0..m {
            // Intersect cumulative production and consumption intervals.
            // Each positive overlap is an independent hand requirement.
            let mut right=side-1;
            for i in j..=(j+1).min(n-1) {
                let overlap=((i+1)*m).min((j+1)*n)-(i*m).max(j*n);
                if overlap<=0 {continue;}
                let amount=rate*f64::from(overlap)/f64::from(n*m);
                let arms=serve(self.link,amount,Task::Pass,false,side)?;
                if i==j {right=right.min(side-arms.count);}else{left=left.max(arms.count);}
                links.push((i,j,arms));
            }
            if left>right{return None;}
            // Nondecreasing offsets keep the sparse machines disjoint.
            let ideal=if n==1 {0}else{(side*(2*j+1)+m)/(2*m)};
            let dx=ideal.clamp(left,right);
            shift.push(dx);
            left=dx;
        }
        Some(Group{n,m,rate,shift,links})
    }

    fn partitions(&self)->Vec<Vec<Group>> {
        let count=self.chain.columns;
        let groups=(1..=count).filter_map(|n| self.group(n)).collect::<Vec<_>>();
        // At equal widths and machine counts retain the highest deliverable
        // rate. Fewer contacts break ties when several partitions saturate.
        #[derive(Clone,Default)]
        struct State{flow:f64,moves:i32,choice:usize}
        let mut dp=vec![std::collections::BTreeMap::new();(count+1) as usize];
        dp[0].insert(0,State::default());
        for width in 1..=count {
            let mut row=std::collections::BTreeMap::<i32,State>::new();
            for (index,g) in groups.iter().enumerate().take_while(|(_,g)|g.n<=width){
                let hands=g.links.iter().map(|v|v.2.count).sum::<i32>();
                for (&used,prev) in &dp[(width-g.n)as usize]{
                    let flow=prev.flow+g.rate;
                    let moves=prev.moves+hands;
                    let entry=row.entry(used+g.m).or_default();
                    if entry.flow+EPS<flow || (entry.flow-flow).abs()<=EPS && entry.moves>moves {
                        *entry=State{flow,moves,choice:index};
                    }
                }
            }
            dp[width as usize]=row;
        }
        let mut layouts=Vec::new();
        for (&machines,state) in &dp[count as usize] {
            if state.flow+EPS<self.demand || machines==count {continue;}
            let (mut a,mut b)=(count,machines);
            let mut pieces=Vec::new();
            while a>0 {
                let g=&groups[dp[a as usize][&b].choice];
                pieces.push(g.clone());
                a-=g.n;
                b-=g.m;
            }
            layouts.push(pieces);
        }
        layouts
    }
}

struct Wall {
    upstream:Vec<(i32,f64)>,
    downstream:Vec<(i32,f64)>,
    transfers:Vec<(i32,i32,Arms)>,
    width:i32,
}

impl Match<'_> {
    fn wall(&self, groups:&[Group], pad:i32)->Wall {
        let factor=self.demand/groups.iter().map(|g|g.rate).sum::<f64>();
        let side=self.chain.size;
        let mut x=1+pad;
        let mut dense=Vec::new();
        let mut sparse=Vec::new();
        let mut transfers=Vec::new();
        for g in groups {
            let share=g.rate*factor/self.demand;
            for i in 0..g.n {dense.push((x+i*side,share/g.n as f64));}
            for (j,&dx) in g.shift.iter().enumerate(){sparse.push((x+j as i32*side+dx,share/g.m as f64));}
            for &(i,j,arms) in &g.links {
                let a=x+i*side;
                let b=x+j*side+g.shift[j as usize];
                transfers.push((a.max(b),a.min(b)+side,arms));
            }
            x+=g.n*side;
        }
        let (upstream,downstream)=if self.upstream{(dense,sparse)}else{(sparse,dense)};
        Wall{upstream,downstream,transfers,width:x-1}
    }
}

#[derive(Clone,Copy)]
enum Order {
    Shared,
    Full{long_output:bool,cut:Option<i32>},
}

fn hand(b:&mut Board,p:P,d:u8,item:&str,arms:Arms)->Option<()> {
    b.add(arms.name,p,d,json!({})).ok()?;
    b.tag(p,item);
    Some(())
}

impl Match<'_> {
    fn install(&self,w:&Wall,order:Order,phase:usize)->Option<(Cell,Draft)> {
        let plan=self.plan;
        let chain=self.chain;
        let mut b=Board::default();
        let side=chain.size;
        let mid=side+2;
        let lower=mid+side+1;
        let end=w.width;
        let h=lower+2+i32::from(matches!(order,Order::Full{..}));
        let size=P(end+2,h);
        let mut services=Vec::new();
        for (r,face) in [&w.upstream,&w.downstream].into_iter().enumerate(){
            let i=chain.indices[r];
            let op=&plan.processes[i];
            let mut centers=vec![];
            for &(x,_) in face {
                let p=P(x+side/2,2+side/2+(side+1)*r as i32);
                b.machine(op,p,N).ok()?;
                centers.push(p);
            }
            services.push(Service{step:i,centers,required:op.runs_s});
        }
        for &(start,stop,arms) in &w.transfers{
            let shift=if phase%2==0 {0} else {stop-start-arms.count};
            for x in start+shift..start+shift+arms.count {
                hand(&mut b,P(x,mid),N,self.link,arms)?;
            }
        }
        b.port(P(0,0),chain.start,false).ok()?;
        let mut last=0;
        for &(x,frac) in &w.upstream{
            let arms=serve(chain.start,plan.inputs_s[chain.start]*frac,Task::Pick,false,side)?;
            for col in x..x+arms.count {
                hand(&mut b,P(col,1),N,chain.start,arms)?;
                last=col;
            }
        }
        for i in 1..=last {b.belt(P(i,0),E).ok()?;b.tag(P(i,0),chain.start);}
        let input=chain.shared;
        let output=chain.finish;
        let feed=plan.inputs_s[input];
        let rate=plan.outputs_s[output];
        let (far_in,far_out,cut,shared)=match order{
            Order::Shared=>(false,false,None,true),
            Order::Full{long_output,cut}=>(!long_output,long_output,cut,false),
        };
        let mut first=end;
        let mut tail=0;
        let mut before=0.;
        for &(x,frac) in &w.downstream {
            let pick=serve(input,feed*frac,Task::Pick,far_in,side)?;
            let drop=serve(output,rate*frac,Task::Place,far_out,side-pick.count)?;
            let mut free=(x..x+side).filter(|&i|{
                (!shared || i>2 && i!=end-1) && cut.is_none_or(|k|i<k || i>k+2)
            });
            for _ in 0..pick.count {
                let col=free.next()?;
                if shared && col>=end-1{return None;}
                hand(&mut b,P(col,lower),S,input,pick)?;
                tail=tail.max(col);
            }
            for _ in 0..drop.count {
                let col=free.next()?;
                if cut.is_some_and(|k|col<k){before+=rate*frac/drop.count as f64;}
                hand(&mut b,P(col,lower),N,output,drop)?;
                first=first.min(col);
            }
        }
        let meter=if shared {
            let line=Shared::side_feed(E,(input,S,feed),(output,S,rate))?;
            b.port(P(0,lower),input,false).ok()?;
            for (x,d) in [(1,E),(2,S)] {
                b.belt(P(x,lower),d).ok()?;
                b.tag(P(x,lower),input);
            }
            for x in 1..end-1 {
                let p=P(x,lower+1);
                b.belt(p,E).ok()?;
                b.tag(p,input);
                if x>=first {b.tag(p,output);}
            }
            line.separate(&mut b,P(end-1,lower+1),Filter::Splitter)?
        }else{
            let tier=plan.belts.allowed.primary();
            let lane=data().belts[tier.key].speed*240.;
            if before.max(rate-before)>lane+EPS || feed>lane*2.+EPS{return None;}
            let y=lower+1+i32::from(far_out);
            let raw=lower+1+i32::from(far_in);
            b.port(P(0,raw),input,false).ok()?;
            for x in 1..=tail {
                if far_out && cut.is_some_and(|k| (k-1..=k+3).contains(&x)){continue;}
                b.belt(P(x,raw),E).ok()?;
                b.tag(P(x,raw),input);
            }
            if let Some(k)=cut {
                if far_out {
                    b.underground(P(k-1,raw),P(k+3,raw),E,1).ok()?;
                    for x in [k-1,k+3] {b.tag(P(x,raw),input);}
                }
                for (i,d) in [E,E,S].into_iter().enumerate(){
                    let p=P(k+i as i32,y-1);
                    b.belt(p,d).ok()?;
                    b.tag(p,output);
                }
            }
            for x in first..=end {
                let p=P(x,y);
                b.belt(p,if cut==Some(x){N}else{E}).ok()?;
                b.tag(p,output);
            }
            P(end,y)
        };
        b.port(meter.step(E,1),output,true).ok()?;
        let cell=Cell{board:Board::default(),inputs:vec![],outputs:vec![],origin:P::default(),size,step:chain.indices[1],
            count:w.upstream.len()+w.downstream.len(),required:0.,services};
        Some((cell,Draft{b,size,links:vec![],offsets:vec![P::default()]}))
    }
}

pub(super) fn mount(chain:&Stages<'_>,plan:&Plan,trial:usize)->Vec<(Cell,Draft)>{
    let Some(net)=Match::read(chain,plan) else{return vec![]};
    let mut options=Vec::new();
    let lane=data().belts[plan.belts.allowed.primary().key].speed*240.;
    for mut pieces in net.partitions(){
        pieces.sort_by_key(|g|std::cmp::Reverse((g.n,g.m)));
        if trial%2==1 {pieces.reverse();}
        let w=net.wall(&pieces,0);
        if let Some(v)=net.install(&w,Order::Shared,trial){
            options.push(v);
        }
        for long_output in [false,true] {
            let cut=plan.outputs_s[chain.finish]>lane+EPS;
            if cut {
                let mut points=(2..w.width-2).collect::<Vec<_>>();
                points.sort_by_key(|&x|(w.width-2*x).abs());
                if let Some(v)=points.into_iter().find_map(|x|net.install(&w,
                    Order::Full{long_output,cut:Some(x)},trial)) {options.push(v);}
            }else if let Some(v)=net.install(&w,Order::Full{long_output,cut:None},trial){
                options.push(v);
            }
        }
    }
    options
}

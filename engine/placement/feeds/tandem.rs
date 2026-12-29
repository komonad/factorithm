//! A pair of raw ingredients can stay on the same sides of a conveyor
//! through several pickup rows. Capacity is checked independently on both
//! lanes before they become a single transport edge.
use super::*;

#[derive(Clone)]
struct Row {
    ends:[Endpoint;2],
    head:Pin,
    exit:Option<Tail>,
    limit:[f64;2],
    demand:[f64;2],
}

fn row(space:&Space<'_>,g:&Graph,mut ends:[Endpoint;2])->Option<([String;2],Row)> {
    let id=ends[0].owner;
    let c=&g.blocks[id];
    let a=g.sink(ends[0]);
    let z=g.sink(ends[1]);
    if a.name==z.name || junction(c.kind) || c.kind=="goal" || a.pin.p!=z.pin.p
        || a.pin.d!=z.pin.d^2 || ends.iter().any(|v|c.full.contains(&v.port))
        || c.cell.inputs.iter().filter(|v|v.pin.p==a.pin.p).count()!=2
        || c.cell.outputs.iter().any(|v|v.pin.p==a.pin.p){return None;}
    let belt=c.cell.board.get(a.pin.p)?;
    if !belt.name.ends_with("transport-belt") || belt.d%2==a.pin.d%2{return None;}
    if a.pin.d!=(belt.d+1)%4{ends.swap(0,1);}
    let lanes=ends.map(|e|g.sink(e));
    if lanes.iter().any(|s|s.name.contains('|')){return None;}
    let (left,cap_a)=trace(c,lanes[0],false,belt.d)?;
    let (right,cap_b)=trace(c,lanes[1],false,belt.d)?;
    if left!=right || cap_a<=EPS || cap_b<=EPS{return None;}
    let head=Pin::new(a.pin.p+space.offsets[id],belt.d);
    let exit=space.available(c,id,left,cap_a+cap_b);
    Some((lanes.map(|v|v.name.clone()),Row{ends,head,exit,limit:[cap_a,cap_b],demand:lanes.map(|v|v.rate)}))
}

fn load(rows:&[Row],mask:usize)->[f64;2]{
    let mut sum=[0.,0.];
    for (id,r) in rows.iter().enumerate(){
        if mask&(1<<id)!=0 {for i in 0..2{sum[i]+=r.demand[i];}}
    }
    sum
}

#[derive(Default,Clone)]
struct Line {
    gain:i32,
    order:Vec<usize>,
}

fn routes(rows:&[Row],price:&[Vec<Option<i32>>],min_roots:usize)->Vec<Vec<usize>>{
    let n=rows.len();
    if n<2 || n>10 || min_roots>=n{return vec![];}
    let size=1<<n;
    let mut lines=vec![vec![None::<Line>;n];size];
    let mut best=vec![Line::default();size];
    for mask in 1..size {
        let total=load(rows,mask);
        for i in 0..n {
            if mask&(1<<i)==0{continue;}
            let rest=mask^(1<<i);
            let line=if rest==0{
                Line{gain:0,order:vec![i]}
            }else if (0..2).all(|t|total[t]<=rows[i].limit[t]+EPS){
                let choice=lines[rest].iter().enumerate().filter_map(|(j,line)|{
                    let suffix=line.as_ref()?;
                    Some((price[i][j]? + suffix.gain,suffix))
                }).max_by_key(|x|x.0);
                let Some((gain,suffix))=choice else{continue;};
                Line{gain,order:std::iter::once(i).chain(suffix.order.iter().copied()).collect()}
            }else{continue;};
            if rest==0 || line.gain>best[mask].gain{best[mask]=line.clone();}
            lines[mask][i]=Some(line);
        }
    }
    let mut score=vec![vec![None;size];n+1];
    score[0][0]=Some((0,0));
    for mask in 1..size{
        let other=mask&(mask-1);
        let mut remainder=other;
        loop{
            let group=mask^remainder;
            let line=&best[group];
            if !line.order.is_empty(){
                for k in 1..=mask.count_ones()as usize{
                    if let Some((base,_))=score[k-1][remainder]{
                        let gain=base+line.gain;
                        if score[k][mask].is_none_or(|(s,_)|gain>s){score[k][mask]=Some((gain,group));}
                    }
                }
            }
            if remainder==0{break;}
            remainder=(remainder-1)&other;
        }
    }
    let mut mask=size-1;
    let mut count=(min_roots.max(1)..=n).max_by_key(|&k|score[k][mask]).unwrap();
    let mut chosen=Vec::new();
    while mask!=0{
        let group=score[count][mask].unwrap().1;
        if group.count_ones()>1{chosen.push(best[group].order.clone());}
        mask^=group;
        count-=1;
    }
    chosen
}

pub(in crate::placement) fn pair_rows(g:&mut Graph,b:&mut Board,size:P,offsets:&[P],inlets:&BTreeMap<String,usize>)->Answer<()>{
    let space=Space{board:b,size,offsets,reserved:reservations(g,offsets)};
    let mut grouped=BTreeMap::<(usize,P),Vec<Endpoint>>::new();
    let mut available=BTreeMap::<String,usize>::new();
    for &z in &g.external{
        let s=g.sink(z);
        *available.entry(s.name.clone()).or_default()+=1;
        grouped.entry((z.owner,s.pin.p)).or_default().push(z);
    }
    let mut classes=BTreeMap::<[String;2],Vec<Row>>::new();
    for ends in grouped.into_values(){
        let [u,v]=ends[..]else{continue;};
        if let Some((items,row))=row(&space,g,[u,v]){classes.entry(items).or_default().push(row);}
    }
    let mut probe=None;
    let mut discard=BTreeSet::new();
    let mut internal=BTreeSet::new();
    let mut reserved=BTreeSet::new();
    for (items,rows) in classes {
        let n=rows.len();
        if !(2..=10).contains(&n){continue;}
        let savings=items.iter().map(|item|available[item].saturating_sub(*inlets.get(item).unwrap_or(&1))).min().unwrap();
        if savings==0{continue;}
        let bundle=items.join("|");
        let mut costs=vec![vec![None;n];n];
        for (i,from) in rows.iter().enumerate(){
            let Some(src)=from.exit else{continue;};
            if reserved.contains(&src.world.next()){continue;}
            for (j,to) in rows.iter().enumerate(){
                if i==j || (0..2).any(|k|from.demand[k]+to.demand[k]>from.limit[k]+EPS){continue;}
                let p=src.world;
                let q=to.head;
                let limit=2*q.p.0 + 8 - (p.p.0-q.p.0).max(0);
                if limit<p.p.distance(q.p){continue;}
                let probe=probe.get_or_insert_with(||crate::router::Probe::new(b,size));
                if let Some(distance)=probe.service_leg(p,q,[p.next()].into_iter(),std::iter::empty()){
                    costs[i][j]=Some(limit-distance);
                }
            }
        }
        for order in routes(&rows,&costs,n.saturating_sub(savings)){
            let mut remaining=[0.;2];
            for index in (0..order.len()).rev(){
                let r=&rows[order[index]];
                let main=r.ends[0];
                let c=&mut g.blocks[main.owner];
                if index+1<order.len(){
                    let port=c.cell.outputs.len();
                    let exit=r.exit.ok_or("连续双料带缺少出口")?;
                    c.outlet(&bundle,remaining.iter().sum(),exit.local);
                    g.edges.push((at(main.owner,port),rows[order[index+1]].ends[0]));
                    if !reserved.insert(exit.world.next()){return Err("连续双料带出口重叠".into());}
                }
                for i in 0..2{remaining[i]+=r.demand[i];}
                if index==0{
                    for i in 0..2{
                        c.cell.inputs[r.ends[i].port].rate=remaining[i];
                        *available.get_mut(&items[i]).unwrap()-=order.len()-1;
                    }
                }else{
                    let pin=r.head.shift(P::default()-offsets[main.owner]);
                    c.cell.inputs[main.port]=Flow::new(&bundle,remaining.iter().sum(),pin.p,pin.d);
                    c.full.insert(main.port);
                    internal.extend(r.ends);
                    discard.insert(r.ends[1]);
                }
            }
        }
    }
    g.external.retain(|p|!internal.contains(p));
    for z in discard.into_iter().rev(){discard_inlet(g,z);}
    for p in reserved{b.reserved.remove(&p);}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(x:i32,demand:[f64;2])->Row {
        Row{ends:[at(0,0),at(0,1)],head:Pin::new(P(x,0),E),exit:None,limit:[7.5;2],demand}
    }

    #[test]
    fn a_single_lane_keeps_fractional_throughput()->Answer<()> {
        let mut c=Block::new("row",0);
        let b=&mut c.cell.board;
        b.add("transport-belt",P(0,0),E,json!({}))?;
        b.add("fast-inserter",P(0,1),N,json!({}))?;
        let stream=Flow::new("iron-plate",5.,P(0,0),S);
        let job=crate::plan::Job::parse(r#"{"per_min":{"iron-gear-wheel":90},"raw":["iron-plate"],
            "belts":{"allowed":["basic"],"input":{"tier":"basic","stacked":false},"output":{"tier":"basic","stacked":false}}}"#)?;
        let plan=crate::plan::for_layout(&job)?;
        let qty=crate::inserters::supply(&plan,||Ok(trace(&c,&stream,false,E).unwrap().1))?;
        assert!((qty-7.5).abs()<EPS);
        Ok(())
    }

    #[test]
    fn lane_overload_cannot_borrow_the_opposite_side(){
        let rows=[choice(3,[5.,1.]),choice(9,[3.,1.])];
        let cost=vec![vec![None,Some(8)],vec![None,None]];
        assert!(routes(&rows,&cost,1).is_empty());
    }

    #[test]
    fn chain_limits_apply_to_the_sum_on_each_side(){
        let rows=[choice(3,[2.,1.]),choice(9,[2.,2.]),choice(16,[3.5,4.5])];
        let cost=vec![vec![None,Some(8),None],vec![None,None,Some(12)],vec![None,None,None]];
        assert_eq!(routes(&rows,&cost,1),vec![vec![0,1,2]]);
        assert_eq!(routes(&rows,&cost,2),vec![vec![1,2]]);
        let mut smaller=rows;
        smaller[0].limit[1]=7.;
        assert_eq!(routes(&smaller,&cost,1),vec![vec![1,2]]);
    }

    #[test]
    fn lane_pairs_keep_side_order_and_external_totals()->Answer<()> {
        let mut g=Graph::default();
        let mut b=Board::default();
        let mut offsets=Vec::new();
        for x in [3,10,17] {
            let mut c=Block::new("row",0);
            let cell=&mut c.cell.board;
            for t in 0..4{
                cell.belt(P(t,0),E)?;
                cell.tag(P(t,0),"copper-plate");
                cell.tag(P(t,0),"iron-plate");
            }
            cell.add("fast-inserter",P(1,1),N,json!({}))?;
            cell.reserved.insert(P(4,0));
            let pickup=|d|Pin::new(P(0,0),d);
            let lanes=if x==10{[N,S]}else{[S,N]};
            for dir in lanes{
                c.inlet(if dir==S{"copper-plate"}else{"iron-plate"},if dir==S{1.}else{2.},pickup(dir),false);
            }
            let i=g.blocks.len();
            g.external.extend([at(i,0),at(i,1)]);
            let offset=P(x,4);
            offsets.push(offset);
            b.append(&c.cell.board,offset)?;
            g.blocks.push(c.finish()?);
        }
        pair_rows(&mut g,&mut b,P(27,10),&offsets,&BTreeMap::new())?;
        assert_eq!(g.external.len(),2);
        assert_eq!(g.sink(g.external[0]).rate,3.);
        assert_eq!(g.sink(g.external[1]).rate,6.);
        assert_eq!(g.edges.len(),2);
        for &(a,z) in &g.edges{
            let flow=g.source(a);
            assert_eq!(flow.name,"copper-plate|iron-plate");
            assert_eq!(flow.rate,g.sink(z).rate);
            assert_eq!(g.sink(z).pin.d,E);
            assert_eq!(z.port,0);
            assert!(!b.reserved.contains(&(flow.pin.next()+offsets[a.owner])));
        }
        Ok(())
    }
}

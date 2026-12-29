//! Physical service intervals for an exposed machine face. Parallel belts
//! may pass through a long swing. Only the pivots, the actual belt tiles
//! and their approaches have exclusive reservations.
use super::*;
use crate::contacts::access::Site;
use crate::inserters::{hand_capacity,speed};

fn services(r:&Request,policy:&Policy,width:usize)->Vec<(&'static str,usize,Option<hands::Pickup>)> {
    let mut choices=vec![];
    let base=r.pickup.as_ref().map_or_else(||inserters::output(r.item), |g|g.hands[0].kind);
    choices.push((base,r.count,None));
    for (name,spec) in &data().inserters {
        if spec.burner || !inserters::allowed(name) || spec.reach()==Some(1) ||
            (spec.wait_for_full_hand && r.paired.is_some()) {continue}
        let mode=if r.pickup.is_some() {
            if r.paired.is_some() {"feed-mixed"}else{"feed"}
        }else{"extract"};
        let grip=hand_capacity(name);
        let work=|item:&str,qty:f64|qty*grip as f64/data().stack(item).min(grip) as f64;
        let effort=work(r.item,r.rate)+r.paired.map_or(0.,|(k,q)|work(k,q));
        let capacity=speed(name,mode)*policy.hand_use;
        if capacity<=EPS {continue}
        let n=((effort/capacity-EPS).ceil() as usize).max(1);
        if n>width {continue}
        let group=hands::Pickup{
            hands:vec![hands::Hand{kind:name.as_str(),filter:None};n],
            peak:effort/(capacity*n as f64)
        };
        choices.push((name.as_str(),n,Some(group)));
    }
    choices
}

fn combinations(sites:&[Site],n:usize,selected:&mut Vec<Site>,emit:&mut impl FnMut(&[Site])) {
    if n==0 {emit(selected); return}
    if sites.len()<n{return}
    for (i,s) in sites.iter().take(sites.len()-n+1).enumerate(){
        selected.push(*s);
        combinations(&sites[i+1..],n-1,selected,emit);
        selected.pop();
    }
}

pub(super) fn offers(board:&Board,center:P,r:&Request,through:bool,variant:usize,policy:&Policy)->Option<Vec<Choice>>{
    let host=board.get(center)?;
    let output=r.pickup.is_none();
    let (lo,hi)=board.bounds();
    let baseline=(hi-lo).area();
    let mut options=vec![];
    let free=|p:&P|board.get(*p).is_none() && !board.reserved.contains(p);
    for (name,n,group) in services(r,policy,host.size.0.max(host.size.1) as usize){
        let arm=&data().inserters[name];
        let approaches=arm.access(host,output);
        for ((face,_),mut row) in approaches {
            row.retain(|s|free(&s.pivot)&&free(&s.end));
            let side=if face.is_multiple_of(2){E}else{S};
            combinations(&row,n,&mut vec![],&mut |sites| {
                let a=sites[0].end;
                let z=sites[sites.len()-1].end;
                let mut directions=vec![(a,z,side),(z,a,side^2)];
                // A terminal pickup also admits an approach normal to its
                // machine face. A through run needs space beyond the tap.
                if !output && a==z && r.paired.is_none(){
                    directions.push((a,a,face^2));
                }
                for (start,end,d) in directions {
                    if r.lane.is_some_and(|lane|(face+4-d)%4!=lane){continue}
                    let head=Pin::new(start,d);
                    let tail=Pin::new(end,d);
                    let window=Window{head,tail,face};
                    let pads=sites.iter().map(|s|s.pivot).collect::<Vec<_>>();
                    let mut footprint=pads.iter().copied().chain(window.belt()).collect::<Vec<_>>();
                    let body=footprint.len();
                    if !output||through {footprint.push(head.before());}
                    if output {footprint.push(tail.next());}
                    if r.paired.is_some() {
                        footprint.push(head.before().step(d+1,1));
                        footprint.push(head.before().step(d+3,1));
                    }
                    if !footprint.iter().all(free) || (body..footprint.len()).any(|i|footprint[..i].contains(&footprint[i])) {continue}
                    let mut min=lo;
                    let mut max=hi;
                    for &p in &footprint[..body]{
                        min.0=min.0.min(p.0);min.1=min.1.min(p.1);
                        max.0=max.0.max(p.0+1);max.1=max.1.max(p.1+1);
                    }
                    let extent=max-min;
                    let delta=extent.area()-baseline;
                    let mouth=if output{tail.next()}else{head.before()};
                    let closed=4-mouth.neighbors().iter().filter(|p|free(p)).count() as i32;
                    let heading=if output || variant.is_multiple_of(2) {E}else{W};
                    let bias=match variant%4{
                        1=>extent.0,2=>extent.1,_=>0
                    };
                    let score=2*delta+2*bias+closed*3+if d==heading{0}else if d==heading^2{5}else{2}
                        +body as i32;
                    options.push(Choice{window,pads,footprint,service:group.clone(),score});
                }
            });
        }
    }
    options.sort_by_key(|o|o.score);
    (!options.is_empty()).then_some(options)
}

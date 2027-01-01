use super::*;
use crate::{discharge::Tail, weave};

// Exposed belt tiles between upstream machines and the remaining arm
// positions form separate constraints on one continuous feed.
pub(super) fn feed(block:&mut Block,policy:&Policy,a:&Allocation,centers:&[P],
                   start:usize, n:usize, direction:u8) -> Option<()> {
    let u=&a.units[start];
    if u.feed.is_empty() {return Some(())}
    let b=&mut block.cell.board;
    let first=centers[start];
    let side=b.get(first)?.size.0;
    let loads=u.feed.iter().map(|(k,&q)|(k.as_str(),q)).collect::<Vec<_>>();
    let capacity=if loads.len()==1 {1.}else{0.5};
    if loads.iter().any(|(k,q)|q*n as f64>data().belt_rate(k)*capacity+EPS) {return None}
    let pickup=hands::pickup(&loads,side as usize,policy)?;
    let near=first.1-side/2 + if direction==S {0}else{side-1};
    let arm=near + if direction==S {-1}else{1};
    let y=arm*2-near;
    let windows=centers[start..start+n].iter().map(|p|{
        let x=p.0-side/2;
        (x,x+side-1,pickup.hands.len(),0)
    }).collect::<Vec<_>>();
    let mut left=windows[0].0-1;
    while b.get(P(left,y)).is_some() || b.get(P(left-1,y)).is_some() {
        left-=1;
    }
    let right=windows.last()?.1;
    let initial=[0,weave::ENDED];
    let route=weave::schedule_access(left,right,&windows,initial,None,|x|
        (b.get(P(x,y)).is_none(),b.get(P(x,arm)).is_none()))?;
    let [tiles,_]=weave::materialize(b,left,y,&route,initial,[E,E]).ok()?;
    let names=loads.iter().map(|&(k,_)|k).collect::<Vec<_>>();
    for (lo,hi,_,_) in windows {
        let mut pads=tiles.iter().filter(|&&x|lo<=x && x<=hi).map(|&x|P(x,arm))
            .filter(|&p|b.get(p).is_none()).collect::<Vec<_>>();
        pads.sort_by_key(|p|((2*p.0-lo-hi).abs(),p.0));
        hands::place(b,&pads,direction,&pickup,&names)?;
    }
    for &x in &tiles {
        for k in &names {b.tag(P(x,y),k);}
    }
    let end=P(tiles.last()?+1,y);
    if b.get(end).is_none(){b.reserved.insert(end);}
    let mut pin=P(left-1,y);
    if loads.len()==2 {
        b.belt(pin,E).ok()?;
        for k in &names {b.tag(pin,k);}
        for (d,(k,q)) in [N,S].into_iter().zip(loads){
            block.inlet(k,q*n as f64,Pin::new(pin,d),false);
        }
    } else {
        let (k,q)=loads[0];
        pin.0+=1;
        block.inlet(k,q*n as f64,Pin::new(pin,E),q*n as f64>data().belt_rate(k)*0.5+EPS);
    }
    Some(())
}

pub(super) fn collect(block:&mut Block,plan:&Plan,policy:&Policy,a:&Allocation,
                      centers:&[P],start:usize,direction:u8,buried:bool)->Option<()> {
    let b=&mut block.cell.board;
    let u=&a.units[start];
    let n=a.outputs/2;
    let item=u.item.as_str();
    let rate=n as f64*u.rate;
    let side=b.get(centers[start])?.size.0;
    let mut drops=vec![];
    for &center in &centers[start..start+n]{
        let mut pivots=(0..side).map(|i|P(center.0-side/2+i,
            center.1-side/2 + if direction==S {side}else{-1})).collect::<Vec<_>>();
        pivots.sort_by_key(|p|(2*(p.0-center.0)+1-side.rem_euclid(2)).abs());
        let used=hands::transfer(b,&pivots,direction,item,u.rate,policy,Some(plan))?;
        drops.extend(pivots[..used].iter().map(|p|p.step(direction,1)));
    }
    drops.sort_by_key(|v|v.0);
    let last=*drops.last()?;
    let mut x=drops[0].0;
    if buried {
        // Leave the last three tiles free for the saturated-lane merge.
        // An underground crossing only helps if a beacon footprint fits.
        let reach=crate::inserters::tiers().primary().reach();
        let clearance=dimensions(BEACON,N).0;
        for pair in drops.windows(2) {
            let a=pair[0].0+1;
            let z=(pair[1].0-1).min(last.0-3).min(a+reach);
            if z-a<=clearance {continue;}
            while x<a {
                clusters::belt(b,P(x,last.1),E,item)?;
                x+=1;
            }
            let (from,to)=(P(a,last.1),P(z,last.1));
            b.underground(from,to,E,1).ok()?;
            b.tag(from,item);
            b.tag(to,item);
            x=z+1;
        }
    }
    while x<=last.0 {
        clusters::belt(b,P(x,last.1),E,item)?;
        x+=1;
    }
    let mut tail=Pin::new(last,E);
    if policy.allow_spur && (2.*rate+EPS>=data().belt_rate(item)) {
        if let Some(t)=Tail::find(b,tail) {
            tail=t.inside(b,item).ok()?;
        }
    }
    block.outlet(item,rate,tail);
    Some(())
}

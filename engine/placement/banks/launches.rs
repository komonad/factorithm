//! A contiguous input interval has two decisions: its starting row and
//! which loader serves each intake. A belt starting next to the requested
//! intake needs no free approach cell. Other launches must leave the edge.
use super::*;

fn conflicts(board:&Board,from:Pin,to:Pin)->i64{
    if from.next()==to.p {return i64::from(from.d!=to.d);}
    let p=from.next();
    i64::from(board.occ.contains_key(&p) || board.reserved.contains(&p))
        +i64::from(to.before().0==0)
}

fn matching(board:&Board,y:i32,pins:&[Pin])->Option<(i64,Vec<usize>)> {
    let n=pins.len();
    let reach=pins.iter().map(|p|(p.p.1-y).unsigned_abs() as i64).max().unwrap_or(0);
    let priority=(reach+n as i64+2)*n as i64;
    let costs=(0..n).map(|i|{
        let from=Pin::new(P(0,y+i as i32),E);
        pins.iter().map(|&p|conflicts(board,from,p)*priority+i64::from(from.p.1.abs_diff(p.p.1))).collect()
    }).collect::<Vec<Vec<_>>>();
    let order=super::super::ports::assign(&costs)?;
    let lost=order.iter().enumerate().map(|(i,&j)|costs[i][j]/priority).sum();
    Some((lost,order))
}

fn risk(bank:&Bank,y:i32,b:&Board,pin:&impl Fn(Endpoint)->Pin)->i64 {
    if bank.liquid || !bank.networks.is_empty(){return 0;}
    bank.targets.iter().enumerate().map(|(i,&p)|
        conflicts(b,Pin::new(P(0,y+i as i32),E),pin(p))).sum()
}

/// Reprice only contested entrances. All rows remain available because
/// movable hands and lateral connections can clear a nominal conflict.
pub(super) fn resolve(banks:&mut [Bank],board:&Board,height:usize,initial:Vec<i32>,
    pin:impl Fn(Endpoint)->Pin)->Vec<i32>{
    let old:i64=banks.iter().zip(&initial).map(|(b,&y)|risk(b,y,board,&pin)).sum();
    if old==0{return initial;}
    let priority=1.+banks.iter().map(|v|v.costs.iter().filter(|c|c.is_finite())
        .fold(0f64,|a,c|a.max(*c))).sum::<f64>();
    for bank in banks.iter_mut().filter(|b|!b.liquid && b.networks.is_empty()){
        let pins=bank.targets.iter().map(|&p|pin(p)).collect::<Vec<_>>();
        for (y,price) in bank.costs.iter_mut().enumerate().filter(|(_,v)|v.is_finite()){
            let from=y as i32;
            let cost=if pins.iter().any(|p|p.p.0==1) {
                matching(board,from,&pins).map(|v|v.0).unwrap_or(0)
            } else {
                (0..bank.width).map(|i|{
                    let p=P(1,from+i as i32);
                    i64::from(board.occ.contains_key(&p)||board.reserved.contains(&p))
                }).sum()
            };
            *price+=priority*cost as f64;
        }
    }
    let Ok(starts)=arrange(banks,height) else{return initial};
    let mut choices=vec![];
    let mut new=0;
    for (i,(bank,&y)) in banks.iter().zip(&starts).enumerate(){
        let here=risk(bank,y,board,&pin);
        if here==0{continue;}
        let pins=bank.targets.iter().map(|&p|pin(p)).collect::<Vec<_>>();
        if let Some((lost,order))=matching(board,y,&pins).filter(|(n,_)|*n<here) {
            new+=lost;
            choices.push((i,order));
        } else {
            new+=here;
        }
    }
    if new>=old{return initial;}
    for (i,order) in choices {
        let b=&mut banks[i];
        b.targets=order.iter().map(|&j|b.targets[j]).collect();
        b.rates=order.iter().map(|&j|b.rates[j]).collect();
    }
    starts
}

/// Price each interval after reserving the entire first belt tile for a
/// tier change. Both the loader-to-intake assignment and the order of
/// material groups are decisions of the same placement.
pub(super) fn stage(banks:&mut [Bank],board:&Board,height:usize,
                    pin:impl Fn(Endpoint)->Pin,phase:usize)->Answer<Vec<i32>>{
    let mut permutations=BTreeMap::new();
    for (index,bank) in banks.iter_mut().enumerate(){
        if bank.liquid {continue;}
        if !bank.networks.is_empty(){return Err("共用分流入口需要独立的换速通道".into());}
        let targets=bank.targets.iter().map(|&p|pin(p)).collect::<Vec<_>>();
        for (y,price) in bank.costs.iter_mut().enumerate().filter(|(_,p)|p.is_finite()) {
            let costs=(0..bank.width).map(|i|{
                let at=P(1,(y+i)as i32);
                let origin=Pin::new(at,E);
                targets.iter().map(|&to|{
                    if to.p==at && to.d==E && board.get(at).is_some_and(|e|e.name.ends_with("transport-belt")
                        && e.d==E && e.cargo.len()<=1) {return 0;}
                    if board.occ.contains_key(&at) || board.reserved.contains(&at)
                        || origin.next()!=to.p && (board.reserved.contains(&origin.next())
                         ||board.get(origin.next()).is_some_and(|e|!e.name.ends_with("inserter"))) {
                        return 1i64<<40;
                    }
                    let density=origin.next().neighbors().iter()
                        .filter(|q|board.occ.contains_key(q)||board.reserved.contains(q)).count();
                    let direction=crate::solver::floor::wire(origin,to);
                    let extra=match phase%3{
                        0=>0,
                        1=>density as i64*3,
                        _=>i64::from((to.before().1-at.1).abs()),
                    };
                    i64::from(direction)+extra
                }).collect::<Vec<_>>()
            }).collect::<Vec<_>>();
            let Some(order)=super::super::ports::assign(&costs)else{*price=f64::INFINITY;continue;};
            let sum=order.iter().enumerate().map(|(i,&k)|costs[i][k]).sum::<i64>();
            if sum>=1i64<<40 {*price=f64::INFINITY;continue;}
            *price+=sum as f64;
            permutations.insert((index,y),order);
        }
    }
    let starts=arrange(banks,height)?;
    for (index,(bank,&y)) in banks.iter_mut().zip(&starts).enumerate(){
        if bank.liquid {continue;}
        let order=permutations.get(&(index,y as usize)).ok_or("入口没有可用直段")?;
        bank.targets=order.iter().map(|&j|bank.targets[j]).collect();
        bank.rates=order.iter().map(|&j|bank.rates[j]).collect();
    }
    Ok(starts)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn a_loader_can_meet_a_placed_intake_inside_the_bank(){
        let mut b=Board::default();
        b.belt(P(1,6),E).unwrap();
        let pins=[Pin::new(P(4,5),E),Pin::new(P(1,6),E),Pin::new(P(5,9),E)];
        for perm in [[1,2,0],[2,0,1],[0,1,2]]{
            let p=perm.map(|i|pins[i]);
            let (cost,order)=matching(&b,5,&p).unwrap();
            assert_eq!(cost,0);
            assert_eq!(p[order[1]].p,P(1,6));
            assert_eq!(matching(&b,1,&p).unwrap().0,1);
        }
    }
}

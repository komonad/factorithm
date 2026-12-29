//! A pressure path can take an empty pivot and release a different one.
//! Branch on the arms missing a distinct site, keeping earlier choices free.
use super::*;
use crate::normalize::pipes::Detours;

fn assign(b:&Board, options:&[Vec<Slot>])->Result<Change,Vec<P>> {
    fn augment(i:usize, b:&Board, options:&[Vec<Slot>], taken:&mut BTreeMap<P,usize>, visited:&mut BTreeSet<usize>)->bool {
        if !visited.insert(i){return false;}
        for s in &options[i] {
            if b.get(s.p).is_some(){continue;}
            if let Some(&j)=taken.get(&s.p) {
                if !augment(j,b,options,taken,visited){continue;}
            }
            taken.insert(s.p,i);
            return true;
        }
        false
    }
    let mut taken=BTreeMap::new();
    let mut missing=None;
    for i in 0..options.len(){
        let mut visited=BTreeSet::new();
        if !augment(i,b,options,&mut taken,&mut visited) {
            let pivots=visited.into_iter().flat_map(|j|&options[j]).map(|s|s.p)
                .filter(|&p| b.get(p).is_some_and(|e|matches!(e.name.as_str(),"pipe"|"pipe-to-ground")))
                .collect::<Vec<_>>();
            if pivots.is_empty(){return Err(pivots);}
            if missing.as_ref().is_none_or(|old:&Vec<P>|old.len()>pivots.len()){
                missing=Some(pivots);
            }
        }
    }
    if let Some(v)=missing{return Err(v);}
    let slots=options.iter().enumerate().map(|(i,choices)|
        *choices.iter().find(|s|taken.get(&s.p)==Some(&i)).unwrap()).collect::<Vec<_>>();
    Ok(Change{cut:slots.iter().map(|s|s.index).max().unwrap()+1,across:None,slots})
}

pub(super) fn solve(b:&Board,options:&[Vec<Slot>])->Option<(Board, Change)> {
    // A terminal can be retired after its last pickup. Tighten the end
    // of the common path first, then allow more downstream positions.
    let end=options.iter().filter_map(|row|row.iter().map(|s|s.index).min()).max()?;
    let last=options.iter().flatten().map(|s|s.index).max()?;
    for limit in [end,last]{
        let trimmed=options.iter().map(|row|row.iter().copied().filter(|s|s.index<=limit).collect()).collect::<Vec<_>>();
        if let Some(pair)=displace(b,&trimmed) {return Some(pair);}
        if limit==last {break;}
    }
    None
}

fn displace(b:&Board, options:&[Vec<Slot>])->Option<(Board,Change)>{
    if options.is_empty(){return None;}
    let mut pending=vec![BTreeSet::new()];
    let mut seen=BTreeSet::new();
    let mut paths=None;
    while let Some(cuts)=pending.pop() {
        if seen.len()>=128 {break;}
        if !seen.insert(cuts.clone()){continue;}
        let mut next=b.clone();
        if !cuts.is_empty() {
            let map=paths.get_or_insert_with(||Detours::new(b)).as_ref()?;
            if map.apply(&mut next,&cuts).is_err(){continue;}
        }
        match assign(&next,options) {
            Ok(c)=>return Some((next,c)),
            Err(blocked)=>{
                for p in blocked.into_iter().rev() {
                    let mut demand=cuts.clone();
                    if demand.insert(p){pending.push(demand);}
                }
            }
        }
    }
    None
}

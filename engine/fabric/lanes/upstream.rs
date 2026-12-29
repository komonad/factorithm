//! Reassign independent inlets and reserve junctions for crowded row ends.
use super::*;

pub(super) fn place(draft: &mut Draft, ids: [usize; 2], d: u8) -> Option<()> {
    let [a, b] = ids.map(|i| &draft.links[i]);
    let mut probe = crate::router::Probe::new(&draft.b, draft.size);
    for (i, l) in draft.links.iter().enumerate() {
        if !ids.contains(&i) {
            probe.commit(l.from.next());
            if l.to.arrivals == 0 {
                probe.commit(l.to.before());
            }
        }
    }
    let site = probe.junction([(a.from, a.to), (b.from, b.to)], d)?;
    attach(draft,ids,d,site,false)
}

fn attach(draft:&mut Draft,ids:[usize;2],d:u8,site:Pin,swap:bool)->Option<()> {
    let [a,b]=ids.map(|i|&draft.links[i]);
    let sink=Pin::new(a.to.p,d);
    let joint = Link {
        from: site,
        to: sink,
        item: format!("{}|{}", a.item, b.item),
        rate: a.rate + b.rate,
    };
    draft.b.belt(site.p, site.d).ok()?;
    for i in ids {
        let l = &mut draft.links[i];
        draft.b.tag(site.p, &l.item);
        l.to = Pin::new(site.p, (l.to.d + site.d + 4 - d + 2*u8::from(swap)) % 4);
    }
    draft.links.push(joint);
    Some(())
}

pub(super) fn obstructed(draft:&Draft,ids:[usize;2])->bool{
    ids.iter().any(|&i|{
        let p=draft.links[i].to.before();
        !p.inside(draft.size) || p.0==0 || p.0==draft.size.0-1
            || draft.links.iter().enumerate().any(|(j,other)|j!=i && other.to.arrivals==0 && other.to.before()==p)
            || draft.b.reserved.contains(&p)
            || draft.b.get(p).is_some_and(|e|!e.name.ends_with("inserter"))
    })
}

pub(crate) fn prepare(draft: &mut Draft) {
    if check_grid(draft.size).is_err() {
        return;
    }
    let eligible = shareable(&draft.b, draft.size, &draft.links, 0);
    for m in eligible {
        if obstructed(draft,m.inputs) {
            let _ = place(draft, m.inputs, m.heading as u8);
        }
    }
}

/// A joint can be adjacent to the pickup or around its first corner.
/// Enumerate its three incident contacts independently of complete paths,
/// then negotiate those paths with every other net.
fn offers(draft:&Draft,m:&crate::router::Merge,swap:bool)->Vec<(i64,i32,Pin)> {
    let ids=m.inputs;
    let [a,b]=ids.map(|i|&draft.links[i]);
    let d=m.heading as u8;
    let sink=Pin::new(a.to.p,d);
    let mut claims=BTreeSet::new();
    for (j,l) in draft.links.iter().enumerate(){
        if !ids.contains(&j) && l.from.next()!=l.to.p {
            claims.insert(l.from.next());
            if l.to.arrivals==0 {claims.insert(l.to.before());}
        }
    }
    let free=|p:P|p.inside(draft.size) && p.0>0 && p.0<draft.size.0-1
        && !claims.contains(&p) && !draft.b.reserved.contains(&p) && draft.b.get(p).is_none();
    let mut choices=vec![];
    for p in rect(P(1,0),draft.size-P(1,0)) {
        if !free(p){continue;}
        for dir in DIRS {
            let from=Pin::new(p,dir);
            if from.next()==sink.p {
                if dir!=d {continue;}
            }else if !free(from.next()){continue;}
            let pins=[a,b].map(|l|Pin::new(p,(l.to.d+dir+4-d+2*u8::from(swap))%4));
            if [a,b].into_iter().zip(pins).any(|(l,to)|{
                if l.from.next()==p {return l.from.d!=to.d;}
                !free(to.before()) || from.next()==l.from.next()
            }){continue;}
            if DIRS.into_iter().any(|v|{
                let prev=p.step(v,-1);
                draft.b.feeds_belt(prev,v) && ![a,b].iter().any(|l|l.from.p==prev && l.from.d==v)
            }) {continue;}
            let cost=crate::solver::floor::wire(a.from,pins[0])
                +crate::solver::floor::wire(b.from,pins[1])
                +crate::solver::floor::wire(from,sink);
            choices.push((i64::from(cost),p.distance(sink.p),from));
        }
    }
    choices
}

pub(super) fn alternatives(draft:&Draft,allow_swap:bool)->Vec<Draft>{
    let mut merges=shareable(&draft.b,draft.size,&draft.links,0);
    merges.retain(|m|obstructed(draft,m.inputs));
    if merges.is_empty() {return vec![];}
    let mut assignments=vec![];
    for m in &merges {
        let mut choices=Vec::new();
        for swap in [false,true] {
            if swap && !(allow_swap && m.swappable){continue;}
            for (cost,distance,pin) in offers(draft,m,swap) {
                choices.push((cost,distance,pin,swap));
            }
        }
        if choices.is_empty(){return vec![];}
        assignments.push((m,choices));
    }
    assignments.sort_by_key(|(_,v)|v.len());
    let mut seen=BTreeSet::new();
    let mut result=vec![];
    for phase in 0..3 {
        let mut taken=BTreeSet::new();
        let mut solution=vec![];
        for (_,choices) in &assignments {
            let best=choices.iter().filter(|&&(_,_,p,_)|{
                p.p.neighbors().into_iter().chain([p.p]).all(|q|!taken.contains(&q))
            }).min_by_key(|&&(cost,length,p,swap)|{
                let rank=match phase {
                    0=>i64::from(length)*8+cost,
                    1=>cost,
                    _=>cost+4*i64::from(length)+i64::from(!swap)*8,
                };
                (rank,p.p,p.d,swap)
            });
            let Some(&(_,_,p,swap))=best else {break};
            taken.extend([p.p,p.next(),p.p.step((p.d+1)%4,1),p.p.step((p.d+3)%4,1)]);
            solution.push((p.p,p.d,swap));
        }
        if solution.len()!=assignments.len() || !seen.insert(solution.clone()){continue;}
        let mut changed=draft.clone();
        if assignments.iter().zip(solution).all(|((m,_),(p,d,swap))|{
            attach(&mut changed,m.inputs,m.heading as u8,Pin::new(p,d),swap).is_some()
        }){result.push(changed);}
    }
    result
}

fn swap(d: &mut Draft, i: usize, j: usize) {
    let (a, b) = (d.links[i].from, d.links[j].from);
    d.links[i].from = b;
    d.links[j].from = a;
    let x = d.b.feeder_load.remove(&a.p);
    let y = d.b.feeder_load.remove(&b.p);
    if let Some(x) = x {
        d.b.feeder_load.insert(b.p, x);
    }
    if let Some(y) = y {
        d.b.feeder_load.insert(a.p, y);
    }
}

pub(crate) fn rewire(draft: &Draft) -> Vec<Draft> {
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut pairs = Vec::new();
    let mut unique = BTreeMap::new();
    for l in &draft.links {
        *unique.entry(l.from.p).or_insert(0usize) += 1;
    }
    for (i, l) in draft.links.iter().enumerate() {
        if l.from.p.0 == 0
            && l.from.d == E
            && unique[&l.from.p] == 1
            && !l.item.contains('|')
            && draft.b.get(l.from.p).is_some_and(|e| {
                Survey::homogeneous(e, &l.item) && e.attrs.get("control_behavior").is_none()
            })
        {
            groups.entry(&l.item).or_default().push(i);
        }
    }
    for ids in groups.values().filter(|v| v.len() > 1) {
        for &i in ids {
            let l = &draft.links[i];
            let delta = (l.to.p.1 - l.from.p.1).abs();
            if l.to.p.0 > 7 || delta <= l.to.p.0 {
                continue;
            }
            let &j = ids
                .iter()
                .min_by_key(|&&j| (draft.links[j].from.p.1 - l.to.p.1).abs())
                .unwrap();
            if i != j {
                pairs.push((Reverse(delta - l.to.p.0), i.min(j), i.max(j)));
            }
        }
    }
    pairs.sort_unstable();
    let mut seen = BTreeSet::new();
    pairs
        .into_iter()
        .filter(|&(_, i, j)| seen.insert((i, j)))
        .take(2)
        .map(|(_, i, j)| {
            let mut other = draft.clone();
            swap(&mut other, i, j);
            other
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reassignments_keep_independent_loads_and_items() {
        let mut draft = Draft {
            b: Board::default(),
            size: P(30, 26),
            links: vec![],
            offsets: vec![],
        };
        for (k, y, dest, rate) in [
            ("iron-plate", 1, P(3, 19), 3.),
            ("iron-plate", 2, P(24, 4), 6.),
            ("copper-plate", 18, P(24, 19), 4.),
        ] {
            let source = P(0, y);
            draft.b.port(source, k, false).unwrap();
            draft.b.feeder_load.insert(source, rate * 16.);
            draft.links.push(Link {
                from: Pin::new(source, E),
                to: Pin::new(dest, E),
                item: k.into(),
                rate,
            });
        }
        let options = rewire(&draft);
        assert_eq!(options.len(), 1);
        let alt = &options[0];
        assert_eq!(alt.links[0].from.p, P(0, 2));
        assert_eq!(alt.links[1].from.p, P(0, 1));
        assert_eq!(alt.links[2].from.p, P(0, 18));
        assert_eq!(draft.links[0].from.p, P(0, 1));
        for l in &alt.links {
            assert_eq!(alt.b.feeder_load[&l.from.p], l.rate * 16.);
        }
        draft.links.push(draft.links[1].clone());
        assert!(rewire(&draft).is_empty());
    }
}

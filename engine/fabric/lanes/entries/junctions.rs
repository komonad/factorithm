//! Assign the final two incoming lanes and the position of their merge together.
//! A single trunk preserves lane order around a bend. At a side-loading junction
//! the sources can exchange sides only when the pickups allow that exchange.
use super::*;
use crate::router::{Merge,reach::Reach};
use crate::solver::floor::wire;

#[derive(Clone, Copy)]
struct Entry {
    ids: [usize; 2],
    ends: [Pin; 2],
    trunk: Option<(Pin, Pin)>,
    distance: i64,
}

impl Entry {
    fn contacts(self) -> impl Iterator<Item = P> {
        let joint = self.trunk.map(|(p, _)|p.p);
        let launch = self.trunk.and_then(|(p,z)| (p.next()!=z.p).then(||p.next()));
        self.ends.into_iter().map(|end|end.before()).chain(joint).chain(launch)
    }

    fn install(self, draft: &mut Draft) -> Option<()> {
        if let Some((from,to))=self.trunk {
            draft.b.belt(from.p, from.d).ok()?;
            let [a,b]=self.ids.map(|i|&draft.links[i]);
            let joint=Link{from,to,item:format!("{}|{}",a.item,b.item),rate:a.rate+b.rate};
            for link in [a,b] {
                draft.b.tag(from.p,&link.item);
            }
            draft.links.push(joint);
        }
        for (i,to) in self.ids.into_iter().zip(self.ends) {
            draft.links[i].to=to;
        }
        Some(())
    }
}

struct Space<'a> {
    board: Survey<'a>,
    field: Reach,
    /// A fixed approach belongs to a non-participating net.
    fixed: BTreeSet<P>,
    starts: BTreeMap<P,usize>,
}

impl Space<'_> {
    fn open(&self,p:P,source:Option<usize>) -> bool {
        p.inside(self.board.size) && p.0>0 && p.0<self.board.size.0-1
        && !self.board.protected.contains(&p)
        && !self.fixed.contains(&p)
        && self.starts.get(&p).is_none_or(|&j|Some(j)==source)
        && self.board.b.get(p).is_none_or(|e|e.name.ends_with("inserter"))
    }

    fn candidate(&self,m:&Merge,ends:[Pin;2],trunk:Option<(Pin,Pin)>)->Option<Entry>{
        let mut distance=0;
        for (i,end) in m.inputs.into_iter().zip(ends) {
            let from=self.board.links[i].from;
            if from.next()==end.p {
                if from.d!=end.d {return None;}
            }else if !self.open(end.before(),Some(i)) || trunk.is_some_and(|(q,_)|q.next()==from.next()) {
                return None;
            }
            distance+=i64::from(wire(from,end));
        }
        if let Some((from,to))=trunk {
            distance+=1+i64::from(wire(from,to));
        }
        Some(Entry{ids:m.inputs,ends,trunk,distance})
    }

    fn options(&self, m:&Merge, swap:bool, relay:bool) -> Vec<Entry> {
        let poses=incidence(&self.board,m,swap);
        let mut result=poses.iter().filter_map(|&pair|self.candidate(m,pair,None)).collect::<Vec<_>>();
        let sink=Pin::new(self.board.links[m.inputs[0]].to.p,m.heading as u8);
        let sources=m.inputs.map(|i|self.board.links[i].from);
        let arrival=sources.map(|s|self.field.from(s));
        let penalty=i64::from(self.board.size.area());
        let price=|ends:[Pin;2]|{
            i64::from(!arrival[0].accepts(ends[0]))+i64::from(!arrival[1].accepts(ends[1]))
        };
        let mut clear=false;
        for entry in &mut result {
            let blocked=price(entry.ends);
            entry.distance+=blocked*penalty;
            clear|=blocked==0;
        }
        if !relay && clear {return result;}
        let pickup=self.field.toward(sink);
        let approaches=DIRS.into_iter().filter(|&d|d!=sink.d^2)
            .map(|d|sink.p.step(d,-1)).filter(|&q|self.open(q,None)).collect::<Vec<_>>();
        if approaches.is_empty() {return result;}
        for p in rect(P(1,0),self.board.size-P(1,0)) {
            if !self.board.free(p) || self.fixed.contains(&p)
                || self.starts.get(&p).is_some_and(|i|!m.inputs.contains(i))
                || DIRS.into_iter().any(|d|{
                    let q=p.step(d,-1);
                    access::feeds(self.board.b,q,d) && !sources.iter().any(|a|a.p==q && a.d==d)
                }) { continue; }
            for d in DIRS {
                let from=Pin::new(p,d);
                if from.next()==sink.p {
                    if d==sink.d^2 {continue;}
                } else if !self.open(from.next(),None) { continue; }
                for pose in &poses {
                    let ends=pose.map(|end|Pin::new(p,(end.d+4+d-sink.d)%4));
                    if let Some(mut choice)=self.candidate(m,ends,Some((from,sink))) {
                        choice.distance+=penalty*(price(ends)+i64::from(!pickup.contains(from)));
                        if approaches.iter().any(|&q|q==p && from.next()==sink.p ||
                            q!=p && !ends.iter().any(|e|e.before()==q)) {
                            result.push(choice);
                        }
                    }
                }
            }
        }
        result
    }
}

#[derive(Clone,Default)]
struct Bundle {
    choices: Vec<Entry>,
    used: BTreeSet<P>,
    score:i64,
}

pub(in crate::fabric::lanes) fn placements(draft:&Draft,swap:bool,budget:usize)->Vec<Draft>{
    let merges=shareable(&draft.b,draft.size,&draft.links,0);
    if !merges.iter().any(|m|upstream::obstructed(draft,m.inputs)) {return vec![];}
    let Some(board)=Survey::new(draft) else{return vec![]};
    let active=merges.iter().flat_map(|m|m.inputs).collect::<BTreeSet<_>>();
    let movable=hand_pools(&draft.b).into_iter().flat_map(|(used,_)|used).collect::<BTreeSet<_>>();
    let fixed=draft.b.occ.keys().filter(|p|!movable.contains(p)).chain(&draft.b.reserved).copied();
    let field=Reach::new(draft.size,fixed);
    let mut space=Space{board,field,fixed:BTreeSet::new(),starts:BTreeMap::new()};
    for (j,l) in draft.links.iter().enumerate(){
        if l.from.next()!=l.to.p {
            space.starts.insert(l.from.next(),j);
            if !active.contains(&j) && l.to.arrivals==0 {space.fixed.insert(l.to.before());}
        }
    }
    let mut domains=Vec::new();
    for m in &merges {
        let offers=space.options(m,swap,upstream::obstructed(draft,m.inputs));
        if offers.is_empty() {return vec![];}
        domains.push(offers);
    }
    domains.sort_by_key(Vec::len);
    let mut result=vec![];
    let mut seen=BTreeSet::new();
    // Short trunks minimize merge overhead. End-to-end distances favor a
    // merge close to the producers when both paths cross the same obstacle.
    for emphasis in [0,4] {
        let mut beam=vec![Bundle::default()];
        for domain in &domains {
            let mut next=Vec::new();
            for (k,s) in beam.iter().enumerate() {
                for (j,&choice) in domain.iter().enumerate() {
                    if choice.contacts().any(|p|s.used.contains(&p)){continue;}
                    let reach=choice.trunk.map_or(0,|(a,b)|i64::from(a.p.distance(b.p)));
                    next.push((s.score+choice.distance+emphasis*reach,k,j));
                }
            }
            if next.len()>2*budget {
                next.select_nth_unstable(2*budget);
                next.truncate(2*budget);
            }
            next.sort_unstable();
            beam=next.into_iter().map(|(score,k,j)|{
                let mut step=beam[k].clone();
                step.choices.push(domain[j]);
                step.used.extend(domain[j].contacts());
                step.score=score;
                step
            }).collect();
            if beam.is_empty(){return result;}
        }
        let mut count=0;
        for state in beam {
            if !state.choices.iter().any(|v|v.trunk.is_some()) { continue; }
            let signature=state.choices.iter().map(|v|(v.ends[0].p,v.ends.map(|e|e.d),v.trunk.map(|(p,_)|p.d))).collect::<Vec<_>>();
            if !seen.insert(signature){continue;}
            let mut branch=draft.clone();
            if state.choices.iter().all(|e|e.install(&mut branch).is_some()){
                result.push(branch);
                count+=1;
                if count>=budget.div_ceil(2){break;}
            }
        }
    }
    result
}

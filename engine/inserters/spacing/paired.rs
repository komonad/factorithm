//! Hands reaching distinct parallel tracks have independent service orders.
//! Enumerate a machine face, then assign whole faces and disjoint face
//! pairs along the bank. A word stores the physical arm identities.
use super::*;
use crate::regularity::arms;

type Word = Vec<(usize,P)>;

// A direct hand belongs to both machines. Attach it to the face that
// has the other service contacts. Its legal slots still have to lie in
// the intersection of the two footprints.
fn hosts(b:&Board, line:&[usize])->BTreeMap<usize,(usize,bool)> {
    let mut options=BTreeMap::new();
    let mut supply=BTreeMap::new();
    for &id in line {
        let e=&b.entities[id];
        let Some(stroke)=e.stroke() else {continue;};
        for (target,other) in [(stroke.drop.tile,stroke.pickup.tile),(stroke.pickup.tile,stroke.drop.tile)]{
            let Some(&owner)=b.occ.get(&target) else{continue;};
            if !b.entities[owner].production_site(){continue;}
            let Some(peer)=b.get(other) else{continue;};
            let track=BeltTier::by_name(&peer.name).is_some();
            if !track && !peer.production_site(){continue;}
            let face=(owner,target<e.pos);
            let v=supply.entry(face).or_insert((false,0));
            v.0|=track;
            v.1+=1;
            options.entry(id).or_insert_with(Vec::new).push(face);
        }
    }
    options.into_iter().filter_map(|(id,faces)|{
        Some((id,faces.into_iter().max_by_key(|key| supply[key])?))
    }).collect()
}

type Hosts=BTreeMap<usize,(usize,bool)>;

/// A pickup and a discharge on a shared track may pass each other when
/// they handle disjoint materials. The order within each stream is fixed.
fn independent(a:&Entity,b:&Entity)->bool{
    reach(a)!=reach(b) || a.d==b.d^2 && !a.cargo.is_empty() && !b.cargo.is_empty()
        && a.cargo.iter().all(|item|!b.cargo.contains(item))
}

fn words(b:&Board,limits:&Limits,ids:&[usize])->Vec<Word>{
    let participants=ids.iter().map(|&i|b.entities[i].pos).collect::<BTreeSet<_>>();
    let mut out=vec![Word::new()];
    for &id in ids{
        let hand=&b.entities[id];
        let allowed=domain(b,limits,hand,Some(&participants)).into_iter().filter(|pad|
            (pad.cut.is_none() || !limits.streams.is_empty()) && (hand.pos==pad.at || b.hands.iter().all(|(fixed,slots)|
               !fixed.contains(&hand.pos) || slots.contains(&pad.at)))
        ).collect::<Vec<_>>();
        let mut next=Vec::new();
        for current in out{
            for pad in &allowed{
                if current.iter().any(|&(other,p)|p==pad.at ||
                    !independent(&b.entities[other],hand) && p>pad.at) {continue;}
                let mut choice=current.clone();
                choice.push((id,pad.at));
                next.push(choice);
            }
        }
        out=next;
    }
    for word in &mut out {word.sort_unstable_by_key(|p|p.1);}
    out
}

#[derive(Clone,Copy,Default,PartialEq,Eq,PartialOrd,Ord)]
struct Score{
    covered:usize,
    reflected:usize,
    regular:usize,
    squares:usize,
    neighbours:usize,
    movement:Reverse<i32>,
}

impl Score{
    fn append(mut self,board:&Board,word:&Word)->Self{
        for &(i,at) in word{
            self.movement.0+=board.entities[i].pos.distance(at);
        }
        for row in word.chunk_by(|a,b|a.1.distance(b.1)==1){
            self.neighbours+=row.len()-1;
            let names=row.iter().map(|&(i,_)|(&board.entities[i].name,board.entities[i].d)).collect::<Vec<_>>();
            let (value,_)=arms::intervals(&names);
            self.covered+=value.covered;
            self.squares+=value.squares;
        }
        self
    }
}

// Reflect the odd faces into the even frame. A word can then be compared
// across the entire bank, including a pair separated by a locked contact.
fn signature<'a>(b:&'a Board,owners:&Hosts,word:&[(usize,P)],index:usize)->Vec<(i32,&'a str,u8)>{
    let mut marks=Vec::new();
    for &(id,at) in word{
        let (owner,_)=owners[&id];
        let hand=&b.entities[id];
        let machine=&b.entities[owner];
        let P(dx,dy)=at-machine.pos;
        let offset=if hand.d%2==0{2*dx+1-machine.size.0%2}else{2*dy+1-machine.size.1%2};
        marks.push((if index%2==0{offset}else{-offset},hand.name.as_str(),hand.d));
    }
    if index%2!=0{marks.reverse();}
    marks
}

// Each transition either consumes one face or joins two consecutive
// faces at their seam. Reuse the transition costs for every feasible
// orientation of the repeated cell.
struct Transition {
    first:usize,
    word:Word,
    value:Score,
    phases:[Option<usize>;2],
}

fn choose(b:&Board,owners:&Hosts,choices:&[Vec<Word>])->Word{
    let mut shapes=BTreeMap::new();
    let mut frequencies=Vec::new();
    let mut phases=Vec::new();
    for (i,group) in choices.iter().enumerate(){
        let mut current=Vec::new();
        for word in group{
            let shape=signature(b,owners,word,i);
            let idx=*shapes.entry(shape).or_insert_with(||{
                frequencies.push(0usize);
                frequencies.len()-1
            });
            frequencies[idx]+=1;
            current.push(idx);
        }
        phases.push(current);
    }
    let mut layers=Vec::new();
    for (i,options) in choices.iter().enumerate(){
        let mut layer=Vec::new();
        for (k,word) in options.iter().enumerate(){
            let end=Some(phases[i][k]);
            layer.push(Transition{first:i,word:word.clone(),value:Score::default().append(b,word),phases:[None,end]});
            if i==0 {continue;}
            for (j,start) in choices[i-1].iter().enumerate(){
                if start.last().unwrap().1.distance(word[0].1)!=1 {continue;}
                let mut pair=start.clone();
                pair.extend(word);
                let value=Score::default().append(b,&pair);
                layer.push(Transition{first:i-1,word:pair,value,phases:[Some(phases[i-1][j]),end]});
            }
        }
        layers.push(layer);
    }
    let mut best=None;
    for phase in 0..frequencies.len(){
        if frequencies[phase]<2 && phase!=0 {continue;}
        let mut dp=vec![(Score::default(),0)];
        for layer in &layers{
            let Some(entry)=layer.iter().enumerate().map(|(id,t)|{
                let mut s=dp[t.first].0;
                s.covered+=t.value.covered;
                s.regular+=t.phases.iter().filter(|&&p|p==Some(phase)).count();
                s.neighbours+=t.value.neighbours;
                s.squares+=t.value.squares;
                s.movement.0+=t.value.movement.0;
                (s,id)
            }).max_by_key(|e|e.0) else{return vec![];};
            dp.push(entry);
        }
        let mut n=choices.len();
        let value=dp[n].0;
        if best.as_ref().is_some_and(|&(prior,_)|prior>=value){continue;}
        let mut answer=Vec::new();
        while n>0{
            let t=&layers[n-1][dp[n].1];
            answer.extend_from_slice(&t.word);
            n=t.first;
        }
        answer.sort_unstable_by_key(|x|x.1);
        best=Some((value,answer));
    }
    best.map(|(_,v)|v).unwrap_or_default()
}

fn measure(b:&Board,owners:&Hosts,word:&Word)->Score{
    let mut shapes=BTreeMap::new();
    for (i,face) in word.chunk_by(|a,z|owners[&a.0]==owners[&z.0]).enumerate(){
        *shapes.entry(signature(b,owners,face,i)).or_insert(0usize)+=1;
    }
    let center=word[0].1 + word.last().unwrap().1;
    let reflected=word.iter().zip(word.iter().rev()).filter(|&(&(a,p),&(z,q))|{
        p+q==center && b.entities[a].name==b.entities[z].name && b.entities[a].d==b.entities[z].d
    }).count();
    Score{reflected,regular:shapes.into_values().max().unwrap_or_default(),..Score::default().append(b,word)}
}

fn solve(b:&Board,limits:&Limits,owners:&Hosts,line:&[usize])->Word{
    let mut choices=Vec::new();
    for ids in line.chunk_by(|&a,&z|owners[&a]==owners[&z]){
        choices.push(words(b,limits,ids));
    }
    // All columns belong to disjoint projections of machines on one side.
    // A complete word can only exchange pivots within its own projection.
    let original=line.iter().map(|&id|(id,b.entities[id].pos)).collect::<Word>();
    let proposal=choose(b,owners,&choices);
    if proposal.len()!=line.len() || proposal.windows(2).any(|r|r[0].1>=r[1].1) {
        return Vec::new();
    }
    let score=measure(b,owners,&proposal);
    if score.covered==0 || score<=measure(b,owners,&original) {return Vec::new();}
    proposal
}

pub(super) fn arrange(b:&mut Board,limits:&Limits)->BTreeSet<P>{
    let mut fixed=BTreeSet::new();
    let mut moves=BTreeMap::new();
    for ids in arms::lines(b).values(){
        if ids.len()<2 {continue;}
        let owners=hosts(b,ids);
        for group in ids.chunk_by(|&i,&j|{
            let Some(&(a,side))=owners.get(&i)else{return false;};
            let Some(&(z,same))=owners.get(&j)else{return false;};
            let left=&b.entities[a];
            let right=&b.entities[z];
            side==same && same_service(left,right) && left.size==right.size
                && (a==z || if b.entities[i].d%2==0{
                    left.pos.1==right.pos.1 && right.pos.0-left.pos.0==left.size.0
                }else{left.pos.0==right.pos.0 && right.pos.1-left.pos.1==left.size.1})
        }){
            if group.len()<2{continue;}
            let selected=solve(b,limits,&owners,group);
            if selected.iter().any(|&(id,p)|fixed.contains(&p)||fixed.contains(&b.entities[id].pos)){continue;}
            for (id,p) in selected{
                let old=b.entities[id].pos;
                if old!=p{moves.insert(old,p);}
                fixed.insert(p);
            }
        }
    }
    if !moves.is_empty(){
        let changed=moves.iter().map(|(p,q)|(b.occ[p],*q)).collect::<Vec<_>>();
        for p in moves.keys(){b.occ.remove(p);}
        for (id,p) in changed{
            b.entities[id].pos=p;
            let prior=b.occ.insert(p,id);
            debug_assert!(prior.is_none());
        }
        b.move_anchors(&moves);
    }
    fixed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E,N};
    use serde_json::json;

    fn bank(outer:&str,inner:&str)->Board{
        let mut b=Board::default();
        for x in [0,3]{
            let id=b.add("assembling-machine-2",P(x,0),N,json!({})).unwrap();
            b.entities[id].recipe="automation-science-pack".into();
            for (u,kind) in [(x,outer),(x+1,inner)]{
                let attrs=if u==0 {json!({"control_behavior":{}})} else {json!({})};
                let id=b.add(kind,P(u,-2),N,attrs).unwrap();
                b.entities[id].cargo.push(if kind==LONG{"iron-gear-wheel"}else{"copper-plate"}.into());
            }
        }
        for (y,name) in [(-4,"iron-gear-wheel"),(-3,"copper-plate")]{
            for x in -2..=5 {b.belt(P(x,y),E).unwrap();b.tag(P(x,y),name);}
        }
        b
    }

    #[test]
    fn either_reach_can_be_the_axis_of_a_mirrored_pair(){
        for (outer,inner) in [("inserter",LONG),(LONG,"inserter")]{
            let mut b=bank(outer,inner);
            let contacts=|b:&Board|b.entities.iter().filter_map(|e|{
                let s=e.stroke()?;
                Some((e.name.clone(),b.get(s.drop.tile)?.pos,b.get(s.pickup.tile)?.cargo.clone()))
            }).collect::<Vec<_>>();
            let before=contacts(&b);
            let old=arms::measure(&b);
            assert_eq!(old.covered,0);
            super::super::space(&mut b,true);
            let row=[0,1,2,3].map(|x|b.get(P(x,-2)).unwrap().name.as_str());
            assert_eq!(row,[outer,inner,inner,outer]);
            assert!(b.get(P(0,-2)).unwrap().attrs.get("control_behavior").is_some());
            assert_eq!(contacts(&b),before);
            assert_eq!(arms::measure(&b).covered,4);
            let positions=b.occ.clone();
            super::super::space(&mut b,true);
            assert_eq!(b.occ,positions);
        }
    }

    #[test]
    fn one_hand_per_machine_pairs_across_every_available_seam(){
        let mut b=Board::default();
        for x in [0,3,6,9,12,15]{
            let id=b.add("assembling-machine-2",P(x,0),N,json!({})).unwrap();
            b.entities[id].recipe="iron-gear-wheel".into();
            b.add("inserter",P(x,-2),N,json!({})).unwrap();
        }
        for x in -1..=16 {b.belt(P(x,-3),E).unwrap();b.tag(P(x,-3),"iron-plate");}
        super::super::space(&mut b,true);
        for x in [1,2,7,8,13,14]{assert_eq!(b.get(P(x,-2)).unwrap().name,"inserter");}
        assert_eq!(arms::measure(&b).covered,6);
    }

    #[test]
    fn staggered_opposite_banks_retain_independent_material_contacts(){
        use crate::board::S;
        let mut b=Board::default();
        for side in [0,1]{
            for k in 0..6{
                let center=P(3*k+side,7*side);
                let id=b.add("assembling-machine-2",center,N,json!({})).unwrap();
                b.entities[id].recipe="iron-gear-wheel".into();
                let y=2+3*side;
                for (offset,kind,d) in if side==0{[(-1,"inserter",S),(1,LONG,N)]}else{[(-1,LONG,N),(1,"inserter",S)]}{
                    b.add(kind,P(center.0+offset,y),d,json!({})).unwrap();
                }
            }
        }
        let mut limits=Limits::new(&b,true);
        for x in -2..=18 {
            for y in [3,4]{
                b.belt(P(x,y),E).unwrap();
                b.tag(P(x,y),if y==3{"iron-plate"}else{"iron-gear-wheel"});
                limits.streams.insert(P(x,y),y as usize);
            }
        }
        let contacts=|b:&Board| b.entities.iter().filter_map(|e|{
            let s=e.stroke()?;
            let machine=|p|b.get(p).map(|e:&Entity|if e.recipe.is_empty(){P(0,e.pos.1)}else{e.pos});
            Some((machine(s.pickup.tile),machine(s.drop.tile)))
        }).collect::<Vec<_>>();
        let before=contacts(&b);
        arrange(&mut b,&limits);
        assert_eq!(contacts(&b),before);
        let m=arms::measure(&b);
        assert_eq!(m.covered,24);
        assert!(m.groups.iter().all(|v|v.len()==4));
    }

    #[test]
    fn missing_power_and_a_gap_in_the_far_track_exclude_a_permutation(){
        let mut b=bank("inserter",LONG);
        let original=b.occ.clone();
        super::super::space(&mut b,false);
        assert_eq!(b.occ,original);
        b.remove_unwired(&BTreeSet::from([P(2,-4)]));
        super::super::space(&mut b,true);
        assert_ne!(b.get(P(2,-2)).map(|e|e.name.as_str()),Some(LONG));
    }
}

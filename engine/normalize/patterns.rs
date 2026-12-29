//! Equally spaced stations and aligned rows define equivalent beacon sites.
//! A translated site counts only when both machines actually receive its field.
use super::*;
use std::cmp::Reverse;

#[derive(Clone,Copy,Debug,Eq,PartialEq,Ord,PartialOrd)]
enum Relation {
    Translation(P),
    ReflectX(i32),
    ReflectY(i32),
}

impl Relation {
    fn apply(self,p:P)->P{
        match self{
            Self::Translation(q)=>p+q,
            Self::ReflectX(c)=>P(c-p.0,p.1),
            Self::ReflectY(c)=>P(p.0,c-p.1),
        }
    }
}

#[derive(Clone,Copy,Debug,Eq,PartialEq,Ord,PartialOrd)]
struct Pair{
    left:usize,
    right:usize,
    map:Relation,
}

fn peers(b:&Board)->BTreeSet<Pair>{
    let mut pairs=BTreeSet::new();
    for vertical in [false,true]{
        let coords=|p:P|if vertical{P(p.1,p.0)}else{p};
        let mut families=BTreeMap::new();
        for (i,e) in b.entities.iter().enumerate(){
            if e.recipe.is_empty(){continue;}
            let P(x,y)=coords(e.pos);
            let key=(&e.name,&e.recipe,e.size);
            families.entry(key).or_insert_with(BTreeMap::new)
                .entry(y).or_insert_with(BTreeMap::new).insert(x,i);
        }
        for rows in families.values(){
            for row in rows.values(){
                // A reflected pair can alternate within a longer translation.
                // Both the station sequence and the pose sequence have a pitch.
                let mut sequences=BTreeMap::new();
                for (&x,&i) in row{
                    let e=&b.entities[i];
                    for k in [None,Some((e.d,e.attrs["mirror"]==true))]{
                        sequences.entry(k).or_insert_with(Vec::new).push((x,i));
                    }
                }
                for series in sequences.values(){
                    for w in series.windows(3){
                        if w[1].0-w[0].0!=w[2].0-w[1].0 {continue;}
                        for edge in w.windows(2){
                            let (left,right)=(edge[0].1,edge[1].1);
                            let a=&b.entities[left];
                            let z=&b.entities[right];
                            let map=if a.d==z.d^2 && (a.d%2==0)==vertical{
                                let c=edge[0].0+edge[1].0-i32::from(coords(a.size).0%2==0);
                                if vertical{Relation::ReflectY(c)}else{Relation::ReflectX(c)}
                            }else{Relation::Translation(z.pos-a.pos)};
                            pairs.insert(Pair{left,right,map});
                        }
                    }
                }
            }
            let lines=rows.iter().collect::<Vec<_>>();
            for two in lines.windows(2){
                let (&u,a)=two[0];
                let (&v,z)=two[1];
                let matches=a.iter().filter_map(|(x,&i)|Some((i,*z.get(x)?))).collect::<Vec<_>>();
                if matches.len()<2{continue;}
                for (left,right) in matches{
                    let span=coords(b.entities[left].size).1;
                    let c=u+v-i32::from(span%2==0);
                    let map=if vertical{Relation::ReflectX(c)}else{Relation::ReflectY(c)};
                    pairs.insert(Pair{left,right,map});
                }
            }
        }
    }
    pairs
}

#[derive(Default)]
struct Model{
    comparisons:usize,
    pitch:BTreeMap<i32,usize>,
    weight:BTreeMap<(P,P),usize>,
    partners:BTreeMap<P,Vec<(P,usize)>>,
}

fn ordered(a:P,b:P)->(P,P){if a<=b{(a,b)}else{(b,a)}}

impl Model{
    fn learn(b:&Board,beacons:&[Beacon])->Self{
        let fields=fields(b);
        let mut receivers=BTreeMap::<usize,Vec<usize>>::new();
        let mut owner=BTreeMap::new();
        for (i,e) in beacons.iter().enumerate(){
            if let Some(group)=fields.get(&e.old){
                for &m in &group.machines{receivers.entry(m).or_default().push(i);}
            }
            for &p in &e.options{owner.insert(p,i);}
        }
        let mut model=Self::default();
        for Pair{left,right,map} in peers(b){
            let (Some(a),Some(z))=(receivers.get(&left),receivers.get(&right))else{continue;};
            let pitch=b.entities[left].pos.distance(b.entities[right].pos);
            *model.pitch.entry(pitch).or_default()+=1;
            model.comparisons+=a.len().min(z.len());
            let mut matches=BTreeSet::new();
            for &i in a{
                for &p in &beacons[i].options{
                    let q=map.apply(p);
                    if owner.get(&q).is_some_and(|j|z.contains(j)){
                        matches.insert(ordered(p,q));
                    }
                }
            }
            for edge in matches{*model.weight.entry(edge).or_default()+=1;}
        }
        for (&(p,q),&w) in &model.weight{
            model.partners.entry(p).or_default().push((q,w));
            if p!=q{model.partners.entry(q).or_default().push((p,w));}
        }
        model
    }

    fn score(&self,sites:&BTreeSet<P>)->usize{
        self.weight.iter().filter_map(|(&(p,q),&w)|(sites.contains(&p)&&sites.contains(&q)).then_some(w)).sum()
    }
}

#[derive(Clone)]
struct Assignment {
    points:Vec<P>,
    occupied:BTreeSet<P>,
    repeats:usize,
    local:Score,
}

impl Assignment{
    fn key(&self)->(usize,i32,i32,i32,i32){
        (self.repeats,-self.local.stagger,self.local.joins,self.local.touching,-self.local.distance)
    }
    fn extend(&self,p:P,old:P,model:&Model)->Option<Self>{
        let mut local=self.local;
        for &q in self.occupied.range(P(p.0-5,i32::MIN)..=P(p.0+5,i32::MAX)){
            if intersects(p,q){return None;}
            local.pair(p,q,1);
        }
        local.distance+=old.distance(p);
        let mut draft=self.clone();
        draft.local=local;
        draft.occupied.insert(p);
        draft.points.push(p);
        if let Some(matches)=model.partners.get(&p){
            draft.repeats+=matches.iter().filter(|(q,_)|draft.occupied.contains(q)).map(|v|v.1).sum::<usize>();
        }
        Some(draft)
    }
}

// Edge-aligned towers form a local unit. Its displacement is feasible
// only when it preserves the field and clearance of every member.
fn units(variables:&[Beacon])->Vec<(Vec<usize>,Vec<P>)>{
    let index=variables.iter().enumerate().map(|(i,e)|(e.old,i)).collect::<BTreeMap<_,_>>();
    let mut result=vec![];
    let mut seen=BTreeSet::new();
    let side=dimensions(BEACON,N).0;
    for (i,first) in variables.iter().enumerate(){
        if !seen.insert(i){continue;}
        let mut offsets=first.options.iter().map(|&p|p-first.old).collect::<Vec<_>>();
        let mut ids=vec![i];
        let mut cursor=0;
        while cursor<ids.len(){
            let e=&variables[ids[cursor]];
            cursor+=1;
            offsets.retain(|&v|e.options.contains(&(e.old+v)));
            for d in [N,E,S,W]{
                if let Some(&j)=index.get(&e.old.step(d,side)){
                    if seen.insert(j){ids.push(j);}
                }
            }
        }
        result.push((ids,offsets));
    }
    result
}

fn solve(b:&Board,variables:&[Beacon],model:&Model)->Option<Assignment>{
    let mut groups=units(variables);
    groups.retain(|(_,offsets)|offsets.len()>1);
    if groups.is_empty(){return None;}
    let spans=spans(b);
    let mut best=Assignment{
        points:variables.iter().map(|v|v.old).collect(),
        occupied:variables.iter().map(|v|v.old).collect(),
        repeats:0,local:Score::default(),
    };
    best.repeats=model.score(&best.occupied);
    let mut bands=BTreeMap::<_,BTreeSet<_>>::new();
    for (id,(members,_)) in groups.iter().enumerate(){
        for &i in members{
            let p=variables[i].old;
            for (axis,row) in [(0,p.0),(1,p.1)]{bands.entry((axis,row)).or_default().insert(id);}
        }
    }
    let mut bands=bands.into_values().collect::<Vec<_>>();
    bands.sort_by_key(|band|Reverse(band.len()));
    bands.dedup();
    for band in bands{
        let members=band.iter().flat_map(|&id|groups[id].0.iter().copied()).collect::<Vec<_>>();
        let mut frozen=best.occupied.clone();
        for &i in &members{frozen.remove(&best.points[i]);}
        let mut wave=vec![Assignment{points:Vec::new(),repeats:model.score(&frozen),occupied:frozen,local:Score::default()}];
        let width=(4096/members.len()).clamp(16,96);
        for id in band {
            let (ids,offsets)=&groups[id];
            let mut next=vec![];
            for state in &wave{
                for &delta in offsets{
                    let placement=ids.iter().try_fold(state.clone(),|plan,&i|{
                        let old=variables[i].old;
                        plan.extend(old+delta,old,model)
                    });
                    if let Some(candidate)=placement{next.push(candidate);}
                }
            }
            next.sort_by_key(|s|Reverse(s.key()));
            next.dedup_by(|a,b|a.occupied==b.occupied);
            next.truncate(width);
            wave=next;
        }
        if let Some(winner)=wave.into_iter().find(|v|v.repeats>best.repeats&&spans.iter().all(|s|!s.is_disjoint(&v.occupied))){
            best.occupied=winner.occupied;
            best.repeats=winner.repeats;
            for (&id,p) in members.iter().zip(winner.points){best.points[id]=p;}
        }
    }
    Some(best)
}
pub(crate) fn harmonize(b:&mut Board)->Option<Value>{
    if b.entities.iter().filter(|e|e.name==BEACON).count()<3{return None;}
    let mut variables=choices(b,4,false);
    let (lo,hi)=b.bounds();
    let spans=crate::report::hull::spans(b,lo,hi);
    for v in &mut variables{
        v.options.retain(|&p|p==v.old||square(p,3).all(|q|{
            let (l,r)=spans[(q.1-lo.1)as usize];
            q.0>=l && q.0<r
        }));
    }
    let model=Model::learn(b,&variables);
    if model.comparisons==0{return None;}
    let old=variables.iter().map(|v|v.old).collect::<BTreeSet<_>>();
    let initial=model.score(&old);
    let best=solve(b,&variables,&model)?;
    if best.repeats<=initial{return None;}
    let moves=variables.iter()
        .zip(&best.points).filter_map(|(e,&p)|(p!=e.old).then_some((e.id,p))).collect::<Vec<_>>();
    let changed=moves.iter().map(|&(id,p)|{
        let a=b.entities[id].pos;
        [a.0,a.1,p.0,p.1]
    }).collect::<Vec<_>>();
    let mut draft=b.clone();
    apply_moves(&mut draft,&moves);
    draft.check_belt_spans().ok()?;
    let bounds=b.production_bounds()?;
    let inside=|p:P|(p-bounds.0).inside(bounds.1-bounds.0);
    if !moves.iter().all(|(_,p)|square(*p,3).all(inside)){return None;}
    *b=draft;
    Some(json!({"before":initial,"after":best.repeats,"opportunities":model.comparisons,
        "intervals":model.pitch,"moves":changed}))
}

#[cfg(test)]
mod tests{
    use super::*;

    fn row(pitch:i32)->Answer<Board>{
        let mut b=Board::default();
        for i in 0..4{
            let x=6+pitch*i;
            let mut e=Entity::new("assembling-machine-3",P(x,8),N,json!({}));
            e.recipe="iron-gear-wheel".into();
            b.insert(e)?;
            b.beacon(P(x,4+i32::from(i==1)))?;
            b.add(POLE,P(x,12),N,json!({}))?;
        }
        Ok(b)
    }

    #[test]
    fn pitch_is_inferred_from_repeated_machine_stations()->Answer<()>{
        for pitch in [6,8,11]{
            let mut b=row(pitch)?;
            let links=peers(&b);
            assert!(links.iter().any(|p|p.map==Relation::Translation(P(pitch,0))));
            b.rotate_cw();
            assert!(peers(&b).iter().any(|p|p.map==Relation::Translation(P(0,pitch))));
        }
        Ok(())
    }

    #[test]
    fn a_repeated_field_preserves_recipients_and_grid_membership()->Answer<()>{
        let mut b=row(8)?;
        let before=b.clone();
        let effects=fields(&b);
        let result=harmonize(&mut b).expect("row has a movable beacon");
        assert!(result["after"].as_u64()>result["before"].as_u64());
        let mut levels=BTreeSet::new();
        for (a,z) in before.entities.iter().zip(&b.entities) {
            if a.name==BEACON{
                assert!(effects.get(&a.pos)==effects.get(&z.pos));
                levels.insert(z.pos.1);
            }else{assert!(a==z);}
        }
        assert_eq!(levels.len(),1);
        Ok(())
    }
}

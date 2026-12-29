//! Connect two pre-routed pressure components through an exposed tap.
//! Moving a buried mouth one tile can free a perpendicular branch. A
//! straight belt crossing may be opened and checked in the same transaction.
use super::*;

fn split(b:&mut Board, p:P, k:&str)->Option<()>{
    let index=b.tunnels.iter().position(|t|t.layer==3 && t.inside().any(|q|q==p)
        && b.get(t.a).is_some_and(|e|e.cargo.iter().any(|v|v==k)))?;
    let t=b.tunnels[index].clone();
    if p.distance(t.a)<2 || p.distance(t.b)<2 {return None;}
    let left=p.step(t.d,-1);
    let right=p.step(t.d,1);
    b.pipe(p,k).ok()?;
    for (tile,d) in [(left,t.d),(right,t.d^2)]{
        b.add(END,tile,d,json!({})).ok()?;
        b.tag(tile,k);
        b.pipes.entry(k.into()).or_default().push(tile);
    }
    b.tunnels[index].b=left;
    b.tunnels.push(Tunnel{a:right,..t});
    Some(())
}

fn expose(b: &mut Board, p: P, k: &str) -> Option<()> {
    let Some(e) = b.get(p) else{return split(b,p,k);};
    if matches!(e.name.as_str(),"pipe"|FLUID) {
        return Some(());
    }
    if e.name != END || e.attrs.get("control_behavior").is_some() {
        return None;
    }
    let q = p.step(e.d, -1);
    if b.occ.contains_key(&q) || b.reserved.contains(&q) || b.openings.contains_key(&q) {
        return None;
    }
    let d = e.d;
    let t = b
        .tunnels
        .iter_mut()
        .find(|t| t.layer == 3 && (t.a == p || t.b == p))?;
    if t.a.distance(t.b) < 3 {
        return None;
    }
    if t.a == p {
        t.a = q;
    } else {
        t.b = q;
    }
    let mouth = &mut b.entities[b.occ[&p]];
    mouth.name = "pipe".into();
    mouth.d = N;
    b.add(END, q, d, json!({})).ok()?;
    b.tag(q, k);
    b.pipes.entry(k.into()).or_default().push(q);
    b.terminals.entry(k.into()).or_default().push(p);
    Some(())
}

fn cross(b: &mut Board, p: P, d: u8) -> Option<()> {
    let Some(e) = b.get(p) else { return Some(()) };
    let axis = e.d;
    let tier = BeltTier::by_name(&e.name)?;
    if axis % 2 == d % 2 || e.name != tier.ground {
        return None;
    }
    let cargo = e.cargo.clone();
    for i in -2..=2 {
        let q = p.step(axis, i);
        let belt = b.get(q)?;
        if belt.name != tier.ground
            || belt.d != axis
            || belt.cargo != cargo
            || belt.attrs.get("control_behavior").is_some()
            || b.reserved.contains(&q)
        {
            return None;
        }
        for side in [d, d ^ 2] {
            if i.abs() <= 1
                && b.get(q.step(side, 1)).is_some_and(|n| {
                    n.d == side ^ 2
                        && n.attrs["type"] != "input"
                        && (n.name.ends_with("belt")
                            || n.name.ends_with("splitter")
                            || n.name == LOAD)
                })
            {
                return None;
            }
        }
    }
    let a = p.step(axis, -1);
    let z = p.step(axis, 1);
    b.remove_unwired(&Points::from([a, p, z]));
    b.underground(a, z, axis, tier.layer).ok()?;
    for t in [a, z] {
        b.entities[b.occ[&t]].cargo.clone_from(&cargo);
    }
    Some(())
}

#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
enum Piece {
    Pipe(P),
    Bore(P,P,u8),
}

impl Piece {
    fn place(self,b:&mut Board,k:&str)->Option<()> {
        match self {
            Self::Pipe(p) => b.pipe(p,k).ok()?,
            Self::Bore(p,q,d) => {
                cross(b,p,d)?;
                cross(b,q,d)?;
                b.underground(p,q,d,3).ok()?;
                for v in [p,q] {
                    b.tag(v,k);
                    b.pipes.entry(k.to_owned()).or_default().push(v);
                }
            }
        }
        Some(())
    }
}

struct Channel<'a> {
    b:&'a Board,
    protected:&'a Points,
    bores:[Points;2],
}

impl Channel<'_> {
    fn clear(&self,p:P)->bool {
        !self.protected.contains(&p) && !self.b.openings.contains_key(&p)
    }
    fn surface(&self,p:P)->bool {
        self.clear(p) && !self.b.occ.contains_key(&p)
    }
    fn landing(&self,p:P,d:u8)->Option<i32>{
        if !self.clear(p){return None;}
        let Some(e)=self.b.get(p)else{return Some(0);};
        if d%2==e.d%2 || !e.name.ends_with("transport-belt")
            || (-1..=1).any(|i|self.protected.contains(&p.step(e.d,i))){return None;}
        Some(4)
    }

    // A long leg may use two adjacent pairs. The inner mouths face each
    // other and need no exposed pipe between them.
    fn run(&self,a:P,z:P)->Option<(i32,Vec<Piece>)>{
        let n=a.distance(z);
        if n==0{return Some((0,vec![]));}
        let d=[N,E,S,W].into_iter().find(|&d|a.step(d,n)==z)?;
        let reach=crate::catalog::data().pipe_reach;
        let at=|i|a.step(d,i);
        if n<=3{
            return (1..n).all(|i|self.surface(at(i))).then(||
                (0,(1..n).map(|i|Piece::Pipe(at(i))).collect()));
        }
        if n>2*reach+3 || (1..n).any(|i|self.bores[d as usize%2].contains(&at(i))){return None;}
        let p=at(1);
        let q=at(n-1);
        let cost=self.landing(p,d)?+self.landing(q,d)?;
        if n-2<=reach{return Some((cost+1,vec![Piece::Bore(p,q,d)]));}
        let (extra,_,i)=((n-2-reach).max(3)..=(1+reach).min(n-4)).filter_map(|i|{
            Some((self.landing(at(i),d)?+self.landing(at(i+1),d)?,(2*i+1-n).abs(),i))
        }).min()?;
        Some((cost+extra+2,vec![Piece::Bore(p,at(i),d),Piece::Bore(at(i+1),q,d)]))
    }
    fn path(&self,a:P,elbow:P,z:P)->Option<(i32,Vec<Piece>)>{
        let mut fee=a.distance(z);
        let mut path=vec![];
        if elbow!=a && elbow!=z {
            if !self.surface(elbow){return None;}
            path.push(Piece::Pipe(elbow));
            fee+=4;
        }
        for (p,q) in [(a,elbow),(elbow,z)] {
            let (cost,pieces)=self.run(p,q)?;
            fee+=cost;
            path.extend(pieces);
        }
        Some((fee,path))
    }
}

fn join(b:&Board,k:&str,a:P,z:P,path:&[Piece],size:P)->Option<Board>{
    let mut next=b.clone();
    expose(&mut next,a,k)?;
    expose(&mut next,z,k)?;
    for &piece in path{piece.place(&mut next,k)?;}
    next.check_belt_pairs().ok()?;
    crate::fabric::check_fluids(&next,size).ok()?;
    Graph::read(&next).ok()?.flood(a,&[]).contains(&z).then_some(next)
}

fn branch(b:&Board,k:&str,protected:&Points,root:P,connected:&Points,size:P)->Option<Board>{
    let mut field=Channel{b,protected,bores:Default::default()};
    let mut sources=Points::new();
    let mut targets=Points::new();
    for &p in b.pipes.get(k)? {
        if protected.contains(&p) || (p==root && connected.len()>1){continue;}
        let e=b.get(p)?;
        if e.name==END && !field.surface(p.step(e.d,-1)){continue;}
        if connected.contains(&p){sources.insert(p);}else{targets.insert(p);}
    }
    for t in b.tunnels.iter().filter(|t|t.layer==3) {
        let axis=t.d as usize%2;
        field.bores[axis].extend([t.a,t.b]);
        field.bores[axis].extend(t.inside());
        if !b.get(t.a)?.cargo.iter().any(|v|v==k){continue;}
        let taps=if connected.contains(&t.a){&mut sources}else{&mut targets};
        for p in t.inside(){
            if (-1..=1).all(|i|field.surface(p.step(t.d,i))) {taps.insert(p);}
        }
    }
    let mut offers=BTreeSet::new();
    for &a in &sources{
        for &z in &targets{
            if a==root && (a.1!=z.1 || z.0<=a.0){continue;}
            for elbow in [P(a.0,z.1),P(z.0,a.1)]{
                if let Some((cost,path))=field.path(a,elbow,z){
                    offers.insert((cost,a,z,path));
                }
            }
        }
    }
    offers.into_iter().find_map(|(_,a,z,path)|join(b,k,a,z,&path,size))
}

pub(crate) fn dock(b: &mut Board, k: &str, size: P) -> Option<usize> {
    let root = b.ports.iter().find(|(_, key, out)| k == key && !*out)?.0;
    let mut count = 0;
    let mut protected = b.reserved.clone();
    protected.extend(b.heat_clearance.iter().copied());
    for [i, _, j, _] in &b.wires {
        protected.extend([b.entities[*i - 1].pos, b.entities[*j - 1].pos]);
    }
    for e in &b.entities {
        if let Some(arm) = e.stroke() {
            protected.extend([arm.pickup.tile, arm.drop.tile]);
        }
    }
    let mut remaining=b.pipes.get(k)?.len();
    while remaining>0 {
        remaining-=1;
        let g = Graph::read(b).ok()?;
        let connected = g.flood(root, &[]);
        if b.pipes.get(k)?.iter().all(|p|connected.contains(p)){break;}
        let Some(next)=branch(b,k,&protected,root,&connected,size) else{break;};
        *b = next;
        count += 1;
    }
    Some(count)
}

#[cfg(test)]
mod tests{
    use super::*;

    #[test]
    fn a_tap_in_a_buried_span_keeps_both_original_ends()->Answer<()>{
        let mut b=Board::default();
        let key="water";
        let a=P(1,2);
        let z=P(11,2);
        b.port(P(0,2),key,false)?;
        b.underground(a,z,E,3)?;
        for p in [a,z]{
            b.tag(p,key);
            b.pipes.get_mut(key).unwrap().push(p);
        }
        b.pipe(P(12,2),key)?;
        let sink=P(6,10);
        b.pipe(sink,key)?;
        let size=P(14,11);
        assert_eq!(dock(&mut b,key,size),Some(1));
        let g=Graph::read(&b)?;
        let points=g.flood(P(0,2),&[]);
        assert!(points.contains(&sink) && points.contains(&P(12,2)));
        assert!(g.edges.values().any(|v|v.len()==3));
        assert_eq!(dock(&mut b,key,size),Some(0));
        Ok(())
    }

    #[test]
    fn horizontal_and_vertical_bores_have_independent_reservations()->Answer<()>{
        let mut b=Board::default();
        b.underground(P(3,1),P(3,6),S,3)?;
        for p in [P(3,1),P(3,6)]{
            b.tag(p,"water");
            b.pipes.entry("water".into()).or_default().push(p);
        }
        b.port(P(0,4),"crude-oil",false)?;
        b.pipe(P(9,4),"crude-oil")?;
        assert_eq!(dock(&mut b,"crude-oil",P(10,8)),Some(1));
        assert_eq!(b.tunnels.len(),2);
        crate::fabric::check_fluids(&b,P(10,8))?;
        let g=Graph::read(&b)?;
        assert!(!g.flood(P(0,4),&[]).contains(&P(3,6)));
        Ok(())
    }

    #[test]
    fn a_pickup_cannot_be_replaced_by_a_buried_mouth()->Answer<()>{
        let mut b=Board::default();
        for y in 1..=7{b.belt(P(1,y),S)?;}
        b.add(BULK,P(2,4),W,json!({}))?;
        b.port(P(0,4),"water",false)?;
        b.pipe(P(9,4),"water")?;
        let original=b.clone();
        assert_eq!(dock(&mut b,"water",P(10,9)),Some(0));
        assert!(original==b);
        Ok(())
    }
}

//! A mirror is an even sequence of parallel pivots reflected across a
//! tile boundary. Each pivot belongs to at most one selected mirror.
use crate::board::{Board,P};
use std::collections::BTreeMap;
use std::ops::Range;

#[derive(Default,Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub(crate) struct Merit{
    pub covered:usize,
    pub squares:usize,
}

impl Merit {
    pub fn add(self, length:usize)->Self{
        Self{covered:self.covered+length,squares:self.squares+length*length}
    }
}

/// Prefix dynamic programming. A match ending at r combines only with
/// matches ending at or before its left boundary.
pub(crate) fn intervals<T:Eq>(names:&[T])->(Merit,Vec<Range<usize>>){
    let n=names.len();
    let mut best=vec![(Merit::default(),0);n+1];
    for middle in 1..=n{
        if best[middle-1].0>best[middle].0 {best[middle]=(best[middle-1].0,0);}
        for span in 1..=middle.min(n-middle){
            let (left,right)=(middle-span,middle+span);
            if names[left]!=names[right-1]{break;}
            let merit=best[left].0.add(2*span);
            if merit>best[right].0{best[right]=(merit,2*span);}
        }
    }
    let mut spans=Vec::new();
    let mut i=n;
    while i!=0{
        let length=best[i].1;
        if length!=0{spans.push(i-length..i);}
        i-=length.max(1);
    }
    spans.reverse();
    (best[n].0,spans)
}

pub(crate) fn lines(b:&Board)->BTreeMap<(u8,i32),Vec<usize>>{
    let mut lines=BTreeMap::<_,Vec<usize>>::new();
    for (id,e) in b.entities.iter().enumerate().filter(|(_,e)|e.name.ends_with("inserter")){
        let axis=e.d%2;
        let P(x,y)=e.pos;
        lines.entry((axis,if axis==0{y}else{x})).or_default().push(id);
    }
    for row in lines.values_mut(){row.sort_unstable_by_key(|&i|b.entities[i].pos);}
    lines
}

#[derive(Default)]
pub(crate) struct Mirrors {
    pub count:usize,
    pub adjacent:usize,
    pub covered:usize,
    pub groups:Vec<Vec<usize>>,
}

pub(crate) fn measure(b:&Board)->Mirrors{
    let mut m=Mirrors::default();
    for ids in lines(b).values(){
        m.count+=ids.len();
        for line in ids.chunk_by(|&a,&z|b.entities[a].pos.distance(b.entities[z].pos)==1) {
            if line.len()<2{continue;}
            m.adjacent+=line.len();
            let names=line.iter().map(|&i|(&b.entities[i].name,b.entities[i].d)).collect::<Vec<_>>();
            let (merit,spans)=intervals(&names);
            m.covered+=merit.covered;
            for span in spans {
                let marks=&names[span.clone()];
                let unit=(2..=marks.len()).step_by(2).find(|&n|
                    marks.len().is_multiple_of(n) && marks.chunks_exact(n).all(|v|v==&marks[..n])
                ).unwrap();
                m.groups.extend(line[span].chunks_exact(unit).map(|v|v.to_vec()));
            }
        }
    }
    m
}

#[cfg(test)]
mod tests{
    use super::*;

    fn exhaustive(word:&[u8])->Merit{
        if word.len()<2{return Merit::default();}
        let mut result=exhaustive(&word[1..]);
        for end in (2..=word.len()).step_by(2){
            if word[..end].iter().eq(word[..end].iter().rev()){
                result=result.max(exhaustive(&word[end..]).add(end));
            }
        }
        result
    }

    #[test]
    fn mirror_coverage_matches_every_short_two_type_row(){
        for n in 0..=10{
            for mask in 0..1<<n{
                let word=(0..n).map(|i|((mask>>i)&1)as u8).collect::<Vec<_>>();
                let (actual,groups)=intervals(&word);
                assert_eq!(actual,exhaustive(&word));
                assert!(groups.windows(2).all(|v|v[0].end<=v[1].start));
                assert_eq!(groups.iter().map(Range::len).sum::<usize>(),actual.covered);
            }
        }
    }
}

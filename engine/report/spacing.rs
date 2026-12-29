//! The open space between equipment is independent of belt burial and
//! power coverage. A repeated pitch can span parallel rows or a single row.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn pattern(b:&Board) -> (usize,BTreeSet<usize>) {
    let mut families=BTreeMap::new();
    for (i,e) in b.entities.iter().enumerate() {
        if e.external() || e.name!=BEACON && !data().machines.contains_key(&e.name) {
            continue;
        }
        families.entry((&e.name,&e.recipe,e.size)).or_insert_with(Vec::new).push((e.pos,i));
    }
    let mut off=BTreeSet::new();
    let mut eligible=0;
    for sites in families.values().filter(|g|g.len()>1){
        eligible+=sites.len();
        let mut matched=BTreeSet::new();
        for vertical in [false,true] {
            let mut ordered=sites.iter().map(|&(P(x,y),i)| if vertical {(x,y,i)}else{(y,x,i)})
                .collect::<Vec<_>>();
            ordered.sort_unstable();
            let mut pitches=BTreeMap::new();
            for pair in ordered.windows(2) {
                let [(a,x,i),(z,u,j)]=[pair[0],pair[1]];
                if a==z {
                    pitches.entry(u-x).or_insert_with(Vec::new).push((i,j));
                }
            }
            for links in pitches.values() {
                if links.len()>1 || sites.len()==2 {
                    for &(i,j) in links {
                        matched.extend([i,j]);
                    }
                }
            }
        }
        off.extend(sites.iter().filter_map(|&(_,i)|(!matched.contains(&i)).then_some(i)));
    }
    (eligible,off)
}

fn largest(rows:&[[i32;3]],lo:P,hi:P) -> (P,P) {
    if rows.is_empty() {return (lo,P::default());}
    let mut spans=rows.iter().peekable();
    rectangle(lo,hi,|P(x,y)| {
        while spans.peek().is_some_and(|&&[r,_,z]|r<y || r==y && z<=x) {
            spans.next();
        }
        spans.peek().is_some_and(|&&[r,a,z]|y==r && x>=a && x<z)
    })
}

pub(super) fn measure(b:&Board,lo:P,hi:P,m:&mut Value) {
    let rows=hull::open_rows(b,lo,hi,&[]);
    let gaps=rows.iter().map(|&[_,a,z]|i64::from(z-a)).sum::<i64>();
    let rectangle=i64::from(largest(&rows,lo,hi).1.area());
    let (eligible,off)=pattern(b);
    let irregular=off.iter().map(|&i|i64::from(b.entities[i].size.area())).sum::<i64>();
    m["equipment_gaps"]=json!(gaps);
    m["largest_equipment_gap"]=json!(rectangle);
    m["repeatable_sites"]=json!(eligible);
    m["patterned_sites"]=json!(eligible-off.len());
    m["irregular_tiles"]=json!(irregular);
    // A continuous gap incurs its area in addition to the cost of dispersed
    // gaps. All contributions use tiles, including the unfolded routes.
    if let Some(compact)=m["compact"].as_i64(){
        m["cohesion_cost"]=json!(compact + gaps + rectangle + irregular);
    }
}

pub(super) fn annotate(b:&Board,lo:P,hi:P,layout:&mut Value) {
    let mut rows=hull::open_rows(b,lo,hi,&[]);
    let (corner,size)=largest(&rows,lo,hi);
    for row in &mut rows {
        row[0]-=lo.1;
        row[1]-=lo.0;
        row[2]-=lo.0;
    }
    layout["spacing"]=json!({"gaps":rows,
        "largest":[corner.0-lo.0,corner.1-lo.1,size.0,size.1],
        "irregular":pattern(b).1});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_bands_share_pitch_without_requiring_a_grid() {
        let mut b=Board::default();
        for p in [P(-4,1),P(0,1),P(2,5),P(6,5),P(10,10)] {
            b.beacon(p).unwrap();
        }
        assert_eq!(pattern(&b),(5,BTreeSet::from([4])));
        b.rotate_cw();
        assert_eq!(pattern(&b),(5,BTreeSet::from([4])));
    }

    #[test]
    fn clearance_is_unchanged_by_conveyors_and_relays() {
        let mut b=Board::default();
        for p in [P(2,2),P(11,2)]{b.beacon(p).unwrap();}
        let before=hull::open_rows(&b,P(1,1),P(13,4),&[]);
        assert_eq!(largest(&before,P(1,1),P(13,4)),(P(5,1),P(4,3)));
        b.add(POLE,P(6,2),N,json!({})).unwrap();
        for x in 4..10 {b.belt(P(x,3),E).unwrap();}
        assert_eq!(hull::open_rows(&b,P(1,1),P(13,4),&[]),before);
    }
}

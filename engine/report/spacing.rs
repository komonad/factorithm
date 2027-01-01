//! The open space between equipment is independent of belt burial and
//! power coverage. A repeated pitch can span parallel rows or a single row.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn pattern(b:&Board) -> (usize,BTreeSet<usize>) {
    let mut families=BTreeMap::new();
    for (i,e) in b.entities.iter().enumerate() {
        if e.external() || e.name!=BEACON && !e.production_site() {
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

/// Adjacent consumers of the same kind leave a break when the interval
/// is narrower than another consumer and contains no work site. Moving
/// a line from the surface into a tunnel leaves the interval unchanged.
fn receiver_gaps(b:&Board)->usize {
    let mut lines=BTreeMap::new();
    let devices=&crate::plan::nodes::data().devices;
    for e in &b.entities {
        if !devices.get(&e.name).is_some_and(|m|matches!(m.kind.as_str(),"rocket-silo"|"lab")){continue}
        for vertical in [false,true] {
            let P(x,y)=if vertical{P(e.pos.1,e.pos.0)}else{e.pos};
            let size=if vertical{P(e.size.1,e.size.0)}else{e.size};
            lines.entry((&e.name,vertical,size,y)).or_insert_with(Vec::new).push(x);
        }
    }
    let mut cells=BTreeSet::new();
    for ((_,vertical,P(w,h),axis),mut xs) in lines {
        xs.sort_unstable();
        for limits in xs.windows(2) {
            let gap=limits[1]-limits[0]-w;
            if !(1..w).contains(&gap){continue}
            let start=P(limits[0]+(w+1)/2,axis-h/2);
            let span=||rect(start,start+P(gap,h)).map(|P(x,y)|if vertical{P(y,x)}else{P(x,y)});
            if span().any(|p|b.get(p).is_some_and(|e|e.production_site() || e.name==BEACON)){continue}
            cells.extend(span());
        }
    }
    cells.len()
}

pub(super) fn measure(b:&Board,lo:P,hi:P,m:&mut Value) {
    m["receiver_gap_tiles"]=json!(receiver_gaps(b));
    let (gap,run,sides)=edge::measure(b,lo,hi);
    m["route_gap_tiles"]=json!(gap);
    m["longest_route_gap"]=json!(run);
    m["route_gap_by_side"]=json!(sides);
    let rows=hull::open_rows(b,lo,hi,&[]);
    let (gaps,depth,side)=hull::gap_profile(&rows,lo,hi);
    m["equipment_gap_depth"]=json!(depth);
    m["largest_clear_square"]=json!(side);
    // In the ranking pass, filling a void with unconnected infrastructure
    // must not count as moving the two production sites closer together.
    let (sites, placements) = hull::site_rows(b, lo, hi);
    m["production_clearance_3"] = json!(placements);
    let (tiles,nested,_)=hull::gap_profile(&sites,lo,hi);
    m["site_gap_tiles"]=json!(tiles);
    m["site_gap_depth"]=json!(nested);
    m["largest_site_gap"]=json!(largest(&sites,lo,hi).1.area());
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
        let disorder = ["edge_recess_tiles", "detached_site_tiles", "row_mismatch_tiles",
            "beacon_disorder_area", "receiver_gap_tiles"].into_iter()
            .map(|key| m[key].as_i64().unwrap_or(0)).sum::<i64>();
        m["cohesion_cost"]=json!(compact + gaps + depth + rectangle + irregular + disorder);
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
    let body = b.body_bounds().unwrap_or((lo, hi));
    let recess = crate::report::proximity::edge_rows(b, body.0, body.1);
    layout["spacing"]=json!({"gaps":rows, "edge_recess":recess, "edge_origin":[body.0.0-lo.0,body.0.1-lo.1],
        "largest":[corner.0-lo.0,corner.1-lo.1,size.0,size.1],
        "irregular":pattern(b).1});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_seam_survives_a_tunnel_but_excludes_usable_work_sites() {
        let mut b=Board::default();
        for p in [P(0,0), P(12,0)] {
            b.add("rocket-silo",p,N,json!({})).unwrap();
        }
        b.underground(P(6,-5),P(6,5),S,3).unwrap();
        assert_eq!(receiver_gaps(&b),27);
        b.rotate_cw();
        assert_eq!(receiver_gaps(&b),27);
        let p=b.entities[0].pos;
        let q=b.entities[1].pos;
        b.beacon(P(p.0,(p.1+q.1)/2)).unwrap();
        assert_eq!(receiver_gaps(&b),0);
    }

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

//! The lattice hull contains p iff each closed quadrant at p contains
//! a body tile. The two sides of every row are prefix/suffix extrema.
use crate::board::{Board, P, POWER};

pub(crate) type Span = (i32, i32);
const EMPTY: Span = (i32::MAX, i32::MIN);

pub(crate) fn sweep(rows: &mut [Span]) {
    let mut above = Vec::with_capacity(rows.len());
    let mut limits = EMPTY;
    for &(lo, hi) in rows.iter() {
        limits = (limits.0.min(lo), limits.1.max(hi));
        above.push(limits);
    }
    limits = EMPTY;
    for (row, (left, right)) in rows.iter_mut().zip(above).rev() {
        limits = (limits.0.min(row.0), limits.1.max(row.1));
        *row = (left.max(limits.0), right.min(limits.1));
    }
}

/// Half-open tile intervals. A straight underground run is already in the
/// hull of its two ends, even when several layers occupy the same tile.
pub(crate) fn spans(b: &Board, lo: P, hi: P) -> Vec<Span> {
    let mut rows = vec![EMPTY; hi.1.saturating_sub(lo.1).max(0) as usize];
    for e in &b.entities {
        if e.external() || e.name == POWER {
            continue;
        }
        let y = (e.pos.1 - e.size.1 / 2 - lo.1) as usize;
        let x = e.pos.0 - e.size.0 / 2;
        for r in &mut rows[y..y + e.size.1 as usize] {
            r.0 = r.0.min(x);
            r.1 = r.1.max(x + e.size.0);
        }
    }
    sweep(&mut rows);
    rows
}

pub(crate) fn area(b: &Board, lo: P, hi: P) -> i64 {
    spans(b, lo, hi)
        .into_iter()
        .map(|(a, z)| (i64::from(z)-i64::from(a)).max(0))
        .sum()
}

/// A route probe has occupied tiles before it has a list of entities.
pub(crate) fn projected(b:&Board,size:P,paths:&std::collections::BTreeSet<P>,pads:&[P])->i64 {
    let mut rows=vec![EMPTY;size.1 as usize];
    let occupied=b.entities.iter().filter(|e|!e.external() && e.name!=POWER)
        .flat_map(|e| e.tiles());
    for p in occupied.chain(paths.iter().copied()).chain(pads.iter().flat_map(|&p|crate::board::square(p,3))) {
        if p.inside(size) && p.0>0 && p.0<size.0-1 {
            let r=&mut rows[p.1 as usize];
            r.0=r.0.min(p.0);
            r.1=r.1.max(p.0+1);
        }
    }
    sweep(&mut rows);
    rows.into_iter().map(|(a,z)|(i64::from(z)-i64::from(a)).max(0)).sum()
}

pub(crate) fn preview(b: &Board, lo: P, hi: P) -> Vec<[i32; 3]> {
    spans(b, lo, hi)
        .into_iter()
        .enumerate()
        .filter_map(|(i, (a, z))| (a < z).then_some([i as i32, a - lo.0, z - lo.0]))
        .collect()
}

/// Count interior tiles outside the one-tile working perimeter of any
/// machine, arm, beacon or buffer. A belt through an open area does not
/// change the separation between pieces of equipment.
pub(crate) fn equipment_gaps(b: &Board, lo: P, hi: P, planned: &[P]) -> i64 {
    open_rows(b,lo,hi,planned).iter().map(|&[_,a,z]|i64::from(z-a)).sum()
}

/// The same half-open spans drive the placement estimate and the final report.
pub(crate) fn open_rows(b:&Board,lo:P,hi:P,planned:&[P])->Vec<[i32;3]> {
    let h = (hi.1 - lo.1).max(0);
    let mut body = vec![EMPTY; h as usize];
    let mut bands = vec![Vec::new(); h as usize];
    let db = crate::catalog::data();
    let occupied = b.entities.iter().filter(|e| {
        !e.external() && (e.name == crate::board::BEACON
            || db.machines.contains_key(&e.name)
            || e.name.ends_with("inserter")
            || e.name.ends_with("-chest")
            || e.name == "storage-tank")
    }).map(|e| (e.pos, e.size));
    for (center, size) in occupied.chain(planned.iter().map(|&p| (p, P(3, 3)))) {
        let x = center.0 - size.0 / 2;
        let y = center.1 - size.1 / 2 - lo.1;
        for row in (y - 1).max(0)..(y + size.1 + 1).min(h) {
            let i = row as usize;
            if row >= y && row < y + size.1 {
                body[i].0 = body[i].0.min(x.max(lo.0));
                body[i].1 = body[i].1.max((x + size.0).min(hi.0));
            }
            bands[i].push((x - 1, x + size.0 + 1));
        }
    }
    sweep(&mut body);
    let mut gaps = Vec::new();
    for (y, ((mut x, end), line)) in body.into_iter().zip(&mut bands).enumerate() {
        if x >= end { continue; }
        let y = y as i32 + lo.1;
        line.sort_unstable();
        for &(a, z) in line.iter() {
            if x >= end { break; }
            if a > x { gaps.push([y, x, a.min(end)]); }
            x = x.max(z);
        }
        if end > x { gaps.push([y, x, end]); }
    }
    gaps
}

/// Marginal area for inserting one surface tile at each grid position.
/// Below the new tile only the prefix extrema can change, above it only
/// the suffix. Two running sums per column price the entire grid in O(wh).
pub(crate) fn marginal(b:&Board,size:P)->Vec<i32> {
    let (w,h)=(size.0 as usize,size.1 as usize);
    let mut rows=vec![(size.0,0);h];
    for e in &b.entities {
        if e.external() || e.name==POWER {continue}
        for p in e.tiles().filter(|p|p.inside(size)) {
            let r=&mut rows[p.1 as usize];
            r.0=r.0.min(p.0);
            r.1=r.1.max(p.0+1);
        }
    }
    let merge=|(l,r):Span,(a,z):Span|(l.min(a),r.max(z));
    let width=|(l,r):Span,(a,z):Span|(r.min(z)-l.max(a)).max(0);
    let mut prefix=rows.clone();
    let mut suffix=rows;
    for i in 1..h {
        prefix[i]=merge(prefix[i-1],prefix[i]);
        suffix[h-1-i]=merge(suffix[h-1-i],suffix[h-i]);
    }
    let mut costs=vec![0;w*h];
    let mut sum=vec![0;w];
    for y in 0..h {
        let (a,z)=(prefix[y],suffix[y]);
        let before=width(a,z);
        for (x,total) in sum.iter_mut().enumerate() {
            let tile=(x as i32,x as i32+1);
            let next=merge(z,tile);
            costs[y*w+x]=*total+width(merge(a,tile),next)-before;
            *total+=width(a,next)-before;
        }
    }
    sum.fill(0);
    for y in (0..h).rev() {
        let (a,z)=(prefix[y],suffix[y]);
        let before=width(a,z);
        for (x,total) in sum.iter_mut().enumerate() {
            let tile=(x as i32,x as i32+1);
            costs[y*w+x]+=*total;
            *total+=width(merge(a,tile),z)-before;
        }
    }
    costs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, S};

    #[test]
    fn routing_cannot_hide_a_gap_between_equipment_faces() {
        let mut b = Board::default();
        for x in [2, 9] {
            b.beacon(P(x, 3)).unwrap();
        }
        let gaps = |b: &Board| equipment_gaps(b, P(0, 0), P(12, 7), &[]);
        assert_eq!(gaps(&b), 6);
        for x in 4..=7 {
            b.belt(P(x, 3), E).unwrap();
        }
        assert_eq!(gaps(&b), 6);
        assert_eq!(equipment_gaps(&b, P(0, 0), P(12, 7), &[P(5, 3)]), 0);
    }

    #[test]
    fn scanned_spans_match_all_four_quadrants_on_every_small_grid() {
        for mask in 1..1u32 << 12 {
            let tiles = (0..12)
                .filter(|n| mask & (1 << n) != 0)
                .map(|n| P(n % 4, n / 4))
                .collect::<Vec<_>>();
            let mut spans = [EMPTY; 3];
            for &P(x, y) in &tiles {
                let r = &mut spans[y as usize];
                r.0 = r.0.min(x);
                r.1 = r.1.max(x + 1);
            }
            sweep(&mut spans);
            for (y, &(a, z)) in spans.iter().enumerate() {
                for x in 0..4 {
                    let inside = [-1, 1].into_iter().all(|dx| {
                        [-1, 1].into_iter().all(|dy| {
                            tiles
                                .iter()
                                .any(|p| dx * (p.0 - x) >= 0 && dy * (p.1 - y as i32) >= 0)
                        })
                    });
                    assert_eq!((a..z).contains(&x), inside, "{mask} {x} {y}");
                }
            }
        }
    }

    #[test]
    fn marginal_prices_equal_recomputing_every_single_tile_insertion() {
        let size=P(3,3);
        for mask in 0..512 {
            let mut board=Board::default();
            for p in crate::board::rect(P::default(),size) {
                if mask&(1<<p.index(3))!=0 {board.belt(p,E).unwrap();}
            }
            let prices=marginal(&board,size);
            let count=|b:&Board|spans(b,P(0,0),size).iter()
                .map(|&(a,z)|(i64::from(z)-i64::from(a)).max(0)).sum::<i64>();
            let initial=count(&board);
            for p in crate::board::rect(P::default(),size) {
                let mut full=board.clone();
                if full.get(p).is_none() {full.belt(p,S).unwrap();}
                assert_eq!(i64::from(prices[p.index(3)]),count(&full)-initial,"{mask} {p:?}");
            }
        }
    }

    #[test]
    fn transport_changes_the_hull_and_never_the_other_footprint() {
        let mut b = Board::default();
        b.add("assembling-machine-2", P(0, 0), E, serde_json::json!({}))
            .unwrap();
        for x in 2..=6 {
            b.belt(P(x, 1), E).unwrap();
        }
        let first = crate::report::metrics(&b);
        assert_eq!(first["area"], 24);
        assert_eq!(first["manhattan_hull"], 14);
        for y in -1..=0 {
            b.belt(P(6, y), S).unwrap();
        }
        let full = crate::report::metrics(&b);
        assert_eq!(full["manhattan_hull"], 24);
        assert_eq!(first["non_routing_tiles"], 9);
        assert_eq!(
            first["non_routing_occupancy"],
            full["non_routing_occupancy"]
        );
        b.rotate_cw();
        assert_eq!(crate::report::metrics(&b)["manhattan_hull"], 24);
    }
}

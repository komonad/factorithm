//! Cover a rectangle with connected construction areas. The set of ports
//! covering a tile changes only at a projected construction boundary.

use super::{clearance::Clearance, construction_sites, free, within};
use crate::board::*;
use crate::plan::{Answer, Job};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

pub(crate) const BUILD: i32 = 55;
pub(crate) const LOGISTICS: i32 = 25;

pub(crate) fn radius(job: &Job) -> i32 {
    if job.constraints.get("max_logistics_missing").and_then(|v|v.as_f64()) == Some(0.) {
        LOGISTICS
    } else {
        BUILD
    }
}

mod consolidate;
pub(crate) const LINK: i32 = 50;
const SIDE: i32 = 4;

fn slices(n: i32, coords: &[i32], radius: i32) -> Vec<Vec<u64>> {
    let mut cuts = BTreeSet::from([0]);
    for &x in coords {
        for q in [x - radius, x + radius] {
            if (0..n).contains(&q) {
                cuts.insert(q);
            }
        }
    }
    let mut masks = BTreeSet::new();
    for x in cuts {
        let mut m = vec![0; coords.len().div_ceil(64)];
        for (i, &q) in coords.iter().enumerate() {
            if q - radius <= x && x < q + radius {
                m[i / 64] |= 1u64 << (i % 64);
            }
        }
        masks.insert(m);
    }
    masks.into_iter().collect()
}

struct Pads {
    size: P,
    radius: i32,
    points: Vec<P>,
    costs: Vec<i32>,
    hits: Vec<Vec<usize>>,
    neighbors: Vec<Vec<usize>>,
    demands: Vec<Vec<usize>>,
}

impl Pads {
    fn new(size: P, points: Vec<P>, costs: Vec<i32>, radius: i32) -> Option<Self> {
        let (x, y): (Vec<_>, Vec<_>) = points.iter().map(|p| (p.0, p.1)).unzip();
        let xs = slices(size.0, &x, radius);
        let ys = slices(size.1, &y, radius);
        let mut masks = BTreeSet::new();
        for x in xs {
            for y in &ys {
                let m = x.iter().zip(y).map(|(a, b)| a & b).collect::<Vec<u64>>();
                let n = m.iter().map(|v| v.count_ones()).sum::<u32>();
                if n == 0 {
                    return None;
                }
                masks.insert((n, m));
            }
        }
        let mut minimal = Vec::<Vec<u64>>::new();
        let mut demands = Vec::new();
        let mut hits = vec![Vec::new(); points.len()];
        for (_, mask) in masks {
            if minimal
                .iter()
                .any(|m| m.iter().zip(&mask).all(|(a, b)| a & b == *a))
            {
                continue;
            }
            let mut choices = Vec::new();
            for (i, h) in hits.iter_mut().enumerate() {
                if mask[i / 64] & (1u64 << (i % 64)) != 0 {
                    h.push(demands.len());
                    choices.push(i);
                }
            }
            demands.push(choices);
            minimal.push(mask);
        }
        let mut neighbors = vec![Vec::new(); points.len()];
        for (i, &p) in points.iter().enumerate() {
            for (j, &q) in points[..i].iter().enumerate() {
                if within(p, q, LINK) && !within(p, q, SIDE - 1) {
                    neighbors[i].push(j);
                    neighbors[j].push(i);
                }
            }
        }
        Some(Self {
            size,
            radius,
            points,
            costs,
            hits,
            neighbors,
            demands,
        })
    }

    fn valid(&self, selected: &[usize]) -> bool {
        if selected.is_empty()
            || self
                .demands
                .iter()
                .any(|d| !selected.iter().any(|i| d.binary_search(i).is_ok()))
        {
            return false;
        }
        let mut stack = vec![selected[0]];
        let mut pending = selected[1..].to_vec();
        while let Some(id) = stack.pop() {
            pending.retain(|&i| {
                if within(self.points[id], self.points[i], LINK) {
                    stack.push(i);
                    false
                } else {
                    true
                }
            });
        }
        pending.is_empty()
    }

    fn grow(&self, start: usize) -> Option<Vec<usize>> {
        let mut selected = vec![start];
        let n = self.points.len();
        while selected.len() <= 100 {
            let mut needed = vec![true; self.demands.len()];
            let mut usable = vec![true; n];
            let mut prev = vec![None; n];
            let mut dist = vec![i32::MAX; n];
            let mut queue = BinaryHeap::new();
            for &i in &selected {
                for &k in &self.hits[i] {
                    needed[k] = false;
                }
                for (j, &q) in self.points.iter().enumerate() {
                    if within(self.points[i], q, SIDE - 1) {
                        usable[j] = false
                    }
                }
                queue.push(Reverse((0, i)));
                dist[i] = 0;
            }
            if needed.iter().all(|x| !*x) {
                selected.sort_unstable_by_key(|&i| self.costs[i]);
                for k in (0..selected.len()).rev() {
                    let p = selected.remove(k);
                    if !self.valid(&selected) {
                        selected.insert(k, p);
                    }
                }
                return Some(selected);
            }
            let weakest = self
                .demands
                .iter()
                .enumerate()
                .filter(|(i, _)| needed[*i])
                .min_by_key(|(_, d)| d.iter().filter(|&&i| usable[i]).count())?
                .0;
            let mut best = None;
            while let Some(Reverse((d, i))) = queue.pop() {
                if d > dist[i] {
                    continue;
                }
                if self.hits[i].contains(&weakest) {
                    let gain = self.hits[i].iter().filter(|&&k| needed[k]).count() as i32;
                    let score = (d * 100 / (5 + gain), d, i);
                    best = Some(best.map_or(score, |s: (i32, i32, usize)| s.min(score)));
                }
                for &j in &self.neighbors[i] {
                    let cost = d + self.costs[j];
                    if !usable[j] || cost >= dist[j] {
                        continue;
                    }
                    prev[j] = Some(i);
                    dist[j] = cost;
                    queue.push(Reverse((cost, j)));
                }
            }
            let mut current = best?.2;
            while let Some(prev) = prev[current] {
                if selected
                    .iter()
                    .any(|&i| within(self.points[i], self.points[current], SIDE - 1))
                {
                    return None;
                }
                selected.push(current);
                current = prev;
            }
        }
        None
    }

    fn solve(&self) -> Option<Vec<P>> {
        // A single pad with full reach can be lost when nearby start sites
        // are grouped. Among equal-cost pads, maximize edge clearance.
        if self.size.0.max(self.size.1)<=2*self.radius {
            let best=self.points.iter().enumerate()
                .filter(|(i,_)|self.hits[*i].len()==self.demands.len())
                .min_by_key(|&(i,p)|{
                    let dx=(2*p.0-self.size.0).abs();
                    let dy=(2*p.1-self.size.1).abs();
                    (self.costs[i],(self.size.0+dx).max(self.size.1+dy),dx+dy)
                });
            if let Some((i,&p))=best {
                if self.costs[i]<=2*self.costs.iter().min()? {return Some(vec![p]);}
            }
        }
        let mut starts = self.demands.first()?.clone();
        starts.sort_unstable_by_key(|&i| {
            (
                self.costs[i],
                Reverse(self.hits[i].len()),
                Reverse(self.neighbors[i].len()),
            )
        });
        let mut chosen = Vec::new();
        for i in starts {
            if chosen
                .iter()
                .any(|&k| within(self.points[i], self.points[k], 4))
            {
                continue;
            }
            chosen.push(i);
            if chosen.len() == 16 {
                break;
            }
        }
        let result = chosen
            .into_iter()
            .filter_map(|i| self.grow(i))
            .min_by_key(|v| v.iter().map(|&i| self.costs[i]).sum::<i32>())?;
        Some(result.into_iter().map(|i| self.points[i]).collect())
    }
}

/// Test fixtures and buried adapters can extend a factory beyond its
/// production envelope. Refit the pads against the completed boundary.
pub(crate) fn refit(b:&mut Board, size:P, job:&Job, surface:&str) -> Answer<()> {
    if !job.connected() {
        return Ok(());
    }
    let pads=b.entities.iter().filter(|e|e.name=="roboport").map(|e|e.pos).collect::<Vec<_>>();
    let r=radius(job);
    if network_count(pads.clone())==1 && rect(P::default(),size).all(|p|pads.iter().any(|&at| {
        let P(x,y)=p-at;
        (-r..r).contains(&x) && (-r..r).contains(&y)
    })){
        return Ok(());
    }
    let mut next=super::without_service_grid(b).ok_or("供电设施带有控制线路")?;
    if next.wires.iter().any(|&[i,_,j,_]|next.entities[i-1].name=="roboport" || next.entities[j-1].name=="roboport") {
        return Err("机器人平台带有控制线路".into());
    }
    next.remove_unwired(&pads.into_iter().collect());
    crate::progress::stage("按最终外框校核机器人平台");
    super::construction(&mut next,size,job)?;
    super::thermal::reroute(&mut next,size)?;
    super::install(&mut next,size,job,surface)?;
    next.finish_spans()?;
    *b=next;
    Ok(())
}

pub(crate) fn network_count(mut ports:Vec<P>) -> usize {
    let mut count=0;
    while let Some(p) = ports.pop() {
        count+=1;
        let mut stack=vec![p];
        while let Some(p) = stack.pop() {
            ports.retain(|&q| {
                let linked=within(p,q,LINK);
                if linked {stack.push(q);}
                !linked
            });
        }
    }
    count
}

pub(crate) fn required(b: &Board, job: &Job) -> bool {
    job.connected() && !b.entities.iter().any(|e| e.name == "roboport")
}

pub(crate) fn place(
    b: &mut Board,
    size: P,
    anchors: &BTreeSet<P>,
    critical: &BTreeSet<P>,
    avoid: &BTreeSet<P>,
    movable: bool,
    radius: i32,
) -> Answer<Vec<P>> {
    let footprints = anchors
        .iter()
        .flat_map(|&p| square(p, 3).map(move |q| (q, p)))
        .collect::<BTreeMap<_, _>>();
    let mut candidates = Vec::new();
    let mut costs = Vec::new();
    let mut blocked = BTreeSet::new();
    let mut clearance = None;
    let require_heat = !b.heat_clearance.is_empty();
    for pass in 0..2 {
        if pass == 1 {
            if !movable || b.entities.iter().any(|e| e.name == TOWER) {
                break;
            }
            clearance = Some(Clearance::new(b));
        }
        for p in rect(P(3, 2), P(size.0 - 2, size.1 - 1)) {
            let empty = free(b, size, p, SIDE);
            if empty != (pass == 0) {
                continue;
            }
            let mut displaced = 0;
            let mut towers = BTreeSet::new();
            if !square(p, SIDE).all(|q| {
                if b.reserved.contains(&q) {
                    return false;
                }
                if let Some(&anchor) = footprints.get(&q) {
                    towers.insert(anchor);
                }
                if !b.occ.contains_key(&q) {
                    return true;
                }
                displaced += 1;
                clearance.as_ref().is_some_and(|c| c.allows(q))
            }) {
                continue;
            }
            if clearance
                .as_ref()
                .is_some_and(|c| c.conflict(&square(p, SIDE).collect()).is_some())
            {
                continue;
            }
            if require_heat
                && !square(p, SIDE + 2).any(|q| {
                    b.get(q)
                        .is_some_and(|e| matches!(e.name.as_str(), HEAT | TOWER))
                })
            {
                continue;
            }
            let cost = 100
                + displaced * 18
                + towers
                    .iter()
                    .map(|q| if critical.contains(q) { 500 } else { 150 })
                    .sum::<i32>()
                + i32::from(avoid.iter().any(|&q| within(p, q, 3))) * 2000;
            costs.push(cost);
            candidates.push(p);
        }
        for _ in 0..8 {
            let (pts, prices): (Vec<_>, Vec<_>) = candidates
                .iter()
                .copied()
                .zip(costs.iter().copied())
                .filter(|(p, _)| !blocked.contains(p))
                .unzip();
            let result = if pts.len() > 1200 {
                let open = pts
                    .iter()
                    .copied()
                    .zip(&prices)
                    .filter(|(_, c)| **c == 100)
                    .map(|(p, _)| p)
                    .collect();
                construction_sites(size, open, radius)
                    .or_else(|_| construction_sites(size, pts, radius))
                    .ok()
            } else {
                Pads::new(size, pts, prices, radius).and_then(|p| p.solve())
            };
            let Some(ports) = result else { break };
            if movable
                && pass == 0
                && ports
                    .iter()
                    .any(|&p| square(p, SIDE).any(|q| footprints.contains_key(&q)))
            {
                break;
            }
            if let Some(c) = &clearance {
                let cuts = ports
                    .iter()
                    .flat_map(|&p| square(p, SIDE))
                    .collect::<BTreeSet<_>>();
                if let Some(bad) = c.conflict(&cuts) {
                    blocked.extend(
                        ports
                            .iter()
                            .copied()
                            .filter(|&p| square(p, SIDE).any(|q| q == bad)),
                    );
                    continue;
                }
                c.apply(b, &cuts)?;
            }
            for &p in &ports {
                b.add("roboport", p, N, serde_json::json!({}))?;
            }
            return Ok(ports);
        }
    }
    Err("没有可连通且覆盖全部建筑的机器人平台站址".into())
}

/// A pad can span a heat branch if the payload and the pad are both
/// covered after reconnection. Keep circuit endpoints and all four edges
/// fixed. Each proposed cover is evaluated on an independent heat network.
pub(super) fn thermal(b: &mut Board, size: P, radius: i32) -> bool {
    if !b.entities.iter().any(|e| e.name == TOWER) {
        return false;
    }
    crate::progress::stage("协调机器人平台与热管占地");
    let wired = super::thermal::fixed(b);
    let mut choices = Vec::new();
    for p in rect(P(3, 3), P(size.0 - 2, size.1 - 2)) {
        let mut displaced = 0;
        if !square(p, SIDE).all(|q| {
            if b.reserved.contains(&q) || b.heat_clearance.contains(&q) {
                return false;
            }
            let Some(&i) = b.occ.get(&q) else {
                return true;
            };
            displaced += 1;
            b.entities[i].name == HEAT && !wired.contains(&i)
        }) {
            continue;
        }
        let heated = square(p, SIDE + 2).any(|q| {
            !square(p, SIDE).any(|v| v == q)
                && b.get(q)
                    .is_some_and(|e| matches!(e.name.as_str(), TOWER | HEAT))
        });
        choices.push((p, 100 + displaced * 8 + i32::from(!heated) * 12));
    }
    for _ in 0..8 {
        let (pts, prices) = choices.iter().copied().unzip::<_, _, Vec<_>, Vec<_>>();
        let sites = if pts.len() > 1200 {
            construction_sites(size, pts, radius).ok()
        } else {
            Pads::new(size, pts, prices, radius).and_then(|c| c.solve())
        };
        let Some(sites) = sites else {
            return false;
        };
        let mut copy = b.clone();
        let cells = sites.iter().flat_map(|&p| square(p, SIDE)).collect();
        copy.remove_unwired(&cells);
        let result = (|| -> Answer<()> {
            for &site in &sites {
                copy.add("roboport", site, N, serde_json::json!({}))?;
            }
            super::thermal::reroute(&mut copy, size)
        })();
        if result.is_ok() {
            *b = copy;
            return true;
        }
        let Some(&(blocked, _)) = choices
            .iter()
            .filter(|v| sites.contains(&v.0))
            .max_by_key(|v| v.1)
        else {
            break;
        };
        choices.retain(|v| v.0 != blocked);
    }
    false
}

/// Keep the routed network immutable while testing smaller covers. A
/// replacement occupies empty, powered land and cannot claim a wire endpoint.
pub(crate) fn shrink(board: &Board, job: &Job) -> Option<Board> {
    if !job.connected() || !board.heat_clearance.is_empty() {return None;}
    let (lo, hi) = board.bounds();
    let size = hi - lo;
    let mut ports = Vec::new();
    for (id, e) in board.entities.iter().enumerate().filter(|(_, e)| e.name == "roboport") {
        if board.wires.iter().any(|&[a, _, b, _]| a == id+1 || b == id+1) {
            return None;
        }
        ports.push(e.pos - lo);
    }
    if ports.len() < 2 {return None;}
    let supplied = super::supplied_tiles(board, job).ok()?;
    let mut free = board.clone();
    free.remove_unwired(&ports.iter().map(|&p|p+lo).collect());
    let mut legal = ports.iter().map(|&p| (p, 100)).collect::<BTreeMap<_,_>>();
    for p in rect(P(3, 2), P(size.0 - 2, size.1 - 1)) {
        let mut powered = false;
        if square(p + lo, SIDE).all(|q| {
            powered |= supplied.contains(&q);
            !free.reserved.contains(&q) && free.get(q).is_none()
        }) && powered {
            legal.insert(p, 100);
        }
    }
    let next = consolidate::reduce(size, radius(job), ports.clone(), &legal);
    if next.len() >= ports.len() {return None;}
    let mut b = board.clone();
    let gone = ports.iter().filter(|p| !next.contains(p)).map(|&p| p + lo).collect();
    b.remove_unwired(&gone);
    for &p in &next {
        if !ports.contains(&p) {
            b.add("roboport", p + lo, N, serde_json::json!({})).ok()?;
        }
    }
    if b.check_belt_spans().is_err(){
        b.finish_spans().ok()?;
        b.check_belt_spans().ok()?;
    }
    super::check_consumers(&b).ok()?;
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removing_a_port_releases_the_belt_below_it() -> Answer<()> {
        let job=Job::parse(r#"{"per_min":{"iron-plate":1},"constraints":{"construction":"connected"}}"#)?;
        let mut b=Board::default();
        b.add("substation",P(12,6),N,serde_json::json!({}))?;
        for x in [6,18]{
            b.add("roboport",P(x,6),N,serde_json::json!({}))?;
            b.underground(P(x-3,6),P(x+3,6),E,1)?;
        }
        b.check_belt_spans()?;
        let compact=shrink(&b,&job).unwrap();
        compact.check_belt_spans()?;
        assert_eq!(compact.tunnels.len(),1);
        assert_eq!(compact.entities.iter().filter(|e|e.name=="roboport").count(),1);
        assert_eq!(compact.entities.iter().filter(|e|e.name.ends_with("transport-belt")).count(),7);
        Ok(())
    }

    #[test]
    fn a_cold_start_uses_only_heated_construction_pads() -> Answer<()> {
        let mut b = Board::default();
        let size = P(70, 40);
        let warm = P(19, 12);
        b.add(HEAT, warm, N, serde_json::json!({}))?;
        b.heat_clearance.extend(warm.neighbors());
        let empty = BTreeSet::new();
        let chosen = place(&mut b, size, &empty, &empty, &empty, true, BUILD)?;
        assert_eq!(chosen.len(), 1);
        let port = b.get(chosen[0]).unwrap();
        assert!(port.contact().any(|q| q == warm));
        assert!(rect(P(0, 0), size)
            .all(|q| (q - port.pos + P(BUILD, BUILD)).inside(P(BUILD * 2, BUILD * 2))));
        Ok(())
    }

    #[test]
    fn enlarged_thermal_envelope_reopens_construction_coverage() -> Answer<()> {
        let job = Job::parse(include_str!("../../examples/cryogenic.json"))?;
        let mut b=Board::default();
        let size=P(BUILD * 2 + 2, 16);
        crate::heat::perimeter::reserve(&mut b,size)?;
        b.add(TOWER,P(8,5),N,serde_json::json!({}))?;
        for y in 1..=3 {
            b.add(HEAT,P(8,y),N,serde_json::json!({}))?;
        }
        b.add("roboport",P(BUILD,3),N,serde_json::json!({}))?;
        assert_eq!(crate::report::metrics(&b)["construction_missing"], 2*size.1);
        refit(&mut b, size, &job, "aquilo")?;
        let placed=crate::report::metrics(&b);
        assert_eq!(placed["construction_missing"],0);
        assert_eq!(placed["robot_networks"],1);
        assert!(crate::heat::perimeter::connected(&b));
        super::super::check_consumers(&b)?;
        let original=b.clone();
        refit(&mut b, size, &job,"aquilo")?;
        assert!(original==b);
        Ok(())
    }

    #[test]
    fn a_bridge_port_is_required_even_when_the_ends_cover_every_tile() {
        let size = P(154, 105);
        let sites = vec![P(30, 53), P(78, 53), P(127, 53)];
        let network = Pads::new(size, sites.clone(), vec![100; 3], BUILD).unwrap();
        let positions = network.solve().unwrap();
        assert_eq!(positions.len(), 3);
        assert!(rect(P(0, 0), size).all(|p| positions
            .iter()
            .any(|&q| (p - q + P(55, 55)).inside(P(110, 110)))));
        let endpoints = Pads::new(size, vec![sites[0], sites[2]], vec![100; 2], BUILD).unwrap();
        assert!(endpoints.solve().is_none());
    }
    #[test]
    fn logistics_coverage_uses_the_smaller_radius_at_every_boundary() {
        let size = P(100, 50);
        let sites = vec![P(25, 25), P(50, 25), P(75, 25)];
        let solve = |radius| Pads::new(size, sites.clone(), vec![100; 3], radius).unwrap().solve().unwrap();
        assert_eq!(solve(BUILD), [P(50, 25)]);
        let chosen = solve(LOGISTICS);
        assert_eq!(chosen.len(), 2);
        assert!(rect(P(0, 0), size).all(|p| chosen.iter().any(|&q|
            (p - q + P(25, 25)).inside(P(50, 50)))));
        assert!(Pads::new(size, vec![P(25, 25), P(76, 25)], vec![1, 1], LOGISTICS).is_none());
    }

    #[test]
    fn a_missing_strip_between_projection_boundaries_is_detected() {
        let size = P(113, 80);
        let sites = vec![P(1, 40), P(112, 40)];
        assert!(Pads::new(size, sites, vec![1, 1], BUILD).is_none());
    }
}

//! Price candidate rectangles using a short routing probe. The independent
//! beacon bound ignores competition between different machines, so passing
//! this screen still requires joint allocation on the routed layout.

use super::{prefers, Answer, Graph, Job, Placement, Plan};
use crate::board::{rect, square, BEACON, P};
use crate::catalog::data;
use crate::fabric;
use std::collections::{BTreeMap, BTreeSet};

/// All anchors within a 3x3 window overlap. Sweep in four directions and
/// retain the smallest resulting clique cover as an upper bound.
fn independent(points: &[P]) -> usize {
    let mut order = Vec::with_capacity(points.len());
    let mut bound = points.len();
    for flip in [false, true] {
        for sign in [-1, 1] {
            order.clear();
            order.extend(
                points
                    .iter()
                    .map(|&P(x, y)| if flip { (sign * y, x) } else { (sign * x, y) }),
            );
            order.sort_unstable();
            let mut total = 0;
            let mut start = 0;
            let mut band = Vec::new();
            while start < order.len() {
                band.clear();
                let stop = order[start].0 + 2;
                while start < order.len() && order[start].0 <= stop {
                    band.push(order[start].1);
                    start += 1;
                }
                band.sort_unstable();
                let mut end = i32::MIN;
                for &v in &band {
                    if v > end {
                        total += 1;
                        end = v + 2;
                    }
                }
            }
            bound = bound.min(total);
        }
    }
    bound
}

struct Pads {
    fixed: BTreeSet<P>,
    blocked: Vec<bool>,
    size: P,
}

impl Pads {
    fn new(p: &Placement, occupied: impl IntoIterator<Item = P>) -> Self {
        let fixed =
            p.b.entities
                .iter()
                .filter(|e| e.name == BEACON)
                .map(|e| e.pos)
                .collect();
        let mut blocked = vec![false; p.size.area() as usize];
        for pt in p.b.occ.keys().chain(&p.b.reserved).copied().chain(occupied) {
            if pt.inside(p.size) {
                blocked[pt.index(p.size.0)] = true;
            }
        }
        Self {
            fixed,
            blocked,
            size: p.size,
        }
    }

    fn capacity(&self, plan: &Plan, group: &crate::cell::Service, offset: P) -> f64 {
        let op = &plan.processes[group.step];
        let side = data().machines[&op.machine].size;
        let mut speed = 0.;
        for &pos in &group.centers {
            let start = pos + offset - P(side / 2 + 4, side / 2 + 4);
            let mut available = Vec::new();
            let mut existing = 0;
            for pt in rect(start, start + P(side + 8, side + 8)) {
                if self.fixed.contains(&pt) {
                    existing += 1;
                }
                if pt.0 >= 2
                    && pt.0 < self.size.0 - 2
                    && pt.1 >= 1
                    && pt.1 < self.size.1 - 1
                    && square(pt, 3).all(|q| !self.blocked[q.index(self.size.0)])
                {
                    available.push(pt);
                }
            }
            speed += op.capacity(existing + independent(&available));
        }
        speed
    }
}

fn congestion(plan: &Plan, graph: &Graph, p: &Placement, occupied: &BTreeSet<P>) -> f64 {
    let pads = Pads::new(p, occupied.iter().copied());
    let mut score = 0.;
    for (block, &offset) in graph.blocks.iter().zip(&p.offsets) {
        if block.kind != "row" && block.kind != "fluid" {
            continue;
        }
        for service in &block.cell.services {
            let op = &plan.processes[service.step];
            if op.capacity(0) * service.centers.len() as f64 >= service.required * 1.05 {
                continue;
            }
            if service.required > 0. {
                let fraction = pads.capacity(plan, service, offset) / service.required;
                score += 200. * (1.05 - fraction).max(0.) + 2600. * (1. - fraction).max(0.);
            }
        }
    }
    score
}

/// Direct feeds couple local stages. A surplus in one stage cannot cover
/// a shortage in another, but parallel units can share their common outlet.
fn pooled(groups: impl Iterator<Item = (f64, f64)>) -> f64 {
    let (work, need) = groups.fold((0., 0.), |(work, need), (q, r)| (work + q * r, need + q));
    if need > 0. {
        work / need
    } else {
        f64::INFINITY
    }
}

pub(super) fn headroom(job: &Job, plan: &Plan, graph: &Graph, p: &Placement) -> (usize, f64) {
    let approach = p.links.iter().flat_map(|e| [e.from.next(), e.to.before()]);
    let pads = Pads::new(p, approach);
    let mut worst = (0, f64::INFINITY);
    for (id, (block, &offset)) in graph.blocks.iter().zip(&p.offsets).enumerate() {
        let services = &block.cell.services;
        if services.is_empty() {
            continue;
        }
        let limits = services
            .iter()
            .map(|service| {
                let target = service.required;
                let ratio = if target > 0. {
                    pads.capacity(plan, service, offset) / target
                } else {
                    f64::INFINITY
                };
                (target, ratio)
            })
            .collect::<Vec<_>>();
        let tracks = block.details["flow_groups"]
            .as_array()
            .filter(|_| job.design["pool_capacity"] == true);
        let ratio = if let Some(tracks) = tracks {
            pooled(tracks.iter().filter_map(|track| {
                let mut members = track
                    .as_array()?
                    .iter()
                    .filter_map(|i| limits.get(i.as_u64()? as usize));
                let &(q, r) = members.next()?;
                Some((q, members.fold(r, |r, (_, ratio)| r.min(*ratio))))
            }))
        } else if block.details["bridge"].as_u64().is_some_and(|n| n > 0) {
            pooled(
                limits
                    .chunks_exact(2)
                    .map(|pair| (pair[1].0, pair[0].1.min(pair[1].1))),
            )
        } else {
            limits.iter().map(|v| v.1).fold(f64::INFINITY, f64::min)
        };
        if ratio < worst.1 {
            worst = (id, ratio);
        }
    }
    worst
}

/// Machine footprints and installed arms give lower bounds that routing
/// and perimeter trimming cannot improve.
pub(super) fn feasible(job: &Job, p: &Placement) -> bool {
    let limits = &job.constraints;
    let mut arms = 0usize;
    let mut machines = 0usize;
    let mut lo = p.size;
    let mut hi = P(0, 0);
    for e in &p.b.entities {
        if data().machines.contains_key(&e.name) {
            machines += 1;
            let start = e.pos - P(e.size.0 / 2, e.size.1 / 2);
            let end = start + e.size;
            lo = P(lo.0.min(start.0), lo.1.min(start.1));
            hi = P(hi.0.max(end.0), hi.1.max(end.1));
        } else if e.name.ends_with("inserter") {
            arms += 1;
        }
    }
    let span = hi - lo;
    let aspect =
        (f64::from(span.0) / f64::from(p.size.1)).max(f64::from(span.1) / f64::from(p.size.0 - 2));
    let allowed = |key: &str, v: f64| {
        limits
            .get(key)
            .and_then(serde_json::Value::as_f64)
            .is_none_or(|n| v <= n)
    };
    job.max_depth.is_none_or(|w| span.0 <= w)
        && job.max_interface.is_none_or(|h| span.1 <= h)
        && job.max_arms.is_none_or(|n| arms <= n)
        && allowed("max_arms", arms as f64)
        && allowed("max_machines", machines as f64)
        && allowed("max_aspect_ratio", aspect)
}

fn probe(job: &Job, p: &Placement, trial: usize) -> Answer<(BTreeSet<P>, BTreeSet<P>)> {
    let seed = job.floor["seed"].as_u64().unwrap() as u32;
    fabric::preview(
        &p.b,
        p.size,
        &p.links,
        seed.wrapping_add(trial as u32),
        &BTreeMap::new(),
    )
}

pub(super) fn routable(job: &Job, p: &Placement) -> bool {
    probe(job, p, 0).is_ok()
}

pub(super) fn score(job: &Job, plan: &Plan, g: &Graph, p: &Placement, trial: usize) -> Answer<f64> {
    assess(job, plan, g, p, trial).map(|v| v.0)
}

fn void_cost(p: &Placement, occupied: &BTreeSet<P>) -> f64 {
    let mut sites = vec![false; p.size.0 as usize * p.size.1 as usize];
    for &q in p.b.occ.keys().chain(occupied) {
        if q.inside(p.size) {
            sites[q.index(p.size.0)] = true;
        }
    }
    // For each bottom-right corner the largest empty square includes
    // exactly one 4x4 opening when its side is at least four.
    let mut last = vec![0i32; p.size.0 as usize + 1];
    let mut open = 0;
    let mut largest = 0;
    for y in 0..p.size.1 {
        let mut diag = 0;
        for x in 1..p.size.0 - 1 {
            let i = x as usize;
            let prev = last[i];
            let width = if sites[P(x, y).index(p.size.0)] {
                0
            } else {
                1 + last[i].min(last[i - 1]).min(diag)
            };
            open += i32::from(width >= 4);
            largest = largest.max(width);
            last[i] = width;
            diag = prev;
        }
    }
    f64::from(open) * 0.6 + f64::from(largest).powi(2) * 1.8
}

pub(super) fn assess(
    job: &Job,
    plan: &Plan,
    g: &Graph,
    p: &Placement,
    trial: usize,
) -> Answer<(f64, BTreeMap<String, usize>)> {
    let seed = job.floor["seed"].as_u64().unwrap_or_default() as u32;
    let preview = fabric::inspect(
        &p.b,
        p.size,
        &p.links,
        seed.wrapping_add(trial as u32),
        &BTreeMap::new(),
    )?;
    let cost = congestion(plan, g, p, &preview.occupied);
    let height = f64::from(p.size.1);
    let width = f64::from(p.size.0 - 2);
    let area = width * height;
    let wire = p
        .links
        .iter()
        .map(|l| f64::from((l.from.p.distance(l.to.p) - 1).max(0)))
        .sum::<f64>();
    let shells =
        p.b.entities
            .iter()
            .filter(|e| e.name.ends_with("splitter"))
            .count() as f64;
    let span =
        p.b.terminals
            .values()
            .map(|ends| {
                let mut lo = p.size;
                let mut hi = P(0, 0);
                for &pt in ends {
                    lo = P(lo.0.min(pt.0), lo.1.min(pt.1));
                    hi = P(hi.0.max(pt.0), hi.1.max(pt.1));
                }
                if ends.is_empty() {
                    0.
                } else {
                    f64::from(lo.distance(hi))
                }
            })
            .sum::<f64>();
    let arms =
        p.b.entities
            .iter()
            .filter(|e| e.name.ends_with("inserter"))
            .count() as f64;
    let loss = job
        .max_interface
        .map_or(0., |h| (height - f64::from(h)).max(0.) * width)
        + job
            .max_depth
            .map_or(0., |w| (width - f64::from(w)).max(0.) * height);
    let mut rank = area
        * if prefers(job, "area") || prefers(job, "occupancy") {
            0.72
        } else {
            0.10
        };
    let [belts, pipes] = job.route_targets();
    let belt_cost = if belts || prefers(job, "belt_entities") {
        1.3
    } else {
        0.75
    };
    let pipe_cost = if pipes || prefers(job, "pipe_entities") {
        1.3
    } else {
        0.75
    };
    rank += (wire + 13. * shells) * belt_cost + span * 0.5 * pipe_cost;
    if prefers(job, "interface_width") {
        rank += height * 24.;
    }
    rank += arms * if prefers(job, "arms") { 12. } else { 4. };
    let mut pressure = BTreeMap::<String, usize>::new();
    if job
        .floor
        .get("packing")
        .is_some_and(|v| v == "front" || v == "dense_front")
    {
        let mut longest = 0;
        let mut turns = 0;
        let mut buried = 0;
        let mut extra = 0;
        for (link, [tiles, ug, bends, hot]) in p.links.iter().zip(preview.belts) {
            let base = (link.from.p.distance(link.to.p) - 1).max(0) as usize;
            let waste = tiles.saturating_sub(base);
            longest = longest.max(waste);
            turns += bends;
            buried += ug;
            extra += waste;
            if !plan.inputs_s.contains_key(&link.item) && !plan.outputs_s.contains_key(&link.item) {
                let weight = waste + tiles.saturating_sub(34) / 2 + hot * 6;
                if weight >= 8 {
                    let value = pressure.entry(link.item.clone()).or_default();
                    *value = (*value + weight).min(100);
                }
            }
        }
        rank += area * 0.12 + void_cost(p, &preview.occupied);
        rank += extra as f64 * 2.4 + longest as f64 * 5. + turns as f64 * 1.25 + buried as f64 * 3.;
        rank += preview.pipe_tiles as f64 * 0.72;
        if super::area_only(job) {
            rank = area;
        }
    }
    if job.update_priority() {
        rank = 100. * crate::report::update_work(&p.b) as f64 + rank * 0.1;
    }
    Ok((
        rank + 4. * loss + cost + 18. * preview.hot.len() as f64,
        pressure,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_feeds_share_only_their_common_outlet() {
        let first = f64::min(1.65, 0.9);
        let second = f64::min(1.20, 1.1);
        let ratio = pooled([(30., first), (90., second)].into_iter());
        assert!((ratio - 1.05).abs() < 1e-12);
    }
    #[test]
    fn pads_in_one_clique_cannot_be_counted_twice() {
        assert_eq!(independent(&[]), 0);
        assert_eq!(independent(&[P(1, 1), P(1, 3), P(3, 1), P(3, 3)]), 1);
        assert_eq!(independent(&[P(1, 1), P(4, 1), P(1, 4), P(4, 4)]), 4);
    }
}

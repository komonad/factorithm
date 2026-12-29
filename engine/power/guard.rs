//! A station is optional until routing and the proposed beacon pads would
//! otherwise consume the last way to supply an electrical load.

use super::{clearance::Clearance, Grid, Job};
use crate::board::*;
use crate::catalog::data;
use crate::fabric::Link;
use crate::plan::Answer;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub(crate) struct Requirement {
    /// A beacon load is required only while the corresponding pad is chosen.
    pub trigger: Option<P>,
    pub choices: Vec<P>,
}

pub(crate) struct Pads {
    pub side: i32,
    pub needs: Vec<Requirement>,
}

impl Pads {
    pub fn install(&self, b: &mut Board, job: &Job, chosen: &[P]) -> Answer<()> {
        let grid = Grid::parse(job)?;
        let mut nodes = Vec::new();
        for &p in chosen {
            grid.put(b, &mut nodes, p)?;
        }
        Ok(())
    }
}

/// Each candidate is priced against the same set of proposed beacon pads
/// and the same moving contacts as the eventual batch of underground edits.
#[derive(Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Impact {
    pub beacons: u8,
    edges: u8,
    pub cuts: u8,
}

pub(super) fn impacts(
    b: &Board,
    size: P,
    side: i32,
    links: &[Link],
    anchors: &BTreeSet<P>,
    clearance: Option<&Clearance>,
) -> Vec<Option<Impact>> {
    let mut blocked = vec![false; size.area() as usize];
    let mut movable = vec![false; blocked.len()];
    let width = size.0;
    for &p in b.occ.keys().filter(|p| p.inside(size)) {
        let cut = clearance.is_some_and(|c| c.allows(p));
        movable[p.index(width)] = cut;
        blocked[p.index(width)] = !cut;
    }
    let mut block = |p: P| {
        if p.inside(size) {
            blocked[p.index(width)] = true;
        }
    };
    for &p in &b.reserved {
        block(p);
    }
    for line in links {
        block(line.from.next());
        block(line.to.before());
    }
    // A routed port is constrained by its actual pipe tiles. Inactive
    // sockets and unused exits do not need an extra tile of clearance.
    if !links.is_empty() {
        for (p, d, _) in &b.faces {
            if b.get(*p).is_some_and(|e| e.name == "pipe") {
                block(p.step(*d, 1));
            }
        }
        for (p, k, out) in &b.ports {
            if data().is_fluid(k) {
                block(p.step(if *out { W } else { E }, 1));
            }
        }
    }
    let mut overlap = vec![None; blocked.len()];
    for &a in anchors {
        let edges = [N, E, S, W]
            .into_iter()
            .filter(|&d| anchors.contains(&a.step(d, 3)))
            .count() as u8;
        for p in square(a, 3).filter(|p| p.inside(size)) {
            overlap[p.index(width)] = Some((a, edges));
        }
    }
    let mut costs = vec![None; blocked.len()];
    for p in rect(P(1, 0), P(size.0 - 1, size.1)) {
        let mut hit = Vec::new();
        let mut impact = Impact::default();
        if square(p, side).all(|q| {
            if !q.inside(size) || q.0 == 0 || q.0 == size.0 - 1 || blocked[q.index(width)] {
                return false;
            }
            impact.cuts += u8::from(movable[q.index(width)]);
            if let Some((a, edges)) = overlap[q.index(width)] {
                if !hit.contains(&a) {
                    hit.push(a);
                    impact.beacons += 1;
                    impact.edges += edges;
                }
            }
            true
        }) {
            costs[p.index(width)] = Some(impact);
        }
    }
    costs
}

struct Spatial<'a> {
    grid: Grid<'a>,
    width: i32,
    size: P,
    fixed: BTreeSet<P>,
    costs: Vec<Option<Impact>>,
}

impl<'a> Spatial<'a> {
    fn new(
        b: &Board,
        size: P,
        job: &'a Job,
        anchors: &BTreeSet<P>,
        links: &[Link],
    ) -> Answer<Self> {
        let grid = Grid::parse(job)?;
        let costs = impacts(b, size, grid.spec.size, links, anchors, None);
        let fixed = b
            .entities
            .iter()
            .filter_map(|e| (e.name == grid.name).then_some(e.pos))
            .collect();
        Ok(Self {
            grid,
            width: size.0,
            size,
            fixed,
            costs,
        })
    }

    /// Stop as soon as the load is known to have enough unobstructed choices.
    fn scarce(&self, e: &Entity, min: usize) -> Option<(usize, Vec<P>)> {
        let (lo, hi) = self.grid.window(e);
        let mut choices = Vec::new();
        let mut available = 0;
        for p in rect(
            P(lo.0.max(1), lo.1.max(0)),
            P(hi.0.min(self.width - 1), hi.1.min(self.size.1)),
        ) {
            if self.fixed.contains(&p) {
                return None;
            }
            let k = p.index(self.width);
            if self.costs[k].is_none() {
                continue;
            }
            choices.push(p);
            if self.costs[k] == Some(Impact::default()) {
                available += 1;
                if available >= min {
                    return None;
                }
            }
        }
        choices.sort_unstable();
        Some((available, choices))
    }
}

/// A floor can grow at its right and bottom edges. Keep the last column
/// clear for output ports and consider movable belts before adding space.
pub(crate) fn powered_extent(b: &Board, size: P, job: &Job) -> Answer<P> {
    if job.platform() {
        return Ok(size);
    }
    let anchors = BTreeSet::new();
    let cells = Spatial::new(b, size, job, &anchors, &[])?;
    let grid = &cells.grid;
    let side = grid.spec.size;
    let loads = b
        .entities
        .iter()
        .filter(|e| e.electrical())
        .filter(|e| {
            let (_, hi) = grid.window(e);
            (hi.0 + side >= size.0 || hi.1 + side >= size.1) && cells.scarce(e, 1).is_some()
        })
        .collect::<Vec<_>>();
    if loads.is_empty() {
        return Ok(size);
    }
    let expanded = size + P(side, side);
    let clearance = Clearance::routing(b, &[]);
    let costs = impacts(b, expanded, side, &[], &anchors, Some(&clearance));
    let mut envelopes = rect(size, expanded + P(1, 1)).collect::<Vec<_>>();
    for load in loads {
        let far = (side + 1) / 2;
        let sites = grid
            .choices(load)
            .filter(|p| p.inside(expanded) && costs[p.index(expanded.0)].is_some())
            .map(|p| p + P(far + 1, far))
            .collect::<Vec<_>>();
        if !sites.is_empty() {
            envelopes.retain(|&s| sites.iter().any(|p| p.0 <= s.0 && p.1 <= s.1));
        }
    }
    Ok(envelopes
        .into_iter()
        .min_by_key(|s| (s.area(), s.1))
        .unwrap_or(size))
}

/// Preserve sites for loads whose only remaining choices cross planned beacons.
pub(crate) fn protect(
    b: &mut Board,
    size: P,
    job: &Job,
    links: &[Link],
    anchors: &BTreeSet<P>,
    threshold: usize,
) -> Answer<Vec<P>> {
    if job.platform() {
        return Ok(Vec::new());
    }
    if super::strict(job) {
        return super::lattice::reserve(b, size, &Grid::parse(job)?, links, anchors);
    }
    if threshold == 0 {
        return Ok(Vec::new());
    }
    let mut cells = Spatial::new(b, size, job, anchors, links)?;
    let mut loads = Vec::new();
    for (id, e) in b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.electrical())
    {
        if let Some((n, _)) = cells.scarce(e, threshold) {
            loads.push((n, id));
        }
    }
    loads.sort_unstable();
    let mut plan = reserve_sites(b, &cells, &loads, None);
    // Compare complete covers. Cutting a belt for one load may force more
    // stations when the surrounding loads can no longer share the same pad.
    if loads.first().is_some_and(|v| v.0 == 0) || plan.is_err() {
        for flexible in [false,true]{
            let clearance=if flexible{Clearance::salvage(b,Some(links))}else{Clearance::routing(b,links)};
            cells.costs=impacts(b,size,cells.grid.spec.size,links,anchors,Some(&clearance));
            if let Ok(other)=reserve_sites(b,&cells,&loads,Some(&clearance)){
                if plan.as_ref().map_or(true,|old|other.score()<old.score()){
                    clearance.apply(b,&other.cuts)?;
                    plan=Ok(other);
                }
                break;
            }
        }
    }
    let mut installed = Vec::new();
    let sites = plan?.sites;
    for &p in &sites {
        cells.grid.put(b, &mut installed, p)?;
    }
    Ok(sites)
}

#[derive(Default)]
struct Reservation {
    sites: Vec<P>,
    cuts: BTreeSet<P>,
    beacons: usize,
    edges: usize,
}
impl Reservation {
    fn score(&self) -> (usize, usize, usize, usize) {
        (self.sites.len(), self.beacons, self.edges, self.cuts.len())
    }
}

fn reserve_sites(
    b: &Board,
    cells: &Spatial,
    loads: &[(usize, usize)],
    clearance: Option<&Clearance>,
) -> Answer<Reservation> {
    let size = cells.size;
    let mut near = BTreeMap::<P, Vec<usize>>::new();
    let mut choices = Vec::new();
    for &(_, id) in loads {
        let (_, options) = cells
            .scarce(&b.entities[id], usize::MAX)
            .expect("a scarce load has no fixed supply");
        for &p in &options {
            near.entry(p).or_default().push(id);
        }
        choices.push((id, options));
    }
    let mut plan = Reservation::default();
    let mut taken = BTreeSet::new();
    let mut served = vec![false; b.entities.len()];
    for (id, mut options) in choices {
        if served[id] {
            continue;
        }
        let base = b.entities[id].tiles().next().unwrap();
        options.retain(|p| !taken.contains(p));
        options.sort_unstable_by_key(|&p| {
            let gain = near[&p].iter().filter(|&&k| !served[k]).count();
            (
                cells.costs[p.index(size.0)].unwrap().beacons,
                std::cmp::Reverse(gain),
                cells.costs[p.index(size.0)].unwrap().cuts,
                base.distance(p),
                cells.costs[p.index(size.0)].unwrap().edges,
                p,
            )
        });
        let next = options.into_iter().find(|&p| {
            if cells.costs[p.index(size.0)].unwrap().cuts == 0 {
                return true;
            }
            let combined = plan
                .cuts
                .iter()
                .copied()
                .chain(square(p, cells.grid.spec.size))
                .collect();
            if clearance
                .expect("a movable pad has belt clearances")
                .conflict(&combined)
                .is_some()
            {
                return false;
            }
            plan.cuts = combined;
            true
        });
        let Some(p) = next else {
            return Err(format!("无法为 {:?} 预留供电位置", base));
        };
        plan.sites.push(p);
        let impact = cells.costs[p.index(size.0)].unwrap();
        plan.beacons += usize::from(impact.beacons);
        plan.edges += usize::from(impact.edges);
        for &k in &near[&p] {
            served[k] = true;
        }
        for q in square(p, 2 * cells.grid.spec.size - 1).filter(|q| q.inside(size)) {
            taken.insert(q);
        }
    }
    Ok(plan)
}

/// Add only violated clauses. A fixed load needs at least one pole. A new
/// beacon can also satisfy its clause by moving to another site.
pub(crate) fn requirements(b: &Board, size: P, job: &Job, anchors: &BTreeSet<P>) -> Answer<Pads> {
    let cells = Spatial::new(b, size, job, anchors, &[])?;
    let mut seen = BTreeSet::new();
    let mut needs = Vec::new();
    let mut collect = |e: &Entity, trigger: Option<P>| -> Answer<()> {
        if let Some((_, choices)) = cells.scarce(e, 1) {
            if choices.is_empty() && trigger.is_none() {
                return Err(format!("布线占据了 {:?} 的全部供电位置", e.pos));
            }
            if seen.insert((trigger, choices.clone())) {
                needs.push(Requirement { trigger, choices });
            }
        }
        Ok(())
    };
    for e in b.entities.iter().filter(|e| e.electrical()) {
        collect(e, None)?;
    }
    for &p in anchors {
        collect(&Entity::new(BEACON, p, N, serde_json::json!({})), Some(p))?;
    }
    Ok(Pads {
        side: cells.grid.spec.size,
        needs,
    })
}

/// In a repeating strip every load fits in the same vertical supply window.
/// Cover the columns from left to right, then check all tunnel cuts together.
pub(crate) fn cover_tracks(
    b: &mut Board,
    job: &Job,
    span: std::ops::Range<i32>,
    tracks: &[[i32; 2]],
) -> Answer<()> {
    if job.platform() {
        return Ok(());
    }
    let grid = Grid::parse(job)?;
    if grid.spec.size != 1 || grid.align == "strict" {
        return Ok(());
    }
    let radius = grid.spec.supply as i32;
    let clearance = crate::heat::Crossings::new(b, &BTreeSet::new());
    let mut pads = BTreeSet::new();
    for &rows in tracks {
        let mut start = span.start;
        let mut previous = None;
        while start < span.end {
            let last = (start + radius).min(span.end - 2);
            let p = (start - radius..=last)
                .rev()
                .flat_map(|x| rows.map(|y| P(x, y)))
                .find(|&p| {
                    p.0 > span.start
                        && clearance.allows(p)
                        && previous.is_none_or(|z| grid.linked(z, p))
                });
            let Some(p) = p else { return Ok(()) };
            start = p.0 + radius + 1;
            pads.insert(p);
            previous = Some(p);
        }
    }
    if !clearance.conflicts(&pads).is_empty() {
        return Ok(());
    }
    clearance.apply(b, &pads)?;
    for p in pads {
        grid.add_pole(b, p)?;
    }
    Ok(())
}

/// A station pad can be released by retiming straight underground spans.
/// Each iteration commits one additional hard load and checks the changed
/// electrical demand, including any inserters moved along a machine face.
pub(crate) fn relieve(b: &mut Board, size: P, job: &Job) -> Answer<bool> {
    recover(b, size, job, false)
}

pub(super) fn recover(b: &mut Board, size: P, job: &Job, flexible: bool) -> Answer<bool> {
    let grid = Grid::parse(job)?;
    let empty = BTreeSet::new();
    let mut nodes = Vec::new();
    for _ in 0..12 {
        let sites = Spatial::new(b, size, job, &empty, &[])?;
        let loads = b
            .entities
            .iter()
            .filter(|e| e.electrical() && sites.scarce(e, 1).is_some())
            .collect::<Vec<_>>();
        if loads.is_empty() {
            return Ok(true);
        }
        let clearance = if flexible {
            Clearance::salvage(b, None)
        } else {
            Clearance::new(b)
        };
        let mut options = BTreeMap::<P, usize>::new();
        for e in loads {
            for p in grid.choices(e) {
                let possible = square(p, grid.spec.size).all(|q| {
                    q.inside(size)
                        && q.0 > 0
                        && q.0 < size.0 - 1
                        && !b.reserved.contains(&q)
                        && (!b.occ.contains_key(&q) || clearance.allows(q))
                });
                if possible {
                    *options.entry(p).or_default() += 1;
                }
            }
        }
        let best = options
            .into_iter()
            .filter_map(|(p, n)| {
                let cuts = square(p, grid.spec.size).collect::<BTreeSet<_>>();
                let cost = cuts.iter().filter(|p| b.occ.contains_key(p)).count();
                clearance
                    .conflict(&cuts)
                    .is_none()
                    .then_some((std::cmp::Reverse(n), cost, p))
            })
            .min();
        let Some((_, _, p)) = best else {
            return Ok(false);
        };
        clearance.apply(b, &square(p, grid.spec.size).collect())?;
        grid.put(b, &mut nodes, p)?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn edge_loads_keep_room_for_the_pole_and_output_column() -> Answer<()> {
        let job = Job::parse(r#"{"spm":60}"#)?;
        let mut b = Board::default();
        b.add(BULK, P(3, 4), S, json!({}))?;
        let size = P(8, 18);
        assert_eq!(powered_extent(&b, size, &job)?, size);
        b.reserved.extend(rect(P(1, 0), P(6, size.1)));
        let edge = powered_extent(&b, size, &job)?;
        assert_eq!(edge, P(9, 18));
        assert_eq!(
            protect(&mut b, edge, &job, &[], &BTreeSet::new(), usize::MAX)?.len(),
            1
        );
        Ok(())
    }

    #[test]
    fn edge_clearance_minimizes_added_floor_area() -> Answer<()> {
        let job = Job::parse(r#"{"spm":60}"#)?;
        for (size, extra) in [(P(8, 6), P(2, 0)), (P(7, 12), P(0, 2))] {
            let mut b = Board::default();
            b.add(BULK, P(3, 5), S, json!({}))?;
            b.reserved.extend(rect(P(1, 0), P(size.0 - 1, size.1)));
            assert_eq!(powered_extent(&b, size, &job)?, size + extra);
        }
        Ok(())
    }

    #[test]
    fn reversible_belt_pad_preserves_a_continuous_beacon_row() -> Answer<()> {
        let mut b = Board::default();
        let size = P(16, 8);
        let anchors = BTreeSet::from([P(4, 2), P(7, 2), P(10, 2)]);
        let underpass = P(7, 6);
        let free = square(P(7, 2), 2)
            .chain(square(underpass, 2))
            .collect::<BTreeSet<_>>();
        b.reserved
            .extend(rect(P(1, 0), size).filter(|p| !free.contains(p)));
        b.add(BULK, P(2, 4), S, json!({}))?;
        for x in 1..size.0 - 1 {
            b.add(TURBO, P(x, 5), E, json!({}))?;
        }
        let job = Job::parse(r#"{"spm":60}"#)?;
        let original = b.clone();
        assert_eq!(protect(&mut b, size, &job, &[], &anchors, 1)?, [underpass]);
        for &a in &anchors {
            b.beacon(a)?;
        }
        assert_eq!(b.tunnels.len(), 1);
        assert_eq!(b.get(P(2, 5)).unwrap().name, TURBO);
        let mut b = original;
        let link = Link {
            from: Pin::new(P(6, 5), E),
            to: Pin::new(P(13, 5), E),
            item: "iron-plate".into(),
            rate: 1.,
        };
        assert_eq!(
            protect(&mut b, size, &job, &[link], &anchors, 1)?,
            [P(7, 2)]
        );
        assert!(b.tunnels.is_empty());
        Ok(())
    }
}

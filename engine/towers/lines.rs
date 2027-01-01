//! Straight runs can require a simultaneous exchange across several distinct
//! machine groups. Keep the number and equipment of the beacons fixed.
use super::{groups, transfer, Group};
use crate::board::*;
use crate::cell::Cell;
use crate::normalize::{fields, spans, Effects};
use crate::plan::{Job, Plan, EPS};
use crate::regularity::join_gain;
use std::collections::{BTreeMap, BTreeSet};

type Sites = BTreeSet<P>;
struct Machine {
    row: usize,
    hits: usize,
    rate: Vec<f64>,
}
impl Machine {
    fn capacity(&self, k: usize) -> f64 {
        self.rate[k.min(self.rate.len() - 1)]
    }
}
struct Service {
    machines: BTreeMap<usize, Machine>,
    total: Vec<f64>,
    minimum: Vec<f64>,
    demand: Vec<f64>,
    pools: Vec<(super::allocation::Row, f64)>,
}

impl Service {
    fn new(b: &Board, work: &[Group], plan: &Plan, margin: f64) -> Option<Self> {
        let mut machines = BTreeMap::new();
        // Alternate recipes drawing from different inputs can compete for
        // one outlet. Preserving only their combined rate can starve a
        // co-product elsewhere on the same fluid network.
        let mut products = BTreeSet::new();
        let mut competing = BTreeSet::new();
        for op in &plan.processes {
            for item in op.outputs.keys() {
                if !products.insert(item) {
                    competing.insert(item);
                }
            }
        }
        let mut total = vec![0.; work.len()];
        let mut minimum = vec![0.; work.len()];
        for (i, g) in work.iter().enumerate() {
            if let Some((node,required))=g.node{
                let p=g.positions[0];
                let id=*b.occ.get(&p)?;
                let hits=super::coverage_on(b,p,b.entities[id].size);
                let machine=Machine{row:i,hits,rate:plan.nodes[node].profile.as_ref()?.capacity.clone()};
                total[i]=machine.capacity(hits);
                minimum[i]=total[i].min(required*(1.+margin));
                if machines.insert(id,machine).is_some(){return None}
                continue;
            }
            let [(step, _)] = g.rates.as_slice() else {
                continue;
            };
            let op = &plan.processes[*step];
            if op.outputs.keys().any(|k| competing.contains(k)) {
                continue;
            }
            for &p in &g.positions {
                let id = *b.occ.get(&p)?;
                let lim = transfer::limit(b, p, op, true);
                let hits = super::coverage_at(b, p, b.entities[id].size.0);
                let machine = Machine {
                    row: i,
                    hits,
                    rate: (0..=crate::catalog::data().beacon.profile.len())
                        .map(|k| op.capacity(k).min(lim))
                        .collect(),
                };
                total[i] += machine.capacity(hits);
                if machines.insert(id, machine).is_some() {
                    return None;
                }
            }
            // Preserve the commissioned working margin of tight rows. A faster
            // parallel machine can absorb a reduction only within its own row.
            minimum[i] = total[i].min(g.required(plan) * (1. + margin));
        }
        Some(Self {
            machines,
            total,
            minimum,
            demand: work.iter().map(|g| g.required(plan)).collect(),
            pools: Vec::new(),
        })
    }

    // A fast direct chain can cover the deficit of a slower chain sharing its
    // output. Its surplus then belongs to that outlet's required throughput.
    fn pool(&mut self, rows: Vec<super::allocation::Row>, margin: f64) {
        for row in rows.into_iter().filter(|row| row.lines.len() > 1) {
            let floor = row.service(&self.demand, &self.total).min(1. + margin);
            self.pools.push((row, floor));
        }
    }

    fn accept(&mut self, changes: &BTreeMap<usize, i32>) -> bool {
        let mut rates = BTreeMap::<usize, f64>::new();
        for (&id, &delta) in changes {
            if delta == 0 {
                continue;
            }
            let Some(m) = self.machines.get(&id) else {
                return false;
            };
            let Some(new) = m.hits.checked_add_signed(delta as isize) else {
                return false;
            };
            *rates.entry(m.row).or_default() += m.capacity(new) - m.capacity(m.hits);
        }
        if rates
            .iter()
            .any(|(&i, &v)| self.total[i] + v + EPS < self.minimum[i])
        {
            return false;
        }
        for (&i, v) in &mut rates {
            let before = self.total[i];
            self.total[i] += *v;
            *v = before;
        }
        if self
            .pools
            .iter()
            .any(|(row, floor)| row.service(&self.demand, &self.total) + EPS < *floor)
        {
            for (i, before) in rates {
                self.total[i] = before;
            }
            return false;
        }
        for (&id, &delta) in changes {
            if delta != 0 {
                let m = self.machines.get_mut(&id).unwrap();
                m.hits = (m.hits as i32 + delta) as usize;
            }
        }
        true
    }
}

#[derive(Clone, Copy, Default, Debug)]
struct Profile {
    run: i32,
    interior: i32,
    stagger: i32,
    joins: i32,
    touching: i32,
}
impl Profile {
    fn measure(sites: &Sites, local: &Sites) -> Self {
        let mut value = Self::default();
        for &p in local {
            if !sites.contains(&p) {
                continue;
            }
            let mut on_line = false;
            let mut inside = false;
            for d in [E, S] {
                let left = sites.contains(&p.step(d, -3));
                let right = sites.contains(&p.step(d, 3));
                inside |= left && right;
                on_line |= (left && sites.contains(&p.step(d, -6)))
                    || (right && sites.contains(&p.step(d, 6)));
            }
            value.run += i32::from(on_line || inside);
            value.interior += i32::from(inside);
            for &q in sites.range(P(p.0, i32::MIN)..=P(p.0 + 5, i32::MAX)) {
                if q <= p {
                    continue;
                }
                let a = q.0 - p.0;
                let b = (q.1 - p.1).abs();
                if (3..=5).contains(&a.max(b)) && a.min(b) <= 2 {
                    if a.min(b) == 0 {
                        value.joins += 1;
                        value.touching += i32::from(a.max(b) == 3);
                    } else {
                        value.stagger += 1;
                    }
                }
            }
        }
        value
    }
    fn better(self, old: Self, gain: i64) -> bool {
        self.stagger <= old.stagger
            && gain >= 0
            && (
                gain,
                -self.stagger,
                self.run,
                self.interior,
                self.touching,
                self.joins,
            ) > (
                0,
                -old.stagger,
                old.run,
                old.interior,
                old.touching,
                old.joins,
            )
    }
}

#[derive(PartialOrd, Ord, PartialEq, Eq)]
struct Move {
    remove: Vec<P>,
    add: Vec<P>,
}

impl Move {
    fn install(&self, sites: &mut Sites) -> i64 {
        let mut delta = 0;
        for &p in &self.remove {
            sites.remove(&p);
            delta -= join_gain(sites, p);
        }
        for &p in &self.add {
            delta += join_gain(sites, p);
            sites.insert(p);
        }
        delta
    }
    fn revert(&self, sites: &mut Sites) {
        for p in &self.add {
            sites.remove(p);
        }
        sites.extend(self.remove.iter().copied());
    }
}

struct Window<'a> {
    effects: &'a BTreeMap<P, Effects>,
    legal: Sites,
    fixed: Sites,
    tunnels: Vec<Sites>,
}

impl Window<'_> {
    fn improve(&self, sites: &mut Sites, service: &mut Service, passes: usize) {
        for _ in 0..passes {
            let mut changed = false;
            for edit in self.candidates(sites) {
                changed |= self.apply(sites, &edit, service);
            }
            if !changed {
                break;
            }
        }
    }

    fn candidates(&self, sites: &Sites) -> Vec<Move> {
        let mut moves = BTreeSet::new();
        for &start in &self.legal {
            for d in [E, S] {
                let mut add = Vec::new();
                let mut old = Sites::new();
                for step in 0..12 {
                    let p = start.step(d, 3 * step);
                    if !self.legal.contains(&p) {
                        break;
                    }
                    if !sites.contains(&p) {
                        add.push(p);
                        for q in square(p, 5).filter(|q| sites.contains(q)) {
                            old.insert(q);
                        }
                    }
                    if add.is_empty() || !self.fixed.is_disjoint(&old) {
                        continue;
                    }
                    if old.len() == add.len() {
                        moves.insert(Move {
                            remove: old.iter().copied().collect(),
                            add: add.clone(),
                        });
                    } else if old.len() + 1 == add.len() && (step > 0 || join_gain(sites, p) > 1) {
                        // A vacant pad can join two runs even when it overlaps
                        // no existing beacon. Reassign a nearby donor.
                        let gap = add[0];
                        for &q in sites.range(P(gap.0 - 10, i32::MIN)..=P(gap.0 + 10, i32::MAX)) {
                            if (gap.1 - q.1).abs() > 10
                                || old.contains(&q)
                                || self.fixed.contains(&q)
                            {
                                continue;
                            }
                            let mut remove = old.clone();
                            remove.insert(q);
                            moves.insert(Move {
                                remove: remove.into_iter().collect(),
                                add: add.clone(),
                            });
                        }
                    }
                }
            }
        }
        let mut scratch = sites.clone();
        let mut ranked = moves
            .into_iter()
            .filter_map(|edit| {
                let delta = edit.install(&mut scratch);
                edit.revert(&mut scratch);
                (delta >= 0).then_some((std::cmp::Reverse(delta), edit))
            })
            .collect::<Vec<_>>();
        ranked.sort_unstable();
        ranked.into_iter().map(|(_, e)| e).collect()
    }

    fn apply(&self, sites: &mut Sites, m: &Move, service: &mut Service) -> bool {
        if !m.remove.iter().all(|p| sites.contains(p))
            || m.add
                .iter()
                .any(|&p| square(p, 5).any(|q| sites.contains(&q) && !m.remove.contains(&q)))
        {
            return false;
        }
        let Some(reference)=self.effects.get(&m.remove[0])else{return false};
        let grid = &reference.grids;
        let mut affected = Sites::new();
        let mut change = BTreeMap::new();
        for (group, sign) in [(&m.remove, -1), (&m.add, 1)] {
            for &p in group {
                let Some(f)=self.effects.get(&p)else{return false};
                if &f.grids != grid {
                    return false;
                }
                for &i in &f.machines {
                    *change.entry(i).or_default() += sign;
                }
                affected.insert(p);
                for &q in sites.range(P(p.0 - 6, i32::MIN)..=P(p.0 + 6, i32::MAX)) {
                    if (q.1 - p.1).abs() <= 6 {
                        affected.insert(q);
                    }
                }
            }
        }
        let before = Profile::measure(sites, &affected);
        let delta = m.install(sites);
        if delta >= 0
            && Profile::measure(sites, &affected).better(before, delta)
            && self.tunnels.iter().all(|t| !t.is_disjoint(sites))
            && service.accept(&change)
        {
            return true;
        }
        m.revert(sites);
        false
    }
}

fn margin(job: &Job) -> f64 {
    ["margin", "reserve_margin"]
        .iter()
        .filter_map(|&key| job.allocation.get(key)?.as_f64())
        .fold(0.03, f64::max)
}

// Before routing, line segments compete for the same floor as the paths.
// Use the physical recipients of the provisional coverage model. The
// allocation solver subsequently checks pooled and lane-specific limits.
pub(super) fn forecast(
    b: &Board,
    model: &super::Model,
    original: &Sites,
    job: &Job,
    plan: &Plan,
) -> Option<Sites> {
    if original.len() < 2 {
        return None;
    }
    let legal = model.sites.iter().map(|s| s.pos).collect::<Sites>();
    if !original.is_subset(&legal) {
        return None;
    }
    let mut canvas = b.clone();
    for &p in original {
        canvas.beacon(p).ok()?;
    }
    let effects = fields(&canvas);
    let mut service = Service::new(&canvas, &model.groups, plan, margin(job))?;
    let mut sites = original.clone();
    let window = Window {
        effects: &effects,
        legal,
        fixed: Sites::new(),
        tunnels: Vec::new(),
    };
    window.improve(&mut sites, &mut service, 2);
    (&sites != original).then_some(sites)
}

pub(crate) fn align(b: &mut Board, cells: &[Cell], offsets: &[P], plan: &Plan, job: &Job) -> usize {
    let before = b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == BEACON)
        .map(|(i, e)| (e.pos, i))
        .collect::<BTreeMap<_, _>>();
    if before.len() < 2 {
        return 0;
    }
    let first = &b.entities[*before.values().next().unwrap()].attrs;
    if before.values().any(|&i| &b.entities[i].attrs != first) {
        return 0;
    }
    let wired = b
        .wires
        .iter()
        .flat_map(|w| [w[0] - 1, w[2] - 1])
        .collect::<BTreeSet<_>>();
    let mut pins = Sites::new();
    let mut lo = P(i32::MAX, i32::MAX);
    let mut hi = P(i32::MIN, i32::MIN);
    for e in &b.entities {
        if e.external() || e.name == POWER {
            continue;
        }
        if e.name.ends_with("inserter") {
            let n = if e.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            pins.extend([e.pos.step(e.d, n), e.pos.step(e.d, -n)]);
        }
        for p in e.tiles() {
            lo = P(lo.0.min(p.0), lo.1.min(p.1));
            hi = P(hi.0.max(p.0), hi.1.max(p.1));
        }
    }
    let effects = fields(b);
    let legal = effects
        .iter()
        .filter_map(|(&p, f)| {
            if f.machines.is_empty()
                || (!job.platform() && f.grids.is_empty())
                || !f.heat.is_empty()
                || p.0 <= lo.0
                || p.0 >= hi.0
                || p.1 <= lo.1
                || p.1 >= hi.1
            {
                return None;
            }
            square(p, 3)
                .all(|t| !pins.contains(&t) && b.get(t).is_none_or(|e| e.name == BEACON))
                .then_some(p)
        })
        .collect::<Sites>();
    let fixed = before
        .iter()
        .filter_map(|(&p, i)| (wired.contains(i) || !legal.contains(&p)).then_some(p))
        .collect();
    let window = Window {
        effects: &effects,
        legal,
        fixed,
        tunnels: spans(b),
    };
    let mut sites = before.keys().copied().collect::<Sites>();
    let work = groups(cells, offsets);
    let Some(mut service) = Service::new(b, &work, plan, margin(job)) else {
        return 0;
    };
    let rows = super::allocation::production_rows(&work, cells, offsets, true, true);
    service.pool(rows, margin(job));
    window.improve(&mut sites, &mut service, 4);
    let changes = before
        .iter()
        .filter_map(|(p, &id)| (!sites.contains(p)).then_some(id))
        .collect::<Vec<_>>();
    for &id in &changes {
        for q in b.entities[id].tiles() {
            b.occ.remove(&q);
        }
    }
    let dest = sites.iter().filter(|p| !before.contains_key(p));
    for (&id, &p) in changes.iter().zip(dest) {
        b.entities[id].pos = p;
        for t in b.entities[id].tiles() {
            let old = b.occ.insert(t, id);
            debug_assert!(old.is_none());
        }
    }
    changes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_joint_bridge_counts_both_sides_and_can_be_reverted() {
        for d in [E, S] {
            let p = |n| P(2, 7).step(d, 3 * n);
            let original = (0..10)
                .filter(|&n| n != 4 && n != 5)
                .map(p)
                .collect::<Sites>();
            let mut after = original.clone();
            let edit = Move {
                remove: vec![p(8), p(9)],
                add: vec![p(4), p(5)],
            };
            let gain = edit.install(&mut after);
            assert_eq!(gain, 32);
            assert_eq!(crate::regularity::run_score(&after, 3).0, 64);
            edit.revert(&mut after);
            assert_eq!(after, original);
        }
    }

    #[test]
    fn shared_output_retains_the_surplus_supporting_its_slower_direct_chain() {
        let mut service = Service {
            machines: BTreeMap::from([(
                3,
                Machine {
                    row: 1,
                    hits: 2,
                    rate: vec![96., 103., 106.],
                },
            )]),
            total: vec![110., 106., 110., 96.],
            minimum: vec![103., 103., 103., 96.],
            demand: vec![100.; 4],
            pools: vec![],
        };
        let row = super::super::allocation::Row {
            lines: vec![vec![0, 1], vec![2, 3]],
            ceilings:vec![],
            branch: None,
        };
        service.pool(vec![row], 0.03);
        assert!(!service.accept(&BTreeMap::from([(3, -1)])));
        assert_eq!(service.machines[&3].hits, 2);
        assert_eq!(service.total[1], 106.);
    }

    #[test]
    fn clipped_contacts_cannot_pay_for_a_deficit_on_another_line() {
        let machine = |row, hits, rate| Machine { row, hits, rate };
        let mut limits = Service {
            machines: BTreeMap::from([
                (0, machine(0, 1, vec![2., 4., 6.])),
                (1, machine(0, 1, vec![2., 4., 4.])),
                (2, machine(1, 1, vec![2., 4., 6.])),
                (3, machine(0, 1, vec![2., 4., 6.])),
            ]),
            total: vec![12., 4.],
            minimum: vec![12., 4.],
            demand: vec![12., 4.],
            pools: Vec::new(),
        };
        for id in [1, 2, 4] {
            assert!(!limits.accept(&BTreeMap::from([(0, -1), (id, 1)])));
            assert_eq!(limits.machines[&0].hits, 1);
        }
        assert!(limits.accept(&BTreeMap::from([(0, -1), (3, 1)])));
        assert_eq!(limits.total, [12., 4.]);
    }
}

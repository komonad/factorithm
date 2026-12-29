//! Remove a transport-only boundary by solving the affected paths
//! together. A run is a chain of belts between physical contacts. Tier
//! changes inside a run do not pin it to the original surface tiles.
use super::*;
use crate::{plan::Job, router};

fn runs(b: &Board, y: i32) -> Option<(Contacts, Vec<Segment>)> {
    let mut shadow = b.clone();
    for e in &mut shadow.entities {
        if let Some(t) = BeltTier::by_name(&e.name) {
            e.name = if e.name == t.ground {
                TURBO.to_owned()
            } else if e.name == t.underground {
                BeltTier::ALL[0].underground.to_owned()
            } else {
                continue;
            };
        }
    }
    let mut contacts = Contacts::new(&shadow);
    for e in &b.entities {
        if e.name == LOAD && e.attrs["type"] == "input" {
            let p = e.pos.step(e.d, -1);
            contacts.fixed.insert(p);
            if let Some(&z) = contacts.mouths.get(&p) { contacts.fixed.insert(z); }
        }
    }
    let mut edge = b.occ.keys().filter(|p| p.1 == y).copied().collect::<BTreeSet<_>>();
    if edge.is_empty() || !contacts.fixed.is_disjoint(&edge) { return None; }
    let mut paths = Vec::new();
    for &pin in &contacts.roots {
        let Some(run) = Segment::trace(&shadow, &contacts, pin) else { continue };
        if run.freed.iter().any(|p| p.1 == y) {
            if run.start.next().1 == y || run.end.before().1 == y { return None; }
            for p in &run.freed { edge.remove(p); }
        }
        paths.push(run);
    }
    edge.is_empty().then_some((contacts, paths))
}

fn clear_row(
    b: &Board, job: &Job, y: i32, contacts: &Contacts, paths: &[Segment], band: i32,
) -> Option<Board> {
    let (lo, hi) = b.bounds();
    let size = hi - lo;
    crate::fabric::check_grid(size).ok()?;
    let index = |p: P| (p - lo).index(size.0);
    let point = |i: usize| P(i as i32 % size.0, i as i32 / size.0) + lo;
    let selected = paths.iter().filter(|r| {
        r.freed.iter().any(|p| (p.1 - y).abs() < band)
            && !r.freed.contains(&r.end.p)
    }).collect::<Vec<_>>();
    let mut free = BTreeSet::new();
    let mut req = router::Request {
        w: size.0 as usize, h: size.1 as usize, rounds: 96, seed: job.seed, compact: true,
        ..Default::default()
    };
    let tiers = crate::inserters::tiers();
    let major = tiers.primary();
    for r in &selected {
        if !r.freed.is_disjoint(&free) { return None; }
        free.extend(r.freed.iter().copied());
        // A secondary span is legal only where that tier was already
        // sufficient for the complete flow between the two contacts.
        let secondary = tiers.secondary().is_some() && r.freed.iter().any(|p| {
            b.get(*p).and_then(|e| BeltTier::by_name(&e.name))
                .is_some_and(|tier| tier.key != major.key)
        });
        req.nets.push(router::Net::Belt(index(r.start.p), r.start.d as usize,
            index(r.end.p), r.end.d as usize + usize::from(secondary) * 8));
    }
    for &p in b.occ.keys().chain(&contacts.fixed) {
        if !free.contains(&p) && (p - lo).inside(size) {
            req.blocked.insert(index(p));
        }
    }
    for row in lo.1..hi.1 {
        for x in [lo.0, hi.0 - 1] {
            req.blocked.insert(index(P(x, row)));
        }
    }
    for x in lo.0..hi.0 { req.blocked.insert(index(P(x, y))); }
    let cells = size.area() as usize;
    for t in &b.tunnels {
        if t.layer == 3 || free.contains(&t.a) { continue; }
        let layer = if t.layer == major.layer { 1 }
            else if tiers.secondary().is_some_and(|v| v.layer == t.layer) { 7 }
            else { continue };
        let offset = (layer + usize::from(t.d % 2)) * cells;
        for p in [t.a, t.b].into_iter().chain(t.inside()) {
            req.blocked.insert(index(p) + offset);
        }
    }
    // An unused output on a neighbouring belt must remain blocked.
    for e in &b.entities {
        for p in e.tiles().filter(|p| !free.contains(p) && feeds(b, *p, e.d)) {
            let next = p.step(e.d, 1);
            if (next - lo).inside(size) && b.get(next).is_none() {
                req.blocked.insert(index(next));
            }
        }
    }
    for r in &selected {
        if req.blocked.contains(index(r.start.next())) || req.blocked.contains(index(r.end.before())) {
            return None;
        }
    }
    let router::Solution::Routed { paths: routed, .. } = router::solve(req) else { return None };
    if selected.len() != routed.len() { return None; }
    let mut next = b.clone();
    next.remove_unwired(&free);
    next.tunnels.retain(|t| !free.contains(&t.a));
    for (run, route) in selected.into_iter().zip(routed) {
        for step in route {
            let a = point(step.from);
            let z = point(step.to);
            let d = match step.kind {
                0..=3 => step.kind,
                4..=7 => step.kind - 4,
                13..=16 => step.kind - 13,
                _ => return None,
            } as u8;
            if step.kind < 4 {
                let i = next.add(major.ground, a, d, serde_json::json!({})).ok()?;
                next.entities[i].cargo.extend(run.cargo.iter().cloned());
            } else {
                let kind = if step.kind < 8 { major } else { tiers.secondary()? };
                next.underground(a, z, d, kind.layer).ok()?;
                for p in [a, z] {
                    next.entities[next.occ[&p]].cargo.extend(run.cargo.iter().cloned());
                }
            }
        }
    }
    if next.occ.keys().any(|p| p.1 == y) || ports::curved_meter(&next).is_some() { return None; }
    next.open_spans().ok()?;
    next.check_belt_spans().ok()?;
    crate::import::check_edges(&next).ok()?;
    Some(next)
}

/// A second negotiation can move neighbours off contested tiles.
pub(crate) fn contract_row(b: &Board, job: &Job, north: bool) -> Option<Board> {
    let (lo, hi) = b.bounds();
    let y = if north { lo.1 } else { hi.1 - 1 };
    if b.occ.iter().any(|(p, &i)| p.1 == y && tier(&b.entities[i].name).is_none()) {
        return None;
    }
    let (set, paths) = runs(b, y)?;
    let mut n = 0;
    for band in [1, 2, 4] {
        let count = paths.iter().filter(|r| r.freed.iter().any(|p| (p.1 - y).abs() < band)).count();
        if count == n { continue; }
        n = count;
        if let Some(next) = clear_row(b, job, y, &set, &paths, band) {
            return Some(next);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn detour() -> Board {
        let mut b = Board::default();
        b.port(P(0, 2), "iron-plate", false).unwrap();
        b.port(P(12, 2), "iron-plate", true).unwrap();
        let path = [(P(1, 2), N), (P(1, 1), N)].into_iter()
            .chain((1..10).map(|x| (P(x, 0), E)))
            .chain([(P(10, 0), S), (P(10, 1), S), (P(10, 2), E), (P(11, 2), E)]);
        for (p, d) in path {
            let kind = if p.1 == 0 && (3..6).contains(&p.0) { EXPRESS } else { TURBO };
            b.add(kind, p, d, json!({})).unwrap();
            b.tag(p, "iron-plate");
        }
        b
    }

    #[test]
    fn a_grade_change_does_not_hold_a_free_boundary_in_place() {
        let b = detour();
        let job = Job::parse("{}").unwrap();
        let next = contract_row(&b, &job, true).unwrap();
        assert_eq!(b.ports, next.ports);
        assert!(next.occ.keys().all(|p| p.1 != 0));
        assert!(ports::curved_meter(&next).is_none());
        next.check_belt_spans().unwrap();
    }

    #[test]
    fn an_observed_run_pins_the_boundary() {
        let mut b = detour();
        let watch = b.occ[&P(1, 1)];
        b.entities[watch].attrs["control_behavior"] = json!({"circuit_read_hand_contents":true});
        assert!(contract_row(&b, &Job::parse("{}").unwrap(), true).is_none());
    }
}

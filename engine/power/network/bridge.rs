//! A disconnected cover identifies the consumers that need a new site.
//! A site either serves a missing load directly or bridges to its component.
use super::*;
use crate::fabric::access::Corridors;

fn rays(p: P, grid: &Grid) -> impl Iterator<Item = P> {
    let size = grid.spec.size;
    let limit = grid.spec.reach as i32;
    (size..=limit).flat_map(move |n| (0..4).map(move |d| p.step(d, n)))
}

type Neighborhood = (BTreeSet<P>, BTreeSet<P>, BTreeMap<P, (usize, usize)>);

fn neighbors(b: &Board, grid: &Grid, pads: &Pads, largest: &[bool]) -> Neighborhood {
    let served = pads
        .sites
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| largest[i].then_some(p))
        .collect::<BTreeSet<_>>();
    let existing = pads.sites.iter().copied().collect::<BTreeSet<_>>();
    let mut candidates = BTreeMap::new();
    for e in b.entities.iter().filter(|e| e.electrical()) {
        if grid.choices(e).any(|p| served.contains(&p)) {
            continue;
        }
        let mut direct = BTreeSet::new();
        let mut relays = BTreeSet::new();
        for p in grid.choices(e) {
            if existing.contains(&p) {
                relays.extend(rays(p, grid));
            } else {
                direct.insert(p);
            }
        }
        for p in &direct {
            let entry = candidates.entry(*p).or_insert((0, 0));
            entry.0 += 1;
        }
        for p in relays.difference(&direct) {
            let entry = candidates.entry(*p).or_insert((0, 0));
            entry.1 += 1;
        }
    }
    (served, existing, candidates)
}

fn openings(
    b: &Board,
    grid: &Grid,
    pads: &Pads,
    largest: &[bool],
    clear: &Clearance,
    paths: &Corridors,
) -> Vec<P> {
    let (served, existing, candidates) = neighbors(b, grid, pads, largest);
    let Some((lo, hi)) = b.production_bounds() else {
        return vec![];
    };
    let mut ranked = vec![];
    for (p, (loads, bridges)) in candidates {
        let mut shifted = 0;
        let mut extra = 0;
        if existing.contains(&p)
            || !square(p, grid.spec.size).all(|q| {
                if !(q - lo).inside(hi - lo) {
                    return false;
                }
                if b.get(q).is_none_or(|e| e.is_pole()) {
                    return true;
                }
                if paths.allows(q) {
                    shifted += 1;
                    return true;
                }
                extra += 1;
                clear.allows(q)
            })
            || shifted == 0
        {
            continue;
        }
        let count = rays(p, grid).filter(|p| served.contains(p)).count();
        if count == 0 {
            continue;
        }
        ranked.push((
            shifted + 2 * extra,
            Reverse(loads),
            Reverse(bridges),
            Reverse(count),
            p,
        ));
    }
    ranked.sort_unstable();
    ranked.into_iter().map(|v| v.4).collect()
}

/// A beacon can free a site without changing a recipe's installed speed.
/// Search the small assignment induced by the obstructing beacons together.
fn shift_beacons(
    b: &Board,
    pads: &Pads,
    largest: &[bool],
    grid: &Grid,
    clear: &Clearance,
) -> Vec<Vec<(usize, P)>> {
    if !b.entities.iter().any(|e| e.name == crate::board::BEACON) {
        return vec![];
    }
    let (served, existing, neighbors) = neighbors(b, grid, pads, largest);
    let Some((lo, hi)) = b.production_bounds() else {
        return vec![];
    };
    let options = crate::normalize::service_positions(b);
    let mut ranked = BTreeMap::new();
    for (p, (direct, bridges)) in neighbors {
        if existing.contains(&p) || !rays(p, grid).any(|q| served.contains(&q)) {
            continue;
        }
        let cuts = square(p, grid.spec.size).collect::<BTreeSet<_>>();
        let mut ids = BTreeSet::new();
        if !cuts.iter().all(|&q| {
            if !(q - lo).inside(hi - lo) {
                return false;
            }
            let Some(&id) = b.occ.get(&q) else {
                return true;
            };
            if options.contains_key(&id) {
                ids.insert(id);
                return true;
            }
            b.entities[id].is_pole() || clear.allows(q)
        }) || ids.is_empty()
        {
            continue;
        }
        let mut choices = vec![Vec::<(usize, P)>::new()];
        for &id in &ids {
            let mut proposals = vec![];
            for &q in &options[&id] {
                if square(q, 3).any(|t| {
                    cuts.contains(&t)
                        || !(t - lo).inside(hi - lo)
                        || b.occ.get(&t).is_some_and(|i| !ids.contains(i))
                }) {
                    continue;
                }
                for old in &choices {
                    if old
                        .iter()
                        .any(|&(_, z)| (z.0 - q.0).abs() < 3 && (z.1 - q.1).abs() < 3)
                    {
                        continue;
                    }
                    let mut row = old.clone();
                    row.push((id, q));
                    proposals.push(row);
                }
            }
            choices = proposals;
        }
        for moves in choices {
            let cost = moves
                .iter()
                .map(|&(id, q)| b.entities[id].pos.distance(q))
                .sum::<i32>();
            let value = (moves.len(), cost, Reverse(direct), Reverse(bridges));
            let rank = ranked.entry(moves).or_insert(value);
            *rank = (*rank).min(value);
        }
    }
    let mut order = ranked.into_iter().collect::<Vec<_>>();
    order.sort_by_key(|v| v.1);
    order.into_iter().map(|v| v.0).collect()
}

impl Build<'_> {
    pub(super) fn bridge(
        &self,
        b: &Board,
        pads: &Pads,
        clear: &Clearance,
        trials: &mut Trials,
    ) -> Option<Board> {
        let (_, missing, largest) = axial::coverage(pads);
        if missing == 0 {
            return None;
        }
        let shifts = shift_beacons(b, pads, &largest, self.grid, clear);
        trials.beacon_choices += shifts.len();
        for moves in shifts.into_iter().take(12) {
            let mut branch = b.clone();
            crate::normalize::apply_moves(&mut branch, &moves);
            let mut next = Clearance::salvage(&branch, None);
            next.detours(&branch);
            let Some(mut domain) =
                Pads::domain(&branch, self.grid, self.surface, Some(&next), true)
            else {
                continue;
            };
            domain.preference = Preference::new(self.job);
            trials.beacon_domains += 1;
            if let Some(board) = self.axial(&branch, &mut domain, Some(&next), true, trials) {
                return Some(board);
            }
        }
        let runs = Corridors::new(b)?;
        let candidates = openings(b, self.grid, pads, &largest, clear, &runs);
        trials.eligible += candidates.len();
        for p in candidates {
            let marks = square(p, self.grid.spec.size).collect();
            let Some(branch) = runs.avoid(&marks) else {
                continue;
            };
            trials.bypassed += 1;
            let mut next = Clearance::salvage(&branch, None);
            next.detours(&branch);
            if next.conflict(&marks).is_some() {
                continue;
            }
            let Some(mut domain) =
                Pads::domain(&branch, self.grid, self.surface, Some(&next), true)
            else {
                continue;
            };
            domain.preference = Preference::new(self.job);
            trials.domains += 1;
            if let Some(board) = self.axial(&branch, &mut domain, Some(&next), true, trials) {
                return Some(board);
            }
            if trials.domains >= 12 {
                break;
            }
        }
        None
    }
}

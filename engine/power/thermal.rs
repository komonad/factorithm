//! A power pad can displace interior heat pipes if every consumer still
//! has a contact after reconnecting the thermal network.
use super::{Board, Grid, P};
use crate::board::{square, HEAT, TOWER};
use crate::plan::Answer;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn fixed(b: &Board) -> BTreeSet<usize> {
    b.wires
        .iter()
        .flat_map(|[a, _, z, _]| [*a - 1, *z - 1])
        .chain(crate::heat::perimeter::fixed(b))
        .collect()
}

pub(super) fn reroute(b: &mut Board, size: P) -> Answer<()> {
    b.open_spans()?;
    crate::heat::grow(b, size, &[], &[])?;
    crate::heat::perimeter::bridge(b)?;
    b.check_belt_spans()
}

pub(super) fn relieve(b: &mut Board, size: P, grid: &Grid<'_>) -> Answer<bool> {
    if !b.entities.iter().any(|e| e.name == TOWER) {
        return Ok(false);
    }
    crate::progress::stage("校核变电站与供热通道");
    let mut count = 0;
    loop {
        let wired = fixed(b);
        let mut options = BTreeMap::<P, usize>::new();
        let mut missed = 0;
        let access = crate::heat::Access::new(b, size);
        let radius = access.radius(std::iter::empty());
        let mut harm = BTreeMap::new();
        let covered = b
            .entities
            .iter()
            .filter(|e| e.name == grid.name)
            .flat_map(|e| grid.serve(e.pos))
            .collect::<BTreeSet<_>>();
        for e in b.entities.iter().filter(|e| e.electrical()) {
            if e.tiles().any(|q| covered.contains(&q))
                || grid.choices(e).any(|p| {
                    super::free(b, size, p, grid.spec.size)
                        && *harm
                            .entry(p)
                            .or_insert_with(|| access.radius(square(p, grid.spec.size)))
                            <= radius
                })
            {
                continue;
            }
            missed += 1;
            for p in grid.choices(e) {
                if square(p, grid.spec.size).all(|q| {
                    (q - P(1, 1)).inside(size - P(2, 2))
                        && !b.reserved.contains(&q)
                        && !b.heat_clearance.contains(&q)
                        && b.occ
                            .get(&q)
                            .is_none_or(|&i| b.entities[i].name == HEAT && !wired.contains(&i))
                }) {
                    *options.entry(p).or_default() += 1;
                }
            }
        }
        if missed == 0 {
            return Ok(true);
        }
        if count >= 32 {
            return Ok(false);
        }
        let mut pads = options
            .into_iter()
            .map(|(p, n)| {
                let cuts = square(p, grid.spec.size)
                    .filter(|q| b.occ.contains_key(q))
                    .collect::<BTreeSet<_>>();
                (
                    access.radius(square(p, grid.spec.size)),
                    std::cmp::Reverse(n),
                    cuts.len(),
                    p,
                    cuts,
                )
            })
            .collect::<Vec<_>>();
        pads.sort_unstable();
        let Some(next) = pads.into_iter().take(32).find_map(|(_, _, _, at, cuts)| {
            let mut site = b.clone();
            site.remove_unwired(&cuts);
            grid.add_pole(&mut site, at).ok()?;
            reroute(&mut site, size).ok()?;
            Some(site)
        }) else {
            return Ok(false);
        };
        *b = next;
        count += 1;
    }
}

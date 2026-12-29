//! One connected cover for pole types with different footprints, supply
//! windows and wire reach. Doubled centers distinguish a station at a grid
//! intersection from a pole at the center of the neighboring tile.
use super::{outlet, square, Board, Grid, Job, Pads, Preference, P, POWER};
use crate::power::mixed::Site;
use std::collections::{BTreeMap, BTreeSet};

pub(in crate::power) fn solve(
    b: &Board,
    job: &Job,
    grids: [&Grid; 2],
    sites: &[Site],
    loads: usize,
    seed: &[Site],
) -> Option<Vec<Site>> {
    let bounds = b.bounds();
    let mut rows = vec![Vec::new(); loads];
    let mut occupants = BTreeMap::<P, Vec<usize>>::new();
    let mut ids = BTreeMap::new();
    let mut outside = Vec::new();
    let mut ranges = Vec::with_capacity(sites.len());
    for (i, site) in sites.iter().enumerate() {
        let grid = grids[usize::from(site.station)];
        ids.insert(site.center, i);
        ranges.push((2. * site.radius).powi(2) as i32);
        for &load in &site.loads {
            rows[load].push(i);
        }
        for p in square(site.pos, grid.spec.size) {
            occupants.entry(p).or_default().push(i);
        }
        if outlet(bounds, site.pos, grid.spec).is_some() {
            outside.push(i);
        }
    }
    if !b.entities.iter().any(|e| e.name == POWER) {
        rows.push(outside);
    }
    for t in b
        .tunnels
        .iter()
        .filter(|t| t.layer != 3 && !b.filters_lanes(t))
    {
        if t.inside().any(|p| b.occ.contains_key(&p)) {
            continue;
        }
        rows.push(
            t.inside()
                .flat_map(|p| occupants.get(&p).into_iter().flatten().copied())
                .collect(),
        );
    }
    let seed = seed
        .iter()
        .map(|s| ids.get(&s.center).copied())
        .collect::<Option<Vec<_>>>()?;
    let installed = seed.iter().copied().collect::<BTreeSet<_>>();
    for row in &mut rows {
        row.sort_unstable();
        row.dedup();
        if row.iter().all(|i| !installed.contains(i)) {
            return None;
        }
    }
    let mut overlaps = vec![Vec::new(); sites.len()];
    for group in occupants.values() {
        for &i in group {
            overlaps[i].extend_from_slice(group);
        }
    }
    for others in &mut overlaps {
        others.sort_unstable();
        others.dedup();
    }
    let (rows, covers) = Pads::reduce(rows, sites.len())?;
    let pads = Pads {
        preference: Preference::new(job),
        sites: sites.iter().map(|s| s.center).collect(),
        rows,
        covers,
        overlaps,
        initial: seed,
        range: 0,
        ranges,
        align: grids[0].align != "free",
        cost: vec![0; sites.len()],
    };
    let result = pads.solve()?;
    Some(result.iter().map(|p| sites[ids[p]].clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::network::{Cover, Network};

    #[test]
    fn the_shorter_reach_limits_a_mixed_edge() {
        let mut pads = Pads {
            preference: Preference::default(),
            sites: vec![P(1, 1), P(18, 2)],
            rows: vec![vec![0], vec![1]],
            covers: vec![vec![0], vec![1]],
            overlaps: vec![vec![0], vec![1]],
            initial: vec![0, 1],
            range: 0,
            ranges: vec![18 * 18, 36 * 36],
            align: false,
            cost: vec![0; 2],
        };
        let cover = Cover::new(&pads, &pads.initial);
        assert_eq!(Network::new(&pads, &cover).count, 1);
        pads.sites[1] = P(20, 2);
        assert_eq!(Network::new(&pads, &cover).count, 2);
        pads.ranges.swap(0, 1);
        assert_eq!(Network::new(&pads, &cover).count, 2);
    }
}

//! Parallel fluid processors. Choose which flow occupies each depth of the
//! header, then lift only one tap per connected socket group to the next row.
use super::*;
use std::collections::BTreeMap;

type Taps = BTreeMap<String, Vec<i32>>;

fn bridge(b: &mut Board, k: &str, a: P, z: P) -> Option<()> {
    if z.0 - a.0 <= 3 {
        for x in a.0 + 1..z.0 {
            b.pipe(P(x, a.1), k).ok()?;
        }
    } else {
        let u = a.step(E, 1);
        let v = z.step(W, 1);
        b.underground(u, v, E, 3).ok()?;
        for p in [u, v] {
            b.tag(p, k);
            b.pipes.entry(k.into()).or_default().push(p);
        }
    }
    Some(())
}

fn line(b: &mut Board, k: &str, y: i32, xs: &[i32]) -> Option<()> {
    for pair in xs.windows(2) {
        bridge(b, k, P(pair[0], y), P(pair[1], y))?;
    }
    Some(())
}

fn connect(
    b: &mut Board,
    edge: i32,
    d: u8,
    taps: &Taps,
    outer: bool,
    openings: Option<i32>,
) -> Option<()> {
    let mut options = Vec::new();
    for (trunk, xs) in taps {
        let mut next = b.clone();
        if line(&mut next, trunk, edge, xs).is_none() {
            continue;
        }
        let y = P(0, edge).step(d, 1).1;
        let mut branches = Taps::new();
        let mut lift = || -> Option<()> {
            for (k, starts) in taps {
                if k == trunk {
                    continue;
                }
                let mut i = 0;
                while i < starts.len() {
                    let first = starts[i];
                    let mut last = first;
                    i += 1;
                    while i < starts.len()
                        && starts[i] - last <= 3
                        && (last + 1..starts[i]).all(|x| next.get(P(x, edge)).is_none())
                    {
                        bridge(&mut next, k, P(last, edge), P(starts[i], edge))?;
                        last = starts[i];
                        i += 1;
                    }
                    let mut x = if outer { last } else { first };
                    if let Some(phase) = openings.filter(|_| first != last) {
                        if x.rem_euclid(3) == phase {
                            x = if outer { last - 1 } else { first + 1 };
                        }
                    }
                    next.pipe(P(x, y), k).ok()?;
                    branches.entry(k.clone()).or_default().push(x);
                }
            }
            Some(())
        };
        if lift().is_none() {
            continue;
        }
        if !branches.is_empty() && connect(&mut next, y, d, &branches, outer, openings).is_none() {
            continue;
        }
        if crate::fabric::check_fluids(&next, P::default()).is_err() {
            continue;
        }
        options.push(next);
    }
    *b = options
        .into_iter()
        .min_by_key(|v| (v.occ.len(), v.tunnels.len()))?;
    Some(())
}

pub(super) fn row(
    plan: &Plan,
    step: usize,
    n: usize,
    d: u8,
    mirror: bool,
    outer: bool,
) -> Option<Block> {
    interleaved(plan, step, n, d, mirror, outer, None)
}

/// A shared service row leaves at least one belt contact in each
/// three-tile machine face. The centre of a three-pipe tap must avoid
/// the centre of the receiving machine.
pub(super) fn interleaved(
    plan: &Plan,
    step: usize,
    n: usize,
    d: u8,
    mirror: bool,
    outer: bool,
    openings: Option<i32>,
) -> Option<Block> {
    let op = &plan.processes[step];
    let machine = &data().machines[&op.machine];
    let side = machine.size;
    let width = side * n as i32;
    if !(2..=64).contains(&n)
        || op.beacons
        || side % 2 == 0
        || width > crate::pipeline::LIMIT
        || !op
            .inputs
            .keys()
            .chain(op.outputs.keys())
            .all(|k| data().is_fluid(k))
    {
        return None;
    }
    let mut block = Block::new("fluid", step);
    let b = &mut block.cell.board;
    let centers = (0..n)
        .map(|i| P(side * i as i32 + side / 2, side / 2))
        .collect::<Vec<_>>();
    for (i, &p) in centers.iter().enumerate() {
        rows::oriented_machine(
            b,
            plan,
            step,
            p,
            d,
            machine.use_mirroring && (mirror ^ (i % 2 == 1)),
            true,
        )?;
    }
    let mut edges = [Taps::new(), Taps::new()];
    for (p, dir, k) in &b.faces {
        let face = match *dir {
            N if p.1 == -1 => 0,
            S if p.1 == side => 1,
            _ => return None,
        };
        edges[face].entry(k.clone()).or_default().push(p.0);
    }
    for (edge, (y, dir)) in edges.iter_mut().zip([(-1, N), (side, S)]) {
        if edge.is_empty() {
            continue;
        }
        if edge.len() > 4 {
            return None;
        }
        for xs in edge.values_mut() {
            xs.sort_unstable();
            xs.dedup();
        }
        connect(b, y, dir, edge, outer, openings.filter(|_| dir == S))?;
    }
    crate::pipeline::check(b, crate::pipeline::LIMIT).ok()?;
    block.cell.services.push(Service {
        step,
        required: op.runs_s,
        centers,
    });
    block.details = json!({"recipe":op.recipe,"headers":edges.map(|t|t.len()),"count":n});
    block.finish().ok()
}

pub(super) fn bank(plan: &Plan, step: usize, n: usize, variant: usize) -> Option<Block> {
    let d = if variant % 2 == 0 { S } else { N };
    for mirror in [variant / 2 % 2 == 1, variant / 2 % 2 == 0] {
        for outer in [variant / 4 % 2 == 1, variant / 4 % 2 == 0] {
            if let Some(block) = row(plan, step, n, d, mirror, outer) {
                return Some(block);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_inputs_three_products_use_five_header_rows() {
        let job = crate::plan::Job::parse(include_str!("../../examples/rocket-90.json")).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let step = plan
            .processes
            .iter()
            .position(|p| p.recipe == "advanced-oil-processing")
            .unwrap();
        for n in [3, 8, 9, 12, 15] {
            for (d, mirror, outer) in [
                (S, false, false),
                (S, true, true),
                (N, true, false),
                (N, false, true),
            ] {
                let cell = row(&plan, step, n, d, mirror, outer).unwrap().cell;
                assert_eq!(cell.size, P(n as i32 * 5, 10));
                let b = &cell.board;
                assert_eq!(b.pipes.len(), 5);
                let groups = crate::pipeline::headers(b).unwrap();
                for taps in b.terminals.values() {
                    assert!(
                        groups.iter().any(|g| taps.iter().all(|p| g.taps.contains(p))),
                        "{taps:?}"
                    );
                }
                let mut installed = Board::default();
                installed.append(b, P(3, 3) - cell.origin).unwrap();
                let size = cell.size + P(6, 6);
                let n = installed.occ.len();
                crate::fabric::route(&mut installed, size, &[], 0).unwrap();
                assert_eq!(installed.occ.len(), n);
            }
        }
    }
}

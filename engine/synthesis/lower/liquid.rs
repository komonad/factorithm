//! A line of fluid processors shares a discharge header. Each input keeps
//! its own primary socket and any overflow valve required by the recipe graph.
use super::*;

pub(super) fn bank(plan: &Plan, step: usize, n: usize, variant: usize) -> Option<Block> {
    let op = &plan.processes[step];
    let side = data().machines[&op.machine].size;
    if !(2..=64).contains(&n) || op.beacons || op.outputs.len() != 1 || side % 2 == 0 {
        return None;
    }
    let output = op.outputs.first_key_value()?.0;
    let span = side * n as i32;
    let mut proposals = Vec::new();
    for d in [N, S] {
        for mirrored in [false, true] {
            let mut block = Block::new("fluid", step);
            let b = &mut block.cell.board;
            let centers = (0..n)
                .map(|i| P(i as i32 * side + side / 2, 2 + side / 2))
                .collect::<Vec<_>>();
            if !centers.iter().enumerate().all(|(i, &p)| {
                rows::oriented_machine(b, plan, step, p, d, mirrored ^ (i % 2 == 1), true).is_some()
            }) {
                continue;
            }
            let Some(taps) = b.terminals.get(output) else {
                continue;
            };
            if taps.len() != n || !taps.iter().all(|q| q.1 == taps[0].1) {
                continue;
            }
            let y = taps[0].1;
            let lo = taps.iter().map(|p| p.0).min()?;
            let hi = taps.iter().map(|p| p.0).max()?;
            if (lo..=hi).any(|x| b.pipe(P(x, y), output).is_err())
                || crate::fabric::check_fluids(b, P(span, side + 4)).is_err()
            {
                continue;
            }
            block.cell.services.push(Service {
                step,
                required: op.runs_s,
                centers,
            });
            block.details = json!({"recipe":op.recipe,"manifold":output,"count":n});
            if let Ok(row) = block.finish() {
                proposals.push((hi - lo, row));
            }
        }
    }
    let min = proposals.iter().map(|p| p.0).min()?;
    proposals.retain(|p| p.0 == min);
    let selected = variant % proposals.len();
    Some(proposals.swap_remove(selected).1)
}

/// Fluid-only processes have no directed belt pins. Their relative order
/// can be fixed before the outer floor is priced, including when the product
/// of one bank is converted into a different fluid by the next one.
pub(super) fn arrange(
    mut cells: Vec<Block>,
    plan: &Plan,
    job: &Job,
    policy: &Policy,
) -> Vec<Block> {
    if cells.len() < 2
        || cells.len() > 24
        || !policy.shared
        || job.beacons
        || crate::inserters::allowed(STACK)
        || data().heating.contains(&plan.surface)
    {
        return cells;
    }
    let converts = |a: &Block, z: &Block| {
        let from = &plan.processes[a.cell.step];
        let to = &plan.processes[z.cell.step];
        from.outputs.keys().any(|k| to.inputs.contains_key(k))
    };
    let mut output = Vec::new();
    while let Some(seed) = cells.pop() {
        let mut links = vec![seed];
        let mut i = 0;
        while i < links.len() {
            for j in (0..cells.len()).rev() {
                if converts(&links[i], &cells[j]) || converts(&cells[j], &links[i]) {
                    links.push(cells.remove(j));
                }
            }
            i += 1;
        }
        links.sort_by_key(|b| std::cmp::Reverse(b.cell.size.0));
        if links.len() >= 2 {
            if let Some(group) = compact(&links, job, policy.variant) {
                output.push(group);
                continue;
            }
        }
        output.extend(links)
    }
    output
}

fn compact(banks: &[Block], job: &Job, variant: usize) -> Option<Block> {
    let leading = &banks[0].cell;
    let mut tail = (1..banks.len()).collect::<Vec<_>>();
    if !tail.is_empty() {
        let n = tail.len();
        tail.rotate_left((variant / 2) % n);
        if variant % 2 == 1 {
            tail.reverse();
        }
    }
    let joined = variant % 3 == 2;
    let pitch = 1;
    let w = |i: usize| banks[i].cell.size.0;
    let secondary = tail.iter().map(|&id| w(id) + pitch).sum::<i32>() - pitch;
    let mut sites = Vec::new();
    if joined {
        let cut = tail.len() / 2;
        tail.insert(cut, 0);
        let mut x = 0;
        for &idx in &tail {
            sites.push((idx, P(x, 0)));
            x += w(idx) + pitch;
        }
    } else {
        let span = leading.size.0.max(secondary);
        let h = tail.iter().map(|&i| banks[i].cell.size.1).max()?;
        let gutter = 3 + (variant % 2) as i32;
        let mut x = (span - secondary) / 2;
        for &i in &tail {
            sites.push((i, P(x, h - banks[i].cell.size.1)));
            x += w(i) + pitch;
        }
        sites.push((0, P((span - w(0)) / 2, h + gutter)));
    }
    let mut block = Block::new("fluid", leading.step);
    if joined && sites.len() <= 7 {
        block.banks = Some(
            sites
                .iter()
                .map(|&(id, _)| banks[id].cell.clone())
                .collect(),
        );
    }
    for (id, p) in sites {
        let cell = &banks[id].cell;
        let delta = p - cell.origin;
        block.cell.board.append(&cell.board, delta).ok()?;
        for service in &cell.services {
            block.cell.services.push(Service {
                step: service.step,
                required: service.required,
                centers: service.centers.iter().map(|&p| p + delta).collect(),
            });
        }
    }
    block.details = json!({"process_rows":banks.len()});
    let row = block.finish().ok()?;
    let size = row.cell.size;
    if job.max_depth.is_some_and(|w| size.0 + 4 > w)
        || job.max_interface.is_some_and(|h| size.1 + 2 > h)
        || size.0 > crate::pipeline::LIMIT
    {
        return None;
    }
    crate::fabric::check_fluids(&row.cell.board, size).ok()?;
    Some(row)
}

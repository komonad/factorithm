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

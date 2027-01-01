//! Shift the trailing part of a production floor toward its inputs.
//! A cell can pull its neighbours along when there is too little clear
//! track between them. The route search receives only the joint move.
use super::*;

/// Each pair of consecutive cells in a scan line bounds their relative
/// displacement. Keep a service tile wherever one is already present.
fn clearances(parts: &[Shape], dy: &[i32]) -> Option<Vec<(usize, usize, i32)>> {
    let mut rows = BTreeMap::<i32, Vec<(i32, usize)>>::new();
    for (i, block) in parts.iter().enumerate() {
        for &P(x, y) in &block.fixed {
            rows.entry(y + dy[i]).or_default().push((x, i));
        }
    }
    let mut limits = BTreeMap::new();
    for row in rows.values_mut() {
        row.sort_unstable();
        for pair in row.windows(2) {
            let [(a, left), (b, right)] = [pair[0], pair[1]];
            if left == right {
                continue;
            }
            if a == b {
                return None;
            }
            let slack = (b - a - 2).max(0);
            let limit = limits.entry((left, right)).or_insert(slack);
            *limit = (*limit).min(slack);
        }
    }
    Some(limits.into_iter().map(|((a, b), d)| (a, b, d)).collect())
}

struct Cut {
    shifts: Vec<P>,
    shrink: P,
}

fn sweep(parts: &[Shape], size: P, step: i32, budget: usize) -> Vec<Vec<Cut>> {
    if parts.len() < 2 || budget == 0 || step <= 0 || step >= size.0 - 2 {
        return vec![];
    }
    let Some(tallest) = parts.iter().map(|s| s.hi.1 - s.lo.1 + 1).max() else {
        return vec![];
    };
    // The tallest body sets a lower bound on the interface. A second
    // outline leaves one continuous track outside the production cells.
    let lower = tallest.max(size.1 - 2 * budget as i32);
    let Some((height, dy, limits)) = (lower..=size.1).find_map(|h| {
        let dy = parts
            .iter()
            .map(|s| (h - 1 - s.hi.1).min(0))
            .collect::<Vec<_>>();
        if parts.iter().zip(&dy).any(|(s, &v)| s.lo.1 + v < 0) {
            return None;
        }
        let limits = clearances(parts, &dy)?;
        Some((h, dy, limits))
    }) else {
        return vec![];
    };
    let mid = parts.iter().map(|s| s.lo.0 + s.hi.0).collect::<Vec<_>>();
    let cuts = mid.iter().copied().collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();
    let mut groups = vec![];
    for cut in cuts.into_iter().rev() {
        let mut moves = mid
            .iter()
            .map(|&x| if x >= cut { step } else { 0 })
            .collect::<Vec<_>>();
        // Relax to the least displacement satisfying every predecessor.
        // Each distance increases monotonically and never exceeds step.
        loop {
            let mut changed = false;
            for &(a, b, slack) in &limits {
                let required = moves[b] - slack;
                if required > moves[a] {
                    moves[a] = required;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if !moves.contains(&0) || parts.iter().zip(&moves).any(|(s, &dx)| s.lo.0 - dx < 1) {
            break;
        }
        if parts
            .iter()
            .zip(&moves)
            .any(|(s, &dx)| s.hi.0 - dx >= size.0 - step - 1)
            || !seen.insert(moves.clone())
        {
            continue;
        }
        let shifts = moves
            .iter()
            .zip(&dy)
            .map(|(&x, &y)| P(-x, y))
            .collect::<Vec<_>>();
        groups.push(
            (height..=size.1.min(height + 1))
                .map(|h| Cut {
                    shifts: shifts.clone(),
                    shrink: P(step, size.1 - h),
                })
                .collect(),
        );
        if groups.len() > budget {
            break;
        }
    }
    if groups.is_empty() && height < size.1 {
        groups.push(vec![Cut {
            shifts: dy.into_iter().map(|y| P(0, y)).collect(),
            shrink: P(0, size.1 - height),
        }]);
    }
    groups
}

pub(crate) fn seams(
    job: &Job,
    plan: &Plan,
    trial: usize,
    round: usize,
    steps: usize,
) -> Answer<Vec<Vec<Job>>> {
    let mut graph = crate::synthesis::lower(job, plan, trial)?;
    adaptive::apply(job, &mut graph)?;
    let frame = Outline::prepare(job, plan, &mut graph, trial)?;
    let settings = Settings::new(job, plan, &graph, trial)?;
    let (size, at) = frame.arrange(job, plan, &mut graph, &settings)?;
    let parts = frame
        .order
        .iter()
        .map(|&id| Shape::new(&graph.blocks[id].cell, at[id]))
        .collect::<Option<Vec<_>>>()
        .ok_or("生产单元没有可用的占地")?;
    let budget = steps.clamp(1, MOTION as usize);
    let depth = 1 + (round % budget) as i32;
    Ok(sweep(&parts, size, depth, budget)
        .into_iter()
        .map(|group| {
            group
                .into_iter()
                .map(|change| {
                    let mut next = job.clone();
                    next.floor.insert(
                        "refit".into(),
                        refit_value(&frame.order, &change.shifts, change.shrink),
                    );
                    next
                })
                .collect()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::super::tests::pad;
    use super::*;

    #[test]
    fn neighbours_move_only_after_exhausting_the_clearance() {
        let b = [
            pad(P(2, 1), P(4, 5)),
            pad(P(8, 2), P(10, 4)),
            pad(P(13, 3), P(16, 5)),
        ];
        let groups = sweep(&b, P(20, 7), 2, 2);
        assert_eq!(groups[0][0].shifts, [P(0, -1), P(-1, 0), P(-2, -1)]);
        assert_eq!(groups[0][0].shrink, P(2, 2));
        assert_eq!(groups[0][1].shrink, P(2, 1));
        assert_eq!(groups[0][0].shifts, groups[0][1].shifts);
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn retain_enough_height_to_separate_rows_and_protect_the_input() {
        let stacked = [pad(P(4, 0), P(8, 2)), pad(P(6, 4), P(7, 6))];
        let options = sweep(&stacked, P(16, 7), 1, 2);
        assert_eq!(options[0][0].shrink.1, 1);
        assert_eq!(options[0][0].shifts[1].1, -1);
        let pinned = [pad(P(1, 0), P(3, 4)), pad(P(5, 0), P(7, 4))];
        assert!(sweep(&pinned, P(10, 5), 1, 2).is_empty());
        let slim = sweep(&pinned, P(10, 7), 1, 2);
        assert_eq!(slim[0][0].shrink, P(0, 2));
    }
}

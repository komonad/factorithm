//! A sequence-pair search changes the decomposition as well as the
//! orientation of every row. Keep independent projected footprints around
//! the requested boundary, then route them under the original conditions.
use super::*;
use crate::board::{dimensions, BEACON, N, P};

fn miss(size: P, job: &Job) -> (i32, i32) {
    let x = job.max_depth.map_or(0, |v| (size.0 - v).max(0));
    let y = job.max_interface.map_or(0, |v| (size.1 - v).max(0));
    (x.max(y), x + y)
}

pub(super) fn candidates(base: &Job, demand: &Plan, trial: usize) -> Vec<(Job, P, i32)> {
    let mut estimates = BTreeMap::new();
    // A row and its two beacon margins define the interval in which
    // the number of fits can change by one. A new row can be vertical.
    let side = demand
        .processes
        .iter()
        .map(|op| data().machines[&op.machine].size)
        .max()
        .unwrap_or(1);
    let margin = if base.beacons {
        dimensions(BEACON, N).0
    } else {
        1
    };
    let pitch = side + 2 * margin;
    for (depth, cap, key) in [
        (true, base.max_depth, "max_depth"),
        (false, base.max_interface, "max_interface_width"),
    ] {
        let Some(cap) = cap else {
            continue;
        };
        for step in 1..=pitch {
            for ceiling in [cap.saturating_add(step), cap.saturating_sub(step)] {
                if ceiling < side || ceiling == cap {
                    continue;
                }
                let mut guide = base.clone();
                if depth {
                    guide.max_depth = Some(ceiling);
                } else {
                    guide.max_interface = Some(ceiling);
                }
                guide.constraints.insert(key.into(), json!(ceiling));
                let Ok((mut config, Some(frame))) = proposed_frame(&guide, demand, trial) else {
                    continue;
                };
                config.constraints = base.constraints.clone();
                config.max_depth = base.max_depth;
                config.max_interface = base.max_interface;
                let score = (
                    miss(frame, base),
                    i64::from(frame.0) * i64::from(frame.1),
                    step,
                );
                let entry = estimates.entry(frame).or_insert_with(Vec::new);
                if entry.iter().any(|(_, old, _): &(_, Job, _)| {
                    old.floor == config.floor
                        && old.design == config.design
                        && old.allocation == config.allocation
                }) {
                    continue;
                }
                entry.push((score, config, ceiling));
            }
        }
    }
    let mut sorted = Vec::new();
    for (size, mut entries) in estimates {
        entries.sort_by_key(|e| e.0);
        for (index, (rank, cfg, guide)) in entries.into_iter().enumerate() {
            sorted.push(((rank.0, index, rank.1, rank.2), cfg, size, guide));
        }
    }
    sorted.sort_by_key(|e| e.0);
    sorted
        .into_iter()
        .map(|(_, cfg, size, guide)| (cfg, size, guide))
        .collect()
}

pub(crate) fn frontier(base: &Job, demand: &Plan, trial: usize) -> Vec<(Job, P, i32)> {
    let budget = base.joint_search_steps.unwrap_or(6);
    if budget == 0 {
        return Vec::new();
    }
    let mut rows = candidates(base, demand, trial);
    rows.truncate(budget);
    rows
}

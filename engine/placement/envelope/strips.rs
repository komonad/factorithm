//! A service strip can disappear when fluid taps and power are free to
//! reconnect. Retain the production contacts, then solve both networks.
use super::*;

fn gap(b: &Board, axis: Axis) -> bool {
    let (lo, hi) = b.bounds();
    let mut lines = (axis.along(lo) + 1..axis.along(hi) - 1).collect::<BTreeSet<_>>();
    for e in &b.entities {
        if e.is_pole()
            || e.external()
            || e.name == POWER
            || matches!(e.name.as_str(), "pipe" | "pipe-to-ground")
            || e.name.ends_with("transport-belt")
        {
            continue;
        }
        for q in e.tiles() {
            lines.remove(&axis.along(q));
        }
    }
    !lines.is_empty()
}

fn reroute(b: &Board, job: &Job, plan: &Plan, axis: Axis) -> Option<Board> {
    let mut loose = crate::power::without_service_grid(b)?;
    crate::pipeline::disconnect(&mut loose)?;
    let mut placed = model::translate(job, &loose, axis, 3, false)?;
    if placed.bounds().1 - placed.bounds().0 == loose.bounds().1 - loose.bounds().0 {
        return None;
    }
    let line = placed.clone();
    if axis == Axis::Y {
        for _ in 0..2 {
            let Some(shrink) = model::translate(job, &placed, Axis::X, 3, false) else {
                break;
            };
            if (shrink.bounds().1 - shrink.bounds().0).0
                >= (placed.bounds().1 - placed.bounds().0).0
            {
                break;
            }
            placed = shrink;
        }
    }
    if let Some(routed) = connect(&placed, job, plan) {
        return Some(routed);
    }
    if placed.bounds() != line.bounds() {
        return connect(&line, job, plan);
    }
    None
}

pub(super) fn connect(placed: &Board, job: &Job, plan: &Plan) -> Option<Board> {
    let (lo, hi) = placed.bounds();
    let mut draft = Board::default();
    draft.append(placed, P(0, 0) - lo).ok()?;
    let size = hi - lo;
    draft.reserved.retain(|p| p.inside(size));
    draft.hands.clear();
    draft.tails.clear();
    if let Some(header) = crate::pipeline::parallel(&draft) {
        draft = header;
    } else {
        crate::fabric::negotiated(&mut draft, size, &[], job.seed, &BTreeMap::new(), job).ok()?;
    }
    draft.open_spans().ok()?;
    crate::normalize::pipes::compact(&mut draft, job);
    crate::fabric::check_fluids(&draft, size).ok()?;
    crate::pipeline::check(&draft, crate::pipeline::LIMIT).ok()?;
    crate::power::supply_moves(&draft, job, &plan.surface)
}

pub(crate) fn compress(job: &Job, plan: &Plan, result: &mut Candidate) {
    if job.joint_compaction == Some(false)
        || result.b.pipes.is_empty()
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
        || !result.b.heat_clearance.is_empty()
    {
        return;
    }
    for axis in [Axis::Y, Axis::X] {
        if !gap(&result.b, axis) {
            continue;
        }
        let Some(b) = reroute(&result.b, job, plan, axis) else {
            continue;
        };
        let old = &result.metrics;
        let mut new = report::estimate(&b, job, plan, &result.heating);
        if new["area"].as_u64() >= old["area"].as_u64()
            || new["routing_tiles"].as_u64() > old["routing_tiles"].as_u64()
            || new["direct"] != old["direct"]
        {
            continue;
        }
        let mut candidate = Candidate {
            b,
            ..result.clone()
        };
        if let (Some(row), Some(fields)) = (candidate.metrics.as_object_mut(), new.as_object_mut())
        {
            row.append(fields);
        }
        if candidate.check(job, plan).is_ok()
            && crate::search::select_metrics(job, &[old, &candidate.metrics]).ok() == Some(Some(1))
        {
            *result = candidate;
        }
    }
}

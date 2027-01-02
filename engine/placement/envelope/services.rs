//! Treat heat and power as separate placement constraints.
use super::*;
use crate::{heat, plan::Answer, power, solver::Components};

/// Thermal edges use orthogonal neighbours. A warm contact may move along
/// any edge or corner of the recipient. A tower only conducts at its sockets.
pub(super) fn thermal(
    b: &Board,
    axis: Axis,
    uf: &mut Components,
    seams: &mut BTreeMap<(usize, usize), usize>,
    avoid: &mut Vec<(usize, usize, i32)>,
) -> Option<()> {
    let along = if axis == Axis::X { E } else { S };
    for (i, e) in b.entities.iter().enumerate() {
        if e.name == HEAT {
            for d in [E, S] {
                let Some(&j) = b.occ.get(&e.pos.step(d, 1)) else {
                    continue;
                };
                if b.entities[j].name != HEAT {
                    continue;
                }
                if d == along {
                    seams.insert((i, j), i);
                } else {
                    uf.join(i, j);
                }
            }
        } else if e.name == TOWER {
            for (dx, dy, _) in crate::geometry::heating_sockets() {
                if let Some(&j) = b.occ.get(&(e.pos + P(dx, dy))) {
                    if matches!(b.entities[j].name.as_str(), HEAT | TOWER) {
                        uf.join(i, j);
                    }
                }
            }
        } else if data().heat_watts.get(&e.name).is_some_and(|&x| x > 0.) {
            let width = axis.along(e.size);
            let start = axis.along(e.pos) - width / 2 - 1;
            let (left, right, j) = e
                .contact()
                .filter_map(|p| {
                    let &j = b.occ.get(&p)?;
                    let t = &b.entities[j];
                    if !matches!(t.name.as_str(), HEAT | TOWER) {
                        return None;
                    }
                    let span = axis.along(t.size);
                    let x = axis.along(t.pos) - span / 2 - start;
                    Some((x + span - 1, width + 1 - x, j))
                })
                .max_by_key(|&(lo, hi, j)| (lo.min(hi), std::cmp::Reverse(b.entities[j].pos)))?;
            avoid.push((i, j, left));
            avoid.push((j, i, right));
        }
    }
    Some(())
}

fn core(b: &Board) -> Answer<Board> {
    let mut free = power::without_service_grid(b).ok_or("供电网络包含信号线")?;
    free.reserved.clear();
    free.finish_spans()?;
    Ok(free)
}

fn finish(job: &Job, plan: &Plan, source: &Candidate, draft: &Board) -> Answer<Candidate> {
    let (lo, hi) = draft.bounds();
    let size = hi - lo;
    let mut b = Board::default();
    b.append(draft, P::default() - lo)?;
    heat::connect(&mut b, job)?;
    power::install(&mut b, size, job, &plan.surface)?;
    b.finish_spans()?;
    heat::compact_belts(&mut b)?;
    let heating = if source.heating["self_fueled"] == true {
        heat::self_fueled::finish(&mut b)?
    } else {
        heat::finish(&mut b)?
    };
    b.check_belt_spans()?;
    plan.belts.allowed.check(&b)?;
    crate::import::check_edges(&b)?;
    crate::pipeline::check(&b, crate::pipeline::LIMIT)?;
    let mut metrics = source.metrics.clone();
    if let (Some(n), Some(m)) = (
        metrics.as_object_mut(),
        report::estimate(&b, job, plan, &heating).as_object_mut(),
    ) {
        n.append(m);
    }
    let next = Candidate {
        b,
        metrics,
        heating,
        ..source.clone()
    };
    next.check_step(source, job, plan)?;
    Ok(next)
}

pub(crate) fn embed(job: &Job, plan: &Plan, result: &mut Candidate) {
    let Ok(source) = core(&result.b) else {
        return;
    };
    for axis in [Axis::X, Axis::Y] {
        let mut draft = source.clone();
        let mut changed = false;
        for index in 0..4 {
            let dir = if index % 2 == 0 {
                axis
            } else if axis == Axis::X {
                Axis::Y
            } else {
                Axis::X
            };
            let Some(next) = model::release(job, &draft, dir, 3) else {
                continue;
            };
            draft = next;
            changed = true;
        }
        if changed {
            let next = finish(job, plan, result, &draft);
            if let Ok(value) = next {
                if crate::search::select_metrics(job, &[&result.metrics, &value.metrics])
                    == Ok(Some(1))
                {
                    *result = value;
                }
            }
        }
    }
}

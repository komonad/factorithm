//! Choose a pose and an exposed member of each fluid box together. A
//! common mouth shared by neighbours is a single routing terminal.
use super::pack::Floor;
use super::*;
use crate::geometry::{oriented_sockets, Socket};

#[derive(Clone)]
struct Pose {
    turns: u8,
    mirror: bool,
    sockets: Vec<(P, Socket)>,
}

fn open(b: &Board, span: P, p: P) -> bool {
    p.0 > 0 && p.0 < span.0 - 1 && p.inside(span) && b.get(p).is_none()
}

type Terminal = (P, u8, String);

fn pins(
    b: &Board,
    span: P,
    sockets: &[(P, Socket)],
    stage: usize,
    spread: bool,
) -> Option<(i32, Vec<Terminal>)> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (p, s) in sockets {
        if b.openings.get(p).is_some_and(|k| *k != s.fluid) {
            return None;
        }
        let group = groups.entry((&s.fluid, s.inlet)).or_default();
        let present = b.pipes.get(&s.fluid).is_some_and(|v| v.contains(p));
        if !present && !open(b, span, *p) {
            continue;
        }
        let mut exits = 0;
        let mut shared = false;
        for q in p.neighbors() {
            if let Some(e) = b.get(q).filter(|e| e.name == "pipe" || e.name == FLUID) {
                if !e.cargo.contains(&s.fluid) {
                    return None;
                }
                shared = true;
            } else if open(b, span, q) {
                exits += 1;
            }
        }
        if exits == 0 && !shared && !present {
            continue;
        }
        let distance = b
            .pipes
            .get(&s.fluid)
            .and_then(|ps| ps.iter().map(|q| p.distance(*q)).min())
            .unwrap_or(if stage.is_multiple_of(2) { p.0 } else { 0 });
        let bonus = if present {
            40
        } else if shared {
            20
        } else {
            0
        };
        // Distinct fluids leaving a repeated face compete for the same
        // channel. Prefer consistent opposite edges across the whole row.
        let balance = if spread && s.direction % 2 == 1 {
            let upper = stage.is_multiple_of(2) == s.inlet;
            if (s.dy < 0) == upper && s.dy != 0 {
                -12
            } else {
                0
            }
        } else {
            0
        };
        let score = distance - 3 * exits - bonus
            + balance
            + i32::from(!s.primary && stage.is_multiple_of(3));
        group.push((score, *p, s.direction, s.fluid.clone()));
    }
    let mut cost = 0;
    let mut chosen = vec![];
    for mut slots in groups.into_values() {
        slots.sort_unstable();
        let (penalty, p, d, k) = slots.first()?.clone();
        cost += penalty;
        chosen.push((p, d, k));
    }
    Some((cost, chosen))
}

fn poses(op: &crate::plan::Process, p: P) -> Answer<Vec<Pose>> {
    let mut results = Vec::new();
    for d in [N, E, S, W] {
        for mirror in [false, true] {
            let sockets = oriented_sockets(&op.machine, &op.recipe, d, mirror)?
                .into_iter()
                .map(|s| (p + P(s.dx, s.dy), s))
                .collect::<Vec<_>>();
            if !results.iter().any(|v: &Pose| v.sockets == sockets) {
                results.push(Pose {
                    turns: d,
                    mirror,
                    sockets,
                });
            }
        }
    }
    Ok(results)
}

fn connect_row(
    model: &Model<'_>,
    f: &Floor<'_>,
    b: &mut Board,
    i: usize,
    stage: usize,
) -> Answer<()> {
    let row = &model.rows[i];
    let Site::Process(index) = row.site else {
        return Ok(());
    };
    let op = &model.plan.processes[index];
    let mut pool = Vec::new();
    for j in 0..row.count {
        let (p, _) = f.bank(i, j);
        pool.push((p, poses(op, p)?));
    }
    let mut options = Vec::new();
    let n = pool[0].1.len();
    // Both a constant orientation and every alternating orientation are
    // legal periods. Overlapping, incompatible fluid boxes remove a period.
    for first in 0..n {
        for second in 0..if row.count == 1 { 1 } else { n } {
            let mut trial = Board::default();
            let mut selected = vec![];
            let mut cost = 0;
            let mut fit = true;
            for (rank, (_, domain)) in pool.iter().enumerate() {
                let pose = &domain[if rank % 2 == 0 { first } else { second }];
                let Some((score, choice)) = pins(
                    b,
                    f.span,
                    &pose.sockets,
                    stage,
                    row.count > 1 && row.fluids.len() > 1,
                ) else {
                    fit = false;
                    break;
                };
                for (p, s) in &pose.sockets {
                    if trial
                        .openings
                        .insert(*p, s.fluid.clone())
                        .is_some_and(|k| k != s.fluid)
                    {
                        fit = false;
                        break;
                    }
                }
                cost += score;
                for (p, _, k) in &choice {
                    let set = trial.pipes.entry(k.clone()).or_default();
                    if set.contains(p) {
                        cost -= 50;
                    }
                    set.push(*p);
                }
                selected.push(choice);
                if !fit {
                    break;
                }
            }
            if fit {
                options.push((cost, first, second, selected));
            }
        }
    }
    options.sort_unstable_by_key(|v| v.0);
    if options.is_empty() {
        return Err(format!("{} 没有共同可用的流体接触面", op.recipe));
    }
    let rank = if stage > 0 {
        (stage >> (i % 4)) % options.len().min(3)
    } else {
        0
    };
    let (_, first, second, selected) = options.swap_remove(rank);
    for (j, ((p, domain), choices)) in pool.into_iter().zip(selected).enumerate() {
        let pose = &domain[if j % 2 == 0 { first } else { second }];
        let e = &mut b.entities[b.occ[&p]];
        e.d = pose.turns;
        if pose.mirror {
            e.attrs["mirror"] = json!(true);
        }
        for (p, s) in &pose.sockets {
            b.openings.insert(*p, s.fluid.clone());
        }
        for (p, d, k) in choices {
            b.pipe(p, &k)?;
            b.faces.push((p, d, k));
        }
    }
    Ok(())
}

pub(super) fn assign(model: &Model<'_>, f: &Floor<'_>, b: &mut Board, stage: usize) -> Answer<()> {
    let mut rows = model
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.fluids.is_empty())
        .collect::<Vec<_>>();
    rows.sort_by_key(|(i, r)| {
        (
            std::cmp::Reverse(r.count),
            std::cmp::Reverse(r.fluids.len()),
            *i,
        )
    });
    for (i, _) in rows {
        connect_row(model, f, b, i, stage)?;
    }
    let mut supply = vec![];
    for key in model.plan.inputs_s.keys().filter(|k| data().is_fluid(k)) {
        let target = b
            .pipes
            .get(key)
            .and_then(|ps| ps.iter().min_by_key(|p| p.0))
            .ok_or("流体缺少输入端")?;
        supply.push((*target, key));
    }
    supply.sort_unstable();
    for (p, k) in supply {
        let entrance = (0..f.span.1)
            .map(|y| P(0, y))
            .filter(|&q| {
                b.get(q).is_none()
                    && !q.neighbors().iter().any(|v| {
                        b.get(*v).is_some_and(|e| {
                            e.name == FLUID || (e.name == "pipe" && !e.cargo.contains(k))
                        })
                    })
                    && b.get(q.step(E, 1))
                        .is_none_or(|e| e.name == "pipe" && e.cargo.contains(k))
            })
            .min_by_key(|q| q.distance(p))
            .ok_or("流体接入位置不足")?;
        b.port(entrance, k, false)?;
    }
    Ok(())
}

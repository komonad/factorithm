//! A pair of facing machine fronts may be separated by two independent
//! beacon strips. Reopen their relative positions after routing exposes
//! the actual consumers and reserve room for one common strip.
use super::{mount, Answer, Job, Outline, Placement, Plan, Settings, Topology, P};
use crate::{board::Board, synthesis, towers::sharing::Band};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

fn moves(band: &Band, owner: &BTreeMap<P, usize>) -> Option<Vec<Vec<(usize, i32, i32)>>> {
    let side = |positions: &BTreeSet<P>| {
        positions
            .iter()
            .map(|p| owner.get(p).copied())
            .collect::<Option<BTreeSet<_>>>()
    };
    let sides = [side(&band.clients[0])?, side(&band.clients[1])?];
    if !sides[0].is_disjoint(&sides[1]) {
        return None;
    }
    let mut out = Vec::new();
    // Reduce the pitch by one beacon. A lateral nudge lets a feed pass
    // a fixed inserter or reassociates a beacon with the adjacent slot.
    for span in [[3, 0], [0, -3], [2, -1], [1, -2]] {
        for shift in [0, 1, -1, 2, -2] {
            let mut change = Vec::new();
            for (i, &step) in span.iter().enumerate() {
                if step == 0 {
                    continue;
                }
                let P(dx, dy) = band
                    .axis
                    .point(if i == 0 || span[0] == 0 { shift } else { 0 }, step);
                change.extend(sides[i].iter().map(|&k| (k, dx, dy)));
            }
            out.push(change);
        }
    }
    Some(out)
}

fn open(p: &Placement) -> bool {
    let blocked = |q: P| {
        !q.inside(p.size)
            || p.b.reserved.contains(&q)
            || p.b.get(q).is_some_and(|e| !e.name.ends_with("inserter"))
    };
    p.links.iter().all(|link| {
        let (a, z) = (link.from, link.to);
        a.next() == z.p
            || !blocked(a.next())
                && (z.arrivals != 0
                    || p.b
                        .get(z.p)
                        .is_some_and(|e| e.d == z.d && e.name.ends_with("transport-belt"))
                    || !blocked(z.before()))
    })
}

pub(crate) fn proposal(job: &Job, plan: &Plan, trial: usize, board: &Board) -> Answer<Option<Job>> {
    let bands = crate::towers::sharing::on_board(board);
    if bands.is_empty() {
        return Ok(None);
    }
    let mut graph = synthesis::lower(job, plan, trial)?;
    crate::discharge::stage(&mut graph, job, plan)?;
    super::adaptive::apply(job, &mut graph)?;
    let frame = Outline::prepare(job, plan, &mut graph, trial)?;
    let settings = Settings::new(job, plan, &graph, trial)?;
    let mut topology = Topology::new(&graph)?;
    topology.shelves.clone_from(&frame.order);
    let (_, offsets) = frame.positions(&topology, job, plan, &settings)?;
    let mut owner = BTreeMap::new();
    for &id in &frame.order {
        for machine in graph.blocks[id]
            .cell
            .board
            .entities
            .iter()
            .filter(|e| !e.recipe.is_empty())
        {
            let p = machine.pos + offsets[id];
            if board
                .get(p)
                .is_some_and(|e| e.pos == p && e.recipe == machine.recipe)
            {
                owner.insert(p, id);
            }
        }
    }
    let mut candidate = job.clone();
    // Sharing ties several independent consumers to the same sites. Leave
    // extra allocation headroom for the links that will cross the new gap.
    let margin = job
        .allocation
        .get("margin")
        .and_then(|v| v.as_f64())
        .unwrap_or_default()
        .max(0.02);
    candidate.allocation.insert("margin".into(), json!(margin));
    let mut budget = 16;
    for band in &bands {
        let Some(options) = moves(band, &owner) else {
            continue;
        };
        for shifts in options {
            if budget == 0 {
                return Ok(None);
            }
            budget -= 1;
            candidate
                .floor
                .insert("refit".into(), json!({"moves":shifts}));
            let mut placed = graph.clone();
            let Ok(p) = mount(&candidate, plan, &mut placed, trial, &frame) else {
                continue;
            };
            if !open(&p) {
                continue;
            }
            if crate::towers::estimated_coverage(&candidate, plan, trial, &placed, &p)
                >= 1. - crate::plan::EPS
            {
                return Ok(Some(candidate));
            }
        }
    }
    Ok(None)
}

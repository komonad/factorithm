//! Allocate idle powered sites to production groups fed by a stochastic
//! network. A single placement can contribute to several deficits. Count
//! only marginal throughput below the reserve for each recipient.
use super::*;

#[derive(Clone, Copy, Default)]
struct Load {
    need: f64,
    speed: f64,
}
impl Load {
    fn benefit(&self, delta: f64) -> f64 {
        if self.need <= EPS {
            return 0.;
        }
        (self.need - self.speed).max(0.).min(delta.max(0.)) / self.need
    }
}

pub(super) fn share(
    job: &Job,
    plan: &Plan,
    candidate: &mut crate::report::Candidate,
) -> Answer<usize> {
    if !job.beacons
        || !job.expected
        || !job.recycle_overflow
        || job.floor.get("recovery_pack").is_none_or(|v| v != true)
    {
        return Ok(0);
    }
    let net = Network::new(plan)?;
    // A flight is a natural replenishment interval for a batch consumer.
    // Use the same finite-window yield model as the collector allocator.
    let mut window = job.seconds.max(1) as u64;
    for n in &plan.nodes {
        if n.role == "sink" && n.details.get("cargo").is_some() {
            if let Some(t) = n.details["minimum_launch_ticks"]
                .as_f64()
                .filter(|v| *v > 0.)
            {
                window = window.min((t / 60.).ceil() as u64);
            }
        }
    }
    let margin = job
        .floor
        .get("recovery_reserve")
        .and_then(|v| v.as_f64())
        .unwrap_or_else(|| {
            net.reserve_fraction(window)
                .min(0.5)
                .max(crate::towers::margin(job))
        });
    if margin <= EPS {
        return Ok(0);
    }
    let ops = net
        .factory
        .processes
        .iter()
        .filter(|p| p.beacons && p.runs_s > EPS)
        .collect::<Vec<_>>();
    let mut by_recipe = BTreeMap::new();
    for (i, op) in ops.iter().enumerate() {
        by_recipe.insert(&op.recipe, i);
    }
    let mut load = ops
        .iter()
        .map(|op| Load {
            need: op.runs_s * (1. + margin),
            speed: 0.,
        })
        .collect::<Vec<_>>();
    let mut board = candidate.b.clone();
    let mut ids = BTreeMap::new();
    let mut protected = board.reserved.clone();
    let mut anchors = BTreeSet::new();
    for (j, e) in board.entities.iter().enumerate() {
        if e.name == BEACON {
            anchors.insert(e.pos);
        }
        if let Some(s) = e.stroke() {
            protected.extend([s.pickup.tile, s.drop.tile]);
        }
        if let Some(s) = e.ejection() {
            protected.insert(s.tile);
        }
        let Some(&i) = by_recipe.get(&e.recipe) else {
            continue;
        };
        if e.name != ops[i].machine {
            continue;
        }
        let speed = crate::towers::commissioned_capacity(&board, ops[i], e.pos);
        load[i].speed += speed;
        ids.insert(j, (i, e.pos));
    }
    if load.iter().all(|l| l.speed + EPS >= l.need) {
        return Ok(0);
    }
    let (lo, hi) = board.bounds();
    let before = load.clone();
    let mut options = Vec::new();
    for (p, f) in crate::normalize::fields(&board) {
        if f.grids.is_empty()
            || !f.heat.is_empty()
            || f.machines.is_empty()
            || f.machines.iter().any(|id| !ids.contains_key(id))
        {
            continue;
        }
        if crate::board::square(p, 3).any(|q| {
            q.0 <= lo.0
                || q.0 >= hi.0 - 1
                || q.1 < lo.1
                || q.1 >= hi.1
                || board.occ.contains_key(&q)
                || protected.contains(&q)
        }) {
            continue;
        }
        options.push((p, f.machines));
    }
    let mut added = 0;
    loop {
        let mut best = None;
        for (p, recipients) in &options {
            if crate::board::square(*p, 3).any(|q| board.occ.contains_key(&q)) {
                continue;
            }
            let mut gains = BTreeMap::<usize, f64>::new();
            for id in recipients {
                let (i, at) = ids[id];
                if load[i].speed + EPS >= load[i].need {
                    continue;
                }
                let n = crate::towers::coverage_on(&board, at, board.entities[*id].size);
                let delta = ops[i].capacity(n + 1) - ops[i].capacity(n);
                *gains.entry(i).or_default() += delta;
            }
            let value = gains.iter().map(|(&i, &q)| load[i].benefit(q)).sum::<f64>();
            if value <= EPS {
                continue;
            }
            let rank = (
                (value * 1e6).round() as i64,
                crate::regularity::join_gain(&anchors, *p),
            );
            if best.is_none_or(|(v, _, _)| rank > v) {
                best = Some((rank, *p, recipients));
            }
        }
        let Some((_, p, recipients)) = best else {
            break;
        };
        let mut next = board.clone();
        next.beacon(p)?;
        let mut gains = BTreeMap::<usize, f64>::new();
        for id in recipients {
            let (i, at) = ids[id];
            let delta = crate::towers::commissioned_capacity(&next, ops[i], at)
                - crate::towers::commissioned_capacity(&board, ops[i], at);
            *gains.entry(i).or_default() += delta;
        }
        if gains.iter().all(|(&i, &q)| load[i].benefit(q) <= EPS) {
            options.retain(|e| e.0 != p);
            continue;
        }
        for (i, q) in gains {
            load[i].speed += q;
        }
        anchors.insert(p);
        board = next;
        added += 1;
    }
    if added == 0 {
        return Ok(0);
    }
    if crate::power::extend_lightning(&mut board, hi, job, &plan.surface).is_err()
        || board.bounds() != (lo, hi)
    {
        return Ok(0);
    }
    let mut next = crate::report::Candidate {
        b: board,
        ..candidate.clone()
    };
    let mut m = crate::report::estimate(&next.b, job, plan, &next.heating);
    if let (Some(row), Some(values)) = (next.metrics.as_object_mut(), m.as_object_mut()) {
        row.append(values);
    }
    if next.check_step(candidate, job, plan).is_err() {
        return Ok(0);
    }
    if let Some(rows) = next.loads.as_array_mut() {
        for row in rows {
            let Some(i) = ops.iter().position(|op| row["recipe"] == op.recipe) else {
                continue;
            };
            if load[i].speed <= before[i].speed + EPS
                || load[i].speed <= row["capacity_s"].as_f64().unwrap_or_default() + EPS
            {
                continue;
            }
            row["capacity_s"] = serde_json::json!(load[i].speed);
            row["fraction"] = serde_json::json!(ops[i].runs_s / load[i].speed);
        }
    }
    next.metrics["reserve_beacons"] = serde_json::json!(added);
    *candidate = next;
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_shared_site_can_only_claim_the_uncovered_rate() {
        let a = Load {
            need: 10.,
            speed: 8.,
        };
        assert_eq!(a.benefit(3.), 0.2);
        assert_eq!(a.benefit(1.), 0.1);
        assert_eq!(Load { speed: 11., ..a }.benefit(2.), 0.);
    }
}

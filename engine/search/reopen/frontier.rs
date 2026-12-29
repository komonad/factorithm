//! Widen a stalled boundary search before routing another unresolved offer.
//! For each small, fully enumerable displacement domain, price every physical
//! assignment with separate terminals and with capacity-limited supply trees.
use super::*;
use crate::solver::displacement::{Rigid, Window};

fn supply_policies(job: &Job, plan: &Plan) -> Vec<(f64, f64)> {
    if job.floor.get("pivot").is_some_and(|v| v == false)
        || job.constraints.get("minimum_input_belts") == Some(&Value::Bool(true))
        || job
            .floor
            .get("inlets")
            .is_some_and(|v| v.as_object().is_some_and(|m| !m.is_empty()))
    {
        return vec![];
    }
    let db = crate::catalog::data();
    let capacity = plan
        .inputs_s
        .keys()
        .filter(|k| !db.is_fluid(k))
        .map(|k| plan.belts.input.rate(db, k))
        .fold(0., f64::max);
    if capacity <= 0. {
        return vec![];
    }
    // One splitter competes with a bypass; the longest primary tunnel
    // can hide reach - 1 intervening surface cells.
    let saving = f64::from((plan.belts.allowed.primary().reach() - 1).max(1));
    let current = job
        .floor
        .get("source_capacity")
        .and_then(Value::as_f64)
        .unwrap_or_default();
    if current > 0. {
        vec![(0., 0.)]
    } else {
        vec![(capacity, saving)]
    }
}

struct Estimate {
    congestion: i64,
    length: i64,
    extension: bool,
}

fn estimate(d: &crate::floor::Draft, j: &Job) -> Option<Estimate> {
    let seed = j
        .floor
        .get("seed")
        .and_then(Value::as_u64)
        .unwrap_or(j.seed.into()) as u32;
    let v = fabric::probe(
        &d.b,
        d.size,
        &d.links,
        seed,
        j,
        &mut fabric::Conflict::default(),
    )
    .ok()?;
    let extension = crate::belts::projects_extension(&d.b, &v, j.effective_belts());
    let fixed =
        d.b.entities
            .iter()
            .filter(|e| e.name.ends_with("belt") || e.name.ends_with("splitter"))
            .count();
    let length = (fixed + v.pipe_tiles + v.belts.iter().map(|b| b[0]).sum::<usize>()) as i64;
    Some(Estimate {
        congestion: v.hot.len() as i64,
        length,
        extension,
    })
}

fn fast(p: Placement, j: &Job) -> Option<Estimate> {
    let mut draft = crate::floor::Draft {
        b: p.b,
        size: p.size,
        links: p.links,
        offsets: vec![],
    };
    let primary = estimate(&draft, j);
    if primary.as_ref().is_some_and(|v| v.congestion == 0) {
        return primary;
    }
    let length = draft.links.len();
    fabric::lanes::prepare(&mut draft);
    if draft.links.len() == length {
        return primary;
    }
    primary
        .into_iter()
        .chain(estimate(&draft, j))
        .min_by_key(|q| (q.congestion, q.length))
}

impl Problem {
    pub(super) fn frontier(&self, start: &Proposal, target: i64) -> (Value, Vec<Offer>) {
        let Some(rigid) = Rigid::new(&self.floor, start) else {
            return (Value::Null, vec![]);
        };
        let mut domains = vec![];
        let policies = supply_policies(&self.job, &self.demand);
        let mut offers = Vec::new();
        let limit = 1usize << self.floor.units.len().min(10);
        for step in [P(1, 1), P(1, 0), P(0, 1)] {
            let size = start.size - step;
            if i64::from((size.0 - 2) * size.1) >= target {
                continue;
            }
            let window = Window {
                shrink: step,
                drift: P::default(),
                movement: 1,
            };
            let (counts, placements) = rigid.solve(&self.job, window, limit + 1, 16 * limit);
            let complete = counts.exhausted && placements.len() <= limit;
            let mut log = json!({"shrink":[step.0,step.1],"complete":complete,"search":counts});
            if complete {
                let mut inspected = 0;
                let mut connected = 0;
                let mut grouped = 0;
                for p in placements {
                    let mut base = self.assignment(&p);
                    base.allocation.remove("inlet_run");
                    for policy in std::iter::once(None).chain(policies.iter().copied().map(Some)) {
                        let mut j = base.clone();
                        if let Some((capacity, saving)) = policy {
                            j.floor.insert("spatial_inputs".into(), json!(true));
                            j.floor.insert("source_capacity".into(), json!(capacity));
                            j.floor.insert("source_saving".into(), json!(saving));
                        }
                        inspected += 1;
                        let Ok((_, _, mounted, _)) = self.mount(&j) else {
                            continue;
                        };
                        let Some(Estimate {
                            length,
                            extension,
                            congestion,
                        }) = fast(mounted, &j)
                        else {
                            continue;
                        };
                        connected += 1;
                        grouped += usize::from(
                            j.floor
                                .get("source_capacity")
                                .and_then(Value::as_f64)
                                .unwrap_or_default()
                                > 0.,
                        );
                        let area = i64::from((size.0 - 2 + i32::from(extension)) * size.1);
                        let rank = (area + length + 35 * congestion) * 4 + p.cost;
                        offers.push(Offer {
                            job: j,
                            unresolved: false,
                            weak: false,
                            rank,
                            extension,
                            edits: p.changes.len(),
                            size,
                            hull: area,
                            congestion,
                            wire: length,
                        });
                    }
                }
                log["inspected"] = json!(inspected);
                log["priced"] = json!(connected);
                log["shared_supply"] = json!(grouped);
            }
            domains.push(log);
        }
        (Value::Array(domains), offers)
    }
}

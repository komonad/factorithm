//! Joint assignments use the same graph constructors as replay. An assignment
//! owns no junctions, power grid, routes or output slots from the seed.
use super::{resolve, Answer, Candidate, Job, Plan};
use crate::board::P;
use crate::placement::{self, joint::Assignment, Placement};
use crate::solver::pressure::Pressure;
use crate::solver::{
    domain::Stats,
    floor::{Floor, Proposal},
};
use crate::{
    fabric,
    plan::PlacementMode,
    synthesis::{self, Graph},
};
use serde_json::{json, Value};
use std::collections::{BTreeSet, VecDeque};

struct Problem {
    floor: Floor,
    job: Job,
    variant: usize,
    lateral: Option<bool>,
    demand: Plan,
    rows: Option<Graph>,
}

fn enabled(job: &Job, plan: &Plan) -> bool {
    job.placement == PlacementMode::Adaptive
        && job.design.is_empty()
        && job.floor.is_empty()
        && job.allocation.is_empty()
        && job.layout_search.is_empty()
        && plan.processes.len() > 1
        && (job.recycle_overflow || plan.recycle_s.is_empty() || synthesis::stone_loop(plan))
        && !placement::regions::large(job, plan)
}

fn problem(base: &Job, plan: &Plan, round: usize, seed: Option<&Candidate>) -> Answer<Problem> {
    let base = &*base.for_surface(&plan.surface);
    let replay = seed.map(|c| &c.replay).filter(|r| {
        r["design"]["shared"] == true
            && ["transverse", "regions", "assignment"]
                .iter()
                .all(|k| r["floor"].get(*k).is_none())
    });
    let mut job = match replay {
        Some(settings) => resolve(base, settings)?,
        None => base.clone(),
    };
    let variant = job
        .floor
        .get("variant")
        .and_then(Value::as_u64)
        .map_or(round, |i| i as usize);
    job.floor.insert("variant".into(), json!(variant));
    job.design.insert("shared".into(), json!(true));
    if job.recycle_overflow {
        let lateral = seed
            .is_none_or(|c| c.metrics["depth"].as_i64() > c.metrics["interface_width"].as_i64());
        let floor = match crate::salvage::independent(&job, plan, variant) {
            Ok(floor) if floor.global_window() => floor,
            _ => crate::salvage::decision_floor(&job, plan, variant, lateral)?,
        };
        return Ok(Problem {
            floor,
            job,
            variant,
            lateral: Some(lateral),
            rows: None,
            demand: plan.clone(),
        });
    }
    let demand = super::design_plan(&job, plan);
    let mut g = synthesis::lower(&job, &demand, variant)?;
    if !crate::catalog::data().heating.contains(&plan.surface) {
        crate::discharge::stage(&mut g, &job, &demand)?;
        placement::adaptive::apply(&job, &mut g)?;
    }
    let independent = (!crate::catalog::data().heating.contains(&plan.surface) && round % 3 == 2)
        .then(|| placement::joint::independent(&g, &demand).ok())
        .flatten()
        .filter(Floor::global_window);
    let floor = match independent {
        Some(floor) => floor,
        None => placement::joint::prepare(&job, &demand, g.clone(), variant, Default::default())?,
    };
    Ok(Problem {
        floor,
        job,
        variant,
        lateral: None,
        rows: Some(g),
        demand,
    })
}

#[derive(Default)]
struct Survey {
    stats: Stats,
    inspected: usize,
    failed: usize,
    repairs: usize,
    weak: usize,
    reduced: usize,
    hot: BTreeSet<crate::board::P>,
    reason: Option<String>,
}

struct Offer {
    rank: i64,
    job: Job,
    edits: usize,
}

impl Problem {
    fn assignment(&self, p: &Proposal) -> Job {
        let mut job = self.job.clone();
        let mut assignment = Assignment::encode(self.floor.size, p);
        assignment.lateral = self.lateral;
        job.floor.insert("assignment".into(), json!(assignment));
        job
    }

    fn mount(&self, job: &Job) -> Answer<(Plan, Graph, Placement, P)> {
        let Some(g) = &self.rows else {
            return crate::salvage::decision_probe(
                job,
                &self.demand,
                self.variant,
                self.lateral.unwrap(),
            );
        };
        let demand = &self.demand;
        let mut graph = g.clone();
        let p = if !crate::catalog::data().heating.contains(&demand.surface) {
            placement::layout(job, demand, &mut graph, self.variant)?
        } else {
            placement::place(job, demand, &mut graph, self.variant)?
        };
        Ok((demand.clone(), graph, p, P::default()))
    }

    fn inspect(&self, job: &Job, pressure: &mut Pressure, stats: &mut Survey) -> Answer<i64> {
        let (demand, graph, p, by) = self.mount(job)?;
        let joint = !crate::catalog::data().heating.contains(&demand.surface);
        let seed = job
            .floor
            .get("seed")
            .and_then(Value::as_u64)
            .unwrap_or(job.seed.into()) as u32;
        let mut conflict = fabric::Conflict::default();
        let preview =
            fabric::probe(&p.b, p.size, &p.links, seed, job, &mut conflict).inspect_err(|_| {
                pressure.conflict(conflict, by);
            })?;
        let conflicts = preview.hot.len() as i64;
        pressure.routes(preview.hot.iter().copied(), by, 55);
        stats.hot.extend(preview.hot);
        let missing = if joint && job.beacons {
            let coverage = crate::towers::coverage(job, &demand, self.variant, &graph, &p);
            if coverage.minimum < 1. - crate::plan::EPS {
                stats.weak += 1;
                pressure.coverage(coverage.weak, by);
            }
            pressure.protect(coverage.pads, by);
            ((1. - coverage.minimum).max(0.) * f64::from(p.size.area())).ceil() as i64
        } else {
            0
        };
        let length = preview.belts.iter().map(|l| l[0] as i64).sum::<i64>();
        Ok(4 * missing + 35 * conflicts + length + preview.pipe_tiles as i64)
    }

    fn offers(&self, round: usize, stats: &mut Survey) -> Vec<Offer> {
        let independent = self.floor.size == P::default();
        let mut choices = if independent {
            self.floor.pack(&self.job, round, &mut stats.stats)
        } else {
            self.floor.propose(&self.job, round, &[], &mut stats.stats)
        };
        let limit = if independent { 24 } else { 8 };
        let target_wire = self.job.route_targets().contains(&true);
        let rank = |p: &Proposal| {
            let size = p.size;
            let lost = self
                .job
                .max_depth
                .map_or(0, |cap| (size.0 - 2 - cap).max(0) * size.1)
                + self
                    .job
                    .max_interface
                    .map_or(0, |cap| (size.1 - cap).max(0) * size.0);
            let footprint = if target_wire { 0 } else { size.area() };
            i64::from(footprint + lost * 3) * 4 + p.cost
        };
        choices.sort_by_key(&rank);
        let mut shapes = BTreeSet::new();
        let mut tried = BTreeSet::new();
        let mut pending = VecDeque::new();
        let mut alternatives = VecDeque::new();
        for p in choices {
            let first = shapes.insert(p.size);
            (if first {
                &mut pending
            } else {
                &mut alternatives
            })
            .push_back((p, Pressure::default(), None));
        }
        pending.append(&mut alternatives);
        let mut offers = Vec::new();
        while let Some((p, mut pressure, prev)) = pending.pop_front() {
            if stats.inspected >= limit || offers.len() >= if independent { 8 } else { 4 } {
                break;
            }
            if !tried.insert((p.size, p.changes.clone())) {
                continue;
            }
            stats.inspected += 1;
            let job = self.assignment(&p);
            let extra = self.inspect(&job, &mut pressure, stats);
            let score = extra.as_ref().ok().copied().unwrap_or(i64::MAX);
            if let Some(old) = prev {
                stats.repairs += 1;
                if score < old {
                    stats.reduced += 1;
                }
            }
            match extra {
                Ok(extra) => offers.push(Offer {
                    rank: rank(&p) + 4 * extra,
                    job,
                    edits: p.changes.len(),
                }),
                Err(e) => {
                    stats.failed += 1;
                    stats.reason.get_or_insert(e);
                }
            }
            if !pressure.focus.is_empty() && prev.is_none() && stats.inspected < limit {
                if let Some(next) = self
                    .floor
                    .repair(&self.job, &p, &pressure, &mut stats.stats)
                    .into_iter()
                    .find(|q| !tried.contains(&(q.size, q.changes.clone())))
                {
                    pending.push_front((next, pressure, Some(score)));
                }
            }
        }
        offers.sort_by_key(|o| o.rank);
        offers
    }
}

pub(super) fn solve(
    job: &Job,
    plan: &Plan,
    round: usize,
    base: Option<&Candidate>,
) -> Option<(Value, Answer<Candidate>)> {
    if !enabled(job, plan) {
        return None;
    }
    let mut survey = Survey::default();
    let mut trace = json!({});
    let mut run = || -> Answer<Candidate> {
        let problem = problem(job, plan, round, base)?;
        trace["units"] = json!(problem.floor.units.len());
        let independent = problem.floor.size == P::default();
        trace["free"] = json!(independent);
        if independent {
            trace["mass"] = json!(problem
                .floor
                .units
                .iter()
                .map(|u| u.shapes[0].body.len())
                .sum::<usize>());
        }
        let offers = problem.offers(round, &mut survey);
        let mut error = None;
        for offer in offers.into_iter().take(if independent {
            4
        } else if base.is_some() {
            1
        } else {
            2
        }) {
            trace["moves"] = json!(offer.edits);
            match super::attempt(&offer.job, plan, 0) {
                Ok(mut v) => {
                    if offer.job.seed != job.seed && v.replay.is_object() {
                        v.replay["seed"] = json!(offer.job.seed);
                    }
                    trace["area"] = v.metrics["area"].clone();
                    trace["wiring"] = v.metrics["routing_tiles"].clone();
                    return Ok(v);
                }
                Err(e) => error = Some(e),
            }
        }
        Err(error
            .or_else(|| survey.reason.take())
            .unwrap_or_else(|| "当前候选域内没有可重排的生产单元".into()))
    };
    let result = job.inserters.scope(|| {
        job.quality
            .build(job.modules, || crate::inserters::supply(plan, &mut run))
    });
    let s = survey.stats;
    trace["problems"] = json!(s.domains);
    trace["visited"] = json!(s.visited);
    trace["pruned"] = json!(s.pruned);
    trace["complete"] = json!(s.complete);
    trace["solutions"] = json!(s.solutions);
    trace["inspected"] = json!(survey.inspected);
    trace["rejected"] = json!(survey.failed);
    trace["hot"] = json!(survey.hot.len());
    trace["repairs"] = json!(survey.repairs);
    trace["reduced"] = json!(survey.reduced);
    trace["weak"] = json!(survey.weak);
    if let Some(reason) = survey.reason {
        trace["blocked"] = json!(reason);
    }
    if let Err(e) = &result {
        trace["reason"] = json!(e);
    }
    Some((trace, result))
}

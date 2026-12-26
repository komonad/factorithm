//! Joint assignments use the same graph constructors as replay. An assignment
//! owns no junctions, power grid, routes or output slots from the seed.
#[cfg(not(target_arch = "wasm32"))]
pub mod study;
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
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
        .then(|| {
            let mut draft = g.clone();
            synthesis::forms::shared(&mut draft, &job, &demand);
            placement::joint::independent(&draft, &demand).ok()
        })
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
    supported: usize,
    anchors: Vec<P>,
    hot: BTreeSet<crate::board::P>,
    reason: Option<String>,
}

struct Offer {
    rank: i64,
    weak: bool,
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

    fn choices(&self, round: usize, stats: &mut Survey) -> Vec<Proposal> {
        if self.floor.size == P::default() {
            return self.floor.pack(&self.job, round, &mut stats.stats);
        }
        let mut candidates = Vec::new();
        if self.rows.is_some() && self.floor.units.len() >= 4 {
            let pads = if self.job.beacons {
                self.mount(&self.job)
                    .ok()
                    .map(|(plan, graph, p, _)| {
                        crate::towers::coverage(&self.job, &plan, self.variant, &graph, &p).pads
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            stats.anchors = pads.clone();
            candidates = self
                .floor
                .supported(&self.job, round, &pads, &mut stats.stats);
            stats.supported = candidates.len();
        }
        if candidates.is_empty() || self.floor.units.len() < 10 {
            candidates.extend(self.floor.propose(&self.job, round, &[], &mut stats.stats));
        }
        candidates
    }

    fn offers(&self, round: usize, stats: &mut Survey) -> Vec<Offer> {
        let independent = self.floor.size == P::default();
        let mut choices = self.choices(round, stats);
        let limit = if independent {
            42
        } else if stats.supported > 0 {
            12
        } else {
            8
        };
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
        // Each envelope gets its next proposal before a different
        // envelope can consume all probes with nearly identical poses.
        let mut selected = BTreeSet::new();
        let mut order = BTreeMap::<P, usize>::new();
        let mut pending = Vec::new();
        for p in choices {
            if selected.insert((p.size, p.changes.clone())) {
                let index = order.entry(p.size).or_default();
                pending.push((*index, p));
                *index += 1;
            }
        }
        pending.sort_by_key(|(n, _)| *n);
        let mut pending = pending
            .into_iter()
            .map(|(_, p)| (p, Pressure::default(), None))
            .collect::<VecDeque<_>>();
        let mut tried = BTreeSet::new();
        let mut feedback = BTreeSet::new();
        let mut eligible = 0;
        let mut offers = Vec::new();
        while let Some((p, mut pressure, prev)) = pending.pop_front() {
            if stats.inspected >= limit
                || eligible
                    >= if independent {
                        12
                    } else if stats.supported > 0 {
                        6
                    } else {
                        4
                    }
            {
                break;
            }
            if !tried.insert((p.size, p.changes.clone())) {
                continue;
            }
            stats.inspected += 1;
            let job = self.assignment(&p);
            let before = stats.weak;
            let extra = self.inspect(&job, &mut pressure, stats);
            let weak = stats.weak != before;
            let score = extra.as_ref().ok().copied().unwrap_or(i64::MAX);
            if let Some(old) = prev {
                stats.repairs += 1;
                if score < old {
                    stats.reduced += 1;
                }
            }
            match extra {
                Ok(extra) => {
                    eligible += usize::from(!weak);
                    offers.push(Offer {
                        weak,
                        rank: rank(&p) + 4 * extra,
                        job,
                        edits: p.changes.len(),
                    });
                }
                Err(e) => {
                    stats.failed += 1;
                    stats.reason.get_or_insert(e);
                }
            }
            if !pressure.focus.is_empty()
                && prev.is_none()
                && stats.inspected < limit
                && ((!independent && stats.supported == 0) || feedback.insert(p.size))
            {
                let others = if stats.supported == 0 {
                    self.floor
                        .repair(&self.job, &p, &pressure, &mut stats.stats)
                } else {
                    let lock = pressure.focus.iter().copied().collect::<Vec<_>>();
                    self.floor.restore_access(
                        &self.job,
                        p.size,
                        &stats.anchors,
                        &lock,
                        &mut stats.stats,
                    )
                };
                if let Some(next) = others
                    .into_iter()
                    .find(|q| !tried.contains(&(q.size, q.changes.clone())))
                {
                    pending.push_front((next, pressure, Some(score)));
                }
            }
        }
        offers.sort_by_key(|o| (o.weak, o.rank));
        offers
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Domain {
    FixedTaps,
    Full,
    Relaxed,
}

pub(super) fn solve(
    domain: Domain,
    job: &Job,
    plan: &Plan,
    round: usize,
    base: Option<&Candidate>,
) -> Option<(Value, Answer<Candidate>)> {
    if !enabled(job, plan) {
        return None;
    }
    let mut survey = Survey::default();
    survey.stats.relax = domain == Domain::Relaxed;
    let mut trace = json!({});
    let mut run = || -> Answer<Candidate> {
        let mut problem = problem(job, plan, round, base)?;
        let mask = synthesis::forms::SORTER_FACES * synthesis::forms::STRIDE;
        if domain == Domain::FixedTaps {
            for u in &mut problem.floor.units {
                u.shapes.retain(|s| s.code < mask);
            }
        } else if problem
            .floor
            .units
            .iter()
            .any(|u| u.shapes.iter().any(|s| s.code >= mask))
        {
            trace["variable_taps"] = json!(true);
        }
        trace["units"] = json!(problem.floor.units.len());
        trace["substitutable"] = json!(problem
            .floor
            .units
            .iter()
            .filter(|u| u.shapes.iter().any(|s| s.code >= synthesis::forms::STRIDE))
            .count());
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
        let mut attempts = 0;
        for offer in offers.into_iter().take(if independent {
            8
        } else if base.is_some() {
            1
        } else {
            2
        }) {
            attempts += 1;
            trace["routed"] = json!(attempts);
            trace["moves"] = json!(offer.edits);
            trace["size"] = offer.job.floor["assignment"]["size"].clone();
            match super::attempt(&offer.job, plan, 0) {
                Ok(mut v) => {
                    if offer.job.seed != job.seed && v.replay.is_object() {
                        v.replay["seed"] = json!(offer.job.seed);
                    }
                    trace["substitutions"] = json!(offer.job.floor["assignment"]["sites"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|site| {
                            let id = site[1].as_u64()? / u64::from(synthesis::forms::STRIDE);
                            (id > 0).then(|| json!([site[0], id]))
                        })
                        .collect::<Vec<_>>());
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
        job.quality.build(job.modules, || {
            crate::inserters::dispatch(job, plan, &mut run)
        })
    });
    let s = survey.stats;
    trace["problems"] = json!(s.domains);
    trace["visited"] = json!(s.visited);
    trace["pruned"] = json!(s.pruned);
    trace["complete"] = json!(s.complete);
    trace["solutions"] = json!(s.solutions);
    if s.relax {
        trace["relax"] =
            json!({"sampled":s.sampled,"contributed":s.contributed,"lowered":s.lowered});
    }
    if s.worker.is_some() || s.error.is_some() {
        trace["worker"] = json!({"name":s.worker,"sampled":s.sampled,"contributed":s.contributed,"invalid":s.invalid,"lowered":s.lowered,"error":s.error});
    }
    trace["inspected"] = json!(survey.inspected);
    trace["rejected"] = json!(survey.failed);
    trace["hot"] = json!(survey.hot.len());
    trace["repairs"] = json!(survey.repairs);
    trace["retained_pads"] = json!(survey.anchors.len());
    trace["supported"] = json!(survey.supported);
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

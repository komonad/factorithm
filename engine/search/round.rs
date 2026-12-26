//! A logical trial is independent of how workers are scheduled. A proposal
//! may inspect a current leader, but cannot discard a better-ranked peer.
use super::reopen::Domain;
use super::{
    attempt, resolve, selection, Answer, Candidate, Job, Pending, Plan, Refinement, Score,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Outcome {
    pub result: Answer<Score>,
    pub next: Option<Pending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near_miss: Option<super::telemetry::NearMiss>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<Score>,
}

fn reflow(job: &Job, plan: &Plan, replay: &serde_json::Value) -> Option<Refinement> {
    let proposal = resolve(job, replay).ok()?;
    let trial = proposal.floor.get("variant")?.as_u64()? as usize;
    let choices = job
        .inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::supply(plan, || {
                    crate::synthesis::row_moves(
                        &proposal,
                        &super::design_plan(&proposal, plan),
                        trial,
                    )
                })
            })
        })
        .ok()?;
    (!choices.is_empty()).then_some(Refinement::Reflow { choices, index: 0 })
}

pub(super) fn evaluate(
    job: &Job,
    plans: &[Plan],
    trial: usize,
    parent: Option<&Pending>,
) -> (Outcome, Option<Candidate>) {
    let plan = &plans[trial % plans.len()];
    let mut next = None;
    let mut near_miss = None;
    let mut validate = |v: Candidate| {
        if let Err(reason) = v.admit(job, plan) {
            if let Some(miss) = super::telemetry::NearMiss::from_candidate(&v, job, plan, trial) {
                miss.retain(&mut near_miss);
            }
            return Err(reason);
        }
        Ok(v)
    };
    let mut run = || -> Answer<Candidate> {
        let mut v = if let Some(p) = parent {
            let mut proposal = resolve(job, &p.replay)?;
            p.movement.apply(&mut proposal);
            let mut repair = attempt(&proposal, plan, 0);
            if matches!(p.movement, Refinement::Tighten { .. }) {
                // Moving a row changes which end can reach each consumer.
                // Keep the shared collector in contention after every move.
                let separate = proposal
                    .floor
                    .get("opposed_outlets")
                    .is_some_and(|v| v == true);
                if separate {
                    proposal.floor.remove("opposed_outlets");
                } else {
                    proposal
                        .floor
                        .insert("opposed_outlets".into(), serde_json::json!(true));
                }
                repair = super::choose(job, plan, repair, attempt(&proposal, plan, 0));
            }
            if matches!(
                p.movement,
                Refinement::Reroute { .. } | Refinement::Tighten { .. }
            ) {
                // Local resynthesis and the independent sample compete under
                // the same constraints. A failed edit cannot consume the sample.
                super::choose(job, plan, attempt(job, plan, trial / plans.len()), repair)?
            } else {
                repair?
            }
        } else {
            attempt(job, plan, trial / plans.len())?
        };
        v.trial = trial;
        // An over-limit candidate can still yield a feasible descendant.
        let source = parent.map(|p| (p.area, &p.movement));
        if let Some(mut movement) =
            Refinement::next(job, plan, &v, source, || reflow(job, plan, &v.replay))
        {
            let replay = if v.replay.is_null() {
                super::replay_settings(job, plan, trial / plans.len(), true)?
            } else {
                v.replay.clone()
            };
            if parent.is_none()
                && job.beacons
                && !job.platform()
                && matches!(movement, Refinement::Contract { .. })
                && (job
                    .max_interface
                    .is_some_and(|n| v.metrics["interface_width"] == n)
                    || job.max_depth.is_some_and(|n| v.metrics["depth"] == n))
            {
                if let Some(moves) = resolve(job, &replay)
                    .ok()
                    .and_then(|cfg| crate::placement::explore::exchange::propose(&cfg, plan, &v.b))
                {
                    movement = Refinement::Exchange {
                        moves,
                        fallback: Box::new(movement),
                    };
                }
            }
            next = Some(Pending {
                replay,
                movement,
                refit: None,
                area: v.metrics["area"].as_u64().ok_or("候选缺少面积")?,
            });
        }
        Ok(v)
    };
    let raw = run();
    let incumbent = parent.and_then(|p| p.refit.as_ref());
    let offers = incumbent
        .or_else(|| raw.as_ref().ok().map(|v| &v.replay))
        .map(|replay| super::lines::density(job, plan, replay, trial / plans.len()))
        .unwrap_or_default();
    let mut compact = None;
    for cfg in offers {
        if let Ok(mut candidate) = attempt(&cfg, plan, 0) {
            candidate.trial = trial;
            compact = match compact {
                None => Some(candidate),
                Some(previous) => super::choose(job, plan, Ok(previous), Ok(candidate)).ok(),
            };
        }
    }
    let closest = compact.as_ref().map(|v| v.replay.clone());
    let result = match compact {
        Some(v) => super::choose(job, plan, raw, Ok(v)),
        None => raw,
    }
    .and_then(&mut validate);
    if let Some(p) = parent.filter(|p| {
        (closest.is_some() && next.is_none())
            || result
                .as_ref()
                .ok()
                .is_none_or(|s| s.metrics["area"].as_u64().is_none_or(|v| v >= p.area))
    }) {
        // A completed strip edit can still have an active translation
        // frontier. Its sibling keeps that frontier on the same branch.
        if let Some(movement) = p.movement.sibling().filter(|_| {
            !matches!(
                next.as_ref().map(|n| &n.movement),
                Some(Refinement::Crop { .. })
            )
        }) {
            next = Some(Pending {
                movement,
                replay: p.replay.clone(),
                refit: None,
                area: p.area,
            });
        }
    }
    // Keep the compacted floor separate from the strip contraction. A
    // filtered candidate can cross a density floor in a subsequent round.
    if let Some(child) = &mut next {
        child.refit = closest.or_else(|| incumbent.cloned());
    }
    let mut batch = Offers::new(job, trial);
    batch.submit(result);
    let mut adaptive = None;
    let mut spare = None;
    // A route estimate changes the starting layout. Keep the unconstrained
    // placement pressure available without changing the final ranking.
    if job.design.is_empty()
        && job.floor.is_empty()
        && job.allocation.is_empty()
        && job.layout_search.is_empty()
        && !job.platform()
        && plan.processes.len() >= 2
        && plan.recycle_s.is_empty()
        && plan.fluid_void_s.is_empty()
        && !job.recycle_overflow
        && !crate::catalog::data().heating.contains(&plan.surface)
    {
        let round = trial / plans.len();
        let large = crate::placement::explore::large(job, plan);
        let compact = job.objective == "compact";
        let focused = job.route_targets().contains(&true);
        let bounded = job.max_depth.is_some() || job.max_interface.is_some();
        let retry = large
            && bounded
            && round == 0
            && batch.target().is_none()
            && job.objective == "area"
            && !focused;
        if retry
            || compact && (!large || (parent.is_none() && (round == 0 || batch.target().is_none())))
        {
            let mut sibling = job.clone();
            sibling
                .floor
                .insert("route_focus".into(), serde_json::json!(!focused));
            let other = attempt(&sibling, plan, round).and_then(&mut validate);
            batch.submit(other);
        }
    }
    if job.recycle_overflow
        && job.floor.is_empty()
        && job.design.is_empty()
        && !job.inserters.contains(crate::board::STACK)
    {
        let round = trial / plans.len();
        let mode = ["shallow", "narrow", "return"][round % 3];
        let mut peer = job.clone();
        peer.floor
            .insert("recovery_links".into(), serde_json::json!(mode));
        batch.submit(attempt(&peer, plan, round).and_then(&mut validate));
    }
    if let Some(sibling) = super::lines::proposal(job, plan, trial / plans.len(), batch.target()) {
        let other = attempt(&sibling, plan, 0).and_then(&mut validate);
        batch.submit(other);
    }
    if crate::placement::adaptive::enabled(job, plan, batch.target()) {
        let alternative = super::adaptive(
            job,
            plan,
            trial / plans.len(),
            batch.target(),
            &mut validate,
            &mut spare,
        );
        let mut details = match &alternative {
            Ok(v) => {
                serde_json::json!({"depth":v.metrics["depth"],"interface_width":v.metrics["interface_width"],
                "area":v.metrics["area"],"wiring":v.metrics["routing_tiles"],
                "rotated":v.replay["floor"]["rotations"].as_array().map_or(0,Vec::len),
                "sequence":v.replay["floor"]["sequence"].is_object(),"direct":v.metrics["direct"],
                "transverse":v.replay["floor"]["transverse"],
                "seed":v.replay.get("seed").cloned().unwrap_or_else(||serde_json::json!(job.seed))})
            }
            Err(error) => serde_json::json!({"reason":error}),
        };
        details["standard"] = serde_json::json!(batch.target().is_some());
        batch.submit(alternative);
        if let Some(alt) = spare {
            batch.submit(validate(alt));
        }
        adaptive = Some(details);
    }
    if let Some(base) = batch.target() {
        if let Some(sibling) = super::lines::share(job, plan, base) {
            let other = attempt(&sibling, plan, 0).and_then(&mut validate);
            if other
                .as_ref()
                .is_ok_and(|v| super::lines::reclaims(&base.metrics, &v.metrics))
            {
                batch.submit(other);
            }
        }
    }
    if let Some(base) = batch.target() {
        for sibling in super::lines::collectors(job, plan, base) {
            let other = attempt(&sibling, plan, 0).and_then(&mut validate);
            batch.submit(other);
        }
    }
    if let Some((mut trace, other)) =
        super::reopen::solve(Domain::Full, job, plan, trial / plans.len(), batch.target())
    {
        let previous = batch.leader().map(|v| v.metrics.clone());
        // Each family has a separate probe budget. A lower factor cost
        // alone cannot evict a placement that already has a complete route.
        let round = trial / plans.len();
        let base = batch.target();
        let mut others = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        let (native, device) = {
            let mut native = job.clone();
            let device = native.worker.take().is_some();
            (native, device)
        };
        #[cfg(target_arch = "wasm32")]
        let (native, device) = (job.clone(), false);
        if trace["variable_taps"] == true {
            if let Some((t, c)) =
                super::reopen::solve(Domain::FixedTaps, &native, plan, round, base)
            {
                trace["fixed_taps"] = t;
                others.push(c);
            }
        }
        let mut native_missed = other.is_err();
        if device
            && trace["worker"]["contributed"]
                .as_u64()
                .is_some_and(|n| n > 0)
        {
            if let Some((t, c)) = super::reopen::solve(Domain::Full, &native, plan, round, base) {
                native_missed = c.is_err();
                trace["native"] = t;
                others.push(c);
            }
        }
        if trace["problems"].as_u64().is_some_and(|n| n > 0)
            && (round % 2 == 1 || native_missed && trace["variable_taps"] == true)
        {
            if let Some((t, c)) = super::reopen::solve(Domain::Relaxed, &native, plan, round, base)
            {
                trace["relaxed"] = t;
                others.push(c);
            }
        }
        for c in others {
            batch.submit(c.and_then(&mut validate));
        }
        batch.submit(other.and_then(&mut validate));
        trace["baseline"] = serde_json::json!(previous.is_some());
        trace["improved"] = serde_json::json!(batch
            .leader()
            .is_some_and(|v| Some(&v.metrics) != previous.as_ref()));
        adaptive.get_or_insert_with(|| serde_json::json!({}))["joint"] = trace;
    }
    // Some floor builders apply the size target before they can route anything.
    // Reopen those placements without changing the production or equipment plan.
    if super::limits::active(job)
        && batch
            .leader()
            .is_none_or(|v| super::limits::penalty(job, &v.metrics).0 > 0.)
    {
        let round = trial / plans.len();
        let both = job.max_depth.is_some() && job.max_interface.is_some();
        let mut last = None;
        for keep in [Some("max_depth"), Some("max_interface_width"), None] {
            if !both && keep.is_some() {
                continue;
            }
            let other = super::limits::fallback(job, plan, round, keep);
            if let Err(e) = &other {
                last = Some(e.clone());
            }
            batch.submit(other);
            if batch
                .leader()
                .is_some_and(|v| super::limits::penalty(job, &v.metrics).0 == 0.)
            {
                break;
            }
        }
        if batch.leader().is_none() {
            if let Some(reason) = last {
                let scope = if both {
                    "已分别保留进深、保留接口边长，再放宽全部布局指标"
                } else {
                    "已放宽布局指标重试"
                };
                batch.error = Some(format!("{reason}。{scope}，仍未完成布局"));
            }
        }
    }
    let (result, peers, cached) = batch.finish();
    (
        Outcome {
            result,
            next,
            adaptive,
            near_miss,
            peers,
        },
        cached,
    )
}

/// Keep the geometry only while a proposal may inspect it. Scores carry
/// everything the coordinator needs for replay, ranking and verification.
struct Offers<'a> {
    job: &'a Job,
    trial: usize,
    candidates: Vec<(Candidate, u64)>,
    incumbent: usize,
    error: Option<String>,
    signatures: std::collections::BTreeSet<u64>,
    peers: Vec<Score>,
}

impl Score {
    fn capture(v: &Candidate, fingerprint: u64) -> Answer<Self> {
        let mut metrics = v.metrics.clone();
        if let Some(obj) = metrics.as_object_mut() {
            obj.retain(|_, v| v.is_number());
            obj.insert(
                "balanced".into(),
                serde_json::json!(crate::report::score(&v.metrics, "balanced")?),
            );
        }
        Ok(Self {
            #[cfg(any(target_arch = "wasm32", test))]
            task_id: None,
            trial: v.trial,
            metrics,
            fingerprint,
            replay: v.replay.clone(),
        })
    }
}

impl<'a> Offers<'a> {
    fn new(job: &'a Job, trial: usize) -> Self {
        Self {
            job,
            trial,
            candidates: Vec::new(),
            incumbent: 0,
            error: None,
            signatures: Default::default(),
            peers: Vec::new(),
        }
    }

    fn leader(&self) -> Option<&Candidate> {
        self.candidates.get(self.incumbent).map(|(v, _)| v)
    }

    // An admitted near miss must leave the same search branches open
    // as a trial without a target-compliant layout.
    fn target(&self) -> Option<&Candidate> {
        self.leader()
            .filter(|v| super::limits::penalty(self.job, &v.metrics).0 == 0.)
    }

    fn submit(&mut self, offer: Answer<Candidate>) {
        let mut v = match offer {
            Ok(v) => v,
            Err(e) => {
                self.error.get_or_insert(e);
                return;
            }
        };
        v.trial = self.trial;
        let signature = super::telemetry::fingerprint(&v.b);
        if !self.signatures.insert(signature) {
            return;
        }
        self.candidates.push((v, signature));
        if self.candidates.len() == 1 {
            return;
        }
        let metrics = self
            .candidates
            .iter()
            .map(|(v, _)| &v.metrics)
            .collect::<Vec<_>>();
        match selection::select_metrics(self.job, &metrics) {
            Ok(Some(i)) => self.incumbent = i,
            Err(e) => {
                self.candidates.pop();
                self.error.get_or_insert(e);
                return;
            }
            Ok(None) => unreachable!(),
        }
        if !selection::needs_peers(self.job) {
            let loser = self.candidates.swap_remove(1 - self.incumbent);
            self.incumbent = 0;
            if !cfg!(target_arch = "wasm32") {
                self.keep(loser);
            }
        }
    }

    fn keep(&mut self, (v, signature): (Candidate, u64)) {
        // A null replay denotes the original trial. It cannot identify a
        // secondary geometry unless the builder exports its own witness.
        if v.replay.is_object() {
            if let Ok(s) = Score::capture(&v, signature) {
                self.peers.push(s);
            }
        }
    }

    fn finish(mut self) -> (Answer<Score>, Vec<Score>, Option<Candidate>) {
        if self.candidates.is_empty() {
            return (
                Err(self.error.unwrap_or_else(|| "没有完成的布局候选".into())),
                vec![],
                None,
            );
        }
        let (winner, signature) = self.candidates.remove(self.incumbent);
        for other in std::mem::take(&mut self.candidates) {
            self.keep(other);
        }
        let score = Score::capture(&winner, signature);
        (score, self.peers, Some(winner))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{board::P, search::Search};
    use serde_json::json;

    #[test]
    fn a_tighter_cutoff_can_promote_a_peer_of_the_same_trial() {
        let cfg = r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"attempts":2,"optimize":[{"area":0.1},"wiring"]}"#;
        let mut run = Search::new(cfg).unwrap();
        let candidate = |job: &Job, plan: &Plan, area: i64, wire: i64| {
            let mut c = attempt(job, plan, 0).unwrap();
            let b = std::mem::take(&mut c.b);
            c.b.append(&b, P(area as i32, 0)).unwrap();
            c.metrics["area"] = json!(area);
            c.metrics["routing_tiles"] = json!(wire);
            c.replay = json!({"floor":{},"design":{},"allocation":{}});
            c
        };
        for (trial, rows) in [vec![(109, 5), (100, 8)], vec![(95, 10)]]
            .into_iter()
            .enumerate()
        {
            let mut batch = Offers::new(&run.job, trial);
            for (a, w) in rows {
                batch.submit(Ok(candidate(&run.job, &run.plans[0], a, w)));
            }
            let (result, peers, v) = batch.finish();
            run.accept(
                trial,
                Outcome {
                    result,
                    peers,
                    next: None,
                    adaptive: None,
                    near_miss: None,
                },
                v,
            );
            let progress = run.progress().unwrap();
            assert_eq!(progress["best_trial"], 0);
            assert_eq!(progress["best_metrics"]["area"], [109, 100][trial]);
        }
        assert_eq!(run.passes.len(), 3);
        assert_ne!(run.cached_signature, run.telemetry.winner.map(|x| x.1));
    }
}

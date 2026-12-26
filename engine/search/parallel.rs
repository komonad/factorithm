//! Each logical branch advances as soon as its own previous trial finishes.
//! Trial identifiers and rankings are independent of worker completion order.

use super::{attempt, resolve, Answer, Candidate, Job, Pending, Plan, Refinement, Score, Search};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_THREADS: usize = 128;

#[derive(Serialize, Deserialize)]
pub(super) struct Outcome {
    pub result: Answer<Score>,
    pub next: Option<Pending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near_miss: Option<super::telemetry::NearMiss>,
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternative: Option<Score>,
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
        if let Err(reason) = v.check(job, plan) {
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
    let mut result = match compact {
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
    // A new floor competes for this trial without replacing the parent of
    // the strip refinement chain. Its descendants remain budget independent.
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
            && result.is_err()
            && job.objective == "area"
            && !focused;
        if retry || compact && (!large || (parent.is_none() && (round == 0 || result.is_err()))) {
            let mut sibling = job.clone();
            sibling
                .floor
                .insert("route_focus".into(), serde_json::json!(!focused));
            let other = attempt(&sibling, plan, round).and_then(&mut validate);
            result = super::compete(job, plan, result, other, &mut spare);
        }
    }
    if let Some(sibling) =
        super::lines::proposal(job, plan, trial / plans.len(), result.as_ref().ok())
    {
        let other = attempt(&sibling, plan, 0).and_then(&mut validate);
        result = super::compete(job, plan, result, other, &mut spare);
    }
    if crate::placement::adaptive::enabled(job, plan, result.as_ref().ok()) {
        let alternative = super::adaptive(
            job,
            plan,
            trial / plans.len(),
            result.as_ref().ok(),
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
        details["standard"] = serde_json::json!(result.is_ok());
        result = super::compete(job, plan, result, alternative, &mut spare);
        adaptive = Some(details);
    }
    if let Ok(base) = &result {
        if let Some(sibling) = super::lines::share(job, plan, base) {
            let other = attempt(&sibling, plan, 0).and_then(&mut validate);
            if other
                .as_ref()
                .is_ok_and(|v| super::lines::reclaims(&base.metrics, &v.metrics))
            {
                result = super::compete(job, plan, result, other, &mut spare);
            }
        }
    }
    if let Ok(base) = &result {
        for sibling in super::lines::collectors(job, plan, base) {
            let other = attempt(&sibling, plan, 0).and_then(&mut validate);
            result = super::compete(job, plan, result, other, &mut spare);
        }
    }
    // Some floor builders apply the size target before they can route anything.
    // Reopen those placements without changing the production or equipment plan.
    if super::limits::active(job)
        && result
            .as_ref()
            .ok()
            .is_none_or(|v| super::limits::penalty(job, &v.metrics).0 > 0.)
    {
        let other = super::limits::unrestricted(job, plan, trial / plans.len());
        result = super::choose(job, plan, result, other);
    }
    let mut cached = None;
    let score = |v: &Candidate| -> Answer<Score> {
        let mut metrics = v.metrics.clone();
        if let Some(obj) = metrics.as_object_mut() {
            obj.retain(|_, v| v.is_number());
            obj.insert(
                "balanced".into(),
                serde_json::json!(crate::report::score(&v.metrics, "balanced")?),
            );
        }
        Ok(Score {
            #[cfg(any(target_arch = "wasm32", test))]
            task_id: None,
            trial,
            metrics,
            fingerprint: super::telemetry::fingerprint(&v.b),
            replay: v.replay.clone(),
        })
    };
    #[cfg(not(target_arch = "wasm32"))]
    let alternative = spare.as_ref().and_then(|v| score(v).ok());
    let result = result.and_then(|mut v| {
        v.trial = trial;
        let score = score(&v)?;
        cached = Some(v);
        Ok(score)
    });
    (
        Outcome {
            result,
            next,
            adaptive,
            near_miss,
            #[cfg(not(target_arch = "wasm32"))]
            alternative,
        },
        cached,
    )
}

struct Task {
    id: u64,
    trial: usize,
    parent: Option<Pending>,
}

/// Independent roots are enumerated lazily. A completed trial unblocks
/// exactly one successor in the same plan and logical branch.
struct Frontier {
    start: usize,
    roots: std::ops::Range<usize>,
    ready: std::collections::BTreeSet<usize>,
}

impl Frontier {
    fn new(search: &Search) -> Self {
        Self {
            start: search.n,
            roots: search.n..search.steps,
            ready: Default::default(),
        }
    }

    fn next(&mut self, search: &Search) -> Option<usize> {
        let earliest = self.ready.first().copied().unwrap_or(search.steps);
        while self.roots.start < self.roots.end.min(earliest) {
            let trial = self.roots.next()?;
            if search.predecessor(trial).is_none_or(|p| p < self.start) {
                return Some(trial);
            }
        }
        self.ready.pop_first()
    }
}

#[derive(Default)]
pub(crate) struct Queue {
    running: BTreeMap<u64, usize>,
    frontier: Option<Frontier>,
    #[cfg(any(target_arch = "wasm32", test))]
    remote: Option<(u64, Candidate)>,
}

impl Queue {
    fn issue(&mut self, search: &Search, slots: usize) -> Answer<Vec<Task>> {
        if slots > MAX_THREADS - self.running.len() {
            return Err(format!("最多允许 {MAX_THREADS} 个并发任务"));
        }
        let mut tasks = Vec::with_capacity(slots);
        if search.n >= search.steps || slots == 0 || search.convergence.reason().is_some() {
            return Ok(tasks);
        }
        let frontier = self.frontier.get_or_insert_with(|| Frontier::new(search));
        while tasks.len() < slots {
            let Some(trial) = frontier.next(search) else {
                break;
            };
            let id = trial as u64;
            self.running.insert(id, trial);
            let parent = search
                .predecessor(trial)
                .and_then(|p| search.pending.get(&p))
                .cloned();
            tasks.push(Task { id, trial, parent });
        }
        Ok(tasks)
    }

    fn receive(
        &mut self,
        search: &mut Search,
        id: u64,
        trial: usize,
        outcome: Outcome,
        candidate: Option<Candidate>,
    ) -> Answer<()> {
        if self.running.get(&id) != Some(&trial)
            || outcome.result.as_ref().is_ok_and(|s| s.trial != trial)
        {
            return Err("试号与分发任务不一致".into());
        }
        let frontier = self.frontier.as_mut().ok_or("搜索分支未初始化")?;
        self.running.remove(&id);
        search.accept(trial, outcome, candidate);
        if let Some(next) = search.successor(trial).filter(|&n| n < search.steps) {
            frontier.ready.insert(next);
        }
        if search.n == search.steps {
            debug_assert!(self.running.is_empty() && frontier.ready.is_empty());
            self.frontier = None;
        }
        Ok(())
    }

    fn done(&self, search: &Search) -> bool {
        search.n == search.steps && self.running.is_empty()
    }
}

impl Search {
    /// Maximum useful pool size. Open-ended browser sessions keep the pool
    /// through extensions, including newly enumerated equipment plans.
    pub(crate) fn parallelism(&self) -> usize {
        // Each worker owns a full grid and a serialized preview. Bound the
        // combined memory before a browser starts additional WASM instances.
        if cfg!(target_arch = "wasm32")
            && self
                .plans
                .iter()
                .any(|p| crate::placement::regions::large(&self.job, p))
        {
            return 1;
        }
        let plans = self.plans.len();
        if self.job.attempts.is_none() {
            return MAX_THREADS;
        }
        let mut slots = 0_usize;
        for (i, &adaptive) in self.dependent.iter().enumerate() {
            let rounds = self.steps / plans + usize::from(i < self.steps % plans);
            let independent = if adaptive {
                super::schedule::capacity(rounds)
            } else {
                rounds
            };
            slots = slots.saturating_add(independent);
            if slots >= MAX_THREADS {
                return MAX_THREADS;
            }
        }
        slots
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Search {
    pub(crate) fn run(
        &mut self,
        threads: usize,
        mut control: crate::SearchControl<'_>,
    ) -> Answer<()> {
        self.check_termination(control.stop.is_some())?;
        loop {
            self.run_batch(threads, &mut control)?;
            if control.stopped() || !self.advance_batch()? {
                return Ok(());
            }
        }
    }

    fn run_batch(&mut self, threads: usize, control: &mut crate::SearchControl<'_>) -> Answer<()> {
        use std::sync::{mpsc, Mutex};
        use std::thread;
        if !(1..=MAX_THREADS).contains(&threads) {
            return Err(format!("搜索线程数应在 1 到 {MAX_THREADS} 之间"));
        }
        let count = threads.min(self.parallelism()).min(self.steps - self.n);
        if count <= 1 {
            while self.n < self.steps && self.convergence.reason().is_none() && !control.stopped() {
                self.step();
                if let Some(report) = &mut control.progress {
                    report(self.summary());
                }
            }
            return Ok(());
        }
        let job = self.job.clone();
        let plans = self.plans.clone();
        let (send, requests) = mpsc::channel::<Task>();
        let requests = Mutex::new(requests);
        let (answers, receive) = mpsc::channel();
        thread::scope(|scope| -> Answer<()> {
            // Dropping the last sender wakes idle workers on every error path.
            let send = send;
            for id in 0..count {
                let inbox = &requests;
                let tx = answers.clone();
                let job = &job;
                let plans = &plans;
                thread::Builder::new()
                    .name(format!("fbg-{id}"))
                    .stack_size(8 << 20)
                    .spawn_scoped(scope, move || loop {
                        let request = inbox.lock().unwrap().recv();
                        let Ok(t) = request else { break };
                        let result = std::panic::catch_unwind(|| {
                            evaluate(job, plans, t.trial, t.parent.as_ref())
                        })
                        .map_err(|_| format!("试号 {} 的工作线程异常退出", t.trial));
                        if tx.send((t.id, t.trial, result)).is_err() {
                            break;
                        }
                    })
                    .map_err(|e| format!("启动搜索线程失败 · {e}"))?;
            }
            drop(answers);
            let mut queue = Queue::default();
            while !queue.done(self) {
                let stopped = control.stopped();
                if (stopped || self.convergence.reason().is_some()) && queue.running.is_empty() {
                    break;
                }
                let slots = if stopped {
                    0
                } else {
                    count - queue.running.len()
                };
                for task in queue.issue(self, slots)? {
                    send.send(task).map_err(|_| "没有可用的搜索线程")?;
                }
                let (id, trial, result) = receive.recv().map_err(|_| "工作线程未返回搜索结果")?;
                let (outcome, candidate) = result?;
                queue.receive(self, id, trial, outcome, candidate)?;
                if let Some(report) = &mut control.progress {
                    report(self.summary());
                }
            }
            Ok(())
        })
    }
}

#[cfg(any(target_arch = "wasm32", test))]
mod wire;

#[cfg(test)]
mod tests;

//! Each logical branch advances as soon as its own previous trial finishes.
//! Trial identifiers and rankings are independent of worker completion order.

#[cfg(test)]
use super::{Refinement, Pending};
use super::{
    round::{evaluate, Outcome},
    Answer, Candidate, Branch, Search,
};
use std::collections::BTreeMap;

const MAX_THREADS: usize = 128;

struct Task {
    id: u64,
    trial: usize,
    parent: Option<Branch>,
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
        self.job.worker = control.worker.take();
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
                            evaluate(job, plans, t.trial, t.parent.as_ref(), false)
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
